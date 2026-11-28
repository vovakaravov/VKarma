use super::find_bar::{FIND_INPUT_W, find_count_badge, floating_find_card};
use super::{PaneSide, TabKind, VKarmaApp, modals};
use crate::spreadsheet::{
    CellAlign, CellKind, CellRange, cell_ref, col_label, format_compact_stat,
};
use crate::theme::{accent_alpha, hex_alpha, hex_color, kd};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::{ScrollableElement as _, Scrollbar};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    ClipboardItem, Context, Focusable as _, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, SharedString, Styled, Window, div, prelude::FluentBuilder as _,
    px, uniform_list,
};
use std::collections::HashSet;

const ROW_GUTTER_W: f32 = 52.0;
const ROW_H: f32 = 26.0;

pub fn render_spreadsheet_tab(
    app: &VKarmaApp,
    side: PaneSide,
    tab: &super::DocumentTab,
    _window: &mut Window,
    cx: &mut Context<VKarmaApp>,
) -> impl IntoElement {
    let TabKind::Spreadsheet {
        doc,
        active_sheet,
        active_row,
        active_col,
        anchor_row,
        anchor_col,
        col_widths,
        formula_input,
        row_scroll,
        grid_focus,
        find,
        ..
    } = &tab.kind
    else {
        return div().into_any_element();
    };

    let tab_id = tab.id;
    let sheet_idx = *active_sheet;
    let cur_row = *active_row;
    let cur_col = *active_col;
    let (anc_r, anc_c) = (*anchor_row, *anchor_col);
    let sel_range = CellRange::from_points(anc_r, anc_c, cur_row, cur_col);
    let (sel_r1, sel_c1, sel_r2, sel_c2) = sel_range.normalized();
    let (num_rows, num_cols) = doc.grid_dimensions(sheet_idx);
    let (used_rows, used_cols) = doc.sheet_bounds(sheet_idx);
    let sheet_names = doc.sheet_names();
    let sel_badge = sel_range.a1_notation();
    let dirty = tab.dirty;
    let can_undo = doc.can_undo();
    let can_redo = doc.can_redo();
    let frozen_rows = doc.frozen_rows(sheet_idx).min(num_rows.saturating_sub(1));
    let active_style = doc.cell_style(sheet_idx, cur_row, cur_col);
    let stats = if !sel_range.is_single() {
        Some(doc.range_stats(sheet_idx, sel_range))
    } else {
        None
    };

    let col_widths_px: Vec<f32> = (1..=num_cols)
        .map(|c| {
            col_widths
                .get(&(sheet_idx, c))
                .copied()
                .unwrap_or_else(|| doc.column_width_px(sheet_idx, c))
        })
        .collect();
    let total_width = ROW_GUTTER_W + col_widths_px.iter().sum::<f32>();

    let row_scroll_handle = row_scroll.clone();
    let grid_focus_handle = grid_focus.clone();
    let find_open = find.open;
    let find_query = find.query.clone();
    let find_case_sensitive = find.case_sensitive;
    let find_input = find.input.clone();
    let find_total = find.matches.len();
    let find_active = find.active;
    let find_active_match = find.matches.get(find.active).cloned();
    let mut find_match_set: HashSet<(i32, i32)> = HashSet::new();
    let mut active_find_cell: Option<(i32, i32)> = None;
    if find_open && !find_query.trim().is_empty() {
        for &(s_ix, r, c) in &find.matches {
            if s_ix == sheet_idx {
                find_match_set.insert((r, c));
            }
        }
        if let Some((s_ix, r, c)) = find_active_match
            && s_ix == sheet_idx
        {
            active_find_cell = Some((r, c));
        }
    }
    let path_stem = tab
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("export")
        .to_string();

    #[derive(Clone)]
    struct CellSnap {
        disp: String,
        kind: CellKind,
        bold: bool,
        italic: bool,
        underline: bool,
        align: CellAlign,
    }

    let mut rows_snapshot: Vec<Vec<CellSnap>> = Vec::with_capacity(num_rows as usize);
    for r in 1..=num_rows {
        let mut row_cells = Vec::with_capacity(num_cols as usize);
        for c in 1..=num_cols {
            let disp = doc.display_value(sheet_idx, r, c);
            let kind = doc.cell_kind(sheet_idx, r, c);
            let st = doc.cell_style(sheet_idx, r, c);
            row_cells.push(CellSnap {
                disp,
                kind,
                bold: st.bold,
                italic: st.italic,
                underline: st.underline,
                align: st.align,
            });
        }
        rows_snapshot.push(row_cells);
    }

    let toolbar = h_flex()
        .h(px(36.))
        .w_full()
        .px_2()
        .gap_1()
        .items_center()
        .justify_between()
        .bg(hex_color(kd::BG_SIDEBAR))
        .border_b_1()
        .border_color(hex_color(kd::BORDER_SUBTLE))
        .child(
            h_flex()
                .id(SharedString::from(format!("xls-tools-left-{tab_id}")))
                .flex_1()
                .min_w_0()
                .gap_1()
                .items_center()
                .overflow_x_scrollbar()
                .when(dirty && !app.config.autosave, |this| {
                    this.child(
                        Button::new(SharedString::from(format!("xls-save-{tab_id}")))
                            .primary()
                            .xsmall()
                            .icon(IconName::Save)
                            .label("Save")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.save_tab(side, tab_id, window, cx);
                            })),
                    )
                })
                .child(
                    Button::new(SharedString::from(format!("xls-undo-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .label("Undo")
                        .disabled(!can_undo)
                        .tooltip("Undo (Ctrl+Z)")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            run_undo_redo(this, side, tab_id, false, window, cx);
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-redo-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .label("Redo")
                        .disabled(!can_redo)
                        .tooltip("Redo (Ctrl+Y)")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            run_undo_redo(this, side, tab_id, true, window, cx);
                        })),
                )
                .child(div().w(px(1.)).h(px(16.)).bg(hex_color(kd::BORDER_SUBTLE)))
                .child(
                    Button::new(SharedString::from(format!("xls-bold-{tab_id}")))
                        .with_variant(if active_style.bold {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label("B")
                        .tooltip("Bold (Ctrl+B)")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            mutate_range_doc(this, side, tab_id, window, cx, |doc, sheet, r| {
                                doc.toggle_bold_range(sheet, r)
                            });
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-italic-{tab_id}")))
                        .with_variant(if active_style.italic {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label("I")
                        .tooltip("Italic (Ctrl+I)")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            mutate_range_doc(this, side, tab_id, window, cx, |doc, sheet, r| {
                                doc.toggle_italic_range(sheet, r)
                            });
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-under-{tab_id}")))
                        .with_variant(if active_style.underline {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label("U")
                        .tooltip("Underline (Ctrl+U)")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            mutate_range_doc(this, side, tab_id, window, cx, |doc, sheet, r| {
                                doc.toggle_underline_range(sheet, r)
                            });
                        })),
                )
                .child(div().w(px(1.)).h(px(16.)).bg(hex_color(kd::BORDER_SUBTLE)))
                .child(
                    Button::new(SharedString::from(format!("xls-al-l-{tab_id}")))
                        .with_variant(if active_style.align == CellAlign::Left {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label("L")
                        .tooltip("Align Left")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            mutate_range_doc(this, side, tab_id, window, cx, |doc, sheet, r| {
                                doc.set_alignment_range(sheet, r, CellAlign::Left)
                            });
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-al-c-{tab_id}")))
                        .with_variant(if active_style.align == CellAlign::Center {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label("C")
                        .tooltip("Align Center")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            mutate_range_doc(this, side, tab_id, window, cx, |doc, sheet, r| {
                                doc.set_alignment_range(sheet, r, CellAlign::Center)
                            });
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-al-r-{tab_id}")))
                        .with_variant(if active_style.align == CellAlign::Right {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label("R")
                        .tooltip("Align Right")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            mutate_range_doc(this, side, tab_id, window, cx, |doc, sheet, r| {
                                doc.set_alignment_range(sheet, r, CellAlign::Right)
                            });
                        })),
                )
                .child(div().w(px(1.)).h(px(16.)).bg(hex_color(kd::BORDER_SUBTLE)))
                .child(
                    Button::new(SharedString::from(format!("xls-fmt-num-{tab_id}")))
                        .with_variant(if active_style.num_fmt.contains("#,##0") && !active_style.num_fmt.contains('$') {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label("1,234")
                        .tooltip("Number Format (#,##0.00)")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            mutate_range_doc(this, side, tab_id, window, cx, |doc, sheet, r| {
                                doc.set_num_fmt_range(sheet, r, "#,##0.00")
                            });
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-fmt-cur-{tab_id}")))
                        .with_variant(if active_style.num_fmt.contains('$') {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label("$")
                        .tooltip("Currency Format ($#,##0.00)")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            mutate_range_doc(this, side, tab_id, window, cx, |doc, sheet, r| {
                                doc.set_num_fmt_range(sheet, r, "$#,##0.00")
                            });
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-fmt-pct-{tab_id}")))
                        .with_variant(if active_style.num_fmt.contains('%') {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label("%")
                        .tooltip("Percent Format (0.0%)")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            mutate_range_doc(this, side, tab_id, window, cx, |doc, sheet, r| {
                                doc.set_num_fmt_range(sheet, r, "0.0%")
                            });
                        })),
                )
                .child(div().w(px(1.)).h(px(16.)).bg(hex_color(kd::BORDER_SUBTLE)))
                .child(
                    Button::new(SharedString::from(format!("xls-sum-{tab_id}")))
                        .secondary()
                        .xsmall()
                        .label("Σ SUM")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            insert_quick_formula(this, side, tab_id, "SUM", window, cx);
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-avg-{tab_id}")))
                        .secondary()
                        .xsmall()
                        .label("AVG")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            insert_quick_formula(this, side, tab_id, "AVERAGE", window, cx);
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-min-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .label("MIN")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            insert_quick_formula(this, side, tab_id, "MIN", window, cx);
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-max-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .label("MAX")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            insert_quick_formula(this, side, tab_id, "MAX", window, cx);
                        })),
                )
                .child(div().w(px(1.)).h(px(16.)).bg(hex_color(kd::BORDER_SUBTLE)))
                .child(
                    Button::new(SharedString::from(format!("xls-fill-d-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .label("Fill ↓")
                        .tooltip("Fill Down (Ctrl+D)")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            mutate_range_doc(this, side, tab_id, window, cx, |doc, sheet, r| {
                                doc.fill_down(sheet, r)
                            });
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-sort-asc-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .label("Sort A→Z")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            run_sort(this, side, tab_id, true, window, cx);
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-sort-desc-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .label("Sort Z→A")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            run_sort(this, side, tab_id, false, window, cx);
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-freeze-{tab_id}")))
                        .with_variant(if frozen_rows > 0 {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label(if frozen_rows > 0 {
                            format!("Frozen ({frozen_rows})")
                        } else {
                            "Freeze Row 1".to_string()
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(t) = this.find_tab_mut(side, tab_id)
                                && let TabKind::Spreadsheet {
                                    doc,
                                    active_sheet,
                                    active_row,
                                    ..
                                } = &mut t.kind
                            {
                                let next = if doc.frozen_rows(*active_sheet) > 0 {
                                    0
                                } else {
                                    (*active_row).min(8).max(1)
                                };
                                match doc.set_frozen_rows(*active_sheet, next) {
                                    Ok(()) => {
                                        t.dirty = true;
                                        cx.notify();
                                    }
                                    Err(e) => this.toast_err(format!("{e}"), window, cx),
                                }
                            }
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-autofit-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .label("AutoFit")
                        .tooltip("Auto-fit selected columns to contents")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(t) = this.find_tab_mut(side, tab_id)
                                && let TabKind::Spreadsheet {
                                    doc,
                                    active_sheet,
                                    anchor_col,
                                    active_col,
                                    col_widths,
                                    ..
                                } = &mut t.kind
                            {
                                let c1 = (*anchor_col).min(*active_col);
                                let c2 = (*anchor_col).max(*active_col);
                                for c in c1..=c2 {
                                    match doc.auto_fit_column(*active_sheet, c) {
                                        Ok(w) => {
                                            col_widths.insert((*active_sheet, c), w);
                                        }
                                        Err(e) => {
                                            this.toast_err(format!("{e}"), window, cx);
                                            return;
                                        }
                                    }
                                }
                                t.dirty = doc.dirty;
                                cx.notify();
                            }
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-add-row-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Plus)
                        .label("Row")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(t) = this.find_tab_mut(side, tab_id)
                                && let TabKind::Spreadsheet { doc, active_sheet, active_row, .. } = &mut t.kind
                            {
                                match doc.insert_row(*active_sheet, *active_row) {
                                    Ok(()) => {
                                        t.dirty = true;
                                        cx.notify();
                                    }
                                    Err(e) => this.toast_err(format!("{e}"), window, cx),
                                }
                            }
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-add-col-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Plus)
                        .label("Col")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(t) = this.find_tab_mut(side, tab_id)
                                && let TabKind::Spreadsheet { doc, active_sheet, active_col, .. } = &mut t.kind
                            {
                                match doc.insert_col(*active_sheet, *active_col) {
                                    Ok(()) => {
                                        t.dirty = true;
                                        cx.notify();
                                    }
                                    Err(e) => this.toast_err(format!("{e}"), window, cx),
                                }
                            }
                        })),
                ),
        )
        .child(
            h_flex()
                .flex_shrink_0()
                .gap_1()
                .items_center()
                .child(
                    Button::new(SharedString::from(format!("xls-find-{tab_id}")))
                        .with_variant(if find_open {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .icon(IconName::Search)
                        .tooltip("Find in Workbook (Ctrl+F)")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_spreadsheet_find(side, tab_id, window, cx);
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-exp-xlsx-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .label(".xlsx")
                        .tooltip("Export .xlsx")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let Some(tab) = this.find_tab(side, tab_id) else {
                                return;
                            };
                            let out_path = tab.path.with_extension("xlsx");
                            let res = if let TabKind::Spreadsheet { doc, .. } = &tab.kind {
                                doc.export_xlsx(&out_path)
                            } else {
                                Ok(())
                            };
                            match res {
                                Ok(()) => {
                                    this.refresh_vault_index(cx);
                                    this.toast_ok(
                                        format!("Exported {}", out_path.display()),
                                        window,
                                        cx,
                                    );
                                }
                                Err(e) => this.toast_err(format!("Export failed: {e}"), window, cx),
                            }
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("xls-exp-csv-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .label(".csv")
                        .tooltip("Export Active Sheet as .csv")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let Some(tab) = this.find_tab(side, tab_id) else {
                                return;
                            };
                            let out_path = tab
                                .path
                                .with_file_name(format!("{path_stem}-sheet{}.csv", sheet_idx + 1));
                            let res = if let TabKind::Spreadsheet { doc, active_sheet, .. } = &tab.kind
                            {
                                doc.export_csv(*active_sheet, &out_path)
                            } else {
                                Ok(())
                            };
                            match res {
                                Ok(()) => {
                                    this.refresh_vault_index(cx);
                                    this.toast_ok(
                                        format!("Exported {}", out_path.display()),
                                        window,
                                        cx,
                                    );
                                }
                                Err(e) => this.toast_err(format!("Export failed: {e}"), window, cx),
                            }
                        })),
                ),
        );

    let formula_bar = h_flex()
        .h(px(34.))
        .w_full()
        .px_2()
        .gap_2()
        .items_center()
        .bg(hex_color(kd::BG_MAIN))
        .border_b_1()
        .border_color(hex_color(kd::BORDER_SUBTLE))
        .child(
            div()
                .min_w(px(64.))
                .px_2()
                .h(px(24.))
                .rounded(px(4.))
                .bg(hex_color(kd::BG_PANEL))
                .border_1()
                .border_color(hex_color(kd::BORDER))
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .font_weight(gpui_kit::FontWeight::BOLD)
                .text_color(hex_color(kd::ACCENT))
                .child(sel_badge),
        )
        .child(
            div()
                .text_xs()
                .italic()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(hex_color(kd::YELLOW))
                .child("fx"),
        )
        .child(
            div()
                .id(SharedString::from(format!("xls-fx-wrap-{tab_id}")))
                .flex_1()
                .min_w_0()
                .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key.as_str() == "escape"
                        && let Some(t) = this.find_tab(side, tab_id)
                        && let TabKind::Spreadsheet {
                            doc,
                            active_sheet,
                            active_row,
                            active_col,
                            formula_input,
                            grid_focus,
                            ..
                        } = &t.kind
                    {
                        let orig = doc.raw_input(*active_sheet, *active_row, *active_col);
                        let gf = grid_focus.clone();
                        formula_input
                            .clone()
                            .update(cx, |s, cx| s.set_value(orig, window, cx));
                        gf.focus(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(Input::new(formula_input).small()),
        )
        .child(
            Button::new(SharedString::from(format!("xls-apply-fx-{tab_id}")))
                .secondary()
                .xsmall()
                .icon(IconName::Check)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.commit_formula_bar(side, tab_id, false, window, cx);
                })),
        );

    let app_entity = cx.entity();
    let app_corner = app_entity.clone();
    let corner_rows = used_rows.max(1);
    let corner_cols = used_cols.max(1);
    let col_headers = h_flex()
        .h(px(ROW_H))
        .w(px(total_width))
        .bg(hex_color(kd::BG_PANEL))
        .border_b_1()
        .border_color(hex_color(kd::BORDER))
        .child(
            div()
                .id(SharedString::from(format!("xls-corner-{tab_id}")))
                .w(px(ROW_GUTTER_W))
                .h_full()
                .flex_shrink_0()
                .cursor_pointer()
                .border_r_1()
                .border_color(hex_color(kd::BORDER))
                .hover(|s| s.bg(accent_alpha(0x20)))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    app_corner.update(cx, |app, cx| {
                        app.active_pane = side;
                        app.select_spreadsheet_range(
                            side,
                            tab_id,
                            1,
                            1,
                            corner_rows,
                            corner_cols,
                            false,
                            window,
                            cx,
                        );
                    });
                }),
        )
        .children((1..=num_cols).map(|c| {
            let is_col_selected = c >= sel_c1 && c <= sel_c2;
            let cw = col_widths_px[(c - 1) as usize];
            let ent_click = app_entity.clone();
            let ent_menu = app_entity.clone();
            let max_sel_r = used_rows.max(20);
            div()
                .id(SharedString::from(format!("xls-colhdr-{tab_id}-{c}")))
                .w(px(cw))
                .h_full()
                .flex_shrink_0()
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .border_r_1()
                .border_color(hex_color(kd::BORDER_SUBTLE))
                .when(is_col_selected, |d| d.bg(accent_alpha(0x28)))
                .hover(|s| s.bg(accent_alpha(0x18)))
                .text_xs()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(if is_col_selected {
                    hex_color(kd::ACCENT)
                } else {
                    hex_color(kd::YELLOW)
                })
                .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                    if ev.click_count >= 2 {
                        ent_click.update(cx, |app, cx| {
                            if let Some(t) = app.find_tab_mut(side, tab_id)
                                && let TabKind::Spreadsheet {
                                    doc,
                                    active_sheet,
                                    col_widths,
                                    ..
                                } = &mut t.kind
                                && let Ok(w) = doc.auto_fit_column(*active_sheet, c)
                            {
                                col_widths.insert((*active_sheet, c), w);
                                t.dirty = doc.dirty;
                                cx.notify();
                            }
                        });
                        return;
                    }
                    let shift = ev.modifiers.shift;
                    ent_click.update(cx, |app, cx| {
                        app.active_pane = side;
                        if shift {
                            app.select_spreadsheet_range(
                                side, tab_id, anc_r, anc_c, max_sel_r, c, false, window, cx,
                            );
                        } else {
                            app.select_spreadsheet_range(
                                side, tab_id, 1, c, max_sel_r, c, false, window, cx,
                            );
                        }
                    });
                })
                .context_menu(move |menu, _, _| {
                    let e1 = ent_menu.clone();
                    let e2 = ent_menu.clone();
                    let e3 = ent_menu.clone();
                    let e4 = ent_menu.clone();
                    let e5 = ent_menu.clone();
                    let col_name = col_label(c);
                    menu.label(format!("Column {col_name}"))
                        .item(PopupMenuItem::new("Sort A → Z").on_click(move |_, window, cx| {
                            e1.update(cx, |app, cx| {
                                run_sort_col(app, side, tab_id, c, true, window, cx);
                            });
                        }))
                        .item(PopupMenuItem::new("Sort Z → A").on_click(move |_, window, cx| {
                            e2.update(cx, |app, cx| {
                                run_sort_col(app, side, tab_id, c, false, window, cx);
                            });
                        }))
                        .separator()
                        .item(PopupMenuItem::new("Auto-Fit Width").on_click(move |_, _, cx| {
                            e3.update(cx, |app, cx| {
                                if let Some(t) = app.find_tab_mut(side, tab_id)
                                    && let TabKind::Spreadsheet {
                                        doc,
                                        active_sheet,
                                        col_widths,
                                        ..
                                    } = &mut t.kind
                                    && let Ok(w) = doc.auto_fit_column(*active_sheet, c)
                                {
                                    col_widths.insert((*active_sheet, c), w);
                                    t.dirty = doc.dirty;
                                    cx.notify();
                                }
                            });
                        }))
                        .item(
                            PopupMenuItem::new("Insert Column Left")
                                .icon(IconName::Plus)
                                .on_click(move |_, window, cx| {
                                    e4.update(cx, |app, cx| {
                                        if let Some(t) = app.find_tab_mut(side, tab_id)
                                            && let TabKind::Spreadsheet { doc, active_sheet, .. } =
                                                &mut t.kind
                                        {
                                            match doc.insert_col(*active_sheet, c) {
                                                Ok(()) => {
                                                    t.dirty = true;
                                                    cx.notify();
                                                }
                                                Err(err) => {
                                                    app.toast_err(format!("{err}"), window, cx);
                                                }
                                            }
                                        }
                                    });
                                }),
                        )
                        .item(
                            PopupMenuItem::new("Delete Column")
                                .icon(IconName::Trash)
                                .on_click(move |_, window, cx| {
                                    e5.update(cx, |app, cx| {
                                        if let Some(t) = app.find_tab_mut(side, tab_id)
                                            && let TabKind::Spreadsheet { doc, active_sheet, .. } =
                                                &mut t.kind
                                        {
                                            match doc.delete_col(*active_sheet, c) {
                                                Ok(()) => {
                                                    t.dirty = true;
                                                    cx.notify();
                                                }
                                                Err(err) => {
                                                    app.toast_err(format!("{err}"), window, cx);
                                                }
                                            }
                                        }
                                    });
                                }),
                        )
                })
                .child(col_label(c))
        }));

    let build_row_element = {
        let app_entity = app_entity.clone();
        let col_widths_px = col_widths_px.clone();
        let find_match_set = find_match_set.clone();
        let row_sel_cols = used_cols.max(12);
        move |row_zero_idx: usize, row_cells: &[CellSnap]| {
            let row_1 = (row_zero_idx + 1) as i32;
            let is_row_selected = row_1 >= sel_r1 && row_1 <= sel_r2;
            let is_frozen = row_1 <= frozen_rows;
            let app_row_click = app_entity.clone();
            let app_row_menu = app_entity.clone();

            h_flex()
                .h(px(ROW_H))
                .w(px(total_width))
                .bg(if is_frozen {
                    hex_alpha(0x28262b88)
                } else {
                    gpui_kit::transparent_black()
                })
                .border_b(if is_frozen && row_1 == frozen_rows {
                    px(2.)
                } else {
                    px(1.)
                })
                .border_color(if is_frozen && row_1 == frozen_rows {
                    hex_color(kd::ACCENT)
                } else {
                    hex_color(kd::BORDER_SUBTLE)
                })
                .child(
                    div()
                        .id(SharedString::from(format!("xls-rowhdr-{tab_id}-{row_1}")))
                        .w(px(ROW_GUTTER_W))
                        .h_full()
                        .flex_shrink_0()
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(if is_row_selected {
                            accent_alpha(0x28)
                        } else {
                            hex_color(kd::BG_SIDEBAR)
                        })
                        .border_r_1()
                        .border_color(hex_color(kd::BORDER))
                        .text_xs()
                        .font_weight(if is_frozen || is_row_selected {
                            gpui_kit::FontWeight::SEMIBOLD
                        } else {
                            gpui_kit::FontWeight::NORMAL
                        })
                        .text_color(if is_row_selected {
                            hex_color(kd::ACCENT)
                        } else {
                            hex_color(kd::FG_MUTED)
                        })
                        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                            let shift = ev.modifiers.shift;
                            app_row_click.update(cx, |app, cx| {
                                app.active_pane = side;
                                if shift {
                                    app.select_spreadsheet_range(
                                        side,
                                        tab_id,
                                        anc_r,
                                        anc_c,
                                        row_1,
                                        row_sel_cols,
                                        false,
                                        window,
                                        cx,
                                    );
                                } else {
                                    app.select_spreadsheet_range(
                                        side,
                                        tab_id,
                                        row_1,
                                        1,
                                        row_1,
                                        row_sel_cols,
                                        false,
                                        window,
                                        cx,
                                    );
                                }
                            });
                        })
                        .context_menu(move |menu, _, _| {
                            let e1 = app_row_menu.clone();
                            let e2 = app_row_menu.clone();
                            menu.label(format!("Row {row_1}"))
                                .item(
                                    PopupMenuItem::new("Insert Row Above")
                                        .icon(IconName::Plus)
                                        .on_click(move |_, window, cx| {
                                            e1.update(cx, |app, cx| {
                                                if let Some(t) = app.find_tab_mut(side, tab_id)
                                                    && let TabKind::Spreadsheet {
                                                        doc,
                                                        active_sheet,
                                                        ..
                                                    } = &mut t.kind
                                                {
                                                    match doc.insert_row(*active_sheet, row_1) {
                                                        Ok(()) => {
                                                            t.dirty = true;
                                                            cx.notify();
                                                        }
                                                        Err(err) => {
                                                            app.toast_err(
                                                                format!("{err}"),
                                                                window,
                                                                cx,
                                                            );
                                                        }
                                                    }
                                                }
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new("Delete Row")
                                        .icon(IconName::Trash)
                                        .on_click(move |_, window, cx| {
                                            e2.update(cx, |app, cx| {
                                                if let Some(t) = app.find_tab_mut(side, tab_id)
                                                    && let TabKind::Spreadsheet {
                                                        doc,
                                                        active_sheet,
                                                        ..
                                                    } = &mut t.kind
                                                {
                                                    match doc.delete_row(*active_sheet, row_1) {
                                                        Ok(()) => {
                                                            t.dirty = true;
                                                            cx.notify();
                                                        }
                                                        Err(err) => {
                                                            app.toast_err(
                                                                format!("{err}"),
                                                                window,
                                                                cx,
                                                            );
                                                        }
                                                    }
                                                }
                                            });
                                        }),
                                )
                        })
                        .child(format!("{row_1}")),
                )
                .children(row_cells.iter().enumerate().map(|(c_zero, snap)| {
                    let col_1 = (c_zero + 1) as i32;
                    let cw = col_widths_px[c_zero];
                    let is_active_cell = row_1 == cur_row && col_1 == cur_col;
                    let is_in_selection =
                        row_1 >= sel_r1 && row_1 <= sel_r2 && col_1 >= sel_c1 && col_1 <= sel_c2;
                    let is_active_find = active_find_cell == Some((row_1, col_1));
                    let is_find_match = find_match_set.contains(&(row_1, col_1));
                    let app_click = app_entity.clone();
                    let app_move = app_entity.clone();
                    let app_menu = app_entity.clone();
                    let disp = snap.disp.clone();

                    let text_color = match snap.kind {
                        CellKind::Error => hex_color(kd::RED),
                        CellKind::Number => hex_color(kd::ORANGE),
                        CellKind::Formula => hex_color(kd::AQUA),
                        CellKind::Bool => hex_color(kd::VIOLET),
                        _ => hex_color(kd::FG),
                    };
                    let justify = match snap.align {
                        CellAlign::Left => 0u8,
                        CellAlign::Center => 1u8,
                        CellAlign::Right => 2u8,
                        CellAlign::General => {
                            if matches!(snap.kind, CellKind::Number) {
                                2u8
                            } else {
                                0u8
                            }
                        }
                    };

                    div()
                        .id(("cell", row_zero_idx * 1024 + c_zero))
                        .w(px(cw))
                        .h_full()
                        .flex_shrink_0()
                        .px_1p5()
                        .flex()
                        .items_center()
                        .when(justify == 1, |d| d.justify_center())
                        .when(justify == 2, |d| d.justify_end())
                        .border_r_1()
                        .border_color(if is_active_cell {
                            hex_color(kd::ACCENT)
                        } else if is_active_find {
                            hex_color(0xe8a849)
                        } else {
                            hex_color(kd::BORDER_SUBTLE)
                        })
                        .when(is_active_cell, |d| {
                            d.bg(accent_alpha(0x28))
                                .border_2()
                                .border_color(hex_color(kd::ACCENT))
                        })
                        .when(!is_active_cell && is_in_selection, |d| d.bg(accent_alpha(0x1b)))
                        .when(!is_active_cell && !is_in_selection && is_active_find, |d| {
                            d.bg(hex_alpha(0xe8a84966))
                        })
                        .when(
                            !is_active_cell && !is_in_selection && !is_active_find && is_find_match,
                            |d| d.bg(hex_alpha(0xc4b28a38)),
                        )
                        .when(
                            !is_active_cell && !is_in_selection && !is_active_find && !is_find_match,
                            |d| d.hover(|s| s.bg(hex_alpha(0x28262b99))),
                        )
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                            let dbl = ev.click_count >= 2;
                            let shift = ev.modifiers.shift;
                            app_click.update(cx, |app, cx| {
                                app.active_pane = side;
                                if shift {
                                    app.select_spreadsheet_range(
                                        side, tab_id, anc_r, anc_c, row_1, col_1, false,
                                        window, cx,
                                    );
                                } else {
                                    if let Some(t) = app.find_tab_mut(side, tab_id)
                                        && let TabKind::Spreadsheet { is_selecting, .. } =
                                            &mut t.kind
                                    {
                                        *is_selecting = !dbl;
                                    }
                                    app.select_spreadsheet_range(
                                        side, tab_id, row_1, col_1, row_1, col_1, dbl, window, cx,
                                    );
                                }
                            });
                        })
                        .on_mouse_move(move |ev, window, cx| {
                            if ev.pressed_button != Some(MouseButton::Left) {
                                return;
                            }
                            app_move.update(cx, |app, cx| {
                                if let Some(t) = app.find_tab_mut(side, tab_id)
                                    && let TabKind::Spreadsheet {
                                        is_selecting,
                                        active_row,
                                        active_col,
                                        doc,
                                        active_sheet,
                                        formula_input,
                                        ..
                                    } = &mut t.kind
                                    && *is_selecting
                                    && (*active_row != row_1 || *active_col != col_1)
                                {
                                    *active_row = row_1;
                                    *active_col = col_1;
                                    let raw = doc.raw_input(*active_sheet, row_1, col_1);
                                    let fi = formula_input.clone();
                                    fi.update(cx, |s, cx| s.set_value(raw, window, cx));
                                    cx.notify();
                                }
                            });
                        })
                        .context_menu(move |menu, _, _| {
                            let e_copy = app_menu.clone();
                            let e_cut = app_menu.clone();
                            let e_paste = app_menu.clone();
                            let e_clr = app_menu.clone();
                            let e_fill = app_menu.clone();
                            let e_bold = app_menu.clone();
                            menu.item(
                                PopupMenuItem::new("Copy (Ctrl+C)")
                                    .icon(IconName::Copy)
                                    .on_click(move |_, _, cx| {
                                        e_copy.update(cx, |app, cx| {
                                            copy_selection_to_clipboard(app, side, tab_id, cx);
                                        });
                                    }),
                            )
                            .item(PopupMenuItem::new("Cut (Ctrl+X)").on_click(
                                move |_, window, cx| {
                                    e_cut.update(cx, |app, cx| {
                                        cut_selection_to_clipboard(app, side, tab_id, window, cx);
                                    });
                                },
                            ))
                            .item(PopupMenuItem::new("Paste (Ctrl+V)").on_click(
                                move |_, window, cx| {
                                    e_paste.update(cx, |app, cx| {
                                        paste_clipboard_to_grid(app, side, tab_id, window, cx);
                                    });
                                },
                            ))
                            .item(PopupMenuItem::new("Clear Contents (Del)").on_click(
                                move |_, window, cx| {
                                    e_clr.update(cx, |app, cx| {
                                        clear_selected_range(app, side, tab_id, window, cx);
                                    });
                                },
                            ))
                            .separator()
                            .item(PopupMenuItem::new("Fill Down (Ctrl+D)").on_click(
                                move |_, window, cx| {
                                    e_fill.update(cx, |app, cx| {
                                        mutate_range_doc(
                                            app,
                                            side,
                                            tab_id,
                                            window,
                                            cx,
                                            |doc, sheet, r| doc.fill_down(sheet, r),
                                        );
                                    });
                                },
                            ))
                            .item(PopupMenuItem::new("Toggle Bold (Ctrl+B)").on_click(
                                move |_, window, cx| {
                                    e_bold.update(cx, |app, cx| {
                                        mutate_range_doc(
                                            app,
                                            side,
                                            tab_id,
                                            window,
                                            cx,
                                            |doc, sheet, r| doc.toggle_bold_range(sheet, r),
                                        );
                                    });
                                },
                            ))
                        })
                        .child(
                            div()
                                .text_xs()
                                .font_weight(if snap.bold || is_frozen {
                                    gpui_kit::FontWeight::BOLD
                                } else {
                                    gpui_kit::FontWeight::NORMAL
                                })
                                .when(snap.italic, |d| d.italic())
                                .when(snap.underline, |d| d.underline())
                                .text_color(text_color)
                                .truncate()
                                .child(disp),
                        )
                }))
                .into_any_element()
        }
    };

    let frozen_elements: Vec<gpui_kit::AnyElement> = (0..frozen_rows as usize)
        .filter_map(|ix| rows_snapshot.get(ix).map(|row| build_row_element(ix, row)))
        .collect();

    let scroll_start_ix = frozen_rows as usize;
    let scroll_row_count = (num_rows as usize).saturating_sub(scroll_start_ix);
    let build_for_list = build_row_element;
    let grid_rows = uniform_list(
        SharedString::from(format!("sheet-grid-{tab_id}")),
        scroll_row_count,
        move |range, _, _| {
            range
                .map(|rel_ix| {
                    let abs_ix = scroll_start_ix + rel_ix;
                    build_for_list(abs_ix, &rows_snapshot[abs_ix])
                })
                .collect()
        },
    )
    .size_full()
    .track_scroll(&row_scroll_handle);

    let grid_container = div()
        .id(SharedString::from(format!("xls-grid-focus-{tab_id}")))
        .size_full()
        .track_focus(&grid_focus_handle)
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |this, _, _, _| {
                if let Some(t) = this.find_tab_mut(side, tab_id)
                    && let TabKind::Spreadsheet { is_selecting, .. } = &mut t.kind
                {
                    *is_selecting = false;
                }
            }),
        )
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            handle_grid_key(this, side, tab_id, event, window, cx);
        }))
        .overflow_x_scrollbar()
        .child(
            v_flex()
                .w(px(total_width))
                .h_full()
                .min_h_0()
                .child(col_headers)
                .children(frozen_elements)
                .child(div().flex_1().min_h_0().w_full().child(grid_rows)),
        );

    let grid_shell = div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(grid_container)
        .child(Scrollbar::vertical(&row_scroll_handle));

    let app_for_sheet_menu = cx.entity();
    let stats_pill = stats.map(|st| {
        if st.numeric_count > 0 {
            format!(
                "Count: {} · Sum: {} · Avg: {} · Min: {} · Max: {}",
                st.count,
                format_compact_stat(st.sum),
                format_compact_stat(st.avg),
                format_compact_stat(st.min),
                format_compact_stat(st.max),
            )
        } else {
            format!("Selected: {} ({} non-empty)", sel_range.cell_count(), st.count)
        }
    });

    let sheet_bar = h_flex()
        .h(px(30.))
        .w_full()
        .px_2()
        .gap_2()
        .items_center()
        .justify_between()
        .bg(hex_color(kd::BG_SIDEBAR))
        .border_t_1()
        .border_color(hex_color(kd::BORDER_SUBTLE))
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .children(sheet_names.clone().into_iter().enumerate().map(|(ix, name)| {
                    let s_idx = ix as u32;
                    let is_cur = s_idx == sheet_idx;
                    let app_ren = app_for_sheet_menu.clone();
                    let app_del = app_for_sheet_menu.clone();
                    let name_ren = name.clone();

                    Button::new(SharedString::from(format!("sheet-tab-{tab_id}-{ix}")))
                        .with_variant(if is_cur {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label(name)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(t) = this.find_tab_mut(side, tab_id)
                                && let TabKind::Spreadsheet {
                                    doc,
                                    active_sheet,
                                    active_row,
                                    active_col,
                                    anchor_row,
                                    anchor_col,
                                    formula_input,
                                    ..
                                } = &mut t.kind
                            {
                                *active_sheet = s_idx;
                                *active_row = 1;
                                *active_col = 1;
                                *anchor_row = 1;
                                *anchor_col = 1;
                                let raw = doc.raw_input(s_idx, 1, 1);
                                formula_input
                                    .clone()
                                    .update(cx, |s, cx| s.set_value(raw, window, cx));
                                cx.notify();
                            }
                        }))
                        .context_menu(move |menu, _, _| {
                            let app_r = app_ren.clone();
                            let app_d = app_del.clone();
                            let n_r = name_ren.clone();
                            menu.item(
                                PopupMenuItem::new("Rename Sheet…")
                                    .icon(IconName::Pencil)
                                    .on_click(move |_, window, cx| {
                                        modals::open_rename_sheet_dialog(
                                            app_r.clone(),
                                            side,
                                            tab_id,
                                            n_r.clone(),
                                            window,
                                            cx,
                                        );
                                    }),
                            )
                            .item(
                                PopupMenuItem::new("Delete Sheet")
                                    .icon(IconName::Trash)
                                    .on_click(move |_, window, cx| {
                                        app_d.update(cx, |app, cx| {
                                            if let Some(t) = app.find_tab_mut(side, tab_id)
                                                && let TabKind::Spreadsheet {
                                                    doc,
                                                    active_sheet,
                                                    formula_input,
                                                    ..
                                                } = &mut t.kind
                                            {
                                                match doc.delete_sheet(s_idx) {
                                                    Ok(()) => {
                                                        *active_sheet = (*active_sheet).min(
                                                            doc.sheet_names().len().saturating_sub(1)
                                                                as u32,
                                                        );
                                                        t.dirty = true;
                                                        let raw = doc.raw_input(*active_sheet, 1, 1);
                                                        formula_input.clone().update(cx, |s, cx| {
                                                            s.set_value(raw, window, cx);
                                                        });
                                                        cx.notify();
                                                    }
                                                    Err(e) => app.toast_err(format!("{e}"), window, cx),
                                                }
                                            }
                                        });
                                    }),
                            )
                        })
                }))
                .child(
                    Button::new(SharedString::from(format!("sheet-add-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Plus)
                        .tooltip("Add Sheet")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(t) = this.find_tab_mut(side, tab_id)
                                && let TabKind::Spreadsheet { doc, active_sheet, .. } = &mut t.kind
                            {
                                match doc.add_sheet(None) {
                                    Ok(_) => {
                                        *active_sheet = doc.sheet_names().len().saturating_sub(1) as u32;
                                        t.dirty = true;
                                        cx.notify();
                                    }
                                    Err(e) => this.toast_err(format!("{e}"), window, cx),
                                }
                            }
                        })),
                ),
        )
        .when_some(stats_pill, |bar, text| {
            bar.child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded(px(4.))
                    .bg(hex_color(kd::BG_PANEL))
                    .text_xs()
                    .text_color(hex_color(kd::AQUA))
                    .child(text),
            )
        });

    let find_card = if find_open {
        let trimmed_non_empty = !find_query.trim().is_empty();
        let count_text = if !trimmed_non_empty {
            String::new()
        } else if find_total == 0 {
            "0 / 0".to_string()
        } else if let Some((m_sheet, m_row, m_col)) = find_active_match {
            let loc = if sheet_names.len() > 1 {
                let sname = sheet_names
                    .get(m_sheet as usize)
                    .map(|s| s.as_str())
                    .unwrap_or("Sheet");
                format!("{sname}!{}", cell_ref(m_row, m_col))
            } else {
                cell_ref(m_row, m_col)
            };
            format!("{} / {} · {loc}", find_active + 1, find_total)
        } else {
            format!("{} / {}", find_active + 1, find_total)
        };
        let fi_clr = find_input.clone();
        let clear_btn = Button::new(SharedString::from(format!("xls-find-x-{tab_id}")))
            .text()
            .xsmall()
            .tab_stop(false)
            .icon(IconName::Close)
            .tooltip("Clear")
            .on_click(cx.listener(move |this, _, window, cx| {
                fi_clr.update(cx, |s, cx| s.set_value("", window, cx));
                fi_clr.focus_handle(cx).focus(window, cx);
                this.clear_spreadsheet_find_query(side, tab_id, cx);
            }));

        Some(
            floating_find_card(SharedString::from(format!("xls-find-card-{tab_id}")))
                .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key.as_str() == "escape" {
                        cx.stop_propagation();
                        this.close_spreadsheet_find(side, tab_id, Some(window), cx);
                    } else if ev.keystroke.key.as_str() == "f3" {
                        cx.stop_propagation();
                        this.step_spreadsheet_find(side, tab_id, !ev.keystroke.modifiers.shift, cx);
                    }
                }))
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(
                            div().w(px(FIND_INPUT_W)).child(
                                Input::new(&find_input)
                                    .xsmall()
                                    .prefix(
                                        Icon::new(IconName::Search)
                                            .xsmall()
                                            .text_color(hex_color(kd::FG_MUTED)),
                                    )
                                    .when(!find_query.is_empty(), |i| i.suffix(clear_btn)),
                            ),
                        )
                        .when(!count_text.is_empty(), |row| {
                            row.child(find_count_badge(count_text, trimmed_non_empty && find_total == 0))
                        })
                        .child(
                            Button::new(SharedString::from(format!("xls-find-case-{tab_id}")))
                                .with_variant(if find_case_sensitive {
                                    ButtonVariant::Secondary
                                } else {
                                    ButtonVariant::Ghost
                                })
                                .xsmall()
                                .label("Aa")
                                .tooltip("Match Case")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_spreadsheet_find_case(side, tab_id, cx);
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("xls-find-prev-{tab_id}")))
                                .ghost()
                                .xsmall()
                                .icon(IconName::ChevronUp)
                                .tooltip("Previous Match (Shift+Enter)")
                                .disabled(find_total == 0)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.step_spreadsheet_find(side, tab_id, false, cx);
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("xls-find-next-{tab_id}")))
                                .ghost()
                                .xsmall()
                                .icon(IconName::ChevronDown)
                                .tooltip("Next Match (Enter)")
                                .disabled(find_total == 0)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.step_spreadsheet_find(side, tab_id, true, cx);
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("xls-find-close-{tab_id}")))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .tooltip("Close (Esc)")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.close_spreadsheet_find(side, tab_id, Some(window), cx);
                                })),
                        ),
                ),
        )
    } else {
        None
    };

    v_flex()
        .size_full()
        .bg(hex_color(kd::BG_MAIN))
        .child(toolbar)
        .child(formula_bar)
        .child(grid_shell.when_some(find_card, |s, card| s.child(card)))
        .child(sheet_bar)
        .into_any_element()
}

fn mutate_range_doc<F>(
    app: &mut VKarmaApp,
    side: PaneSide,
    tab_id: u64,
    window: &mut Window,
    cx: &mut Context<VKarmaApp>,
    op: F,
) where
    F: FnOnce(&mut crate::spreadsheet::SpreadsheetDoc, u32, CellRange) -> anyhow::Result<()>,
{
    if let Some(t) = app.find_tab_mut(side, tab_id)
        && let TabKind::Spreadsheet {
            doc,
            active_sheet,
            active_row,
            active_col,
            anchor_row,
            anchor_col,
            formula_input,
            ..
        } = &mut t.kind
    {
        let range = CellRange::from_points(*anchor_row, *anchor_col, *active_row, *active_col);
        match op(doc, *active_sheet, range) {
            Ok(()) => {
                t.dirty = doc.dirty;
                let raw = doc.raw_input(*active_sheet, *active_row, *active_col);
                formula_input
                    .clone()
                    .update(cx, |s, cx| s.set_value(raw, window, cx));
                cx.notify();
            }
            Err(e) => app.toast_err(format!("{e}"), window, cx),
        }
    }
}

fn run_undo_redo(
    app: &mut VKarmaApp,
    side: PaneSide,
    tab_id: u64,
    is_redo: bool,
    window: &mut Window,
    cx: &mut Context<VKarmaApp>,
) {
    if let Some(t) = app.find_tab_mut(side, tab_id)
        && let TabKind::Spreadsheet {
            doc,
            active_sheet,
            active_row,
            active_col,
            formula_input,
            ..
        } = &mut t.kind
    {
        let res = if is_redo { doc.redo() } else { doc.undo() };
        match res {
            Ok(true) => {
                t.dirty = doc.dirty;
                let raw = doc.raw_input(*active_sheet, *active_row, *active_col);
                formula_input
                    .clone()
                    .update(cx, |s, cx| s.set_value(raw, window, cx));
                cx.notify();
            }
            Ok(false) => {}
            Err(e) => app.toast_err(format!("{e}"), window, cx),
        }
    }
}

fn run_sort(
    app: &mut VKarmaApp,
    side: PaneSide,
    tab_id: u64,
    ascending: bool,
    window: &mut Window,
    cx: &mut Context<VKarmaApp>,
) {
    if let Some(t) = app.find_tab(side, tab_id)
        && let TabKind::Spreadsheet { active_col, .. } = &t.kind
    {
        let col = *active_col;
        run_sort_col(app, side, tab_id, col, ascending, window, cx);
    }
}

fn run_sort_col(
    app: &mut VKarmaApp,
    side: PaneSide,
    tab_id: u64,
    sort_col: i32,
    ascending: bool,
    window: &mut Window,
    cx: &mut Context<VKarmaApp>,
) {
    if let Some(t) = app.find_tab_mut(side, tab_id)
        && let TabKind::Spreadsheet {
            doc,
            active_sheet,
            active_row,
            active_col,
            anchor_row,
            anchor_col,
            formula_input,
            ..
        } = &mut t.kind
    {
        let range = CellRange::from_points(*anchor_row, *anchor_col, *active_row, *active_col);
        match doc.sort_range(*active_sheet, range, sort_col, ascending) {
            Ok(_) => {
                t.dirty = doc.dirty;
                let raw = doc.raw_input(*active_sheet, *active_row, *active_col);
                formula_input
                    .clone()
                    .update(cx, |s, cx| s.set_value(raw, window, cx));
                cx.notify();
            }
            Err(e) => app.toast_err(format!("Sort failed: {e}"), window, cx),
        }
    }
}

fn insert_quick_formula(
    app: &mut VKarmaApp,
    side: PaneSide,
    tab_id: u64,
    func: &str,
    window: &mut Window,
    cx: &mut Context<VKarmaApp>,
) {
    if let Some(t) = app.find_tab_mut(side, tab_id)
        && let TabKind::Spreadsheet {
            doc,
            active_sheet,
            active_row,
            active_col,
            anchor_row,
            anchor_col,
            formula_input,
            ..
        } = &mut t.kind
    {
        let range = CellRange::from_points(*anchor_row, *anchor_col, *active_row, *active_col);
        match doc.insert_quick_formula(*active_sheet, range, func) {
            Ok((dest_r, dest_c)) => {
                *active_row = dest_r;
                *active_col = dest_c;
                *anchor_row = dest_r;
                *anchor_col = dest_c;
                t.dirty = true;
                let raw = doc.raw_input(*active_sheet, dest_r, dest_c);
                let fi = formula_input.clone();
                fi.update(cx, |s, cx| s.set_value(raw, window, cx));
                cx.notify();
            }
            Err(e) => app.toast_err(format!("{e}"), window, cx),
        }
    }
}

fn copy_selection_to_clipboard(
    app: &VKarmaApp,
    side: PaneSide,
    tab_id: u64,
    cx: &mut Context<VKarmaApp>,
) {
    if let Some(t) = app.find_tab(side, tab_id)
        && let TabKind::Spreadsheet {
            doc,
            active_sheet,
            active_row,
            active_col,
            anchor_row,
            anchor_col,
            ..
        } = &t.kind
    {
        let range = CellRange::from_points(*anchor_row, *anchor_col, *active_row, *active_col);
        let tsv = doc.copy_range_tsv(*active_sheet, range);
        cx.write_to_clipboard(ClipboardItem::new_string(tsv));
    }
}

fn clear_selected_range(
    app: &mut VKarmaApp,
    side: PaneSide,
    tab_id: u64,
    window: &mut Window,
    cx: &mut Context<VKarmaApp>,
) {
    mutate_range_doc(app, side, tab_id, window, cx, |doc, sheet, r| {
        doc.clear_range(sheet, r)
    });
}

fn cut_selection_to_clipboard(
    app: &mut VKarmaApp,
    side: PaneSide,
    tab_id: u64,
    window: &mut Window,
    cx: &mut Context<VKarmaApp>,
) {
    copy_selection_to_clipboard(app, side, tab_id, cx);
    clear_selected_range(app, side, tab_id, window, cx);
}

fn paste_clipboard_to_grid(
    app: &mut VKarmaApp,
    side: PaneSide,
    tab_id: u64,
    window: &mut Window,
    cx: &mut Context<VKarmaApp>,
) {
    if let Some(item) = cx.read_from_clipboard()
        && let Some(text) = item.text()
        && let Some(t) = app.find_tab_mut(side, tab_id)
        && let TabKind::Spreadsheet {
            doc,
            active_sheet,
            active_row,
            active_col,
            anchor_row,
            anchor_col,
            formula_input,
            ..
        } = &mut t.kind
    {
        let (r1, c1, _, _) =
            CellRange::from_points(*anchor_row, *anchor_col, *active_row, *active_col)
                .normalized();
        match doc.paste_tsv(*active_sheet, r1, c1, &text) {
            Ok((n, pasted_range)) if n > 0 => {
                *anchor_row = pasted_range.start_row;
                *anchor_col = pasted_range.start_col;
                *active_row = pasted_range.end_row;
                *active_col = pasted_range.end_col;
                t.dirty = true;
                let raw = doc.raw_input(*active_sheet, *active_row, *active_col);
                formula_input
                    .clone()
                    .update(cx, |s, cx| s.set_value(raw, window, cx));
                cx.notify();
            }
            Ok(_) => {}
            Err(e) => app.toast_err(format!("Paste failed: {e}"), window, cx),
        }
    }
}

fn handle_grid_key(
    app: &mut VKarmaApp,
    side: PaneSide,
    tab_id: u64,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<VKarmaApp>,
) {
    let key = event.keystroke.key.as_str();
    let ctrl = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
    let shift = event.keystroke.modifiers.shift;
    let alt = event.keystroke.modifiers.alt;

    if ctrl && !alt && !shift && key == "a" {
        if let Some(t) = app.find_tab(side, tab_id)
            && let TabKind::Spreadsheet {
                doc, active_sheet, ..
            } = &t.kind
        {
            let (mr, mc) = doc.sheet_bounds(*active_sheet);
            app.select_spreadsheet_range(
                side,
                tab_id,
                1,
                1,
                mr.max(1),
                mc.max(1),
                false,
                window,
                cx,
            );
            cx.stop_propagation();
        }
        return;
    }

    if ctrl && !alt && key == "c" {
        copy_selection_to_clipboard(app, side, tab_id, cx);
        cx.stop_propagation();
        return;
    }

    if ctrl && !alt && key == "x" {
        cut_selection_to_clipboard(app, side, tab_id, window, cx);
        cx.stop_propagation();
        return;
    }

    if ctrl && !alt && key == "v" {
        paste_clipboard_to_grid(app, side, tab_id, window, cx);
        cx.stop_propagation();
        return;
    }

    if ctrl && !alt && (key == "z" && !shift) {
        run_undo_redo(app, side, tab_id, false, window, cx);
        cx.stop_propagation();
        return;
    }

    if ctrl && !alt && (key == "y" || (key == "z" && shift)) {
        run_undo_redo(app, side, tab_id, true, window, cx);
        cx.stop_propagation();
        return;
    }

    if ctrl && !alt && !shift && key == "b" {
        mutate_range_doc(app, side, tab_id, window, cx, |doc, sheet, r| {
            doc.toggle_bold_range(sheet, r)
        });
        cx.stop_propagation();
        return;
    }

    if ctrl && !alt && !shift && key == "i" {
        mutate_range_doc(app, side, tab_id, window, cx, |doc, sheet, r| {
            doc.toggle_italic_range(sheet, r)
        });
        cx.stop_propagation();
        return;
    }

    if ctrl && !alt && !shift && key == "u" {
        mutate_range_doc(app, side, tab_id, window, cx, |doc, sheet, r| {
            doc.toggle_underline_range(sheet, r)
        });
        cx.stop_propagation();
        return;
    }

    if ctrl && !alt && !shift && key == "d" {
        mutate_range_doc(app, side, tab_id, window, cx, |doc, sheet, r| {
            doc.fill_down(sheet, r)
        });
        cx.stop_propagation();
        return;
    }

    if ctrl && !alt && !shift && key == "r" {
        mutate_range_doc(app, side, tab_id, window, cx, |doc, sheet, r| {
            doc.fill_right(sheet, r)
        });
        cx.stop_propagation();
        return;
    }

    let Some(t) = app.find_tab(side, tab_id) else {
        return;
    };
    let TabKind::Spreadsheet {
        doc,
        active_row,
        active_col,
        anchor_row,
        anchor_col,
        active_sheet,
        ..
    } = &t.kind
    else {
        return;
    };
    let cur_r = *active_row;
    let cur_c = *active_col;
    let anc_r = *anchor_row;
    let anc_c = *anchor_col;
    let sheet = *active_sheet;
    let (edge_r, edge_c) = match key {
        "up" if ctrl => doc.jump_edge_cell(sheet, cur_r, cur_c, -1, 0),
        "down" if ctrl => doc.jump_edge_cell(sheet, cur_r, cur_c, 1, 0),
        "left" if ctrl => doc.jump_edge_cell(sheet, cur_r, cur_c, 0, -1),
        "right" if ctrl => doc.jump_edge_cell(sheet, cur_r, cur_c, 0, 1),
        _ => (cur_r, cur_c),
    };

    let move_nav = |app: &mut VKarmaApp, nr: i32, nc: i32, window: &mut Window, cx: &mut Context<VKarmaApp>| {
        if shift {
            app.select_spreadsheet_range(side, tab_id, anc_r, anc_c, nr, nc, false, window, cx);
        } else {
            app.select_spreadsheet_cell(side, tab_id, nr, nc, false, window, cx);
        }
    };

    match key {
        "up" if !alt => {
            let nr = if ctrl { edge_r } else { (cur_r - 1).max(1) };
            move_nav(app, nr, cur_c, window, cx);
            cx.stop_propagation();
        }
        "down" if !alt => {
            let nr = if ctrl { edge_r } else { cur_r + 1 };
            move_nav(app, nr, cur_c, window, cx);
            cx.stop_propagation();
        }
        "left" if !alt => {
            let nc = if ctrl { edge_c } else { (cur_c - 1).max(1) };
            move_nav(app, cur_r, nc, window, cx);
            cx.stop_propagation();
        }
        "right" if !alt => {
            let nc = if ctrl { edge_c } else { cur_c + 1 };
            move_nav(app, cur_r, nc, window, cx);
            cx.stop_propagation();
        }
        "home" if !alt => {
            if ctrl {
                move_nav(app, 1, 1, window, cx);
            } else {
                move_nav(app, cur_r, 1, window, cx);
            }
            cx.stop_propagation();
        }
        "tab" => {
            let next_c = if shift { (cur_c - 1).max(1) } else { cur_c + 1 };
            app.select_spreadsheet_cell(side, tab_id, cur_r, next_c, false, window, cx);
            cx.stop_propagation();
        }
        "enter" | "f2" => {
            app.select_spreadsheet_cell(side, tab_id, cur_r, cur_c, true, window, cx);
            cx.stop_propagation();
        }
        "backspace" | "delete" => {
            clear_selected_range(app, side, tab_id, window, cx);
            cx.stop_propagation();
        }
        _ => {
            if !ctrl
                && !alt
                && let Some(ch) = event.keystroke.key_char.as_deref()
                && !ch.is_empty()
                && !ch.chars().any(char::is_control)
                && let Some(t) = app.find_tab(side, tab_id)
                && let TabKind::Spreadsheet { formula_input, .. } = &t.kind
            {
                let seed = ch.to_string();
                formula_input.clone().update(cx, |s, cx| {
                    s.set_value("", window, cx);
                    s.insert(seed, window, cx);
                    s.focus(window, cx);
                });
                cx.stop_propagation();
            }
        }
    }
}
