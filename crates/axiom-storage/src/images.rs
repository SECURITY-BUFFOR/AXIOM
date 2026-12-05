//! Image validation and compression for uploads. Only a fixed allowlist of formats is accepted;
//! everything is decoded (which rejects crafted files) and large JPEGs are re-encoded.

use std::io::Cursor;

use image::{ImageFormat, ImageReader};

#[derive(Debug, thiserror::Error)]
pub enum ImageError {
    #[error("file is not a supported image (allowed: JPEG, PNG, GIF, WebP, TIFF, BMP, ICO)")]
    Unsupported,
    #[error("image cannot be decoded: {0}")]
    Decode(String),
}

pub const ALLOWED: &[ImageFormat] = &[
    ImageFormat::Jpeg,
    ImageFormat::Png,
    ImageFormat::Gif,
    ImageFormat::WebP,
    ImageFormat::Tiff,
    ImageFormat::Bmp,
    ImageFormat::Ico,
];

const MAX_DIMENSION: u32 = 3000;
/// Largest image accepted at all (each side), e.g. a tall full-page screenshot.
const MAX_DECODE_SIDE: u32 = 32_000;
/// Memory the decoder may use for one image (the image crate's own default); a small file that
/// claims huge dimensions (a decompression bomb) is rejected before it is decoded. Enough for a
/// 3800 x 32000 RGBA screenshot.
const MAX_DECODE_BYTES: u64 = 512 * 1024 * 1024;
const JPEG_QUALITY: u8 = 85;

pub struct ValidatedImage {
    /// Re-encoded content, or `None` when the original bytes are kept.
    pub bytes: Option<Vec<u8>>,
    pub format: ImageFormat,
    pub extension: &'static str,
}

/// Detect the format from content (not the file name), decode to validate, optionally compress.
pub fn validate_and_process(data: &[u8], compress: bool) -> Result<ValidatedImage, ImageError> {
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| ImageError::Decode(e.to_string()))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DECODE_SIDE);
    limits.max_image_height = Some(MAX_DECODE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let format = reader.format().ok_or(ImageError::Unsupported)?;
    if !ALLOWED.contains(&format) {
        return Err(ImageError::Unsupported);
    }
    // Animated GIFs would lose frames on re-encode; validate the header only.
    if format == ImageFormat::Gif {
        reader
            .into_dimensions()
            .map_err(|e| ImageError::Decode(e.to_string()))?;
        return Ok(ValidatedImage {
            bytes: None,
            format,
            extension: "gif",
        });
    }
    let img = reader
        .decode()
        .map_err(|e| ImageError::Decode(e.to_string()))?;
    let extension = match format {
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Png => "png",
        ImageFormat::WebP => "webp",
        ImageFormat::Tiff => "tiff",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Ico => "ico",
        _ => "img",
    };
    let needs_resize = img.width() > MAX_DIMENSION || img.height() > MAX_DIMENSION;
    if compress && (format == ImageFormat::Jpeg || needs_resize) {
        let img = if needs_resize {
            img.resize(
                MAX_DIMENSION,
                MAX_DIMENSION,
                image::imageops::FilterType::Lanczos3,
            )
        } else {
            img
        };
        let mut out = Cursor::new(Vec::new());
        if format == ImageFormat::Jpeg {
            let mut enc =
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
            enc.encode_image(&img.to_rgb8())
                .map_err(|e| ImageError::Decode(e.to_string()))?;
            return Ok(ValidatedImage {
                bytes: Some(out.into_inner()),
                format,
                extension,
            });
        }
        img.write_to(&mut out, format)
            .map_err(|e| ImageError::Decode(e.to_string()))?;
        if out.get_ref().len() < data.len() {
            return Ok(ValidatedImage {
                bytes: Some(out.into_inner()),
                format,
                extension,
            });
        }
    }
    Ok(ValidatedImage {
        bytes: None,
        format,
        extension,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_bytes(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 20, 30, 255]));
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn accepts_png_rejects_garbage() {
        let v = validate_and_process(&png_bytes(4, 4), true).unwrap();
        assert_eq!(v.extension, "png");
        assert!(matches!(
            validate_and_process(b"not an image", true),
            Err(ImageError::Unsupported)
        ));
        let mut svg = b"<svg xmlns='http://www.w3.org/2000/svg'></svg>".to_vec();
        svg.push(0);
        assert!(validate_and_process(&svg, true).is_err());
    }

    #[test]
    fn jpeg_is_recompressed() {
        let img = image::RgbImage::from_fn(64, 64, |x, y| {
            image::Rgb([(x * 4) as u8, (y * 4) as u8, 128])
        });
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut out, ImageFormat::Jpeg)
            .unwrap();
        let v = validate_and_process(out.get_ref(), true).unwrap();
        assert_eq!(v.extension, "jpg");
        assert!(image::load_from_memory(&v.bytes.unwrap()).is_ok());
    }

    #[test]
    fn rejects_decompression_bombs() {
        // A valid PNG header announcing 60000 x 60000 pixels (14 GB decoded) with almost no data.
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&60_000u32.to_be_bytes());
        ihdr.extend_from_slice(&60_000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        png.extend_from_slice(&(ihdr.len() as u32).to_be_bytes());
        let mut chunk = b"IHDR".to_vec();
        chunk.extend_from_slice(&ihdr);
        png.extend_from_slice(&chunk);
        png.extend_from_slice(&crc32(&chunk).to_be_bytes());
        png.extend_from_slice(&[0, 0, 0, 0]);
        png.extend_from_slice(b"IEND");
        png.extend_from_slice(&crc32(b"IEND").to_be_bytes());
        let started = std::time::Instant::now();
        assert!(validate_and_process(&png, false).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn accepts_tall_screenshots() {
        // 2880 x 32000 RGBA decodes to 352 MiB: a retina full-page capture must still work.
        let img = image::RgbaImage::new(2880, 32_000);
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        assert!(validate_and_process(out.get_ref(), false).is_ok());
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
}
