use super::find_bar::{FIND_INPUT_W, find_count_badge, floating_find_card};
use super::{PaneSide, TabKind, VKarmaApp};
use crate::formats::pptx::{
    PresentationDeck, ShapeKind, Slide, SlideBackground, SlideElement, SlideParagraph, SlideRun,
    TextAlign,
};
use crate::theme::{hex_alpha, hex_color, kd};
use crate::vault::{OutlineHeading, find_all_byte_ranges};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, FontStyle,
    FontWeight, HighlightStyle, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    ObjectFit, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled, StyledImage as _, StyledText, Subscription, UnderlineStyle, Window, div, img, point,
    prelude::FluentBuilder as _, px,
};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
enum PptxFindTarget {
    ElementParagraph(usize, usize),
    TableCell(usize, usize, usize),
    Notes,
}

#[derive(Debug, Clone)]
struct PptxFindMatch {
    slide_idx: usize,
    target: PptxFindTarget,
    range: Range<usize>,
}

fn next_available_export_path(src: &Path, ext: &str) -> PathBuf {
    let base = src.with_extension(ext);
    if !base.exists() {
        return base;
    }
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("exported");
    let parent = src.parent().unwrap_or_else(|| Path::new("."));
    for i in 1..1000 {
        let cand = parent.join(format!("{stem}-{i}.{ext}"));
        if !cand.exists() {
            return cand;
        }
    }
    base
}

fn clamp_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn is_dark_rgb(rgb: u32) -> bool {
    let r = ((rgb >> 16) & 0xff) as f32;
    let g = ((rgb >> 8) & 0xff) as f32;
    let b = (rgb & 0xff) as f32;
    0.299 * r + 0.587 * g + 0.114 * b < 140.0
}

fn effective_slide_bg_rgb(bg: &SlideBackground) -> u32 {
    match bg {
        SlideBackground::Solid(rgb) => *rgb,
        SlideBackground::Image(_) => 0x1a1a1a,
        SlideBackground::Default => 0xffffff,
    }
}

fn paragraph_text_and_run_ranges(p: &SlideParagraph) -> (String, Vec<(Range<usize>, &SlideRun)>) {
    let mut text = String::new();
    if let Some(b) = &p.bullet {
        text.push_str(b);
        text.push(' ');
    }
    let mut run_ranges = Vec::with_capacity(p.runs.len());
    for run in &p.runs {
        let start = text.len();
        text.push_str(&run.text);
        let end = text.len();
        if start < end {
            run_ranges.push((start..end, run));
        }
    }
    (text, run_ranges)
}

fn build_paragraph_highlights(
    text: &str,
    run_ranges: &[(Range<usize>, &SlideRun)],
    matches: &[Range<usize>],
    active_match_rel: Option<usize>,
    default_fg: u32,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut pts = Vec::with_capacity((run_ranges.len() + matches.len() + 1) * 2);
    let mut push_range = |r: &Range<usize>| {
        let a = clamp_char_boundary(text, r.start);
        let b = clamp_char_boundary(text, r.end);
        if a < b {
            pts.push(a);
            pts.push(b);
        }
    };
    for (r, _) in run_ranges {
        push_range(r);
    }
    for m in matches {
        push_range(m);
    }
    if pts.len() < 2 {
        return Vec::new();
    }
    pts.sort_unstable();
    pts.dedup();

    let mut out: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a >= b {
            continue;
        }
        let base_run = run_ranges
            .iter()
            .find(|(r, _)| {
                let rs = clamp_char_boundary(text, r.start);
                let re = clamp_char_boundary(text, r.end);
                rs <= a && re >= b
            })
            .map(|(_, run)| *run);

        let match_ix = matches.iter().position(|r| {
            let rs = clamp_char_boundary(text, r.start);
            let re = clamp_char_boundary(text, r.end);
            rs <= a && re >= b
        });

        let mut style = HighlightStyle::default();
        if let Some(run) = base_run {
            let fg_rgb = run.color.unwrap_or(default_fg);
            if fg_rgb != default_fg {
                style.color = Some(hex_color(fg_rgb));
            }
            if run.bold {
                style.font_weight = Some(FontWeight::BOLD);
            }
            if run.italic {
                style.font_style = Some(FontStyle::Italic);
            }
            if run.underline {
                style.underline = Some(UnderlineStyle {
                    thickness: px(1.),
                    color: None,
                    wavy: false,
                });
            }
        }
        if let Some(ix) = match_ix {
            style.background_color = Some(if active_match_rel == Some(ix) {
                hex_alpha(0xe8a84999)
            } else {
                hex_alpha(0xc4b28a52)
            });
        }
        if style == HighlightStyle::default() {
            continue;
        }
        if let Some((last_r, last_s)) = out.last_mut()
            && last_r.end == a
            && *last_s == style
        {
            last_r.end = b;
        } else {
            out.push((a..b, style));
        }
    }
    out
}

fn build_plain_find_highlights(
    text: &str,
    matches: &[Range<usize>],
    active_rel: Option<usize>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut out: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for (ix, m) in matches.iter().enumerate() {
        let a = clamp_char_boundary(text, m.start);
        let b = clamp_char_boundary(text, m.end);
        if a >= b {
            continue;
        }
        if out.last().is_some_and(|(prev, _)| prev.end > a) {
            continue;
        }
        let mut style = HighlightStyle::default();
        style.background_color = Some(if active_rel == Some(ix) {
            hex_alpha(0xe8a84999)
        } else {
            hex_alpha(0xc4b28a52)
        });
        out.push((a..b, style));
    }
    out
}

pub struct PptxView {
    pub path: PathBuf,
    pub deck: PresentationDeck,
    pub slide_idx: usize,
    pub zoom: f32,
    pub show_rail: bool,
    pub show_notes: bool,
    pub presenting: bool,
    focus_handle: FocusHandle,
    stage_scroll: ScrollHandle,
    rail_scroll: ScrollHandle,
    notes_scroll: ScrollHandle,
    find_open: bool,
    find_case_sensitive: bool,
    find_input: Entity<InputState>,
    _find_sub: Subscription,
    find_query: String,
    find_matches: Vec<PptxFindMatch>,
    find_active: usize,
    find_needs_focus: bool,
}

impl Focusable for PptxView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl PptxView {
    pub fn new(
        path: PathBuf,
        deck: PresentationDeck,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let has_any_notes = deck.slides.iter().any(|s| !s.notes.trim().is_empty());
        let find_input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in slides…"));
        let _find_sub = cx.subscribe(&find_input, |this, state, event, cx| match event {
            InputEvent::Change => {
                this.find_query = state.read(cx).value().to_string();
                this.recompute_find(true);
                cx.notify();
            }
            InputEvent::PressEnter {
                secondary, shift, ..
            } => {
                this.step_find(!(*shift || *secondary));
                cx.notify();
            }
            _ => {}
        });

        Self {
            path,
            deck,
            slide_idx: 0,
            zoom: 1.0,
            show_rail: true,
            show_notes: has_any_notes,
            presenting: false,
            focus_handle: cx.focus_handle(),
            stage_scroll: ScrollHandle::new(),
            rail_scroll: ScrollHandle::new(),
            notes_scroll: ScrollHandle::new(),
            find_open: false,
            find_case_sensitive: false,
            find_input,
            _find_sub,
            find_query: String::new(),
            find_matches: Vec::new(),
            find_active: 0,
            find_needs_focus: false,
        }
    }

    pub fn relocate_deck(&mut self, new_path: PathBuf) {
        self.path = new_path;
    }

    pub fn outline_headings(&self) -> Vec<OutlineHeading> {
        self.deck.outline_headings()
    }

    pub fn summary(&self) -> String {
        let total = self.deck.slides.len().max(1);
        let cur = (self.slide_idx + 1).min(total);
        format!("Slide {cur} / {total} · {} words", self.deck.word_count)
    }

    pub fn go_to_slide(&mut self, idx: usize, cx: &mut Context<Self>) {
        if self.deck.slides.is_empty() {
            return;
        }
        self.slide_idx = idx.min(self.deck.slides.len() - 1);
        self.stage_scroll.set_offset(point(px(0.), px(0.)));
        self.notes_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    pub fn prev_slide(&mut self, cx: &mut Context<Self>) {
        if self.slide_idx > 0 {
            self.go_to_slide(self.slide_idx - 1, cx);
        }
    }

    pub fn next_slide(&mut self, cx: &mut Context<Self>) {
        if self.slide_idx + 1 < self.deck.slides.len() {
            self.go_to_slide(self.slide_idx + 1, cx);
        }
    }

    pub fn set_zoom(&mut self, next: f32, cx: &mut Context<Self>) {
        self.zoom = next.clamp(0.4, 2.2);
        cx.notify();
    }

    pub fn toggle_rail(&mut self, cx: &mut Context<Self>) {
        self.show_rail = !self.show_rail;
        cx.notify();
    }

    pub fn toggle_notes(&mut self, cx: &mut Context<Self>) {
        self.show_notes = !self.show_notes;
        cx.notify();
    }

    pub fn toggle_presenting(&mut self, cx: &mut Context<Self>) {
        self.presenting = !self.presenting;
        self.stage_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_open = true;
        self.find_needs_focus = true;
        let query_len = self.find_input.read(cx).value().len();
        self.find_input.update(cx, |s, cx| {
            s.focus(window, cx);
            if query_len > 0 {
                s.set_selected_range(0..query_len, cx);
            }
        });
        cx.notify();
    }

    pub fn close_find(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.find_open = false;
        self.find_needs_focus = false;
        if let Some(win) = window {
            self.focus_handle.focus(win, cx);
        }
        cx.notify();
    }

    pub fn is_find_open(&self) -> bool {
        self.find_open
    }

    fn clear_find_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_query.clear();
        self.find_matches.clear();
        self.find_active = 0;
        self.find_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    fn toggle_find_case(&mut self, cx: &mut Context<Self>) {
        self.find_case_sensitive = !self.find_case_sensitive;
        self.recompute_find(true);
        cx.notify();
    }

    fn recompute_find(&mut self, jump_to_match: bool) {
        self.find_matches.clear();
        self.find_active = 0;
        let query = self.find_query.trim();
        if query.is_empty() {
            return;
        }
        for (slide_idx, slide) in self.deck.slides.iter().enumerate() {
            for (el_ix, el) in slide.elements.iter().enumerate() {
                match el {
                    SlideElement::Shape { paragraphs, .. } => {
                        for (p_ix, p) in paragraphs.iter().enumerate() {
                            let (txt, _) = paragraph_text_and_run_ranges(p);
                            for range in find_all_byte_ranges(&txt, query, self.find_case_sensitive)
                            {
                                self.find_matches.push(PptxFindMatch {
                                    slide_idx,
                                    target: PptxFindTarget::ElementParagraph(el_ix, p_ix),
                                    range,
                                });
                            }
                        }
                    }
                    SlideElement::Table { rows, .. } => {
                        for (r_ix, row) in rows.iter().enumerate() {
                            for (c_ix, cell) in row.iter().enumerate() {
                                for range in
                                    find_all_byte_ranges(cell, query, self.find_case_sensitive)
                                {
                                    self.find_matches.push(PptxFindMatch {
                                        slide_idx,
                                        target: PptxFindTarget::TableCell(el_ix, r_ix, c_ix),
                                        range,
                                    });
                                }
                            }
                        }
                    }
                    SlideElement::Picture { .. } => {}
                }
            }
            if !slide.notes.trim().is_empty() {
                for range in find_all_byte_ranges(&slide.notes, query, self.find_case_sensitive) {
                    self.find_matches.push(PptxFindMatch {
                        slide_idx,
                        target: PptxFindTarget::Notes,
                        range,
                    });
                }
            }
        }
        if !self.find_matches.is_empty() && jump_to_match {
            if let Some(pos) = self
                .find_matches
                .iter()
                .position(|m| m.slide_idx >= self.slide_idx)
            {
                self.find_active = pos;
            }
            let target_slide = self.find_matches[self.find_active].slide_idx;
            if target_slide != self.slide_idx {
                self.slide_idx = target_slide;
                self.stage_scroll.set_offset(point(px(0.), px(0.)));
            }
            if matches!(
                self.find_matches[self.find_active].target,
                PptxFindTarget::Notes
            ) {
                self.show_notes = true;
            }
        }
    }

    fn step_find(&mut self, forward: bool) {
        if self.find_matches.is_empty() {
            return;
        }
        let n = self.find_matches.len();
        self.find_active = if forward {
            (self.find_active + 1) % n
        } else if self.find_active == 0 {
            n - 1
        } else {
            self.find_active - 1
        };
        let m = &self.find_matches[self.find_active];
        if m.slide_idx != self.slide_idx {
            self.slide_idx = m.slide_idx;
            self.stage_scroll.set_offset(point(px(0.), px(0.)));
        }
        if matches!(m.target, PptxFindTarget::Notes) {
            self.show_notes = true;
        }
    }

    fn collect_target_matches(
        &self,
        slide_idx: usize,
        target: &PptxFindTarget,
    ) -> (Vec<Range<usize>>, Option<usize>) {
        let mut ranges = Vec::new();
        let mut active_rel = None;
        for (ix, m) in self.find_matches.iter().enumerate() {
            if m.slide_idx == slide_idx && &m.target == target {
                if ix == self.find_active {
                    active_rel = Some(ranges.len());
                }
                ranges.push(m.range.clone());
            }
        }
        (ranges, active_rel)
    }

    fn render_find_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let total = self.find_matches.len();
        let query_non_empty = !self.find_query.is_empty();
        let trimmed_non_empty = !self.find_query.trim().is_empty();
        let count_text = if !trimmed_non_empty {
            String::new()
        } else if total == 0 {
            "0 / 0".to_string()
        } else {
            let s_num = self.find_matches[self.find_active].slide_idx + 1;
            format!("{} / {} · S{s_num}", self.find_active + 1, total)
        };

        let clear_btn = Button::new(SharedString::from(format!(
            "pptx-find-x-{:?}",
            cx.entity_id()
        )))
        .text()
        .xsmall()
        .tab_stop(false)
        .icon(IconName::Close)
        .tooltip("Clear")
        .on_click(cx.listener(|this, _, window, cx| {
            this.clear_find_query(window, cx);
        }));

        floating_find_card(SharedString::from(format!(
            "pptx-find-card-{:?}",
            cx.entity_id()
        )))
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
            if ev.keystroke.key.as_str() == "escape" {
                cx.stop_propagation();
                this.close_find(Some(window), cx);
            } else if ev.keystroke.key.as_str() == "f3" {
                cx.stop_propagation();
                this.step_find(!ev.keystroke.modifiers.shift);
                cx.notify();
            }
        }))
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    div().w(px(FIND_INPUT_W)).child(
                        Input::new(&self.find_input)
                            .xsmall()
                            .when(query_non_empty, |i| i.suffix(clear_btn)),
                    ),
                )
                .child(find_count_badge(count_text, trimmed_non_empty && total == 0))
                .child(
                    Button::new(SharedString::from(format!(
                        "pptx-find-case-{:?}",
                        cx.entity_id()
                    )))
                    .with_variant(if self.find_case_sensitive {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Ghost
                    })
                    .xsmall()
                    .tab_stop(false)
                    .label("Aa")
                    .tooltip("Match Case")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_find_case(cx);
                    })),
                )
                .child(
                    Button::new(SharedString::from(format!(
                        "pptx-find-prev-{:?}",
                        cx.entity_id()
                    )))
                    .ghost()
                    .xsmall()
                    .tab_stop(false)
                    .icon(IconName::ChevronUp)
                    .disabled(total == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.step_find(false);
                        cx.notify();
                    })),
                )
                .child(
                    Button::new(SharedString::from(format!(
                        "pptx-find-next-{:?}",
                        cx.entity_id()
                    )))
                    .ghost()
                    .xsmall()
                    .tab_stop(false)
                    .icon(IconName::ChevronDown)
                    .disabled(total == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.step_find(true);
                        cx.notify();
                    })),
                )
                .child(
                    Button::new(SharedString::from(format!(
                        "pptx-find-close-{:?}",
                        cx.entity_id()
                    )))
                    .ghost()
                    .xsmall()
                    .tab_stop(false)
                    .icon(IconName::Close)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_find(Some(window), cx);
                    })),
                ),
        )
        .into_any_element()
    }

    fn render_slide_canvas(&self, slide: &Slide, slide_w: f32, slide_h: f32) -> AnyElement {
        let scale = (slide_w / self.deck.slide_width_pt.max(1.0)).max(0.25);
        let slide_bg_rgb = effective_slide_bg_rgb(&slide.background);

        let mut canvas = div()
            .relative()
            .flex_shrink_0()
            .w(px(slide_w))
            .h(px(slide_h))
            .overflow_hidden()
            .rounded(px(4.))
            .border_1()
            .border_color(hex_color(kd::BORDER))
            .shadow_md();

        match &slide.background {
            SlideBackground::Default => {
                canvas = canvas.bg(hex_color(0xffffff));
            }
            SlideBackground::Solid(rgb) => {
                canvas = canvas.bg(hex_color(*rgb));
            }
            SlideBackground::Image(bg_img) => {
                canvas = canvas.bg(hex_color(0x1a1a1a)).child(
                    img(Arc::clone(bg_img))
                        .absolute()
                        .left_0()
                        .top_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                );
            }
        }

        for (el_ix, el) in slide.elements.iter().enumerate() {
            let (rect, node) = match el {
                SlideElement::Shape {
                    rect,
                    kind,
                    fill,
                    stroke,
                    paragraphs,
                } => {
                    let eff_bg = fill.unwrap_or(slide_bg_rgb);
                    let default_fg_rgb = if is_dark_rgb(eff_bg) {
                        0xf5f5f5
                    } else {
                        0x1a1a1a
                    };

                    let mut box_div = div()
                        .absolute()
                        .left(px(rect.x * slide_w))
                        .top(px(rect.y * slide_h))
                        .w(px((rect.w * slide_w).max(2.0)))
                        .h(px((rect.h * slide_h).max(2.0)))
                        .overflow_hidden();

                    if *kind == ShapeKind::Line {
                        let (line_rgb, stroke_pt) = stroke.unwrap_or((default_fg_rgb, 1.5));
                        let thickness = (stroke_pt * scale).clamp(1.0, 6.0);
                        box_div = box_div.flex().items_center().child(
                            div()
                                .w_full()
                                .h(px(thickness))
                                .bg(hex_color(line_rgb)),
                        );
                    } else {
                        if let Some(fill_rgb) = fill {
                            box_div = box_div.bg(hex_color(*fill_rgb));
                        }
                        match kind {
                            ShapeKind::RoundRect => {
                                box_div = box_div.rounded(px((8.0 * scale).clamp(4.0, 18.0)));
                            }
                            ShapeKind::Ellipse => {
                                box_div = box_div.rounded_full();
                            }
                            ShapeKind::Rect | ShapeKind::Line | ShapeKind::Other => {}
                        }
                        if let Some((stroke_rgb, stroke_pt)) = stroke {
                            let _ = stroke_pt;
                            box_div = box_div.border_1().border_color(hex_color(*stroke_rgb));
                        }
                        let pad = (6.0 * scale).clamp(3.0, 14.0);
                        let inner = v_flex()
                            .size_full()
                            .p(px(pad))
                            .gap(px((4.0 * scale).clamp(2.0, 8.0)))
                            .children(paragraphs.iter().enumerate().map(|(p_ix, p)| {
                                let (text, run_ranges) = paragraph_text_and_run_ranges(p);
                                let first_pt = p
                                    .runs
                                    .iter()
                                    .find_map(|r| r.font_size_pt)
                                    .unwrap_or(16.0);
                                let font_px = (first_pt * scale).clamp(8.0, 96.0);
                                let indent_px = (p.level as f32) * 14.0 * scale;
                                let (matches, active_rel) = self.collect_target_matches(
                                    slide.index,
                                    &PptxFindTarget::ElementParagraph(el_ix, p_ix),
                                );
                                let highlights = build_paragraph_highlights(
                                    &text,
                                    &run_ranges,
                                    &matches,
                                    active_rel,
                                    default_fg_rgb,
                                );

                                let styled = if highlights.is_empty() {
                                    StyledText::new(text).into_any_element()
                                } else {
                                    StyledText::new(text)
                                        .with_highlights(highlights)
                                        .into_any_element()
                                };

                                let mut p_div = div()
                                    .w_full()
                                    .pl(px(indent_px))
                                    .text_size(px(font_px))
                                    .line_height(px(font_px * 1.3))
                                    .text_color(hex_color(default_fg_rgb));

                                p_div = match p.align {
                                    TextAlign::Left => p_div.text_left(),
                                    TextAlign::Center => p_div.text_center(),
                                    TextAlign::Right => p_div.text_right(),
                                };
                                p_div.child(styled)
                            }));
                        box_div = box_div.child(inner);
                    }
                    (rect, box_div.into_any_element())
                }
                SlideElement::Picture { rect, image, .. } => {
                    let pic = div()
                        .absolute()
                        .left(px(rect.x * slide_w))
                        .top(px(rect.y * slide_h))
                        .w(px((rect.w * slide_w).max(8.0)))
                        .h(px((rect.h * slide_h).max(8.0)))
                        .overflow_hidden()
                        .child(img(Arc::clone(image)).size_full().object_fit(ObjectFit::Contain))
                        .into_any_element();
                    (rect, pic)
                }
                SlideElement::Table { rect, rows } => {
                    let dark_slide = is_dark_rgb(slide_bg_rgb);
                    let cell_fg = hex_color(if dark_slide { 0xf5f5f5 } else { 0x1a1a1a });
                    let grid_border = hex_color(if dark_slide { 0x45475a } else { 0xc9ccd6 });
                    let header_bg = hex_color(if dark_slide { 0x2b2d3b } else { 0xeceef4 });
                    let cell_font = (13.0 * scale).clamp(8.0, 24.0);

                    let tbl = v_flex()
                        .absolute()
                        .left(px(rect.x * slide_w))
                        .top(px(rect.y * slide_h))
                        .w(px((rect.w * slide_w).max(24.0)))
                        .h(px((rect.h * slide_h).max(20.0)))
                        .overflow_hidden()
                        .border_1()
                        .border_color(grid_border)
                        .rounded(px(3.))
                        .children(rows.iter().enumerate().map(|(r_ix, row)| {
                            h_flex()
                                .w_full()
                                .flex_1()
                                .when(r_ix == 0, |r| r.bg(header_bg))
                                .when(r_ix > 0, |r| r.border_t_1().border_color(grid_border))
                                .children(row.iter().enumerate().map(|(c_ix, cell)| {
                                    let (matches, active_rel) = self.collect_target_matches(
                                        slide.index,
                                        &PptxFindTarget::TableCell(el_ix, r_ix, c_ix),
                                    );
                                    let hl = build_plain_find_highlights(cell, &matches, active_rel);
                                    let cell_text = if hl.is_empty() {
                                        StyledText::new(cell.clone()).into_any_element()
                                    } else {
                                        StyledText::new(cell.clone())
                                            .with_highlights(hl)
                                            .into_any_element()
                                    };
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .h_full()
                                        .px_2()
                                        .py_1()
                                        .when(c_ix > 0, |c| c.border_l_1().border_color(grid_border))
                                        .text_size(px(cell_font))
                                        .text_color(cell_fg)
                                        .when(r_ix == 0, |c| c.font_weight(FontWeight::SEMIBOLD))
                                        .child(cell_text)
                                }))
                        }))
                        .into_any_element();
                    (rect, tbl)
                }
            };
            let _ = rect;
            canvas = canvas.child(node);
        }

        canvas.into_any_element()
    }
}

impl Render for PptxView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.find_needs_focus {
            self.find_needs_focus = false;
            self.find_input.update(cx, |s, cx| s.focus(window, cx));
        }

        let total = self.deck.slides.len();
        let cur_idx = self.slide_idx.min(total.saturating_sub(1));
        let cur_slide = self.deck.slides.get(cur_idx);
        let find_bar = self.find_open.then(|| self.render_find_bar(cx));

        let aspect = (self.deck.slide_height_pt / self.deck.slide_width_pt.max(1.0)).clamp(0.35, 2.0);
        let base_w = if self.presenting { 1040.0 } else { 860.0 };
        let slide_w = base_w * self.zoom;
        let slide_h = slide_w * aspect;

        let rail = (!self.presenting && self.show_rail).then(|| {
            v_flex()
                .w(px(192.))
                .h_full()
                .flex_shrink_0()
                .bg(hex_color(kd::BG_SIDEBAR))
                .border_r_1()
                .border_color(hex_color(kd::BORDER_SUBTLE))
                .child(
                    div()
                        .id("pptx-rail-scroll")
                        .track_scroll(&self.rail_scroll)
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_y_scrollbar()
                        .p_2()
                        .child(v_flex().gap_2().children(self.deck.slides.iter().map(|s| {
                            let is_active = s.index == cur_idx;
                            let preview = PresentationDeck::slide_plain_text(s);
                            let preview_line = preview
                                .lines()
                                .map(str::trim)
                                .find(|l| !l.is_empty() && *l != s.title)
                                .unwrap_or("")
                                .to_string();
                            let swatch_bg = match &s.background {
                                SlideBackground::Solid(rgb) => hex_color(*rgb),
                                SlideBackground::Image(_) => hex_color(0x252535),
                                SlideBackground::Default => hex_color(0xffffff),
                            };
                            let slide_i = s.index;
                            v_flex()
                                .id(("pptx-thumb", slide_i))
                                .w_full()
                                .p_2()
                                .gap_1()
                                .rounded(px(6.))
                                .cursor_pointer()
                                .bg(if is_active {
                                    hex_alpha((kd::ORANGE << 8) | 0x22)
                                } else {
                                    hex_color(kd::BG_PANEL)
                                })
                                .border_1()
                                .border_color(if is_active {
                                    hex_color(kd::ORANGE)
                                } else {
                                    hex_color(kd::BORDER_SUBTLE)
                                })
                                .hover(|st| st.border_color(hex_color(kd::BORDER)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.go_to_slide(slide_i, cx);
                                }))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if is_active {
                                                    hex_color(kd::ORANGE)
                                                } else {
                                                    hex_color(kd::FG_MUTED)
                                                })
                                                .child(format!("#{}", slide_i + 1)),
                                        )
                                        .child(
                                            div()
                                                .w(px(16.))
                                                .h(px(10.))
                                                .rounded(px(2.))
                                                .bg(swatch_bg)
                                                .border_1()
                                                .border_color(hex_color(kd::BORDER)),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(hex_color(kd::FG))
                                        .truncate()
                                        .child(s.title.clone()),
                                )
                                .when(!preview_line.is_empty(), |col| {
                                    col.child(
                                        div()
                                            .text_xs()
                                            .text_color(hex_color(kd::FG_MUTED))
                                            .truncate()
                                            .child(preview_line),
                                    )
                                })
                        }))),
                )
        });

        let notes_panel = (!self.presenting && self.show_notes).then(|| {
            let notes_text = cur_slide.map(|s| s.notes.as_str()).unwrap_or("");
            let notes_empty = notes_text.trim().is_empty();
            let notes_el = if notes_empty {
                div()
                    .text_xs()
                    .text_color(hex_color(kd::FG_MUTED))
                    .child("No speaker notes for this slide.")
                    .into_any_element()
            } else {
                let (matches, active_rel) =
                    self.collect_target_matches(cur_idx, &PptxFindTarget::Notes);
                let hl = build_plain_find_highlights(notes_text, &matches, active_rel);
                let styled = if hl.is_empty() {
                    StyledText::new(notes_text.to_string()).into_any_element()
                } else {
                    StyledText::new(notes_text.to_string())
                        .with_highlights(hl)
                        .into_any_element()
                };
                div()
                    .text_sm()
                    .line_height(px(20.))
                    .text_color(hex_color(kd::FG))
                    .child(styled)
                    .into_any_element()
            };

            v_flex()
                .w_full()
                .h(px(118.))
                .flex_shrink_0()
                .bg(hex_color(kd::BG_SIDEBAR))
                .border_t_1()
                .border_color(hex_color(kd::BORDER_SUBTLE))
                .child(
                    h_flex()
                        .px_3()
                        .py_1()
                        .border_b_1()
                        .border_color(hex_color(kd::BORDER_SUBTLE))
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(hex_color(kd::FG_MUTED))
                                .child("Speaker Notes"),
                        ),
                )
                .child(
                    div()
                        .id("pptx-notes-scroll")
                        .track_scroll(&self.notes_scroll)
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_y_scrollbar()
                        .px_4()
                        .py_2()
                        .child(notes_el),
                )
        });

        let stage = div()
            .id("pptx-stage-scroll")
            .track_scroll(&self.stage_scroll)
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .child(
                div()
                    .id("pptx-stage-x-scroll")
                    .w_full()
                    .min_h_full()
                    .overflow_x_scrollbar()
                    .p_6()
                    .child(
                        v_flex()
                            .w_full()
                            .min_h_full()
                            .items_center()
                            .justify_center()
                            .child(if let Some(slide) = cur_slide {
                                self.render_slide_canvas(slide, slide_w, slide_h)
                            } else {
                                div()
                                    .p_8()
                                    .text_sm()
                                    .text_color(hex_color(kd::FG_MUTED))
                                    .child("Empty presentation file.")
                                    .into_any_element()
                            }),
                    ),
            );

        let presenter_pill = self.presenting.then(|| {
            div()
                .absolute()
                .bottom(px(18.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    h_flex()
                        .gap_2()
                        .px_3()
                        .py_1p5()
                        .rounded(px(999.))
                        .bg(hex_alpha(0x16161de8))
                        .border_1()
                        .border_color(hex_color(kd::BORDER))
                        .shadow_md()
                        .items_center()
                        .child(
                            Button::new("pptx-pres-prev")
                                .ghost()
                                .xsmall()
                                .icon(IconName::ChevronLeft)
                                .disabled(cur_idx == 0)
                                .on_click(cx.listener(|this, _, _, cx| this.prev_slide(cx))),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(hex_color(kd::FG))
                                .child(format!("Slide {} / {}", cur_idx + 1, total.max(1))),
                        )
                        .child(
                            Button::new("pptx-pres-next")
                                .ghost()
                                .xsmall()
                                .icon(IconName::ChevronRight)
                                .disabled(cur_idx + 1 >= total)
                                .on_click(cx.listener(|this, _, _, cx| this.next_slide(cx))),
                        )
                        .child(
                            Button::new("pptx-pres-exit")
                                .secondary()
                                .xsmall()
                                .label("Exit (Esc)")
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_presenting(cx))),
                        ),
                )
        });

        div()
            .id(SharedString::from(format!("pptx-view-{:?}", cx.entity_id())))
            .relative()
            .size_full()
            .bg(hex_color(if self.presenting {
                0x111116
            } else {
                kd::BG_DEEP
            }))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if this.find_open {
                    if ev.keystroke.key.as_str() == "escape" {
                        this.close_find(Some(window), cx);
                    }
                    return;
                }
                match ev.keystroke.key.as_str() {
                    "right" | "down" | "pagedown" | "space" => this.next_slide(cx),
                    "left" | "up" | "pageup" => this.prev_slide(cx),
                    "home" => this.go_to_slide(0, cx),
                    "end" => {
                        let last = this.deck.slides.len().saturating_sub(1);
                        this.go_to_slide(last, cx);
                    }
                    "f5" => this.toggle_presenting(cx),
                    "escape" if this.presenting => {
                        this.presenting = false;
                        cx.notify();
                    }
                    _ => {}
                }
            }))
            .child(
                h_flex()
                    .size_full()
                    .when_some(rail, |row, r| row.child(r))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(stage)
                            .when_some(notes_panel, |col, np| col.child(np)),
                    ),
            )
            .when_some(presenter_pill, |root, pill| root.child(pill))
            .when_some(find_bar, |root, bar| root.child(bar))
            .into_any_element()
    }
}

pub fn render_pptx_tab(
    app: &VKarmaApp,
    side: PaneSide,
    tab: &super::DocumentTab,
    cx: &mut Context<VKarmaApp>,
) -> impl IntoElement {
    let TabKind::Presentation {
        view,
        file_size_bytes,
    } = &tab.kind
    else {
        return div().into_any_element();
    };

    let tab_id = tab.id;
    let rel_path = tab.rel_path.clone();
    let open_path = tab.path.clone();
    let path_md = tab.path.clone();
    let path_typ = tab.path.clone();
    let kb = *file_size_bytes as f64 / 1024.0;
    let zen_mode = app.zen_mode;

    let pv = view.read(cx);
    let deck_md = pv.deck.clone();
    let deck_typ = pv.deck.clone();
    let format_label = pv.deck.format.label();
    let summary = pv.summary();
    let cur_idx = pv.slide_idx;
    let total = pv.deck.slides.len();
    let zoom = pv.zoom;
    let show_rail = pv.show_rail;
    let show_notes = pv.show_notes;
    let presenting = pv.presenting;
    let find_open = pv.find_open;
    let has_notes = pv
        .deck
        .slides
        .get(cur_idx)
        .is_some_and(|s| !s.notes.trim().is_empty());

    let v_find = view.clone();
    let v_prev = view.clone();
    let v_next = view.clone();
    let v_zout = view.clone();
    let v_zrst = view.clone();
    let v_zin = view.clone();
    let v_rail = view.clone();
    let v_notes = view.clone();
    let v_pres = view.clone();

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
                .flex_1()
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
                        .text_xs()
                        .text_color(hex_color(kd::ORANGE))
                        .truncate()
                        .child(format!("{format_label} · {summary} · {kb:.0} KB")),
                ),
        )
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .flex_shrink_0()
                .child(
                    Button::new(SharedString::from(format!("pptx-find-{tab_id}")))
                        .with_variant(if find_open {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .icon(IconName::Search)
                        .tooltip("Find in Slides (Ctrl+F)")
                        .on_click(cx.listener(move |_, _, window, cx| {
                            v_find.update(cx, |v, cx| v.open_find(window, cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("pptx-prev-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronLeft)
                        .disabled(cur_idx == 0)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_prev.update(cx, |v, cx| v.prev_slide(cx));
                        })),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(hex_color(kd::FG_MUTED))
                        .child(format!("{}/{}", (cur_idx + 1).min(total.max(1)), total.max(1))),
                )
                .child(
                    Button::new(SharedString::from(format!("pptx-next-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronRight)
                        .disabled(cur_idx + 1 >= total)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_next.update(cx, |v, cx| v.next_slide(cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("pptx-zout-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::ZoomOut)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_zout.update(cx, |v, cx| v.set_zoom(v.zoom - 0.15, cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("pptx-zrst-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .label(format!("{}%", (zoom * 100.0).round() as i32))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_zrst.update(cx, |v, cx| v.set_zoom(1.0, cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("pptx-zin-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::ZoomIn)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_zin.update(cx, |v, cx| v.set_zoom(v.zoom + 0.15, cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("pptx-rail-{tab_id}")))
                        .with_variant(if show_rail {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .icon(IconName::Columns2)
                        .tooltip("Toggle Slide Strip")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_rail.update(cx, |v, cx| v.toggle_rail(cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("pptx-notes-{tab_id}")))
                        .with_variant(if show_notes {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .icon(IconName::BookOpen)
                        .label(if has_notes { "Notes *" } else { "Notes" })
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_notes.update(cx, |v, cx| v.toggle_notes(cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("pptx-pres-{tab_id}")))
                        .secondary()
                        .xsmall()
                        .icon(IconName::Eye)
                        .label("Present")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_pres.update(cx, |v, cx| v.toggle_presenting(cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("pptx-to-md-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::FileText)
                        .label("Convert .md")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let dest = next_available_export_path(&path_md, "md");
                            match std::fs::write(&dest, deck_md.to_markdown()) {
                                Ok(()) => {
                                    this.refresh_vault_index(cx);
                                    this.open_file(dest.clone(), side, window, cx);
                                    this.toast_ok(format!("Created {}", dest.display()), window, cx);
                                }
                                Err(err) => this.toast_err(format!("{err}"), window, cx),
                            }
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("pptx-to-typ-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .label("Convert .typ")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let dest = next_available_export_path(&path_typ, "typ");
                            match std::fs::write(&dest, deck_typ.to_typst()) {
                                Ok(()) => {
                                    this.refresh_vault_index(cx);
                                    this.open_file(dest.clone(), side, window, cx);
                                    this.toast_ok(format!("Created {}", dest.display()), window, cx);
                                }
                                Err(err) => this.toast_err(format!("{err}"), window, cx),
                            }
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("pptx-ext-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::ExternalLink)
                        .tooltip("Open in External Viewer")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Err(err) = Command::new("xdg-open")
                                .arg(&open_path)
                                .stdin(Stdio::null())
                                .stdout(Stdio::null())
                                .stderr(Stdio::null())
                                .spawn()
                            {
                                this.toast_err(
                                    format!("Failed to open external presentation viewer: {err}"),
                                    window,
                                    cx,
                                );
                            }
                        })),
                ),
        );

    v_flex()
        .size_full()
        .bg(hex_color(kd::BG_DEEP))
        .when(!zen_mode && !presenting, |this| this.child(header))
        .child(div().flex_1().min_h_0().w_full().child(view.clone()))
        .into_any_element()
}
