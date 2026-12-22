//! Incremental Tier 1: rerun the models only where the frame changed.
//!
//! A [`crate::Tier1Scene`] keeps the raw model outputs (UI detections and recognized text
//! lines) of the frame they were computed on. For a new frame:
//!
//! 1. An exact pixel diff against the scene's frame finds the dirty 16x16 tiles, grouped
//!    into dirty boxes `D`.
//! 2. Each dirty box is padded and grown to cover every cached detection or text line it
//!    touches (repeatedly, so a word or control is never cut in half), giving the regions
//!    `R` that get re-read. Very large cached boxes (page panels) don't grow `R`.
//! 3. The text detector runs on `R` at the same 1:1 scale as on a full frame; the UI
//!    detector runs on windows around `R` at the same scale as the full-frame tiles.
//! 4. Cached outputs that touch `D` are dropped (those that don't are kept); new outputs that
//!    touch `D` are added. Everything is then fused again over the whole frame, so labels,
//!    captions and roles of elements crossing the boundary are re-derived, and the caller
//!    recomputes groups and regions when it publishes.

use sight_core::{BoundingBox, RawFrame};

use crate::detector::{RawDetection, SAHI_TILE_H, SAHI_TILE_W, SAHI_TRIGGER_DIM};
use crate::ocr::TextSpan;

/// Side of the tiles the exact diff works on.
pub(crate) const DIFF_TILE: u32 = 16;
/// A pixel changed when one of its channels moved by more than this.
pub(crate) const DIFF_THRESHOLD: u8 = 8;
/// Context added around each dirty box before growing it.
const REGION_PAD: f32 = 16.0;
/// Cached boxes larger than this share of the frame never grow a region.
const MAX_GROW_BOX_FRACTION: f32 = 0.10;
/// After a scroll, share of a cached control that must have changed for it to be re-detected whole.
pub(crate) const MIN_SCROLLED_CONTROL_SHARE: f32 = 0.10;
/// The text detector upscales crops whose longer side is under 96 px; keep regions above it.
const MIN_REGION_SIDE: f32 = 128.0;

/// Dirty boxes (tile-aligned, merged when they touch) between two frames of the same size,
/// and the share of the frame's tiles that changed. `None` if the sizes differ.
pub(crate) fn changed_regions(prev: &RawFrame, cur: &RawFrame) -> Option<(Vec<BoundingBox>, f32)> {
    if prev.width != cur.width || prev.height != cur.height || prev.rgba.len() != cur.rgba.len() {
        return None;
    }
    let (w, h) = (cur.width, cur.height);
    let tiles_x = w.div_ceil(DIFF_TILE) as usize;
    let tiles_y = h.div_ceil(DIFF_TILE) as usize;
    let mut dirty = vec![false; tiles_x * tiles_y];
    let row_bytes = w as usize * 4;
    for ty in 0..tiles_y {
        let y0 = ty as u32 * DIFF_TILE;
        let y1 = (y0 + DIFF_TILE).min(h);
        for y in y0..y1 {
            let row = y as usize * row_bytes;
            let a_row = &prev.rgba[row..row + row_bytes];
            let b_row = &cur.rgba[row..row + row_bytes];
            if a_row == b_row {
                continue;
            }
            for tx in 0..tiles_x {
                let idx = ty * tiles_x + tx;
                if dirty[idx] {
                    continue;
                }
                let x0 = tx * DIFF_TILE as usize * 4;
                let x1 = ((tx + 1) * DIFF_TILE as usize * 4).min(row_bytes);
                let (a, b) = (&a_row[x0..x1], &b_row[x0..x1]);
                if a != b
                    && a.iter()
                        .zip(b)
                        .any(|(&p, &q)| p.abs_diff(q) > DIFF_THRESHOLD)
                {
                    dirty[idx] = true;
                }
            }
        }
    }
    let count = dirty.iter().filter(|&&d| d).count();
    let fraction = count as f32 / dirty.len().max(1) as f32;

    // 8-connected components of dirty tiles, as pixel boxes.
    let mut seen = vec![false; dirty.len()];
    let mut boxes = Vec::new();
    let mut stack = Vec::new();
    for start in 0..dirty.len() {
        if !dirty[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (usize::MAX, usize::MAX, 0, 0);
        while let Some(i) = stack.pop() {
            let (cx, cy) = (i % tiles_x, i / tiles_x);
            min_x = min_x.min(cx);
            max_x = max_x.max(cx);
            min_y = min_y.min(cy);
            max_y = max_y.max(cy);
            for ny in cy.saturating_sub(1)..=(cy + 1).min(tiles_y - 1) {
                for nx in cx.saturating_sub(1)..=(cx + 1).min(tiles_x - 1) {
                    let n = ny * tiles_x + nx;
                    if dirty[n] && !seen[n] {
                        seen[n] = true;
                        stack.push(n);
                    }
                }
            }
        }
        let x = (min_x as u32 * DIFF_TILE) as f32;
        let y = (min_y as u32 * DIFF_TILE) as f32;
        let r = (((max_x + 1) as u32) * DIFF_TILE).min(w) as f32;
        let b = (((max_y + 1) as u32) * DIFF_TILE).min(h) as f32;
        if let Ok(bb) = BoundingBox::new(x, y, r - x, b - y) {
            boxes.push(bb);
        }
    }
    Some((merge_touching(boxes, 0.0), fraction))
}

fn touches(a: &BoundingBox, b: &BoundingBox, gap: f32) -> bool {
    a.x <= b.right() + gap
        && b.x <= a.right() + gap
        && a.y <= b.bottom() + gap
        && b.y <= a.bottom() + gap
}

/// Strictly overlapping (positive area).
pub(crate) fn overlaps(a: &BoundingBox, b: &BoundingBox) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

/// Unions boxes that overlap or are within `gap` px of each other, until none do.
fn merge_touching(mut boxes: Vec<BoundingBox>, gap: f32) -> Vec<BoundingBox> {
    loop {
        let mut merged_any = false;
        let mut out: Vec<BoundingBox> = Vec::with_capacity(boxes.len());
        for b in boxes {
            if let Some(existing) = out.iter_mut().find(|e| touches(e, &b, gap)) {
                *existing = existing.union(&b);
                merged_any = true;
            } else {
                out.push(b);
            }
        }
        boxes = out;
        if !merged_any {
            return boxes;
        }
    }
}

fn pad_box(b: &BoundingBox, pad: f32, w: u32, h: u32) -> BoundingBox {
    let x = (b.x - pad).max(0.0);
    let y = (b.y - pad).max(0.0);
    let r = (b.right() + pad).min(w as f32);
    let bt = (b.bottom() + pad).min(h as f32);
    BoundingBox::new(x, y, (r - x).max(1.0), (bt - y).max(1.0)).unwrap_or(*b)
}

/// Grows a box to at least `min_side` on each axis (centered, kept inside the frame).
fn at_least(b: &BoundingBox, min_w: f32, min_h: f32, w: u32, h: u32) -> BoundingBox {
    let (fw, fh) = (w as f32, h as f32);
    let nw = b.width.max(min_w).min(fw);
    let nh = b.height.max(min_h).min(fh);
    let (cx, cy) = b.center();
    let x = (cx - nw / 2.0).clamp(0.0, fw - nw);
    let y = (cy - nh / 2.0).clamp(0.0, fh - nh);
    BoundingBox::new(x, y, nw, nh).unwrap_or(*b)
}

/// The regions to re-read: dirty boxes padded and grown over every cached text line they
/// touch (so no word is cut), and over every cached control that is at least
/// `min_control_share` (given after a scroll) of changed area. A control only grazed by the change (a list row whose
/// end the scrollbar thumb crosses) keeps its cached detection instead of pulling its whole
/// extent into the re-read.
pub(crate) fn plan_regions(
    dirty: &[BoundingBox],
    cached_lines: &[BoundingBox],
    cached_controls: &[BoundingBox],
    min_control_share: Option<f32>,
    frame_w: u32,
    frame_h: u32,
) -> Vec<BoundingBox> {
    let cap = frame_w as f32 * frame_h as f32 * MAX_GROW_BOX_FRACTION;
    let dirty_share = |b: &BoundingBox| {
        let changed: f32 = dirty
            .iter()
            .filter_map(|d| d.intersection(b))
            .map(|i| i.area())
            .sum();
        changed / b.area().max(1.0)
    };
    let growable: Vec<&BoundingBox> = cached_lines
        .iter()
        .chain(
            cached_controls
                .iter()
                .filter(|b| min_control_share.is_none_or(|m| dirty_share(b) >= m)),
        )
        .filter(|b| b.area() <= cap)
        .collect();
    let mut regions: Vec<BoundingBox> = dirty
        .iter()
        .map(|d| pad_box(d, REGION_PAD, frame_w, frame_h))
        .collect();
    loop {
        let mut grew = false;
        for r in &mut regions {
            for b in &growable {
                if overlaps(r, b)
                    && (b.x < r.x || b.y < r.y || b.right() > r.right() || b.bottom() > r.bottom())
                {
                    *r = r.union(b);
                    grew = true;
                }
            }
        }
        let before = regions.len();
        regions = merge_touching(regions, 0.0);
        if !grew && regions.len() == before {
            break;
        }
    }
    let regions: Vec<BoundingBox> = regions
        .iter()
        .map(|r| pad_box(r, 4.0, frame_w, frame_h))
        .map(|r| at_least(&r, MIN_REGION_SIDE, 0.0, frame_w, frame_h))
        .collect();
    merge_touching(regions, 0.0)
}

/// UI detector windows covering `region` at the scale the full frame is detected at: the
/// whole frame for frames the detector reads in one pass, else SAHI-sized windows.
pub(crate) fn detector_windows(
    region: &BoundingBox,
    frame_w: u32,
    frame_h: u32,
) -> Vec<BoundingBox> {
    let (fw, fh) = (frame_w as f32, frame_h as f32);
    if fw <= SAHI_TRIGGER_DIM && fh <= SAHI_TRIGGER_DIM {
        return BoundingBox::new(0.0, 0.0, fw, fh).into_iter().collect();
    }
    let (ww, wh) = (SAHI_TILE_W.min(fw), SAHI_TILE_H.min(fh));
    if region.width <= ww && region.height <= wh {
        return vec![at_least(region, ww, wh, frame_w, frame_h)];
    }
    let grown = at_least(region, ww, wh, frame_w, frame_h);
    crate::detector::generate_sahi_tiles(grown, ww, wh, crate::detector::SAHI_OVERLAP)
}

/// A vertical scroll of one band of the frame: rows `band.y..band.bottom()` (over the band's
/// columns) of the new frame show the previous frame's rows moved up by `dy` (down if < 0).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Scroll {
    pub band: BoundingBox,
    pub dy: i32,
    /// Rows (frame y) whose band columns were taken from row `y + dy` of the previous
    /// frame because they match the new frame exactly; set by [`scrolled_frame`].
    pub moved_rows: Vec<bool>,
}

/// Finds a scroll explaining most of the change: the band is the changed area's bounding
/// box, and `dy` is the row offset most of its (non-blank) rows agree on, from exact row
/// hashes over the band's columns.
pub(crate) fn detect_scroll(
    prev: &RawFrame,
    cur: &RawFrame,
    dirty: &[BoundingBox],
) -> Option<Scroll> {
    let first = dirty.first()?;
    let u = dirty.iter().skip(1).fold(*first, |a, b| a.union(b));
    if u.height < 64.0 || u.width < 64.0 {
        return None;
    }
    let (x0, x1) = (u.x as usize, (u.right() as usize).min(cur.width as usize));
    let (y0, y1) = (u.y as usize, (u.bottom() as usize).min(cur.height as usize));
    let row = cur.width as usize * 4;
    let hash_row = |f: &RawFrame, y: usize| -> Option<u64> {
        let seg = &f.rgba[y * row + x0 * 4..y * row + x1 * 4];
        // Rows of one color match any offset: they carry no vote.
        let (px, _) = seg.as_chunks::<4>();
        if px.iter().all(|p| p == &px[0]) {
            return None;
        }
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let (words, rest) = seg.as_chunks::<8>();
        for c in words {
            h = (h ^ u64::from_le_bytes(*c))
                .wrapping_mul(0x100_0000_01b3)
                .rotate_left(7);
        }
        for &b in rest {
            h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
        }
        Some(h)
    };
    let mut prev_rows: std::collections::HashMap<u64, Vec<usize>> =
        std::collections::HashMap::new();
    for y in y0..y1 {
        if let Some(h) = hash_row(prev, y) {
            prev_rows.entry(h).or_default().push(y);
        }
    }
    let mut votes: std::collections::HashMap<i32, usize> = std::collections::HashMap::new();
    let mut textured = 0usize;
    for y in y0..y1 {
        let Some(h) = hash_row(cur, y) else { continue };
        // Rows that repeat (borders, separators) or didn't move say nothing about the offset.
        match prev_rows.get(&h) {
            Some(ys) if ys.len() > 4 || ys.contains(&y) => {}
            Some(ys) => {
                textured += 1;
                for &py in ys {
                    *votes.entry(py as i32 - y as i32).or_default() += 1;
                }
            }
            None => textured += 1,
        }
    }
    let (dy, n) = votes.into_iter().max_by_key(|&(dy, n)| (n, -dy.abs()))?;
    (n >= 16 && n * 2 >= textured).then(|| Scroll {
        band: u,
        dy,
        moved_rows: Vec::new(),
    })
}

/// The previous frame with the band moved by the scroll, row by row where the moved row
/// equals the new frame's row exactly (other rows keep their old pixels, so the diff still
/// reports whatever really changed). Records the moved rows in `s`.
pub(crate) fn scrolled_frame(prev: &RawFrame, cur: &RawFrame, s: &mut Scroll) -> RawFrame {
    let mut out = prev.clone();
    let row = prev.width as usize * 4;
    let (x0, x1) = (s.band.x as usize, s.band.right() as usize);
    let (y0, y1) = (s.band.y as i32, s.band.bottom() as i32);
    s.moved_rows = vec![false; prev.height as usize];
    for y in y0..y1 {
        let src = y + s.dy;
        if src < y0 || src >= y1 {
            continue;
        }
        let (d, r) = (y as usize * row, src as usize * row);
        let moved = &prev.rgba[r + x0 * 4..r + x1 * 4];
        if moved == &cur.rgba[d + x0 * 4..d + x1 * 4] {
            out.rgba[d + x0 * 4..d + x1 * 4].copy_from_slice(moved);
            s.moved_rows[y as usize] = true;
        }
    }
    out
}

/// Moves a cached box with the scroll: a box inside the band moves by `-dy` when every row
/// it lands on was moved, is dropped when it would leave the band, and otherwise stays.
pub(crate) fn scroll_box(b: &BoundingBox, s: &Scroll) -> Option<BoundingBox> {
    let band = &s.band;
    let inside =
        b.x >= band.x && b.right() <= band.right() && b.y >= band.y && b.bottom() <= band.bottom();
    if !inside {
        return Some(*b);
    }
    let y = b.y - s.dy as f32;
    if y < band.y || y + b.height > band.bottom() {
        return None;
    }
    let (r0, r1) = (
        y.floor().max(0.0) as usize,
        ((y + b.height).ceil() as usize).min(s.moved_rows.len()),
    );
    if r0 < r1 && s.moved_rows[r0..r1].iter().all(|&m| m) {
        BoundingBox::new(b.x, y, b.width, b.height).ok()
    } else {
        Some(*b)
    }
}

/// Context kept around each region when it is copied into a detector mosaic.
const MOSAIC_CONTEXT: f32 = 24.0;
/// Columns / rows of background between two crops in a mosaic.
const MOSAIC_GAP: u32 = 8;
/// Overlap between the pieces a region too large for a mosaic is cut into.
const MOSAIC_SPLIT_OVERLAP: f32 = 160.0;
/// A region needing more pieces than this goes through detector windows of the frame.
const MOSAIC_MAX_PIECES: usize = 4;
/// Mosaic background: the detector's own letterbox padding gray.
const MOSAIC_FILL: [u8; 4] = [114, 114, 114, 255];

/// Several regions' crops packed side by side into one canvas the size of a detector
/// window, so one detector run (a fixed 640x640 input) covers all of them at the scale the
/// full frame is detected at.
pub(crate) struct Mosaic {
    pub canvas: RawFrame,
    /// (source rect in the frame, its top-left in the canvas)
    pub placed: Vec<(BoundingBox, (u32, u32))>,
}

impl Mosaic {
    /// Maps canvas detections back to frame coordinates; a detection whose center is not
    /// inside one placed crop (it sits on the background or spans two crops) is dropped.
    pub fn map_back(&self, dets: Vec<RawDetection>) -> Vec<RawDetection> {
        dets.into_iter()
            .filter_map(|mut d| {
                let (cx, cy) = d.bounds.center();
                let (src, (ox, oy)) = self.placed.iter().find(|(src, (ox, oy))| {
                    let (ox, oy) = (*ox as f32, *oy as f32);
                    cx >= ox && cy >= oy && cx < ox + src.width && cy < oy + src.height
                })?;
                let (ox, oy) = (*ox as f32, *oy as f32);
                let x = (d.bounds.x - ox).max(0.0) + src.x;
                let y = (d.bounds.y - oy).max(0.0) + src.y;
                let r = (d.bounds.right() - ox).min(src.width) + src.x;
                let b = (d.bounds.bottom() - oy).min(src.height) + src.y;
                d.bounds = BoundingBox::new(x, y, (r - x).max(1.0), (b - y).max(1.0)).ok()?;
                Some(d)
            })
            .collect()
    }
}

/// Packs the regions (plus context) into as few detector-window-sized canvases as possible
/// (shelf packing, tallest first). Regions too large for one canvas are returned separately.
pub(crate) fn plan_mosaics(
    frame: &RawFrame,
    regions: &[BoundingBox],
) -> (Vec<Mosaic>, Vec<BoundingBox>) {
    let (fw, fh) = (frame.width, frame.height);
    let (cw, ch) = if fw as f32 <= SAHI_TRIGGER_DIM && fh as f32 <= SAHI_TRIGGER_DIM {
        (fw, fh)
    } else {
        (
            SAHI_TILE_W.min(fw as f32) as u32,
            SAHI_TILE_H.min(fh as f32) as u32,
        )
    };
    let mut crops: Vec<BoundingBox> = Vec::new();
    let mut too_big = Vec::new();
    for r in regions {
        let c = pad_box(r, MOSAIC_CONTEXT, fw, fh);
        let (x0, y0) = (c.x.floor().max(0.0), c.y.floor().max(0.0));
        let (x1, y1) = (
            c.right().ceil().min(fw as f32),
            c.bottom().ceil().min(fh as f32),
        );
        let Ok(c) = BoundingBox::new(x0, y0, x1 - x0, y1 - y0) else {
            continue;
        };
        if c.width as u32 <= cw && c.height as u32 <= ch {
            crops.push(c);
            continue;
        }
        // A wide row (or tall column) is cut into overlapping pieces that each fit; the
        // overlap keeps every control up to MOSAIC_SPLIT_OVERLAP wide whole in one piece.
        let pieces = crate::detector::generate_sahi_tiles(
            c,
            (cw as f32).min(c.width),
            (ch as f32).min(c.height),
            MOSAIC_SPLIT_OVERLAP / (cw.min(ch) as f32),
        );
        if pieces.len() <= MOSAIC_MAX_PIECES {
            crops.extend(pieces.iter().filter_map(|p| {
                let (x0, y0) = (p.x.max(0.0), p.y.max(0.0));
                let (x1, y1) = (p.right().min(fw as f32), p.bottom().min(fh as f32));
                BoundingBox::new(x0, y0, x1 - x0, y1 - y0).ok()
            }));
        } else {
            too_big.push(*r);
        }
    }
    crops.sort_by(|a, b| b.height.total_cmp(&a.height));
    // Shelf packing: each canvas is a list of shelves (y, height, used width).
    type Shelf = (u32, u32, u32);
    type Placed = (BoundingBox, (u32, u32));
    let mut layouts: Vec<(Vec<Shelf>, Vec<Placed>)> = Vec::new();
    for c in crops {
        let (w, h) = (c.width as u32, c.height as u32);
        let mut done = false;
        for (shelves, placed) in &mut layouts {
            for shelf in shelves.iter_mut() {
                let x = if shelf.2 == 0 {
                    0
                } else {
                    shelf.2 + MOSAIC_GAP
                };
                if h <= shelf.1 && x + w <= cw {
                    placed.push((c, (x, shelf.0)));
                    shelf.2 = x + w;
                    done = true;
                    break;
                }
            }
            if done {
                break;
            }
            let y = shelves.last().map_or(0, |s| s.0 + s.1 + MOSAIC_GAP);
            if y + h <= ch {
                shelves.push((y, h, w));
                placed.push((c, (0, y)));
                done = true;
                break;
            }
        }
        if !done {
            layouts.push((vec![(0, h, w)], vec![(c, (0, 0))]));
        }
    }
    let mosaics = layouts
        .into_iter()
        .map(|(_, placed)| {
            let mut canvas = RawFrame::solid(cw, ch, MOSAIC_FILL, frame.timestamp_ms);
            let row = fw as usize * 4;
            let crow = cw as usize * 4;
            for (src, (ox, oy)) in &placed {
                let (sx, sy) = (src.x as usize, src.y as usize);
                let (w, h) = (src.width as usize, src.height as usize);
                for dy in 0..h {
                    let s = (sy + dy) * row + sx * 4;
                    let d = (*oy as usize + dy) * crow + *ox as usize * 4;
                    canvas.rgba[d..d + w * 4].copy_from_slice(&frame.rgba[s..s + w * 4]);
                }
            }
            Mosaic { canvas, placed }
        })
        .collect();
    (mosaics, too_big)
}

/// FLOPs of an incremental call if the UI detector and text detector ran on inputs the size
/// of the regions (at full-frame scale) rather than fixed 640x640 windows and padded text
/// detector buckets. Recognition is counted as run.
pub(crate) fn exact_size_flops(
    regions: &[BoundingBox],
    frame_w: u32,
    frame_h: u32,
    detector: bool,
    work: &crate::cost::CostCounters,
) -> f64 {
    let area = total_area(regions) as f64;
    let (fw, fh) = (frame_w as f32, frame_h as f32);
    let det_scale = if fw <= SAHI_TRIGGER_DIM && fh <= SAHI_TRIGGER_DIM {
        640.0 / fw.max(fh)
    } else {
        (640.0 / SAHI_TILE_W).min(640.0 / SAHI_TILE_H)
    } as f64;
    let det = if detector {
        area * det_scale * det_scale * crate::cost::DET_FLOPS_PER_PX
    } else {
        0.0
    };
    let ocr_det = if work.ocr_det_runs > 0 {
        area * crate::cost::OCR_DET_FLOPS_PER_PX
            + regions.len() as f64 * crate::cost::OCR_DET_FLOPS_CONST
    } else {
        0.0
    };
    det + ocr_det + work.ocr_rec_flops as f64
}

/// Total area of boxes that don't overlap each other.
pub(crate) fn total_area(boxes: &[BoundingBox]) -> f32 {
    boxes.iter().map(BoundingBox::area).sum()
}

/// True when a new output stands where a cached one was dropped, though it no longer reaches the
/// change itself. "O Aria wireless headphones" began at its checkbox; once ticked, the line reads
/// "Aria wireless headphones" and starts just right of the changed tiles. Without this both the
/// old line and the new one were gone, and the checkbox lost its caption.
fn replaces(fresh: &BoundingBox, dropped: &[BoundingBox]) -> bool {
    dropped.iter().any(|d| {
        d.intersection(fresh)
            .is_some_and(|i| i.area() >= 0.5 * fresh.area())
    })
}

/// Cached detections outside the change plus new detections inside it.
pub(crate) fn merge_detections(
    cached: &[RawDetection],
    fresh: Vec<RawDetection>,
    dirty: &[BoundingBox],
    regions: &[BoundingBox],
) -> Vec<RawDetection> {
    let touches_dirty = |b: &BoundingBox| dirty.iter().any(|d| overlaps(d, b));
    let inside_region = |b: &BoundingBox| {
        regions.iter().any(|r| {
            b.intersection(r)
                .is_some_and(|i| i.area() >= 0.9 * b.area())
        })
    };
    let mut out: Vec<RawDetection> = cached
        .iter()
        .filter(|c| !(touches_dirty(&c.bounds) && inside_region(&c.bounds)))
        .cloned()
        .collect();
    let kept = out.len();
    let dropped: Vec<BoundingBox> = cached
        .iter()
        .map(|c| c.bounds)
        .filter(|b| touches_dirty(b) && inside_region(b))
        .collect();
    for det in fresh {
        if !touches_dirty(&det.bounds) && !replaces(&det.bounds, &dropped) {
            continue;
        }
        // A large cached box kept above (one that didn't fit a region) is not detected twice.
        if out[..kept].iter().any(|c| c.bounds.iou(&det.bounds) > 0.45) {
            continue;
        }
        out.push(det);
    }
    out
}

/// Cached text lines outside the change plus newly read lines inside it.
pub(crate) fn merge_spans(
    cached: &[TextSpan],
    fresh: Vec<TextSpan>,
    dirty: &[BoundingBox],
    frame_w: u32,
    frame_h: u32,
) -> Vec<TextSpan> {
    let touches_dirty = |b: &BoundingBox| dirty.iter().any(|d| overlaps(d, b));
    let mut out: Vec<TextSpan> = cached
        .iter()
        .filter(|s| !touches_dirty(&s.bounds))
        .cloned()
        .collect();
    let dropped: Vec<BoundingBox> = cached
        .iter()
        .map(|s| s.bounds)
        .filter(|b| touches_dirty(b))
        .collect();
    let kept: Vec<BoundingBox> = out.iter().map(|s| s.bounds).collect();
    out.extend(fresh.into_iter().filter(|s| {
        touches_dirty(&s.bounds)
            || (replaces(&s.bounds, &dropped) && !kept.iter().any(|k| k.iou(&s.bounds) > 0.3))
    }));
    crate::ocr::deduplicate_text_spans(out, frame_w, frame_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bb(x: f32, y: f32, w: f32, h: f32) -> BoundingBox {
        BoundingBox::new(x, y, w, h).unwrap()
    }

    #[test]
    fn exact_diff_finds_a_small_change_and_nothing_else() {
        let a = RawFrame::solid(320, 200, [240, 240, 240, 255], 0);
        let mut b = a.clone();
        assert_eq!(changed_regions(&a, &b).unwrap().0.len(), 0);
        // One changed pixel at (100, 50): too small for a sampled diff, found here.
        let idx = (50 * 320 + 100) * 4;
        b.rgba[idx] = 20;
        let (boxes, frac) = changed_regions(&a, &b).unwrap();
        assert_eq!(boxes, vec![bb(96.0, 48.0, 16.0, 16.0)]);
        assert!(frac > 0.0 && frac < 0.01);
        // Sub-threshold noise is ignored.
        let mut c = a.clone();
        c.rgba[idx] = 236;
        assert!(changed_regions(&a, &c).unwrap().0.is_empty());
        assert!(changed_regions(&a, &RawFrame::solid(10, 10, [0; 4], 0)).is_none());
    }

    #[test]
    fn a_line_that_shrank_away_from_the_change_is_not_lost() {
        let span = |text: &str, b: BoundingBox| TextSpan {
            text: text.to_string(),
            bounds: b,
            confidence: 0.9,
        };
        let dirty = [bb(192.0, 304.0, 32.0, 16.0)];
        let cached = [
            span("O Aria headphones", bb(200.0, 304.0, 211.0, 19.0)),
            span("Phone case", bb(200.0, 370.0, 150.0, 19.0)),
        ];
        let fresh = vec![
            span("Aria headphones", bb(226.0, 304.0, 185.0, 19.0)),
            span("Phone case", bb(200.0, 370.0, 150.0, 19.0)),
        ];
        let got: Vec<String> = merge_spans(&cached, fresh, &dirty, 1000, 800)
            .into_iter()
            .map(|s| s.text)
            .collect();
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got.contains(&"Aria headphones".to_string()), "{got:?}");
    }

    #[test]
    fn regions_grow_over_touched_text_lines_but_not_page_panels() {
        let dirty = vec![bb(96.0, 48.0, 16.0, 16.0)];
        let line = bb(20.0, 50.0, 400.0, 20.0);
        let panel = bb(0.0, 0.0, 1000.0, 700.0);
        let far = bb(600.0, 500.0, 50.0, 20.0);
        let regions = plan_regions(&dirty, &[line, far], &[panel], None, 1440, 900);
        assert_eq!(regions.len(), 1);
        let r = regions[0];
        assert!(r.x <= line.x && r.right() >= line.right(), "{r:?}");
        assert!(r.area() < 1440.0 * 900.0 * 0.1, "{r:?}");
        assert!(!overlaps(&r, &far));
    }

    #[test]
    fn scroll_is_found_and_leaves_only_the_new_rows_dirty() {
        // A striped list in x 100..500, y 100..600 that scrolls up by 30 px.
        let mut a = RawFrame::solid(640, 700, [250, 250, 250, 255], 0);
        let paint = |f: &mut RawFrame, off: u32| {
            for y in 100..600u32 {
                for x in 100..500u32 {
                    let i = ((y * 640 + x) * 4) as usize;
                    let v = (((y + off) * 7 + x / 13) % 251) as u8;
                    f.rgba[i..i + 3].copy_from_slice(&[v, v / 2, 255 - v]);
                }
            }
        };
        paint(&mut a, 0);
        let mut b = a.clone();
        paint(&mut b, 30);
        let (dirty, frac) = changed_regions(&a, &b).unwrap();
        assert!(frac > 0.3);
        let s = detect_scroll(&a, &b, &dirty).expect("scroll");
        assert_eq!(s.dy, 30);
        let mut s = s;
        let moved = scrolled_frame(&a, &b, &mut s);
        let (dirty2, frac2) = changed_regions(&moved, &b).unwrap();
        assert!(frac2 < frac * 0.2, "{frac2} vs {frac}");
        assert!(dirty2.iter().all(|d| d.y >= 560.0), "{dirty2:?}");
        // A text line inside the band moves with it; one leaving the band is dropped.
        assert_eq!(
            scroll_box(&bb(120.0, 300.0, 80.0, 20.0), &s),
            Some(bb(120.0, 270.0, 80.0, 20.0))
        );
        assert_eq!(scroll_box(&bb(120.0, 100.0, 80.0, 20.0), &s), None);
        assert_eq!(
            scroll_box(&bb(10.0, 10.0, 80.0, 20.0), &s),
            Some(bb(10.0, 10.0, 80.0, 20.0))
        );
    }

    #[test]
    fn mosaics_pack_small_and_split_wide_regions_into_one_run() {
        let frame = RawFrame::solid(1440, 900, [255, 255, 255, 255], 0);
        let regions = [
            bb(240.0, 300.0, 1184.0, 90.0),
            bb(40.0, 40.0, 120.0, 40.0),
            bb(1200.0, 820.0, 200.0, 50.0),
        ];
        let (mosaics, too_big) = plan_mosaics(&frame, &regions);
        assert!(too_big.is_empty());
        assert_eq!(
            mosaics.len(),
            1,
            "{:?}",
            mosaics.iter().map(|m| m.placed.clone()).collect::<Vec<_>>()
        );
        let m = &mosaics[0];
        assert_eq!((m.canvas.width, m.canvas.height), (800, 640));
        // A detection inside the second-placed crop maps back to the frame.
        let (src, (ox, oy)) = m.placed[1];
        let det = RawDetection {
            bounds: bb(ox as f32 + 10.0, oy as f32 + 10.0, 30.0, 20.0),
            role: sight_core::ElementRole::Button,
            confidence: 0.9,
            single_class_model: true,
        };
        let back = m.map_back(vec![det]);
        assert_eq!(back[0].bounds, bb(src.x + 10.0, src.y + 10.0, 30.0, 20.0));
    }

    #[test]
    fn detector_windows_match_full_frame_scale() {
        let small = detector_windows(&bb(10.0, 10.0, 50.0, 50.0), 900, 600);
        assert_eq!(small, vec![bb(0.0, 0.0, 900.0, 600.0)]);
        let one = detector_windows(&bb(700.0, 400.0, 100.0, 60.0), 1440, 900);
        assert_eq!(one.len(), 1);
        assert_eq!((one[0].width, one[0].height), (800.0, 640.0));
        assert!(one[0].contains(750.0, 430.0));
        let many = detector_windows(&bb(0.0, 0.0, 1200.0, 300.0), 1440, 900);
        assert!(many.len() >= 2);
    }
}
