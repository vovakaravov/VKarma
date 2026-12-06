use crate::formats::office::image_format_from_name;
use crate::vault::OutlineHeading;
use anyhow::{Context, Result};
use gpui_kit::{Image, ImageFormat};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::Arc;
use zip::ZipArchive;

const EMU_PER_PT: f32 = 12_700.0;
const DEFAULT_SLIDE_W_PT: f32 = 960.0;
const DEFAULT_SLIDE_H_PT: f32 = 540.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentationFormat {
    Pptx,
    Odp,
}

impl PresentationFormat {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Pptx => "PPTX",
            Self::Odp => "ODP",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlideRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl SlideRect {
    fn clamped(self) -> Self {
        Self {
            x: self.x.clamp(-0.2, 1.2),
            y: self.y.clamp(-0.2, 1.2),
            w: self.w.clamp(0.01, 1.5),
            h: self.h.clamp(0.01, 1.5),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    Rect,
    RoundRect,
    Ellipse,
    Line,
    Other,
}

#[derive(Clone)]
pub enum SlideBackground {
    Default,
    Solid(u32),
    Image(Arc<Image>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SlideRun {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub font_size_pt: Option<f32>,
    pub color: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SlideParagraph {
    pub runs: Vec<SlideRun>,
    pub align: TextAlign,
    pub bullet: Option<String>,
    pub level: u8,
}

impl SlideParagraph {
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        if let Some(b) = &self.bullet {
            out.push_str(b);
            out.push(' ');
        }
        for r in &self.runs {
            out.push_str(&r.text);
        }
        out
    }
}

#[derive(Clone)]
pub enum SlideElement {
    Shape {
        rect: SlideRect,
        kind: ShapeKind,
        fill: Option<u32>,
        stroke: Option<(u32, f32)>,
        paragraphs: Vec<SlideParagraph>,
    },
    Picture {
        rect: SlideRect,
        image: Arc<Image>,
        alt: Option<String>,
    },
    Table {
        rect: SlideRect,
        rows: Vec<Vec<String>>,
    },
}

#[derive(Clone)]
pub struct Slide {
    pub index: usize,
    pub title: String,
    pub background: SlideBackground,
    pub elements: Vec<SlideElement>,
    pub notes: String,
}

#[derive(Clone)]
pub struct PresentationDeck {
    pub format: PresentationFormat,
    pub title: Option<String>,
    pub slide_width_pt: f32,
    pub slide_height_pt: f32,
    pub slides: Vec<Slide>,
    pub word_count: usize,
}

#[derive(Debug, Clone, Copy)]
struct EmuBox {
    x: f32,
    y: f32,
    cx: f32,
    cy: f32,
}

#[derive(Debug, Clone, Copy)]
struct EmuTransform {
    sx: f32,
    sy: f32,
    tx: f32,
    ty: f32,
}

impl EmuTransform {
    fn identity() -> Self {
        Self {
            sx: 1.0,
            sy: 1.0,
            tx: 0.0,
            ty: 0.0,
        }
    }

    fn map_box(self, b: EmuBox) -> EmuBox {
        EmuBox {
            x: self.tx + b.x * self.sx,
            y: self.ty + b.y * self.sy,
            cx: b.cx * self.sx,
            cy: b.cy * self.sy,
        }
    }

    fn compose_group(self, grp: &GroupXfrm) -> Self {
        let ch_cx = if grp.ch_cx > 0.0 { grp.ch_cx } else { 1.0 };
        let ch_cy = if grp.ch_cy > 0.0 { grp.ch_cy } else { 1.0 };
        let local_sx = grp.cx / ch_cx;
        let local_sy = grp.cy / ch_cy;
        Self {
            sx: self.sx * local_sx,
            sy: self.sy * local_sy,
            tx: self.tx + (grp.x - grp.ch_x * local_sx) * self.sx,
            ty: self.ty + (grp.y - grp.ch_y * local_sy) * self.sy,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct GroupXfrm {
    x: f32,
    y: f32,
    cx: f32,
    cy: f32,
    ch_x: f32,
    ch_y: f32,
    ch_cx: f32,
    ch_cy: f32,
}

#[derive(Debug, Clone, Default)]
struct LayoutPlaceholders {
    boxes: HashMap<(String, String), EmuBox>,
    default_sizes: HashMap<(String, String), f32>,
    background_xml_dir: String,
    background: Option<RawBackground>,
}

#[derive(Debug, Clone)]
enum RawBackground {
    Solid(u32),
    ImageRel { rel_id: String, dir: String },
}

#[derive(Debug, Clone, Default)]
struct PartRels {
    by_id: HashMap<String, (String, String)>, // id -> (resolved_path, rel_type)
}

fn read_zip_string<R: Read + std::io::Seek>(
    zip: &mut ZipArchive<R>,
    name: &str,
) -> Option<String> {
    let mut entry = zip.by_name(name).ok()?;
    let mut buf = String::new();
    entry.read_to_string(&mut buf).ok()?;
    Some(buf)
}

fn read_zip_image<R: Read + std::io::Seek>(
    zip: &mut ZipArchive<R>,
    zip_path: &str,
) -> Option<Arc<Image>> {
    let mut entry = zip.by_name(zip_path).ok()?;
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() {
        return None;
    }
    if let Some(fmt) = image_format_from_name(zip_path) {
        return Some(Arc::new(Image::from_bytes(fmt, bytes)));
    }
    let decoded = image::load_from_memory(&bytes).ok()?;
    let mut png_bytes = Vec::new();
    decoded
        .write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .ok()?;
    Some(Arc::new(Image::from_bytes(ImageFormat::Png, png_bytes)))
}

fn resolve_ooxml_target(base_dir: &str, target: &str) -> String {
    let trimmed = target.trim();
    if let Some(abs) = trimmed.strip_prefix('/') {
        return normalize_zip_path(abs);
    }
    let combined = if base_dir.is_empty() {
        trimmed.to_string()
    } else {
        format!("{base_dir}/{trimmed}")
    };
    normalize_zip_path(&combined)
}

fn normalize_zip_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn split_dir_and_rels(part_path: &str) -> (String, String) {
    if let Some((dir, file)) = part_path.rsplit_once('/') {
        (dir.to_string(), format!("{dir}/_rels/{file}.rels"))
    } else {
        (String::new(), format!("_rels/{part_path}.rels"))
    }
}

fn load_part_rels<R: Read + std::io::Seek>(
    zip: &mut ZipArchive<R>,
    part_path: &str,
) -> PartRels {
    let (base_dir, rels_path) = split_dir_and_rels(part_path);
    let mut out = PartRels::default();
    let Some(xml) = read_zip_string(zip, &rels_path) else {
        return out;
    };
    let Ok(doc) = roxmltree::Document::parse(&xml) else {
        return out;
    };
    for rel in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "Relationship")
    {
        if rel
            .attribute("TargetMode")
            .is_some_and(|m| m.eq_ignore_ascii_case("External"))
        {
            continue;
        }
        if let (Some(id), Some(target)) = (rel.attribute("Id"), rel.attribute("Target")) {
            let resolved = resolve_ooxml_target(&base_dir, target);
            let rtype = rel.attribute("Type").unwrap_or("").to_string();
            out.by_id.insert(id.to_string(), (resolved, rtype));
        }
    }
    out
}

fn parse_hex_rgb(val: &str) -> Option<u32> {
    let clean = val.trim().trim_start_matches('#');
    if clean.len() != 6 {
        return None;
    }
    u32::from_str_radix(clean, 16).ok()
}

fn parse_theme_colors<R: Read + std::io::Seek>(zip: &mut ZipArchive<R>) -> HashMap<String, u32> {
    let mut map = HashMap::new();
    let Some(xml) = read_zip_string(zip, "ppt/theme/theme1.xml") else {
        return map;
    };
    let Ok(doc) = roxmltree::Document::parse(&xml) else {
        return map;
    };
    let Some(scheme) = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "clrScheme")
    else {
        return map;
    };
    for entry in scheme.children().filter(|n| n.is_element()) {
        let name = entry.tag_name().name();
        let color = entry
            .children()
            .filter(|n| n.is_element())
            .find_map(|ch| match ch.tag_name().name() {
                "srgbClr" => ch.attribute("val").and_then(parse_hex_rgb),
                "sysClr" => ch
                    .attribute("lastClr")
                    .or_else(|| ch.attribute("val"))
                    .and_then(parse_hex_rgb),
                _ => None,
            });
        if let Some(rgb) = color {
            map.insert(name.to_string(), rgb);
        }
    }
    if let Some(&c) = map.get("dk1") {
        map.entry("tx1".to_string()).or_insert(c);
    }
    if let Some(&c) = map.get("lt1") {
        map.entry("bg1".to_string()).or_insert(c);
    }
    if let Some(&c) = map.get("dk2") {
        map.entry("tx2".to_string()).or_insert(c);
    }
    if let Some(&c) = map.get("lt2") {
        map.entry("bg2".to_string()).or_insert(c);
    }
    map
}

fn apply_color_modifiers(mut rgb: u32, node: roxmltree::Node<'_, '_>) -> u32 {
    let mut r = ((rgb >> 16) & 0xff) as f32 / 255.0;
    let mut g = ((rgb >> 8) & 0xff) as f32 / 255.0;
    let mut b = (rgb & 0xff) as f32 / 255.0;

    for ch in node.children().filter(|n| n.is_element()) {
        let val = ch
            .attribute("val")
            .and_then(|v| v.parse::<f32>().ok())
            .map(|v| (v / 100_000.0).clamp(0.0, 2.0));
        let Some(f) = val else {
            continue;
        };
        match ch.tag_name().name() {
            "tint" => {
                r = r * f + (1.0 - f);
                g = g * f + (1.0 - f);
                b = b * f + (1.0 - f);
            }
            "shade" => {
                r *= f;
                g *= f;
                b *= f;
            }
            "lumMod" => {
                r *= f;
                g *= f;
                b *= f;
            }
            "lumOff" => {
                r += f;
                g += f;
                b += f;
            }
            _ => {}
        }
    }
    let ri = (r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let gi = (g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let bi = (b.clamp(0.0, 1.0) * 255.0).round() as u32;
    rgb = (ri << 16) | (gi << 8) | bi;
    rgb
}

fn resolve_ooxml_color_node(
    node: roxmltree::Node<'_, '_>,
    theme: &HashMap<String, u32>,
) -> Option<u32> {
    let base = match node.tag_name().name() {
        "srgbClr" => node.attribute("val").and_then(parse_hex_rgb)?,
        "sysClr" => node
            .attribute("lastClr")
            .or_else(|| node.attribute("val"))
            .and_then(parse_hex_rgb)?,
        "schemeClr" => {
            let key = node.attribute("val")?;
            *theme.get(key)?
        }
        "prstClr" => match node.attribute("val") {
            Some("white") => 0xffffff,
            Some("black") => 0x000000,
            Some("red") => 0xff0000,
            Some("blue") => 0x0000ff,
            Some("green") => 0x008000,
            Some("gray") | Some("grey") => 0x808080,
            _ => return None,
        },
        _ => return None,
    };
    Some(apply_color_modifiers(base, node))
}

fn extract_fill_color(
    container: roxmltree::Node<'_, '_>,
    theme: &HashMap<String, u32>,
) -> Option<u32> {
    for ch in container.children().filter(|n| n.is_element()) {
        match ch.tag_name().name() {
            "noFill" => return None,
            "solidFill" => {
                return ch
                    .children()
                    .filter(|n| n.is_element())
                    .find_map(|c| resolve_ooxml_color_node(c, theme));
            }
            "gradFill" => {
                if let Some(gs) = ch
                    .descendants()
                    .find(|n| n.is_element() && n.tag_name().name() == "gs")
                {
                    return gs
                        .children()
                        .filter(|n| n.is_element())
                        .find_map(|c| resolve_ooxml_color_node(c, theme));
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_raw_background(
    root: roxmltree::Node<'_, '_>,
    theme: &HashMap<String, u32>,
    base_dir: &str,
) -> Option<RawBackground> {
    let c_sld = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "cSld")?;
    let bg = c_sld
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "bg")?;

    if let Some(bg_pr) = bg
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "bgPr")
    {
        if let Some(blip_fill) = bg_pr
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "blipFill")
            && let Some(blip) = blip_fill
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "blip")
            && let Some(rel_id) = blip
                .attributes()
                .find(|a| a.name() == "embed")
                .map(|a| a.value())
        {
            return Some(RawBackground::ImageRel {
                rel_id: rel_id.to_string(),
                dir: base_dir.to_string(),
            });
        }
        if let Some(rgb) = extract_fill_color(bg_pr, theme) {
            return Some(RawBackground::Solid(rgb));
        }
    }

    if let Some(bg_ref) = bg
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "bgRef")
        && let Some(rgb) = bg_ref
            .children()
            .filter(|n| n.is_element())
            .find_map(|c| resolve_ooxml_color_node(c, theme))
    {
        return Some(RawBackground::Solid(rgb));
    }

    None
}

fn resolve_raw_background<R: Read + std::io::Seek>(
    zip: &mut ZipArchive<R>,
    raw: Option<RawBackground>,
    rels: &PartRels,
) -> SlideBackground {
    match raw {
        Some(RawBackground::Solid(rgb)) => SlideBackground::Solid(rgb),
        Some(RawBackground::ImageRel { rel_id, dir }) => {
            let resolved = rels
                .by_id
                .get(&rel_id)
                .map(|(p, _)| p.clone())
                .or_else(|| {
                    let _ = dir;
                    None
                });
            if let Some(img_path) = resolved
                && let Some(image) = read_zip_image(zip, &img_path)
            {
                SlideBackground::Image(image)
            } else {
                SlideBackground::Default
            }
        }
        None => SlideBackground::Default,
    }
}

fn parse_xfrm_box(xfrm: roxmltree::Node<'_, '_>) -> Option<EmuBox> {
    let off = xfrm
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "off")?;
    let ext = xfrm
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "ext")?;
    let x = off.attribute("x").and_then(|s| s.parse::<f32>().ok())?;
    let y = off.attribute("y").and_then(|s| s.parse::<f32>().ok())?;
    let cx = ext.attribute("cx").and_then(|s| s.parse::<f32>().ok())?;
    let cy = ext.attribute("cy").and_then(|s| s.parse::<f32>().ok())?;
    Some(EmuBox { x, y, cx, cy })
}

fn parse_group_xfrm(xfrm: roxmltree::Node<'_, '_>) -> Option<GroupXfrm> {
    let base = parse_xfrm_box(xfrm)?;
    let ch_off = xfrm
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "chOff");
    let ch_ext = xfrm
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "chExt");
    let ch_x = ch_off
        .and_then(|n| n.attribute("x"))
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(base.x);
    let ch_y = ch_off
        .and_then(|n| n.attribute("y"))
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(base.y);
    let ch_cx = ch_ext
        .and_then(|n| n.attribute("cx"))
        .and_then(|s| s.parse::<f32>().ok())
        .filter(|&v| v > 0.0)
        .unwrap_or(base.cx);
    let ch_cy = ch_ext
        .and_then(|n| n.attribute("cy"))
        .and_then(|s| s.parse::<f32>().ok())
        .filter(|&v| v > 0.0)
        .unwrap_or(base.cy);
    Some(GroupXfrm {
        x: base.x,
        y: base.y,
        cx: base.cx,
        cy: base.cy,
        ch_x,
        ch_y,
        ch_cx,
        ch_cy,
    })
}

fn placeholder_key(node: roxmltree::Node<'_, '_>) -> Option<(String, String)> {
    let nv_pr = node
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "nvPr")?;
    let ph = nv_pr
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "ph")?;
    let ty = ph.attribute("type").unwrap_or("body").to_string();
    let idx = ph.attribute("idx").unwrap_or("").to_string();
    Some((ty, idx))
}

fn collect_layout_placeholders(
    doc: &roxmltree::Document<'_>,
    theme: &HashMap<String, u32>,
    part_path: &str,
    out: &mut LayoutPlaceholders,
) {
    let root = doc.root_element();
    if out.background.is_none()
        && let Some(bg) = extract_raw_background(root, theme, split_dir_and_rels(part_path).0.as_str())
    {
        out.background = Some(bg);
        out.background_xml_dir = part_path.to_string();
    }

    for sp in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "sp")
    {
        let Some((ty, idx)) = placeholder_key(sp) else {
            continue;
        };
        if let Some(sp_pr) = sp
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "spPr")
            && let Some(xfrm) = sp_pr
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "xfrm")
            && let Some(b) = parse_xfrm_box(xfrm)
        {
            out.boxes.entry((ty.clone(), idx.clone())).or_insert(b);
            out.boxes.entry((ty.clone(), String::new())).or_insert(b);
        }
        if let Some(tx_body) = sp
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "txBody")
            && let Some(lst) = tx_body
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "lstStyle")
            && let Some(sz) = lst
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "defRPr")
                .find_map(|r| r.attribute("sz").and_then(|v| v.parse::<f32>().ok()))
        {
            let pt = sz / 100.0;
            out.default_sizes
                .entry((ty.clone(), idx.clone()))
                .or_insert(pt);
            out.default_sizes.entry((ty, String::new())).or_insert(pt);
        }
    }
}

fn default_placeholder_box(ph_type: &str, slide_cx: f32, slide_cy: f32) -> EmuBox {
    let (x, y, w, h) = match ph_type {
        "ctrTitle" => (0.08, 0.25, 0.84, 0.24),
        "title" => (0.06, 0.05, 0.88, 0.14),
        "subTitle" => (0.10, 0.52, 0.80, 0.18),
        _ => (0.06, 0.23, 0.88, 0.68),
    };
    EmuBox {
        x: x * slide_cx,
        y: y * slide_cy,
        cx: w * slide_cx,
        cy: h * slide_cy,
    }
}

fn default_placeholder_font_pt(ph_type: Option<&str>) -> Option<f32> {
    match ph_type {
        Some("ctrTitle") => Some(36.0),
        Some("title") => Some(28.0),
        Some("subTitle") => Some(20.0),
        Some("body") => Some(18.0),
        _ => None,
    }
}

fn shape_kind_from_prst(prst: Option<&str>) -> ShapeKind {
    match prst {
        Some("roundRect") | Some("round1Rect") | Some("round2SameRect") | Some("snip1Rect") => {
            ShapeKind::RoundRect
        }
        Some("ellipse") | Some("oval") => ShapeKind::Ellipse,
        Some("line") | Some("straightConnector1") => ShapeKind::Line,
        Some("rect") | None => ShapeKind::Rect,
        _ => ShapeKind::Other,
    }
}

fn parse_align(algn: Option<&str>) -> TextAlign {
    match algn {
        Some("ctr") => TextAlign::Center,
        Some("r") => TextAlign::Right,
        _ => TextAlign::Left,
    }
}

fn push_slide_run(runs: &mut Vec<SlideRun>, next: SlideRun) {
    if next.text.is_empty() {
        return;
    }
    if let Some(last) = runs.last_mut()
        && last.bold == next.bold
        && last.italic == next.italic
        && last.underline == next.underline
        && last.font_size_pt == next.font_size_pt
        && last.color == next.color
    {
        last.text.push_str(&next.text);
        return;
    }
    runs.push(next);
}

fn parse_tx_body(
    tx_body: roxmltree::Node<'_, '_>,
    theme: &HashMap<String, u32>,
    fallback_pt: Option<f32>,
) -> Vec<SlideParagraph> {
    let mut paragraphs = Vec::new();
    let lst_style = tx_body
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "lstStyle");

    let mut auto_idx = 0usize;
    for p in tx_body
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "p")
    {
        let p_pr = p
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "pPr");
        let level = p_pr
            .and_then(|pr| pr.attribute("lvl"))
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(0);
        let align = parse_align(p_pr.and_then(|pr| pr.attribute("algn")));

        let lvl_tag = format!("lvl{}pPr", (level + 1).min(9));
        let lst_def_rpr = lst_style
            .and_then(|ls| {
                ls.children()
                    .find(|n| n.is_element() && n.tag_name().name() == lvl_tag)
            })
            .and_then(|lp| {
                lp.children()
                    .find(|n| n.is_element() && n.tag_name().name() == "defRPr")
            });
        let lvl_pt = lst_def_rpr
            .and_then(|r| r.attribute("sz"))
            .and_then(|v| v.parse::<f32>().ok())
            .map(|sz| sz / 100.0)
            .or(fallback_pt);

        let bullet = if let Some(pr) = p_pr {
            if pr
                .children()
                .any(|n| n.is_element() && n.tag_name().name() == "buNone")
            {
                None
            } else if let Some(bu_auto) = pr
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "buAutoNum")
            {
                auto_idx += 1;
                let _ = bu_auto;
                Some(format!("{auto_idx}."))
            } else if let Some(bu_char) = pr
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "buChar")
            {
                let ch = bu_char.attribute("char").unwrap_or("•");
                if ch.trim().is_empty() {
                    Some("•".to_string())
                } else {
                    Some(ch.to_string())
                }
            } else {
                None
            }
        } else {
            None
        };

        let mut runs = Vec::new();
        for ch in p.children().filter(|n| n.is_element()) {
            match ch.tag_name().name() {
                "r" | "fld" => {
                    let r_pr = ch
                        .children()
                        .find(|n| n.is_element() && n.tag_name().name() == "rPr");
                    let bold = r_pr
                        .and_then(|r| r.attribute("b"))
                        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
                    let italic = r_pr
                        .and_then(|r| r.attribute("i"))
                        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
                    let underline = r_pr
                        .and_then(|r| r.attribute("u"))
                        .is_some_and(|v| v != "none");
                    let font_size_pt = r_pr
                        .and_then(|r| r.attribute("sz"))
                        .and_then(|v| v.parse::<f32>().ok())
                        .map(|sz| sz / 100.0)
                        .or(lvl_pt);
                    let color = r_pr.and_then(|r| extract_fill_color(r, theme));

                    let mut text = String::new();
                    for t in ch
                        .children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "t")
                    {
                        if let Some(s) = t.text() {
                            text.push_str(s);
                        }
                    }
                    push_slide_run(
                        &mut runs,
                        SlideRun {
                            text,
                            bold,
                            italic,
                            underline,
                            font_size_pt,
                            color,
                        },
                    );
                }
                "br" => {
                    push_slide_run(
                        &mut runs,
                        SlideRun {
                            text: "\n".to_string(),
                            bold: false,
                            italic: false,
                            underline: false,
                            font_size_pt: lvl_pt,
                            color: None,
                        },
                    );
                }
                _ => {}
            }
        }

        if !runs.is_empty() || bullet.is_some() {
            paragraphs.push(SlideParagraph {
                runs,
                align,
                bullet,
                level,
            });
        }
    }
    paragraphs
}

#[allow(clippy::too_many_arguments)]
fn walk_sp_tree<R: Read + std::io::Seek>(
    zip: &mut ZipArchive<R>,
    tree: roxmltree::Node<'_, '_>,
    xfrm: EmuTransform,
    slide_cx: f32,
    slide_cy: f32,
    theme: &HashMap<String, u32>,
    layout: &LayoutPlaceholders,
    rels: &PartRels,
    elements: &mut Vec<SlideElement>,
    detected_title: &mut Option<String>,
) {
    for child in tree.children().filter(|n| n.is_element()) {
        match child.tag_name().name() {
            "sp" => {
                let ph = placeholder_key(child);
                let ph_type = ph.as_ref().map(|(t, _)| t.as_str());
                let sp_pr = child
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "spPr");
                let local_box = sp_pr
                    .and_then(|pr| {
                        pr.children()
                            .find(|n| n.is_element() && n.tag_name().name() == "xfrm")
                    })
                    .and_then(parse_xfrm_box)
                    .or_else(|| {
                        let (ty, idx) = ph.as_ref()?;
                        layout
                            .boxes
                            .get(&(ty.clone(), idx.clone()))
                            .or_else(|| layout.boxes.get(&(ty.clone(), String::new())))
                            .copied()
                    })
                    .or_else(|| ph_type.map(|t| default_placeholder_box(t, slide_cx, slide_cy)));

                let Some(raw_box) = local_box else {
                    continue;
                };
                let mapped = xfrm.map_box(raw_box);
                let rect = SlideRect {
                    x: mapped.x / slide_cx,
                    y: mapped.y / slide_cy,
                    w: mapped.cx / slide_cx,
                    h: mapped.cy / slide_cy,
                }
                .clamped();

                let prst = sp_pr
                    .and_then(|pr| {
                        pr.children()
                            .find(|n| n.is_element() && n.tag_name().name() == "prstGeom")
                    })
                    .and_then(|pg| pg.attribute("prst"));
                let kind = shape_kind_from_prst(prst);
                let fill = sp_pr.and_then(|pr| extract_fill_color(pr, theme));
                let stroke = sp_pr
                    .and_then(|pr| {
                        pr.children()
                            .find(|n| n.is_element() && n.tag_name().name() == "ln")
                    })
                    .and_then(|ln| {
                        let color = extract_fill_color(ln, theme)?;
                        let w_pt = ln
                            .attribute("w")
                            .and_then(|v| v.parse::<f32>().ok())
                            .map(|w| (w / EMU_PER_PT).max(0.75))
                            .unwrap_or(1.0);
                        Some((color, w_pt))
                    });

                let fallback_pt = ph
                    .as_ref()
                    .and_then(|(ty, idx)| {
                        layout
                            .default_sizes
                            .get(&(ty.clone(), idx.clone()))
                            .or_else(|| layout.default_sizes.get(&(ty.clone(), String::new())))
                            .copied()
                    })
                    .or_else(|| default_placeholder_font_pt(ph_type));

                let paragraphs = child
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "txBody")
                    .map(|tx| parse_tx_body(tx, theme, fallback_pt))
                    .unwrap_or_default();

                let is_boilerplate = matches!(ph_type, Some("sldNum" | "dt" | "ftr" | "hdr"));
                let has_text = paragraphs.iter().any(|p| !p.plain_text().trim().is_empty());
                if (is_boilerplate && !has_text) || (!has_text && fill.is_none() && stroke.is_none()) {
                    continue;
                }

                if matches!(ph_type, Some("title" | "ctrTitle")) && detected_title.is_none() {
                    let t = paragraphs
                        .iter()
                        .map(SlideParagraph::plain_text)
                        .collect::<Vec<_>>()
                        .join(" ")
                        .trim()
                        .to_string();
                    if !t.is_empty() {
                        *detected_title = Some(t);
                    }
                }

                elements.push(SlideElement::Shape {
                    rect,
                    kind,
                    fill,
                    stroke,
                    paragraphs,
                });
            }
            "pic" => {
                let sp_pr = child
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "spPr");
                let Some(raw_box) = sp_pr
                    .and_then(|pr| {
                        pr.children()
                            .find(|n| n.is_element() && n.tag_name().name() == "xfrm")
                    })
                    .and_then(parse_xfrm_box)
                else {
                    continue;
                };
                let mapped = xfrm.map_box(raw_box);
                let rect = SlideRect {
                    x: mapped.x / slide_cx,
                    y: mapped.y / slide_cy,
                    w: mapped.cx / slide_cx,
                    h: mapped.cy / slide_cy,
                }
                .clamped();

                let embed_id = child
                    .descendants()
                    .find(|n| n.is_element() && n.tag_name().name() == "blip")
                    .and_then(|b| b.attributes().find(|a| a.name() == "embed"))
                    .map(|a| a.value().to_string());
                let Some(rel_id) = embed_id else {
                    continue;
                };
                let Some((media_path, _)) = rels.by_id.get(&rel_id) else {
                    continue;
                };
                let Some(image) = read_zip_image(zip, media_path) else {
                    continue;
                };
                let alt = child
                    .descendants()
                    .find(|n| n.is_element() && n.tag_name().name() == "cNvPr")
                    .and_then(|c| c.attribute("descr").or_else(|| c.attribute("name")))
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());

                elements.push(SlideElement::Picture { rect, image, alt });
            }
            "graphicFrame" => {
                let Some(raw_box) = child
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "xfrm")
                    .and_then(parse_xfrm_box)
                else {
                    continue;
                };
                let Some(tbl) = child
                    .descendants()
                    .find(|n| n.is_element() && n.tag_name().name() == "tbl")
                else {
                    continue;
                };
                let mapped = xfrm.map_box(raw_box);
                let rect = SlideRect {
                    x: mapped.x / slide_cx,
                    y: mapped.y / slide_cy,
                    w: mapped.cx / slide_cx,
                    h: mapped.cy / slide_cy,
                }
                .clamped();

                let mut rows = Vec::new();
                for tr in tbl
                    .children()
                    .filter(|n| n.is_element() && n.tag_name().name() == "tr")
                {
                    let mut row = Vec::new();
                    for tc in tr
                        .children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "tc")
                    {
                        let cell_text = tc
                            .descendants()
                            .filter(|n| n.is_element() && n.tag_name().name() == "p")
                            .map(|p| {
                                p.descendants()
                                    .filter(|n| n.is_element() && n.tag_name().name() == "t")
                                    .filter_map(|t| t.text())
                                    .collect::<String>()
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                            .trim()
                            .to_string();
                        row.push(cell_text);
                    }
                    if !row.is_empty() {
                        rows.push(row);
                    }
                }
                if !rows.is_empty() {
                    elements.push(SlideElement::Table { rect, rows });
                }
            }
            "grpSp" => {
                let grp_xfrm = child
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "grpSpPr")
                    .and_then(|pr| {
                        pr.children()
                            .find(|n| n.is_element() && n.tag_name().name() == "xfrm")
                    })
                    .and_then(parse_group_xfrm);
                let next_xfrm = match grp_xfrm {
                    Some(g) => xfrm.compose_group(&g),
                    None => xfrm,
                };
                walk_sp_tree(
                    zip,
                    child,
                    next_xfrm,
                    slide_cx,
                    slide_cy,
                    theme,
                    layout,
                    rels,
                    elements,
                    detected_title,
                );
            }
            _ => {}
        }
    }
}

fn parse_notes_text<R: Read + std::io::Seek>(zip: &mut ZipArchive<R>, notes_path: &str) -> String {
    let Some(xml) = read_zip_string(zip, notes_path) else {
        return String::new();
    };
    let Ok(doc) = roxmltree::Document::parse(&xml) else {
        return String::new();
    };
    let mut lines = Vec::new();
    for sp in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "sp")
    {
        let ph_type = placeholder_key(sp).map(|(t, _)| t);
        if matches!(
            ph_type.as_deref(),
            Some("sldNum" | "hdr" | "ftr" | "dt" | "sldImg")
        ) {
            continue;
        }
        let Some(tx_body) = sp
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "txBody")
        else {
            continue;
        };
        for p in tx_body
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "p")
        {
            let txt = p
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "t")
                .filter_map(|t| t.text())
                .collect::<String>();
            if !txt.trim().is_empty() {
                lines.push(txt.trim_end().to_string());
            }
        }
    }
    lines.join("\n")
}

fn truncate_title(raw: &str, max_chars: usize) -> String {
    let single_line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for (idx, ch) in single_line.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn parse_length_pt(raw: &str) -> Option<f32> {
    let s = raw.trim();
    if let Some(v) = s.strip_suffix("pt") {
        v.parse::<f32>().ok()
    } else if let Some(v) = s.strip_suffix("cm") {
        v.parse::<f32>().ok().map(|n| n * 28.346_457)
    } else if let Some(v) = s.strip_suffix("mm") {
        v.parse::<f32>().ok().map(|n| n * 2.834_645_7)
    } else if let Some(v) = s.strip_suffix("in") {
        v.parse::<f32>().ok().map(|n| n * 72.0)
    } else if let Some(v) = s.strip_suffix("px") {
        v.parse::<f32>().ok().map(|n| n * 0.75)
    } else {
        s.parse::<f32>().ok()
    }
}

fn collect_odf_text(node: roxmltree::Node<'_, '_>, out: &mut String) {
    if node.is_text() {
        if let Some(t) = node.text() {
            out.push_str(t);
        }
        return;
    }
    match node.tag_name().name() {
        "s" => {
            let count = node
                .attribute("c")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(1)
                .min(32);
            for _ in 0..count {
                out.push(' ');
            }
        }
        "tab" => out.push('\t'),
        "line-break" => out.push('\n'),
        _ => {
            for ch in node.children() {
                collect_odf_text(ch, out);
            }
        }
    }
}

impl PresentationDeck {
    pub fn load(path: &Path) -> Result<Self> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let file = File::open(path).with_context(|| format!("Failed to open {}", path.display()))?;
        let mut zip = ZipArchive::new(file)
            .with_context(|| format!("{} is not a valid archive", path.display()))?;
        let mut deck = if ext == "odp" {
            Self::parse_odp(&mut zip)?
        } else {
            Self::parse_pptx(&mut zip)?
        };
        if deck.slide_width_pt <= 0.0 {
            deck.slide_width_pt = DEFAULT_SLIDE_W_PT;
        }
        if deck.slide_height_pt <= 0.0 {
            deck.slide_height_pt = DEFAULT_SLIDE_H_PT;
        }
        deck.word_count = deck
            .slides
            .iter()
            .map(|s| {
                Self::slide_plain_text(s).split_whitespace().count()
                    + s.notes.split_whitespace().count()
            })
            .sum();
        Ok(deck)
    }

    fn parse_pptx<R: Read + std::io::Seek>(zip: &mut ZipArchive<R>) -> Result<Self> {
        let title = read_zip_string(zip, "docProps/core.xml").and_then(|xml| {
            let parsed = roxmltree::Document::parse(&xml).ok()?;
            parsed
                .descendants()
                .find(|n| n.is_element() && n.tag_name().name() == "title")
                .and_then(|n| n.text())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });

        let theme = parse_theme_colors(zip);
        let pres_xml = read_zip_string(zip, "ppt/presentation.xml")
            .context("PPTX missing ppt/presentation.xml")?;
        let pres_doc =
            roxmltree::Document::parse(&pres_xml).context("Invalid ppt/presentation.xml")?;
        let pres_rels = load_part_rels(zip, "ppt/presentation.xml");

        let (slide_width_pt, slide_height_pt) = pres_doc
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "sldSz")
            .and_then(|sz| {
                let cx = sz.attribute("cx")?.parse::<f32>().ok()?;
                let cy = sz.attribute("cy")?.parse::<f32>().ok()?;
                if cx > 0.0 && cy > 0.0 {
                    Some((cx / EMU_PER_PT, cy / EMU_PER_PT))
                } else {
                    None
                }
            })
            .unwrap_or((DEFAULT_SLIDE_W_PT, DEFAULT_SLIDE_H_PT));
        let slide_cx_emu = slide_width_pt * EMU_PER_PT;
        let slide_cy_emu = slide_height_pt * EMU_PER_PT;

        let mut slide_paths: Vec<String> = pres_doc
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "sldId")
            .filter_map(|sid| sid.attributes().find(|a| a.name() == "id").map(|a| a.value()))
            .filter_map(|rid| pres_rels.by_id.get(rid).map(|(p, _)| p.clone()))
            .collect();

        if slide_paths.is_empty() {
            let mut indexed: Vec<(usize, String)> = Vec::new();
            for i in 0..zip.len() {
                if let Ok(entry) = zip.by_index(i)
                    && let Ok(name) = entry.name()
                    && let Some(rest) = name.strip_prefix("ppt/slides/slide")
                    && let Some(num) = rest.strip_suffix(".xml")
                    && let Ok(n) = num.parse::<usize>()
                {
                    indexed.push((n, name.to_string()));
                }
            }
            indexed.sort_by_key(|(n, _)| *n);
            slide_paths = indexed.into_iter().map(|(_, p)| p).collect();
        }

        let mut layout_cache: HashMap<String, LayoutPlaceholders> = HashMap::new();
        let mut slides = Vec::with_capacity(slide_paths.len());

        for (index, slide_path) in slide_paths.iter().enumerate() {
            let Some(slide_xml) = read_zip_string(zip, slide_path) else {
                continue;
            };
            let Ok(slide_doc) = roxmltree::Document::parse(&slide_xml) else {
                continue;
            };
            let slide_rels = load_part_rels(zip, slide_path);

            let layout_path = slide_rels
                .by_id
                .values()
                .find(|(path, rtype)| {
                    rtype.ends_with("/slideLayout") || path.contains("/slideLayouts/")
                })
                .map(|(path, _)| path.clone());

            let layout = if let Some(lp) = layout_path {
                if let Some(cached) = layout_cache.get(&lp) {
                    cached.clone()
                } else {
                    let mut parsed_layout = LayoutPlaceholders::default();
                    let layout_rels = load_part_rels(zip, &lp);
                    if let Some(lxml) = read_zip_string(zip, &lp)
                        && let Ok(ldoc) = roxmltree::Document::parse(&lxml)
                    {
                        collect_layout_placeholders(&ldoc, &theme, &lp, &mut parsed_layout);
                    }
                    if let Some(mp) = layout_rels
                        .by_id
                        .values()
                        .find(|(path, rtype)| {
                            rtype.ends_with("/slideMaster") || path.contains("/slideMasters/")
                        })
                        .map(|(path, _)| path.clone())
                        && let Some(mxml) = read_zip_string(zip, &mp)
                        && let Ok(mdoc) = roxmltree::Document::parse(&mxml)
                    {
                        collect_layout_placeholders(&mdoc, &theme, &mp, &mut parsed_layout);
                    }
                    layout_cache.insert(lp, parsed_layout.clone());
                    parsed_layout
                }
            } else {
                LayoutPlaceholders::default()
            };

            let (slide_dir, _) = split_dir_and_rels(slide_path);
            let slide_raw_bg = extract_raw_background(slide_doc.root_element(), &theme, &slide_dir);
            let background = if slide_raw_bg.is_some() {
                resolve_raw_background(zip, slide_raw_bg, &slide_rels)
            } else if let Some(bg) = &layout.background {
                let bg_rels = load_part_rels(zip, &layout.background_xml_dir);
                resolve_raw_background(zip, Some(bg.clone()), &bg_rels)
            } else {
                SlideBackground::Default
            };

            let mut elements = Vec::new();
            let mut detected_title = None;
            if let Some(sp_tree) = slide_doc
                .descendants()
                .find(|n| n.is_element() && n.tag_name().name() == "spTree")
            {
                walk_sp_tree(
                    zip,
                    sp_tree,
                    EmuTransform::identity(),
                    slide_cx_emu,
                    slide_cy_emu,
                    &theme,
                    &layout,
                    &slide_rels,
                    &mut elements,
                    &mut detected_title,
                );
            }

            let notes_path = slide_rels
                .by_id
                .values()
                .find(|(path, rtype)| {
                    rtype.ends_with("/notesSlide") || path.contains("/notesSlides/")
                })
                .map(|(path, _)| path.clone());
            let notes = notes_path
                .map(|np| parse_notes_text(zip, &np))
                .unwrap_or_default();

            let fallback_title = elements.iter().find_map(|el| match el {
                SlideElement::Shape { paragraphs, .. } => paragraphs
                    .iter()
                    .map(SlideParagraph::plain_text)
                    .find(|t| !t.trim().is_empty()),
                _ => None,
            });
            let title_text = detected_title
                .or(fallback_title)
                .map(|t| truncate_title(&t, 80))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| format!("Slide {}", index + 1));

            slides.push(Slide {
                index,
                title: title_text,
                background,
                elements,
                notes,
            });
        }

        Ok(Self {
            format: PresentationFormat::Pptx,
            title,
            slide_width_pt,
            slide_height_pt,
            slides,
            word_count: 0,
        })
    }

    fn parse_odp<R: Read + std::io::Seek>(zip: &mut ZipArchive<R>) -> Result<Self> {
        let title = read_zip_string(zip, "meta.xml").and_then(|xml| {
            let parsed = roxmltree::Document::parse(&xml).ok()?;
            parsed
                .descendants()
                .find(|n| n.is_element() && n.tag_name().name() == "title")
                .and_then(|n| n.text())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });

        let (slide_width_pt, slide_height_pt) = read_zip_string(zip, "styles.xml")
            .and_then(|xml| {
                let doc = roxmltree::Document::parse(&xml).ok()?;
                let props = doc
                    .descendants()
                    .find(|n| n.is_element() && n.tag_name().name() == "page-layout-properties")?;
                let w = props.attribute("page-width").and_then(parse_length_pt)?;
                let h = props.attribute("page-height").and_then(parse_length_pt)?;
                (w > 0.0 && h > 0.0).then_some((w, h))
            })
            .unwrap_or((DEFAULT_SLIDE_W_PT, DEFAULT_SLIDE_H_PT));

        let content_xml =
            read_zip_string(zip, "content.xml").context("ODP missing content.xml")?;
        let doc = roxmltree::Document::parse(&content_xml).context("Invalid ODP content.xml")?;

        let mut slides = Vec::new();
        for (index, page) in doc
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "page")
            .enumerate()
        {
            let mut elements = Vec::new();
            let mut auto_y = 0.08f32;

            for frame in page
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "frame")
            {
                let x = frame
                    .attribute("x")
                    .and_then(parse_length_pt)
                    .map(|v| v / slide_width_pt)
                    .unwrap_or(0.06);
                let y = frame
                    .attribute("y")
                    .and_then(parse_length_pt)
                    .map(|v| v / slide_height_pt)
                    .unwrap_or(auto_y);
                let w = frame
                    .attribute("width")
                    .and_then(parse_length_pt)
                    .map(|v| v / slide_width_pt)
                    .unwrap_or(0.88);
                let h = frame
                    .attribute("height")
                    .and_then(parse_length_pt)
                    .map(|v| v / slide_height_pt)
                    .unwrap_or(0.24);
                let rect = SlideRect { x, y, w, h }.clamped();
                auto_y = (auto_y + h + 0.04).min(0.8);

                if let Some(img_node) = frame
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "image")
                    && let Some(href) = img_node
                        .attributes()
                        .find(|a| a.name() == "href")
                        .map(|a| a.value().trim_start_matches("./"))
                    && let Some(image) = read_zip_image(zip, href)
                {
                    elements.push(SlideElement::Picture {
                        rect,
                        image,
                        alt: None,
                    });
                    continue;
                }

                if let Some(tbl) = frame
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "table")
                {
                    let mut rows = Vec::new();
                    for tr in tbl
                        .children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "table-row")
                    {
                        let mut row = Vec::new();
                        for tc in tr
                            .children()
                            .filter(|n| n.is_element() && n.tag_name().name() == "table-cell")
                        {
                            let mut txt = String::new();
                            for p in tc
                                .children()
                                .filter(|n| n.is_element() && n.tag_name().name() == "p")
                            {
                                if !txt.is_empty() {
                                    txt.push('\n');
                                }
                                collect_odf_text(p, &mut txt);
                            }
                            row.push(txt.trim().to_string());
                        }
                        if !row.is_empty() {
                            rows.push(row);
                        }
                    }
                    if !rows.is_empty() {
                        elements.push(SlideElement::Table { rect, rows });
                    }
                    continue;
                }

                if let Some(tb) = frame
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "text-box")
                {
                    let mut paragraphs = Vec::new();
                    let is_title = frame
                        .attribute("class")
                        .is_some_and(|c| c.contains("title"));
                    for ch in tb.children().filter(|n| n.is_element()) {
                        match ch.tag_name().name() {
                            "p" | "h" => {
                                let mut txt = String::new();
                                collect_odf_text(ch, &mut txt);
                                if !txt.trim().is_empty() {
                                    paragraphs.push(SlideParagraph {
                                        runs: vec![SlideRun {
                                            text: txt,
                                            bold: is_title,
                                            italic: false,
                                            underline: false,
                                            font_size_pt: Some(if is_title { 28.0 } else { 18.0 }),
                                            color: None,
                                        }],
                                        align: TextAlign::Left,
                                        bullet: None,
                                        level: 0,
                                    });
                                }
                            }
                            "list" => {
                                for li in ch
                                    .descendants()
                                    .filter(|n| n.is_element() && n.tag_name().name() == "p")
                                {
                                    let mut txt = String::new();
                                    collect_odf_text(li, &mut txt);
                                    if !txt.trim().is_empty() {
                                        paragraphs.push(SlideParagraph {
                                            runs: vec![SlideRun {
                                                text: txt,
                                                bold: false,
                                                italic: false,
                                                underline: false,
                                                font_size_pt: Some(18.0),
                                                color: None,
                                            }],
                                            align: TextAlign::Left,
                                            bullet: Some("•".to_string()),
                                            level: 0,
                                        });
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    if !paragraphs.is_empty() {
                        elements.push(SlideElement::Shape {
                            rect,
                            kind: ShapeKind::Rect,
                            fill: None,
                            stroke: None,
                            paragraphs,
                        });
                    }
                }
            }

            let notes = page
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "notes")
                .map(|notes_node| {
                    let mut lines = Vec::new();
                    for p in notes_node
                        .descendants()
                        .filter(|n| n.is_element() && n.tag_name().name() == "p")
                    {
                        let mut txt = String::new();
                        collect_odf_text(p, &mut txt);
                        if !txt.trim().is_empty() {
                            lines.push(txt.trim_end().to_string());
                        }
                    }
                    lines.join("\n")
                })
                .unwrap_or_default();

            let slide_title = elements
                .iter()
                .find_map(|el| match el {
                    SlideElement::Shape { paragraphs, .. } => paragraphs
                        .iter()
                        .map(SlideParagraph::plain_text)
                        .find(|t| !t.trim().is_empty()),
                    _ => None,
                })
                .or_else(|| page.attribute("name").map(|s| s.to_string()))
                .map(|t| truncate_title(&t, 80))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| format!("Slide {}", index + 1));

            slides.push(Slide {
                index,
                title: slide_title,
                background: SlideBackground::Default,
                elements,
                notes,
            });
        }

        Ok(Self {
            format: PresentationFormat::Odp,
            title,
            slide_width_pt,
            slide_height_pt,
            slides,
            word_count: 0,
        })
    }

    pub fn outline_headings(&self) -> Vec<OutlineHeading> {
        self.slides
            .iter()
            .map(|s| OutlineHeading {
                level: 1,
                title: format!("{}. {}", s.index + 1, s.title),
                line: s.index,
            })
            .collect()
    }

    pub fn slide_plain_text(slide: &Slide) -> String {
        let mut out = String::new();
        for el in &slide.elements {
            match el {
                SlideElement::Shape { paragraphs, .. } => {
                    for p in paragraphs {
                        let t = p.plain_text();
                        if !t.trim().is_empty() {
                            if !out.is_empty() {
                                out.push('\n');
                            }
                            out.push_str(t.trim());
                        }
                    }
                }
                SlideElement::Table { rows, .. } => {
                    for row in rows {
                        let line = row.join(" · ");
                        if !line.trim().is_empty() {
                            if !out.is_empty() {
                                out.push('\n');
                            }
                            out.push_str(&line);
                        }
                    }
                }
                SlideElement::Picture { alt: Some(a), .. } => {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(a);
                }
                SlideElement::Picture { alt: None, .. } => {}
            }
        }
        out
    }

    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        if let Some(title) = &self.title {
            out.push_str(&format!("# {title}\n\n"));
        }
        for slide in &self.slides {
            out.push_str(&format!("## Slide {}: {}\n\n", slide.index + 1, slide.title));
            for el in &slide.elements {
                match el {
                    SlideElement::Shape { paragraphs, .. } => {
                        for p in paragraphs {
                            let indent = "  ".repeat(p.level as usize);
                            let mut body = String::new();
                            for r in &p.runs {
                                let t = r.text.as_str();
                                if r.bold && r.italic {
                                    body.push_str(&format!("***{t}***"));
                                } else if r.bold {
                                    body.push_str(&format!("**{t}**"));
                                } else if r.italic {
                                    body.push_str(&format!("*{t}*"));
                                } else {
                                    body.push_str(t);
                                }
                            }
                            let trimmed = body.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            if p.bullet.is_some() {
                                out.push_str(&format!("{indent}- {trimmed}\n"));
                            } else {
                                out.push_str(&format!("{trimmed}\n\n"));
                            }
                        }
                    }
                    SlideElement::Table { rows, .. } => {
                        if let Some(first) = rows.first() {
                            let cols = first.len().max(1);
                            out.push_str("| ");
                            out.push_str(&first.join(" | "));
                            out.push_str(" |\n| ");
                            out.push_str(&vec!["---"; cols].join(" | "));
                            out.push_str(" |\n");
                            for row in rows.iter().skip(1) {
                                out.push_str("| ");
                                out.push_str(&row.join(" | "));
                                out.push_str(" |\n");
                            }
                            out.push('\n');
                        }
                    }
                    SlideElement::Picture { alt, .. } => {
                        if let Some(a) = alt {
                            out.push_str(&format!("*[Image: {a}]*\n\n"));
                        }
                    }
                }
            }
            if !slide.notes.trim().is_empty() {
                for (ix, line) in slide.notes.lines().enumerate() {
                    if ix == 0 {
                        out.push_str(&format!("> **Speaker Notes:** {line}\n"));
                    } else {
                        out.push_str(&format!("> {line}\n"));
                    }
                }
                out.push('\n');
            }
        }
        out
    }

    pub fn to_typst(&self) -> String {
        let mut out = String::from(
            "#set page(paper: \"presentation-16-9\", margin: 1.8cm)\n#set text(size: 16pt)\n\n",
        );
        for (ix, slide) in self.slides.iter().enumerate() {
            if ix > 0 {
                out.push_str("#pagebreak()\n\n");
            }
            out.push_str(&format!("= Slide {}: {}\n\n", slide.index + 1, slide.title));
            for el in &slide.elements {
                match el {
                    SlideElement::Shape { paragraphs, .. } => {
                        for p in paragraphs {
                            let mut line = String::new();
                            for r in &p.runs {
                                let esc = r.text.replace('*', "\\*").replace('_', "\\_");
                                if r.bold && r.italic {
                                    line.push_str(&format!("*_{esc}_*"));
                                } else if r.bold {
                                    line.push_str(&format!("*{esc}*"));
                                } else if r.italic {
                                    line.push_str(&format!("_{esc}_"));
                                } else {
                                    line.push_str(&esc);
                                }
                            }
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            if p.bullet.is_some() {
                                out.push_str(&format!("- {trimmed}\n"));
                            } else {
                                out.push_str(&format!("{trimmed}\n\n"));
                            }
                        }
                    }
                    SlideElement::Table { rows, .. } => {
                        if let Some(first) = rows.first() {
                            out.push_str(&format!("#table(\n  columns: {},\n", first.len().max(1)));
                            for row in rows {
                                for cell in row {
                                    let esc = cell.replace('[', "\\[").replace(']', "\\]");
                                    out.push_str(&format!("  [{esc}],"));
                                }
                                out.push('\n');
                            }
                            out.push_str(")\n\n");
                        }
                    }
                    SlideElement::Picture { alt, .. } => {
                        if let Some(a) = alt {
                            out.push_str(&format!("_Image: {a}_\n\n"));
                        }
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    // Tiny valid 1x1 PNG
    const TINY_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn loads_pptx_and_odp_and_exports_markdown_typst() {
        let tmp = tempdir().unwrap();

        let pptx_path = tmp.path().join("deck.pptx");
        {
            let file = File::create(&pptx_path).unwrap();
            let mut z = ZipWriter::new(file);
            let opts = SimpleFileOptions::default();

            z.start_file("docProps/core.xml", opts).unwrap();
            z.write_all(
                br#"<?xml version="1.0"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>VKarma Deck</dc:title></cp:coreProperties>"#,
            )
            .unwrap();

            z.start_file("ppt/theme/theme1.xml", opts).unwrap();
            z.write_all(
                br#"<?xml version="1.0"?><a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements><a:clrScheme name="VK"><a:dk1><a:srgbClr val="1F1F28"/></a:dk1><a:lt1><a:srgbClr val="DCD7BA"/></a:lt1><a:accent1><a:srgbClr val="E6C384"/></a:accent1></a:clrScheme></a:themeElements></a:theme>"#,
            )
            .unwrap();

            z.start_file("ppt/presentation.xml", opts).unwrap();
            z.write_all(
                br#"<?xml version="1.0"?><p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/><p:sldId id="257" r:id="rId2"/></p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/></p:presentation>"#,
            )
            .unwrap();

            z.start_file("ppt/_rels/presentation.xml.rels", opts).unwrap();
            z.write_all(
                br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide2.xml"/></Relationships>"#,
            )
            .unwrap();

            z.start_file("ppt/slideLayouts/slideLayout1.xml", opts).unwrap();
            z.write_all(
                br#"<?xml version="1.0"?><p:sldLayout xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:nvSpPr><p:cNvPr id="2" name="Title 1"/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x="609600" y="342900"/><a:ext cx="10972800" cy="914400"/></a:xfrm></p:spPr><p:txBody><a:lstStyle><a:lvl1pPr><a:defRPr sz="3600"/></a:lvl1pPr></a:lstStyle><a:p/></p:txBody></p:sp></p:spTree></p:cSld></p:sldLayout>"#,
            )
            .unwrap();

            z.start_file("ppt/media/img1.png", opts).unwrap();
            z.write_all(TINY_PNG).unwrap();

            z.start_file("ppt/slides/_rels/slide1.xml.rels", opts).unwrap();
            z.write_all(
                br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rLayout" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/><Relationship Id="rImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/img1.png"/><Relationship Id="rNotes" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide1.xml"/></Relationships>"#,
            )
            .unwrap();

            z.start_file("ppt/slides/slide1.xml", opts).unwrap();
            z.write_all(
                br#"<?xml version="1.0"?><p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:cSld><p:bg><p:bgPr><a:solidFill><a:schemeClr val="dk1"/></a:solidFill></p:bgPr></p:bg><p:spTree><p:sp><p:nvSpPr><p:cNvPr id="2" name="Title"/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:p><a:pPr algn="ctr"/><a:r><a:rPr b="1"><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></a:rPr><a:t>Hello VKarma</a:t></a:r></a:p></p:txBody></p:sp><p:pic><p:nvPicPr><p:cNvPr id="3" name="Logo" descr="VK Logo"/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rImg"/></p:blipFill><p:spPr><a:xfrm><a:off x="1219200" y="1800000"/><a:ext cx="2438400" cy="2438400"/></a:xfrm></p:spPr></p:pic></p:spTree></p:cSld></p:sld>"#,
            )
            .unwrap();

            z.start_file("ppt/notesSlides/notesSlide1.xml", opts).unwrap();
            z.write_all(
                br#"<?xml version="1.0"?><p:notes xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:nvSpPr><p:cNvPr id="2" name="Notes"/><p:nvPr><p:ph type="body"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>Remember to demo presenter mode.</a:t></a:r></a:p></p:txBody></p:sp><p:sp><p:nvSpPr><p:cNvPr id="3" name="Slide Num"/><p:nvPr><p:ph type="sldNum"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>1</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:notes>"#,
            )
            .unwrap();

            z.start_file("ppt/slides/slide2.xml", opts).unwrap();
            z.write_all(
                r#"<?xml version="1.0"?><p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:grpSp><p:grpSpPr><a:xfrm><a:off x="609600" y="342900"/><a:ext cx="6096000" cy="1800000"/><a:chOff x="0" y="0"/><a:chExt cx="6096000" cy="1800000"/></a:xfrm></p:grpSpPr><p:sp><p:nvSpPr><p:cNvPr id="4" name="Bullets"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="6096000" cy="1800000"/></a:xfrm><a:prstGeom prst="roundRect"/><a:solidFill><a:srgbClr val="2A2A37"/></a:solidFill></p:spPr><p:txBody><a:p><a:pPr><a:buChar char="•"/></a:pPr><a:r><a:t>Grouped bullet</a:t></a:r></a:p></p:txBody></p:sp></p:grpSp><p:graphicFrame><a:xfrm><a:off x="609600" y="2500000"/><a:ext cx="8000000" cy="2000000"/></a:xfrm><a:graphic><a:graphicData><a:tbl><a:tr><a:tc><a:txBody><a:p><a:r><a:t>Col A</a:t></a:r></a:p></a:txBody></a:tc><a:tc><a:txBody><a:p><a:r><a:t>Col B</a:t></a:r></a:p></a:txBody></a:tc></a:tr><a:tr><a:tc><a:txBody><a:p><a:r><a:t>1</a:t></a:r></a:p></a:txBody></a:tc><a:tc><a:txBody><a:p><a:r><a:t>2</a:t></a:r></a:p></a:txBody></a:tc></a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame></p:spTree></p:cSld></p:sld>"#.as_bytes(),
            )
            .unwrap();

            z.finish().unwrap();
        }

        let deck = PresentationDeck::load(&pptx_path).unwrap();
        assert_eq!(deck.format, PresentationFormat::Pptx);
        assert_eq!(deck.title.as_deref(), Some("VKarma Deck"));
        assert!((deck.slide_width_pt - 960.0).abs() < 0.5);
        assert!((deck.slide_height_pt - 540.0).abs() < 0.5);
        assert_eq!(deck.slides.len(), 2);

        let s1 = &deck.slides[0];
        assert_eq!(s1.title, "Hello VKarma");
        assert!(matches!(s1.background, SlideBackground::Solid(0x1f1f28)));
        assert_eq!(s1.notes, "Remember to demo presenter mode.");
        assert_eq!(s1.elements.len(), 2);
        match &s1.elements[0] {
            SlideElement::Shape {
                rect, paragraphs, ..
            } => {
                assert!((rect.x - 0.05).abs() < 0.01);
                assert_eq!(paragraphs[0].align, TextAlign::Center);
                assert!(paragraphs[0].runs[0].bold);
                assert_eq!(paragraphs[0].runs[0].color, Some(0xe6c384));
                assert_eq!(paragraphs[0].runs[0].font_size_pt, Some(36.0));
            }
            _ => panic!("expected title shape"),
        }
        assert!(matches!(
            &s1.elements[1],
            SlideElement::Picture {
                alt: Some(a), ..
            } if a == "VK Logo"
        ));

        let s2 = &deck.slides[1];
        assert_eq!(s2.elements.len(), 2);
        assert!(matches!(
            &s2.elements[0],
            SlideElement::Shape {
                kind: ShapeKind::RoundRect,
                fill: Some(0x2a2a37),
                ..
            }
        ));
        assert!(matches!(
            &s2.elements[1],
            SlideElement::Table { rows, .. } if rows.len() == 2 && rows[0] == vec!["Col A", "Col B"]
        ));

        let headings = deck.outline_headings();
        assert_eq!(headings.len(), 2);
        assert_eq!(headings[0].title, "1. Hello VKarma");

        let md = deck.to_markdown();
        assert!(md.contains("## Slide 1: Hello VKarma"));
        assert!(md.contains("**Speaker Notes:** Remember to demo presenter mode."));
        assert!(md.contains("| Col A | Col B |"));

        let typ = deck.to_typst();
        assert!(typ.contains("presentation-16-9"));
        assert!(typ.contains("#pagebreak()"));

        let odp_path = tmp.path().join("sample.odp");
        {
            let file = File::create(&odp_path).unwrap();
            let mut z = ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            z.start_file("content.xml", opts).unwrap();
            z.write_all(
                br#"<?xml version="1.0"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"><office:body><office:presentation><draw:page draw:name="Intro"><draw:frame presentation:class="title" svg:x="2cm" svg:y="1cm" svg:width="20cm" svg:height="3cm"><draw:text-box><text:p>ODP Hello</text:p></draw:text-box></draw:frame><presentation:notes><draw:frame><draw:text-box><text:p>ODP speaker note</text:p></draw:text-box></draw:frame></presentation:notes></draw:page></office:presentation></office:body></office:document-content>"#,
            )
            .unwrap();
            z.finish().unwrap();
        }
        let odp = PresentationDeck::load(&odp_path).unwrap();
        assert_eq!(odp.format, PresentationFormat::Odp);
        assert_eq!(odp.slides.len(), 1);
        assert_eq!(odp.slides[0].title, "ODP Hello");
        assert_eq!(odp.slides[0].notes, "ODP speaker note");
    }
}
