use std::path::Path;

use sight_core::{BoundingBox, ElementRole, RawFrameView};

use crate::ort_backend::OrtSession;
use crate::Tier1Error;

pub const YOLO_INPUT_SIZE: usize = 640;

/// Detector input side. `SIGHT_YOLO_SIZE` (multiple of 32, 160..=1280) overrides the default
/// 640 for compute/accuracy sweeps; the ONNX graph must accept that size.
pub(crate) fn yolo_input_size() -> usize {
    static SIZE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *SIZE.get_or_init(|| {
        std::env::var("SIGHT_YOLO_SIZE")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&n| (160..=1280).contains(&n) && n % 32 == 0)
            .unwrap_or(YOLO_INPUT_SIZE)
    })
}
pub(crate) const SAHI_TRIGGER_DIM: f32 = 960.0;
pub(crate) const SAHI_TILE_W: f32 = 800.0;
pub(crate) const SAHI_TILE_H: f32 = 640.0;
pub(crate) const SAHI_OVERLAP: f32 = 0.20;

/// SAHI tile size. `SIGHT_YOLO_TILES=off` keeps only the full-ROI pass; `SIGHT_YOLO_TILES=WxH`
/// (e.g. `1280x960`) changes the tile size. Default 800x640.
fn sahi_tile_size() -> Option<(f32, f32)> {
    static TILES: std::sync::OnceLock<Option<(f32, f32)>> = std::sync::OnceLock::new();
    *TILES.get_or_init(|| match std::env::var("SIGHT_YOLO_TILES") {
        Ok(v) if matches!(v.trim(), "off" | "0" | "none") => None,
        Ok(v) => v
            .trim()
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))
            .filter(|&(w, h)| w >= 160.0 && h >= 160.0)
            .or(Some((SAHI_TILE_W, SAHI_TILE_H))),
        Err(_) => Some((SAHI_TILE_W, SAHI_TILE_H)),
    })
}

#[derive(Debug, Clone)]
pub(crate) struct RawDetection {
    pub bounds: BoundingBox,
    pub role: ElementRole,
    pub confidence: f32,
    pub single_class_model: bool,
}

pub(crate) struct OnnxUiDetector {
    session: OrtSession,
    confidence_threshold: f32,
    iou_threshold: f32,
    /// Input tensors kept between frames (two per call: current tile and the next one).
    buffers: std::sync::Mutex<Vec<Vec<f32>>>,
}

impl OnnxUiDetector {
    pub fn load(
        path: &Path,
        confidence_threshold: f32,
        iou_threshold: f32,
    ) -> Result<Self, Tier1Error> {
        let session = OrtSession::load(path, true)?;
        Ok(Self {
            session,
            confidence_threshold: confidence_threshold.clamp(0.01, 0.99),
            iou_threshold: iou_threshold.clamp(0.05, 0.95),
            buffers: std::sync::Mutex::new(Vec::new()),
        })
    }

    pub fn provider_name(&self) -> &'static str {
        self.session.provider_name()
    }

    /// Runs the detector once so its DirectML kernels are compiled before the first query.
    pub fn warm_up(&self) {
        let input = vec![0.0_f32; 3 * yolo_input_size() * yolo_input_size()];
        let _ = self
            .session
            .run_nchw([1, 3, yolo_input_size(), yolo_input_size()], &input);
    }

    pub fn detect_roi(
        &self,
        frame: RawFrameView<'_>,
        roi: BoundingBox,
    ) -> Result<Vec<RawDetection>, Tier1Error> {
        let Some(clamped) = roi.clamp_to_frame(frame.width, frame.height) else {
            return Ok(Vec::new());
        };

        // Always run a global pass on the ROI to capture wide controls (search bars, modals, cards).
        let mut tiles = vec![clamped];
        // When a dark modal scrim is active over the frame, focus SAHI high-res tiling only on
        // sub-tiles that intersect the bright foreground modal card (saving ~60-75% of SAHI FLOPs).
        let scrim_card = sight_core::detect_dark_scrim_card(frame);
        // SAHI high-res tiling for ultrawide / high-DPI ROIs (e.g. 2560x1080 -> 4x2 overlapping tiles)
        // so 16x16 favicons, bookmark items, sidebar icons, and taskbar buttons stay near native resolution.
        let sahi = sahi_tile_size()
            .filter(|_| clamped.width > SAHI_TRIGGER_DIM || clamped.height > SAHI_TRIGGER_DIM);
        if let Some((tile_w, tile_h)) = sahi {
            for sub in generate_sahi_tiles(clamped, tile_w, tile_h, SAHI_OVERLAP) {
                if let Some(card) = scrim_card {
                    if sub.intersection(&card).is_none() {
                        continue;
                    }
                }
                if tile_has_contrast(frame, sub) {
                    tiles.push(sub);
                }
            }
        }

        let combined = self.detect_tiles(frame, &tiles)?;
        if sahi.is_some() {
            return Ok(merge_sahi_detections(combined, self.iou_threshold));
        }
        Ok(combined)
    }
}

fn tile_has_contrast(frame: RawFrameView<'_>, tile: BoundingBox) -> bool {
    let x0 = (tile.x as u32).min(frame.width.saturating_sub(1));
    let y0 = (tile.y as u32).min(frame.height.saturating_sub(1));
    let x1 = (tile.right().ceil() as u32).clamp(x0 + 1, frame.width);
    let y1 = (tile.bottom().ceil() as u32).clamp(y0 + 1, frame.height);
    let mut min_l = 255i32;
    let mut max_l = 0i32;
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let p = frame.rgba_at(x, y);
            let l = (p[0] as i32 * 77 + p[1] as i32 * 150 + p[2] as i32 * 29) >> 8;
            min_l = min_l.min(l);
            max_l = max_l.max(l);
            if max_l - min_l >= 14 {
                return true;
            }
            x += 8;
        }
        y += 8;
    }
    max_l - min_l >= 14
}

impl OnnxUiDetector {
    /// merges overlapping results when there is more than one window. Used by incremental
    /// perception, which picks windows at the same scale as the full-frame tiles.
    pub fn detect_windows(
        &self,
        frame: RawFrameView<'_>,
        windows: &[BoundingBox],
    ) -> Result<Vec<RawDetection>, Tier1Error> {
        let tiles: Vec<BoundingBox> = windows
            .iter()
            .filter_map(|w| w.clamp_to_frame(frame.width, frame.height))
            .collect();
        if tiles.is_empty() {
            return Ok(Vec::new());
        }
        let combined = self.detect_tiles(frame, &tiles)?;
        if tiles.len() > 1 {
            return Ok(merge_sahi_detections(combined, self.iou_threshold));
        }
        Ok(combined)
    }

    /// Runs every tile in order, letterboxing tile k+1 on a helper thread while tile k is in
    /// the model, so the CPU preprocessing hides behind inference.
    fn detect_tiles(
        &self,
        frame: RawFrameView<'_>,
        tiles: &[BoundingBox],
    ) -> Result<Vec<RawDetection>, Tier1Error> {
        let mut pool = self
            .buffers
            .lock()
            .map(|mut p| std::mem::take(&mut *p))
            .unwrap_or_default();
        let mut cur = pool.pop().unwrap_or_default();
        let mut next = pool.pop().unwrap_or_default();

        let mut combined = Vec::new();
        let mut result = Ok(());
        let t_pre = std::time::Instant::now();
        let mut letterbox = letterbox_into(frame, tiles[0], &mut cur);
        crate::profile("det-pre", t_pre, "first tile");
        for i in 0..tiles.len() {
            let following = tiles.get(i + 1).copied();
            let (dets, next_letterbox) = std::thread::scope(|scope| {
                let next_buf = &mut next;
                let pre = following.map(|tile| {
                    scope.spawn(move || {
                        let t = std::time::Instant::now();
                        let lb = letterbox_into(frame, tile, next_buf);
                        crate::profile("det-pre", t, "overlapped");
                        lb
                    })
                });
                let dets = self.detect_prepared(frame, &cur, &letterbox);
                (dets, pre.map(|h| h.join()))
            });
            match dets {
                Ok(mut d) => {
                    if tiles.len() > 1 || tiles[i].width < frame.width as f32 {
                        for det in &mut d {
                            mend_seam_cut(frame, &tiles[i], &mut det.bounds);
                        }
                    }
                    combined.append(&mut d);
                }
                Err(err) => {
                    result = Err(err);
                    break;
                }
            }
            match next_letterbox {
                Some(Ok(lb)) => {
                    letterbox = lb;
                    std::mem::swap(&mut cur, &mut next);
                }
                Some(Err(_)) => {
                    result = Err(Tier1Error::Inference(
                        "letterbox thread panicked".to_string(),
                    ));
                    break;
                }
                None => {}
            }
        }

        if let Ok(mut p) = self.buffers.lock() {
            p.push(cur);
            p.push(next);
        }
        result.map(|()| combined)
    }

    fn detect_prepared(
        &self,
        frame: RawFrameView<'_>,
        input_data: &[f32],
        letterbox: &LetterboxTransform,
    ) -> Result<Vec<RawDetection>, Tier1Error> {
        let t_run = std::time::Instant::now();
        let (shape, data) = self
            .session
            .run_nchw([1, 3, yolo_input_size(), yolo_input_size()], input_data)?;
        crate::profile("det-run", t_run, "");
        if data.is_empty() {
            return Ok(Vec::new());
        }

        let t_dec = std::time::Instant::now();
        let out = decode_yolov8_output(
            &data,
            &shape,
            letterbox,
            frame.width,
            frame.height,
            self.confidence_threshold,
            self.iou_threshold,
        );
        crate::profile("det-decode", t_dec, format_args!("dets={}", out.len()));
        Ok(out)
    }
}

pub(crate) fn generate_sahi_tiles(
    roi: BoundingBox,
    tile_w: f32,
    tile_h: f32,
    overlap: f32,
) -> Vec<BoundingBox> {
    let tw = tile_w.min(roi.width);
    let th = tile_h.min(roi.height);
    let xs = compute_tile_starts(roi.x, roi.width, tw, overlap);
    let ys = compute_tile_starts(roi.y, roi.height, th, overlap);

    let mut tiles = Vec::with_capacity(xs.len() * ys.len());
    for &y in &ys {
        for &x in &xs {
            if let Ok(b) = BoundingBox::new(x, y, tw, th) {
                tiles.push(b);
            }
        }
    }
    tiles
}

fn compute_tile_starts(origin: f32, total: f32, tile: f32, overlap: f32) -> Vec<f32> {
    if total <= tile + 1.0 {
        return vec![origin];
    }
    let stride = (tile * (1.0 - overlap.clamp(0.05, 0.50))).max(64.0);
    let mut starts = Vec::new();
    let mut pos = 0.0_f32;
    while pos + tile < total {
        starts.push(origin + pos.round());
        pos += stride;
    }
    let last = origin + (total - tile).max(0.0).round();
    if starts
        .last()
        .map(|&prev| (last - prev).abs() >= 16.0)
        .unwrap_or(true)
    {
        starts.push(last);
    }
    starts
}

/// A wide field that runs past the side of its tile is seen up to that side only: the search field
/// of gov.uk, 580 px wide, began at x 377 in a window of 1180 (the last tile starts at 380), so its
/// caption and its text were not inside it. Follows the upper and lower edge of such a box beyond
/// the seam, for as long as the columns look the same there.
fn mend_seam_cut(frame: RawFrameView<'_>, tile: &BoundingBox, b: &mut BoundingBox) {
    const NEAR: f32 = 5.0;
    const RIM: i32 = 6;
    let (fw, fh) = (frame.width as i32, frame.height as i32);
    if b.width < 90.0 || !(20.0..=72.0).contains(&b.height) {
        return;
    }
    let (top, bottom) = (b.y.round() as i32, b.bottom().round() as i32);
    if top - RIM < 0 || bottom + RIM >= fh {
        return;
    }
    let rim = |x: i32| -> Vec<i32> {
        (top - RIM..top + RIM)
            .chain(bottom - RIM..bottom + RIM)
            .map(|y| {
                let [r, g, b, _] = frame.rgba_at(x as u32, y as u32);
                (299 * r as i32 + 587 * g as i32 + 114 * b as i32) / 1000
            })
            .collect()
    };
    let follow = |from: i32, step: i32| -> Option<i32> {
        let model = rim(from);
        let half = model.len() / 2;
        // Both edges must be there to be followed.
        let has_edge = |v: &[i32]| {
            v.iter().max().copied().unwrap_or(0) - v.iter().min().copied().unwrap_or(0) >= 14
        };
        if !has_edge(&model[..half]) || !has_edge(&model[half..]) {
            return None;
        }
        let same = |x: i32| {
            let off: i32 = rim(x).iter().zip(&model).map(|(a, b)| (a - b).abs()).sum();
            off <= 5 * model.len() as i32
        };
        let (mut x, mut last, mut missed) = (from, from, 0);
        while missed < 3 {
            x += step;
            if x < 2 || x > fw - 3 {
                return None; // runs to the window's edge: a bar of the page, not a field
            }
            if same(x) {
                last = x;
                missed = 0;
            } else {
                missed += 1;
            }
        }
        Some(last)
    };
    if tile.x > 1.0 && (b.x - tile.x).abs() <= NEAR {
        if let Some(left) = follow(tile.x as i32 + 8, -1) {
            let left = left as f32 - 1.0;
            if b.x - left >= 12.0 {
                b.width += b.x - left;
                b.x = left;
            }
        }
    }
    if tile.right() < frame.width as f32 - 1.0 && (b.right() - tile.right()).abs() <= NEAR {
        if let Some(right) = follow(tile.right() as i32 - 8, 1) {
            let right = right as f32 + 2.0;
            if right - b.right() >= 12.0 {
                b.width = right - b.x;
            }
        }
    }
}

/// Merges detections from global + overlapping SAHI tiles:
/// - Suppresses overlapping boxes with `IoU > iou_threshold` (class-aware on multi-class models,
///   class-agnostic on single-class OmniParser models).
/// - Suppresses partial seam-clipped fragments (`>= 0.78` contained inside a slightly larger box
///   with `outer_area <= inner_area * 2.2`), WITHOUT suppressing genuine small icons inside large search bars!
pub(crate) fn merge_sahi_detections(
    mut detections: Vec<RawDetection>,
    iou_threshold: f32,
) -> Vec<RawDetection> {
    detections.sort_by(|a, b| {
        b.confidence
            .total_cmp(&a.confidence)
            .then_with(|| b.bounds.area().total_cmp(&a.bounds.area()))
    });

    let mut kept: Vec<RawDetection> = Vec::with_capacity(detections.len());
    for mut cand in detections {
        let mut drop_cand = false;
        let mut i = 0usize;
        while i < kept.len() {
            let existing = &kept[i];
            let same_group = cand.single_class_model
                || existing.single_class_model
                || existing.role == cand.role;
            if same_group {
                if existing.bounds.iou(&cand.bounds) > iou_threshold {
                    drop_cand = true;
                    break;
                }
                let e_area = existing.bounds.area();
                let c_area = cand.bounds.area();
                // Suppress sub-icon fragments >= 80% inside a larger Icon (e.g. inner glyph inside VS Code icon),
                // WITHOUT suppressing genuine small icons inside wide TextBox search bars!
                if existing.role == ElementRole::Icon
                    && cand.role == ElementRole::Icon
                    && e_area >= c_area * 2.0
                    && box_containment(&cand.bounds, &existing.bounds) >= 0.80
                {
                    drop_cand = true;
                    break;
                }
                if cand.role == ElementRole::Icon
                    && existing.role == ElementRole::Icon
                    && c_area >= e_area * 2.0
                    && box_containment(&existing.bounds, &cand.bounds) >= 0.80
                {
                    cand.confidence = cand.confidence.max(existing.confidence);
                    kept.remove(i);
                    continue;
                }

                // Candidate is a seam-clipped fragment of existing fuller box.
                if e_area >= c_area
                    && e_area <= c_area * 2.2
                    && box_containment(&cand.bounds, &existing.bounds) >= 0.78
                {
                    drop_cand = true;
                    break;
                }
                // Candidate is the fuller unclipped box wrapping an earlier seam-clipped fragment.
                if c_area > e_area
                    && c_area <= e_area * 2.2
                    && box_containment(&existing.bounds, &cand.bounds) >= 0.78
                {
                    cand.confidence = cand.confidence.max(existing.confidence);
                    kept.remove(i);
                    continue;
                }
            }
            i += 1;
        }
        if !drop_cand {
            kept.push(cand);
        }
    }
    kept
}

fn box_containment(inner: &BoundingBox, outer: &BoundingBox) -> f32 {
    let area = inner.area();
    if area <= 0.0 {
        return 0.0;
    }
    inner
        .intersection(outer)
        .map(|inter| (inter.area() / area).clamp(0.0, 1.0))
        .unwrap_or(0.0)
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct LetterboxTransform {
    pub roi_x: f32,
    pub roi_y: f32,
    pub scale: f32,
    pub pad_x: f32,
    pub pad_y: f32,
}

/// Bilinear letterbox of `roi` into a `[3, 640, 640]` RGB tensor in `tensor` (reused across
/// calls). The per-column source offsets and weights are computed once per tile and rows are
/// read as slices, with the same float arithmetic as the per-pixel version, so the output is
/// bit-identical to it.
pub(crate) fn letterbox_into(
    frame: RawFrameView<'_>,
    roi: BoundingBox,
    tensor: &mut Vec<f32>,
) -> LetterboxTransform {
    let dst = yolo_input_size() as f32;
    let scale = (dst / roi.width).min(dst / roi.height);
    let resized_w = (roi.width * scale).round().clamp(1.0, dst);
    let resized_h = (roi.height * scale).round().clamp(1.0, dst);
    let pad_x = (dst - resized_w) * 0.5;
    let pad_y = (dst - resized_h) * 0.5;

    let plane = yolo_input_size() * yolo_input_size();
    let fill = 114.0_f32 / 255.0_f32;
    tensor.clear();
    tensor.resize(3 * plane, fill);

    let x_start = pad_x.floor() as usize;
    let y_start = pad_y.floor() as usize;
    let x_end = (pad_x + resized_w).ceil().min(dst) as usize;
    let y_end = (pad_y + resized_h).ceil().min(dst) as usize;

    let max_fx = (frame.width - 1) as f32;
    let max_fy = (frame.height - 1) as f32;
    let row_bytes = frame.width as usize * 4;

    // (byte offset of x0, byte offset of x1, wx) per output column.
    let cols: Vec<(usize, usize, f32)> = (x_start..x_end)
        .map(|dx| {
            let sx = (roi.x + ((dx as f32) + 0.5 - pad_x) / scale).clamp(0.0, max_fx);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(frame.width - 1);
            (x0 as usize * 4, x1 as usize * 4, sx - (x0 as f32))
        })
        .collect();

    let (r_plane, rest) = tensor.split_at_mut(plane);
    let (g_plane, b_plane) = rest.split_at_mut(plane);

    for dy in y_start..y_end {
        let sy = (roi.y + ((dy as f32) + 0.5 - pad_y) / scale).clamp(0.0, max_fy);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(frame.height - 1);
        let wy = sy - (y0 as f32);

        let row0 = &frame.rgba[y0 as usize * row_bytes..][..row_bytes];
        let row1 = &frame.rgba[y1 as usize * row_bytes..][..row_bytes];
        let base = dy * yolo_input_size();
        let r_row = &mut r_plane[base + x_start..base + x_end];
        let g_row = &mut g_plane[base + x_start..base + x_end];
        let b_row = &mut b_plane[base + x_start..base + x_end];

        for (i, &(o0, o1, wx)) in cols.iter().enumerate() {
            let c00 = &row0[o0..o0 + 3];
            let c10 = &row0[o1..o1 + 3];
            let c01 = &row1[o0..o0 + 3];
            let c11 = &row1[o1..o1 + 3];

            let w00 = (1.0 - wx) * (1.0 - wy);
            let w10 = wx * (1.0 - wy);
            let w01 = (1.0 - wx) * wy;
            let w11 = wx * wy;

            let mix = |c: usize| {
                ((c00[c] as f32) * w00
                    + (c10[c] as f32) * w10
                    + (c01[c] as f32) * w01
                    + (c11[c] as f32) * w11)
                    / 255.0
            };
            r_row[i] = mix(0);
            g_row[i] = mix(1);
            b_row[i] = mix(2);
        }
    }

    LetterboxTransform {
        roi_x: roi.x,
        roi_y: roi.y,
        scale,
        pad_x,
        pad_y,
    }
}

#[cfg(test)]
fn letterbox_preprocess_reference(
    frame: RawFrameView<'_>,
    roi: BoundingBox,
) -> (Vec<f32>, LetterboxTransform) {
    let dst = yolo_input_size() as f32;
    let scale = (dst / roi.width).min(dst / roi.height);
    let resized_w = (roi.width * scale).round().clamp(1.0, dst);
    let resized_h = (roi.height * scale).round().clamp(1.0, dst);
    let pad_x = (dst - resized_w) * 0.5;
    let pad_y = (dst - resized_h) * 0.5;

    let plane = yolo_input_size() * yolo_input_size();
    let fill = 114.0_f32 / 255.0_f32;
    let mut tensor = vec![fill; 3 * plane];

    let x_start = pad_x.floor() as usize;
    let y_start = pad_y.floor() as usize;
    let x_end = (pad_x + resized_w).ceil().min(dst) as usize;
    let y_end = (pad_y + resized_h).ceil().min(dst) as usize;

    let max_fx = (frame.width - 1) as f32;
    let max_fy = (frame.height - 1) as f32;

    for dy in y_start..y_end {
        let sy = (roi.y + ((dy as f32) + 0.5 - pad_y) / scale).clamp(0.0, max_fy);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(frame.height - 1);
        let wy = sy - (y0 as f32);

        for dx in x_start..x_end {
            let sx = (roi.x + ((dx as f32) + 0.5 - pad_x) / scale).clamp(0.0, max_fx);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(frame.width - 1);
            let wx = sx - (x0 as f32);

            let c00 = frame.rgba_at(x0, y0);
            let c10 = frame.rgba_at(x1, y0);
            let c01 = frame.rgba_at(x0, y1);
            let c11 = frame.rgba_at(x1, y1);

            let w00 = (1.0 - wx) * (1.0 - wy);
            let w10 = wx * (1.0 - wy);
            let w01 = (1.0 - wx) * wy;
            let w11 = wx * wy;

            let r = ((c00[0] as f32) * w00
                + (c10[0] as f32) * w10
                + (c01[0] as f32) * w01
                + (c11[0] as f32) * w11)
                / 255.0;
            let g = ((c00[1] as f32) * w00
                + (c10[1] as f32) * w10
                + (c01[1] as f32) * w01
                + (c11[1] as f32) * w11)
                / 255.0;
            let b = ((c00[2] as f32) * w00
                + (c10[2] as f32) * w10
                + (c01[2] as f32) * w01
                + (c11[2] as f32) * w11)
                / 255.0;

            let idx = dy * yolo_input_size() + dx;
            tensor[idx] = r;
            tensor[plane + idx] = g;
            tensor[2 * plane + idx] = b;
        }
    }

    let transform = LetterboxTransform {
        roi_x: roi.x,
        roi_y: roi.y,
        scale,
        pad_x,
        pad_y,
    };
    (tensor, transform)
}

/// Decodes YOLOv8/YOLO11 `[1, 4+C, N]` (e.g. OmniParser `[1, 5, 8400]` or multi-class `[1, 12, 8400]`)
/// or `[1, N, 4+C]` outputs into frame-space detections with NMS.
pub(crate) fn decode_yolov8_output(
    data: &[f32],
    shape: &[usize],
    letterbox: &LetterboxTransform,
    frame_width: u32,
    frame_height: u32,
    confidence_threshold: f32,
    iou_threshold: f32,
) -> Vec<RawDetection> {
    if shape.len() != 3 || shape[0] != 1 {
        return Vec::new();
    }
    let d1 = shape[1];
    let d2 = shape[2];
    if d1 < 5 && d2 < 5 {
        return Vec::new();
    }

    // Standard YOLOv8/YOLO11 exports [1, 4+C, N] (channels-first, e.g. [1, 5, 8400]).
    // Only interpret as [1, N, 4+C] when d1 is large (> 128 proposals) and d2 is a small channel count.
    let channels_first = !(d1 > 128 && (5..=128).contains(&d2));
    let (channels, num_preds) = if channels_first { (d1, d2) } else { (d2, d1) };
    if channels < 5 || data.len() < channels * num_preds {
        return Vec::new();
    }
    let num_classes = channels - 4;
    let single_class_model = num_classes == 1;

    let read = |c: usize, i: usize| -> f32 {
        if channels_first {
            data[c * num_preds + i]
        } else {
            data[i * channels + c]
        }
    };

    let mut candidates = Vec::new();
    for i in 0..num_preds {
        let mut best_cls = 0usize;
        let mut best_score = 0.0_f32;
        for c in 0..num_classes {
            let s = read(4 + c, i);
            if s > best_score {
                best_score = s;
                best_cls = c;
            }
        }
        if !best_score.is_finite() || best_score < confidence_threshold {
            continue;
        }

        let cx = read(0, i);
        let cy = read(1, i);
        let w = read(2, i);
        let h = read(3, i);
        if !cx.is_finite()
            || !cy.is_finite()
            || !w.is_finite()
            || !h.is_finite()
            || w <= 0.0
            || h <= 0.0
        {
            continue;
        }

        let x = letterbox.roi_x + (cx - w * 0.5 - letterbox.pad_x) / letterbox.scale;
        let y = letterbox.roi_y + (cy - h * 0.5 - letterbox.pad_y) / letterbox.scale;
        let fw = w / letterbox.scale;
        let fh = h / letterbox.scale;
        if fw < 10.0 || fh < 10.0 {
            continue;
        }

        if let Ok(raw_box) = BoundingBox::new(x, y, fw, fh) {
            if let Some(clamped) = raw_box.clamp_to_frame(frame_width, frame_height) {
                let role = if single_class_model {
                    classify_single_class_geometry(clamped.width, clamped.height)
                } else {
                    map_class_to_role(best_cls)
                };
                candidates.push(RawDetection {
                    bounds: clamped,
                    role,
                    confidence: best_score.clamp(0.0, 1.0),
                    single_class_model,
                });
            }
        }
    }

    class_aware_nms(candidates, iou_threshold)
}

fn classify_single_class_geometry(width: f32, height: f32) -> ElementRole {
    let aspect = width / height.max(1.0);
    if width >= 340.0 && height >= 160.0 {
        ElementRole::Container
    } else if (0.62..=1.58).contains(&aspect) && width <= 120.0 && height <= 120.0 {
        ElementRole::Icon
    } else if aspect >= 4.2 && height <= 64.0 && width >= 180.0 {
        ElementRole::TextBox
    } else {
        ElementRole::Button
    }
}

fn map_class_to_role(class_idx: usize) -> ElementRole {
    match class_idx {
        0 => ElementRole::Button,
        1 => ElementRole::Icon,
        2 => ElementRole::TextBox,
        3 => ElementRole::Toggle,
        4 => ElementRole::Dropdown,
        5 => ElementRole::Slider,
        6 => ElementRole::TextLabel,
        7 => ElementRole::Container,
        // Added for the typed RT-DETR detector (eye/tools/distill/colab_rtdetr.ipynb), which
        // exports these after the original eight so older multi-class models keep their meaning.
        8 => ElementRole::Checkbox,
        9 => ElementRole::Radio,
        _ => ElementRole::Unknown,
    }
}

pub(crate) fn class_aware_nms(
    mut detections: Vec<RawDetection>,
    iou_threshold: f32,
) -> Vec<RawDetection> {
    detections.sort_by(|a, b| {
        b.confidence
            .total_cmp(&a.confidence)
            .then_with(|| b.bounds.area().total_cmp(&a.bounds.area()))
    });
    let mut kept: Vec<RawDetection> = Vec::new();
    for mut det in detections {
        let mut drop_det = false;
        let mut i = 0usize;
        while i < kept.len() {
            let k = &kept[i];
            let same_cls = k.single_class_model || det.single_class_model || k.role == det.role;
            if same_cls && k.bounds.iou(&det.bounds) > iou_threshold {
                drop_det = true;
                break;
            }
            if k.role == ElementRole::Icon
                && det.role == ElementRole::Icon
                && k.bounds.area() >= det.bounds.area() * 2.0
                && box_containment(&det.bounds, &k.bounds) >= 0.80
            {
                drop_det = true;
                break;
            }
            if det.role == ElementRole::Icon
                && k.role == ElementRole::Icon
                && det.bounds.area() >= k.bounds.area() * 2.0
                && box_containment(&k.bounds, &det.bounds) >= 0.80
            {
                det.confidence = det.confidence.max(k.confidence);
                kept.remove(i);
                continue;
            }
            i += 1;
        }
        if !drop_det {
            kept.push(det);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yolov8_channels_first_transpose_and_class_aware_nms() {
        let num_preds = 3usize;
        let channels = 6usize;
        let mut data = vec![0.0_f32; channels * num_preds];
        let mut set = |c: usize, i: usize, v: f32| {
            data[c * num_preds + i] = v;
        };

        set(0, 0, 320.0);
        set(1, 0, 320.0);
        set(2, 0, 100.0);
        set(3, 0, 40.0);
        set(4, 0, 0.91);
        set(5, 0, 0.05);

        set(0, 1, 322.0);
        set(1, 1, 320.0);
        set(2, 1, 100.0);
        set(3, 1, 40.0);
        set(4, 1, 0.72);
        set(5, 1, 0.04);

        set(0, 2, 320.0);
        set(1, 2, 320.0);
        set(2, 2, 96.0);
        set(3, 2, 40.0);
        set(4, 2, 0.10);
        set(5, 2, 0.80);

        let letterbox = LetterboxTransform {
            roi_x: 0.0,
            roi_y: 0.0,
            scale: 1.0,
            pad_x: 0.0,
            pad_y: 0.0,
        };

        let dets = decode_yolov8_output(&data, &[1, 6, 3], &letterbox, 640, 640, 0.25, 0.45);
        assert_eq!(dets.len(), 2);
        assert_eq!(dets[0].role, ElementRole::Button);
        assert!((dets[0].confidence - 0.91).abs() < 1e-5);
        assert_eq!(dets[1].role, ElementRole::Icon);
        assert!((dets[1].confidence - 0.80).abs() < 1e-5);
    }

    #[test]
    fn detr_export_channels_last_reads_checkbox_and_radio() {
        // The typed RT-DETR export: [1, 300, 4 + 10], channels last; 298 empty queries.
        let (n, ch) = (300usize, 14usize);
        let mut data = vec![0.0_f32; n * ch];
        let row = |i: usize, b: [f32; 4], cls: usize, s: f32, d: &mut Vec<f32>| {
            d[i * ch..i * ch + 4].copy_from_slice(&b);
            d[i * ch + 4 + cls] = s;
        };
        row(0, [100.0, 100.0, 20.0, 20.0], 8, 0.9, &mut data);
        row(1, [300.0, 100.0, 20.0, 20.0], 9, 0.8, &mut data);
        let lb = LetterboxTransform {
            roi_x: 0.0,
            roi_y: 0.0,
            scale: 1.0,
            pad_x: 0.0,
            pad_y: 0.0,
        };
        let mut dets = decode_yolov8_output(&data, &[1, n, ch], &lb, 640, 640, 0.25, 0.45);
        dets.sort_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x));
        assert_eq!(dets.len(), 2);
        assert_eq!(dets[0].role, ElementRole::Checkbox);
        assert_eq!(dets[1].role, ElementRole::Radio);
    }

    #[test]
    fn table_letterbox_matches_per_pixel_reference_bit_for_bit() {
        let (w, h) = (1173u32, 517u32);
        let rgba: Vec<u8> = (0..(w * h * 4) as usize)
            .map(|i| ((i * 2654435761usize) >> 7) as u8)
            .collect();
        let frame = RawFrameView::new(w, h, &rgba).unwrap();
        let rois = [
            BoundingBox::new(0.0, 0.0, w as f32, h as f32).unwrap(),
            BoundingBox::new(373.0, 0.0, 800.0, 517.0).unwrap(),
            BoundingBox::new(10.5, 20.25, 300.0, 480.0).unwrap(),
            BoundingBox::new(1100.0, 500.0, 73.0, 17.0).unwrap(),
        ];
        let mut buf = vec![1.0_f32; 7];
        for roi in rois {
            let (expected, t_ref) = letterbox_preprocess_reference(frame, roi);
            let t = letterbox_into(frame, roi, &mut buf);
            assert_eq!(t.scale.to_bits(), t_ref.scale.to_bits());
            assert_eq!(buf.len(), expected.len());
            assert!(buf
                .iter()
                .zip(&expected)
                .all(|(a, b)| a.to_bits() == b.to_bits()));
        }
    }

    #[test]
    fn sahi_tiling_covers_ultrawide_and_preserves_nested_searchbar_icons() {
        let screen = BoundingBox::new(0.0, 0.0, 2560.0, 1080.0).unwrap();
        let tiles = generate_sahi_tiles(screen, SAHI_TILE_W, SAHI_TILE_H, SAHI_OVERLAP);
        assert_eq!(tiles.len(), 8);
        assert!((tiles.last().unwrap().right() - 2560.0).abs() < 1e-3);
        assert!((tiles.last().unwrap().bottom() - 1080.0).abs() < 1e-3);

        // Seam-clipped partial icon (20x32) inside full icon (32x32) is merged,
        // while a small mic icon (20x24) inside a wide search bar (680x46) is preserved!
        let search_bar = RawDetection {
            bounds: BoundingBox::new(940.0, 350.0, 680.0, 46.0).unwrap(),
            role: ElementRole::TextBox,
            confidence: 0.92,
            single_class_model: true,
        };
        let mic_icon = RawDetection {
            bounds: BoundingBox::new(1530.0, 361.0, 20.0, 24.0).unwrap(),
            role: ElementRole::Icon,
            confidence: 0.86,
            single_class_model: true,
        };
        let full_favicon = RawDetection {
            bounds: BoundingBox::new(630.0, 44.0, 24.0, 24.0).unwrap(),
            role: ElementRole::Icon,
            confidence: 0.89,
            single_class_model: true,
        };
        let clipped_favicon = RawDetection {
            bounds: BoundingBox::new(630.0, 44.0, 14.0, 24.0).unwrap(),
            role: ElementRole::Icon,
            confidence: 0.61,
            single_class_model: true,
        };

        let merged = merge_sahi_detections(
            vec![search_bar, mic_icon, clipped_favicon, full_favicon],
            0.45,
        );
        assert_eq!(merged.len(), 3);
    }

    #[test]
    fn a_field_cut_by_the_side_of_its_tile_is_whole_again() {
        let mut frame = sight_core::RawFrame::solid(1180, 200, [29, 112, 184, 255], 1);
        for y in 60..110 {
            for x in 110..690 {
                let off = (y * 1180 + x) * 4;
                frame.rgba[off..off + 3].copy_from_slice(&[255, 255, 255]);
            }
        }
        let tile = BoundingBox::new(380.0, 0.0, 800.0, 200.0).unwrap();
        let mut cut = BoundingBox::new(377.0, 59.0, 313.0, 52.0).unwrap();
        mend_seam_cut(frame.as_view(), &tile, &mut cut);
        assert!((cut.x - 109.0).abs() <= 2.0 && (cut.right() - 690.0).abs() <= 2.0);
        // one that only begins near the seam keeps its place
        let tile = BoundingBox::new(108.0, 0.0, 800.0, 200.0).unwrap();
        let mut whole = BoundingBox::new(110.0, 59.0, 580.0, 52.0).unwrap();
        mend_seam_cut(frame.as_view(), &tile, &mut whole);
        assert_eq!(whole.x, 110.0);
    }
}
