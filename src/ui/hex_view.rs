use crate::formats::archive::format_bytes;
use crate::formats::hex::{ByteClass, ByteInspection, HexDocument, parse_offset_input};
use crate::theme::{accent_alpha, hex_alpha, hex_color, kd};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::{ScrollableElement as _, Scrollbar};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render,
    ScrollStrategy, SharedString, Styled, Subscription, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder as _, px, uniform_list,
};
use std::collections::HashSet;
use std::sync::Arc;

pub struct HexView {
    pub doc: HexDocument,
    shared_bytes: Arc<Vec<u8>>,
    pub bytes_per_row: usize,
    pub little_endian: bool,
    pub selected_offset: usize,
    pub selection_anchor: Option<usize>,
    pub inspector_open: bool,
    pub goto_input: Entity<InputState>,
    pub search_input: Entity<InputState>,
    pub search_hex_mode: bool,
    pub search_matches: Vec<(usize, usize)>,
    pub active_match: usize,
    pub search_error: Option<String>,
    row_scroll: UniformListScrollHandle,
    focus_handle: FocusHandle,
    _subs: Vec<Subscription>,
}

impl Focusable for HexView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl HexView {
    pub fn new(doc: HexDocument, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let goto_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Go offset (0x100)…"));
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Find hex (4d 5a) / text…"));

        let s_goto = cx.subscribe_in(&goto_input, window, |this, inp, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let raw = inp.read(cx).value().to_string();
                this.jump_to_offset_str(&raw, cx);
                this.focus_handle.focus(window, cx);
            }
        });
        let s_search_change = cx.subscribe(&search_input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.run_search(cx);
            }
        });
        let s_search_enter = cx.subscribe_in(&search_input, window, |this, _, event, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.step_match(true, cx);
            }
        });

        let shared_bytes = Arc::new(doc.bytes.clone());
        Self {
            doc,
            shared_bytes,
            bytes_per_row: 16,
            little_endian: true,
            selected_offset: 0,
            selection_anchor: None,
            inspector_open: true,
            goto_input,
            search_input,
            search_hex_mode: true,
            search_matches: Vec::new(),
            active_match: 0,
            search_error: None,
            row_scroll: UniformListScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            _subs: vec![s_goto, s_search_change, s_search_enter],
        }
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(magic) = self.doc.magic_label {
            parts.push(magic.to_string());
        } else {
            parts.push("Binary".to_string());
        }
        parts.push(format_bytes(self.doc.file_size));
        if !self.doc.bytes.is_empty() {
            let abs = self.doc.window_offset + self.selected_offset as u64;
            parts.push(format!("@ 0x{abs:08x}"));
        }
        parts.join(" · ")
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |s, cx| {
            let len = s.value().len();
            s.focus(window, cx);
            if len > 0 {
                s.set_selected_range(0..len, cx);
            }
        });
        cx.notify();
    }

    fn selected_range(&self) -> (usize, usize) {
        if self.doc.bytes.is_empty() {
            return (0, 0);
        }
        let max_idx = self.doc.bytes.len() - 1;
        let head = self.selected_offset.min(max_idx);
        let anchor = self.selection_anchor.unwrap_or(head).min(max_idx);
        (head.min(anchor), head.max(anchor))
    }

    fn row_count(&self) -> usize {
        if self.doc.bytes.is_empty() {
            1
        } else {
            self.doc.bytes.len().div_ceil(self.bytes_per_row)
        }
    }

    fn select_byte(&mut self, index: usize, extend: bool, cx: &mut Context<Self>) {
        if self.doc.bytes.is_empty() {
            return;
        }
        let clamped = index.min(self.doc.bytes.len() - 1);
        if extend {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.selected_offset);
            }
        } else {
            self.selection_anchor = None;
        }
        self.selected_offset = clamped;
        let row = clamped / self.bytes_per_row;
        self.row_scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn jump_to_offset_str(&mut self, raw: &str, cx: &mut Context<Self>) {
        let Some(target) = parse_offset_input(raw) else {
            self.search_error = Some(format!("Invalid offset '{raw}'"));
            cx.notify();
            return;
        };
        if self.doc.file_size == 0 {
            return;
        }
        let clamped_abs = target.min(self.doc.file_size.saturating_sub(1));
        let win_end = self.doc.window_offset + self.doc.bytes.len() as u64;
        if clamped_abs < self.doc.window_offset || clamped_abs >= win_end {
            let align = (clamped_abs / (crate::formats::hex::MAX_IN_MEMORY_BYTES as u64 / 2))
                * (crate::formats::hex::MAX_IN_MEMORY_BYTES as u64 / 2);
            if let Err(err) = self.doc.load_window(align) {
                self.search_error = Some(format!("Load window failed: {err}"));
                cx.notify();
                return;
            }
            self.shared_bytes = Arc::new(self.doc.bytes.clone());
            self.run_search(cx);
        }
        let local = clamped_abs.saturating_sub(self.doc.window_offset) as usize;
        self.search_error = None;
        self.select_byte(local, false, cx);
    }

    fn run_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        if query.trim().is_empty() {
            self.search_matches.clear();
            self.active_match = 0;
            self.search_error = None;
            cx.notify();
            return;
        }
        if self.search_hex_mode {
            match self.doc.search_hex(&query) {
                Ok(hits) => {
                    self.search_matches = hits;
                    self.active_match = 0;
                    self.search_error = None;
                    if let Some(&(off, len)) = self.search_matches.first() {
                        self.select_match_span(off, len);
                    }
                }
                Err(err) => {
                    self.search_matches.clear();
                    self.active_match = 0;
                    self.search_error = Some(err);
                }
            }
        } else {
            self.search_matches = self.doc.search_text(&query, false);
            self.active_match = 0;
            self.search_error = None;
            if let Some(&(off, len)) = self.search_matches.first() {
                self.select_match_span(off, len);
            }
        }
        cx.notify();
    }

    fn select_match_span(&mut self, off: usize, len: usize) {
        if self.doc.bytes.is_empty() {
            return;
        }
        let start = off.min(self.doc.bytes.len() - 1);
        let end = (off + len.saturating_sub(1)).min(self.doc.bytes.len() - 1);
        self.selection_anchor = if end > start { Some(start) } else { None };
        self.selected_offset = end;
        self.row_scroll
            .scroll_to_item(start / self.bytes_per_row, ScrollStrategy::Nearest);
    }

    fn step_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.search_matches.is_empty() {
            return;
        }
        self.active_match = if forward {
            (self.active_match + 1) % self.search_matches.len()
        } else if self.active_match == 0 {
            self.search_matches.len() - 1
        } else {
            self.active_match - 1
        };
        let (off, len) = self.search_matches[self.active_match];
        self.select_match_span(off, len);
        cx.notify();
    }

    fn copy_selected_hex(&self, cx: &mut Context<Self>) {
        if self.doc.bytes.is_empty() {
            return;
        }
        let (lo, hi) = self.selected_range();
        let hex = self.doc.bytes[lo..=hi]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(" ");
        cx.write_to_clipboard(ClipboardItem::new_string(hex));
    }

    fn copy_selected_xxd(&self, cx: &mut Context<Self>) {
        if self.doc.bytes.is_empty() {
            return;
        }
        let (lo, hi) = self.selected_range();
        let (start, end) = if hi == lo {
            let row_start = (lo / self.bytes_per_row) * self.bytes_per_row;
            (
                row_start,
                (row_start + self.bytes_per_row).min(self.doc.bytes.len()),
            )
        } else {
            (lo, hi + 1)
        };
        let xxd = self.doc.format_xxd_range(start, end, self.bytes_per_row);
        cx.write_to_clipboard(ClipboardItem::new_string(xxd));
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_handle.is_focused(window) {
            return;
        }
        let m = ev.keystroke.modifiers;
        let ctrl = m.control || m.platform;
        let shift = m.shift;
        let key = ev.keystroke.key.as_str();
        let cols = self.bytes_per_row as isize;
        let cur = self.selected_offset as isize;
        let len = self.doc.bytes.len() as isize;

        if ctrl && !m.alt && key == "c" {
            cx.stop_propagation();
            self.copy_selected_hex(cx);
            return;
        }
        if len <= 0 {
            return;
        }

        let next = match key {
            "left" if !ctrl && !m.alt => Some((cur - 1).max(0) as usize),
            "right" if !ctrl && !m.alt => Some((cur + 1).min(len - 1) as usize),
            "up" if !ctrl && !m.alt => Some((cur - cols).max(0) as usize),
            "down" if !ctrl && !m.alt => Some((cur + cols).min(len - 1) as usize),
            "pageup" if !ctrl && !m.alt => Some((cur - cols * 20).max(0) as usize),
            "pagedown" if !ctrl && !m.alt => Some((cur + cols * 20).min(len - 1) as usize),
            "home" => {
                if ctrl {
                    Some(0)
                } else {
                    Some(((cur / cols) * cols) as usize)
                }
            }
            "end" => {
                if ctrl {
                    Some((len - 1) as usize)
                } else {
                    Some((((cur / cols) + 1) * cols - 1).min(len - 1) as usize)
                }
            }
            _ => None,
        };

        if let Some(target) = next {
            cx.stop_propagation();
            self.select_byte(target, shift, cx);
        }
    }
}

fn byte_class_color(b: u8, is_selected: bool) -> gpui_kit::Hsla {
    if is_selected {
        return hex_color(kd::FG);
    }
    match ByteClass::classify(b) {
        ByteClass::Null => hex_color(kd::FG_MUTED),
        ByteClass::Whitespace => hex_color(kd::BLUE),
        ByteClass::Ascii => hex_color(kd::GREEN),
        ByteClass::Control => hex_color(kd::YELLOW),
        ByteClass::High => hex_color(kd::ORANGE),
    }
}

impl Render for HexView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mono_font = cx.theme().mono_font_family.clone();
        let cols = self.bytes_per_row;
        let row_count = self.row_count();
        let (sel_lo, sel_hi) = self.selected_range();
        let sel_len = if self.doc.bytes.is_empty() {
            0
        } else {
            sel_hi - sel_lo + 1
        };

        // Precompute highlighted search match byte set only for visible or bounded match spans
        let mut match_bytes: HashSet<usize> = HashSet::new();
        for &(off, mlen) in self.search_matches.iter().take(2000) {
            for k in off..off.saturating_add(mlen) {
                match_bytes.insert(k);
            }
        }
        let match_bytes = std::sync::Arc::new(match_bytes);

        let inspected = ByteInspection::decode(
            &self.doc.bytes,
            self.doc.window_offset,
            self.selected_offset,
            self.little_endian,
        );

        let match_count_text = if self.search_input.read(cx).value().trim().is_empty() {
            String::new()
        } else if self.search_matches.is_empty() {
            "0 / 0".to_string()
        } else {
            format!("{}/{}", self.active_match + 1, self.search_matches.len())
        };

        let toolbar = h_flex()
            .w_full()
            .h(px(38.))
            .px_2p5()
            .gap_1p5()
            .items_center()
            .justify_between()
            .bg(hex_color(kd::BG_SIDEBAR))
            .border_b_1()
            .border_color(hex_color(kd::BORDER_SUBTLE))
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .min_w_0()
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(4.))
                            .bg(accent_alpha(0x28))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(hex_color(kd::ACCENT_HOVER))
                            .child(self.doc.magic_label.unwrap_or("Binary")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(hex_color(kd::FG_MUTED))
                            .child(format_bytes(self.doc.file_size)),
                    )
                    .when(self.doc.is_windowed(), |r| {
                        r.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(hex_color(kd::YELLOW))
                                .child(format!(
                                    "[Window @ 0x{:x}..0x{:x}]",
                                    self.doc.window_offset,
                                    self.doc.window_offset + self.doc.bytes.len() as u64
                                )),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        h_flex()
                            .p_0p5()
                            .rounded(px(5.))
                            .bg(hex_color(kd::BG_DEEP))
                            .border_1()
                            .border_color(hex_color(kd::BORDER_SUBTLE))
                            .gap_0p5()
                            .children([8usize, 16, 32].into_iter().map(|c| {
                                Button::new(SharedString::from(format!("hex-cols-{c}")))
                                    .with_variant(if cols == c {
                                        ButtonVariant::Secondary
                                    } else {
                                        ButtonVariant::Ghost
                                    })
                                    .xsmall()
                                    .label(format!("{c}B"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.bytes_per_row = c;
                                        cx.notify();
                                    }))
                            })),
                    )
                    .child(
                        Button::new("hex-endian")
                            .secondary()
                            .xsmall()
                            .label(if self.little_endian { "LE" } else { "BE" })
                            .tooltip("Toggle Little-Endian / Big-Endian Inspector")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.little_endian = !this.little_endian;
                                cx.notify();
                            })),
                    )
                    .child(div().w(px(124.)).child(Input::new(&self.goto_input).xsmall()))
                    .child(div().w(px(176.)).child(Input::new(&self.search_input).xsmall()))
                    .child(
                        Button::new("hex-search-mode")
                            .secondary()
                            .xsmall()
                            .label(if self.search_hex_mode { "HEX" } else { "TXT" })
                            .tooltip("Toggle Hex Bytes vs Case-Insensitive Text Search")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.search_hex_mode = !this.search_hex_mode;
                                this.run_search(cx);
                            })),
                    )
                    .when(!match_count_text.is_empty(), |r| {
                        r.child(
                            div()
                                .px_1p5()
                                .text_size(px(11.))
                                .text_color(if self.search_matches.is_empty() {
                                    hex_color(kd::RED)
                                } else {
                                    hex_color(kd::FG_SUBTLE)
                                })
                                .child(match_count_text),
                        )
                    })
                    .child(
                        Button::new("hex-prev")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ChevronUp)
                            .disabled(self.search_matches.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.step_match(false, cx))),
                    )
                    .child(
                        Button::new("hex-next")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ChevronDown)
                            .disabled(self.search_matches.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.step_match(true, cx))),
                    )
                    .child(
                        Button::new("hex-copy")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Copy)
                            .label("Hex")
                            .tooltip("Copy Selected Hex Bytes (Ctrl+C)")
                            .on_click(cx.listener(|this, _, _, cx| this.copy_selected_hex(cx))),
                    )
                    .child(
                        Button::new("hex-copy-xxd")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Code)
                            .label("xxd")
                            .tooltip("Copy Selected Row/Range as xxd Dump")
                            .on_click(cx.listener(|this, _, _, cx| this.copy_selected_xxd(cx))),
                    )
                    .child(
                        Button::new("hex-toggle-inspector")
                            .with_variant(if self.inspector_open {
                                ButtonVariant::Secondary
                            } else {
                                ButtonVariant::Ghost
                            })
                            .xsmall()
                            .icon(IconName::PanelRight)
                            .tooltip("Toggle Byte Inspector")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inspector_open = !this.inspector_open;
                                cx.notify();
                            })),
                    ),
            );

        let header_row = h_flex()
            .h(px(26.))
            .w_full()
            .px_3()
            .gap_3()
            .items_center()
            .bg(hex_color(kd::BG_DEEP))
            .border_b_1()
            .border_color(hex_color(kd::BORDER_SUBTLE))
            .font_family(mono_font.clone())
            .text_size(px(11.))
            .text_color(hex_color(kd::FG_MUTED))
            .child(div().w(px(76.)).flex_shrink_0().child("Offset"))
            .child(
                h_flex()
                    .flex_1()
                    .gap_1()
                    .children((0..cols).map(|c| {
                        div()
                            .w(px(21.))
                            .mr(if (c + 1) % 8 == 0 && c + 1 < cols {
                                px(8.)
                            } else {
                                px(0.)
                            })
                            .text_center()
                            .child(format!("{c:02X}"))
                    })),
            )
            .child(div().w(px((cols as f32 * 8.2 + 16.0).max(80.0))).child("ASCII"));

        let ent = cx.entity();
        let bytes_snapshot = Arc::clone(&self.shared_bytes);
        let bytes_len = bytes_snapshot.len();
        let base_offset = self.doc.window_offset;
        let head_offset = self.selected_offset;
        let mono_for_list = mono_font.clone();
        let hex_rows = if bytes_len == 0 {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(hex_color(kd::FG_MUTED))
                .child("Empty file (0 bytes).")
                .into_any_element()
        } else {
            let match_ref = match_bytes.clone();
            let list = uniform_list(
                SharedString::from(format!("hex-rows-{:?}", cx.entity_id())),
                row_count,
                move |range, _, _| {
                    range
                        .map(|row_ix| {
                            let start = row_ix * cols;
                            let end = (start + cols).min(bytes_len);
                            let abs_off = base_offset + start as u64;
                            let row_has_sel = start <= sel_hi && end > sel_lo;

                            let mut hex_cells = Vec::with_capacity(cols);
                            let mut ascii_cells = Vec::with_capacity(cols);

                            for col_ix in 0..cols {
                                let byte_ix = start + col_ix;
                                let extra_gap = if (col_ix + 1) % 8 == 0 && col_ix + 1 < cols {
                                    px(8.)
                                } else {
                                    px(0.)
                                };
                                if let Some(&b) = bytes_snapshot.get(byte_ix) {
                                    let is_head = byte_ix == head_offset;
                                    let is_sel = byte_ix >= sel_lo && byte_ix <= sel_hi;
                                    let is_match = match_ref.contains(&byte_ix);
                                    let bg = if is_head {
                                        hex_color(kd::ACCENT)
                                    } else if is_sel {
                                        accent_alpha(0x36)
                                    } else if is_match {
                                        hex_alpha(0xc4b28a38)
                                    } else {
                                        gpui_kit::transparent_black()
                                    };
                                    let fg = if is_head {
                                        hex_color(kd::BG_MAIN)
                                    } else {
                                        byte_class_color(b, is_sel)
                                    };
                                    let e1 = ent.clone();
                                    hex_cells.push(
                                        div()
                                            .id(SharedString::from(format!("hb-{byte_ix}")))
                                            .w(px(21.))
                                            .h(px(20.))
                                            .mr(extra_gap)
                                            .rounded(px(3.))
                                            .cursor_pointer()
                                            .bg(bg)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(fg)
                                            .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                                                cx.stop_propagation();
                                                e1.update(cx, |this, cx| {
                                                    this.focus_handle.focus(window, cx);
                                                    this.select_byte(byte_ix, ev.modifiers.shift, cx);
                                                });
                                            })
                                            .child(format!("{b:02x}"))
                                            .into_any_element(),
                                    );

                                    let ch = if b.is_ascii_graphic() || b == b' ' {
                                        (b as char).to_string()
                                    } else {
                                        ".".to_string()
                                    };
                                    let e2 = ent.clone();
                                    ascii_cells.push(
                                        div()
                                            .id(SharedString::from(format!("ha-{byte_ix}")))
                                            .w(px(8.2))
                                            .h(px(20.))
                                            .cursor_pointer()
                                            .bg(if is_head {
                                                hex_color(kd::ACCENT)
                                            } else if is_sel {
                                                accent_alpha(0x36)
                                            } else if is_match {
                                                hex_alpha(0xc4b28a38)
                                            } else {
                                                gpui_kit::transparent_black()
                                            })
                                            .text_color(if is_head {
                                                hex_color(kd::BG_MAIN)
                                            } else if b.is_ascii_graphic() {
                                                hex_color(kd::FG)
                                            } else {
                                                hex_color(kd::FG_MUTED)
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                                                cx.stop_propagation();
                                                e2.update(cx, |this, cx| {
                                                    this.focus_handle.focus(window, cx);
                                                    this.select_byte(byte_ix, ev.modifiers.shift, cx);
                                                });
                                            })
                                            .child(ch)
                                            .into_any_element(),
                                    );
                                } else {
                                    hex_cells.push(
                                        div().w(px(21.)).h(px(20.)).mr(extra_gap).into_any_element(),
                                    );
                                }
                            }

                            h_flex()
                                .id(SharedString::from(format!("hrow-{row_ix}")))
                                .w_full()
                                .h(px(22.))
                                .px_3()
                                .gap_3()
                                .items_center()
                                .font_family(mono_for_list.clone())
                                .text_size(px(12.))
                                .bg(if row_has_sel {
                                    hex_alpha(0x28262b66)
                                } else if row_ix % 2 == 1 {
                                    hex_alpha(0x1e1c2055)
                                } else {
                                    gpui_kit::transparent_black()
                                })
                                .child(
                                    div()
                                        .w(px(76.))
                                        .flex_shrink_0()
                                        .text_color(if row_has_sel {
                                            hex_color(kd::ACCENT_HOVER)
                                        } else {
                                            hex_color(kd::FG_MUTED)
                                        })
                                        .child(format!("{abs_off:08x}")),
                                )
                                .child(h_flex().flex_1().gap_1().children(hex_cells))
                                .child(
                                    h_flex()
                                        .w(px((cols as f32 * 8.2 + 16.0).max(80.0)))
                                        .flex_shrink_0()
                                        .pl_1()
                                        .border_l_1()
                                        .border_color(hex_color(kd::BORDER_SUBTLE))
                                        .children(ascii_cells),
                                )
                        })
                        .collect()
                },
            )
            .track_scroll(&self.row_scroll)
            .size_full();

            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(list)
                .child(Scrollbar::vertical(&self.row_scroll))
                .into_any_element()
        };

        let inspector_panel = if self.inspector_open {
            let mut rows_kv: Vec<(&'static str, String)> = Vec::new();
            if let Some(info) = inspected {
                rows_kv.push(("Offset", format!("0x{:08X} ({})", info.offset, info.offset)));
                rows_kv.push(("Selected", format!("{sel_len} B")));
                rows_kv.push(("Hex", format!("0x{:02X}", info.byte)));
                rows_kv.push(("Binary", info.binary));
                rows_kv.push(("Octal", format!("0o{}", info.octal)));
                rows_kv.push(("ASCII", info.ascii_repr));
                rows_kv.push(("UTF-8", info.utf8_char.unwrap_or_else(|| "—".into())));
                rows_kv.push(("uint8", format!("{}", info.byte)));
                rows_kv.push(("int8", format!("{}", info.signed_i8)));
                rows_kv.push((
                    "uint16",
                    info.u16_val.map_or_else(|| "—".into(), |v| format!("{v} (0x{v:04X})")),
                ));
                rows_kv.push((
                    "int16",
                    info.i16_val.map_or_else(|| "—".into(), |v| format!("{v}")),
                ));
                rows_kv.push((
                    "uint32",
                    info.u32_val.map_or_else(|| "—".into(), |v| format!("{v} (0x{v:08X})")),
                ));
                rows_kv.push((
                    "int32",
                    info.i32_val.map_or_else(|| "—".into(), |v| format!("{v}")),
                ));
                rows_kv.push((
                    "uint64",
                    info.u64_val.map_or_else(|| "—".into(), |v| format!("{v}")),
                ));
                rows_kv.push((
                    "int64",
                    info.i64_val.map_or_else(|| "—".into(), |v| format!("{v}")),
                ));
                rows_kv.push(("float32", info.f32_val.unwrap_or_else(|| "—".into())));
                rows_kv.push(("float64", info.f64_val.unwrap_or_else(|| "—".into())));
            }

            Some(
                v_flex()
                    .id(SharedString::from(format!("hex-insp-{:?}", cx.entity_id())))
                    .w(px(264.))
                    .h_full()
                    .flex_shrink_0()
                    .bg(hex_color(kd::BG_SIDEBAR))
                    .border_l_1()
                    .border_color(hex_color(kd::BORDER_SUBTLE))
                    .p_3()
                    .gap_2()
                    .overflow_y_scrollbar()
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(hex_color(kd::ACCENT_HOVER))
                                    .child("Data Inspector"),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .rounded(px(4.))
                                    .bg(hex_color(kd::BG_PANEL))
                                    .text_size(px(10.))
                                    .text_color(hex_color(kd::FG_SUBTLE))
                                    .child(if self.little_endian { "Little-Endian" } else { "Big-Endian" }),
                            ),
                    )
                    .children(rows_kv.into_iter().map(|(label, val)| {
                        h_flex()
                            .w_full()
                            .py_0p5()
                            .border_b_1()
                            .border_color(hex_alpha(0x2b283080))
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(hex_color(kd::FG_MUTED))
                                    .child(label),
                            )
                            .child(
                                div()
                                    .font_family(mono_font.clone())
                                    .text_size(px(11.))
                                    .text_color(hex_color(kd::FG))
                                    .truncate()
                                    .child(val),
                            )
                    }))
                    .child(
                        v_flex()
                            .mt_2()
                            .pt_2()
                            .border_t_1()
                            .border_color(hex_color(kd::BORDER_SUBTLE))
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(hex_color(kd::FG_SUBTLE))
                                    .child("Byte Distribution"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(hex_color(kd::FG_MUTED))
                                    .child(format!(
                                        "00 NULL: {} · ASCII: {} · ≥80: {}",
                                        self.doc.null_count, self.doc.ascii_count, self.doc.high_count
                                    )),
                            ),
                    ),
            )
        } else {
            None
        };

        v_flex()
            .id(SharedString::from(format!("hex-view-{:?}", cx.entity_id())))
            .size_full()
            .bg(hex_color(kd::BG_MAIN))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.handle_key_down(ev, window, cx);
            }))
            .child(toolbar)
            .when_some(self.search_error.clone(), |this, err| {
                this.child(
                    div()
                        .w_full()
                        .px_3()
                        .py_1()
                        .bg(hex_alpha(0xc4746e22))
                        .border_b_1()
                        .border_color(hex_color(kd::RED))
                        .text_xs()
                        .text_color(hex_color(kd::RED))
                        .child(err),
                )
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(header_row)
                            .child(hex_rows),
                    )
                    .when_some(inspector_panel, |this, panel| this.child(panel)),
            )
    }
}
