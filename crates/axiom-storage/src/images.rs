//! Checks and prepares uploaded pictures. Only a fixed allowlist of formats is accepted; everything
//! is decoded, which refuses crafted files. Photos are turned upright and made smaller, and
//! [`metadata`](crate::metadata) is removed.

use std::io::Cursor;
use std::sync::Arc;

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader};
use tokio::sync::Semaphore;

use crate::metadata;

#[derive(Debug, thiserror::Error)]
pub enum ImageError {
    #[error("file is not a supported image (allowed: JPEG, PNG, GIF, WebP, TIFF, BMP, ICO)")]
    Unsupported,
    #[error("image cannot be decoded: {0}")]
    Decode(String),
}

impl From<image::ImageError> for ImageError {
    fn from(e: image::ImageError) -> Self {
        Self::Decode(e.to_string())
    }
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

/// Pictures that are decoded at the same time: each may take the memory above.
static DECODING: Semaphore = Semaphore::const_new(2);

/// A picture as it is stored.
#[derive(Debug)]
pub struct Picture {
    pub data: Vec<u8>,
    pub extension: &'static str,
}

/// Checks a picture by its content (not the file name) and prepares it, with `compress` also
/// smaller. What is none comes back with the reason.
pub async fn prepare(data: Vec<u8>, compress: bool) -> Result<Picture, (ImageError, Vec<u8>)> {
    if guessed(&data).is_err() {
        return Err((ImageError::Unsupported, data));
    }
    let Ok(_place) = DECODING.acquire().await else {
        return Err((ImageError::Decode("the server is stopping".into()), data));
    };
    let data = Arc::new(data);
    let shared = data.clone();
    tokio::task::spawn_blocking(move || process(&shared, compress))
        .await
        .unwrap_or_else(|e| Err(ImageError::Decode(e.to_string())))
        .map_err(|e| (e, Arc::unwrap_or_clone(data)))
}

fn guessed(data: &[u8]) -> Result<ImageFormat, ImageError> {
    let format = image::guess_format(data).map_err(|_| ImageError::Unsupported)?;
    ALLOWED
        .contains(&format)
        .then_some(format)
        .ok_or(ImageError::Unsupported)
}

fn process(data: &[u8], compress: bool) -> Result<Picture, ImageError> {
    let format = guessed(data)?;
    let mut reader = ImageReader::with_format(Cursor::new(data), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DECODE_SIDE);
    limits.max_image_height = Some(MAX_DECODE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    // Animated GIFs would lose frames when they are written anew; only the header is checked.
    if format == ImageFormat::Gif {
        reader.into_dimensions()?;
        return Ok(Picture {
            data: data.to_vec(),
            extension: "gif",
        });
    }
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    // A profile of another kind of colours does not fit what the decoder gives.
    let profile = decoder.icc_profile().ok().flatten();
    let profile = profile.filter(|p| p.get(16..20) == Some(b"RGB "));
    let img = DynamicImage::from_decoder(decoder)?;

    let large = img.width() > MAX_DIMENSION || img.height() > MAX_DIMENSION;
    let smaller = compress && (format == ImageFormat::Jpeg || large);
    let turned = orientation != Orientation::NoTransforms;
    let as_it_is = metadata::strip(data, format, orientation.to_exif());
    let has_remark = format == ImageFormat::Jpeg;
    if let Some(kept) = &as_it_is
        && !smaller
        && (!turned || has_remark)
    {
        return Ok(Picture {
            data: kept.clone(),
            extension: extension(format),
        });
    }

    let mut img = img;
    img.apply_orientation(orientation);
    if compress && large {
        let filter = image::imageops::FilterType::Lanczos3;
        img = img.resize(MAX_DIMENSION, MAX_DIMENSION, filter);
    }
    let (written, extension) = write(img, format, profile)?;
    // Writing a JPEG anew costs quality, so it has to be worth it.
    let data = match as_it_is {
        Some(kept) if !turned && !large && written.len() > kept.len() / 10 * 9 => kept,
        Some(kept) if !turned && written.len() >= kept.len() => kept,
        _ => written,
    };
    Ok(Picture { data, extension })
}

fn extension(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Jpeg => "jpg",
        ImageFormat::WebP => "webp",
        ImageFormat::Gif => "gif",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Ico => "ico",
        _ => "png",
    }
}

/// The picture in its format. TIFF becomes PNG, which browsers can show, too.
fn write(
    img: DynamicImage,
    format: ImageFormat,
    profile: Option<Vec<u8>>,
) -> Result<(Vec<u8>, &'static str), ImageError> {
    use image::codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder};
    fn with<E: ImageEncoder>(
        mut encoder: E,
        img: &DynamicImage,
        profile: Option<Vec<u8>>,
    ) -> image::ImageResult<()> {
        if let Some(profile) = profile {
            // Without it the colours are only a little off.
            let _ = encoder.set_icc_profile(profile);
        }
        img.write_with_encoder(encoder)
    }
    let mut out = Vec::new();
    match format {
        ImageFormat::Jpeg => {
            let encoder = JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
            with(encoder, &img.into_rgb8().into(), profile)?;
        }
        ImageFormat::WebP => {
            let encoder = WebPEncoder::new_lossless(&mut out);
            with(encoder, &img.into_rgba8().into(), profile)?;
        }
        ImageFormat::Bmp | ImageFormat::Ico => {
            img.write_to(&mut Cursor::new(&mut out), format)?;
        }
        _ => {
            let img = match img {
                // PNG has no numbers with a point.
                DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_) => {
                    img.into_rgba16().into()
                }
                img => img,
            };
            with(PngEncoder::new(&mut out), &img, profile)?;
        }
    }
    Ok((out, extension(format)))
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
        let v = process(&png_bytes(4, 4), true).unwrap();
        assert_eq!(v.extension, "png");
        assert!(matches!(
            process(b"not an image", true),
            Err(ImageError::Unsupported)
        ));
        let mut svg = b"<svg xmlns='http://www.w3.org/2000/svg'></svg>".to_vec();
        svg.push(0);
        assert!(process(&svg, true).is_err());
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
        let v = process(out.get_ref(), true).unwrap();
        assert_eq!(v.extension, "jpg");
        assert!(image::load_from_memory(&v.data).is_ok());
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
        assert!(process(&png, false).is_err());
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
        assert!(process(out.get_ref(), false).is_ok());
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

    fn stored(data: &[u8], compress: bool) -> Vec<u8> {
        process(data, compress).unwrap().data
    }

    // ---- what photos tell ----

    const SECRET: &[u8] = b"52.2297N 21.0122E";

    fn encoded(img: image::DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    /// Its left half is red, the right one blue.
    fn photo(format: ImageFormat) -> Vec<u8> {
        let img = image::RgbImage::from_fn(40, 20, |x, _| {
            image::Rgb(if x < 20 { [250, 0, 0] } else { [0, 0, 250] })
        });
        encoded(img.into(), format)
    }

    /// EXIF that says how the camera was held, and where.
    fn exif(orientation: u8) -> Vec<u8> {
        let mut tiff = b"MM\x00\x2a\x00\x00\x00\x08\x00\x02".to_vec();
        tiff.extend(b"\x01\x0e\x00\x02\x00\x00\x00\x11\x00\x00\x00\x26");
        tiff.extend(b"\x01\x12\x00\x03\x00\x00\x00\x01\x00");
        tiff.extend([orientation, 0, 0, 0, 0, 0, 0]);
        tiff.extend(SECRET);
        tiff
    }

    fn jpeg_of_a_phone(orientation: u8) -> Vec<u8> {
        let plain = photo(ImageFormat::Jpeg);
        let segment = |marker: u8, content: &[u8]| {
            let length = (content.len() as u16 + 2).to_be_bytes();
            [&[0xff, marker][..], &length, content].concat()
        };
        let exif = [b"Exif\0\0", &exif(orientation)[..]].concat();
        let film = [b"film", SECRET].concat();
        let comment = segment(0xfe, SECRET);
        [
            &plain[..2],
            &segment(0xe1, &exif),
            &comment,
            &plain[2..],
            &film,
        ]
        .concat()
    }

    fn png_with(name: &[u8; 4], content: &[u8]) -> Vec<u8> {
        let plain = photo(ImageFormat::Png);
        let named = [name, content].concat();
        let length = (content.len() as u32).to_be_bytes();
        // After the header, which has 8 + 25 bytes.
        let chunk = [&length[..], &named, &crc32(&named).to_be_bytes()].concat();
        [&plain[..33], &chunk, &plain[33..]].concat()
    }

    fn webp_with_exif(orientation: u8) -> Vec<u8> {
        let plain = photo(ImageFormat::WebP);
        let exif = exif(orientation);
        let mut body = b"WEBPVP8X\x0a\x00\x00\x00\x08\x00\x00\x00\x27\x00\x00\x13\x00\x00".to_vec();
        body.extend(&plain[12..]);
        body.extend(b"EXIF");
        body.extend((exif.len() as u32).to_le_bytes());
        body.extend(&exif);
        body.resize(body.len() + exif.len() % 2, 0);
        [b"RIFF", &(body.len() as u32).to_le_bytes()[..], &body].concat()
    }

    fn tells(data: &[u8]) -> bool {
        data.windows(SECRET.len()).any(|w| w == SECRET)
    }

    /// As programs show it that know how the camera was held.
    fn shown(data: &[u8]) -> image::RgbImage {
        use image::ImageDecoder as _;
        let reader = ImageReader::new(Cursor::new(data)).with_guessed_format();
        let mut decoder = reader.unwrap().into_decoder().unwrap();
        let orientation = decoder.orientation().unwrap();
        let mut img = image::DynamicImage::from_decoder(decoder).unwrap();
        img.apply_orientation(orientation);
        img.to_rgb8()
    }

    #[test]
    fn photos_stand_as_they_were_taken() {
        for compress in [true, false] {
            for data in [
                jpeg_of_a_phone(6),
                webp_with_exif(6),
                png_with(b"eXIf", &exif(6)),
            ] {
                let kept = stored(&data, compress);
                let img = shown(&kept);
                assert_eq!(img.dimensions(), (20, 40), "compress: {compress}");
                assert!(img.get_pixel(10, 5)[0] > 200, "red is at the top");
                assert!(img.get_pixel(10, 35)[2] > 200, "blue is at the bottom");
            }
        }
        // What is made smaller or anew has no remark any more, so the pixels are turned.
        let small = stored(&jpeg_of_a_phone(6), true);
        assert_eq!(image::load_from_memory(&small).unwrap().width(), 20);
    }

    #[test]
    fn pictures_do_not_tell_where_they_were_taken() {
        for compress in [true, false] {
            for data in [
                jpeg_of_a_phone(1),
                jpeg_of_a_phone(6),
                png_with(b"eXIf", &exif(1)),
                png_with(b"tEXt", SECRET),
                webp_with_exif(1),
            ] {
                assert!(tells(&data));
                let kept = stored(&data, compress);
                assert!(!tells(&kept), "compress: {compress}");
                assert_eq!(shown(&kept).dimensions(), shown(&data).dimensions());
            }
        }
        // Nothing else changes when pictures are to stay as they are.
        for data in [
            png_with(b"tEXt", SECRET),
            webp_with_exif(1),
            jpeg_of_a_phone(1),
        ] {
            assert_eq!(shown(&stored(&data, false)), shown(&data));
        }
        let gamma = png_with(b"gAMA", &45_455u32.to_be_bytes());
        assert_eq!(stored(&gamma, true), gamma);
    }

    #[test]
    fn a_picture_that_was_made_small_is_not_made_worse() {
        let noise = image::RgbImage::from_fn(200, 200, |x, y| {
            let n = (x * 7919 + y * 104_729) % 251;
            image::Rgb([n as u8, (n * 3 % 256) as u8, (x + y) as u8])
        });
        let first = stored(&encoded(noise.into(), ImageFormat::Jpeg), true);
        assert_eq!(stored(&first, true), first);
    }

    #[test]
    fn colours_keep_their_profile() {
        use image::ImageEncoder as _;
        let mut profile = vec![0u8; 128];
        profile[16..20].copy_from_slice(b"RGB ");
        let mut wide = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut wide, 100);
        encoder.set_icc_profile(profile.clone()).unwrap();
        let img = image::RgbImage::from_fn(3200, 40, |x, y| image::Rgb([x as u8, y as u8, 7]));
        encoder.encode_image(&img).unwrap();
        for compress in [true, false] {
            let kept = stored(&wide, compress);
            let found = kept.windows(128).any(|w| w == profile);
            assert!(found, "compress: {compress}");
        }
    }
}
