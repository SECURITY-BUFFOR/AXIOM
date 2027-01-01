//! Takes everything out of picture files that is not needed to show them: where and when a photo
//! was taken, serial number and owner of the camera, comments, embedded previews. The pixels stay
//! as they are.

use image::ImageFormat;

/// The file without them, or `None` when its parts cannot be told apart.
pub fn strip(data: &[u8], format: ImageFormat, orientation: u8) -> Option<Vec<u8>> {
    match format {
        ImageFormat::Jpeg => jpeg(data, orientation),
        ImageFormat::Png => png(data),
        ImageFormat::WebP => webp(data),
        // Nothing of this kind is in there.
        ImageFormat::Gif | ImageFormat::Bmp | ImageFormat::Ico => Some(data.to_vec()),
        _ => None,
    }
}

/// Keeps what decoders need: JFIF, colour profiles and the marker of Adobe. How the camera was held
/// is written anew, because the pixels depend on it.
fn jpeg(data: &[u8], orientation: u8) -> Option<Vec<u8>> {
    const START_OF_SCAN: u8 = 0xda;
    const END: u8 = 0xd9;
    let mut out = data.get(..2)?.to_vec();
    if orientation > 1 {
        out.extend(upright(orientation));
    }
    let mut at = 2;
    loop {
        let &[0xff, marker] = data.get(at..at + 2)? else {
            return None;
        };
        match marker {
            0xff => {
                at += 1;
                continue;
            }
            // Cameras put more pictures and films behind the end.
            END => {
                out.extend([0xff, END]);
                return Some(out);
            }
            _ => {}
        }
        let length = data.get(at + 2..at + 4)?;
        let length = usize::from(u16::from_be_bytes(length.try_into().ok()?));
        let segment = data.get(at..at + 2 + length)?;
        let content = segment.get(4..)?;
        let needed = match marker {
            0xe0 | 0xee => true,
            0xe2 => content.starts_with(b"ICC_PROFILE\0"),
            0xe1..=0xef | 0xfe => false,
            _ => true,
        };
        if needed {
            out.extend(segment);
        }
        at += segment.len();
        if marker == START_OF_SCAN {
            let scan = data.get(at..)?;
            // Within a scan 0xff is followed by 0 or the number of a restart.
            let is_marker = |w: &[u8]| w[0] == 0xff && !matches!(w[1], 0 | 0xd0..=0xd7);
            let Some(length) = scan.windows(2).position(is_marker) else {
                // Cut off; decoders show what there is.
                out.extend(scan);
                return Some(out);
            };
            out.extend(&scan[..length]);
            at += length;
        }
    }
}

/// A segment that says nothing but how to turn the picture.
fn upright(orientation: u8) -> Vec<u8> {
    let mut exif = b"\xff\xe1\x00\x22Exif\0\0MM\x00\x2a\x00\x00\x00\x08\x00\x01".to_vec();
    exif.extend(b"\x01\x12\x00\x03\x00\x00\x00\x01\x00");
    exif.extend([orientation, 0, 0, 0, 0, 0, 0]);
    exif
}

fn png(data: &[u8]) -> Option<Vec<u8>> {
    const KEPT: &[&[u8]] = &[
        b"tRNS", b"cHRM", b"gAMA", b"iCCP", b"sBIT", b"sRGB", b"cICP", b"mDCV", b"cLLI", b"bKGD",
        b"pHYs", b"sPLT", b"hIST", b"acTL", b"fcTL", b"fdAT",
    ];
    let mut out = data.get(..8)?.to_vec();
    let mut at = 8;
    loop {
        let length = u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?);
        let chunk = data.get(at..at.checked_add(12)?.checked_add(length as usize)?)?;
        let name = &chunk[4..8];
        if name[0].is_ascii_uppercase() || KEPT.contains(&name) {
            out.extend(chunk);
        }
        if name == b"IEND" {
            return Some(out);
        }
        at += chunk.len();
    }
}

fn webp(data: &[u8]) -> Option<Vec<u8>> {
    const KEPT: &[&[u8]] = &[
        b"VP8 ", b"VP8L", b"VP8X", b"ALPH", b"ANIM", b"ANMF", b"ICCP",
    ];
    /// In the first byte of VP8X: there is EXIF, there is XMP.
    const FLAGS: u8 = 0x08 | 0x04;
    let mut out = data.get(..12)?.to_vec();
    let end = u32::from_le_bytes(data[4..8].try_into().ok()?) as usize + 8;
    let mut at = 12;
    while at < end.min(data.len()) {
        let length = u32::from_le_bytes(data.get(at + 4..at + 8)?.try_into().ok()?) as usize;
        // Chunks have an even length; some programs forget the last byte.
        let whole = at.checked_add(8)?.checked_add(length)?;
        let chunk = data.get(at..whole)?;
        if KEPT.contains(&&chunk[..4]) {
            let begin = out.len();
            out.extend(chunk);
            if chunk.starts_with(b"VP8X") {
                *out.get_mut(begin + 8)? &= !FLAGS;
            }
            if length % 2 == 1 {
                out.push(0);
            }
        }
        at = whole + length % 2;
    }
    let size = u32::try_from(out.len() - 8).ok()?;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    Some(out)
}
