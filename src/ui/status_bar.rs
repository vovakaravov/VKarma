use super::{CodeViewMode, TabKind, VKarmaApp};
use crate::spreadsheet::{CellRange, format_compact_stat};
use crate::theme::{hex_color, kd};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::{Context, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder as _, px};

pub fn render_status_bar(app: &VKarmaApp, cx: &mut Context<VKarmaApp>) -> impl IntoElement {
    let bar_bg = hex_color(kd::BG_DEEP);
    let border = hex_color(kd::BORDER_SUBTLE);
    let fg_muted = hex_color(kd::FG_MUTED);

    let file_info = match app.active_tab_ref() {
        Some(tab) => match &tab.kind {
            TabKind::Markdown {
                word_count,
                char_count,
                view_mode,
                source_mode,
                is_mdx,
                ..
            } => {
                let mode = if *view_mode == crate::config::MdViewMode::Reading {
                    "Read"
                } else if *source_mode {
                    "Source"
                } else if *is_mdx {
                    "MDX Live Preview"
                } else {
                    "Live Preview"
                };
                let read_mins = if *word_count == 0 {
                    0
                } else {
                    (word_count + 219) / 220
                };
                format!(
                    "{} · {word_count} words · ~{read_mins} min · {char_count} chars · {mode}",
                    tab.rel_path
                )
            }
            TabKind::Fountain {
                parsed,
                paper_light,
                ..
            } => {
                let paper = if *paper_light {
                    "Light Script"
                } else {
                    "Dark Script"
                };
                format!(
                    "{} · {} scenes · ~{:.1} pages · {} words · {paper}",
                    tab.rel_path, parsed.scene_count, parsed.estimated_pages, parsed.word_count
                )
            }
            TabKind::Typst {
                compile_ms,
                compiling,
                pages,
                last_error,
                ..
            } => {
                let status = if *compiling {
                    "Compiling…".to_string()
                } else if last_error.is_some() {
                    "Compile Error".to_string()
                } else if let Some(ms) = compile_ms {
                    format!("{}p · {ms}ms", pages.len())
                } else {
                    "Ready".to_string()
                };
                format!("{} · Typst · {status}", tab.rel_path)
            }
            TabKind::Spreadsheet {
                doc,
                active_sheet,
                active_row,
                active_col,
                anchor_row,
                anchor_col,
                ..
            } => {
                let range = CellRange::from_points(*anchor_row, *anchor_col, *active_row, *active_col);
                if range.is_single() {
                    format!(
                        "{} · {} · Cell {}",
                        tab.rel_path,
                        doc.format.label(),
                        range.a1_notation()
                    )
                } else {
                    let st = doc.range_stats(*active_sheet, range);
                    if st.numeric_count > 0 {
                        format!(
                            "{} · {} · {} · Count: {} · Sum: {} · Avg: {}",
                            tab.rel_path,
                            doc.format.label(),
                            range.a1_notation(),
                            st.count,
                            format_compact_stat(st.sum),
                            format_compact_stat(st.avg)
                        )
                    } else {
                        format!(
                            "{} · {} · {} · Count: {}",
                            tab.rel_path,
                            doc.format.label(),
                            range.a1_notation(),
                            st.count
                        )
                    }
                }
            }
            TabKind::Code {
                language,
                soft_wrap,
                data_view,
                ..
            } => {
                let mode = match data_view {
                    CodeViewMode::Code => {
                        if *soft_wrap {
                            "Wrap"
                        } else {
                            "NoWrap"
                        }
                    }
                    CodeViewMode::Tree => "Tree",
                    CodeViewMode::Table => "Table",
                };
                format!("{} · {language} · {mode}", tab.rel_path)
            }
            TabKind::Canvas { view, .. } => {
                format!("{} · Canvas · {}", tab.rel_path, view.read(cx).summary())
            }
            TabKind::Kanban { view, .. } => {
                format!("{} · Kanban · {}", tab.rel_path, view.read(cx).summary())
            }
            TabKind::Subtitle { view, .. } => {
                format!("{} · {}", tab.rel_path, view.read(cx).summary())
            }
            TabKind::Svg { view, .. } => {
                format!("{} · SVG · {}", tab.rel_path, view.read(cx).summary())
            }
            TabKind::Mermaid { view, .. } => {
                format!("{} · Mermaid · {}", tab.rel_path, view.read(cx).summary())
            }
            TabKind::Office {
                doc, file_size_bytes, ..
            } => {
                format!(
                    "{} · {} · {} words · {:.1} KB",
                    tab.rel_path,
                    doc.format.label(),
                    doc.word_count,
                    *file_size_bytes as f64 / 1024.0
                )
            }
            TabKind::Presentation {
                view,
                file_size_bytes,
            } => {
                let pv = view.read(cx);
                format!(
                    "{} · {} · {} · {:.0} KB",
                    tab.rel_path,
                    pv.deck.format.label(),
                    pv.summary(),
                    *file_size_bytes as f64 / 1024.0
                )
            }
            TabKind::Model3d {
                view,
                file_size_bytes,
            } => {
                format!(
                    "{} · {} · {:.1} KB",
                    tab.rel_path,
                    view.read(cx).summary(),
                    *file_size_bytes as f64 / 1024.0
                )
            }
            TabKind::Epub {
                view,
                file_size_bytes,
            } => {
                format!(
                    "{} · EPUB · {} · {:.0} KB",
                    tab.rel_path,
                    view.read(cx).summary(),
                    *file_size_bytes as f64 / 1024.0
                )
            }
            TabKind::Sqlite {
                view,
                file_size_bytes,
            } => {
                format!(
                    "{} · SQLite · {} · {:.1} KB",
                    tab.rel_path,
                    view.read(cx).summary(),
                    *file_size_bytes as f64 / 1024.0
                )
            }
            TabKind::Archive {
                view,
                file_size_bytes,
            } => {
                format!(
                    "{} · {} · {:.1} KB",
                    tab.rel_path,
                    view.read(cx).summary(),
                    *file_size_bytes as f64 / 1024.0
                )
            }
            TabKind::Audio {
                view,
                file_size_bytes,
            } => {
                format!(
                    "{} · {} · {:.1} KB",
                    tab.rel_path,
                    view.read(cx).summary(),
                    *file_size_bytes as f64 / 1024.0
                )
            }
            TabKind::Font {
                view,
                file_size_bytes,
            } => {
                format!(
                    "{} · {} · {:.1} KB",
                    tab.rel_path,
                    view.read(cx).summary(),
                    *file_size_bytes as f64 / 1024.0
                )
            }
            TabKind::Binary { view, .. } => {
                format!("{} · {}", tab.rel_path, view.read(cx).summary())
            }
            TabKind::Image {
                viewport,
                format_label,
                file_size_bytes,
                ..
            } => {
                format!(
                    "{} · {} · {:.1} KB · {}",
                    tab.rel_path,
                    format_label,
                    *file_size_bytes as f64 / 1024.0,
                    viewport.summary_zoom()
                )
            }
            TabKind::Pdf {
                pages,
                total_pages,
                rendering,
                last_error,
                file_size_bytes,
                zoom,
                ..
            } => {
                let kb = *file_size_bytes as f64 / 1024.0;
                let status = if *rendering {
                    "Rendering…".to_string()
                } else if last_error.is_some() {
                    "Render Error".to_string()
                } else if *total_pages > pages.len() {
                    format!("{}/{}p", pages.len(), total_pages)
                } else {
                    format!("{total_pages}p")
                };
                format!(
                    "{} · PDF · {status} · {kb:.1} KB · {}%",
                    tab.rel_path,
                    (zoom * 100.0).round() as i32
                )
            }
        },
        None => format!(
            "Vault: {} files ({} notes)",
            app.vault.all_files.len(),
            app.vault.md_count
        ),
    };

    let saved_info = app
        .active_tab_ref()
        .and_then(|t| {
            if t.dirty {
                Some("Unsaved (Ctrl+S)".to_string())
            } else {
                t.last_saved.as_ref().map(|ts| format!("Saved {ts}"))
            }
        })
        .or_else(|| app.status_toast.clone());

    h_flex()
        .h(px(26.))
        .w_full()
        .px_2()
        .justify_between()
        .items_center()
        .bg(bar_bg)
        .border_t_1()
        .border_color(border)
        .text_xs()
        .text_color(fg_muted)
        .child(
            h_flex()
                .gap_3()
                .min_w_0()
                .child(
                    div()
                        .text_color(hex_color(kd::GREEN))
                        .child(format!("{} notes", app.vault.md_count)),
                )
                .child(div().truncate().child(file_info)),
        )
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .flex_shrink_0()
                .when_some(saved_info, |this, s| {
                    this.child(
                        div()
                            .text_color(if s.starts_with("Unsaved") {
                                hex_color(kd::YELLOW)
                            } else {
                                fg_muted
                            })
                            .child(s),
                    )
                })
                .child(
                    Button::new("status-autosave-btn")
                        .with_variant(if app.config.autosave {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label(if app.config.autosave {
                            "Autosave: ON"
                        } else {
                            "Autosave: OFF"
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.config.autosave = !this.config.autosave;
                            let _ = this.config.save();
                            if this.config.autosave {
                                this.save_all_tabs(window, cx);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("status-zen-btn")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Feather)
                        .label("Zen")
                        .tooltip("Zen Mode — Hide UI, Fullscreen & Book Width (F11)")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_zen_mode(window, cx);
                        })),
                ),
        )
}
