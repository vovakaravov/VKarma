use gpui_kit::{Image, ImageFormat};
use image::{DynamicImage, ExtendedColorType, ImageEncoder as _, ImageReader};
use std::path::Path;
use std::sync::Arc;

pub struct DecodedRasterImage {
    pub image: Arc<Image>,
    pub width: f32,
    pub height: f32,
    pub format_label: &'static str,
}

pub fn format_label_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "PNG",
        "jpg" | "jpeg" | "jpe" | "jfif" => "JPEG",
        "webp" => "WEBP",
        "gif" => "GIF",
        "bmp" | "dib" => "BMP",
        "tif" | "tiff" => "TIFF",
        "exr" => "EXR",
        "hdr" => "HDR",
        "tga" => "TGA",
        "qoi" => "QOI",
        "ico" => "ICO",
        "cur" => "CUR",
        "pnm" | "pbm" | "pgm" | "ppm" | "pam" => "PNM",
        "dds" => "DDS",
        "ff" => "FARBFELD",
        _ => "IMG",
    }
}

/// Returns `false` for formats GPUI decodes natively (`png`, `jpg`, `jpeg`, `gif`,
/// `webp`, `bmp`) so native animated GIF/WebP and fast path remain intact, and `true`
/// for extended raster formats handled via the `image` crate.
pub fn needs_custom_decode(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    !matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
    )
}

pub fn probe_image_dimensions(path: &Path) -> Option<(f32, f32)> {
    crate::markdown::read_image_dimensions(path)
        .or_else(|| image::image_dimensions(path).ok().map(|(w, h)| (w as f32, h as f32)))
}

#[inline]
fn hdr_channel_to_u8(v: f32) -> u8 {
    if !v.is_finite() || v <= 0.0 {
        return 0;
    }
    let mapped = v / (1.0 + v);
    let srgb = mapped.powf(1.0 / 2.2).clamp(0.0, 1.0);
    (srgb * 255.0).round() as u8
}

fn dynamic_image_to_rgba8(img: DynamicImage) -> image::RgbaImage {
    match img {
        DynamicImage::ImageRgb32F(buf) => {
            let (w, h) = buf.dimensions();
            let mut out = image::RgbaImage::new(w, h);
            for (px, dst) in buf.pixels().zip(out.pixels_mut()) {
                *dst = image::Rgba([
                    hdr_channel_to_u8(px.0[0]),
                    hdr_channel_to_u8(px.0[1]),
                    hdr_channel_to_u8(px.0[2]),
                    255,
                ]);
            }
            out
        }
        DynamicImage::ImageRgba32F(buf) => {
            let (w, h) = buf.dimensions();
            let mut out = image::RgbaImage::new(w, h);
            for (px, dst) in buf.pixels().zip(out.pixels_mut()) {
                let a = if px.0[3].is_finite() {
                    (px.0[3].clamp(0.0, 1.0) * 255.0).round() as u8
                } else {
                    255
                };
                *dst = image::Rgba([
                    hdr_channel_to_u8(px.0[0]),
                    hdr_channel_to_u8(px.0[1]),
                    hdr_channel_to_u8(px.0[2]),
                    a,
                ]);
            }
            out
        }
        other => other.to_rgba8(),
    }
}

pub fn decode_raster_to_gpui_image(path: &Path) -> Result<DecodedRasterImage, String> {
    let reader = ImageReader::open(path)
        .map_err(|e| format!("Failed to open {}: {e}", path.display()))?
        .with_guessed_format()
        .map_err(|e| format!("Failed to detect image format: {e}"))?;
    let dyn_img = reader
        .decode()
        .map_err(|e| format!("Failed to decode {}: {e}", format_label_for_path(path)))?;

    let rgba = dynamic_image_to_rgba8(dyn_img);
    let (w, h) = rgba.dimensions();
    let mut png_bytes = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new_with_quality(
        &mut png_bytes,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::NoFilter,
    );
    encoder
        .write_image(&rgba, w, h, ExtendedColorType::Rgba8)
        .map_err(|e| format!("PNG re-encode error: {e}"))?;

    Ok(DecodedRasterImage {
        image: Arc::new(Image::from_bytes(ImageFormat::Png, png_bytes)),
        width: w as f32,
        height: h as f32,
        format_label: format_label_for_path(path),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb, Rgba, RgbaImage};
    use tempfile::TempDir;

    fn sample_rgba8(w: u32, h: u32) -> RgbaImage {
        ImageBuffer::from_fn(w, h, |x, y| {
            Rgba([
                ((x * 19) % 255) as u8,
                ((y * 37) % 255) as u8,
                (((x + y) * 13) % 255) as u8,
                255,
            ])
        })
    }

    #[test]
    fn decodes_extended_raster_formats_and_probes_dimensions() {
        let dir = TempDir::new().unwrap();
        let img8 = sample_rgba8(16, 12);

        for ext in ["tiff", "tga", "qoi", "ppm", "webp", "ico", "bmp"] {
            let p = dir.path().join(format!("sample.{ext}"));
            if ext == "ppm" {
                DynamicImage::ImageRgba8(img8.clone())
                    .to_rgb8()
                    .save(&p)
                    .unwrap();
            } else {
                img8.save(&p).unwrap();
            }
            assert_eq!(probe_image_dimensions(&p), Some((16.0, 12.0)), "dims {ext}");
            let decoded = decode_raster_to_gpui_image(&p).unwrap_or_else(|e| panic!("{ext}: {e}"));
            assert_eq!((decoded.width, decoded.height), (16.0, 12.0));
            assert!(!decoded.image.bytes().is_empty());
        }

        // OpenEXR & Radiance HDR float buffers
        let exr_path = dir.path().join("scene.exr");
        let hdr_buf: ImageBuffer<Rgba<f32>, Vec<f32>> =
            ImageBuffer::from_fn(10, 8, |x, y| Rgba([x as f32 * 0.4, y as f32 * 0.3, 1.5, 1.0]));
        DynamicImage::ImageRgba32F(hdr_buf)
            .save(&exr_path)
            .unwrap();
        assert_eq!(probe_image_dimensions(&exr_path), Some((10.0, 8.0)));
        let dec_exr = decode_raster_to_gpui_image(&exr_path).unwrap();
        assert_eq!(dec_exr.format_label, "EXR");
        assert_eq!((dec_exr.width, dec_exr.height), (10.0, 8.0));

        let hdr_path = dir.path().join("env.hdr");
        let rgb32: ImageBuffer<Rgb<f32>, Vec<f32>> =
            ImageBuffer::from_fn(12, 6, |x, y| Rgb([x as f32 * 0.5, y as f32 * 0.2, 2.0]));
        DynamicImage::ImageRgb32F(rgb32).save(&hdr_path).unwrap();
        let dec_hdr = decode_raster_to_gpui_image(&hdr_path).unwrap();
        assert_eq!(dec_hdr.format_label, "HDR");
        assert_eq!((dec_hdr.width, dec_hdr.height), (12.0, 6.0));
    }

    #[test]
    fn custom_decode_predicate_preserves_native_gpui_fast_path() {
        assert!(!needs_custom_decode(Path::new("photo.png")));
        assert!(!needs_custom_decode(Path::new("anim.webp")));
        assert!(needs_custom_decode(Path::new("render.exr")));
        assert!(needs_custom_decode(Path::new("scan.tiff")));
        assert!(needs_custom_decode(Path::new("fav.ico")));
    }
}
