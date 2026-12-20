//! Cover-art format detection, selection and normalization.
//!
//! The iPhone expects JPEG cover art in the MediaLibrary catalogue. Sources in
//! the wild are often PNG, GIF, BMP, TIFF or WebP, and sometimes tagged with a
//! wrong MIME type. This module therefore:
//!
//! 1. detects the real format from the magic bytes (not the MIME string),
//! 2. selects the right picture out of a multi-picture tag (front cover rule),
//! 3. normalizes it to a white-flattened baseline JPEG (ffmpeg first, pure-Rust
//!    [`image`] fallback) capped at a maximum edge length without upscaling.
//!
//! Normalization is best-effort: callers must never drop a track just because
//! its cover could not be converted. Use [`normalize_for_device`] and report
//! the error, but keep the audio.

use anyhow::{Context, Result, bail};
use lofty::picture::{Picture, PictureType};
use std::io::Cursor;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// Default maximum edge length for device cover art (no upscaling).
pub const DEFAULT_MAX_PX: u16 = 1500;

/// A cover image that is ready to be sent to the iPhone.
#[derive(Clone, Debug)]
pub struct NormalizedCover {
    /// The bytes that will be uploaded / embedded.
    pub bytes: Vec<u8>,
    /// Always `image/jpeg` after normalization.
    pub mime: &'static str,
    /// Detected source format: `jpeg`, `png`, `gif`, `bmp`, `tiff`, `webp`.
    pub source: &'static str,
    pub width: u32,
    pub height: u32,
    /// Whether the bytes were re-encoded (false for a pass-through JPEG).
    pub converted: bool,
}

/// Result of picking a picture out of an audio tag.
#[derive(Clone, Debug)]
pub enum CoverSelection {
    Chosen(Vec<u8>),
    None { reason: String },
}

/// Detect an image format from its magic bytes.
///
/// Intentionally independent of MIME metadata: mis-tagged files are common.
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.starts_with(b"BM") && bytes.len() >= 14 {
        Some("bmp")
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        Some("tiff")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("webp")
    } else {
        None
    }
}

/// Pick the cover picture according to the reference rule:
/// - no picture → none,
/// - exactly one picture → use it whatever its type,
/// - several pictures → use the single `CoverFront`, otherwise none.
pub fn select_cover(pictures: &[Picture]) -> CoverSelection {
    match pictures.len() {
        0 => CoverSelection::None {
            reason: "no embedded picture".to_string(),
        },
        1 => CoverSelection::Chosen(pictures[0].data().to_vec()),
        _ => {
            let fronts: Vec<&Picture> = pictures
                .iter()
                .filter(|p| matches!(p.pic_type(), PictureType::CoverFront))
                .collect();
            match fronts.len() {
                1 => CoverSelection::Chosen(fronts[0].data().to_vec()),
                0 => CoverSelection::None {
                    reason: "multiple pictures but no front cover (CoverFront)".to_string(),
                },
                n => CoverSelection::None {
                    reason: format!("{n} front covers; refusing to guess"),
                },
            }
        }
    }
}

/// Normalize a raw cover image for the device.
///
/// - A JPEG already within `max_px` is passed through unchanged.
/// - Everything else (or an oversized JPEG) is converted to a white-flattened
///   JPEG via the pure-Rust `image` crate first, falling back to `ffmpeg` only
///   for formats not compiled into `image` (e.g. WebP).
pub fn normalize_for_device(raw: &[u8], max_px: u16) -> Result<NormalizedCover> {
    if raw.is_empty() {
        bail!("cover image is empty");
    }
    let source = sniff(raw).with_context(
        || "unsupported cover image format (expected JPEG, PNG, GIF, BMP, TIFF or WebP)",
    )?;

    if source == "jpeg"
        && let Ok((w, h)) = jpeg_dimensions(raw)
        && w <= max_px as u32
        && h <= max_px as u32
    {
        return Ok(NormalizedCover {
            bytes: raw.to_vec(),
            mime: "image/jpeg",
            source,
            width: w,
            height: h,
            converted: false,
        });
    }

    // Pure-Rust primary path (zero external process spawn).
    match normalize_with_image(raw, max_px, source) {
        Ok(normalized) => Ok(normalized),
        Err(img_err) => {
            if let Ok(Some(normalized)) = normalize_with_ffmpeg(raw, max_px) {
                return Ok(normalized);
            }
            Err(img_err)
        }
    }
}

/// Normalize a cover for embedding into an audio container. The Apple
/// ecosystem expects JPEG, so this is the same as [`normalize_for_device`].
pub fn normalize_for_embedding(raw: &[u8], max_px: u16) -> Result<NormalizedCover> {
    normalize_for_device(raw, max_px)
}

fn jpeg_dimensions(raw: &[u8]) -> Result<(u32, u32)> {
    image::ImageReader::new(Cursor::new(raw))
        .with_guessed_format()?
        .into_dimensions()
        .context("reading JPEG dimensions")
}

fn normalize_with_ffmpeg(raw: &[u8], max_px: u16) -> Result<Option<NormalizedCover>> {
    if which("ffmpeg").is_none() {
        return Ok(None);
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let input =
        std::env::temp_dir().join(format!("litunes-cover-{}-{stamp}.img", std::process::id()));
    let output = input.with_extension("jpg");
    std::fs::write(&input, raw).context("writing temporary cover input")?;

    let filter = format!(
        "[0:v]scale=w='min({max},iw)':h='min({max},ih)':force_original_aspect_ratio=decrease,format=rgba[fg];\
[fg]drawbox=x=0:y=0:w=iw:h=ih:color=white@1.0:t=fill[bg];\
[bg][fg]overlay=format=auto,format=yuvj420p[out]",
        max = max_px
    );
    let status = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-i"])
        .arg(&input)
        .args([
            "-filter_complex",
            &filter,
            "-map",
            "[out]",
            "-frames:v",
            "1",
            "-q:v",
            "2",
        ])
        .arg(&output)
        .status();

    let result = match status {
        Ok(st) if st.success() => std::fs::read(&output).ok(),
        _ => None,
    };
    let _ = std::fs::remove_file(&input);
    let _ = std::fs::remove_file(&output);

    let Some(bytes) = result else {
        return Ok(None);
    };
    if !bytes.starts_with(&[0xFF, 0xD8, 0xFF]) || bytes.len() < 64 {
        return Ok(None);
    }
    let (width, height) = jpeg_dimensions(&bytes)?;
    Ok(Some(NormalizedCover {
        bytes,
        mime: "image/jpeg",
        source: sniff(raw).unwrap_or("unknown"),
        width,
        height,
        converted: true,
    }))
}

fn normalize_with_image(raw: &[u8], max_px: u16, source: &'static str) -> Result<NormalizedCover> {
    use image::{DynamicImage, ImageFormat, Rgb, RgbImage};

    let decoded = image::ImageReader::new(Cursor::new(raw))
        .with_guessed_format()
        .context("guessing cover image format")?
        .decode()
        .context("decoding cover image")?;

    // Flatten any alpha channel onto a white background (a raw yuvj420p
    // conversion would make transparent areas black).
    let rgba = decoded.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut rgb = RgbImage::new(w, h);
    for (x, y, px) in rgba.enumerate_pixels() {
        let a = px[3] as u32;
        let blend = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
        rgb.put_pixel(x, y, Rgb([blend(px[0]), blend(px[1]), blend(px[2])]));
    }

    let mut img = DynamicImage::ImageRgb8(rgb);
    if w > max_px as u32 || h > max_px as u32 {
        // `resize` preserves aspect ratio and only runs when downscaling here.
        img = img.resize(
            max_px as u32,
            max_px as u32,
            image::imageops::FilterType::Lanczos3,
        );
    }

    let mut bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Jpeg)
        .context("encoding normalized JPEG cover")?;
    if !bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        bail!("cover encoder did not produce a JPEG");
    }
    let (width, height) = jpeg_dimensions(&bytes)?;
    Ok(NormalizedCover {
        bytes,
        mime: "image/jpeg",
        source,
        width,
        height,
        converted: true,
    })
}

fn which(bin: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(bin))
            .find(|candidate| candidate.is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::picture::MimeType;

    fn pic(kind: PictureType, data: &[u8]) -> Picture {
        Picture::new_unchecked(kind, Some(MimeType::Png), None, data.to_vec())
    }

    #[test]
    fn sniff_recognizes_all_supported_formats() {
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpeg"));
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nrest"), Some("png"));
        assert_eq!(sniff(b"GIF89a...."), Some("gif"));
        assert_eq!(sniff(b"GIF87a...."), Some("gif"));
        assert_eq!(
            sniff(b"BM\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00"),
            Some("bmp")
        );
        assert_eq!(sniff(b"II*\0rest"), Some("tiff"));
        assert_eq!(sniff(b"MM\0*rest"), Some("tiff"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(sniff(b"not an image"), None);
    }

    #[test]
    fn sniff_ignores_misleading_payload() {
        // A PNG payload tagged as JPEG is judged by its magic bytes.
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n..."), Some("png"));
    }

    #[test]
    fn select_single_picture_whatever_its_type() {
        let p = pic(PictureType::Other, b"x");
        assert!(matches!(select_cover(&[p]), CoverSelection::Chosen(d) if d == b"x"));
    }

    #[test]
    fn select_front_cover_from_multiple() {
        let a = pic(PictureType::Other, b"a");
        let b = pic(PictureType::CoverFront, b"front");
        assert!(matches!(select_cover(&[a, b]), CoverSelection::Chosen(d) if d == b"front"));
    }

    #[test]
    fn select_none_when_multiple_without_front() {
        let a = pic(PictureType::Other, b"a");
        let b = pic(PictureType::CoverBack, b"back");
        assert!(matches!(select_cover(&[a, b]), CoverSelection::None { .. }));
    }

    #[test]
    fn select_none_when_two_fronts() {
        let a = pic(PictureType::CoverFront, b"a");
        let b = pic(PictureType::CoverFront, b"b");
        assert!(matches!(select_cover(&[a, b]), CoverSelection::None { .. }));
    }

    #[test]
    fn select_none_for_empty_slice() {
        assert!(matches!(select_cover(&[]), CoverSelection::None { .. }));
    }

    #[test]
    fn empty_cover_is_rejected() {
        assert!(normalize_for_device(&[], DEFAULT_MAX_PX).is_err());
    }

    #[test]
    fn unsupported_magic_is_rejected() {
        assert!(normalize_for_device(b"not an image at all", DEFAULT_MAX_PX).is_err());
    }

    fn encode(img: &image::DynamicImage, fmt: image::ImageFormat) -> Vec<u8> {
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), fmt)
            .expect("encode test fixture");
        out
    }

    fn is_jpeg(bytes: &[u8]) -> bool {
        bytes.starts_with(&[0xFF, 0xD8, 0xFF])
    }

    #[test]
    fn small_jpeg_is_passed_through_unchanged() {
        let img = image::DynamicImage::new_rgb8(120, 90);
        let raw = encode(&img, image::ImageFormat::Jpeg);
        let n = normalize_for_device(&raw, DEFAULT_MAX_PX).unwrap();
        assert!(is_jpeg(&n.bytes));
        assert_eq!(n.source, "jpeg");
        assert!(!n.converted, "a small plain JPEG should not be re-encoded");
        assert_eq!((n.width, n.height), (120, 90));
        assert_eq!(n.bytes, raw);
    }

    #[test]
    fn oversized_png_is_downscaled_without_upscaling() {
        // 3000x2000 with alpha: must become <=1500 on the long edge and keep
        // the aspect ratio (1500x1000), never enlarged.
        let mut img = image::RgbaImage::new(3000, 2000);
        for (x, y, px) in img.enumerate_pixels_mut() {
            // Transparent border, solid blue centre.
            if x > 100 && y > 100 && x < 2900 && y < 1900 {
                *px = image::Rgba([0, 0, 255, 255]);
            } else {
                *px = image::Rgba([0, 0, 0, 0]);
            }
        }
        let raw = encode(
            &image::DynamicImage::ImageRgba8(img),
            image::ImageFormat::Png,
        );
        let n = normalize_for_device(&raw, 1500).unwrap();
        assert!(is_jpeg(&n.bytes));
        assert!(n.converted);
        assert_eq!((n.width, n.height), (1500, 1000));
    }

    #[test]
    fn small_png_is_converted_to_jpeg() {
        let img = image::DynamicImage::new_rgba8(64, 64);
        let raw = encode(&img, image::ImageFormat::Png);
        let n = normalize_for_device(&raw, DEFAULT_MAX_PX).unwrap();
        assert!(is_jpeg(&n.bytes));
        assert_eq!(n.source, "png");
        assert!(n.converted);
        assert_eq!((n.width, n.height), (64, 64));
    }

    #[test]
    fn tiff_and_bmp_are_converted_to_jpeg() {
        let img = image::DynamicImage::new_rgb8(50, 40);
        let bmp = encode(&img, image::ImageFormat::Bmp);
        let tiff = encode(&img, image::ImageFormat::Tiff);
        for raw in [bmp, tiff] {
            let n = normalize_for_device(&raw, DEFAULT_MAX_PX).unwrap();
            assert!(is_jpeg(&n.bytes));
            assert!(n.converted);
            assert_eq!((n.width, n.height), (50, 40));
        }
    }
}
