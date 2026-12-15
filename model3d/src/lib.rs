pub mod raster;

use anyhow::{Context, Result, anyhow, bail};
use glam::{EulerRot, Mat3, Mat4, Vec3};
use image::imageops::FilterType;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, Cursor};
use std::path::Path;

const MAX_TEXTURE_EDGE: u32 = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model3dFormat {
    Glb,
    Gltf,
    Obj,
    Stl,
    Ply,
    Fbx,
}

impl Model3dFormat {
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        match ext.as_str() {
            "glb" => Some(Self::Glb),
            "gltf" => Some(Self::Gltf),
            "obj" => Some(Self::Obj),
            "stl" => Some(Self::Stl),
            "ply" => Some(Self::Ply),
            "fbx" => Some(Self::Fbx),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Glb => "GLB",
            Self::Gltf => "GLTF",
            Self::Obj => "OBJ",
            Self::Stl => "STL",
            Self::Ply => "PLY",
            Self::Fbx => "FBX",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Model3dLoadOptions {
    pub load_textures: bool,
    pub max_texture_edge: u32,
    pub max_textures: usize,
    pub max_texture_encoded_bytes: usize,
    pub max_texture_source_pixels: u64,
    pub max_file_bytes: u64,
}

impl Default for Model3dLoadOptions {
    fn default() -> Self {
        Self {
            load_textures: true,
            max_texture_edge: MAX_TEXTURE_EDGE,
            max_textures: usize::MAX,
            max_texture_encoded_bytes: usize::MAX,
            max_texture_source_pixels: u64::MAX,
            max_file_bytes: u64::MAX,
        }
    }
}

impl Model3dLoadOptions {
    /// Lightweight preset for fast, bounded-RAM desktop thumbnail generation.
    pub fn thumbnail() -> Self {
        Self {
            load_textures: true,
            max_texture_edge: 256,
            max_textures: 8,
            max_texture_encoded_bytes: 4 * 1024 * 1024,
            max_texture_source_pixels: 2048 * 2048,
            max_file_bytes: 150 * 1024 * 1024,
        }
    }

    fn uses_selective_textures(&self) -> bool {
        !self.load_textures
            || self.max_texture_edge < MAX_TEXTURE_EDGE
            || self.max_textures < usize::MAX
            || self.max_texture_encoded_bytes < usize::MAX
            || self.max_texture_source_pixels < u64::MAX
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex3d {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

impl Default for Vertex3d {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
            color: [1.0, 1.0, 1.0, 1.0],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Model3dTexture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Model3dMaterial {
    pub name: String,
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: [f32; 3],
    pub base_color_tex: Option<usize>,
}

impl Default for Model3dMaterial {
    fn default() -> Self {
        Self {
            name: "Default".to_string(),
            base_color: [0.82, 0.83, 0.86, 1.0],
            metallic: 0.05,
            roughness: 0.55,
            emissive: [0.0, 0.0, 0.0],
            base_color_tex: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Model3dMesh {
    pub name: String,
    pub vertices: Vec<Vertex3d>,
    pub indices: Vec<u32>,
    pub material_idx: usize,
    pub visible: bool,
    pub is_point_cloud: bool,
}

#[derive(Clone, Debug)]
pub struct Model3dScene {
    pub format: Model3dFormat,
    pub meshes: Vec<Model3dMesh>,
    pub materials: Vec<Model3dMaterial>,
    pub textures: Vec<Model3dTexture>,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    pub total_vertices: usize,
    pub total_triangles: usize,
}

fn downscale_rgba_if_needed(
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    max_edge: u32,
) -> Model3dTexture {
    if width == 0 || height == 0 || rgba.len() != (width as usize) * (height as usize) * 4 {
        return Model3dTexture {
            width: 1,
            height: 1,
            rgba: vec![255, 255, 255, 255],
        };
    }
    let limit = max_edge.max(1);
    if width <= limit && height <= limit {
        return Model3dTexture {
            width,
            height,
            rgba,
        };
    }
    let scale = (limit as f32 / width.max(height) as f32).min(1.0);
    let nw = ((width as f32 * scale).round() as u32).max(1);
    let nh = ((height as f32 * scale).round() as u32).max(1);
    if let Some(img) = image::RgbaImage::from_raw(width, height, rgba) {
        let resized = image::DynamicImage::ImageRgba8(img).resize_exact(nw, nh, FilterType::Triangle);
        let out = resized.to_rgba8();
        Model3dTexture {
            width: out.width(),
            height: out.height(),
            rgba: out.into_raw(),
        }
    } else {
        Model3dTexture {
            width: 1,
            height: 1,
            rgba: vec![255, 255, 255, 255],
        }
    }
}

fn load_texture_from_bytes_with_opts(
    bytes: &[u8],
    opts: &Model3dLoadOptions,
) -> Option<Model3dTexture> {
    if !opts.load_textures || bytes.is_empty() || bytes.len() > opts.max_texture_encoded_bytes {
        return None;
    }
    if opts.max_texture_source_pixels < u64::MAX
        && let Ok(reader) = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()
        && let Ok((w, h)) = reader.into_dimensions()
        && (w as u64).saturating_mul(h as u64) > opts.max_texture_source_pixels
    {
        return None;
    }
    let img = image::load_from_memory(bytes).ok()?;
    let rgba = img.to_rgba8();
    Some(downscale_rgba_if_needed(
        rgba.width(),
        rgba.height(),
        rgba.into_raw(),
        opts.max_texture_edge,
    ))
}

fn try_read_bounded_texture_file(path: &Path, opts: &Model3dLoadOptions) -> Option<Model3dTexture> {
    if !path.is_file() {
        return None;
    }
    if let Ok(meta) = fs::metadata(path)
        && meta.len() > opts.max_texture_encoded_bytes as u64
    {
        return None;
    }
    fs::read(path)
        .ok()
        .and_then(|b| load_texture_from_bytes_with_opts(&b, opts))
}

fn load_texture_from_path_with_opts(
    base_dir: Option<&Path>,
    raw_rel: &str,
    opts: &Model3dLoadOptions,
) -> Option<Model3dTexture> {
    if !opts.load_textures {
        return None;
    }
    let normalized = raw_rel.trim().replace('\\', "/");
    if normalized.is_empty() {
        return None;
    }
    let p = Path::new(&normalized);
    if let Some(tex) = try_read_bounded_texture_file(p, opts) {
        return Some(tex);
    }
    if let Some(dir) = base_dir {
        let joined = dir.join(&normalized);
        if let Some(tex) = try_read_bounded_texture_file(&joined, opts) {
            return Some(tex);
        }
        if let Some(file_name) = Path::new(&normalized).file_name() {
            let sibling = dir.join(file_name);
            if let Some(tex) = try_read_bounded_texture_file(&sibling, opts) {
                return Some(tex);
            }
            let textures_sub = dir.join("textures").join(file_name);
            if let Some(tex) = try_read_bounded_texture_file(&textures_sub, opts) {
                return Some(tex);
            }
        }
    }
    None
}

fn decode_base64_simple(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for &b in input.as_bytes() {
        if b.is_ascii_whitespace() || b == b'=' {
            continue;
        }
        let v = val(b)?;
        buf = (buf << 6) | (v as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

pub fn compute_smooth_normals(vertices: &mut [Vertex3d], indices: &[u32]) {
    if vertices.is_empty() {
        return;
    }
    let mut accum = vec![Vec3::ZERO; vertices.len()];
    for tri in indices.chunks_exact(3) {
        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if i0 >= vertices.len() || i1 >= vertices.len() || i2 >= vertices.len() {
            continue;
        }
        let p0 = Vec3::from_array(vertices[i0].position);
        let p1 = Vec3::from_array(vertices[i1].position);
        let p2 = Vec3::from_array(vertices[i2].position);
        let n = (p1 - p0).cross(p2 - p0);
        if n.length_squared() > 1e-18 {
            accum[i0] += n;
            accum[i1] += n;
            accum[i2] += n;
        }
    }
    for (v, acc) in vertices.iter_mut().zip(accum.into_iter()) {
        let n = if acc.length_squared() > 1e-18 {
            acc.normalize()
        } else {
            Vec3::Y
        };
        v.normal = n.to_array();
    }
}

fn finalize_scene(
    format: Model3dFormat,
    meshes: Vec<Model3dMesh>,
    mut materials: Vec<Model3dMaterial>,
    textures: Vec<Model3dTexture>,
) -> Model3dScene {
    if materials.is_empty() {
        materials.push(Model3dMaterial::default());
    }
    let mut bmin = [f32::INFINITY; 3];
    let mut bmax = [f32::NEG_INFINITY; 3];
    let mut total_vertices = 0usize;
    let mut total_triangles = 0usize;
    let mut has_any_vert = false;

    for m in &meshes {
        total_vertices += m.vertices.len();
        if !m.is_point_cloud {
            total_triangles += m.indices.len() / 3;
        }
        for v in &m.vertices {
            if !v.position[0].is_finite()
                || !v.position[1].is_finite()
                || !v.position[2].is_finite()
            {
                continue;
            }
            has_any_vert = true;
            for k in 0..3 {
                bmin[k] = bmin[k].min(v.position[k]);
                bmax[k] = bmax[k].max(v.position[k]);
            }
        }
    }

    if !has_any_vert {
        bmin = [-0.5, -0.5, -0.5];
        bmax = [0.5, 0.5, 0.5];
    }

    Model3dScene {
        format,
        meshes,
        materials,
        textures,
        bounds_min: bmin,
        bounds_max: bmax,
        total_vertices,
        total_triangles,
    }
}

impl Model3dScene {
    pub fn load(path: &Path) -> Result<Self> {
        Self::load_with_options(path, &Model3dLoadOptions::default())
    }

    pub fn load_with_options(path: &Path, opts: &Model3dLoadOptions) -> Result<Self> {
        let format = Model3dFormat::from_path(path)
            .ok_or_else(|| anyhow!("Unsupported 3D model format: {}", path.display()))?;
        if opts.max_file_bytes < u64::MAX {
            let meta = fs::metadata(path)
                .with_context(|| format!("Failed to stat 3D model {}", path.display()))?;
            if meta.len() > opts.max_file_bytes {
                bail!(
                    "3D model {} exceeds size limit ({} bytes > {} bytes)",
                    path.display(),
                    meta.len(),
                    opts.max_file_bytes
                );
            }
        }
        match format {
            Model3dFormat::Glb | Model3dFormat::Gltf => Self::load_gltf(path, format, opts),
            Model3dFormat::Obj => Self::load_obj(path, opts),
            Model3dFormat::Stl => Self::load_stl(path),
            Model3dFormat::Ply => Self::load_ply(path),
            Model3dFormat::Fbx => Self::load_fbx(path, opts),
        }
    }

    fn load_gltf(path: &Path, format: Model3dFormat, opts: &Model3dLoadOptions) -> Result<Self> {
        let (doc, buffers, textures, tex_idx_map): (
            gltf::Document,
            Vec<gltf::buffer::Data>,
            Vec<Model3dTexture>,
            Option<HashMap<usize, usize>>,
        ) = if opts.uses_selective_textures() {
            let gltf_file = gltf::Gltf::open(path)
                .with_context(|| format!("Failed to open glTF/GLB {}", path.display()))?;
            let buffers = gltf::import_buffers(&gltf_file.document, path.parent(), gltf_file.blob)
                .with_context(|| format!("Failed to load glTF buffers for {}", path.display()))?;
            let doc = gltf_file.document;
            let mut textures = Vec::new();
            let mut idx_map = HashMap::new();
            if opts.load_textures && opts.max_textures > 0 {
                let needed: HashSet<usize> = doc
                    .materials()
                    .filter_map(|m| {
                        m.pbr_metallic_roughness()
                            .base_color_texture()
                            .map(|info| info.texture().source().index())
                    })
                    .collect();
                let base_dir = path.parent();
                for img in doc.images() {
                    if textures.len() >= opts.max_textures {
                        break;
                    }
                    if !needed.contains(&img.index()) {
                        continue;
                    }
                    let loaded = match img.source() {
                        gltf::image::Source::View { view, .. } => buffers
                            .get(view.buffer().index())
                            .and_then(|buf| {
                                buf.0.get(view.offset()..view.offset().saturating_add(view.length()))
                            })
                            .and_then(|slice| load_texture_from_bytes_with_opts(slice, opts)),
                        gltf::image::Source::Uri { uri, .. } => {
                            if let Some(rest) = uri.strip_prefix("data:") {
                                rest.split_once(',').and_then(|(meta, data)| {
                                    let decoded = if meta.ends_with(";base64") {
                                        decode_base64_simple(data)
                                    } else {
                                        Some(
                                            percent_encoding::percent_decode_str(data)
                                                .collect::<Vec<u8>>(),
                                        )
                                    }?;
                                    load_texture_from_bytes_with_opts(&decoded, opts)
                                })
                            } else {
                                let rel = percent_encoding::percent_decode_str(uri).decode_utf8_lossy();
                                load_texture_from_path_with_opts(base_dir, rel.as_ref(), opts)
                            }
                        }
                    };
                    if let Some(tex) = loaded {
                        let scene_ix = textures.len();
                        textures.push(tex);
                        idx_map.insert(img.index(), scene_ix);
                    }
                }
            }
            (doc, buffers, textures, Some(idx_map))
        } else {
            let (doc, buffers, images) = gltf::import(path)
                .with_context(|| format!("Failed to import glTF/GLB {}", path.display()))?;
            let textures: Vec<Model3dTexture> = images
                .into_iter()
                .map(|img| gltf_image_to_texture(img, opts.max_texture_edge))
                .collect();
            (doc, buffers, textures, None)
        };

        let mut materials: Vec<Model3dMaterial> = doc
            .materials()
            .map(|mat| {
                let pbr = mat.pbr_metallic_roughness();
                let raw_tex = pbr
                    .base_color_texture()
                    .map(|info| info.texture().source().index());
                let base_color_tex = match (&tex_idx_map, raw_tex) {
                    (Some(map), Some(ix)) => map.get(&ix).copied(),
                    (None, raw) => raw,
                    (Some(_), None) => None,
                };
                Model3dMaterial {
                    name: mat.name().unwrap_or("Material").to_string(),
                    base_color: pbr.base_color_factor(),
                    metallic: pbr.metallic_factor(),
                    roughness: pbr.roughness_factor(),
                    emissive: mat.emissive_factor(),
                    base_color_tex,
                }
            })
            .collect();
        if materials.is_empty() {
            materials.push(Model3dMaterial::default());
        }
        let fallback_mat = materials.len() - 1;

        let mut meshes = Vec::new();
        let scenes: Vec<gltf::Scene<'_>> = if let Some(def) = doc.default_scene() {
            vec![def]
        } else {
            doc.scenes().collect()
        };

        if scenes.is_empty() {
            for mesh in doc.meshes() {
                append_gltf_mesh(
                    &mesh,
                    Mat4::IDENTITY,
                    &buffers,
                    fallback_mat,
                    &mut meshes,
                );
            }
        } else {
            for scene in scenes {
                for node in scene.nodes() {
                    traverse_gltf_node(
                        &node,
                        Mat4::IDENTITY,
                        &buffers,
                        fallback_mat,
                        &mut meshes,
                    );
                }
            }
        }

        if meshes.is_empty() {
            bail!("No geometry found in {}", path.display());
        }
        Ok(finalize_scene(format, meshes, materials, textures))
    }

    fn load_obj(path: &Path, load_opts: &Model3dLoadOptions) -> Result<Self> {
        let mut opts = tobj::GPU_LOAD_OPTIONS;
        opts.single_index = true;
        opts.triangulate = true;

        let (models, mtls_res) = tobj::load_obj(path, &opts)
            .with_context(|| format!("Failed to load OBJ {}", path.display()))?;

        let base_dir = path.parent();
        let mut textures = Vec::new();
        let mut tex_cache: HashMap<String, Option<usize>> = HashMap::new();
        let mut materials = Vec::new();

        if let Ok(mtls) = mtls_res {
            for m in mtls {
                let base_color_tex = if load_opts.load_textures {
                    m.diffuse_texture.as_ref().and_then(|rel| {
                        if let Some(cached) = tex_cache.get(rel) {
                            return *cached;
                        }
                        if textures.len() >= load_opts.max_textures {
                            tex_cache.insert(rel.clone(), None);
                            return None;
                        }
                        let loaded =
                            load_texture_from_path_with_opts(base_dir, rel, load_opts).map(|t| {
                                let idx = textures.len();
                                textures.push(t);
                                idx
                            });
                        tex_cache.insert(rel.clone(), loaded);
                        loaded
                    })
                } else {
                    None
                };
                let diff = m.diffuse.unwrap_or([0.82, 0.83, 0.86]);
                let alpha = m.dissolve.unwrap_or(1.0);
                let roughness = m
                    .shininess
                    .map(|ns| (1.0 - (ns.clamp(0.0, 1000.0) / 1000.0).sqrt()).clamp(0.08, 0.95))
                    .unwrap_or(0.55);
                materials.push(Model3dMaterial {
                    name: m.name,
                    base_color: [diff[0], diff[1], diff[2], alpha],
                    metallic: 0.05,
                    roughness,
                    emissive: [0.0, 0.0, 0.0],
                    base_color_tex,
                });
            }
        }
        if materials.is_empty() {
            materials.push(Model3dMaterial::default());
        }
        let default_mat_idx = 0usize;

        let mut meshes = Vec::with_capacity(models.len());
        for model in models {
            let m = model.mesh;
            let vert_count = m.positions.len() / 3;
            if vert_count == 0 {
                continue;
            }
            let has_normals = m.normals.len() >= vert_count * 3;
            let has_uvs = m.texcoords.len() >= vert_count * 2;
            let has_colors = m.vertex_color.len() >= vert_count * 3;

            let mut vertices = Vec::with_capacity(vert_count);
            for i in 0..vert_count {
                let pos = [
                    m.positions[i * 3],
                    m.positions[i * 3 + 1],
                    m.positions[i * 3 + 2],
                ];
                let norm = if has_normals {
                    [
                        m.normals[i * 3],
                        m.normals[i * 3 + 1],
                        m.normals[i * 3 + 2],
                    ]
                } else {
                    [0.0, 1.0, 0.0]
                };
                let uv = if has_uvs {
                    [m.texcoords[i * 2], 1.0 - m.texcoords[i * 2 + 1]]
                } else {
                    [0.0, 0.0]
                };
                let color = if has_colors {
                    [
                        m.vertex_color[i * 3],
                        m.vertex_color[i * 3 + 1],
                        m.vertex_color[i * 3 + 2],
                        1.0,
                    ]
                } else {
                    [1.0, 1.0, 1.0, 1.0]
                };
                vertices.push(Vertex3d {
                    position: pos,
                    normal: norm,
                    uv,
                    color,
                });
            }
            let indices = if !m.indices.is_empty() {
                m.indices
            } else {
                (0..vert_count as u32).collect()
            };
            if !has_normals {
                compute_smooth_normals(&mut vertices, &indices);
            }
            meshes.push(Model3dMesh {
                name: if model.name.is_empty() {
                    format!("Mesh {}", meshes.len() + 1)
                } else {
                    model.name
                },
                vertices,
                indices,
                material_idx: m
                    .material_id
                    .filter(|&id| id < materials.len())
                    .unwrap_or(default_mat_idx),
                visible: true,
                is_point_cloud: false,
            });
        }

        if meshes.is_empty() {
            bail!("No geometry found in {}", path.display());
        }
        Ok(finalize_scene(
            Model3dFormat::Obj,
            meshes,
            materials,
            textures,
        ))
    }

    fn load_stl(path: &Path) -> Result<Self> {
        let bytes = fs::read(path).with_context(|| format!("Failed to read {}", path.display()))?;
        let mut vertices = Vec::new();
        let mut indices = Vec::new();

        let is_binary = if bytes.len() >= 84 {
            let tri_count = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
            84usize.saturating_add(tri_count.saturating_mul(50)) == bytes.len()
        } else {
            false
        };

        if is_binary {
            let tri_count = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
            vertices.reserve(tri_count * 3);
            indices.reserve(tri_count * 3);
            for t in 0..tri_count {
                let off = 84 + t * 50;
                let f = |idx: usize| -> f32 {
                    let s = off + idx * 4;
                    f32::from_le_bytes(bytes[s..s + 4].try_into().unwrap())
                };
                let mut n = Vec3::new(f(0), f(1), f(2));
                let p0 = [f(3), f(4), f(5)];
                let p1 = [f(6), f(7), f(8)];
                let p2 = [f(9), f(10), f(11)];
                if n.length_squared() < 1e-12 {
                    let v0 = Vec3::from_array(p0);
                    let v1 = Vec3::from_array(p1);
                    let v2 = Vec3::from_array(p2);
                    let cross = (v1 - v0).cross(v2 - v0);
                    n = if cross.length_squared() > 1e-18 {
                        cross.normalize()
                    } else {
                        Vec3::Y
                    };
                } else {
                    n = n.normalize();
                }
                let base = vertices.len() as u32;
                let narr = n.to_array();
                vertices.push(Vertex3d {
                    position: p0,
                    normal: narr,
                    ..Default::default()
                });
                vertices.push(Vertex3d {
                    position: p1,
                    normal: narr,
                    ..Default::default()
                });
                vertices.push(Vertex3d {
                    position: p2,
                    normal: narr,
                    ..Default::default()
                });
                indices.extend_from_slice(&[base, base + 1, base + 2]);
            }
        } else {
            let text = std::str::from_utf8(&bytes)
                .context("STL file is neither valid binary STL nor UTF-8 ASCII STL")?;
            let mut cur_norm = Vec3::Y;
            let mut facet_verts: Vec<[f32; 3]> = Vec::with_capacity(3);
            for line in text.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("facet normal") {
                    let mut nums = rest.split_whitespace().filter_map(|s| s.parse::<f32>().ok());
                    if let (Some(x), Some(y), Some(z)) = (nums.next(), nums.next(), nums.next()) {
                        let v = Vec3::new(x, y, z);
                        cur_norm = if v.length_squared() > 1e-12 {
                            v.normalize()
                        } else {
                            Vec3::ZERO
                        };
                    }
                    facet_verts.clear();
                } else if let Some(rest) = trimmed.strip_prefix("vertex") {
                    let mut nums = rest.split_whitespace().filter_map(|s| s.parse::<f32>().ok());
                    if let (Some(x), Some(y), Some(z)) = (nums.next(), nums.next(), nums.next()) {
                        facet_verts.push([x, y, z]);
                    }
                } else if trimmed.starts_with("endfacet") && facet_verts.len() >= 3 {
                    let p0 = facet_verts[0];
                    let p1 = facet_verts[1];
                    let p2 = facet_verts[2];
                    let n = if cur_norm.length_squared() > 1e-12 {
                        cur_norm
                    } else {
                        let cross = (Vec3::from_array(p1) - Vec3::from_array(p0))
                            .cross(Vec3::from_array(p2) - Vec3::from_array(p0));
                        if cross.length_squared() > 1e-18 {
                            cross.normalize()
                        } else {
                            Vec3::Y
                        }
                    };
                    let base = vertices.len() as u32;
                    let narr = n.to_array();
                    vertices.push(Vertex3d {
                        position: p0,
                        normal: narr,
                        ..Default::default()
                    });
                    vertices.push(Vertex3d {
                        position: p1,
                        normal: narr,
                        ..Default::default()
                    });
                    vertices.push(Vertex3d {
                        position: p2,
                        normal: narr,
                        ..Default::default()
                    });
                    indices.extend_from_slice(&[base, base + 1, base + 2]);
                    facet_verts.clear();
                }
            }
        }

        if vertices.is_empty() {
            bail!("No triangles found in STL {}", path.display());
        }
        let mesh_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("STL Mesh")
            .to_string();
        Ok(finalize_scene(
            Model3dFormat::Stl,
            vec![Model3dMesh {
                name: mesh_name,
                vertices,
                indices,
                material_idx: 0,
                visible: true,
                is_point_cloud: false,
            }],
            vec![Model3dMaterial::default()],
            Vec::new(),
        ))
    }

    fn load_ply(path: &Path) -> Result<Self> {
        let bytes = fs::read(path).with_context(|| format!("Failed to read {}", path.display()))?;
        let end_marker = b"end_header";
        let end_pos = bytes
            .windows(end_marker.len())
            .position(|w| w == end_marker)
            .context("PLY missing end_header")?;
        let mut header_end = end_pos + end_marker.len();
        if bytes.get(header_end) == Some(&b'\r') {
            header_end += 1;
        }
        if bytes.get(header_end) == Some(&b'\n') {
            header_end += 1;
        }
        let header_str = std::str::from_utf8(&bytes[..header_end])
            .context("PLY header is not valid UTF-8")?;

        #[derive(Clone, Copy, PartialEq, Eq)]
        enum PlyFormat {
            Ascii,
            BinaryLe,
            BinaryBe,
        }
        #[derive(Clone, Copy)]
        enum PlyScalar {
            I8,
            U8,
            I16,
            U16,
            I32,
            U32,
            F32,
            F64,
        }
        impl PlyScalar {
            fn parse(tok: &str) -> Option<Self> {
                match tok {
                    "char" | "int8" => Some(Self::I8),
                    "uchar" | "uint8" => Some(Self::U8),
                    "short" | "int16" => Some(Self::I16),
                    "ushort" | "uint16" => Some(Self::U16),
                    "int" | "int32" => Some(Self::I32),
                    "uint" | "uint32" => Some(Self::U32),
                    "float" | "float32" => Some(Self::F32),
                    "double" | "float64" => Some(Self::F64),
                    _ => None,
                }
            }
            fn byte_len(self) -> usize {
                match self {
                    Self::I8 | Self::U8 => 1,
                    Self::I16 | Self::U16 => 2,
                    Self::I32 | Self::U32 | Self::F32 => 4,
                    Self::F64 => 8,
                }
            }
        }
        #[derive(Clone)]
        enum PlyProp {
            Scalar {
                name: String,
                ty: PlyScalar,
            },
            List {
                name: String,
                count_ty: PlyScalar,
                item_ty: PlyScalar,
            },
        }
        struct PlyElement {
            name: String,
            count: usize,
            props: Vec<PlyProp>,
        }

        let mut ply_fmt = PlyFormat::Ascii;
        let mut elements: Vec<PlyElement> = Vec::new();
        for line in header_str.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.is_empty() {
                continue;
            }
            match parts[0] {
                "format" if parts.len() >= 2 => {
                    ply_fmt = match parts[1] {
                        "ascii" => PlyFormat::Ascii,
                        "binary_little_endian" => PlyFormat::BinaryLe,
                        "binary_big_endian" => PlyFormat::BinaryBe,
                        other => bail!("Unsupported PLY format: {other}"),
                    };
                }
                "element" if parts.len() >= 3 => {
                    let count = parts[2].parse::<usize>().unwrap_or(0);
                    elements.push(PlyElement {
                        name: parts[1].to_string(),
                        count,
                        props: Vec::new(),
                    });
                }
                "property" if parts.len() >= 3 => {
                    if let Some(cur) = elements.last_mut() {
                        if parts[1] == "list" && parts.len() >= 5 {
                            if let (Some(cty), Some(ity)) =
                                (PlyScalar::parse(parts[2]), PlyScalar::parse(parts[3]))
                            {
                                cur.props.push(PlyProp::List {
                                    name: parts[4].to_string(),
                                    count_ty: cty,
                                    item_ty: ity,
                                });
                            }
                        } else if let Some(ty) = PlyScalar::parse(parts[1]) {
                            cur.props.push(PlyProp::Scalar {
                                name: parts[2].to_string(),
                                ty,
                            });
                        }
                    }
                }
                _ => {}
            }
        }

        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut has_normals = false;

        let read_bin_f64 = |buf: &[u8], off: &mut usize, ty: PlyScalar, be: bool| -> Result<f64> {
            let sz = ty.byte_len();
            if *off + sz > buf.len() {
                bail!("Unexpected EOF in binary PLY");
            }
            let s = &buf[*off..*off + sz];
            *off += sz;
            let val = match ty {
                PlyScalar::I8 => (s[0] as i8) as f64,
                PlyScalar::U8 => s[0] as f64,
                PlyScalar::I16 => {
                    let a: [u8; 2] = s.try_into().unwrap();
                    (if be { i16::from_be_bytes(a) } else { i16::from_le_bytes(a) }) as f64
                }
                PlyScalar::U16 => {
                    let a: [u8; 2] = s.try_into().unwrap();
                    (if be { u16::from_be_bytes(a) } else { u16::from_le_bytes(a) }) as f64
                }
                PlyScalar::I32 => {
                    let a: [u8; 4] = s.try_into().unwrap();
                    (if be { i32::from_be_bytes(a) } else { i32::from_le_bytes(a) }) as f64
                }
                PlyScalar::U32 => {
                    let a: [u8; 4] = s.try_into().unwrap();
                    (if be { u32::from_be_bytes(a) } else { u32::from_le_bytes(a) }) as f64
                }
                PlyScalar::F32 => {
                    let a: [u8; 4] = s.try_into().unwrap();
                    (if be { f32::from_be_bytes(a) } else { f32::from_le_bytes(a) }) as f64
                }
                PlyScalar::F64 => {
                    let a: [u8; 8] = s.try_into().unwrap();
                    if be { f64::from_be_bytes(a) } else { f64::from_le_bytes(a) }
                }
            };
            Ok(val)
        };

        if ply_fmt == PlyFormat::Ascii {
            let body = std::str::from_utf8(&bytes[header_end..])
                .context("ASCII PLY body is not valid UTF-8")?;
            let mut lines = body
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty());

            for el in &elements {
                for _ in 0..el.count {
                    let Some(line) = lines.next() else {
                        break;
                    };
                    let cols: Vec<&str> = line.split_whitespace().collect();
                    if el.name == "vertex" {
                        let mut v = Vertex3d::default();
                        let mut col_ix = 0usize;
                        for prop in &el.props {
                            match prop {
                                PlyProp::Scalar { name, ty } => {
                                    let val = cols
                                        .get(col_ix)
                                        .and_then(|s| s.parse::<f64>().ok())
                                        .unwrap_or(0.0);
                                    col_ix += 1;
                                    let is_int = matches!(ty, PlyScalar::U8 | PlyScalar::I8);
                                    let norm_c = if is_int { (val / 255.0) as f32 } else { val as f32 };
                                    match name.as_str() {
                                        "x" => v.position[0] = val as f32,
                                        "y" => v.position[1] = val as f32,
                                        "z" => v.position[2] = val as f32,
                                        "nx" => {
                                            v.normal[0] = val as f32;
                                            has_normals = true;
                                        }
                                        "ny" => {
                                            v.normal[1] = val as f32;
                                            has_normals = true;
                                        }
                                        "nz" => {
                                            v.normal[2] = val as f32;
                                            has_normals = true;
                                        }
                                        "s" | "u" => v.uv[0] = val as f32,
                                        "t" | "v" => v.uv[1] = 1.0 - (val as f32),
                                        "red" | "r" => v.color[0] = norm_c.clamp(0.0, 1.0),
                                        "green" | "g" => v.color[1] = norm_c.clamp(0.0, 1.0),
                                        "blue" | "b" => v.color[2] = norm_c.clamp(0.0, 1.0),
                                        "alpha" | "a" => v.color[3] = norm_c.clamp(0.0, 1.0),
                                        _ => {}
                                    }
                                }
                                PlyProp::List { .. } => {
                                    let n = cols
                                        .get(col_ix)
                                        .and_then(|s| s.parse::<usize>().ok())
                                        .unwrap_or(0);
                                    col_ix += 1 + n;
                                }
                            }
                        }
                        vertices.push(v);
                    } else if el.name == "face" {
                        let mut col_ix = 0usize;
                        for prop in &el.props {
                            match prop {
                                PlyProp::List { name, .. } => {
                                    let n = cols
                                        .get(col_ix)
                                        .and_then(|s| s.parse::<usize>().ok())
                                        .unwrap_or(0);
                                    col_ix += 1;
                                    if (name == "vertex_indices" || name == "vertex_index")
                                        && n >= 3
                                        && col_ix + n <= cols.len()
                                    {
                                        let poly: Vec<u32> = cols[col_ix..col_ix + n]
                                            .iter()
                                            .filter_map(|s| s.parse::<u32>().ok())
                                            .collect();
                                        if poly.len() >= 3 {
                                            for k in 1..poly.len() - 1 {
                                                indices.push(poly[0]);
                                                indices.push(poly[k]);
                                                indices.push(poly[k + 1]);
                                            }
                                        }
                                    }
                                    col_ix += n;
                                }
                                PlyProp::Scalar { .. } => col_ix += 1,
                            }
                        }
                    }
                }
            }
        } else {
            let be = ply_fmt == PlyFormat::BinaryBe;
            let body = &bytes[header_end..];
            let mut off = 0usize;
            for el in &elements {
                for _ in 0..el.count {
                    if el.name == "vertex" {
                        let mut v = Vertex3d::default();
                        for prop in &el.props {
                            match prop {
                                PlyProp::Scalar { name, ty } => {
                                    let val = read_bin_f64(body, &mut off, *ty, be)?;
                                    let is_int = matches!(ty, PlyScalar::U8 | PlyScalar::I8);
                                    let norm_c = if is_int { (val / 255.0) as f32 } else { val as f32 };
                                    match name.as_str() {
                                        "x" => v.position[0] = val as f32,
                                        "y" => v.position[1] = val as f32,
                                        "z" => v.position[2] = val as f32,
                                        "nx" => {
                                            v.normal[0] = val as f32;
                                            has_normals = true;
                                        }
                                        "ny" => {
                                            v.normal[1] = val as f32;
                                            has_normals = true;
                                        }
                                        "nz" => {
                                            v.normal[2] = val as f32;
                                            has_normals = true;
                                        }
                                        "s" | "u" => v.uv[0] = val as f32,
                                        "t" | "v" => v.uv[1] = 1.0 - (val as f32),
                                        "red" | "r" => v.color[0] = norm_c.clamp(0.0, 1.0),
                                        "green" | "g" => v.color[1] = norm_c.clamp(0.0, 1.0),
                                        "blue" | "b" => v.color[2] = norm_c.clamp(0.0, 1.0),
                                        "alpha" | "a" => v.color[3] = norm_c.clamp(0.0, 1.0),
                                        _ => {}
                                    }
                                }
                                PlyProp::List {
                                    count_ty, item_ty, ..
                                } => {
                                    let n = read_bin_f64(body, &mut off, *count_ty, be)? as usize;
                                    off = off.saturating_add(n.saturating_mul(item_ty.byte_len()));
                                }
                            }
                        }
                        vertices.push(v);
                    } else if el.name == "face" {
                        for prop in &el.props {
                            match prop {
                                PlyProp::Scalar { ty, .. } => {
                                    let _ = read_bin_f64(body, &mut off, *ty, be)?;
                                }
                                PlyProp::List {
                                    name,
                                    count_ty,
                                    item_ty,
                                } => {
                                    let n = read_bin_f64(body, &mut off, *count_ty, be)? as usize;
                                    if (name == "vertex_indices" || name == "vertex_index")
                                        && n >= 3
                                    {
                                        let mut poly = Vec::with_capacity(n);
                                        for _ in 0..n {
                                            poly.push(
                                                read_bin_f64(body, &mut off, *item_ty, be)? as u32,
                                            );
                                        }
                                        for k in 1..poly.len() - 1 {
                                            indices.push(poly[0]);
                                            indices.push(poly[k]);
                                            indices.push(poly[k + 1]);
                                        }
                                    } else {
                                        off = off
                                            .saturating_add(n.saturating_mul(item_ty.byte_len()));
                                    }
                                }
                            }
                        }
                    } else {
                        for prop in &el.props {
                            match prop {
                                PlyProp::Scalar { ty, .. } => {
                                    off = off.saturating_add(ty.byte_len());
                                }
                                PlyProp::List {
                                    count_ty, item_ty, ..
                                } => {
                                    let n = read_bin_f64(body, &mut off, *count_ty, be)? as usize;
                                    off = off.saturating_add(n.saturating_mul(item_ty.byte_len()));
                                }
                            }
                        }
                    }
                }
            }
        }

        if vertices.is_empty() {
            bail!("No vertices found in PLY {}", path.display());
        }
        let is_point_cloud = indices.is_empty();
        if !has_normals && !is_point_cloud {
            compute_smooth_normals(&mut vertices, &indices);
        }
        let mesh_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("PLY Mesh")
            .to_string();
        Ok(finalize_scene(
            Model3dFormat::Ply,
            vec![Model3dMesh {
                name: mesh_name,
                vertices,
                indices,
                material_idx: 0,
                visible: true,
                is_point_cloud,
            }],
            vec![Model3dMaterial::default()],
            Vec::new(),
        ))
    }

    fn load_fbx(path: &Path, load_opts: &Model3dLoadOptions) -> Result<Self> {
        use fbxcel_dom::any::AnyDocument;
        use fbxcel_dom::v7400::object::{TypedObjectHandle, model::TypedModelHandle};

        let file =
            File::open(path).with_context(|| format!("Failed to open FBX {}", path.display()))?;
        let doc = AnyDocument::from_seekable_reader(BufReader::new(file))
            .with_context(|| format!("Failed to parse FBX {}", path.display()))?;

        let v74 = match doc {
            AnyDocument::V7400(_, d) => d,
            _ => bail!("Unsupported FBX version in {}", path.display()),
        };

        let base_dir = path.parent();
        let mut textures: Vec<Model3dTexture> = Vec::new();
        let mut tex_by_obj: HashMap<i64, usize> = HashMap::new();
        let mut materials: Vec<Model3dMaterial> = Vec::new();
        let mut mat_by_obj: HashMap<i64, usize> = HashMap::new();
        let mut meshes: Vec<Model3dMesh> = Vec::new();

        for obj in v74.objects() {
            let TypedObjectHandle::Model(TypedModelHandle::Mesh(model_mesh)) = obj.get_typed()
            else {
                continue;
            };
            let Ok(geom) = model_mesh.geometry() else {
                continue;
            };
            let Ok(poly_verts) = geom.polygon_vertices() else {
                continue;
            };
            let Ok(tris) = poly_verts.triangulate_each(|_, pvis, results| {
                if pvis.len() >= 3 {
                    for k in 1..pvis.len() - 1 {
                        results.push([pvis[0], pvis[k], pvis[k + 1]]);
                    }
                }
                Ok(())
            }) else {
                continue;
            };

            let world = fbx_model_world_matrix(&model_mesh);
            let normal_mat = Mat3::from_mat4(world).inverse().transpose();

            // Resolve material (first connected material on this model mesh).
            let mut mat_idx = None;
            for mat_handle in model_mesh.materials() {
                let mid = mat_handle.object_id().raw();
                if let Some(&existing) = mat_by_obj.get(&mid) {
                    mat_idx = Some(existing);
                    break;
                }
                let props = mat_handle.properties();
                let diff = props
                    .diffuse_color_or_default()
                    .map(|d| [d.r, d.g, d.b])
                    .unwrap_or([0.82, 0.82, 0.82]);
                let factor = props.diffuse_factor_or_default().unwrap_or(1.0);
                let base_color = [
                    (diff[0] * factor) as f32,
                    (diff[1] * factor) as f32,
                    (diff[2] * factor) as f32,
                    1.0,
                ];
                let tex_idx = if load_opts.load_textures {
                    mat_handle.diffuse_texture().and_then(|tex| {
                        let tid = tex.object_id().raw();
                        if let Some(&cached) = tex_by_obj.get(&tid) {
                            return Some(cached);
                        }
                        if textures.len() >= load_opts.max_textures {
                            return None;
                        }
                        let clip = tex.video_clip()?;
                        let loaded = clip
                            .content()
                            .and_then(|bytes| load_texture_from_bytes_with_opts(bytes, load_opts))
                            .or_else(|| {
                                clip.relative_filename().ok().and_then(|rel| {
                                    load_texture_from_path_with_opts(base_dir, rel, load_opts)
                                })
                            })?;
                        let idx = textures.len();
                        textures.push(loaded);
                        tex_by_obj.insert(tid, idx);
                        Some(idx)
                    })
                } else {
                    None
                };
                let new_idx = materials.len();
                materials.push(Model3dMaterial {
                    name: mat_handle
                        .name()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("FBX Material")
                        .to_string(),
                    base_color,
                    metallic: 0.05,
                    roughness: 0.55,
                    emissive: [0.0; 3],
                    base_color_tex: tex_idx,
                });
                mat_by_obj.insert(mid, new_idx);
                mat_idx = Some(new_idx);
                break;
            }
            let mat_idx = mat_idx.unwrap_or_else(|| {
                if materials.is_empty() {
                    materials.push(Model3dMaterial::default());
                }
                0
            });

            // Grab first available Normal / UV / Color layers.
            let mut normals_layer = None;
            let mut uv_layer = None;
            let mut color_layer = None;
            if let Some(layer) = geom.layers().next() {
                for entry in layer.layer_element_entries() {
                    if let Ok(typed) = entry.typed_layer_element() {
                        use fbxcel_dom::v7400::data::mesh::layer::TypedLayerElementHandle;
                        match typed {
                            TypedLayerElementHandle::Normal(n) if normals_layer.is_none() => {
                                normals_layer = n.normals().ok();
                            }
                            TypedLayerElementHandle::Uv(u) if uv_layer.is_none() => {
                                uv_layer = u.uv().ok();
                            }
                            TypedLayerElementHandle::Color(c) if color_layer.is_none() => {
                                color_layer = c.color().ok();
                            }
                            _ => {}
                        }
                    }
                }
            }

            let mut vertices = Vec::with_capacity(tris.len());
            let mut indices = Vec::with_capacity(tris.len());
            let mut had_normals = normals_layer.is_some();

            for (out_idx, tri_vi) in tris.triangle_vertex_indices().enumerate() {
                let Some(cp) = tris.control_point(tri_vi) else {
                    continue;
                };
                let p = world.transform_point3(Vec3::new(cp.x as f32, cp.y as f32, cp.z as f32));
                let n = if let Some(ref nl) = normals_layer {
                    if let Ok(nv) = nl.normal(&tris, tri_vi) {
                        let wn = normal_mat * Vec3::new(nv.x as f32, nv.y as f32, nv.z as f32);
                        if wn.length_squared() > 1e-12 {
                            wn.normalize()
                        } else {
                            had_normals = false;
                            Vec3::Y
                        }
                    } else {
                        had_normals = false;
                        Vec3::Y
                    }
                } else {
                    Vec3::Y
                };
                let uv = if let Some(ref ul) = uv_layer {
                    ul.uv(&tris, tri_vi)
                        .map(|p2| [p2.x as f32, 1.0 - p2.y as f32])
                        .unwrap_or([0.0, 0.0])
                } else {
                    [0.0, 0.0]
                };
                let color = if let Some(ref cl) = color_layer {
                    cl.color(&tris, tri_vi)
                        .map(|c| [c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32])
                        .unwrap_or([1.0, 1.0, 1.0, 1.0])
                } else {
                    [1.0, 1.0, 1.0, 1.0]
                };
                vertices.push(Vertex3d {
                    position: p.to_array(),
                    normal: n.to_array(),
                    uv,
                    color,
                });
                indices.push(out_idx as u32);
            }

            if vertices.is_empty() {
                continue;
            }
            if !had_normals {
                compute_smooth_normals(&mut vertices, &indices);
            }
            meshes.push(Model3dMesh {
                name: model_mesh
                    .name()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("FBX Mesh")
                    .to_string(),
                vertices,
                indices,
                material_idx: mat_idx,
                visible: true,
                is_point_cloud: false,
            });
        }

        if meshes.is_empty() {
            bail!("No mesh geometry found in FBX {}", path.display());
        }
        Ok(finalize_scene(
            Model3dFormat::Fbx,
            meshes,
            materials,
            textures,
        ))
    }
}

fn fbx_model_local_matrix(model: &fbxcel_dom::v7400::object::model::ModelHandle<'_>) -> Mat4 {
    use fbxcel_dom::v7400::object::property::loaders::F64Arr3Loader;
    let props = model.properties_by_native_typename("FbxNode");
    let t = props
        .get_property("Lcl Translation")
        .and_then(|p| p.load_value(F64Arr3Loader::new()).ok())
        .unwrap_or([0.0, 0.0, 0.0]);
    let r = props
        .get_property("Lcl Rotation")
        .and_then(|p| p.load_value(F64Arr3Loader::new()).ok())
        .unwrap_or([0.0, 0.0, 0.0]);
    let s = props
        .get_property("Lcl Scaling")
        .and_then(|p| p.load_value(F64Arr3Loader::new()).ok())
        .unwrap_or([1.0, 1.0, 1.0]);

    let trans = Vec3::new(t[0] as f32, t[1] as f32, t[2] as f32);
    let rot = glam::Quat::from_euler(
        EulerRot::XYZ,
        (r[0] as f32).to_radians(),
        (r[1] as f32).to_radians(),
        (r[2] as f32).to_radians(),
    );
    let scale = Vec3::new(
        if s[0].abs() < 1e-6 { 1.0 } else { s[0] as f32 },
        if s[1].abs() < 1e-6 { 1.0 } else { s[1] as f32 },
        if s[2].abs() < 1e-6 { 1.0 } else { s[2] as f32 },
    );
    Mat4::from_scale_rotation_translation(scale, rot, trans)
}

fn fbx_model_world_matrix(
    model: &fbxcel_dom::v7400::object::model::MeshHandle<'_>,
) -> Mat4 {
    use fbxcel_dom::v7400::object::model::{ModelHandle, TypedModelHandle};
    let mut chain = vec![fbx_model_local_matrix(model)];
    let mut cur = model.parent_model();
    for _ in 0..32 {
        let Some(p) = cur else {
            break;
        };
        let obj_ref: &ModelHandle<'_> = match &p {
            TypedModelHandle::Camera(h) => h,
            TypedModelHandle::Light(h) => h,
            TypedModelHandle::LimbNode(h) => h,
            TypedModelHandle::Mesh(h) => h,
            TypedModelHandle::Null(h) => h,
            TypedModelHandle::Unknown(h) => h,
            _ => break,
        };
        chain.push(fbx_model_local_matrix(obj_ref));
        cur = obj_ref.parent_model();
    }
    let mut world = Mat4::IDENTITY;
    for m in chain.into_iter().rev() {
        world *= m;
    }
    world
}

fn gltf_image_to_texture(data: gltf::image::Data, max_edge: u32) -> Model3dTexture {
    let w = data.width;
    let h = data.height;
    let px = (w as usize) * (h as usize);
    let rgba: Vec<u8> = match data.format {
        gltf::image::Format::R8G8B8A8 => data.pixels,
        gltf::image::Format::R8G8B8 => {
            let mut out = Vec::with_capacity(px * 4);
            for c in data.pixels.chunks_exact(3) {
                out.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
            out
        }
        gltf::image::Format::R8 => {
            let mut out = Vec::with_capacity(px * 4);
            for &v in &data.pixels {
                out.extend_from_slice(&[v, v, v, 255]);
            }
            out
        }
        gltf::image::Format::R8G8 => {
            let mut out = Vec::with_capacity(px * 4);
            for c in data.pixels.chunks_exact(2) {
                out.extend_from_slice(&[c[0], c[0], c[0], c[1]]);
            }
            out
        }
        gltf::image::Format::R16G16B16A16 => {
            let mut out = Vec::with_capacity(px * 4);
            for c in data.pixels.chunks_exact(8) {
                out.extend_from_slice(&[c[1], c[3], c[5], c[7]]);
            }
            out
        }
        gltf::image::Format::R16G16B16 => {
            let mut out = Vec::with_capacity(px * 4);
            for c in data.pixels.chunks_exact(6) {
                out.extend_from_slice(&[c[1], c[3], c[5], 255]);
            }
            out
        }
        gltf::image::Format::R16 => {
            let mut out = Vec::with_capacity(px * 4);
            for c in data.pixels.chunks_exact(2) {
                out.extend_from_slice(&[c[1], c[1], c[1], 255]);
            }
            out
        }
        gltf::image::Format::R16G16 => {
            let mut out = Vec::with_capacity(px * 4);
            for c in data.pixels.chunks_exact(4) {
                out.extend_from_slice(&[c[1], c[1], c[1], c[3]]);
            }
            out
        }
        gltf::image::Format::R32G32B32FLOAT => {
            let mut out = Vec::with_capacity(px * 4);
            for c in data.pixels.chunks_exact(12) {
                let r = f32::from_le_bytes(c[0..4].try_into().unwrap());
                let g = f32::from_le_bytes(c[4..8].try_into().unwrap());
                let b = f32::from_le_bytes(c[8..12].try_into().unwrap());
                out.extend_from_slice(&[
                    (r.clamp(0.0, 1.0) * 255.0) as u8,
                    (g.clamp(0.0, 1.0) * 255.0) as u8,
                    (b.clamp(0.0, 1.0) * 255.0) as u8,
                    255,
                ]);
            }
            out
        }
        gltf::image::Format::R32G32B32A32FLOAT => {
            let mut out = Vec::with_capacity(px * 4);
            for c in data.pixels.chunks_exact(16) {
                let r = f32::from_le_bytes(c[0..4].try_into().unwrap());
                let g = f32::from_le_bytes(c[4..8].try_into().unwrap());
                let b = f32::from_le_bytes(c[8..12].try_into().unwrap());
                let a = f32::from_le_bytes(c[12..16].try_into().unwrap());
                out.extend_from_slice(&[
                    (r.clamp(0.0, 1.0) * 255.0) as u8,
                    (g.clamp(0.0, 1.0) * 255.0) as u8,
                    (b.clamp(0.0, 1.0) * 255.0) as u8,
                    (a.clamp(0.0, 1.0) * 255.0) as u8,
                ]);
            }
            out
        }
    };
    downscale_rgba_if_needed(w, h, rgba, max_edge)
}

fn traverse_gltf_node(
    node: &gltf::Node<'_>,
    parent_xfrm: Mat4,
    buffers: &[gltf::buffer::Data],
    fallback_mat: usize,
    out: &mut Vec<Model3dMesh>,
) {
    let local = Mat4::from_cols_array_2d(&node.transform().matrix());
    let world = parent_xfrm * local;
    if let Some(mesh) = node.mesh() {
        append_gltf_mesh(&mesh, world, buffers, fallback_mat, out);
    }
    for ch in node.children() {
        traverse_gltf_node(&ch, world, buffers, fallback_mat, out);
    }
}

fn append_gltf_mesh(
    mesh: &gltf::Mesh<'_>,
    world: Mat4,
    buffers: &[gltf::buffer::Data],
    fallback_mat: usize,
    out: &mut Vec<Model3dMesh>,
) {
    let m3 = Mat3::from_mat4(world);
    let normal_mat = if m3.determinant().abs() > 1e-8 {
        m3.inverse().transpose()
    } else {
        Mat3::IDENTITY
    };
    let mesh_base = mesh.name().unwrap_or("Mesh");

    for (prim_ix, prim) in mesh.primitives().enumerate() {
        let reader = prim.reader(|buffer| Some(&buffers[buffer.index()]));
        let Some(positions_iter) = reader.read_positions() else {
            continue;
        };
        let positions: Vec<[f32; 3]> = positions_iter.collect();
        if positions.is_empty() {
            continue;
        }
        let normals_opt: Option<Vec<[f32; 3]>> = reader.read_normals().map(|it| it.collect());
        let uvs_opt: Option<Vec<[f32; 2]>> =
            reader.read_tex_coords(0).map(|it| it.into_f32().collect());
        let colors_opt: Option<Vec<[f32; 4]>> =
            reader.read_colors(0).map(|it| it.into_rgba_f32().collect());

        let mut vertices = Vec::with_capacity(positions.len());
        for (i, pos) in positions.iter().enumerate() {
            let wp = world.transform_point3(Vec3::from_array(*pos));
            let wn = if let Some(ref ns) = normals_opt {
                let raw = ns.get(i).copied().unwrap_or([0.0, 1.0, 0.0]);
                let tr = normal_mat * Vec3::from_array(raw);
                if tr.length_squared() > 1e-12 {
                    tr.normalize().to_array()
                } else {
                    [0.0, 1.0, 0.0]
                }
            } else {
                [0.0, 1.0, 0.0]
            };
            let uv = uvs_opt
                .as_ref()
                .and_then(|u| u.get(i).copied())
                .unwrap_or([0.0, 0.0]);
            let color = colors_opt
                .as_ref()
                .and_then(|c| c.get(i).copied())
                .unwrap_or([1.0, 1.0, 1.0, 1.0]);
            vertices.push(Vertex3d {
                position: wp.to_array(),
                normal: wn,
                uv,
                color,
            });
        }

        let is_point_cloud = prim.mode() == gltf::mesh::Mode::Points;
        let indices: Vec<u32> = if is_point_cloud {
            Vec::new()
        } else {
            let raw_idx: Vec<u32> = reader
                .read_indices()
                .map(|r| r.into_u32().collect())
                .unwrap_or_else(|| (0..vertices.len() as u32).collect());
            match prim.mode() {
                gltf::mesh::Mode::Triangles => raw_idx,
                gltf::mesh::Mode::TriangleStrip => {
                    let mut tris = Vec::new();
                    for (k, w) in raw_idx.windows(3).enumerate() {
                        if k % 2 == 0 {
                            tris.extend_from_slice(&[w[0], w[1], w[2]]);
                        } else {
                            tris.extend_from_slice(&[w[1], w[0], w[2]]);
                        }
                    }
                    tris
                }
                gltf::mesh::Mode::TriangleFan => {
                    let mut tris = Vec::new();
                    if raw_idx.len() >= 3 {
                        for k in 1..raw_idx.len() - 1 {
                            tris.extend_from_slice(&[raw_idx[0], raw_idx[k], raw_idx[k + 1]]);
                        }
                    }
                    tris
                }
                _ => raw_idx,
            }
        };

        if normals_opt.is_none() && !is_point_cloud {
            compute_smooth_normals(&mut vertices, &indices);
        }

        let name = if mesh.primitives().len() > 1 {
            format!("{mesh_base} #{prim_ix}")
        } else {
            mesh_base.to_string()
        };

        out.push(Model3dMesh {
            name,
            vertices,
            indices,
            material_idx: prim.material().index().unwrap_or(fallback_mat),
            visible: true,
            is_point_cloud,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;

    #[test]
    fn loads_obj_with_mtl_stl_ascii_binary_ply_and_glb() {
        let tmp = tempdir().unwrap();

        // 1. OBJ + MTL
        let mtl_path = tmp.path().join("tri.mtl");
        fs::write(&mtl_path, "newmtl Red\nKd 0.9 0.1 0.1\nNs 100.0\n").unwrap();
        let obj_path = tmp.path().join("tri.obj");
        fs::write(
            &obj_path,
            "mtllib tri.mtl\no Tri\nusemtl Red\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n",
        )
        .unwrap();
        let obj = Model3dScene::load(&obj_path).unwrap();
        assert_eq!(obj.format, Model3dFormat::Obj);
        assert_eq!(obj.total_vertices, 3);
        assert_eq!(obj.total_triangles, 1);
        assert!((obj.materials[obj.meshes[0].material_idx].base_color[0] - 0.9).abs() < 1e-3);

        // Thumbnail options also load cleanly
        let obj_thumb =
            Model3dScene::load_with_options(&obj_path, &Model3dLoadOptions::thumbnail()).unwrap();
        assert_eq!(obj_thumb.total_triangles, 1);

        // 2. ASCII STL
        let stl_ascii = tmp.path().join("ascii.stl");
        fs::write(
            &stl_ascii,
            "solid s\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid s\n",
        )
        .unwrap();
        let astl = Model3dScene::load(&stl_ascii).unwrap();
        assert_eq!(astl.format, Model3dFormat::Stl);
        assert_eq!(astl.total_triangles, 1);

        // 3. Binary STL
        let stl_bin = tmp.path().join("bin.stl");
        {
            let mut f = File::create(&stl_bin).unwrap();
            f.write_all(&[0u8; 80]).unwrap();
            f.write_all(&1u32.to_le_bytes()).unwrap();
            for v in [
                0.0f32, 0.0, 0.0, // zero normal forces auto-compute
                0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 2.0, 0.0,
            ] {
                f.write_all(&v.to_le_bytes()).unwrap();
            }
            f.write_all(&0u16.to_le_bytes()).unwrap();
        }
        let bstl = Model3dScene::load(&stl_bin).unwrap();
        assert_eq!(bstl.total_triangles, 1);
        assert!((bstl.bounds_max[0] - 2.0).abs() < 1e-5);
        assert!((bstl.meshes[0].vertices[0].normal[2] - 1.0).abs() < 1e-4);

        // 4. ASCII PLY mesh with vertex colors + point cloud PLY
        let ply_mesh = tmp.path().join("mesh.ply");
        fs::write(
            &ply_mesh,
            "ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0 255 0 0\n1 0 0 0 255 0\n0 1 0 0 0 255\n3 0 1 2\n",
        )
        .unwrap();
        let ply = Model3dScene::load(&ply_mesh).unwrap();
        assert_eq!(ply.format, Model3dFormat::Ply);
        assert_eq!(ply.total_triangles, 1);
        assert!(!ply.meshes[0].is_point_cloud);
        assert!((ply.meshes[0].vertices[0].color[0] - 1.0).abs() < 1e-3);

        let ply_pc = tmp.path().join("cloud.ply");
        fs::write(
            &ply_pc,
            "ply\nformat ascii 1.0\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\nend_header\n0 0 0\n1 2 3\n",
        )
        .unwrap();
        let pc = Model3dScene::load(&ply_pc).unwrap();
        assert!(pc.meshes[0].is_point_cloud);
        assert_eq!(pc.total_vertices, 2);

        // 5. Minimal GLB binary (1 triangle)
        let mut bin = Vec::new();
        for f in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend_from_slice(&f.to_le_bytes());
        }
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],"buffers":[{{"byteLength":{}}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":{}}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}}]}}"#,
            bin.len(),
            bin.len()
        );
        let mut json_bytes = json.into_bytes();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }
        let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let glb_path = tmp.path().join("tri.glb");
        {
            let mut f = File::create(&glb_path).unwrap();
            f.write_all(b"glTF").unwrap();
            f.write_all(&2u32.to_le_bytes()).unwrap();
            f.write_all(&(total_len as u32).to_le_bytes()).unwrap();
            f.write_all(&(json_bytes.len() as u32).to_le_bytes()).unwrap();
            f.write_all(&0x4E4F534Au32.to_le_bytes()).unwrap();
            f.write_all(&json_bytes).unwrap();
            f.write_all(&(bin.len() as u32).to_le_bytes()).unwrap();
            f.write_all(&0x004E4942u32.to_le_bytes()).unwrap();
            f.write_all(&bin).unwrap();
        }
        let glb = Model3dScene::load(&glb_path).unwrap();
        assert_eq!(glb.format, Model3dFormat::Glb);
        assert_eq!(glb.total_vertices, 3);
        assert_eq!(glb.total_triangles, 1);

        let glb_thumb =
            Model3dScene::load_with_options(&glb_path, &Model3dLoadOptions::thumbnail()).unwrap();
        assert_eq!(glb_thumb.total_triangles, 1);

        // File size ceiling check
        let tiny_cap = Model3dLoadOptions {
            max_file_bytes: 4,
            ..Model3dLoadOptions::thumbnail()
        };
        assert!(Model3dScene::load_with_options(&glb_path, &tiny_cap).is_err());
    }
}
