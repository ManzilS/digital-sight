use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};
use sight_core::{BoundingBox, RawFrame, RawFrameView};

use crate::Tier2Error;

/// Maximum number of candidate boxes annotated with Set-of-Marks badges per VLM request.
pub const MAX_SOM_MARKS: usize = 16;

const CROP_PADDING_PX: u32 = 32;
const MAX_RENDER_DIM: u32 = 1280;

/// High-contrast RGB colors for Set-of-Marks outlines and badge fills.
const MARK_PALETTE: [[u8; 3]; 8] = [
    [0, 230, 255],   // cyan
    [255, 64, 180],  // magenta
    [255, 220, 0],   // yellow
    [70, 240, 80],   // lime
    [255, 130, 20],  // orange
    [130, 170, 255], // sky blue
    [255, 85, 85],   // coral red
    [200, 110, 255], // violet
];

/// Crisp 3x5 bitmap font glyphs for digits '0'..='9' and brackets '[' ']'.
/// Each row is 3 bits (MSB on the left: bit 2, bit 1, bit 0).
const DIGIT_GLYPHS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111], // 0
    [0b010, 0b110, 0b010, 0b010, 0b111], // 1
    [0b111, 0b001, 0b111, 0b100, 0b111], // 2
    [0b111, 0b001, 0b111, 0b001, 0b111], // 3
    [0b101, 0b101, 0b111, 0b001, 0b001], // 4
    [0b111, 0b100, 0b111, 0b001, 0b111], // 5
    [0b111, 0b100, 0b111, 0b101, 0b111], // 6
    [0b111, 0b001, 0b010, 0b010, 0b010], // 7
    [0b111, 0b101, 0b111, 0b101, 0b111], // 8
    [0b111, 0b101, 0b111, 0b001, 0b111], // 9
];

const LBRACKET_GLYPH: [u8; 5] = [0b110, 0b100, 0b100, 0b100, 0b110];
const RBRACKET_GLYPH: [u8; 5] = [0b011, 0b001, 0b001, 0b001, 0b011];

/// A single Set-of-Marks candidate mapped between full-frame and rendered-crop coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct MarkedCandidate {
    /// 1-based mark number drawn on the image (`1..=16`).
    pub mark_id: usize,
    /// Original candidate bounds clamped to the full input frame.
    pub frame_bounds: BoundingBox,
    /// Candidate bounds in the rendered crop image pixel space.
    pub crop_bounds: BoundingBox,
}

/// Rendered Set-of-Marks context crop ready for VLM submission.
#[derive(Debug, Clone)]
pub struct SomImage {
    /// Region of the full input frame covered by this crop.
    pub crop_rect: BoundingBox,
    /// Width of the rendered PNG image in pixels.
    pub image_width: u32,
    /// Height of the rendered PNG image in pixels.
    pub image_height: u32,
    /// Annotated RGBA buffer (`image_width * image_height * 4`).
    pub rgba: Vec<u8>,
    /// Encoded PNG bytes of the annotated crop.
    pub png_bytes: Vec<u8>,
    /// Base64 data URL (`data:image/png;base64,...`).
    pub data_url: String,
    /// Annotated candidate marks (`1..=16`), empty if no valid candidates were provided.
    pub marks: Vec<MarkedCandidate>,
}

/// Computes a padded context crop covering up to `MAX_SOM_MARKS` candidates (or the full frame
/// when `candidates` is empty), draws high-contrast outlines and numbered `[1]..[N]` badges,
/// and encodes the crop as PNG + Base64 data URL.
pub fn render_som(frame: &RawFrame, candidates: &[BoundingBox]) -> Result<SomImage, Tier2Error> {
    let view = RawFrameView::new(frame.width, frame.height, &frame.rgba)
        .map_err(|e| Tier2Error::InvalidInput(e.to_string()))?;

    let clamped: Vec<BoundingBox> = candidates
        .iter()
        .filter_map(|b| b.clamp_to_frame(view.width, view.height))
        .take(MAX_SOM_MARKS)
        .collect();

    let (crop_x, crop_y, crop_w, crop_h) = compute_crop_region(view.width, view.height, &clamped);
    let crop_rect = BoundingBox::new(crop_x as f32, crop_y as f32, crop_w as f32, crop_h as f32)
        .map_err(|e| Tier2Error::InvalidInput(e.to_string()))?;

    let (render_w, render_h) = compute_render_dimensions(crop_w, crop_h);
    let mut rgba =
        extract_and_resize_crop(&view, crop_x, crop_y, crop_w, crop_h, render_w, render_h);

    let scale_x = (render_w as f32) / (crop_w as f32);
    let scale_y = (render_h as f32) / (crop_h as f32);

    let mut marks = Vec::with_capacity(clamped.len());
    for (idx, &frame_bounds) in clamped.iter().enumerate() {
        let mark_id = idx + 1;
        let rel_x = (frame_bounds.x - crop_rect.x) * scale_x;
        let rel_y = (frame_bounds.y - crop_rect.y) * scale_y;
        let rel_w = (frame_bounds.width * scale_x).max(1.0);
        let rel_h = (frame_bounds.height * scale_y).max(1.0);

        let crop_bounds = BoundingBox::new(rel_x, rel_y, rel_w, rel_h)
            .ok()
            .and_then(|b| b.clamp_to_frame(render_w, render_h))
            .unwrap_or(BoundingBox {
                x: 0.0,
                y: 0.0,
                width: render_w as f32,
                height: render_h as f32,
            });

        let color = MARK_PALETTE[idx % MARK_PALETTE.len()];
        draw_outlined_box(&mut rgba, render_w, render_h, crop_bounds, color);
        draw_mark_badge(&mut rgba, render_w, render_h, crop_bounds, mark_id, color);

        marks.push(MarkedCandidate {
            mark_id,
            frame_bounds,
            crop_bounds,
        });
    }

    let png_bytes = encode_png(&rgba, render_w, render_h)?;
    let data_url = format!(
        "data:image/png;base64,{}",
        BASE64_STANDARD.encode(&png_bytes)
    );

    Ok(SomImage {
        crop_rect,
        image_width: render_w,
        image_height: render_h,
        rgba,
        png_bytes,
        data_url,
        marks,
    })
}

/// Projects normalized `[0.0, 1.0]` crop coordinates back into full-frame pixel coordinates.
pub fn uncrop_normalized_box(
    crop_rect: BoundingBox,
    norm_x: f32,
    norm_y: f32,
    norm_w: f32,
    norm_h: f32,
    frame_width: u32,
    frame_height: u32,
) -> Option<BoundingBox> {
    if !crop_rect.is_valid()
        || !norm_x.is_finite()
        || !norm_y.is_finite()
        || !norm_w.is_finite()
        || !norm_h.is_finite()
    {
        return None;
    }
    if norm_x < 0.0 || norm_y < 0.0 || norm_x >= 1.0 || norm_y >= 1.0 {
        return None;
    }
    if norm_w <= 0.0 || norm_h <= 0.0 || norm_w > 1.02 || norm_h > 1.02 {
        return None;
    }
    if norm_x + norm_w > 1.02 || norm_y + norm_h > 1.02 {
        return None;
    }

    let clamped_w = norm_w.min(1.0 - norm_x);
    let clamped_h = norm_h.min(1.0 - norm_y);
    let x = crop_rect.x + norm_x * crop_rect.width;
    let y = crop_rect.y + norm_y * crop_rect.height;
    let width = clamped_w * crop_rect.width;
    let height = clamped_h * crop_rect.height;

    BoundingBox::new(x, y, width, height)
        .ok()?
        .clamp_to_frame(frame_width, frame_height)
}

fn compute_crop_region(
    frame_width: u32,
    frame_height: u32,
    candidates: &[BoundingBox],
) -> (u32, u32, u32, u32) {
    if candidates.is_empty() {
        return (0, 0, frame_width, frame_height);
    }

    let mut union = candidates[0];
    for candidate in &candidates[1..] {
        union = union.union(candidate);
    }

    let left = (union.x.floor().max(0.0) as u32).saturating_sub(CROP_PADDING_PX);
    let top = (union.y.floor().max(0.0) as u32).saturating_sub(CROP_PADDING_PX);
    let right = (union.right().ceil().max(1.0) as u32)
        .saturating_add(CROP_PADDING_PX)
        .min(frame_width);
    let bottom = (union.bottom().ceil().max(1.0) as u32)
        .saturating_add(CROP_PADDING_PX)
        .min(frame_height);

    let width = right.saturating_sub(left).max(1);
    let height = bottom.saturating_sub(top).max(1);
    (left, top, width, height)
}

fn compute_render_dimensions(crop_w: u32, crop_h: u32) -> (u32, u32) {
    let longest = crop_w.max(crop_h);
    if longest <= MAX_RENDER_DIM {
        return (crop_w, crop_h);
    }
    let scale = (MAX_RENDER_DIM as f32) / (longest as f32);
    let render_w = ((crop_w as f32) * scale).round().max(1.0) as u32;
    let render_h = ((crop_h as f32) * scale).round().max(1.0) as u32;
    (render_w, render_h)
}

fn extract_and_resize_crop(
    view: &RawFrameView<'_>,
    crop_x: u32,
    crop_y: u32,
    crop_w: u32,
    crop_h: u32,
    render_w: u32,
    render_h: u32,
) -> Vec<u8> {
    let mut out = vec![0u8; (render_w as usize) * (render_h as usize) * 4];
    if render_w == crop_w && render_h == crop_h {
        for row in 0..crop_h {
            let src_start =
                (((crop_y + row) as usize) * (view.width as usize) + (crop_x as usize)) * 4;
            let src_end = src_start + (crop_w as usize) * 4;
            let dst_start = (row as usize) * (crop_w as usize) * 4;
            let dst_end = dst_start + (crop_w as usize) * 4;
            out[dst_start..dst_end].copy_from_slice(&view.rgba[src_start..src_end]);
        }
        return out;
    }

    for dy in 0..render_h {
        let sy = crop_y + ((dy as u64 * crop_h as u64) / render_h as u64) as u32;
        let sy = sy.min(view.height - 1);
        for dx in 0..render_w {
            let sx = crop_x + ((dx as u64 * crop_w as u64) / render_w as u64) as u32;
            let sx = sx.min(view.width - 1);
            let px = view.rgba_at(sx, sy);
            let dst = ((dy as usize) * (render_w as usize) + (dx as usize)) * 4;
            out[dst..dst + 4].copy_from_slice(&px);
        }
    }
    out
}

fn draw_outlined_box(rgba: &mut [u8], img_w: u32, img_h: u32, bounds: BoundingBox, color: [u8; 3]) {
    let x0 = (bounds.x.floor().max(0.0) as i32).min(img_w as i32 - 1);
    let y0 = (bounds.y.floor().max(0.0) as i32).min(img_h as i32 - 1);
    let x1 = ((bounds.right().ceil() as i32) - 1).clamp(x0, img_w as i32 - 1);
    let y1 = ((bounds.bottom().ceil() as i32) - 1).clamp(y0, img_h as i32 - 1);

    // 1px dark outer halo for visibility against bright backgrounds.
    draw_rect_border(
        rgba,
        img_w,
        img_h,
        [x0 - 1, y0 - 1, x1 + 1, y1 + 1],
        [10, 10, 14],
    );
    // 2px colored inner border.
    draw_rect_border(rgba, img_w, img_h, [x0, y0, x1, y1], color);
    if x1 - x0 >= 3 && y1 - y0 >= 3 {
        draw_rect_border(rgba, img_w, img_h, [x0 + 1, y0 + 1, x1 - 1, y1 - 1], color);
    }
}

fn draw_rect_border(rgba: &mut [u8], img_w: u32, img_h: u32, rect: [i32; 4], color: [u8; 3]) {
    let [x0, y0, x1, y1] = rect;
    for x in x0..=x1 {
        put_pixel(rgba, img_w, img_h, x, y0, color);
        put_pixel(rgba, img_w, img_h, x, y1, color);
    }
    for y in y0..=y1 {
        put_pixel(rgba, img_w, img_h, x0, y, color);
        put_pixel(rgba, img_w, img_h, x1, y, color);
    }
}

fn draw_mark_badge(
    rgba: &mut [u8],
    img_w: u32,
    img_h: u32,
    bounds: BoundingBox,
    mark_id: usize,
    fill_color: [u8; 3],
) {
    let label = format!("[{mark_id}]");
    let scale = 2i32;
    let glyph_w = 3 * scale;
    let glyph_h = 5 * scale;
    let spacing = scale;
    let pad_x = 3i32;
    let pad_y = 2i32;

    let chars: Vec<char> = label.chars().collect();
    let text_w = (chars.len() as i32) * glyph_w + ((chars.len() as i32) - 1).max(0) * spacing;
    let badge_w = text_w + pad_x * 2;
    let badge_h = glyph_h + pad_y * 2;

    let preferred_x = bounds.x.floor() as i32;
    let preferred_y = (bounds.y.floor() as i32) - badge_h;
    let max_x = (img_w as i32 - badge_w).max(0);
    let max_y = (img_h as i32 - badge_h).max(0);
    let bx = preferred_x.clamp(0, max_x);
    let by = if preferred_y >= 0 {
        preferred_y.clamp(0, max_y)
    } else {
        (bounds.y.floor() as i32).clamp(0, max_y)
    };

    // High-contrast badge pill: dark 1px border + colored fill + high-contrast text.
    let luma = 0.299 * (fill_color[0] as f32)
        + 0.587 * (fill_color[1] as f32)
        + 0.114 * (fill_color[2] as f32);
    let text_color = if luma >= 140.0 {
        [10, 10, 14]
    } else {
        [255, 255, 255]
    };

    for y in by..(by + badge_h) {
        for x in bx..(bx + badge_w) {
            let on_edge = x == bx || y == by || x == bx + badge_w - 1 || y == by + badge_h - 1;
            let color = if on_edge { [10, 10, 14] } else { fill_color };
            put_pixel(rgba, img_w, img_h, x, y, color);
        }
    }

    let mut cursor_x = bx + pad_x;
    let cursor_y = by + pad_y;
    for ch in chars {
        if let Some(glyph) = glyph_for_char(ch) {
            draw_glyph(
                rgba,
                img_w,
                img_h,
                [cursor_x, cursor_y, scale],
                glyph,
                text_color,
            );
        }
        cursor_x += glyph_w + spacing;
    }
}

fn glyph_for_char(ch: char) -> Option<[u8; 5]> {
    match ch {
        '0'..='9' => Some(DIGIT_GLYPHS[(ch as usize) - ('0' as usize)]),
        '[' => Some(LBRACKET_GLYPH),
        ']' => Some(RBRACKET_GLYPH),
        _ => None,
    }
}

fn draw_glyph(
    rgba: &mut [u8],
    img_w: u32,
    img_h: u32,
    origin_and_scale: [i32; 3],
    glyph: [u8; 5],
    color: [u8; 3],
) {
    let [ox, oy, scale] = origin_and_scale;
    for (row_idx, &row_bits) in glyph.iter().enumerate() {
        for col_idx in 0..3 {
            if (row_bits & (1 << (2 - col_idx))) != 0 {
                for sy in 0..scale {
                    for sx in 0..scale {
                        put_pixel(
                            rgba,
                            img_w,
                            img_h,
                            ox + col_idx * scale + sx,
                            oy + (row_idx as i32) * scale + sy,
                            color,
                        );
                    }
                }
            }
        }
    }
}

#[inline]
fn put_pixel(rgba: &mut [u8], img_w: u32, img_h: u32, x: i32, y: i32, color: [u8; 3]) {
    if x < 0 || y < 0 || x >= img_w as i32 || y >= img_h as i32 {
        return;
    }
    let idx = ((y as usize) * (img_w as usize) + (x as usize)) * 4;
    rgba[idx] = color[0];
    rgba[idx + 1] = color[1];
    rgba[idx + 2] = color[2];
    rgba[idx + 3] = 255;
}

fn encode_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, Tier2Error> {
    let mut png_bytes = Vec::new();
    let encoder = PngEncoder::new(&mut png_bytes);
    encoder
        .write_image(rgba, width, height, ExtendedColorType::Rgba8)
        .map_err(|e| Tier2Error::ImageEncode(e.to_string()))?;
    Ok(png_bytes)
}
