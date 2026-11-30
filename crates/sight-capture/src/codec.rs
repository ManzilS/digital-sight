use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::imageops::{self, FilterType};
use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageReader};
use sight_core::{RawFrame, RawFrameView};

use crate::CaptureError;

const MAX_ENCODED_INPUT_BYTES: usize = 64 * 1024 * 1024;
const MAX_FRAME_PIXELS: u64 = 108_000_000; // 108 megapixels raw sensor safety cap
const MAX_WORKING_DIMENSION: u32 = 2560;

/// Decode PNG, JPEG, or WebP bytes into an EXIF-oriented, bounded RGBA8 `RawFrame`.
pub fn decode_encoded_frame(bytes: &[u8], timestamp_ms: u64) -> Result<RawFrame, CaptureError> {
    if bytes.is_empty() {
        return Err(CaptureError::DecodeFailed(
            "encoded frame payload is empty".to_string(),
        ));
    }
    if bytes.len() > MAX_ENCODED_INPUT_BYTES {
        return Err(CaptureError::DecodeFailed(format!(
            "encoded frame exceeds {MAX_ENCODED_INPUT_BYTES}-byte limit"
        )));
    }

    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| CaptureError::DecodeFailed(format!("failed to sniff image format: {err}")))?;

    let (width, height) = reader
        .into_dimensions()
        .map_err(|err| CaptureError::DecodeFailed(format!("failed to read image dimensions: {err}")))?;

    validate_dimensions(width, height)?;

    let exif_orientation = parse_jpeg_exif_orientation(bytes);
    let dynamic = image::load_from_memory(bytes)
        .map_err(|err| CaptureError::DecodeFailed(format!("failed to decode image: {err}")))?;
    let oriented = apply_exif_orientation(dynamic, exif_orientation);

    let rgba = oriented.to_rgba8();
    let (oriented_w, oriented_h) = rgba.dimensions();
    validate_dimensions(oriented_w, oriented_h)?;

    let (target_w, target_h) =
        compute_downscaled_dimensions(oriented_w, oriented_h, MAX_WORKING_DIMENSION);
    let final_rgba = if (target_w, target_h) != (oriented_w, oriented_h) {
        imageops::resize(&rgba, target_w, target_h, FilterType::Triangle)
    } else {
        rgba
    };

    let (w, h) = final_rgba.dimensions();
    RawFrame::new(w, h, final_rgba.into_raw(), timestamp_ms).map_err(CaptureError::from)
}

/// Scan JPEG APP1 (`0xFFE1`) `Exif\0\0` headers for TIFF IFD0 Orientation (`0x0112`), returning `1..=8` (default `1`).
pub fn parse_jpeg_exif_orientation(bytes: &[u8]) -> u8 {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return 1;
    }

    let mut pos = 2usize;
    while pos + 4 <= bytes.len() {
        if bytes[pos] != 0xFF {
            break;
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }

        let marker = bytes[pos];
        pos += 1;

        // Standalone markers without a 2-byte length field
        if matches!(marker, 0xD8 | 0x01 | 0xD0..=0xD7) {
            continue;
        }
        // EOI or SOS (compressed entropy data follows SOS; metadata precedes it)
        if matches!(marker, 0xD9 | 0xDA) {
            break;
        }

        if pos + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 {
            break;
        }
        let Some(seg_end) = pos.checked_add(seg_len) else {
            break;
        };
        if seg_end > bytes.len() {
            break;
        }

        let payload = &bytes[pos + 2..seg_end];
        pos = seg_end;

        if marker != 0xE1 {
            continue;
        }
        if let Some(orientation) = payload
            .strip_prefix(b"Exif\0\0")
            .and_then(parse_tiff_orientation)
        {
            return orientation;
        }
    }

    1
}

fn parse_tiff_orientation(tiff: &[u8]) -> Option<u8> {
    if tiff.len() < 8 {
        return None;
    }

    let is_little_endian = match &tiff[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };

    let read_u16 = |offset: usize| -> Option<u16> {
        let end = offset.checked_add(2)?;
        let slice = tiff.get(offset..end)?;
        let arr = [slice[0], slice[1]];
        Some(if is_little_endian {
            u16::from_le_bytes(arr)
        } else {
            u16::from_be_bytes(arr)
        })
    };

    let read_u32 = |offset: usize| -> Option<u32> {
        let end = offset.checked_add(4)?;
        let slice = tiff.get(offset..end)?;
        let arr = [slice[0], slice[1], slice[2], slice[3]];
        Some(if is_little_endian {
            u32::from_le_bytes(arr)
        } else {
            u32::from_be_bytes(arr)
        })
    };

    if read_u16(2)? != 0x002A {
        return None;
    }

    let ifd0_offset = usize::try_from(read_u32(4)?).ok()?;
    let entry_count = usize::from(read_u16(ifd0_offset)?);
    let entries_start = ifd0_offset.checked_add(2)?;

    for idx in 0..entry_count {
        let entry_offset = entries_start.checked_add(idx.checked_mul(12)?)?;
        if entry_offset.checked_add(12)? > tiff.len() {
            break;
        }

        let tag = read_u16(entry_offset)?;
        if tag != 0x0112 {
            continue;
        }

        let field_type = read_u16(entry_offset + 2)?;
        let count = read_u32(entry_offset + 4)?;
        if count == 0 {
            return None;
        }

        // TIFF 6.0 stores inline SHORT (type 3) left-justified in bytes 8..10 for both II and MM.
        let value = match field_type {
            3 => u32::from(read_u16(entry_offset + 8)?),
            4 => read_u32(entry_offset + 8)?,
            _ => return None,
        };

        return (1..=8).contains(&value).then_some(value as u8);
    }

    None
}

fn apply_exif_orientation(img: DynamicImage, orientation: u8) -> DynamicImage {
    match orientation {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.fliph().rotate270(),
        6 => img.rotate90(),
        7 => img.fliph().rotate90(),
        8 => img.rotate270(),
        _ => img,
    }
}

fn compute_downscaled_dimensions(width: u32, height: u32, max_dim: u32) -> (u32, u32) {
    if width <= max_dim && height <= max_dim {
        return (width, height);
    }
    if width >= height {
        let target_w = max_dim;
        let target_h = (((height as u64) * (max_dim as u64) + (width as u64 / 2)) / (width as u64))
            .max(1) as u32;
        (target_w, target_h)
    } else {
        let target_h = max_dim;
        let target_w = (((width as u64) * (max_dim as u64) + (height as u64 / 2)) / (height as u64))
            .max(1) as u32;
        (target_w, target_h)
    }
}

/// Encode an RGBA8 `RawFrame` to JPEG bytes with quality clamped to `1..=100`.
pub fn encode_frame_jpeg(frame: &RawFrame, quality: u8) -> Result<Vec<u8>, CaptureError> {
    let view = RawFrameView::new(frame.width, frame.height, &frame.rgba)?;
    validate_dimensions(view.width, view.height)?;

    let pixel_count = (view.width as usize) * (view.height as usize);
    let mut rgb = Vec::with_capacity(pixel_count * 3);
    for px in view.rgba.as_chunks::<4>().0 {
        rgb.push(px[0]);
        rgb.push(px[1]);
        rgb.push(px[2]);
    }

    let mut out = Vec::new();
    let clamped_quality = quality.clamp(1, 100);
    let encoder = JpegEncoder::new_with_quality(&mut out, clamped_quality);
    encoder
        .write_image(&rgb, view.width, view.height, ExtendedColorType::Rgb8)
        .map_err(|err| CaptureError::EncodeFailed(format!("jpeg encoding failed: {err}")))?;

    Ok(out)
}

/// Encode an RGBA8 `RawFrame` to lossless PNG bytes.
pub fn encode_frame_png(frame: &RawFrame) -> Result<Vec<u8>, CaptureError> {
    let view = RawFrameView::new(frame.width, frame.height, &frame.rgba)?;
    validate_dimensions(view.width, view.height)?;

    let mut out = Vec::new();
    let encoder = PngEncoder::new(&mut out);
    encoder
        .write_image(view.rgba, view.width, view.height, ExtendedColorType::Rgba8)
        .map_err(|err| CaptureError::EncodeFailed(format!("png encoding failed: {err}")))?;

    Ok(out)
}

fn validate_dimensions(width: u32, height: u32) -> Result<(), CaptureError> {
    if width == 0 || height == 0 {
        return Err(CaptureError::DecodeFailed(
            "image dimensions must be positive".to_string(),
        ));
    }
    let pixels = (width as u64).saturating_mul(height as u64);
    if pixels > MAX_FRAME_PIXELS {
        return Err(CaptureError::DecodeFailed(format!(
            "image dimensions {width}x{height} exceed {MAX_FRAME_PIXELS}-pixel limit"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inject_exif_orientation(jpeg: &[u8], orientation: u8, little_endian: bool) -> Vec<u8> {
        assert!(jpeg.starts_with(&[0xFF, 0xD8]));

        let mut tiff = Vec::new();
        if little_endian {
            tiff.extend_from_slice(b"II");
            tiff.extend_from_slice(&0x002Au16.to_le_bytes());
            tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset
            tiff.extend_from_slice(&1u16.to_le_bytes()); // 1 IFD entry
            tiff.extend_from_slice(&0x0112u16.to_le_bytes()); // Orientation tag
            tiff.extend_from_slice(&3u16.to_le_bytes()); // SHORT
            tiff.extend_from_slice(&1u32.to_le_bytes()); // count = 1
            tiff.extend_from_slice(&u16::from(orientation).to_le_bytes());
            tiff.extend_from_slice(&0u16.to_le_bytes());
            tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0
        } else {
            tiff.extend_from_slice(b"MM");
            tiff.extend_from_slice(&0x002Au16.to_be_bytes());
            tiff.extend_from_slice(&8u32.to_be_bytes()); // IFD0 offset
            tiff.extend_from_slice(&1u16.to_be_bytes()); // 1 IFD entry
            tiff.extend_from_slice(&0x0112u16.to_be_bytes()); // Orientation tag
            tiff.extend_from_slice(&3u16.to_be_bytes()); // SHORT
            tiff.extend_from_slice(&1u32.to_be_bytes()); // count = 1
            tiff.extend_from_slice(&u16::from(orientation).to_be_bytes());
            tiff.extend_from_slice(&0u16.to_be_bytes());
            tiff.extend_from_slice(&0u32.to_be_bytes()); // next IFD = 0
        }

        let app1_payload_len = 6 + tiff.len();
        let seg_len = (2 + app1_payload_len) as u16;

        let mut out = Vec::with_capacity(jpeg.len() + 4 + app1_payload_len);
        out.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xE1]);
        out.extend_from_slice(&seg_len.to_be_bytes());
        out.extend_from_slice(b"Exif\0\0");
        out.extend_from_slice(&tiff);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    #[test]
    fn parses_exif_orientation_little_and_big_endian_and_rotates_frame() {
        // 40x20 landscape frame: left half red, right half blue
        let mut rgba = Vec::with_capacity(40 * 20 * 4);
        for _y in 0..20 {
            for x in 0..40 {
                if x < 20 {
                    rgba.extend_from_slice(&[240, 20, 20, 255]);
                } else {
                    rgba.extend_from_slice(&[20, 40, 240, 255]);
                }
            }
        }
        let frame = RawFrame::new(40, 20, rgba, 123).expect("valid raw frame");
        let base_jpeg = encode_frame_jpeg(&frame, 95).expect("encode jpeg");
        assert_eq!(parse_jpeg_exif_orientation(&base_jpeg), 1);

        let exif_le = inject_exif_orientation(&base_jpeg, 6, true);
        let exif_be = inject_exif_orientation(&base_jpeg, 6, false);
        assert_eq!(parse_jpeg_exif_orientation(&exif_le), 6);
        assert_eq!(parse_jpeg_exif_orientation(&exif_be), 6);

        // Orientation 6 (90° CW): 40x20 becomes 20x40; left half (red) becomes top half!
        let decoded_le = decode_encoded_frame(&exif_le, 777).expect("decode exif_le");
        assert_eq!((decoded_le.width, decoded_le.height), (20, 40));
        let top_px = decoded_le.as_view().rgba_at(10, 5);
        let bottom_px = decoded_le.as_view().rgba_at(10, 35);
        assert!(top_px[0] > 200 && top_px[2] < 60, "expected red at top: {top_px:?}");
        assert!(
            bottom_px[2] > 200 && bottom_px[0] < 60,
            "expected blue at bottom: {bottom_px:?}"
        );

        let decoded_be = decode_encoded_frame(&exif_be, 778).expect("decode exif_be");
        assert_eq!((decoded_be.width, decoded_be.height), (20, 40));
    }

    #[test]
    fn oversized_frames_auto_downscale_preserving_aspect_ratio_after_exif_rotation() {
        assert_eq!(compute_downscaled_dimensions(8160, 6120, 2560), (2560, 1920));
        assert_eq!(compute_downscaled_dimensions(6120, 8160, 2560), (1920, 2560));

        // 3200x2400 landscape JPEG with EXIF 6 -> rotated to 2400x3200 -> downscaled to 1920x2560
        let big = RawFrame::solid(3200, 2400, [30, 180, 90, 255], 500);
        let jpeg = encode_frame_jpeg(&big, 85).expect("encode 3200x2400 jpeg");
        let rotated_jpeg = inject_exif_orientation(&jpeg, 6, true);

        let decoded = decode_encoded_frame(&rotated_jpeg, 500).expect("decode & downscale");
        assert_eq!((decoded.width, decoded.height), (1920, 2560));
    }
}
