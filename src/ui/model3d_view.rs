use super::{PaneSide, TabKind, VKarmaApp};
use crate::formats::model3d::{Model3dFormat, Model3dScene};
use crate::formats::renderer3d::{Camera3d, GpuModel3d, RenderSettings3d, ShadingMode};
use crate::theme::{hex_alpha, hex_color, kd};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, ObjectFit, ParentElement, Pixels, Point, Render, RenderImage,
    ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled,
    StyledImage as _, Window, canvas, div, img, prelude::FluentBuilder as _, px,
};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub enum Model3dViewEvent {
    OpenFullTab(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragMode3d {
    Orbit,
    Pan,
}

fn format_count(n: usize) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn next_screenshot_path(src: &Path) -> PathBuf {
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("render");
    let parent = src.parent().unwrap_or_else(|| Path::new("."));
    let first = parent.join(format!("{stem}-render.png"));
    if !first.exists() {
        return first;
    }
    for i in 2..1000 {
        let cand = parent.join(format!("{stem}-render-{i}.png"));
        if !cand.exists() {
            return cand;
        }
    }
    first
}

pub struct Model3dView {
    pub path: PathBuf,
    pub format: Model3dFormat,
    pub compact_embed: bool,
    pub scene: Option<Model3dScene>,
    gpu_model: Option<GpuModel3d>,
    pub load_error: Option<String>,
    pub camera: Camera3d,
    pub settings: RenderSettings3d,
    pub mesh_visible: Vec<bool>,
    pub turntable: bool,
    pub show_hud: bool,
    pub show_inspector: bool,
    rendered_frame: Option<Arc<RenderImage>>,
    rendered_size: (u32, u32),
    dirty: bool,
    last_viewport_px: Rc<Cell<(u32, u32)>>,
    drag_mode: Option<DragMode3d>,
    last_mouse_pos: Option<Point<Pixels>>,
    focus_handle: FocusHandle,
    inspector_scroll: ScrollHandle,
}

impl Focusable for Model3dView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<Model3dViewEvent> for Model3dView {}

impl Model3dView {
    pub fn new(path: PathBuf, compact_embed: bool, cx: &mut Context<Self>) -> Self {
        let format = Model3dFormat::from_path(&path).unwrap_or(Model3dFormat::Glb);
        let mut settings = RenderSettings3d::default();
        if compact_embed {
            settings.show_grid = true;
            settings.bg_color = [0.011, 0.011, 0.015, 1.0];
        }

        let mut view = Self {
            path,
            format,
            compact_embed,
            scene: None,
            gpu_model: None,
            load_error: None,
            camera: Camera3d::fit_bounds([-1.0, -1.0, -1.0], [1.0, 1.0, 1.0]),
            settings,
            mesh_visible: Vec::new(),
            turntable: false,
            show_hud: !compact_embed,
            show_inspector: false,
            rendered_frame: None,
            rendered_size: (0, 0),
            dirty: true,
            last_viewport_px: Rc::new(Cell::new(if compact_embed {
                (640, 400)
            } else {
                (960, 640)
            })),
            drag_mode: None,
            last_mouse_pos: None,
            focus_handle: cx.focus_handle(),
            inspector_scroll: ScrollHandle::new(),
        };
        view.load_from_disk();
        view
    }

    fn load_from_disk(&mut self) {
        match Model3dScene::load(&self.path) {
            Ok(scene) => {
                self.format = scene.format;
                self.camera = Camera3d::fit_bounds(scene.bounds_min, scene.bounds_max);
                self.mesh_visible = scene.meshes.iter().map(|m| m.visible).collect();
                match GpuModel3d::from_scene(&scene) {
                    Ok(gpu) => {
                        self.gpu_model = Some(gpu);
                        self.load_error = None;
                    }
                    Err(err) => {
                        self.gpu_model = None;
                        self.load_error = Some(format!("GPU initialization failed: {err:#}"));
                    }
                }
                self.scene = Some(scene);
            }
            Err(err) => {
                self.scene = None;
                self.gpu_model = None;
                self.load_error = Some(format!("{err:#}"));
            }
        }
        self.dirty = true;
    }

    pub fn relocate_model(&mut self, new_path: PathBuf) {
        self.path = new_path;
    }

    pub fn reset_camera(&mut self, cx: &mut Context<Self>) {
        if let Some(scene) = &self.scene {
            let ortho = self.camera.orthographic;
            self.camera = Camera3d::fit_bounds(scene.bounds_min, scene.bounds_max);
            self.camera.orthographic = ortho;
            self.dirty = true;
            cx.notify();
        }
    }

    pub fn set_shading(&mut self, mode: ShadingMode, cx: &mut Context<Self>) {
        self.settings.shading = mode;
        self.dirty = true;
        cx.notify();
    }

    pub fn cycle_shading(&mut self, cx: &mut Context<Self>) {
        self.settings.shading = self.settings.shading.next();
        self.dirty = true;
        cx.notify();
    }

    pub fn toggle_wireframe_overlay(&mut self, cx: &mut Context<Self>) {
        self.settings.wireframe_overlay = !self.settings.wireframe_overlay;
        self.dirty = true;
        cx.notify();
    }

    pub fn toggle_grid(&mut self, cx: &mut Context<Self>) {
        self.settings.show_grid = !self.settings.show_grid;
        self.dirty = true;
        cx.notify();
    }

    pub fn toggle_bounds(&mut self, cx: &mut Context<Self>) {
        self.settings.show_bounds = !self.settings.show_bounds;
        self.dirty = true;
        cx.notify();
    }

    pub fn toggle_backface_cull(&mut self, cx: &mut Context<Self>) {
        self.settings.backface_cull = !self.settings.backface_cull;
        self.dirty = true;
        cx.notify();
    }

    pub fn toggle_flat_shading(&mut self, cx: &mut Context<Self>) {
        self.settings.flat_shading = !self.settings.flat_shading;
        self.dirty = true;
        cx.notify();
    }

    pub fn toggle_ortho(&mut self, cx: &mut Context<Self>) {
        self.camera.orthographic = !self.camera.orthographic;
        self.dirty = true;
        cx.notify();
    }

    pub fn toggle_turntable(&mut self, cx: &mut Context<Self>) {
        self.turntable = !self.turntable;
        self.dirty = true;
        cx.notify();
    }

    pub fn toggle_hud(&mut self, cx: &mut Context<Self>) {
        self.show_hud = !self.show_hud;
        cx.notify();
    }

    pub fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        self.show_inspector = !self.show_inspector;
        self.dirty = true;
        cx.notify();
    }

    pub fn toggle_mesh_visible(&mut self, idx: usize, cx: &mut Context<Self>) {
        if let Some(vis) = self.mesh_visible.get_mut(idx) {
            *vis = !*vis;
            self.dirty = true;
            cx.notify();
        }
    }

    pub fn show_all_meshes(&mut self, visible: bool, cx: &mut Context<Self>) {
        for v in &mut self.mesh_visible {
            *v = visible;
        }
        self.dirty = true;
        cx.notify();
    }

    pub fn capture_png_screenshot(&mut self) -> anyhow::Result<PathBuf> {
        let gpu = self
            .gpu_model
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("3D GPU renderer is not ready"))?;
        let (w, h) = self.last_viewport_px.get();
        let rw = w.clamp(640, 1920);
        let rh = h.clamp(400, 1440);
        let png = gpu.render_to_png_bytes(&self.camera, &self.settings, &self.mesh_visible, rw, rh)?;
        let dest = next_screenshot_path(&self.path);
        std::fs::write(&dest, png)?;
        Ok(dest)
    }

    pub fn summary(&self) -> String {
        if let Some(scene) = &self.scene {
            if scene.total_triangles == 0 && scene.total_vertices > 0 {
                format!(
                    "{} · {} pts",
                    scene.format.label(),
                    format_count(scene.total_vertices)
                )
            } else {
                format!(
                    "{} · {} tris · {} verts",
                    scene.format.label(),
                    format_count(scene.total_triangles),
                    format_count(scene.total_vertices)
                )
            }
        } else {
            self.format.label().to_string()
        }
    }

    fn ensure_rendered_frame(&mut self, window: &mut Window) {
        let (vp_w, vp_h) = self.last_viewport_px.get();
        let rw = vp_w.clamp(128, 1920);
        let rh = vp_h.clamp(128, 1440);
        let size_changed = (rw as i32 - self.rendered_size.0 as i32).abs() > 2
            || (rh as i32 - self.rendered_size.1 as i32).abs() > 2;

        if !self.dirty && !size_changed && self.rendered_frame.is_some() {
            return;
        }
        let Some(gpu) = self.gpu_model.as_mut() else {
            return;
        };
        match gpu.render_to_gpui(&self.camera, &self.settings, &self.mesh_visible, rw, rh) {
            Ok(frame) => {
                if let Some(prev) = self.rendered_frame.replace(frame) {
                    let _ = window.drop_image(prev);
                }
                self.rendered_size = (rw, rh);
                self.dirty = false;
            }
            Err(err) => {
                self.load_error = Some(format!("3D render failed: {err:#}"));
                self.dirty = false;
            }
        }
    }

    fn render_inspector_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(scene) = &self.scene else {
            return div().into_any_element();
        };
        let ext = [
            (scene.bounds_max[0] - scene.bounds_min[0]).abs(),
            (scene.bounds_max[1] - scene.bounds_min[1]).abs(),
            (scene.bounds_max[2] - scene.bounds_min[2]).abs(),
        ];

        v_flex()
            .w(px(236.))
            .h_full()
            .flex_shrink_0()
            .bg(hex_color(kd::BG_SIDEBAR))
            .border_l_1()
            .border_color(hex_color(kd::BORDER_SUBTLE))
            .child(
                v_flex()
                    .p_3()
                    .gap_1p5()
                    .border_b_1()
                    .border_color(hex_color(kd::BORDER_SUBTLE))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hex_color(kd::FG))
                            .child("Scene Info"),
                    )
                    .child(inspector_kv("Format", scene.format.label()))
                    .child(inspector_kv(
                        "Triangles",
                        &format_count(scene.total_triangles),
                    ))
                    .child(inspector_kv(
                        "Vertices",
                        &format_count(scene.total_vertices),
                    ))
                    .child(inspector_kv("Meshes", &scene.meshes.len().to_string()))
                    .child(inspector_kv(
                        "Materials",
                        &scene.materials.len().to_string(),
                    ))
                    .child(inspector_kv(
                        "Textures",
                        &scene.textures.len().to_string(),
                    ))
                    .child(inspector_kv(
                        "Bounds",
                        &format!("{:.2} × {:.2} × {:.2}", ext[0], ext[1], ext[2]),
                    )),
            )
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(hex_color(kd::BORDER_SUBTLE))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hex_color(kd::FG_MUTED))
                            .child(format!("Meshes ({})", scene.meshes.len())),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                Button::new("m3d-show-all")
                                    .ghost()
                                    .xsmall()
                                    .label("All")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_all_meshes(true, cx);
                                    })),
                            )
                            .child(
                                Button::new("m3d-hide-all")
                                    .ghost()
                                    .xsmall()
                                    .label("None")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_all_meshes(false, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .id("m3d-inspector-scroll")
                    .track_scroll(&self.inspector_scroll)
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scrollbar()
                    .p_2()
                    .child(v_flex().gap_1().children(scene.meshes.iter().enumerate().map(
                        |(ix, mesh)| {
                            let visible = self.mesh_visible.get(ix).copied().unwrap_or(true);
                            let mat_name = scene
                                .materials
                                .get(mesh.material_idx)
                                .map(|m| m.name.as_str())
                                .unwrap_or("Default");
                            let tris = if mesh.is_point_cloud {
                                format!("{} pts · {mat_name}", format_count(mesh.vertices.len()))
                            } else {
                                format!(
                                    "{} tris · {mat_name}",
                                    format_count(mesh.indices.len() / 3)
                                )
                            };
                            h_flex()
                                .id(("m3d-mesh-row", ix))
                                .w_full()
                                .px_2()
                                .py_1p5()
                                .gap_2()
                                .rounded(px(5.))
                                .cursor_pointer()
                                .bg(if visible {
                                    hex_color(kd::BG_PANEL)
                                } else {
                                    hex_color(kd::BG_DEEP)
                                })
                                .hover(|s| s.border_color(hex_color(kd::BORDER)))
                                .border_1()
                                .border_color(hex_color(kd::BORDER_SUBTLE))
                                .items_center()
                                .justify_between()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_mesh_visible(ix, cx);
                                }))
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(hex_color(if visible {
                                                    kd::FG
                                                } else {
                                                    kd::FG_MUTED
                                                }))
                                                .truncate()
                                                .child(mesh.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(hex_color(kd::FG_SUBTLE))
                                                .child(tris),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(hex_color(if visible {
                                            kd::AQUA
                                        } else {
                                            kd::FG_SUBTLE
                                        }))
                                        .child(if visible { "ON" } else { "OFF" }),
                                )
                        },
                    ))),
            )
            .into_any_element()
    }
}

fn inspector_kv(k: &str, v: &str) -> AnyElement {
    h_flex()
        .w_full()
        .justify_between()
        .gap_2()
        .child(div().text_xs().text_color(hex_color(kd::FG_MUTED)).child(k.to_string()))
        .child(div().text_xs().text_color(hex_color(kd::FG)).child(v.to_string()))
        .into_any_element()
}

impl Render for Model3dView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.turntable && self.gpu_model.is_some() {
            self.camera.yaw += 0.014;
            self.dirty = true;
            let entity = cx.entity();
            window.on_next_frame(move |_, cx| {
                cx.notify(entity.entity_id());
            });
        }

        self.ensure_rendered_frame(window);

        let vp_rc = Rc::clone(&self.last_viewport_px);
        let vp_tracker = canvas(
            move |bounds, window, _| {
                let nw = f32::from(bounds.size.width).round().max(128.0) as u32;
                let nh = f32::from(bounds.size.height).round().max(128.0) as u32;
                let prev = vp_rc.get();
                if (nw as i32 - prev.0 as i32).abs() > 2
                    || (nh as i32 - prev.1 as i32).abs() > 2
                {
                    vp_rc.set((nw, nh));
                    window.refresh();
                }
                bounds
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .size_full();

        let compact = self.compact_embed;
        let is_dragging = self.drag_mode.is_some();
        let frame_el: AnyElement = if let Some(err) = &self.load_error {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p_6()
                .child(
                    div()
                        .p_3()
                        .max_w(px(460.))
                        .rounded(px(8.))
                        .bg(hex_color(kd::BG_SIDEBAR))
                        .border_1()
                        .border_color(hex_color(kd::RED))
                        .text_xs()
                        .text_color(hex_color(kd::RED))
                        .child(err.clone()),
                )
                .into_any_element()
        } else if let Some(frame) = &self.rendered_frame {
            img(Arc::clone(frame))
                .size_full()
                .object_fit(ObjectFit::Fill)
                .into_any_element()
        } else {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(hex_color(kd::FG_MUTED))
                .child("Loading 3D scene…")
                .into_any_element()
        };

        let hud = (!compact && self.show_hud).then(|| {
            let ortho_tag = if self.camera.orthographic {
                "Ortho"
            } else {
                "Persp"
            };
            let wire_tag = if self.settings.wireframe_overlay {
                " + Wire"
            } else {
                ""
            };
            v_flex()
                .absolute()
                .left(px(12.))
                .bottom(px(12.))
                .px_2p5()
                .py_1p5()
                .gap_0p5()
                .rounded(px(6.))
                .bg(hex_alpha(0x100f14cc))
                .border_1()
                .border_color(hex_color(kd::BORDER_SUBTLE))
                .child(
                    div()
                        .text_xs()
                        .text_color(hex_color(kd::AQUA))
                        .child(format!(
                            "{} · {}{} · {}",
                            self.summary(),
                            self.settings.shading.label(),
                            wire_tag,
                            ortho_tag
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(hex_color(kd::FG_MUTED))
                        .child("LMB Orbit · RMB/Shift Pan · Scroll Zoom · W Wire · F Reset · 1-6 Mode · T Spin"),
                )
        });

        let compact_controls = compact.then(|| {
            let model_path = self.path.clone();
            let shading_lbl = self.settings.shading.label();
            let wire_on = self.settings.wireframe_overlay;
            h_flex()
                .absolute()
                .right(px(8.))
                .bottom(px(8.))
                .gap_1()
                .px_1p5()
                .py_1()
                .rounded(px(6.))
                .bg(hex_alpha(0x100f14d8))
                .border_1()
                .border_color(hex_color(kd::BORDER_SUBTLE))
                .items_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .px_1()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hex_color(kd::AQUA))
                        .child(self.format.label()),
                )
                .child(
                    Button::new(SharedString::from(format!(
                        "m3d-emb-wire-{:?}",
                        cx.entity_id()
                    )))
                    .with_variant(if wire_on {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Ghost
                    })
                    .xsmall()
                    .label("W")
                    .tooltip("Toggle Wireframe Overlay (W)")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_wireframe_overlay(cx);
                    })),
                )
                .child(
                    Button::new(SharedString::from(format!(
                        "m3d-emb-mode-{:?}",
                        cx.entity_id()
                    )))
                    .ghost()
                    .xsmall()
                    .label(shading_lbl)
                    .tooltip("Cycle Shading Mode")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cycle_shading(cx);
                    })),
                )
                .child(
                    Button::new(SharedString::from(format!(
                        "m3d-emb-rst-{:?}",
                        cx.entity_id()
                    )))
                    .ghost()
                    .xsmall()
                    .icon(IconName::RefreshCw)
                    .tooltip("Reset Camera (F)")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reset_camera(cx);
                    })),
                )
                .child(
                    Button::new(SharedString::from(format!(
                        "m3d-emb-open-{:?}",
                        cx.entity_id()
                    )))
                    .secondary()
                    .xsmall()
                    .icon(IconName::ExternalLink)
                    .tooltip("Open 3D Model in Full Tab")
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(Model3dViewEvent::OpenFullTab(model_path.clone()));
                    })),
                )
        });

        let viewport = div()
            .id(SharedString::from(format!(
                "m3d-vp-{:?}",
                cx.entity_id()
            )))
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .bg(hex_color(0x121218))
            .when(is_dragging, |d| d.cursor_grabbing())
            .when(!is_dragging, |d| d.cursor_grab())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    if compact {
                        cx.stop_propagation();
                    }
                    this.focus_handle.focus(window, cx);
                    if ev.click_count >= 2 {
                        this.reset_camera(cx);
                        this.drag_mode = None;
                        return;
                    }
                    this.drag_mode = Some(if ev.modifiers.shift {
                        DragMode3d::Pan
                    } else {
                        DragMode3d::Orbit
                    });
                    this.last_mouse_pos = Some(ev.position);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    if compact {
                        cx.stop_propagation();
                    }
                    this.focus_handle.focus(window, cx);
                    this.drag_mode = Some(DragMode3d::Pan);
                    this.last_mouse_pos = Some(ev.position);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    if compact {
                        cx.stop_propagation();
                    }
                    this.focus_handle.focus(window, cx);
                    this.drag_mode = Some(DragMode3d::Pan);
                    this.last_mouse_pos = Some(ev.position);
                    cx.notify();
                }),
            )
            .on_mouse_move(
                cx.listener(move |this, ev: &MouseMoveEvent, _window, cx| {
                    let Some(mode) = this.drag_mode else {
                        return;
                    };
                    if !ev.pressed_button.is_some() {
                        this.drag_mode = None;
                        this.last_mouse_pos = None;
                        return;
                    }
                    if compact {
                        cx.stop_propagation();
                    }
                    if let Some(prev) = this.last_mouse_pos {
                        let dx = f32::from(ev.position.x - prev.x);
                        let dy = f32::from(ev.position.y - prev.y);
                        if dx.abs() > 0.01 || dy.abs() > 0.01 {
                            match mode {
                                DragMode3d::Orbit => this.camera.orbit(dx, dy),
                                DragMode3d::Pan => {
                                    let (vw, vh) = this.last_viewport_px.get();
                                    this.camera.pan(dx, dy, vw as f32, vh as f32);
                                }
                            }
                            this.dirty = true;
                            cx.notify();
                        }
                    }
                    this.last_mouse_pos = Some(ev.position);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.drag_mode = None;
                    this.last_mouse_pos = None;
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _, _, _| {
                    this.drag_mode = None;
                    this.last_mouse_pos = None;
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, _, _, _| {
                    this.drag_mode = None;
                    this.last_mouse_pos = None;
                }),
            )
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
                let allow_zoom = !compact
                    || this.focus_handle.is_focused(window)
                    || ev.modifiers.control
                    || ev.modifiers.platform;
                if !allow_zoom {
                    return;
                }
                let d = ev.delta.pixel_delta(px(48.));
                let dy = f32::from(d.y);
                if dy.abs() <= 0.01 {
                    return;
                }
                cx.stop_propagation();
                let steps = (dy / 48.0).clamp(-3.0, 3.0);
                let factor = 0.88_f32.powf(steps);
                this.camera.zoom(factor);
                this.dirty = true;
                cx.notify();
            }))
            .child(vp_tracker)
            .child(frame_el)
            .when_some(hud, |vp, h| vp.child(h))
            .when_some(compact_controls, |vp, cc| vp.child(cc));

        let inspector = (!compact && self.show_inspector).then(|| self.render_inspector_sidebar(cx));

        let mut root = div()
            .id(SharedString::from(format!(
                "m3d-root-{:?}",
                cx.entity_id()
            )))
            .size_full()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let ctrl = ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform;
                match ev.keystroke.key.as_str() {
                    "f" | "." | "r" => {
                        this.reset_camera(cx);
                        cx.stop_propagation();
                    }
                    "w" => {
                        this.toggle_wireframe_overlay(cx);
                        cx.stop_propagation();
                    }
                    "g" => {
                        this.toggle_grid(cx);
                        cx.stop_propagation();
                    }
                    "b" => {
                        this.toggle_bounds(cx);
                        cx.stop_propagation();
                    }
                    "c" if !ctrl => {
                        this.toggle_backface_cull(cx);
                        cx.stop_propagation();
                    }
                    "n" => {
                        this.toggle_flat_shading(cx);
                        cx.stop_propagation();
                    }
                    "o" | "5" => {
                        this.toggle_ortho(cx);
                        cx.stop_propagation();
                    }
                    "t" if !ctrl => {
                        this.toggle_turntable(cx);
                        cx.stop_propagation();
                    }
                    "i" => {
                        this.toggle_hud(cx);
                        cx.stop_propagation();
                    }
                    "1" => {
                        if ctrl {
                            this.camera.set_preset_view(std::f32::consts::PI, 0.0);
                        } else {
                            this.set_shading(ShadingMode::Lit, cx);
                        }
                        this.dirty = true;
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "2" => {
                        this.set_shading(ShadingMode::Clay, cx);
                        cx.stop_propagation();
                    }
                    "3" => {
                        if ctrl {
                            this.camera.set_preset_view(-std::f32::consts::FRAC_PI_2, 0.0);
                            this.dirty = true;
                            cx.notify();
                        } else {
                            this.set_shading(ShadingMode::Wireframe, cx);
                        }
                        cx.stop_propagation();
                    }
                    "4" => {
                        this.set_shading(ShadingMode::Normals, cx);
                        cx.stop_propagation();
                    }
                    "6" => {
                        this.set_shading(ShadingMode::UvChecker, cx);
                        cx.stop_propagation();
                    }
                    "7" if ctrl => {
                        this.camera.set_preset_view(0.0, 1.54);
                        this.dirty = true;
                        cx.notify();
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }));

        root = root.child(
            h_flex()
                .size_full()
                .child(viewport)
                .when_some(inspector, |row, insp| row.child(insp)),
        );
        root.into_any_element()
    }
}

pub fn render_model3d_tab(
    app: &VKarmaApp,
    _side: PaneSide,
    tab: &super::DocumentTab,
    cx: &mut Context<VKarmaApp>,
) -> impl IntoElement {
    let TabKind::Model3d {
        view,
        file_size_bytes,
    } = &tab.kind
    else {
        return div().into_any_element();
    };

    let tab_id = tab.id;
    let rel_path = tab.rel_path.clone();
    let open_path = tab.path.clone();
    let kb = *file_size_bytes as f64 / 1024.0;
    let zen_mode = app.zen_mode;

    let mv = view.read(cx);
    let summary = mv.summary();
    let cur_mode = mv.settings.shading;
    let wire_on = mv.settings.wireframe_overlay;
    let grid_on = mv.settings.show_grid;
    let bounds_on = mv.settings.show_bounds;
    let ortho_on = mv.camera.orthographic;
    let flat_on = mv.settings.flat_shading;
    let spin_on = mv.turntable;
    let insp_on = mv.show_inspector;

    let v_wire = view.clone();
    let v_grid = view.clone();
    let v_box = view.clone();
    let v_ortho = view.clone();
    let v_flat = view.clone();
    let v_spin = view.clone();
    let v_rst = view.clone();
    let v_insp = view.clone();
    let v_shot = view.clone();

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
                        .text_color(hex_color(kd::AQUA))
                        .truncate()
                        .child(format!("{summary} · {kb:.1} KB")),
                ),
        )
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .flex_shrink_0()
                .children(ShadingMode::ALL.into_iter().map(|mode| {
                    let v_mode = view.clone();
                    let active = cur_mode == mode;
                    Button::new(SharedString::from(format!(
                        "m3d-mode-{}-{tab_id}",
                        mode.label()
                    )))
                    .with_variant(if active {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Ghost
                    })
                    .xsmall()
                    .label(mode.label())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        v_mode.update(cx, |v, cx| v.set_shading(mode, cx));
                    }))
                }))
                .child(div().w(px(1.)).h(px(16.)).bg(hex_color(kd::BORDER_SUBTLE)))
                .child(
                    Button::new(SharedString::from(format!("m3d-wire-{tab_id}")))
                        .with_variant(if wire_on {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label("Wire+")
                        .tooltip("Wireframe Overlay (W)")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_wire.update(cx, |v, cx| v.toggle_wireframe_overlay(cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("m3d-grid-{tab_id}")))
                        .with_variant(if grid_on {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label("Grid")
                        .tooltip("Toggle Grid & Axes (G)")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_grid.update(cx, |v, cx| v.toggle_grid(cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("m3d-box-{tab_id}")))
                        .with_variant(if bounds_on {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label("Box")
                        .tooltip("Toggle Bounding Box (B)")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_box.update(cx, |v, cx| v.toggle_bounds(cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("m3d-ortho-{tab_id}")))
                        .with_variant(if ortho_on {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label(if ortho_on { "Ortho" } else { "Persp" })
                        .tooltip("Toggle Perspective / Orthographic (O / 5)")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_ortho.update(cx, |v, cx| v.toggle_ortho(cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("m3d-flat-{tab_id}")))
                        .with_variant(if flat_on {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label("Flat")
                        .tooltip("Toggle Flat / Smooth Shading (N)")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_flat.update(cx, |v, cx| v.toggle_flat_shading(cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("m3d-spin-{tab_id}")))
                        .with_variant(if spin_on {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .label("Spin")
                        .tooltip("Turntable Auto-Spin (T)")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_spin.update(cx, |v, cx| v.toggle_turntable(cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("m3d-rst-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::RefreshCw)
                        .tooltip("Reset Camera (F)")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_rst.update(cx, |v, cx| v.reset_camera(cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("m3d-insp-{tab_id}")))
                        .with_variant(if insp_on {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .xsmall()
                        .icon(IconName::Columns2)
                        .tooltip("Toggle Scene Inspector")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            v_insp.update(cx, |v, cx| v.toggle_inspector(cx));
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("m3d-shot-{tab_id}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Copy)
                        .label("PNG")
                        .tooltip("Save Render Screenshot to PNG")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let res = v_shot.update(cx, |v, _| v.capture_png_screenshot());
                            match res {
                                Ok(dest) => {
                                    this.refresh_vault_index(cx);
                                    this.toast_ok(format!("Saved {}", dest.display()), window, cx);
                                }
                                Err(err) => {
                                    this.toast_err(format!("Screenshot failed: {err}"), window, cx);
                                }
                            }
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("m3d-ext-{tab_id}")))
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
                                    format!("Failed to open external 3D viewer: {err}"),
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
        .when(!zen_mode, |this| this.child(header))
        .child(div().flex_1().min_h_0().w_full().child(view.clone()))
        .into_any_element()
}
