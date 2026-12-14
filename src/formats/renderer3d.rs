use crate::formats::model3d::{Model3dScene, Vertex3d};
use anyhow::{Context, Result, anyhow};
use glam::{Mat4, Vec3, Vec4};
use gpui_kit::RenderImage;
use image::{Frame, RgbaImage};
use smallvec::SmallVec;
use std::borrow::Cow;
use std::io::Cursor;
use std::sync::{Arc, OnceLock};
use wgpu::util::DeviceExt;

const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const MSAA_SAMPLES: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadingMode {
    Lit,
    Clay,
    Wireframe,
    Normals,
    Unlit,
    UvChecker,
}

impl ShadingMode {
    pub const ALL: [Self; 6] = [
        Self::Lit,
        Self::Clay,
        Self::Wireframe,
        Self::Normals,
        Self::Unlit,
        Self::UvChecker,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Lit => "Lit",
            Self::Clay => "Clay",
            Self::Wireframe => "Wire",
            Self::Normals => "Normals",
            Self::Unlit => "Unlit",
            Self::UvChecker => "UV",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Lit => Self::Clay,
            Self::Clay => Self::Wireframe,
            Self::Wireframe => Self::Normals,
            Self::Normals => Self::Unlit,
            Self::Unlit => Self::UvChecker,
            Self::UvChecker => Self::Lit,
        }
    }

    fn as_u32(self) -> u32 {
        match self {
            Self::Lit => 0,
            Self::Clay => 1,
            Self::Wireframe => 2,
            Self::Normals => 3,
            Self::Unlit => 4,
            Self::UvChecker => 5,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Camera3d {
    pub target: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub fov_y_deg: f32,
    pub orthographic: bool,
    pub scene_radius: f32,
}

impl Camera3d {
    pub fn fit_bounds(min: [f32; 3], max: [f32; 3]) -> Self {
        let vmin = Vec3::from_array(min);
        let vmax = Vec3::from_array(max);
        let center = (vmin + vmax) * 0.5;
        let extent = vmax - vmin;
        let radius = (extent.length() * 0.5).max(0.25);
        let fov_deg = 45.0f32;
        let half_fov = (fov_deg * 0.5).to_radians();
        let dist = (radius / half_fov.sin()) * 1.15;
        Self {
            target: center,
            yaw: 0.65,
            pitch: 0.38,
            distance: dist.max(0.1),
            fov_y_deg: fov_deg,
            orthographic: false,
            scene_radius: radius,
        }
    }

    pub fn orbit(&mut self, dx_px: f32, dy_px: f32) {
        self.yaw -= dx_px * 0.0085;
        self.pitch = (self.pitch + dy_px * 0.0085).clamp(-1.54, 1.54);
    }

    pub fn pan(&mut self, dx_px: f32, dy_px: f32, _vp_w: f32, vp_h: f32) {
        let h = vp_h.max(100.0);
        let world_h = if self.orthographic {
            self.distance * 0.9
        } else {
            2.0 * self.distance * (self.fov_y_deg.to_radians() * 0.5).tan()
        };
        let scale = world_h / h;
        let eye_dir = self.eye_offset_dir();
        let forward = (-eye_dir).normalize_or_zero();
        let right = forward.cross(Vec3::Y).normalize_or_zero();
        let up = right.cross(forward).normalize_or_zero();
        self.target -= right * (dx_px * scale);
        self.target += up * (dy_px * scale);
    }

    pub fn zoom(&mut self, factor: f32) {
        let min_d = (self.scene_radius * 0.06).max(0.02);
        let max_d = (self.scene_radius * 45.0).max(50.0);
        self.distance = (self.distance * factor).clamp(min_d, max_d);
    }

    pub fn set_preset_view(&mut self, yaw: f32, pitch: f32) {
        self.yaw = yaw;
        self.pitch = pitch.clamp(-1.54, 1.54);
    }

    fn eye_offset_dir(&self) -> Vec3 {
        let cp = self.pitch.cos();
        Vec3::new(
            self.yaw.sin() * cp,
            self.pitch.sin(),
            self.yaw.cos() * cp,
        )
        .normalize()
    }

    pub fn view_proj_and_eye(&self, aspect: f32) -> (Mat4, Vec3) {
        let safe_aspect = aspect.clamp(0.1, 10.0);
        let eye = self.target + self.eye_offset_dir() * self.distance;
        let view = mat4_look_at_rh(eye, self.target, Vec3::Y);
        let near = (self.distance * 0.01).max(0.005).min(self.scene_radius * 0.1);
        let far = (self.distance + self.scene_radius * 12.0).max(near + 20.0);
        let proj = if self.orthographic {
            let half_h = self.distance * (self.fov_y_deg.to_radians() * 0.5).tan();
            let half_w = half_h * safe_aspect;
            mat4_orthographic_rh(-half_w, half_w, -half_h, half_h, -far, far)
        } else {
            mat4_perspective_rh(self.fov_y_deg.to_radians(), safe_aspect, near, far)
        };
        (proj * view, eye)
    }
}

fn mat4_look_at_rh(eye: Vec3, center: Vec3, up: Vec3) -> Mat4 {
    let f = (center - eye).normalize_or_zero();
    let s = f.cross(up).normalize_or_zero();
    let u = s.cross(f);
    Mat4::from_cols(
        Vec4::new(s.x, u.x, -f.x, 0.0),
        Vec4::new(s.y, u.y, -f.y, 0.0),
        Vec4::new(s.z, u.z, -f.z, 0.0),
        Vec4::new(-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0),
    )
}

fn mat4_perspective_rh(fov_y_rad: f32, aspect: f32, z_near: f32, z_far: f32) -> Mat4 {
    let f = 1.0 / (0.5 * fov_y_rad).tan().max(1e-6);
    let r = z_far / (z_near - z_far);
    Mat4::from_cols(
        Vec4::new(f / aspect, 0.0, 0.0, 0.0),
        Vec4::new(0.0, f, 0.0, 0.0),
        Vec4::new(0.0, 0.0, r, -1.0),
        Vec4::new(0.0, 0.0, r * z_near, 0.0),
    )
}

fn mat4_orthographic_rh(
    left: f32,
    right: f32,
    bottom: f32,
    top: f32,
    near: f32,
    far: f32,
) -> Mat4 {
    let rml = (right - left).max(1e-6);
    let tmb = (top - bottom).max(1e-6);
    let fmn = (far - near).max(1e-6);
    Mat4::from_cols(
        Vec4::new(2.0 / rml, 0.0, 0.0, 0.0),
        Vec4::new(0.0, 2.0 / tmb, 0.0, 0.0),
        Vec4::new(0.0, 0.0, -1.0 / fmn, 0.0),
        Vec4::new(
            -(right + left) / rml,
            -(top + bottom) / tmb,
            -near / fmn,
            1.0,
        ),
    )
}

#[derive(Debug, Clone)]
pub struct RenderSettings3d {
    pub shading: ShadingMode,
    pub wireframe_overlay: bool,
    pub show_grid: bool,
    pub show_bounds: bool,
    pub backface_cull: bool,
    pub flat_shading: bool,
    pub bg_color: [f32; 4],
}

impl Default for RenderSettings3d {
    fn default() -> Self {
        Self {
            shading: ShadingMode::Lit,
            wireframe_overlay: false,
            show_grid: true,
            show_bounds: false,
            backface_cull: false,
            flat_shading: false,
            bg_color: [0.014, 0.014, 0.018, 1.0],
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct FrameUniforms {
    view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    base_color: [f32; 4],
    emissive_and_flags: [f32; 4], // xyz = emissive, w = shading_mode as f32
    pbr_and_toggles: [f32; 4],    // x = metallic, y = roughness, z = has_tex (0/1), w = flat (0/1)
}

#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct LineVertex {
    position: [f32; 3],
    color: [f32; 4],
}

const SHADER_MESH_WGSL: &str = r#"
struct FrameUniforms {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    base_color: vec4<f32>,
    emissive_and_flags: vec4<f32>,
    pbr_and_toggles: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u_frame: FrameUniforms;
@group(0) @binding(1) var t_albedo: texture_2d<f32>;
@group(0) @binding(2) var s_albedo: sampler;

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip_pos = u_frame.view_proj * vec4<f32>(in.position, 1.0);
    out.world_pos = in.position;
    out.normal = in.normal;
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fs_main(in: VsOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let mode = u32(u_frame.emissive_and_flags.w + 0.5);

    if (mode == 2u) {
        return vec4<f32>(0.55, 0.72, 0.90, 1.0);
    }

    var n = normalize(in.normal);
    if (u_frame.pbr_and_toggles.w > 0.5) {
        let dpdx = dpdx(in.world_pos);
        let dpdy = dpdy(in.world_pos);
        let fn_raw = cross(dpdx, dpdy);
        if (dot(fn_raw, fn_raw) > 1e-12) {
            n = normalize(fn_raw);
        }
    }
    if (!front_facing) {
        n = -n;
    }

    if (mode == 3u) {
        return vec4<f32>(n * 0.5 + vec3<f32>(0.5), 1.0);
    }

    var tex_sample = vec4<f32>(1.0);
    if (u_frame.pbr_and_toggles.z > 0.5) {
        tex_sample = textureSample(t_albedo, s_albedo, in.uv);
    }
    let albedo = u_frame.base_color.rgb * in.color.rgb * tex_sample.rgb;

    if (mode == 4u) {
        return vec4<f32>(albedo + u_frame.emissive_and_flags.rgb, 1.0);
    }

    if (mode == 5u) {
        let cell = floor(in.uv * 16.0);
        let chk = (cell.x + cell.y) - 2.0 * floor((cell.x + cell.y) * 0.5);
        let c1 = vec3<f32>(0.15, 0.17, 0.22);
        let c2 = vec3<f32>(0.76, 0.78, 0.84);
        let grid_col = mix(c1, c2, chk);
        let diff = max(dot(n, normalize(vec3<f32>(0.4, 0.8, 0.5))), 0.0) * 0.45 + 0.55;
        return vec4<f32>(grid_col * diff, 1.0);
    }

    let v = normalize(u_frame.camera_pos.xyz - in.world_pos);

    if (mode == 1u) {
        // Sculptural matte clay shading
        let key_dir = normalize(vec3<f32>(0.55, 0.78, 0.45));
        let fill_dir = normalize(vec3<f32>(-0.7, 0.25, -0.35));
        let rim_dir = normalize(vec3<f32>(0.0, 0.4, -0.9));
        let key = max(dot(n, key_dir), 0.0) * 0.82;
        let fill = max(dot(n, fill_dir), 0.0) * 0.24;
        let rim = pow(1.0 - max(dot(n, v), 0.0), 3.0) * max(dot(n, rim_dir), 0.0) * 0.35;
        let hemi = mix(vec3<f32>(0.10, 0.11, 0.13), vec3<f32>(0.24, 0.24, 0.26), n.y * 0.5 + 0.5);
        let clay = vec3<f32>(0.68, 0.65, 0.60) * (key + fill + hemi.x) + vec3<f32>(0.85, 0.88, 0.95) * rim;
        return vec4<f32>(aces_tonemap(clay), 1.0);
    }

    // Mode 0: Studio 3-point PBR-like lighting + hemisphere ambient
    let metallic = clamp(u_frame.pbr_and_toggles.x, 0.0, 1.0);
    let roughness = clamp(u_frame.pbr_and_toggles.y, 0.06, 1.0);
    let spec_pow = mix(96.0, 8.0, roughness * roughness);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let diff_albedo = albedo * (1.0 - metallic * 0.85);

    let l1 = normalize(vec3<f32>(0.55, 0.80, 0.55));
    let l2 = normalize(vec3<f32>(-0.75, 0.25, 0.20));
    let l3 = normalize(vec3<f32>(0.10, 0.45, -0.88));

    let h1 = normalize(l1 + v);
    let h2 = normalize(l2 + v);
    let h3 = normalize(l3 + v);

    let d1 = max(dot(n, l1), 0.0);
    let d2 = max(dot(n, l2), 0.0);
    let d3 = max(dot(n, l3), 0.0);

    let s1 = pow(max(dot(n, h1), 0.0), spec_pow) * (0.25 + 0.75 * (1.0 - roughness));
    let s2 = pow(max(dot(n, h2), 0.0), spec_pow * 0.7) * 0.2;
    let s3 = pow(max(dot(n, h3), 0.0), spec_pow * 0.7) * 0.35;

    let sky = vec3<f32>(0.22, 0.25, 0.32);
    let ground = vec3<f32>(0.08, 0.08, 0.09);
    let ambient = diff_albedo * mix(ground, sky, n.y * 0.5 + 0.5);

    let key_col = vec3<f32>(1.05, 1.02, 0.96);
    let fill_col = vec3<f32>(0.36, 0.44, 0.58);
    let rim_col = vec3<f32>(0.55, 0.62, 0.75);

    var lit = ambient
        + diff_albedo * (key_col * d1 + fill_col * d2 + rim_col * d3)
        + f0 * (key_col * s1 + fill_col * s2 + rim_col * s3)
        + u_frame.emissive_and_flags.rgb;

    return vec4<f32>(aces_tonemap(lit), 1.0);
}

@fragment
fn fs_wire() -> @location(0) vec4<f32> {
    return vec4<f32>(0.58, 0.78, 0.96, 0.85);
}
"#;

const SHADER_LINES_WGSL: &str = r#"
struct FrameUniforms {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    base_color: vec4<f32>,
    emissive_and_flags: vec4<f32>,
    pbr_and_toggles: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u_frame: FrameUniforms;

struct LineIn {
    @location(0) position: vec3<f32>,
    @location(1) color: vec4<f32>,
};

struct LineOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_line(in: LineIn) -> LineOut {
    var out: LineOut;
    out.clip_pos = u_frame.view_proj * vec4<f32>(in.position, 1.0);
    out.color = in.color;
    return out;
}

@fragment
fn fs_line(in: LineOut) -> @location(0) vec4<f32> {
    return in.color;
}
"#;

pub struct Gpu3dContext {
    device: wgpu::Device,
    queue: wgpu::Queue,
    supports_polygon_line: bool,
    mesh_bgl: wgpu::BindGroupLayout,
    line_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    fallback_tex_view: wgpu::TextureView,
    mesh_pipeline_cull: wgpu::RenderPipeline,
    mesh_pipeline_nocull: wgpu::RenderPipeline,
    wire_pipeline: wgpu::RenderPipeline,
    line_pipeline: wgpu::RenderPipeline,
    point_pipeline: wgpu::RenderPipeline,
}

static GPU_3D_CONTEXT: OnceLock<std::result::Result<Arc<Gpu3dContext>, String>> = OnceLock::new();

pub fn get_gpu_3d_context() -> Result<Arc<Gpu3dContext>> {
    let res = GPU_3D_CONTEXT.get_or_init(|| init_gpu_3d_context().map_err(|e| format!("{e:#}")));
    match res {
        Ok(ctx) => Ok(Arc::clone(ctx)),
        Err(msg) => Err(anyhow!("{msg}")),
    }
}

fn init_gpu_3d_context() -> Result<Arc<Gpu3dContext>> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .or_else(|_| {
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            force_fallback_adapter: true,
            compatible_surface: None,
            apply_limit_buckets: false,
        }))
    })
    .context("No WGPU GPU adapter available for 3D viewer")?;

    let supports_polygon_line = adapter
        .features()
        .contains(wgpu::Features::POLYGON_MODE_LINE);
    let required_features = if supports_polygon_line {
        wgpu::Features::POLYGON_MODE_LINE
    } else {
        wgpu::Features::empty()
    };

    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("vkarma_3d_device"),
        required_features,
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::Performance,
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        trace: wgpu::Trace::Off,
    }))
    .context("Failed to request WGPU device for 3D viewer")?;

    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("vkarma_3d_sampler"),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    });

    let fallback_tex = device.create_texture_with_data(
        &queue,
        &wgpu::TextureDescriptor {
            label: Some("vkarma_3d_white_tex"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &[255u8, 255, 255, 255],
    );
    let fallback_tex_view = fallback_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let mesh_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("vkarma_3d_mesh_bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });

    let line_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("vkarma_3d_line_bgl"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });

    let mesh_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("vkarma_3d_mesh_wgsl"),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(SHADER_MESH_WGSL)),
    });
    let line_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("vkarma_3d_lines_wgsl"),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(SHADER_LINES_WGSL)),
    });

    let mesh_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("vkarma_3d_mesh_pl"),
        bind_group_layouts: &[Some(&mesh_bgl)],
        immediate_size: 0,
    });
    let line_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("vkarma_3d_line_pl"),
        bind_group_layouts: &[Some(&line_bgl)],
        immediate_size: 0,
    });

    let vertex_attrs = [
        wgpu::VertexAttribute {
            offset: 0,
            shader_location: 0,
            format: wgpu::VertexFormat::Float32x3,
        },
        wgpu::VertexAttribute {
            offset: 12,
            shader_location: 1,
            format: wgpu::VertexFormat::Float32x3,
        },
        wgpu::VertexAttribute {
            offset: 24,
            shader_location: 2,
            format: wgpu::VertexFormat::Float32x2,
        },
        wgpu::VertexAttribute {
            offset: 32,
            shader_location: 3,
            format: wgpu::VertexFormat::Float32x4,
        },
    ];
    let mesh_vbl = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Vertex3d>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &vertex_attrs,
    };

    let make_mesh_pipeline = |label: &str,
                              fs_entry: &str,
                              cull_mode: Option<wgpu::Face>,
                              polygon_mode: wgpu::PolygonMode,
                              topology: wgpu::PrimitiveTopology,
                              bias: wgpu::DepthBiasState| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&mesh_pl),
            vertex: wgpu::VertexState {
                module: &mesh_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(mesh_vbl.clone())],
            },
            fragment: Some(wgpu::FragmentState {
                module: &mesh_shader,
                entry_point: Some(fs_entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: OFFSCREEN_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode,
                unclipped_depth: false,
                polygon_mode,
                conservative: false,
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias,
            }),
            multisample: wgpu::MultisampleState {
                count: MSAA_SAMPLES,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache: None,
        })
    };

    let mesh_pipeline_cull = make_mesh_pipeline(
        "vkarma_3d_mesh_cull",
        "fs_main",
        Some(wgpu::Face::Back),
        wgpu::PolygonMode::Fill,
        wgpu::PrimitiveTopology::TriangleList,
        wgpu::DepthBiasState::default(),
    );
    let mesh_pipeline_nocull = make_mesh_pipeline(
        "vkarma_3d_mesh_nocull",
        "fs_main",
        None,
        wgpu::PolygonMode::Fill,
        wgpu::PrimitiveTopology::TriangleList,
        wgpu::DepthBiasState::default(),
    );
    let wire_pipeline = if supports_polygon_line {
        make_mesh_pipeline(
            "vkarma_3d_wire_poly",
            "fs_wire",
            None,
            wgpu::PolygonMode::Line,
            wgpu::PrimitiveTopology::TriangleList,
            wgpu::DepthBiasState {
                constant: -2,
                slope_scale: -1.0,
                clamp: 0.0,
            },
        )
    } else {
        make_mesh_pipeline(
            "vkarma_3d_wire_lines",
            "fs_wire",
            None,
            wgpu::PolygonMode::Fill,
            wgpu::PrimitiveTopology::LineList,
            wgpu::DepthBiasState {
                constant: -2,
                slope_scale: -1.0,
                clamp: 0.0,
            },
        )
    };
    let point_pipeline = make_mesh_pipeline(
        "vkarma_3d_points",
        "fs_main",
        None,
        wgpu::PolygonMode::Fill,
        wgpu::PrimitiveTopology::PointList,
        wgpu::DepthBiasState::default(),
    );

    let line_attrs = [
        wgpu::VertexAttribute {
            offset: 0,
            shader_location: 0,
            format: wgpu::VertexFormat::Float32x3,
        },
        wgpu::VertexAttribute {
            offset: 12,
            shader_location: 1,
            format: wgpu::VertexFormat::Float32x4,
        },
    ];
    let line_vbl = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<LineVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &line_attrs,
    };
    let line_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("vkarma_3d_line_pipeline"),
        layout: Some(&line_pl),
        vertex: wgpu::VertexState {
            module: &line_shader,
            entry_point: Some("vs_line"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(line_vbl)],
        },
        fragment: Some(wgpu::FragmentState {
            module: &line_shader,
            entry_point: Some("fs_line"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: OFFSCREEN_FORMAT,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::LineList,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: MSAA_SAMPLES,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    });

    Ok(Arc::new(Gpu3dContext {
        device,
        queue,
        supports_polygon_line,
        mesh_bgl,
        line_bgl,
        sampler,
        fallback_tex_view,
        mesh_pipeline_cull,
        mesh_pipeline_nocull,
        wire_pipeline,
        line_pipeline,
        point_pipeline,
    }))
}

struct GpuMesh {
    scene_mesh_idx: usize,
    vertex_buf: wgpu::Buffer,
    vertex_count: u32,
    index_buf: Option<wgpu::Buffer>,
    index_count: u32,
    edge_buf: Option<wgpu::Buffer>,
    edge_count: u32,
    material_idx: usize,
    is_point_cloud: bool,
    uniform_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

struct GpuMaterial {
    base_color: [f32; 4],
    metallic: f32,
    roughness: f32,
    emissive: [f32; 3],
    has_tex: bool,
}

struct RenderTargetCache {
    width: u32,
    height: u32,
    msaa_color_view: wgpu::TextureView,
    resolve_tex: wgpu::Texture,
    resolve_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    staging_buf: wgpu::Buffer,
    padded_bytes_per_row: u32,
}

pub struct GpuModel3d {
    ctx: Arc<Gpu3dContext>,
    meshes: Vec<GpuMesh>,
    materials: Vec<GpuMaterial>,
    _texture_views: Vec<wgpu::TextureView>,
    grid_buf: wgpu::Buffer,
    grid_vert_count: u32,
    bounds_buf: wgpu::Buffer,
    bounds_vert_count: u32,
    line_uniform_buf: wgpu::Buffer,
    line_bind_group: wgpu::BindGroup,
    targets: Option<RenderTargetCache>,
}

fn build_grid_vertices(bounds_min: [f32; 3], bounds_max: [f32; 3]) -> Vec<LineVertex> {
    let extent = Vec3::from_array(bounds_max) - Vec3::from_array(bounds_min);
    let radius = (extent.length() * 0.5).max(0.5);
    let cx = (bounds_min[0] + bounds_max[0]) * 0.5;
    let cz = (bounds_min[2] + bounds_max[2]) * 0.5;
    let y = bounds_min[1];

    let raw_step = (radius * 2.5 / 12.0).max(0.05);
    let pow10 = 10f32.powf(raw_step.log10().floor());
    let norm = raw_step / pow10;
    let step = if norm < 2.0 {
        pow10
    } else if norm < 5.0 {
        2.0 * pow10
    } else {
        5.0 * pow10
    };
    let half_lines = 10i32;
    let span = half_lines as f32 * step;
    let minor = [0.24, 0.25, 0.30, 0.45];
    let major = [0.34, 0.36, 0.43, 0.72];

    let mut verts = Vec::with_capacity((half_lines as usize * 4 + 6) * 2);
    for i in -half_lines..=half_lines {
        let d = i as f32 * step;
        let col = if i == 0 { major } else { minor };
        verts.push(LineVertex {
            position: [cx - span, y, cz + d],
            color: col,
        });
        verts.push(LineVertex {
            position: [cx + span, y, cz + d],
            color: col,
        });
        verts.push(LineVertex {
            position: [cx + d, y, cz - span],
            color: col,
        });
        verts.push(LineVertex {
            position: [cx + d, y, cz + span],
            color: col,
        });
    }

    let axis_len = step * 3.0;
    // X axis (red)
    verts.push(LineVertex {
        position: [cx, y + 0.001, cz],
        color: [0.90, 0.32, 0.32, 0.95],
    });
    verts.push(LineVertex {
        position: [cx + axis_len, y + 0.001, cz],
        color: [0.90, 0.32, 0.32, 0.95],
    });
    // Y axis (green)
    verts.push(LineVertex {
        position: [cx, y, cz],
        color: [0.45, 0.85, 0.45, 0.95],
    });
    verts.push(LineVertex {
        position: [cx, y + axis_len, cz],
        color: [0.45, 0.85, 0.45, 0.95],
    });
    // Z axis (blue)
    verts.push(LineVertex {
        position: [cx, y + 0.001, cz],
        color: [0.36, 0.62, 0.96, 0.95],
    });
    verts.push(LineVertex {
        position: [cx, y + 0.001, cz + axis_len],
        color: [0.36, 0.62, 0.96, 0.95],
    });

    verts
}

fn build_bounds_vertices(min: [f32; 3], max: [f32; 3]) -> Vec<LineVertex> {
    let col = [0.92, 0.72, 0.34, 0.85];
    let c = [
        [min[0], min[1], min[2]],
        [max[0], min[1], min[2]],
        [max[0], max[1], min[2]],
        [min[0], max[1], min[2]],
        [min[0], min[1], max[2]],
        [max[0], min[1], max[2]],
        [max[0], max[1], max[2]],
        [min[0], max[1], max[2]],
    ];
    let edges = [
        (0, 1), (1, 2), (2, 3), (3, 0),
        (4, 5), (5, 6), (6, 7), (7, 4),
        (0, 4), (1, 5), (2, 6), (3, 7),
    ];
    let mut out = Vec::with_capacity(edges.len() * 2);
    for (a, b) in edges {
        out.push(LineVertex {
            position: c[a],
            color: col,
        });
        out.push(LineVertex {
            position: c[b],
            color: col,
        });
    }
    out
}

impl GpuModel3d {
    pub fn from_scene(scene: &Model3dScene) -> Result<Self> {
        let ctx = get_gpu_3d_context()?;

        let mut texture_views = Vec::with_capacity(scene.textures.len());
        for (ix, t) in scene.textures.iter().enumerate() {
            let tex = ctx.device.create_texture_with_data(
                &ctx.queue,
                &wgpu::TextureDescriptor {
                    label: Some(&format!("vkarma_3d_tex_{ix}")),
                    size: wgpu::Extent3d {
                        width: t.width.max(1),
                        height: t.height.max(1),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8UnormSrgb,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &t.rgba,
            );
            texture_views.push(tex.create_view(&wgpu::TextureViewDescriptor::default()));
        }

        let materials: Vec<GpuMaterial> = scene
            .materials
            .iter()
            .map(|m| GpuMaterial {
                base_color: m.base_color,
                metallic: m.metallic,
                roughness: m.roughness,
                emissive: m.emissive,
                has_tex: m
                    .base_color_tex
                    .is_some_and(|ti| ti < texture_views.len()),
            })
            .collect();

        let dummy_uniform = FrameUniforms {
            view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            camera_pos: [0.0; 4],
            base_color: [1.0; 4],
            emissive_and_flags: [0.0; 4],
            pbr_and_toggles: [0.0; 4],
        };

        let mut meshes = Vec::with_capacity(scene.meshes.len());
        for (ix, m) in scene.meshes.iter().enumerate() {
            if m.vertices.is_empty() {
                continue;
            }
            let vertex_buf = ctx
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(&format!("vkarma_3d_vbuf_{ix}")),
                    contents: bytemuck::cast_slice(&m.vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                });

            let index_buf = if !m.is_point_cloud && !m.indices.is_empty() {
                Some(
                    ctx.device
                        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some(&format!("vkarma_3d_ibuf_{ix}")),
                            contents: bytemuck::cast_slice(&m.indices),
                            usage: wgpu::BufferUsages::INDEX,
                        }),
                )
            } else {
                None
            };

            let (edge_buf, edge_count) =
                if !ctx.supports_polygon_line && !m.is_point_cloud && m.indices.len() >= 3 {
                    let mut edges = Vec::with_capacity(m.indices.len() * 2);
                    for tri in m.indices.chunks_exact(3) {
                        edges.extend_from_slice(&[
                            tri[0], tri[1], tri[1], tri[2], tri[2], tri[0],
                        ]);
                    }
                    let count = edges.len() as u32;
                    let buf = ctx
                        .device
                        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some(&format!("vkarma_3d_ebuf_{ix}")),
                            contents: bytemuck::cast_slice(&edges),
                            usage: wgpu::BufferUsages::INDEX,
                        });
                    (Some(buf), count)
                } else {
                    (None, 0)
                };

            let mat_idx = m.material_idx.min(materials.len().saturating_sub(1));
            let tex_view = scene
                .materials
                .get(mat_idx)
                .and_then(|mat| mat.base_color_tex)
                .and_then(|ti| texture_views.get(ti))
                .unwrap_or(&ctx.fallback_tex_view);

            let uniform_buf = ctx
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(&format!("vkarma_3d_ubuf_{ix}")),
                    contents: bytemuck::bytes_of(&dummy_uniform),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                });
            let bind_group = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(&format!("vkarma_3d_bg_{ix}")),
                layout: &ctx.mesh_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(tex_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&ctx.sampler),
                    },
                ],
            });

            meshes.push(GpuMesh {
                scene_mesh_idx: ix,
                vertex_buf,
                vertex_count: m.vertices.len() as u32,
                index_buf,
                index_count: m.indices.len() as u32,
                edge_buf,
                edge_count,
                material_idx: mat_idx,
                is_point_cloud: m.is_point_cloud,
                uniform_buf,
                bind_group,
            });
        }

        let grid_verts = build_grid_vertices(scene.bounds_min, scene.bounds_max);
        let grid_buf = ctx
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("vkarma_3d_grid"),
                contents: bytemuck::cast_slice(&grid_verts),
                usage: wgpu::BufferUsages::VERTEX,
            });

        let bounds_verts = build_bounds_vertices(scene.bounds_min, scene.bounds_max);
        let bounds_buf = ctx
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("vkarma_3d_bounds"),
                contents: bytemuck::cast_slice(&bounds_verts),
                usage: wgpu::BufferUsages::VERTEX,
            });

        let line_uniform_buf = ctx
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("vkarma_3d_line_u"),
                contents: bytemuck::bytes_of(&dummy_uniform),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let line_bind_group = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vkarma_3d_line_bg"),
            layout: &ctx.line_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: line_uniform_buf.as_entire_binding(),
            }],
        });

        Ok(Self {
            ctx,
            meshes,
            materials,
            _texture_views: texture_views,
            grid_buf,
            grid_vert_count: grid_verts.len() as u32,
            bounds_buf,
            bounds_vert_count: bounds_verts.len() as u32,
            line_uniform_buf,
            line_bind_group,
            targets: None,
        })
    }

    fn ensure_targets(&mut self, width: u32, height: u32) -> &RenderTargetCache {
        let needs_rebuild = self
            .targets
            .as_ref()
            .is_none_or(|t| t.width != width || t.height != height);
        if needs_rebuild {
            let size = wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            };
            let msaa_tex = self.ctx.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("vkarma_3d_msaa_color"),
                size,
                mip_level_count: 1,
                sample_count: MSAA_SAMPLES,
                dimension: wgpu::TextureDimension::D2,
                format: OFFSCREEN_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let resolve_tex = self.ctx.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("vkarma_3d_resolve_color"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: OFFSCREEN_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let depth_tex = self.ctx.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("vkarma_3d_depth"),
                size,
                mip_level_count: 1,
                sample_count: MSAA_SAMPLES,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });

            let unpadded = width * 4;
            let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
            let padded_bytes_per_row = unpadded.div_ceil(align) * align;
            let staging_buf = self.ctx.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vkarma_3d_staging"),
                size: (padded_bytes_per_row as u64) * (height as u64),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });

            let resolve_view = resolve_tex.create_view(&wgpu::TextureViewDescriptor::default());
            self.targets = Some(RenderTargetCache {
                width,
                height,
                msaa_color_view: msaa_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                resolve_tex,
                resolve_view,
                depth_view: depth_tex.create_view(&wgpu::TextureViewDescriptor::default()),
                staging_buf,
                padded_bytes_per_row,
            });
        }
        self.targets.as_ref().unwrap()
    }

    fn render_bgra_pixels(
        &mut self,
        camera: &Camera3d,
        settings: &RenderSettings3d,
        visible_flags: &[bool],
        width: u32,
        height: u32,
    ) -> Result<(u32, u32, Vec<u8>)> {
        let w = width.clamp(64, 1920);
        let h = height.clamp(64, 1920);
        let aspect = w as f32 / h as f32;
        let (view_proj, eye) = camera.view_proj_and_eye(aspect);
        let vp_cols = view_proj.to_cols_array_2d();

        let line_u = FrameUniforms {
            view_proj: vp_cols,
            camera_pos: [eye.x, eye.y, eye.z, 1.0],
            base_color: [1.0; 4],
            emissive_and_flags: [0.0; 4],
            pbr_and_toggles: [0.0; 4],
        };
        self.ctx
            .queue
            .write_buffer(&self.line_uniform_buf, 0, bytemuck::bytes_of(&line_u));

        let shading_id = settings.shading.as_u32() as f32;
        let flat_flag = if settings.flat_shading { 1.0 } else { 0.0 };
        for m in &self.meshes {
            let mat = &self.materials[m.material_idx];
            let u = FrameUniforms {
                view_proj: vp_cols,
                camera_pos: [eye.x, eye.y, eye.z, 1.0],
                base_color: mat.base_color,
                emissive_and_flags: [mat.emissive[0], mat.emissive[1], mat.emissive[2], shading_id],
                pbr_and_toggles: [
                    mat.metallic,
                    mat.roughness,
                    if mat.has_tex { 1.0 } else { 0.0 },
                    flat_flag,
                ],
            };
            self.ctx
                .queue
                .write_buffer(&m.uniform_buf, 0, bytemuck::bytes_of(&u));
        }

        let _ = self.ensure_targets(w, h);
        let targets = self.targets.as_ref().unwrap();

        let mut encoder = self
            .ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vkarma_3d_encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("vkarma_3d_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.msaa_color_view,
                    resolve_target: Some(&targets.resolve_view),
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: settings.bg_color[0] as f64,
                            g: settings.bg_color[1] as f64,
                            b: settings.bg_color[2] as f64,
                            a: settings.bg_color[3] as f64,
                        }),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });

            if settings.show_grid && self.grid_vert_count > 0 {
                pass.set_pipeline(&self.ctx.line_pipeline);
                pass.set_bind_group(0, &self.line_bind_group, &[]);
                pass.set_vertex_buffer(0, self.grid_buf.slice(..));
                pass.draw(0..self.grid_vert_count, 0..1);
            }

            if settings.shading != ShadingMode::Wireframe {
                let solid_pipe = if settings.backface_cull {
                    &self.ctx.mesh_pipeline_cull
                } else {
                    &self.ctx.mesh_pipeline_nocull
                };
                for m in &self.meshes {
                    if !visible_flags.get(m.scene_mesh_idx).copied().unwrap_or(true) {
                        continue;
                    }
                    if m.is_point_cloud {
                        pass.set_pipeline(&self.ctx.point_pipeline);
                        pass.set_bind_group(0, &m.bind_group, &[]);
                        pass.set_vertex_buffer(0, m.vertex_buf.slice(..));
                        pass.draw(0..m.vertex_count, 0..1);
                    } else if let Some(ibuf) = &m.index_buf {
                        pass.set_pipeline(solid_pipe);
                        pass.set_bind_group(0, &m.bind_group, &[]);
                        pass.set_vertex_buffer(0, m.vertex_buf.slice(..));
                        pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..m.index_count, 0, 0..1);
                    }
                }
            }

            if settings.wireframe_overlay || settings.shading == ShadingMode::Wireframe {
                pass.set_pipeline(&self.ctx.wire_pipeline);
                for m in &self.meshes {
                    if !visible_flags.get(m.scene_mesh_idx).copied().unwrap_or(true)
                        || m.is_point_cloud
                    {
                        continue;
                    }
                    if self.ctx.supports_polygon_line {
                        if let Some(ibuf) = &m.index_buf {
                            pass.set_bind_group(0, &m.bind_group, &[]);
                            pass.set_vertex_buffer(0, m.vertex_buf.slice(..));
                            pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
                            pass.draw_indexed(0..m.index_count, 0, 0..1);
                        }
                    } else if let Some(ebuf) = &m.edge_buf {
                        pass.set_bind_group(0, &m.bind_group, &[]);
                        pass.set_vertex_buffer(0, m.vertex_buf.slice(..));
                        pass.set_index_buffer(ebuf.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..m.edge_count, 0, 0..1);
                    }
                }
            }

            if settings.show_bounds && self.bounds_vert_count > 0 {
                pass.set_pipeline(&self.ctx.line_pipeline);
                pass.set_bind_group(0, &self.line_bind_group, &[]);
                pass.set_vertex_buffer(0, self.bounds_buf.slice(..));
                pass.draw(0..self.bounds_vert_count, 0..1);
            }
        }

        encoder.copy_texture_to_buffer(
            targets.resolve_tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &targets.staging_buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(targets.padded_bytes_per_row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.ctx.queue.submit(std::iter::once(encoder.finish()));

        let slice = targets.staging_buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.ctx.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv()
            .context("3D readback channel closed")?
            .context("Failed to map 3D staging buffer")?;

        let view = slice
            .get_mapped_range()
            .context("Failed to map 3D staging slice")?;
        let unpadded = (w * 4) as usize;
        let padded = targets.padded_bytes_per_row as usize;
        let mut pixels = vec![0u8; unpadded * (h as usize)];
        for row in 0..h as usize {
            let src = &view[row * padded..row * padded + unpadded];
            let dst = &mut pixels[row * unpadded..(row + 1) * unpadded];
            dst.copy_from_slice(src);
        }
        drop(view);
        targets.staging_buf.unmap();

        Ok((w, h, pixels))
    }

    pub fn render_to_gpui(
        &mut self,
        camera: &Camera3d,
        settings: &RenderSettings3d,
        visible_flags: &[bool],
        width: u32,
        height: u32,
    ) -> Result<Arc<RenderImage>> {
        let (w, h, bgra) =
            self.render_bgra_pixels(camera, settings, visible_flags, width, height)?;
        let buf = RgbaImage::from_raw(w, h, bgra)
            .ok_or_else(|| anyhow!("Failed to construct RenderImage buffer"))?;
        Ok(Arc::new(RenderImage::new(SmallVec::from_elem(
            Frame::new(buf),
            1,
        ))))
    }

    pub fn render_to_png_bytes(
        &mut self,
        camera: &Camera3d,
        settings: &RenderSettings3d,
        visible_flags: &[bool],
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>> {
        let (w, h, mut rgba) =
            self.render_bgra_pixels(camera, settings, visible_flags, width, height)?;
        for px in rgba.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        let img = RgbaImage::from_raw(w, h, rgba)
            .ok_or_else(|| anyhow!("Failed to construct PNG buffer"))?;
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .context("Failed to encode 3D screenshot PNG")?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_orbit_pan_zoom_and_projection_remain_finite() {
        let mut cam = Camera3d::fit_bounds([-1.0, -2.0, -1.0], [1.0, 2.0, 1.0]);
        let initial_dist = cam.distance;
        cam.orbit(42.0, -15.0);
        cam.pan(18.0, 12.0, 800.0, 600.0);
        cam.zoom(0.8);
        assert!(cam.distance < initial_dist);

        let (vp, eye) = cam.view_proj_and_eye(16.0 / 9.0);
        assert!(eye.is_finite());
        assert!(vp.to_cols_array().iter().all(|v| v.is_finite()));

        cam.orthographic = true;
        let (vp_ortho, _) = cam.view_proj_and_eye(4.0 / 3.0);
        assert!(vp_ortho.to_cols_array().iter().all(|v| v.is_finite()));
    }

    #[test]
    fn smoke_renders_synthetic_scene_across_shading_modes() {
        use crate::formats::model3d::{
            Model3dFormat, Model3dMaterial, Model3dMesh, Model3dScene,
        };

        let scene = Model3dScene {
            format: Model3dFormat::Obj,
            meshes: vec![Model3dMesh {
                name: "Tri".to_string(),
                vertices: vec![
                    Vertex3d {
                        position: [-1.0, 0.0, 0.0],
                        normal: [0.0, 0.0, 1.0],
                        uv: [0.0, 0.0],
                        color: [1.0, 0.2, 0.2, 1.0],
                    },
                    Vertex3d {
                        position: [1.0, 0.0, 0.0],
                        normal: [0.0, 0.0, 1.0],
                        uv: [1.0, 0.0],
                        color: [0.2, 1.0, 0.2, 1.0],
                    },
                    Vertex3d {
                        position: [0.0, 1.5, 0.0],
                        normal: [0.0, 0.0, 1.0],
                        uv: [0.5, 1.0],
                        color: [0.2, 0.2, 1.0, 1.0],
                    },
                ],
                indices: vec![0, 1, 2],
                material_idx: 0,
                visible: true,
                is_point_cloud: false,
            }],
            materials: vec![Model3dMaterial::default()],
            textures: Vec::new(),
            bounds_min: [-1.0, 0.0, 0.0],
            bounds_max: [1.0, 1.5, 0.0],
            total_vertices: 3,
            total_triangles: 1,
        };

        let mut gpu = GpuModel3d::from_scene(&scene).expect("GPU 3D context should initialize");
        let cam = Camera3d::fit_bounds(scene.bounds_min, scene.bounds_max);
        for mode in ShadingMode::ALL {
            let mut settings = RenderSettings3d::default();
            settings.shading = mode;
            settings.wireframe_overlay = mode == ShadingMode::Lit;
            settings.show_bounds = mode == ShadingMode::Clay;
            let frame = gpu.render_to_gpui(&cam, &settings, &[true], 256, 192).unwrap();
            assert_eq!(frame.size(0).width, gpui_kit::DevicePixels(256));
            assert_eq!(frame.size(0).height, gpui_kit::DevicePixels(192));
        }
        let png = gpu
            .render_to_png_bytes(&cam, &RenderSettings3d::default(), &[true], 256, 192)
            .unwrap();
        assert!(png.starts_with(b"\x89PNG"));
    }
}
