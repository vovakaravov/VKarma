use super::{CodeViewMode, PaneSide, TabKind, VKarmaApp};
use crate::formats::data_tree::{
    DataValueKind, collect_container_paths, extract_table, flatten_tree, is_structured_lang,
    parse_structured_data,
};
use crate::theme::{accent_alpha, hex_color, kd};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Editor, Input};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Focusable as _, FontWeight, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit,
    ParentElement, ScrollEvent, SharedString, StatefulInteractiveElement as _, Styled,
    StyledImage as _, canvas, div, img, prelude::FluentBuilder as _, px, relative,
};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

pub fn render_code_tab(
    app: &VKarmaApp,
    side: PaneSide,
    tab: &super::DocumentTab,
    cx: &mut Context<VKarmaApp>,
) -> impl IntoElement {
    let zen_mode = app.zen_mode;
    let TabKind::Code {
        editor,
        find_bar,
        language,
        badge,
        soft_wrap,
        data_view,
        collapsed_paths,
        tree_filter,
        ..
    } = &tab.kind
    else {
        return div().into_any_element();
    };

    let tab_id = tab.id;
    let rel_path = tab.rel_path.clone();
    let dirty = tab.dirty;
    let wrap = *soft_wrap;
    let view_mode = *data_view;
    let structured = is_structured_lang(language);
    let active_view = if structured {
        view_mode
    } else {
        CodeViewMode::Code
    };
    let find_is_open = find_bar.read(cx).is_open();
    let fb_btn = find_bar.clone();

    let header = h_flex()
        .h(px(36.))
        .w_full()
        .px_3()
        .gap_2()
        .items_center()
        .justify_between()
        .bg(hex_color(kd::BG_SIDEBAR))
        .border_b_1()
        .border_color(hex_color(kd::BORDER_SUBTLE))
        .child(
            h_flex()
                .min_w_0()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(hex_color(kd::FG_MUTED))
                        .truncate()
                        .child(rel_path),
                )
                .child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded(px(4.))
                        .bg(hex_color(kd::BG_PANEL))
                        .text_xs()
                        .text_color(hex_color(kd::YELLOW))
                        .child(format!("{badge} ({language})")),
                ),
        )
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .when(structured, |row| {
                    row.child(
                        Button::new(SharedString::from(format!("code-mv-code-{tab_id}")))
                            .with_variant(if active_view == CodeViewMode::Code {
                                ButtonVariant::Primary
                            } else {
                                ButtonVariant::Ghost
                            })
                            .xsmall()
                            .icon(IconName::Code)
                            .label("Code")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(t) = this.find_tab_mut(side, tab_id)
                                    && let TabKind::Code {
                                        data_view, editor, ..
                                    } = &mut t.kind
                                {
                                    *data_view = CodeViewMode::Code;
                                    editor.focus_handle(cx).focus(window, cx);
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("code-mv-tree-{tab_id}")))
                            .with_variant(if active_view == CodeViewMode::Tree {
                                ButtonVariant::Primary
                            } else {
                                ButtonVariant::Ghost
                            })
                            .xsmall()
                            .label("Tree")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(t) = this.find_tab_mut(side, tab_id)
                                    && let TabKind::Code { data_view, .. } = &mut t.kind
                                {
                                    *data_view = CodeViewMode::Tree;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("code-mv-tbl-{tab_id}")))
                            .with_variant(if active_view == CodeViewMode::Table {
                                ButtonVariant::Primary
                            } else {
                                ButtonVariant::Ghost
                            })
                            .xsmall()
                            .label("Table")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(t) = this.find_tab_mut(side, tab_id)
                                    && let TabKind::Code { data_view, .. } = &mut t.kind
                                {
                                    *data_view = CodeViewMode::Table;
                                    cx.notify();
                                }
                            })),
                    )
                })
                .when(active_view == CodeViewMode::Code, |row| {
                    row.child(
                        Button::new(SharedString::from(format!("code-wrap-{tab_id}")))
                            .with_variant(if wrap {
                                ButtonVariant::Secondary
                            } else {
                                ButtonVariant::Ghost
                            })
                            .xsmall()
                            .label(if wrap { "Wrap: ON" } else { "Wrap: OFF" })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(t) = this.find_tab_mut(side, tab_id)
                                    && let TabKind::Code {
                                        editor, soft_wrap, ..
                                    } = &mut t.kind
                                {
                                    *soft_wrap = !*soft_wrap;
                                    let next = *soft_wrap;
                                    editor
                                        .clone()
                                        .update(cx, |s, cx| s.set_soft_wrap(next, window, cx));
                                    cx.notify();
                                }
                            })),
                    )
                })
                .child(
                    Button::new(SharedString::from(format!("code-find-{tab_id}")))
                        .with_variant(if find_is_open {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .icon(IconName::Search)
                        .tooltip("Find & Replace (Ctrl+F)")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(t) = this.find_tab_mut(side, tab_id)
                                && let TabKind::Code { data_view, .. } = &mut t.kind
                                && *data_view != CodeViewMode::Code
                            {
                                *data_view = CodeViewMode::Code;
                            }
                            fb_btn.update(cx, |b, cx| b.open(false, window, cx));
                            cx.notify();
                        })),
                )
                .when(dirty && !app.config.autosave, |this| {
                    this.child(
                        Button::new(SharedString::from(format!("code-save-{tab_id}")))
                            .primary()
                            .xsmall()
                            .icon(IconName::Save)
                            .label("Save")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.save_tab(side, tab_id, window, cx);
                            })),
                    )
                }),
        );

    let body: AnyElement = match active_view {
        CodeViewMode::Code => super::find_bar::wrap_editor_with_find(
            super::zen_editor_frame(
                Editor::new(editor)
                    .size_full()
                    .appearance(false)
                    .bordered(false),
                zen_mode,
            ),
            find_bar,
            cx,
        ),
        CodeViewMode::Tree => {
            let raw = editor.read(cx).value().to_string();
            let filter_q = tree_filter
                .as_ref()
                .map(|inp| inp.read(cx).value().to_string())
                .unwrap_or_default();

            match parse_structured_data(language, &raw) {
                Ok(root) => {
                    let rows = flatten_tree(&root, collapsed_paths, &filter_q, 2000);
                    let mut all_containers = std::collections::HashSet::new();
                    collect_container_paths(&root, "", &mut all_containers);

                    let filter_widget = tree_filter.as_ref().map(|inp| {
                        let has_q = !filter_q.is_empty();
                        let inp_clr = inp.clone();
                        let clear_btn = Button::new(SharedString::from(format!(
                            "code-tree-x-{tab_id}"
                        )))
                        .text()
                        .xsmall()
                        .tab_stop(false)
                        .icon(IconName::Close)
                        .tooltip("Clear")
                        .on_click(cx.listener(move |_, _, window, cx| {
                            inp_clr.update(cx, |s, cx| s.set_value("", window, cx));
                            inp_clr.focus_handle(cx).focus(window, cx);
                            cx.notify();
                        }));
                        div()
                            .flex_1()
                            .max_w(px(300.))
                            .child(
                                Input::new(inp)
                                    .xsmall()
                                    .prefix(
                                        Icon::new(IconName::Search)
                                            .xsmall()
                                            .text_color(hex_color(kd::FG_MUTED)),
                                    )
                                    .when(has_q, |i| i.suffix(clear_btn)),
                            )
                            .into_any_element()
                    });

                    let row_els = rows.into_iter().enumerate().map(|(ix, row)| {
                        let indent = (row.depth as f32) * 18.0 + 8.0;
                        let path_toggle = row.path.clone();
                        let copy_val = row.copy_value.clone();
                        let val_color = match row.value_kind {
                            DataValueKind::String => hex_color(kd::GREEN),
                            DataValueKind::Number => hex_color(kd::ORANGE),
                            DataValueKind::Bool => hex_color(kd::VIOLET),
                            DataValueKind::Null => hex_color(kd::FG_MUTED),
                            DataValueKind::Container => hex_color(kd::FG_SUBTLE),
                        };

                        h_flex()
                            .id(SharedString::from(format!("dt-row-{tab_id}-{ix}")))
                            .w_full()
                            .py_1()
                            .pl(px(indent))
                            .pr_3()
                            .gap_2()
                            .items_center()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(|s| s.bg(hex_color(kd::BG_SIDEBAR)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if row.is_container {
                                    if let Some(t) = this.find_tab_mut(side, tab_id)
                                        && let TabKind::Code {
                                            collapsed_paths, ..
                                        } = &mut t.kind
                                    {
                                        if !collapsed_paths.remove(&path_toggle) {
                                            collapsed_paths.insert(path_toggle.clone());
                                        }
                                        cx.notify();
                                    }
                                } else {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_val.clone(),
                                    ));
                                    this.toast_ok(format!("Copied: {copy_val}"), window, cx);
                                }
                            }))
                            .child(if row.is_container {
                                Icon::new(if row.collapsed {
                                    IconName::ChevronRight
                                } else {
                                    IconName::ChevronDown
                                })
                                .xsmall()
                                .text_color(hex_color(kd::FG_MUTED))
                                .into_any_element()
                            } else {
                                div().w(px(12.)).into_any_element()
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(hex_color(kd::ACCENT))
                                    .child(row.key),
                            )
                            .child(
                                div()
                                    .px_1()
                                    .rounded(px(3.))
                                    .bg(hex_color(kd::BG_PANEL))
                                    .text_size(px(10.))
                                    .text_color(hex_color(kd::FG_MUTED))
                                    .child(row.kind_badge),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(val_color)
                                    .truncate()
                                    .child(row.value_preview),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(hex_color(kd::FG_MUTED))
                                    .child(row.path),
                            )
                    });

                    v_flex()
                        .size_full()
                        .child(
                            h_flex()
                                .px_3()
                                .py_1p5()
                                .gap_2()
                                .items_center()
                                .border_b_1()
                                .border_color(hex_color(kd::BORDER_SUBTLE))
                                .when_some(filter_widget, |r, w| r.child(w))
                                .child(
                                    Button::new(SharedString::from(format!("dt-exp-{tab_id}")))
                                        .ghost()
                                        .xsmall()
                                        .label("Expand All")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(t) = this.find_tab_mut(side, tab_id)
                                                && let TabKind::Code {
                                                    collapsed_paths, ..
                                                } = &mut t.kind
                                            {
                                                collapsed_paths.clear();
                                                cx.notify();
                                            }
                                        })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("dt-col-{tab_id}")))
                                        .ghost()
                                        .xsmall()
                                        .label("Collapse All")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(t) = this.find_tab_mut(side, tab_id)
                                                && let TabKind::Code {
                                                    collapsed_paths, ..
                                                } = &mut t.kind
                                            {
                                                *collapsed_paths = all_containers.clone();
                                                cx.notify();
                                            }
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("dt-scroll-{tab_id}")))
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scrollbar()
                                .p_2()
                                .child(v_flex().gap_0p5().children(row_els)),
                        )
                        .into_any_element()
                }
                Err(err) => render_parse_error_banner(err, side, tab_id, cx),
            }
        }
        CodeViewMode::Table => {
            let raw = editor.read(cx).value().to_string();
            match parse_structured_data(language, &raw) {
                Ok(root) => match extract_table(&root) {
                    Some((cols, rows)) => {
                        let header_row = h_flex()
                            .bg(hex_color(kd::BG_SIDEBAR))
                            .border_b_1()
                            .border_color(hex_color(kd::BORDER_SUBTLE))
                            .child(
                                div()
                                    .w(px(52.))
                                    .flex_shrink_0()
                                    .px_2()
                                    .py_1p5()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(hex_color(kd::FG_MUTED))
                                    .child("#"),
                            )
                            .children(cols.iter().map(|col| {
                                div()
                                    .w(px(160.))
                                    .flex_shrink_0()
                                    .px_2()
                                    .py_1p5()
                                    .border_l_1()
                                    .border_color(hex_color(kd::BORDER_SUBTLE))
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(hex_color(kd::ACCENT))
                                    .truncate()
                                    .child(col.clone())
                            }));

                        let data_rows = rows.into_iter().enumerate().map(|(rix, cells)| {
                            let bg = if rix % 2 == 1 {
                                accent_alpha(0x0c)
                            } else {
                                gpui_kit::transparent_black()
                            };
                            h_flex()
                                .bg(bg)
                                .border_b_1()
                                .border_color(hex_color(kd::BORDER_SUBTLE))
                                .child(
                                    div()
                                        .w(px(52.))
                                        .flex_shrink_0()
                                        .px_2()
                                        .py_1()
                                        .text_xs()
                                        .text_color(hex_color(kd::FG_MUTED))
                                        .child(format!("{}", rix + 1)),
                                )
                                .children(cells.into_iter().map(|cell| {
                                    div()
                                        .w(px(160.))
                                        .flex_shrink_0()
                                        .px_2()
                                        .py_1()
                                        .border_l_1()
                                        .border_color(hex_color(kd::BORDER_SUBTLE))
                                        .text_xs()
                                        .text_color(hex_color(kd::FG))
                                        .truncate()
                                        .child(cell)
                                }))
                        });

                        let total_table_w = 52.0 + (cols.len() as f32) * 160.0;
                        div()
                            .id(SharedString::from(format!("dt-tbl-x-{tab_id}")))
                            .size_full()
                            .overflow_x_scrollbar()
                            .child(
                                v_flex()
                                    .w(px(total_table_w))
                                    .min_w(relative(1.))
                                    .h_full()
                                    .min_h_0()
                                    .child(header_row)
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("dt-tbl-y-{tab_id}")))
                                            .flex_1()
                                            .min_h_0()
                                            .w_full()
                                            .overflow_y_scrollbar()
                                            .child(v_flex().children(data_rows)),
                                    ),
                            )
                            .into_any_element()
                    }
                    None => div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_6()
                        .text_xs()
                        .text_color(hex_color(kd::FG_MUTED))
                        .child("No array of objects found in this file for Table view — switch to Tree or Code.")
                        .into_any_element(),
                },
                Err(err) => render_parse_error_banner(err, side, tab_id, cx),
            }
        }
    };

    v_flex()
        .size_full()
        .bg(hex_color(kd::BG_MAIN))
        .when(!zen_mode, |this| this.child(header))
        .child(div().flex_1().min_h_0().w_full().child(body))
        .into_any_element()
}

fn render_parse_error_banner(
    err: String,
    side: PaneSide,
    tab_id: u64,
    cx: &mut Context<VKarmaApp>,
) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        .child(
            v_flex()
                .max_w(px(520.))
                .p_4()
                .gap_3()
                .rounded(px(8.))
                .bg(hex_color(kd::BG_SIDEBAR))
                .border_1()
                .border_color(hex_color(kd::RED))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(hex_color(kd::RED))
                        .child("Parse Error"),
                )
                .child(div().text_xs().text_color(hex_color(kd::FG)).child(err))
                .child(
                    h_flex().justify_end().child(
                        Button::new(SharedString::from(format!("dt-fix-code-{tab_id}")))
                            .secondary()
                            .xsmall()
                            .icon(IconName::Code)
                            .label("Edit in Code View")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(t) = this.find_tab_mut(side, tab_id)
                                    && let TabKind::Code { data_view, .. } = &mut t.kind
                                {
                                    *data_view = CodeViewMode::Code;
                                    cx.notify();
                                }
                            })),
                    ),
                ),
        )
        .into_any_element()
}

pub(crate) const IMG_ZOOM_MIN: f32 = 0.05;
pub(crate) const IMG_ZOOM_MAX: f32 = 16.0;
const IMG_PAN_MARGIN: f32 = 24.0;
pub(crate) const IMG_FALLBACK_SIZE: (f32, f32) = (960.0, 640.0);

#[derive(Clone)]
pub struct ImageViewportState {
    pub zoom: f32,
    pub fit_to_view: bool,
    pub pan_x: f32,
    pub pan_y: f32,
    viewport_geo: Rc<Cell<(f32, f32, f32, f32)>>,
    drag_pan: Option<(f32, f32, f32, f32)>,
}

impl ImageViewportState {
    pub fn new_fit() -> Self {
        Self {
            zoom: 1.0,
            fit_to_view: true,
            pan_x: 0.0,
            pan_y: 0.0,
            viewport_geo: Rc::new(Cell::new((0.0, 0.0, 960.0, 640.0))),
            drag_pan: None,
        }
    }

    pub fn is_fit(&self) -> bool {
        self.fit_to_view
    }

    pub fn is_dragging(&self) -> bool {
        self.drag_pan.is_some()
    }

    fn vp_size(&self) -> (f32, f32) {
        let (_, _, raw_vw, raw_vh) = self.viewport_geo.get();
        (raw_vw.max(64.0), raw_vh.max(64.0))
    }

    pub fn render_layout(&self, base_w: f32, base_h: f32) -> (f32, f32, f32) {
        let (vw, vh) = self.vp_size();
        if self.fit_to_view {
            image_fit_layout(base_w, base_h, vw, vh)
        } else {
            let (cx_pan, cy_pan) =
                clamp_image_pan(self.pan_x, self.pan_y, self.zoom, base_w, base_h, vw, vh);
            (self.zoom, cx_pan, cy_pan)
        }
    }

    pub fn zoom_label(&self, base_w: f32, base_h: f32) -> String {
        if self.fit_to_view {
            let (fit_z, _, _) = self.render_layout(base_w, base_h);
            format!("Fit ({}%)", (fit_z * 100.0).round() as i32)
        } else {
            format!("{}%", (self.zoom * 100.0).round() as i32)
        }
    }

    pub fn summary_zoom(&self) -> String {
        if self.fit_to_view {
            "Fit".to_string()
        } else {
            format!("{}%", (self.zoom * 100.0).round() as i32)
        }
    }

    pub fn zoom_around_cursor(
        &mut self,
        base_w: f32,
        base_h: f32,
        window_x: f32,
        window_y: f32,
        factor: f32,
    ) {
        let (ox, oy, raw_vw, raw_vh) = self.viewport_geo.get();
        let vw = raw_vw.max(64.0);
        let vh = raw_vh.max(64.0);
        let (nz, nx, ny) = image_zoom_around(
            self.zoom,
            self.fit_to_view,
            self.pan_x,
            self.pan_y,
            base_w,
            base_h,
            vw,
            vh,
            window_x - ox,
            window_y - oy,
            factor,
        );
        self.fit_to_view = false;
        self.zoom = nz;
        self.pan_x = nx;
        self.pan_y = ny;
    }

    pub fn zoom_around_center(&mut self, base_w: f32, base_h: f32, factor: f32) {
        let (vw, vh) = self.vp_size();
        let (nz, nx, ny) = image_zoom_around(
            self.zoom,
            self.fit_to_view,
            self.pan_x,
            self.pan_y,
            base_w,
            base_h,
            vw,
            vh,
            vw * 0.5,
            vh * 0.5,
            factor,
        );
        self.fit_to_view = false;
        self.zoom = nz;
        self.pan_x = nx;
        self.pan_y = ny;
    }

    pub fn reset_100(&mut self, base_w: f32, base_h: f32) {
        let (vw, vh) = self.vp_size();
        self.fit_to_view = false;
        self.zoom = 1.0;
        let (cx_pan, cy_pan) =
            clamp_image_pan((vw - base_w) * 0.5, (vh - base_h) * 0.5, 1.0, base_w, base_h, vw, vh);
        self.pan_x = cx_pan;
        self.pan_y = cy_pan;
        self.drag_pan = None;
    }

    pub fn reset_fit(&mut self) {
        self.fit_to_view = true;
        self.drag_pan = None;
    }

    pub fn handle_scroll(&mut self, base_w: f32, base_h: f32, ev: &ScrollEvent) -> bool {
        let d = ev.delta.pixel_delta(px(48.));
        let dx = f32::from(d.x);
        let dy = f32::from(d.y);
        if ev.modifiers.control || ev.modifiers.platform {
            let wheel = if dy.abs() >= dx.abs() { dy } else { dx };
            if wheel.abs() <= 0.01 {
                return false;
            }
            let steps = (wheel / 48.0).clamp(-3.0, 3.0);
            let factor = 1.15_f32.powf(steps);
            self.zoom_around_cursor(
                base_w,
                base_h,
                f32::from(ev.position.x),
                f32::from(ev.position.y),
                factor,
            );
            return true;
        }
        if dx.abs() <= 0.01 && dy.abs() <= 0.01 {
            return false;
        }
        if !self.fit_to_view {
            let (vw, vh) = self.vp_size();
            let (nx, ny) = image_scroll_pan(
                self.zoom,
                false,
                self.pan_x,
                self.pan_y,
                base_w,
                base_h,
                vw,
                vh,
                dx,
                dy,
                ev.modifiers.shift,
            );
            self.pan_x = nx;
            self.pan_y = ny;
        }
        true
    }

    pub fn begin_drag(&mut self, base_w: f32, base_h: f32, window_x: f32, window_y: f32) -> bool {
        if self.fit_to_view {
            return false;
        }
        let (vw, vh) = self.vp_size();
        let (cx_pan, cy_pan) =
            clamp_image_pan(self.pan_x, self.pan_y, self.zoom, base_w, base_h, vw, vh);
        self.pan_x = cx_pan;
        self.pan_y = cy_pan;
        self.drag_pan = Some((window_x, window_y, cx_pan, cy_pan));
        true
    }

    pub fn update_drag(
        &mut self,
        base_w: f32,
        base_h: f32,
        window_x: f32,
        window_y: f32,
        left_pressed: bool,
    ) -> bool {
        let Some((sx, sy, ox, oy)) = self.drag_pan else {
            return false;
        };
        if !left_pressed || self.fit_to_view {
            self.drag_pan = None;
            return true;
        }
        let (vw, vh) = self.vp_size();
        let next_x = ox + (window_x - sx);
        let next_y = oy + (window_y - sy);
        let (cx_pan, cy_pan) = clamp_image_pan(next_x, next_y, self.zoom, base_w, base_h, vw, vh);
        self.pan_x = cx_pan;
        self.pan_y = cy_pan;
        true
    }

    pub fn end_drag(&mut self) -> bool {
        self.drag_pan.take().is_some()
    }

    pub fn viewport_tracker_canvas(&self) -> AnyElement {
        let vp_geo_canvas = Rc::clone(&self.viewport_geo);
        canvas(
            move |bounds, window, _| {
                let prev = vp_geo_canvas.get();
                let nx = f32::from(bounds.origin.x);
                let ny = f32::from(bounds.origin.y);
                let nw = f32::from(bounds.size.width);
                let nh = f32::from(bounds.size.height);
                vp_geo_canvas.set((nx, ny, nw, nh));
                if (nw - prev.2).abs() > 1.0 || (nh - prev.3).abs() > 1.0 {
                    window.refresh();
                }
                bounds
            },
            |_, _, _, _| {},
        )
        .size_full()
        .into_any_element()
    }
}

fn image_fit_layout(base_w: f32, base_h: f32, vp_w: f32, vp_h: f32) -> (f32, f32, f32) {
    let avail_w = (vp_w - 2.0 * IMG_PAN_MARGIN).max(64.0);
    let avail_h = (vp_h - 2.0 * IMG_PAN_MARGIN).max(64.0);
    let bw = base_w.max(1.0);
    let bh = base_h.max(1.0);
    let fit_zoom = (avail_w / bw)
        .min(avail_h / bh)
        .min(1.0)
        .clamp(IMG_ZOOM_MIN, IMG_ZOOM_MAX);
    let pan_x = (vp_w - bw * fit_zoom) * 0.5;
    let pan_y = (vp_h - bh * fit_zoom) * 0.5;
    (fit_zoom, pan_x, pan_y)
}

fn clamp_image_pan(
    pan_x: f32,
    pan_y: f32,
    zoom: f32,
    base_w: f32,
    base_h: f32,
    vp_w: f32,
    vp_h: f32,
) -> (f32, f32) {
    let img_w = base_w.max(1.0) * zoom;
    let img_h = base_h.max(1.0) * zoom;
    let cx = if img_w + 2.0 * IMG_PAN_MARGIN <= vp_w {
        (vp_w - img_w) * 0.5
    } else {
        pan_x.clamp(vp_w - img_w - IMG_PAN_MARGIN, IMG_PAN_MARGIN)
    };
    let cy = if img_h + 2.0 * IMG_PAN_MARGIN <= vp_h {
        (vp_h - img_h) * 0.5
    } else {
        pan_y.clamp(vp_h - img_h - IMG_PAN_MARGIN, IMG_PAN_MARGIN)
    };
    (cx, cy)
}

#[allow(clippy::too_many_arguments)]
fn image_zoom_around(
    zoom: f32,
    fit_to_view: bool,
    pan_x: f32,
    pan_y: f32,
    base_w: f32,
    base_h: f32,
    vp_w: f32,
    vp_h: f32,
    cursor_x: f32,
    cursor_y: f32,
    factor: f32,
) -> (f32, f32, f32) {
    let (cur_z, cur_px, cur_py) = if fit_to_view {
        image_fit_layout(base_w, base_h, vp_w, vp_h)
    } else {
        let (cx, cy) = clamp_image_pan(pan_x, pan_y, zoom, base_w, base_h, vp_w, vp_h);
        (zoom, cx, cy)
    };
    let next_z = (cur_z * factor).clamp(IMG_ZOOM_MIN, IMG_ZOOM_MAX);
    let img_x = (cursor_x - cur_px) / cur_z;
    let img_y = (cursor_y - cur_py) / cur_z;
    let raw_px = cursor_x - img_x * next_z;
    let raw_py = cursor_y - img_y * next_z;
    let (clamped_x, clamped_y) = clamp_image_pan(raw_px, raw_py, next_z, base_w, base_h, vp_w, vp_h);
    (next_z, clamped_x, clamped_y)
}

#[allow(clippy::too_many_arguments)]
fn image_scroll_pan(
    zoom: f32,
    fit_to_view: bool,
    pan_x: f32,
    pan_y: f32,
    base_w: f32,
    base_h: f32,
    vp_w: f32,
    vp_h: f32,
    dx: f32,
    dy: f32,
    shift: bool,
) -> (f32, f32) {
    let (cur_z, cur_px, cur_py) = if fit_to_view {
        image_fit_layout(base_w, base_h, vp_w, vp_h)
    } else {
        (zoom, pan_x, pan_y)
    };
    if shift {
        let horiz = if dx.abs() > dy.abs() { dx } else { dy };
        clamp_image_pan(cur_px + horiz, cur_py, cur_z, base_w, base_h, vp_w, vp_h)
    } else {
        clamp_image_pan(cur_px + dx, cur_py + dy, cur_z, base_w, base_h, vp_w, vp_h)
    }
}

pub fn render_image_tab(
    side: PaneSide,
    tab: &super::DocumentTab,
    zen_mode: bool,
    cx: &mut Context<VKarmaApp>,
) -> impl IntoElement {
    let TabKind::Image {
        viewport,
        natural_size,
        decoded,
        format_label,
        decode_error,
        file_size_bytes,
    } = &tab.kind
    else {
        return div().into_any_element();
    };

    let tab_id = tab.id;
    let path = tab.path.clone();
    let rel_path = tab.rel_path.clone();
    let name_for_embed = tab.title.clone();
    let (base_w, base_h) = natural_size.unwrap_or(IMG_FALLBACK_SIZE);
    let (render_zoom, render_pan_x, render_pan_y) = viewport.render_layout(base_w, base_h);
    let render_w = (base_w * render_zoom).max(8.0);
    let render_h = (base_h * render_zoom).max(8.0);
    let fit = viewport.is_fit();
    let is_dragging = viewport.is_dragging();
    let zoom_label = viewport.zoom_label(base_w, base_h);
    let kb = *file_size_bytes as f64 / 1024.0;
    let dims_label = natural_size.map(|(w, h)| format!("{}×{}", w.round() as u32, h.round() as u32));
    let fmt_badge = *format_label;
    let decoded_img = decoded.clone();
    let decode_error = decode_error.clone();
    let vp_tracker = viewport.viewport_tracker_canvas();

    let header = h_flex()
        .h(px(36.))
        .w_full()
        .px_3()
        .gap_2()
        .items_center()
        .justify_between()
        .bg(hex_color(kd::BG_SIDEBAR))
        .border_b_1()
        .border_color(hex_color(kd::BORDER_SUBTLE))
        .child(
            h_flex()
                .min_w_0()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(hex_color(kd::FG_MUTED))
                        .truncate()
                        .child(rel_path),
                )
                .child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded(px(4.))
                        .bg(hex_color(kd::BG_DEEP))
                        .border_1()
                        .border_color(hex_color(kd::BORDER_SUBTLE))
                        .text_xs()
                        .text_color(hex_color(kd::PINK))
                        .child(fmt_badge),
                )
                .when_some(dims_label, |this, dims| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(hex_color(kd::FG_SUBTLE))
                            .child(dims),
                    )
                })
                .child(
                    div()
                        .text_xs()
                        .text_color(hex_color(kd::PINK))
                        .child(format!("{kb:.1} KB")),
                ),
        )
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    Button::new(SharedString::from(format!("img-fit-{tab_id}")))
                        .with_variant(if fit {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label("Fit")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.active_pane = side;
                            if let Some(t) = this.find_tab_mut(side, tab_id)
                                && let TabKind::Image { viewport, .. } = &mut t.kind
                            {
                                viewport.reset_fit();
                                cx.notify();
                            }
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("img-zout-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::ZoomOut)
                        .tooltip("Zoom Out (Ctrl+Scroll)")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.active_pane = side;
                            if let Some(t) = this.find_tab_mut(side, tab_id)
                                && let TabKind::Image {
                                    viewport,
                                    natural_size,
                                    ..
                                } = &mut t.kind
                            {
                                let (bw, bh) = natural_size.unwrap_or(IMG_FALLBACK_SIZE);
                                viewport.zoom_around_center(bw, bh, 1.0 / 1.25);
                                cx.notify();
                            }
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("img-100-{tab_id}")))
                        .with_variant(if !fit {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label(zoom_label)
                        .tooltip("Reset Zoom to 100% (Ctrl+Scroll: Zoom · Scroll: Up/Down · Shift+Scroll: Left/Right)")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.active_pane = side;
                            if let Some(t) = this.find_tab_mut(side, tab_id)
                                && let TabKind::Image {
                                    viewport,
                                    natural_size,
                                    ..
                                } = &mut t.kind
                            {
                                let (bw, bh) = natural_size.unwrap_or(IMG_FALLBACK_SIZE);
                                viewport.reset_100(bw, bh);
                                cx.notify();
                            }
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("img-zin-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::ZoomIn)
                        .tooltip("Zoom In (Ctrl+Scroll)")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.active_pane = side;
                            if let Some(t) = this.find_tab_mut(side, tab_id)
                                && let TabKind::Image {
                                    viewport,
                                    natural_size,
                                    ..
                                } = &mut t.kind
                            {
                                let (bw, bh) = natural_size.unwrap_or(IMG_FALLBACK_SIZE);
                                viewport.zoom_around_center(bw, bh, 1.25);
                                cx.notify();
                            }
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("img-copy-{tab_id}")))
                        .secondary()
                        .xsmall()
                        .icon(IconName::Copy)
                        .label(format!("Copy ![[{name_for_embed}]]"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let tag = format!("![[{name_for_embed}|center|600]]");
                            cx.write_to_clipboard(ClipboardItem::new_string(tag.clone()));
                            this.toast_ok(format!("Copied {tag}"), window, cx);
                        })),
                ),
        );

    let viewport_content: AnyElement = if let Some(err) = decode_error {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                div()
                    .p_4()
                    .max_w(px(520.))
                    .rounded(px(8.))
                    .bg(hex_color(kd::BG_SIDEBAR))
                    .border_1()
                    .border_color(hex_color(kd::RED))
                    .text_xs()
                    .text_color(hex_color(kd::RED))
                    .child(err),
            )
            .into_any_element()
    } else {
        let base_img = if let Some(img_handle) = decoded_img {
            img(img_handle)
        } else {
            img(path)
        };
        base_img
            .object_fit(ObjectFit::Contain)
            .absolute()
            .left(px(render_pan_x))
            .top(px(render_pan_y))
            .w(px(render_w))
            .h(px(render_h))
            .rounded(px(6.))
            .into_any_element()
    };

    v_flex()
        .size_full()
        .bg(hex_color(kd::BG_DEEP))
        .when(!zen_mode, |this| this.child(header))
        .child(
            div()
                .id(SharedString::from(format!("img-viewport-{tab_id}")))
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .when(!fit && !is_dragging, |this| this.cursor_grab())
                .when(!fit && is_dragging, |this| this.cursor_grabbing())
                .child(vp_tracker)
                .child(viewport_content)
                .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _window, cx| {
                    this.active_pane = side;
                    if let Some(t) = this.find_tab_mut(side, tab_id)
                        && let TabKind::Image {
                            viewport,
                            natural_size,
                            ..
                        } = &mut t.kind
                    {
                        let (bw, bh) = natural_size.unwrap_or(IMG_FALLBACK_SIZE);
                        if viewport.handle_scroll(bw, bh, ev) {
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _window, cx| {
                        this.active_pane = side;
                        if let Some(t) = this.find_tab_mut(side, tab_id)
                            && let TabKind::Image {
                                viewport,
                                natural_size,
                                ..
                            } = &mut t.kind
                        {
                            let (bw, bh) = natural_size.unwrap_or(IMG_FALLBACK_SIZE);
                            if viewport.begin_drag(
                                bw,
                                bh,
                                f32::from(ev.position.x),
                                f32::from(ev.position.y),
                            ) {
                                cx.notify();
                            }
                        }
                    }),
                )
                .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _window, cx| {
                    if let Some(t) = this.find_tab_mut(side, tab_id)
                        && let TabKind::Image {
                            viewport,
                            natural_size,
                            ..
                        } = &mut t.kind
                    {
                        let (bw, bh) = natural_size.unwrap_or(IMG_FALLBACK_SIZE);
                        if viewport.update_drag(
                            bw,
                            bh,
                            f32::from(ev.position.x),
                            f32::from(ev.position.y),
                            ev.pressed_button == Some(MouseButton::Left),
                        ) {
                            cx.notify();
                        }
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _ev: &MouseUpEvent, _window, cx| {
                        if let Some(t) = this.find_tab_mut(side, tab_id)
                            && let TabKind::Image { viewport, .. } = &mut t.kind
                            && viewport.end_drag()
                        {
                            cx.notify();
                        }
                    }),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_fit_centers_small_and_scales_large_images() {
        let (z_small, px_s, py_s) = image_fit_layout(400.0, 300.0, 960.0, 640.0);
        assert!((z_small - 1.0).abs() < 1e-5);
        assert!((px_s - 280.0).abs() < 1e-4);
        assert!((py_s - 170.0).abs() < 1e-4);

        let (z_large, px_l, py_l) = image_fit_layout(2000.0, 1000.0, 1048.0, 648.0);
        assert!((z_large - 0.5).abs() < 1e-5);
        assert!((px_l - 24.0).abs() < 1e-4);
        assert!((py_l - 74.0).abs() < 1e-4);
    }

    #[test]
    fn image_zoom_around_keeps_cursor_anchor_stationary() {
        // 2000x1000 image inside 800x600 viewport, initially zoomed to 1.0x at (-400, -150).
        let base_w = 2000.0;
        let base_h = 1000.0;
        let vp_w = 800.0;
        let vp_h = 600.0;
        let cursor_x = 310.0;
        let cursor_y = 240.0;
        let pan_x = -400.0;
        let pan_y = -150.0;

        let anchor_x_before = (cursor_x - pan_x) / 1.0;
        let anchor_y_before = (cursor_y - pan_y) / 1.0;

        let (nz, nx, ny) = image_zoom_around(
            1.0, false, pan_x, pan_y, base_w, base_h, vp_w, vp_h, cursor_x, cursor_y, 1.5,
        );
        let anchor_x_after = (cursor_x - nx) / nz;
        let anchor_y_after = (cursor_y - ny) / nz;

        assert!((nz - 1.5).abs() < 1e-5);
        assert!((anchor_x_before - anchor_x_after).abs() < 1e-3);
        assert!((anchor_y_before - anchor_y_after).abs() < 1e-3);
    }

    #[test]
    fn image_scroll_handles_vertical_horizontal_and_shift_wheel() {
        let (x1, y1) = image_scroll_pan(1.5, false, -300.0, -300.0, 2000.0, 1600.0, 800.0, 600.0, 0.0, 48.0, false);
        assert!((x1 - (-300.0)).abs() < 1e-4);
        assert!((y1 - (-252.0)).abs() < 1e-4);

        // Shift + vertical wheel (dy) pans horizontally.
        let (x2, y2) = image_scroll_pan(1.5, false, -300.0, -300.0, 2000.0, 1600.0, 800.0, 600.0, 0.0, -48.0, true);
        assert!((x2 - (-348.0)).abs() < 1e-4);
        assert!((y2 - (-300.0)).abs() < 1e-4);

        // Shift + native horizontal delta (dx) also pans horizontally.
        let (x3, y3) = image_scroll_pan(1.5, false, -300.0, -300.0, 2000.0, 1600.0, 800.0, 600.0, 60.0, 0.0, true);
        assert!((x3 - (-240.0)).abs() < 1e-4);
        assert!((y3 - (-300.0)).abs() < 1e-4);
    }
}
