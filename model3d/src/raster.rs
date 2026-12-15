use crate::{Model3dMaterial, Model3dScene, Model3dTexture, Vertex3d};
use glam::{Mat4, Vec3, Vec4};
use image::{Rgba, RgbaImage};

const MAX_THROTTLED_TRIANGLES: usize = 450_000;
const POINT_SPLAT_BASE_RADIUS: i32 = 1;

#[derive(Clone, Copy)]
struct ProjectedVert {
    sx: f32,
    sy: f32,
    ndc_z: f32,
    inv_w: f32,
    world_pos: Vec3,
    normal: Vec3,
    uv: [f32; 2],
    color: [f32; 4],
}

fn srgb_u8_to_linear(v: u8) -> f32 {
    let x = v as f32 / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb_u8(v: f32) -> u8 {
    let c = v.clamp(0.0, 1.0);
    let s = if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn sample_texture_bilinear(tex: &Model3dTexture, u: f32, v: f32) -> [f32; 4] {
    if tex.width == 0 || tex.height == 0 || tex.rgba.len() < 4 {
        return [1.0, 1.0, 1.0, 1.0];
    }
    let fu = u.rem_euclid(1.0) * (tex.width as f32 - 1.0).max(0.0);
    let fv = v.rem_euclid(1.0) * (tex.height as f32 - 1.0).max(0.0);
    let x0 = (fu.floor() as u32).min(tex.width - 1);
    let y0 = (fv.floor() as u32).min(tex.height - 1);
    let x1 = (x0 + 1).min(tex.width - 1);
    let y1 = (y0 + 1).min(tex.height - 1);
    let tx = fu - x0 as f32;
    let ty = fv - y0 as f32;

    let fetch = |x: u32, y: u32| -> [f32; 4] {
        let i = ((y as usize) * (tex.width as usize) + (x as usize)) * 4;
        [
            srgb_u8_to_linear(tex.rgba[i]),
            srgb_u8_to_linear(tex.rgba[i + 1]),
            srgb_u8_to_linear(tex.rgba[i + 2]),
            tex.rgba[i + 3] as f32 / 255.0,
        ]
    };

    let c00 = fetch(x0, y0);
    let c10 = fetch(x1, y0);
    let c01 = fetch(x0, y1);
    let c11 = fetch(x1, y1);
    let mut out = [0.0f32; 4];
    for k in 0..4 {
        let top = c00[k] * (1.0 - tx) + c10[k] * tx;
        let bot = c01[k] * (1.0 - tx) + c11[k] * tx;
        out[k] = top * (1.0 - ty) + bot * ty;
    }
    out
}

struct CameraRig {
    eye: Vec3,
    view_proj: Mat4,
    key_dir: Vec3,
    fill_dir: Vec3,
    rim_dir: Vec3,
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

fn fit_camera(bounds_min: [f32; 3], bounds_max: [f32; 3]) -> CameraRig {
    let bmin = Vec3::from_array(bounds_min);
    let bmax = Vec3::from_array(bounds_max);
    let center = 0.5 * (bmin + bmax);
    let extents = (bmax - bmin).max(Vec3::splat(1e-3));
    let radius = (extents.length() * 0.5).max(0.1);

    let yaw = 0.65_f32;
    let pitch = 0.42_f32;
    let dir = Vec3::new(
        pitch.cos() * yaw.sin(),
        pitch.sin(),
        pitch.cos() * yaw.cos(),
    )
    .normalize();
    let forward = -dir;
    let right = forward.cross(Vec3::Y).normalize();
    let cam_up = right.cross(forward).normalize();

    let fov_y = 40.0_f32.to_radians();
    let half_tan = (fov_y * 0.5).tan();
    let fill_ratio = 0.84_f32;

    let mut dist = radius * 2.2;
    let mut min_cz = f32::INFINITY;
    let mut max_cz = f32::NEG_INFINITY;

    for sx in 0..2 {
        for sy in 0..2 {
            for sz in 0..2 {
                let corner = Vec3::new(
                    if sx == 0 { bmin.x } else { bmax.x },
                    if sy == 0 { bmin.y } else { bmax.y },
                    if sz == 0 { bmin.z } else { bmax.z },
                );
                let rel = corner - center;
                let cx = rel.dot(right).abs();
                let cy = rel.dot(cam_up).abs();
                let cz = rel.dot(dir);
                min_cz = min_cz.min(cz);
                max_cz = max_cz.max(cz);
                let req_x = cz + cx / (half_tan * fill_ratio);
                let req_y = cz + cy / (half_tan * fill_ratio);
                dist = dist.max(req_x).max(req_y);
            }
        }
    }

    dist = dist.max(max_cz + radius * 0.25);
    let eye = center + dir * dist;
    let z_near = (dist - max_cz).max(radius * 0.02) * 0.7;
    let z_far = (dist - min_cz + radius * 0.5).max(z_near + 1.0);

    let view = mat4_look_at_rh(eye, center, Vec3::Y);
    let proj = mat4_perspective_rh(fov_y, 1.0, z_near, z_far);

    CameraRig {
        eye,
        view_proj: proj * view,
        key_dir: (right * 0.55 + cam_up * 0.72 + dir * 0.42).normalize(),
        fill_dir: (-right * 0.75 + cam_up * 0.25 + dir * 0.55).normalize(),
        rim_dir: (right * 0.25 + cam_up * 0.55 - dir * 0.80).normalize(),
    }
}

fn project_vertex(v: &Vertex3d, cam: &CameraRig, rw: f32, rh: f32) -> Option<ProjectedVert> {
    let p = Vec3::from_array(v.position);
    if !p.is_finite() {
        return None;
    }
    let clip: Vec4 = cam.view_proj * p.extend(1.0);
    if !clip.is_finite() || clip.w <= 1e-6 {
        return None;
    }
    let inv_w = 1.0 / clip.w;
    let ndc = clip.truncate() * inv_w;
    if !ndc.is_finite() {
        return None;
    }
    let n = Vec3::from_array(v.normal);
    let normal = if n.is_finite() && n.length_squared() > 1e-12 {
        n.normalize()
    } else {
        Vec3::Y
    };
    Some(ProjectedVert {
        sx: (ndc.x + 1.0) * 0.5 * rw,
        sy: (1.0 - ndc.y) * 0.5 * rh,
        ndc_z: ndc.z,
        inv_w,
        world_pos: p,
        normal,
        uv: v.uv,
        color: v.color,
    })
}

fn shade_surface(
    normal: Vec3,
    world_pos: Vec3,
    albedo: [f32; 3],
    emissive: [f32; 3],
    roughness: f32,
    cam: &CameraRig,
) -> [u8; 4] {
    let view_dir = (cam.eye - world_pos).normalize_or(Vec3::Y);
    let mut n = normal.normalize_or(Vec3::Y);
    if n.dot(view_dir) < 0.0 {
        n = -n;
    }

    let n_dot_key = n.dot(cam.key_dir).max(0.0);
    let n_dot_fill = n.dot(cam.fill_dir).max(0.0);
    let n_dot_rim = n.dot(cam.rim_dir).max(0.0);

    let hemi = 0.5 + 0.5 * n.y;
    let ambient = Vec3::new(0.11, 0.12, 0.14) * (1.0 - hemi)
        + Vec3::new(0.22, 0.24, 0.27) * hemi;
    let key = Vec3::new(1.08, 1.04, 0.98) * n_dot_key;
    let fill = Vec3::new(0.42, 0.48, 0.58) * n_dot_fill;
    let rim = Vec3::new(0.38, 0.42, 0.48) * n_dot_rim.powf(1.5);

    let half_vec = (cam.key_dir + view_dir).normalize_or(Vec3::Y);
    let shininess = 8.0 + (1.0 - roughness.clamp(0.05, 0.95)) * 72.0;
    let spec_strength = 0.18 * (1.0 - roughness.clamp(0.05, 0.95) * 0.75);
    let spec = Vec3::splat(spec_strength * n.dot(half_vec).max(0.0).powf(shininess));

    let base = Vec3::from_array(albedo).clamp(Vec3::ZERO, Vec3::splat(1.0));
    let lit = base * (ambient + key + fill) + rim * (base * 0.5 + Vec3::splat(0.5)) + spec + Vec3::from_array(emissive);
    // Gentle tone-map to preserve highlights without clipping harsh whites.
    let mapped = lit / (lit + Vec3::splat(0.32)) * 1.25;

    [
        linear_to_srgb_u8(mapped.x),
        linear_to_srgb_u8(mapped.y),
        linear_to_srgb_u8(mapped.z),
        255,
    ]
}

#[inline]
fn edge_fn(ax: f32, ay: f32, bx: f32, by: f32, cx: f32, cy: f32) -> f32 {
    (cx - ax) * (by - ay) - (cy - ay) * (bx - ax)
}

fn downsample_rgba(src: &[u8], ss_size: u32, ss: u32, out_size: u32) -> RgbaImage {
    if ss == 1 {
        return RgbaImage::from_raw(out_size, out_size, src.to_vec())
            .unwrap_or_else(|| RgbaImage::new(out_size, out_size));
    }
    let mut out = vec![0u8; (out_size as usize) * (out_size as usize) * 4];
    let stride = ss_size as usize;
    let samples = (ss * ss) as f32;

    for y in 0..out_size as usize {
        for x in 0..out_size as usize {
            let mut r = 0.0f32;
            let mut g = 0.0f32;
            let mut b = 0.0f32;
            let mut a = 0.0f32;
            for dy in 0..ss as usize {
                for dx in 0..ss as usize {
                    let sx = x * ss as usize + dx;
                    let sy = y * ss as usize + dy;
                    let idx = (sy * stride + sx) * 4;
                    let sa = src[idx + 3] as f32 / 255.0;
                    if sa > 0.0 {
                        r += (src[idx] as f32) * sa;
                        g += (src[idx + 1] as f32) * sa;
                        b += (src[idx + 2] as f32) * sa;
                        a += sa;
                    }
                }
            }
            let out_idx = (y * (out_size as usize) + x) * 4;
            if a > 1e-4 {
                out[out_idx] = (r / a).clamp(0.0, 255.0).round() as u8;
                out[out_idx + 1] = (g / a).clamp(0.0, 255.0).round() as u8;
                out[out_idx + 2] = (b / a).clamp(0.0, 255.0).round() as u8;
                out[out_idx + 3] = ((a / samples) * 255.0).clamp(0.0, 255.0).round() as u8;
            }
        }
    }

    RgbaImage::from_raw(out_size, out_size, out)
        .unwrap_or_else(|| RgbaImage::new(out_size, out_size))
}

/// Renders a transparent-background 3D model thumbnail purely on the CPU.
pub fn render_thumbnail(scene: &Model3dScene, size: u32) -> RgbaImage {
    let out_size = size.clamp(32, 1024);
    let ss: u32 = if out_size <= 256 { 2 } else { 1 };
    let rw = out_size * ss;
    let rh = out_size * ss;
    let rwf = rw as f32;
    let rhf = rh as f32;

    let px_count = (rw as usize) * (rh as usize);
    let mut color_buf = vec![0u8; px_count * 4];
    let mut depth_buf = vec![f32::INFINITY; px_count];

    let cam = fit_camera(scene.bounds_min, scene.bounds_max);
    let default_mat = Model3dMaterial::default();
    let tri_stride = if scene.total_triangles > MAX_THROTTLED_TRIANGLES {
        (scene.total_triangles / MAX_THROTTLED_TRIANGLES).max(1)
    } else {
        1
    };

    for mesh in &scene.meshes {
        if !mesh.visible || mesh.vertices.is_empty() {
            continue;
        }
        let mat = scene
            .materials
            .get(mesh.material_idx)
            .unwrap_or(&default_mat);
        let tex = mat.base_color_tex.and_then(|ix| scene.textures.get(ix));

        if mesh.is_point_cloud {
            let point_stride = if mesh.vertices.len() > MAX_THROTTLED_TRIANGLES {
                (mesh.vertices.len() / MAX_THROTTLED_TRIANGLES).max(1)
            } else {
                1
            };
            let splat_r = POINT_SPLAT_BASE_RADIUS * (ss as i32);
            for v in mesh.vertices.iter().step_by(point_stride) {
                let Some(pv) = project_vertex(v, &cam, rwf, rhf) else {
                    continue;
                };
                if pv.ndc_z < 0.0 || pv.ndc_z > 1.0 {
                    continue;
                }
                let cx = pv.sx.round() as i32;
                let cy = pv.sy.round() as i32;
                if cx < -splat_r || cy < -splat_r || cx >= rw as i32 + splat_r || cy >= rh as i32 + splat_r {
                    continue;
                }
                let albedo = [
                    (mat.base_color[0] * pv.color[0]).clamp(0.0, 1.0),
                    (mat.base_color[1] * pv.color[1]).clamp(0.0, 1.0),
                    (mat.base_color[2] * pv.color[2]).clamp(0.0, 1.0),
                ];
                let shaded = shade_surface(
                    pv.normal,
                    pv.world_pos,
                    albedo,
                    mat.emissive,
                    mat.roughness,
                    &cam,
                );
                let y0 = (cy - splat_r).max(0);
                let y1 = (cy + splat_r).min(rh as i32 - 1);
                let x0 = (cx - splat_r).max(0);
                let x1 = (cx + splat_r).min(rw as i32 - 1);
                for py in y0..=y1 {
                    for px in x0..=x1 {
                        let idx = (py as usize) * (rw as usize) + (px as usize);
                        if pv.ndc_z < depth_buf[idx] {
                            depth_buf[idx] = pv.ndc_z;
                            let ci = idx * 4;
                            color_buf[ci..ci + 4].copy_from_slice(&shaded);
                        }
                    }
                }
            }
            continue;
        }

        // Pre-project vertices once per mesh so shared vertices aren't re-transformed.
        let projected: Vec<Option<ProjectedVert>> = mesh
            .vertices
            .iter()
            .map(|v| project_vertex(v, &cam, rwf, rhf))
            .collect();

        for tri in mesh.indices.chunks_exact(3).step_by(tri_stride) {
            let (Some(v0), Some(mut v1), Some(mut v2)) = (
                projected.get(tri[0] as usize).copied().flatten(),
                projected.get(tri[1] as usize).copied().flatten(),
                projected.get(tri[2] as usize).copied().flatten(),
            ) else {
                continue;
            };

            let mut area = edge_fn(v0.sx, v0.sy, v1.sx, v1.sy, v2.sx, v2.sy);
            if area.abs() < 1e-4 {
                continue;
            }
            if area < 0.0 {
                std::mem::swap(&mut v1, &mut v2);
                area = -area;
            }
            let inv_area = 1.0 / area;

            let min_x = (v0.sx.min(v1.sx).min(v2.sx).floor() as i32).max(0);
            let max_x = (v0.sx.max(v1.sx).max(v2.sx).ceil() as i32).min(rw as i32 - 1);
            let min_y = (v0.sy.min(v1.sy).min(v2.sy).floor() as i32).max(0);
            let max_y = (v0.sy.max(v1.sy).max(v2.sy).ceil() as i32).min(rh as i32 - 1);
            if min_x > max_x || min_y > max_y {
                continue;
            }

            let face_normal = (v1.world_pos - v0.world_pos)
                .cross(v2.world_pos - v0.world_pos)
                .normalize_or(Vec3::Y);

            for py in min_y..=max_y {
                let fy = py as f32 + 0.5;
                for px in min_x..=max_x {
                    let fx = px as f32 + 0.5;
                    let e0 = edge_fn(v1.sx, v1.sy, v2.sx, v2.sy, fx, fy);
                    if e0 < 0.0 {
                        continue;
                    }
                    let e1 = edge_fn(v2.sx, v2.sy, v0.sx, v0.sy, fx, fy);
                    if e1 < 0.0 {
                        continue;
                    }
                    let e2 = edge_fn(v0.sx, v0.sy, v1.sx, v1.sy, fx, fy);
                    if e2 < 0.0 {
                        continue;
                    }

                    let b0 = e0 * inv_area;
                    let b1 = e1 * inv_area;
                    let b2 = e2 * inv_area;
                    let ndc_z = b0 * v0.ndc_z + b1 * v1.ndc_z + b2 * v2.ndc_z;
                    if !(0.0..=1.0).contains(&ndc_z) {
                        continue;
                    }
                    let idx = (py as usize) * (rw as usize) + (px as usize);
                    if ndc_z >= depth_buf[idx] {
                        continue;
                    }

                    let w0 = b0 * v0.inv_w;
                    let w1 = b1 * v1.inv_w;
                    let w2 = b2 * v2.inv_w;
                    let w_sum = w0 + w1 + w2;
                    if w_sum <= 1e-8 {
                        continue;
                    }
                    let inv_w_sum = 1.0 / w_sum;
                    let k0 = w0 * inv_w_sum;
                    let k1 = w1 * inv_w_sum;
                    let k2 = w2 * inv_w_sum;

                    let interp_n = v0.normal * k0 + v1.normal * k1 + v2.normal * k2;
                    let n = if interp_n.length_squared() > 1e-8 {
                        interp_n.normalize()
                    } else {
                        face_normal
                    };
                    let world_pos = v0.world_pos * k0 + v1.world_pos * k1 + v2.world_pos * k2;
                    let vc = [
                        v0.color[0] * k0 + v1.color[0] * k1 + v2.color[0] * k2,
                        v0.color[1] * k0 + v1.color[1] * k1 + v2.color[1] * k2,
                        v0.color[2] * k0 + v1.color[2] * k1 + v2.color[2] * k2,
                    ];

                    let mut albedo = [
                        mat.base_color[0] * vc[0],
                        mat.base_color[1] * vc[1],
                        mat.base_color[2] * vc[2],
                    ];
                    if let Some(t) = tex {
                        let u = v0.uv[0] * k0 + v1.uv[0] * k1 + v2.uv[0] * k2;
                        let v = v0.uv[1] * k0 + v1.uv[1] * k1 + v2.uv[1] * k2;
                        let sample = sample_texture_bilinear(t, u, v);
                        if sample[3] < 0.08 {
                            continue;
                        }
                        albedo[0] *= sample[0];
                        albedo[1] *= sample[1];
                        albedo[2] *= sample[2];
                    }

                    depth_buf[idx] = ndc_z;
                    let shaded =
                        shade_surface(n, world_pos, albedo, mat.emissive, mat.roughness, &cam);
                    let ci = idx * 4;
                    color_buf[ci..ci + 4].copy_from_slice(&shaded);
                }
            }
        }
    }

    let _ = Rgba([0u8; 4]);
    downsample_rgba(&color_buf, rw, ss, out_size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Model3dFormat, Model3dMesh, compute_smooth_normals, finalize_scene};

    fn make_cube_scene() -> Model3dScene {
        let positions = [
            [-1.0, -1.0, 1.0],
            [1.0, -1.0, 1.0],
            [1.0, 1.0, 1.0],
            [-1.0, 1.0, 1.0],
            [-1.0, -1.0, -1.0],
            [1.0, -1.0, -1.0],
            [1.0, 1.0, -1.0],
            [-1.0, 1.0, -1.0],
        ];
        let mut vertices: Vec<Vertex3d> = positions
            .into_iter()
            .map(|p| Vertex3d {
                position: p,
                ..Default::default()
            })
            .collect();
        let indices = vec![
            0, 1, 2, 0, 2, 3, // +Z
            1, 5, 6, 1, 6, 2, // +X
            5, 4, 7, 5, 7, 6, // -Z
            4, 0, 3, 4, 3, 7, // -X
            3, 2, 6, 3, 6, 7, // +Y
            4, 5, 1, 4, 1, 0, // -Y
        ];
        compute_smooth_normals(&mut vertices, &indices);
        finalize_scene(
            Model3dFormat::Obj,
            vec![Model3dMesh {
                name: "Cube".to_string(),
                vertices,
                indices,
                material_idx: 0,
                visible: true,
                is_point_cloud: false,
            }],
            vec![Model3dMaterial {
                base_color: [0.35, 0.72, 0.88, 1.0],
                ..Default::default()
            }],
            Vec::new(),
        )
    }

    #[test]
    fn renders_cube_thumbnail_with_transparent_bg_and_non_uniform_lighting() {
        let scene = make_cube_scene();
        let img = render_thumbnail(&scene, 128);
        assert_eq!(img.width(), 128);
        assert_eq!(img.height(), 128);
        // Corners must stay transparent
        assert_eq!(img.get_pixel(0, 0)[3], 0);
        assert_eq!(img.get_pixel(127, 127)[3], 0);

        let mut opaque_colors = Vec::new();
        for p in img.pixels() {
            if p[3] > 200 {
                opaque_colors.push((p[0], p[1], p[2]));
            }
        }
        assert!(
            opaque_colors.len() > 2000,
            "expected substantial geometry coverage, got {} opaque pixels",
            opaque_colors.len()
        );
        let min_r = opaque_colors.iter().map(|c| c.0).min().unwrap();
        let max_r = opaque_colors.iter().map(|c| c.0).max().unwrap();
        assert!(max_r > min_r + 15, "expected shading variation ({min_r}..{max_r})");
    }

    #[test]
    fn renders_point_cloud_thumbnail() {
        let mut vertices = Vec::new();
        for x in [-1.0f32, 0.0, 1.0] {
            for y in [-1.0f32, 0.0, 1.0] {
                for z in [-1.0f32, 0.0, 1.0] {
                    vertices.push(Vertex3d {
                        position: [x, y, z],
                        color: [0.9, 0.4, 0.2, 1.0],
                        ..Default::default()
                    });
                }
            }
        }
        let scene = finalize_scene(
            Model3dFormat::Ply,
            vec![Model3dMesh {
                name: "Cloud".to_string(),
                vertices,
                indices: Vec::new(),
                material_idx: 0,
                visible: true,
                is_point_cloud: true,
            }],
            vec![Model3dMaterial::default()],
            Vec::new(),
        );
        let img = render_thumbnail(&scene, 64);
        let drawn = img.pixels().filter(|p| p[3] > 0).count();
        assert!(drawn > 20, "expected splatted points, got {drawn}");
    }
}
