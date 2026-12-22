use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

use crate::contracts::{BoundingBox, ElementRole, FrameHealth, RawFrameView};
use crate::math::{fabsf, sqrtf};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TileDiffConfig {
    pub tile_size: u32,
    pub luma_diff_threshold: f32,
    pub edge_diff_threshold: f32,
    pub occlusion_coverage_threshold: f32,
    pub motion_blur_sharpness_min: f32,
    pub glare_dark_ratio_threshold: f32,
}

impl Default for TileDiffConfig {
    fn default() -> Self {
        Self {
            tile_size: 32,
            luma_diff_threshold: 12.0,
            edge_diff_threshold: 10.0,
            occlusion_coverage_threshold: 0.25,
            motion_blur_sharpness_min: 3.0,
            glare_dark_ratio_threshold: 0.985,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct TileSummary {
    mean_luma: f32,
    edge_energy: f32,
    /// Mean luma of each 4x4 sub-block (8x8 px in a 32 px tile). A small glyph swap (a stepper's
    /// 1 -> 2) barely moves the tile's mean or edge energy but moves its sub-block a lot.
    sub_luma: [f32; 16],
}

/// A sub-block whose mean luma moves this much marks its tile dirty. Camera noise averaged over
/// an 8x8 block stays well under it. A stepper's 1 -> 2 on the store page (45 px of ink, split
/// over four sub-blocks) moved its largest sub-block by ~20 on the saved JPEG and under 18 on
/// the live frame, so this sits lower, at the same scale as the tile-mean threshold (12).
const SUB_BLOCK_DIFF: f32 = 10.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileDiffReport {
    pub changed_tile_ratio: f32,
    pub motion_blur_score: f32,
    pub occlusion_coverage: f32,
    pub glare_dark_ratio: f32,
    pub mean_edge_energy: f32,
    pub health: FrameHealth,
    pub dirty_regions: Vec<BoundingBox>,
}

/// Tile summaries of the frame a caller last evaluated, waiting to become the baseline.
#[derive(Debug, Clone)]
struct PendingBaseline {
    token: u64,
    width: u32,
    height: u32,
    tiles_x: usize,
    tiles_y: usize,
    tiles: Vec<TileSummary>,
    mean_edge: f32,
}

/// Finds which tiles changed relative to a baseline frame.
///
/// The baseline is the frame perception last *processed*, not simply the previous call:
/// [`TileDiffGate::evaluate_pending`] leaves the baseline alone, and the caller commits the
/// frame with [`TileDiffGate::commit_pending`] once it has actually looked at the changes.
/// A change that a cheap path did not re-perceive therefore stays dirty on the next call.
#[derive(Debug, Clone)]
pub struct TileDiffGate {
    config: TileDiffConfig,
    prev_width: u32,
    prev_height: u32,
    prev_tiles_x: usize,
    prev_tiles_y: usize,
    prev_tiles: Vec<TileSummary>,
    prev_mean_edge: f32,
    pending: Option<PendingBaseline>,
}

impl Default for TileDiffGate {
    fn default() -> Self {
        Self::new(TileDiffConfig::default())
    }
}

impl TileDiffGate {
    pub fn new(config: TileDiffConfig) -> Self {
        let mut cfg = config;
        if cfg.tile_size == 0 {
            cfg.tile_size = 32;
        }
        Self {
            config: cfg,
            prev_width: 0,
            prev_height: 0,
            prev_tiles_x: 0,
            prev_tiles_y: 0,
            prev_tiles: Vec::new(),
            prev_mean_edge: 0.0,
            pending: None,
        }
    }

    /// True once a baseline frame has been committed.
    pub fn has_baseline(&self) -> bool {
        !self.prev_tiles.is_empty()
    }

    /// Evaluates and immediately makes this frame the new baseline.
    pub fn evaluate(&mut self, frame: RawFrameView<'_>) -> TileDiffReport {
        let report = self.evaluate_pending(frame, 0);
        self.commit_pending(0);
        report
    }

    /// Makes the frame from the last [`Self::evaluate_pending`] call with this `token` the
    /// baseline. Returns false (and changes nothing) if a different frame was evaluated since.
    pub fn commit_pending(&mut self, token: u64) -> bool {
        match self.pending.take() {
            Some(p) if p.token == token => {
                self.prev_width = p.width;
                self.prev_height = p.height;
                self.prev_tiles_x = p.tiles_x;
                self.prev_tiles_y = p.tiles_y;
                self.prev_tiles = p.tiles;
                self.prev_mean_edge = p.mean_edge;
                true
            }
            Some(p) => {
                self.pending = Some(p);
                false
            }
            None => false,
        }
    }

    pub fn reset(&mut self) {
        self.prev_width = 0;
        self.prev_height = 0;
        self.prev_tiles_x = 0;
        self.prev_tiles_y = 0;
        self.prev_tiles.clear();
        self.prev_mean_edge = 0.0;
        self.pending = None;
    }

    /// Compares `frame` with the baseline without changing it. `token` identifies the frame
    /// (for example its hash) for a later [`Self::commit_pending`].
    pub fn evaluate_pending(&mut self, frame: RawFrameView<'_>, token: u64) -> TileDiffReport {
        let ts = self.config.tile_size;
        let tiles_x = frame.width.div_ceil(ts) as usize;
        let tiles_y = frame.height.div_ceil(ts) as usize;
        let total_tiles = tiles_x * tiles_y;

        let mut curr_tiles = Vec::with_capacity(total_tiles);
        let mut total_clipped: u64 = 0;
        let mut total_samples: u64 = 0;
        let mut total_edge_energy = 0.0_f32;

        // Sample stride 2 inside 32x32 tiles keeps full 1080p tile diffing well under 1 ms.
        for ty in 0..tiles_y {
            let y0 = (ty as u32) * ts;
            let y1 = (y0 + ts).min(frame.height);
            for tx in 0..tiles_x {
                let x0 = (tx as u32) * ts;
                let x1 = (x0 + ts).min(frame.width);

                let mut luma_sum = 0.0_f32;
                let mut edge_sum = 0.0_f32;
                let mut count = 0_u32;
                let mut sub_sum = [0.0_f32; 16];
                let mut sub_n = [0_u32; 16];
                let (tw, th) = ((x1 - x0).max(1), (y1 - y0).max(1));

                let mut y = y0;
                while y < y1 {
                    let y_next = (y + 1).min(frame.height - 1);
                    let mut x = x0;
                    while x < x1 {
                        let x_next = (x + 1).min(frame.width - 1);
                        let l0 = frame.luma_at(x, y);
                        let lx = frame.luma_at(x_next, y);
                        let ly = frame.luma_at(x, y_next);

                        luma_sum += l0;
                        edge_sum += fabsf(lx - l0) + fabsf(ly - l0);
                        let si =
                            (((y - y0) * 4 / th).min(3) * 4 + ((x - x0) * 4 / tw).min(3)) as usize;
                        sub_sum[si] += l0;
                        sub_n[si] += 1;
                        if l0 <= 3.0 || l0 >= 252.0 {
                            total_clipped += 1;
                        }
                        count += 1;
                        x += 2;
                    }
                    y += 2;
                }

                total_samples += count as u64;
                let denom = (count.max(1)) as f32;
                let mut sub_luma = [0.0_f32; 16];
                for (i, v) in sub_luma.iter_mut().enumerate() {
                    *v = if sub_n[i] > 0 {
                        sub_sum[i] / sub_n[i] as f32
                    } else {
                        luma_sum / denom
                    };
                }
                let summary = TileSummary {
                    mean_luma: luma_sum / denom,
                    edge_energy: edge_sum / denom,
                    sub_luma,
                };
                total_edge_energy += summary.edge_energy;
                curr_tiles.push(summary);
            }
        }

        let mean_edge_energy = if total_tiles > 0 {
            total_edge_energy / (total_tiles as f32)
        } else {
            0.0
        };
        let glare_dark_ratio = if total_samples > 0 {
            (total_clipped as f32) / (total_samples as f32)
        } else {
            0.0
        };

        let same_geometry = self.prev_width == frame.width
            && self.prev_height == frame.height
            && self.prev_tiles_x == tiles_x
            && self.prev_tiles_y == tiles_y
            && self.prev_tiles.len() == total_tiles;

        if !same_geometry {
            self.pending = Some(PendingBaseline {
                token,
                width: frame.width,
                height: frame.height,
                tiles_x,
                tiles_y,
                tiles: curr_tiles,
                mean_edge: mean_edge_energy,
            });

            let health = if glare_dark_ratio >= self.config.glare_dark_ratio_threshold
                && mean_edge_energy < 1.5
            {
                FrameHealth::GlareOrDark {
                    ratio: glare_dark_ratio,
                }
            } else {
                FrameHealth::Clear
            };

            let dirty_regions = BoundingBox::new(0.0, 0.0, frame.width as f32, frame.height as f32)
                .into_iter()
                .collect();

            return TileDiffReport {
                changed_tile_ratio: 1.0,
                motion_blur_score: 0.0,
                occlusion_coverage: 0.0,
                glare_dark_ratio,
                mean_edge_energy,
                health,
                dirty_regions,
            };
        }

        let mut dirty_mask = vec![false; total_tiles];
        let mut dirty_count = 0usize;
        let mut dirty_edge_sum = 0.0_f32;

        for (dirty, (prev, curr)) in dirty_mask
            .iter_mut()
            .zip(self.prev_tiles.iter().zip(curr_tiles.iter()))
        {
            let luma_delta = fabsf(curr.mean_luma - prev.mean_luma);
            let edge_delta = fabsf(curr.edge_energy - prev.edge_energy);
            let sub_delta = prev
                .sub_luma
                .iter()
                .zip(curr.sub_luma.iter())
                .map(|(a, b)| fabsf(a - b))
                .fold(0.0_f32, f32::max);
            if luma_delta >= self.config.luma_diff_threshold
                || edge_delta >= self.config.edge_diff_threshold
                || sub_delta >= SUB_BLOCK_DIFF
            {
                *dirty = true;
                dirty_count += 1;
                dirty_edge_sum += curr.edge_energy;
            }
        }

        let changed_tile_ratio = if total_tiles > 0 {
            (dirty_count as f32) / (total_tiles as f32)
        } else {
            0.0
        };
        let dirty_mean_edge = if dirty_count > 0 {
            dirty_edge_sum / (dirty_count as f32)
        } else {
            mean_edge_energy
        };

        let (dirty_regions, largest_component, largest_component_box) =
            merge_dirty_tiles(&dirty_mask, tiles_x, tiles_y, ts, frame.width, frame.height);

        // An occluder (hand, arm, sleeve) hides texture: the changed area loses most of its edge
        // energy. A dialog opening, a scroll or a tab switch replaces texture with texture, so
        // it is a normal change, not an occlusion. Because the baseline only moves when the
        // caller commits, an occluder that stays still keeps being reported.
        let (comp_prev_edge, comp_curr_edge) = if largest_component.is_empty() {
            (0.0, 0.0)
        } else {
            let n = largest_component.len() as f32;
            let prev: f32 = largest_component
                .iter()
                .map(|&i| self.prev_tiles[i].edge_energy)
                .sum::<f32>()
                / n;
            let curr: f32 = largest_component
                .iter()
                .map(|&i| curr_tiles[i].edge_energy)
                .sum::<f32>()
                / n;
            (prev, curr)
        };
        // Occluders also enter from outside the view, so the changed area must touch an edge.
        let touches_border = largest_component_box.is_some_and(|b| {
            b.x <= 0.5
                || b.y <= 0.5
                || b.right() >= (frame.width as f32) - 0.5
                || b.bottom() >= (frame.height as f32) - 0.5
        });
        let texture_lost = (comp_prev_edge > 2.0 && comp_curr_edge < 0.30 * comp_prev_edge)
            || comp_curr_edge < 0.75;
        let sharp_ui_tiles = if let Some(comp_box) = largest_component_box {
            let mut count = 0usize;
            let ts_f = ts as f32;
            for ty in 0..tiles_y {
                let cy = (ty as f32 + 0.5) * ts_f;
                for tx in 0..tiles_x {
                    let i = ty * tiles_x + tx;
                    if dirty_mask[i] {
                        let cx = (tx as f32 + 0.5) * ts_f;
                        if comp_box.contains(cx, cy)
                            && curr_tiles[i].edge_energy >= 4.0
                            && curr_tiles[i].edge_energy >= 0.85 * self.prev_tiles[i].edge_energy
                        {
                            count += 1;
                        }
                    }
                }
            }
            count
        } else {
            0
        };
        let has_crisp_ui_island = sharp_ui_tiles >= 4 && comp_curr_edge >= 0.75;
        let occlusion_coverage =
            if total_tiles > 0 && touches_border && texture_lost && !has_crisp_ui_island {
                (largest_component.len() as f32) / (total_tiles as f32)
            } else {
                0.0
            };

        // Estimate motion blur when a large portion of the frame changed AND edge sharpness dropped sharply.
        let sharpness_drop = if self.prev_mean_edge > 4.0 {
            ((self.prev_mean_edge - mean_edge_energy) / self.prev_mean_edge).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let low_dirty_sharpness = (1.0
            - (dirty_mean_edge / self.config.motion_blur_sharpness_min.max(1.0)))
        .clamp(0.0, 1.0);
        let motion_blur_score = if changed_tile_ratio > 0.30 {
            (0.6 * sharpness_drop + 0.4 * low_dirty_sharpness).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let health = if glare_dark_ratio >= self.config.glare_dark_ratio_threshold
            && mean_edge_energy < 1.5
        {
            FrameHealth::GlareOrDark {
                ratio: glare_dark_ratio,
            }
        } else if changed_tile_ratio > 0.35
            && sharpness_drop > 0.50
            && mean_edge_energy < self.config.motion_blur_sharpness_min
        {
            FrameHealth::MotionBlur {
                score: motion_blur_score.max(0.55),
            }
        } else if occlusion_coverage > self.config.occlusion_coverage_threshold {
            if let Some(region) = largest_component_box {
                FrameHealth::Occluded {
                    coverage: occlusion_coverage,
                    region,
                }
            } else {
                FrameHealth::Clear
            }
        } else {
            FrameHealth::Clear
        };

        self.pending = Some(PendingBaseline {
            token,
            width: frame.width,
            height: frame.height,
            tiles_x,
            tiles_y,
            tiles: curr_tiles,
            mean_edge: mean_edge_energy,
        });

        TileDiffReport {
            changed_tile_ratio,
            motion_blur_score,
            occlusion_coverage,
            glare_dark_ratio,
            mean_edge_energy,
            health,
            dirty_regions,
        }
    }
}

/// Returns the merged dirty regions, the tile indices of the largest component, and its box.
fn merge_dirty_tiles(
    dirty_mask: &[bool],
    tiles_x: usize,
    tiles_y: usize,
    tile_size: u32,
    frame_width: u32,
    frame_height: u32,
) -> (Vec<BoundingBox>, Vec<usize>, Option<BoundingBox>) {
    let mut visited = vec![false; dirty_mask.len()];
    let mut regions = Vec::new();
    let mut queue = VecDeque::new();
    let mut largest: Vec<usize> = Vec::new();
    let mut largest_box = None;

    for start_y in 0..tiles_y {
        for start_x in 0..tiles_x {
            let start_idx = start_y * tiles_x + start_x;
            if !dirty_mask[start_idx] || visited[start_idx] {
                continue;
            }

            visited[start_idx] = true;
            queue.push_back((start_x, start_y));

            let mut min_x = start_x;
            let mut max_x = start_x;
            let mut min_y = start_y;
            let mut max_y = start_y;
            let mut comp: Vec<usize> = Vec::new();

            while let Some((cx, cy)) = queue.pop_front() {
                comp.push(cy * tiles_x + cx);
                min_x = min_x.min(cx);
                max_x = max_x.max(cx);
                min_y = min_y.min(cy);
                max_y = max_y.max(cy);

                let x_lo = cx.saturating_sub(1);
                let x_hi = (cx + 1).min(tiles_x - 1);
                let y_lo = cy.saturating_sub(1);
                let y_hi = (cy + 1).min(tiles_y - 1);

                for ny in y_lo..=y_hi {
                    for nx in x_lo..=x_hi {
                        let nidx = ny * tiles_x + nx;
                        if dirty_mask[nidx] && !visited[nidx] {
                            visited[nidx] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }

            let px_x = (min_x as u32 * tile_size) as f32;
            let px_y = (min_y as u32 * tile_size) as f32;
            let px_r = (((max_x as u32) + 1) * tile_size).min(frame_width) as f32;
            let px_b = (((max_y as u32) + 1) * tile_size).min(frame_height) as f32;

            if let Ok(bbox) = BoundingBox::new(px_x, px_y, px_r - px_x, px_b - px_y) {
                if comp.len() > largest.len() {
                    largest = comp;
                    largest_box = Some(bbox);
                }
                regions.push(bbox);
            }
        }
    }

    (regions, largest, largest_box)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub bounds: BoundingBox,
    pub edge_density: f32,
    pub contrast: f32,
    pub mean_rgb: [f32; 3],
    pub aspect_ratio: f32,
    pub estimated_role: ElementRole,
}

#[derive(Debug, Clone)]
pub struct ClassicalProposer {
    pub gradient_threshold: f32,
    pub min_box_size: f32,
    pub max_proposals: usize,
}

impl Default for ClassicalProposer {
    fn default() -> Self {
        Self {
            gradient_threshold: 24.0,
            min_box_size: 10.0,
            max_proposals: 256,
        }
    }
}

impl ClassicalProposer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn propose(&self, frame: RawFrameView<'_>, rois: Option<&[BoundingBox]>) -> Vec<Proposal> {
        let mut proposals = Vec::new();

        let search_regions: Vec<BoundingBox> = match rois {
            Some(list) if !list.is_empty() => list
                .iter()
                .filter_map(|r| r.clamp_to_frame(frame.width, frame.height))
                .collect(),
            _ => BoundingBox::new(0.0, 0.0, frame.width as f32, frame.height as f32)
                .into_iter()
                .collect(),
        };

        for roi in search_regions {
            self.propose_in_roi(frame, roi, &mut proposals);
        }

        // Rank by edge_density * contrast so sharp UI controls appear first.
        proposals.sort_by(|a, b| {
            let sa = a.edge_density * (0.25 + a.contrast);
            let sb = b.edge_density * (0.25 + b.contrast);
            sb.total_cmp(&sa)
        });

        // Non-maximum suppression (IoU > 0.65).
        let mut kept: Vec<Proposal> = Vec::new();
        for cand in proposals {
            if kept.len() >= self.max_proposals {
                break;
            }
            if !kept.iter().any(|k| k.bounds.iou(&cand.bounds) > 0.65) {
                kept.push(cand);
            }
        }
        kept
    }

    fn propose_in_roi(&self, frame: RawFrameView<'_>, roi: BoundingBox, out: &mut Vec<Proposal>) {
        let rx0 = (roi.x as u32).min(frame.width.saturating_sub(1));
        let ry0 = (roi.y as u32).min(frame.height.saturating_sub(1));
        let rx1 = (roi.right() as u32).min(frame.width);
        let ry1 = (roi.bottom() as u32).min(frame.height);
        let rw = rx1.saturating_sub(rx0);
        let rh = ry1.saturating_sub(ry0);
        if rw < 6 || rh < 6 {
            return;
        }

        // Downsample large ROIs by 2x so Sobel + integral image stays < 2 ms even on 1080p.
        let step: u32 = if rw > 480 || rh > 480 { 2 } else { 1 };
        let gw = (rw / step) as usize;
        let gh = (rh / step) as usize;
        if gw < 4 || gh < 4 {
            return;
        }

        // Luma as f32; R, G, B as bytes (their Sobel sums and squares are small integers, so
        // integer maths gives exactly what f32 maths would).
        let mut luma = vec![0.0_f32; gw * gh];
        let mut r_ch = vec![0_u8; gw * gh];
        let mut g_ch = vec![0_u8; gw * gh];
        let mut b_ch = vec![0_u8; gw * gh];
        let stride = frame.width as usize * 4;
        let step_bytes = step as usize * 4;
        for gy in 0..gh {
            let py = (ry0 + (gy as u32) * step) as usize;
            let row = &frame.rgba[py * stride + rx0 as usize * 4..(py + 1) * stride];
            let base = gy * gw;
            for (gx, px) in row.chunks(step_bytes).take(gw).enumerate() {
                let (r, g, b) = (px[0], px[1], px[2]);
                let rf = r as f32;
                let gf = g as f32;
                let bf = b as f32;
                let idx = base + gx;
                r_ch[idx] = r;
                g_ch[idx] = g;
                b_ch[idx] = b;
                luma[idx] = 0.299 * rf + 0.587 * gf + 0.114 * bf;
            }
        }

        // Build integral image of luma for O(1) interior/border contrast queries.
        let iw = gw + 1;
        let mut integral = vec![0.0_f32; iw * (gh + 1)];
        for gy in 0..gh {
            let mut row_acc = 0.0_f32;
            for gx in 0..gw {
                row_acc += luma[gy * gw + gx];
                integral[(gy + 1) * iw + (gx + 1)] = integral[gy * iw + (gx + 1)] + row_acc;
            }
        }

        // Compute max-channel (luma, R, G, B) Sobel gradient magnitude so dark-mode colored icons
        // (e.g. dark red on dark grey with matched luma) still produce strong edges. The squared
        // magnitudes are compared first: sqrt is monotonic, so the max is the same.
        let mut edge_mask = vec![false; gw * gh];
        for gy in 1..(gh - 1) {
            let rows = |ch_start: usize| (ch_start - gw, ch_start, ch_start + gw);
            let (t, m, b) = rows(gy * gw);
            let (lt, lm, lb) = (&luma[t..t + gw], &luma[m..m + gw], &luma[b..b + gw]);
            let planes =
                [&r_ch, &g_ch, &b_ch].map(|ch| (&ch[t..t + gw], &ch[m..m + gw], &ch[b..b + gw]));
            let edge_row = &mut edge_mask[m..m + gw];
            for gx in 1..(gw - 1) {
                let mut rgb_sq = 0_i32;
                for &(ct, cm, cb) in &planes {
                    let [tl, tc, tr] = [ct[gx - 1], ct[gx], ct[gx + 1]].map(i32::from);
                    let [ml, mr] = [cm[gx - 1], cm[gx + 1]].map(i32::from);
                    let [bl, bc, br] = [cb[gx - 1], cb[gx], cb[gx + 1]].map(i32::from);
                    let gx_val = -tl + tr - 2 * ml + 2 * mr - bl + br;
                    let gy_val = -tl - 2 * tc - tr + bl + 2 * bc + br;
                    rgb_sq = rgb_sq.max(gx_val * gx_val + gy_val * gy_val);
                }
                let (tl, tc, tr) = (lt[gx - 1], lt[gx], lt[gx + 1]);
                let (ml, mr) = (lm[gx - 1], lm[gx + 1]);
                let (bl, bc, br) = (lb[gx - 1], lb[gx], lb[gx + 1]);
                let gx_val = -tl + tr - 2.0 * ml + 2.0 * mr - bl + br;
                let gy_val = -tl - 2.0 * tc - tr + bl + 2.0 * bc + br;
                let luma_sq = gx_val * gx_val + gy_val * gy_val;
                let mag = sqrtf(luma_sq.max(rgb_sq as f32)) * 0.25;
                edge_row[gx] = mag >= self.gradient_threshold;
            }
        }

        // 1-pixel morphological dilation connects slightly broken UI borders/glyphs.
        let mut dilated = vec![false; gw * gh];
        for gy in 1..(gh - 1) {
            for gx in 1..(gw - 1) {
                if edge_mask[gy * gw + gx] {
                    for dy in 0..=2 {
                        for dx in 0..=2 {
                            dilated[(gy + dy - 1) * gw + (gx + dx - 1)] = true;
                        }
                    }
                }
            }
        }

        // Connected components (8-connected) on the dilated edge mask produce candidate bounding
        // boxes, in the raster order of each component's first pixel.
        let frame_area = (frame.width as f32) * (frame.height as f32);
        for comp in dilated_components(&dilated, &edge_mask, gw, gh) {
            let Component {
                min_x,
                max_x,
                min_y,
                max_y,
                edge_pixels,
            } = comp;

            // Shrink 1 dilation pixel back toward the true Sobel boundary.
            let bx0 = (min_x + 1).min(max_x);
            let by0 = (min_y + 1).min(max_y);
            let bx1 = max_x.saturating_sub(1).max(bx0);
            let by1 = max_y.saturating_sub(1).max(by0);

            let px_x = (rx0 + (bx0 as u32) * step) as f32;
            let px_y = (ry0 + (by0 as u32) * step) as f32;
            let px_w = (((bx1 - bx0 + 1) as u32) * step) as f32;
            let px_h = (((by1 - by0 + 1) as u32) * step) as f32;

            if px_w < self.min_box_size || px_h < self.min_box_size {
                continue;
            }
            if px_w * px_h > frame_area * 0.85 {
                continue;
            }

            let Ok(bounds) = BoundingBox::new(px_x, px_y, px_w, px_h) else {
                continue;
            };

            let gw_box = (bx1 - bx0 + 1) as f32;
            let gh_box = (by1 - by0 + 1) as f32;
            let perimeter = 2.0 * (gw_box + gh_box);
            let edge_density = ((edge_pixels as f32) / perimeter.max(1.0)).clamp(0.0, 1.0);

            // Integral-image contrast between box interior and surrounding ring.
            let inner_mean = rect_mean(&integral, iw, bx0, by0, bx1 + 1, by1 + 1);
            let pad = 2usize;
            let ox0 = bx0.saturating_sub(pad);
            let oy0 = by0.saturating_sub(pad);
            let ox1 = (bx1 + 1 + pad).min(gw);
            let oy1 = (by1 + 1 + pad).min(gh);
            let outer_mean = rect_mean(&integral, iw, ox0, oy0, ox1, oy1);
            let contrast = (fabsf(inner_mean - outer_mean) / 128.0).clamp(0.0, 1.0);

            let mean_rgb = sample_mean_rgb(frame, bounds);
            let aspect_ratio = px_w / px_h;
            let estimated_role = classify_box_role(px_w, px_h, aspect_ratio, edge_density);

            out.push(Proposal {
                bounds,
                edge_density,
                contrast,
                mean_rgb,
                aspect_ratio,
                estimated_role,
            });
        }
    }
}

/// One connected component of a mask: its bounding box (inclusive) and how many edge pixels
/// it holds.
#[derive(Debug, Clone, Copy)]
struct Component {
    min_x: usize,
    max_x: usize,
    min_y: usize,
    max_y: usize,
    edge_pixels: u32,
}

/// 8-connected components of `mask` (`w` x `h`), in the raster order of each component's first
/// pixel, with the count of `edge` pixels inside each.
fn dilated_components(mask: &[bool], edge: &[bool], w: usize, h: usize) -> Vec<Component> {
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }

    // Runs of set pixels, in raster order: (y, first x, last x, edge pixels).
    let mut runs: Vec<(usize, usize, usize, u32)> = Vec::new();
    let mut parent: Vec<usize> = Vec::new();
    let (mut prev_start, mut prev_end) = (0usize, 0usize);
    for y in 0..h {
        let row = &mask[y * w..(y + 1) * w];
        let erow = &edge[y * w..(y + 1) * w];
        let cur_start = runs.len();
        let mut p = prev_start;
        let mut x = 0usize;
        while x < w {
            if !row[x] {
                x += 1;
                continue;
            }
            let x0 = x;
            let mut edges = 0u32;
            while x < w && row[x] {
                edges += u32::from(erow[x]);
                x += 1;
            }
            let x1 = x - 1;
            let id = runs.len();
            runs.push((y, x0, x1, edges));
            parent.push(id);
            // Previous-row runs touching [x0 - 1, x1 + 1] are 8-connected to this one.
            while p < prev_end && runs[p].2 + 1 < x0 {
                p += 1;
            }
            let mut q = p;
            while q < prev_end && runs[q].1 <= x1 + 1 {
                // Union, keeping the smaller (earlier) run as the root.
                let a = find(&mut parent, id);
                let b = find(&mut parent, q);
                if a != b {
                    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
                    parent[hi] = lo;
                }
                q += 1;
            }
        }
        prev_start = cur_start;
        prev_end = runs.len();
    }

    // Each set's root is its first run in raster order, so roots in index order give the
    // components in the order of their first pixel.
    let mut slot = vec![usize::MAX; runs.len()];
    let mut comps: Vec<Component> = Vec::new();
    for i in 0..runs.len() {
        let root = find(&mut parent, i);
        let (y, x0, x1, edges) = runs[i];
        if root == i {
            slot[i] = comps.len();
            comps.push(Component {
                min_x: x0,
                max_x: x1,
                min_y: y,
                max_y: y,
                edge_pixels: edges,
            });
        } else {
            let c = &mut comps[slot[root]];
            c.min_x = c.min_x.min(x0);
            c.max_x = c.max_x.max(x1);
            c.max_y = c.max_y.max(y);
            c.edge_pixels += edges;
        }
    }
    comps
}

#[inline]
fn rect_mean(integral: &[f32], iw: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> f32 {
    if x1 <= x0 || y1 <= y0 {
        return 0.0;
    }
    let sum = integral[y1 * iw + x1] - integral[y0 * iw + x1] - integral[y1 * iw + x0]
        + integral[y0 * iw + x0];
    sum / (((x1 - x0) * (y1 - y0)) as f32)
}

fn sample_mean_rgb(frame: RawFrameView<'_>, bounds: BoundingBox) -> [f32; 3] {
    let x0 = (bounds.x as u32).min(frame.width - 1);
    let y0 = (bounds.y as u32).min(frame.height - 1);
    let x1 = (bounds.right() as u32).min(frame.width);
    let y1 = (bounds.bottom() as u32).min(frame.height);
    let step_x = ((x1 - x0) / 8).max(1);
    let step_y = ((y1 - y0) / 8).max(1);

    let mut r_sum = 0.0_f32;
    let mut g_sum = 0.0_f32;
    let mut b_sum = 0.0_f32;
    let mut count = 0u32;

    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let [r, g, b, _] = frame.rgba_at(x, y);
            r_sum += r as f32;
            g_sum += g as f32;
            b_sum += b as f32;
            count += 1;
            x += step_x;
        }
        y += step_y;
    }

    let denom = (count.max(1) as f32) * 255.0;
    [r_sum / denom, g_sum / denom, b_sum / denom]
}

fn classify_box_role(width: f32, height: f32, aspect_ratio: f32, edge_density: f32) -> ElementRole {
    if width >= 260.0 && height >= 160.0 {
        ElementRole::Container
    } else if (0.65..=1.5).contains(&aspect_ratio) && width <= 110.0 && height <= 110.0 {
        ElementRole::Icon
    } else if aspect_ratio > 3.2 && height <= 56.0 && edge_density < 0.75 {
        ElementRole::TextBox
    } else if (1.4..=6.0).contains(&aspect_ratio) && height <= 72.0 {
        ElementRole::Button
    } else {
        ElementRole::Unknown
    }
}

/// Words in a query that describe the action or the kind of control rather than its text:
/// "Open menu", "Home tab", "Close dialog", "Dark mode toggle". A label rarely contains them.
const QUERY_FILLER: &[&str] = &[
    "open", "click", "tap", "press", "select", "choose", "the", "a", "an", "to", "on", "button",
    "btn", "icon", "tab", "toggle", "switch", "checkbox", "slider", "field", "input", "textbox",
    "link", "dialog", "modal", "dropdown",
];

/// Control kinds whose text sits beside them rather than inside: a query naming one ("Dark
/// mode toggle") wants the control, not its label.
const LABELED_CONTROLS: &[&str] = &[
    "toggle", "switch", "checkbox", "slider", "field", "input", "textbox", "dropdown",
];

/// True if the query names a control whose label sits beside it (a toggle, checkbox, slider,
/// text field or dropdown), so a text label that matches it points at the control next to it.
pub fn query_names_labeled_control(query: &str) -> bool {
    normalize_tokens(query)
        .split(' ')
        .any(|t| LABELED_CONTROLS.contains(&t))
}

/// The most a label can score when its number contradicts the one asked for: below any
/// threshold that acts on a match.
const NUMBER_CONFLICT_CAP: f32 = 0.40;

/// The digits of `s` in order, each with whether it starts a run. An "o" touching a digit or a
/// colon is a zero the OCR misread ("5:OO PM").
fn digit_runs(s: &str) -> Vec<(char, bool)> {
    let cs: Vec<char> = s.chars().collect();
    let mut out: Vec<(char, bool)> = Vec::new();
    let mut in_run = false;
    for (i, &c) in cs.iter().enumerate() {
        let near = |j: Option<usize>| {
            j.and_then(|j| cs.get(j))
                .is_some_and(|n| n.is_ascii_digit() || *n == ':')
        };
        let zero = matches!(c, 'o' | 'O')
            && (near(i.checked_sub(1))
                || near(Some(i + 1))
                || (in_run && out.last().is_some_and(|d| d.0 == '0')));
        let d = if zero { '0' } else { c };
        if d.is_ascii_digit() {
            out.push((d, !in_run));
            in_run = true;
        } else {
            in_run = false;
        }
    }
    out
}

/// True when both texts hold a number and the numbers differ: "4:30 PM" and "2:30 PM", but not
/// "4:30 PM" and "430PM" (a lost colon) or "Fri 21" and "Fri 21, 7:00 PM" (more text).
fn numbers_conflict(query: &str, label: &str) -> bool {
    let (q, l) = (digit_runs(query), digit_runs(label));
    if q.is_empty() || l.is_empty() {
        return false;
    }
    // One holds the other, starting where a number starts ("2:30" is not inside "12:30").
    let holds = |big: &[(char, bool)], small: &[(char, bool)]| {
        big.windows(small.len())
            .any(|w| w[0].1 && w.iter().zip(small).all(|(a, b)| a.0 == b.0))
    };
    !(holds(&l, &q) || holds(&q, &l))
}

/// How well `label` matches `query`, from 0 to 1. A query that names the action or the kind
/// of control ("Open menu", "Home tab") is also scored without those words; that score is
/// lowered a little, so an exact match still wins.
pub fn fuzzy_match_score(query: &str, label: &str) -> f32 {
    let score = fuzzy_match_score_text(query, label);
    // One character apart is a typo in a word and a different answer in a number: "4:30 PM"
    // scored 0.85 on "2:30 PM", and the hand clicked it (calendar `2026-12-22_1056` t2).
    if numbers_conflict(query, label) {
        score.min(NUMBER_CONFLICT_CAP)
    } else {
        score
    }
}

fn fuzzy_match_score_text(query: &str, label: &str) -> f32 {
    let full = fuzzy_match_score_raw(query, label);
    let q_norm = normalize_tokens(query);
    let kept: Vec<&str> = q_norm
        .split(' ')
        .filter(|t| !t.is_empty() && !QUERY_FILLER.contains(t))
        .collect();
    let total = q_norm.split(' ').filter(|t| !t.is_empty()).count();
    if kept.is_empty() || kept.len() == total {
        return full;
    }
    let core = kept.join(" ");
    full.max(fuzzy_match_score_raw(&core, label) * 0.95)
}

fn fuzzy_match_score_raw(query: &str, label: &str) -> f32 {
    let q_norm = normalize_tokens(query);
    let l_norm = normalize_tokens(label);
    if q_norm.is_empty() || l_norm.is_empty() {
        return 0.0;
    }
    if q_norm == l_norm {
        return 1.0;
    }

    // Space-stripped exact match (e.g. "16384 mb" == "16384mb").
    let q_compact: String = q_norm.chars().filter(|&c| c != ' ').collect();
    let l_compact: String = l_norm.chars().filter(|&c| c != ' ').collect();
    if !q_compact.is_empty() && q_compact == l_compact {
        return 0.97;
    }

    let q_tokens: Vec<&str> = q_norm.split(' ').filter(|s| !s.is_empty()).collect();
    let l_tokens: Vec<&str> = l_norm.split(' ').filter(|s| !s.is_empty()).collect();

    // Exact token subset match (e.g. "chrome" in "google chrome" or "save" in "save draft").
    let mut matched_tokens = 0usize;
    let mut best_token_sum = 0.0_f32;
    for qt in &q_tokens {
        let mut best = 0.0_f32;
        for lt in &l_tokens {
            if qt == lt {
                best = 1.0;
                break;
            }
            let forward_sub =
                qt.len() >= 2 && lt.contains(qt) && (qt.len() >= 3 || qt.len() * 3 >= lt.len());
            let reverse_sub = lt.len() >= 4 && lt.len() * 3 >= qt.len() && qt.contains(lt);
            if forward_sub || reverse_sub {
                let ratio = (qt.len().min(lt.len()) as f32) / (qt.len().max(lt.len()) as f32);
                best = best.max(0.75 + 0.2 * ratio);
            } else {
                best = best.max(levenshtein_similarity(qt, lt));
            }
        }
        if best >= 0.99 {
            matched_tokens += 1;
        }
        best_token_sum += best;
    }

    let token_avg = best_token_sum / (q_tokens.len() as f32);
    if matched_tokens == q_tokens.len() {
        let len_ratio = (q_norm.len() as f32) / (l_norm.len().max(q_norm.len()) as f32);
        return (0.85 + 0.14 * len_ratio).clamp(0.0, 0.99);
    }

    let full_forward_sub = q_norm.len() >= 2 && l_norm.contains(&q_norm);
    let full_reverse_sub =
        l_norm.len() >= 4 && l_norm.len() * 3 >= q_norm.len() && q_norm.contains(&l_norm);
    let ratio = (q_norm.len().min(l_norm.len()) as f32) / (q_norm.len().max(l_norm.len()) as f32);
    if full_forward_sub {
        // The whole query appears inside the label ("save" in "save draft").
        return (0.78 + 0.18 * ratio).max(token_avg * 0.92).clamp(0.0, 0.98);
    }
    if full_reverse_sub {
        // The label is only part of the query: "WIKIPEDIA" for "Search Wikipedia" says nothing
        // about the "Search" part, so the score falls with the share of the query left unread.
        return (0.30 + 0.45 * ratio).max(token_avg * 0.80).clamp(0.0, 0.90);
    }

    let full_lev = levenshtein_similarity(&q_norm, &l_norm);
    full_lev.max(token_avg * 0.9).clamp(0.0, 0.95)
}

fn normalize_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_space = true;
    for ch in input.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn levenshtein_similarity(a: &str, b: &str) -> f32 {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();
    if m == 0 && n == 0 {
        return 1.0;
    }
    if m == 0 || n == 0 {
        return 0.0;
    }

    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];

    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = usize::from(a_chars[i - 1] != b_chars[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        core::mem::swap(&mut prev, &mut curr);
    }

    let dist = prev[n] as f32;
    let max_len = (m.max(n)) as f32;
    (1.0 - dist / max_len).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::RawFrame;

    fn draw_rect(frame: &mut RawFrame, x0: u32, y0: u32, w: u32, h: u32, color: [u8; 4]) {
        for y in y0..(y0 + h).min(frame.height) {
            for x in x0..(x0 + w).min(frame.width) {
                let idx = ((y as usize) * (frame.width as usize) + (x as usize)) * 4;
                frame.rgba[idx..idx + 4].copy_from_slice(&color);
            }
        }
    }

    #[test]
    fn tile_diff_gate_static_popup_and_arm_occlusion() {
        let mut gate = TileDiffGate::default();
        let mut base = RawFrame::solid(320, 240, [240, 240, 240, 255], 100);
        draw_rect(&mut base, 20, 20, 48, 48, [40, 120, 220, 255]);

        // Cold frame seeds baseline.
        let r0 = gate.evaluate(base.as_view());
        assert_eq!(r0.health, FrameHealth::Clear);
        assert_eq!(r0.dirty_regions.len(), 1);

        // Identical static frame -> 0 dirty regions.
        let r1 = gate.evaluate(base.as_view());
        assert_eq!(r1.health, FrameHealth::Clear);
        assert!(r1.dirty_regions.is_empty());
        assert_eq!(r1.changed_tile_ratio, 0.0);

        // Localized popup (64x48 = 4% area) -> 1 tight dirty region, Clear health.
        let mut with_popup = base.clone();
        draw_rect(&mut with_popup, 180, 100, 64, 48, [30, 160, 80, 255]);
        let r2 = gate.evaluate(with_popup.as_view());
        assert_eq!(r2.health, FrameHealth::Clear);
        assert_eq!(r2.dirty_regions.len(), 1);
        assert!(r2.dirty_regions[0].contains(200.0, 120.0));

        // Large robotic arm sweeping across >35% of frame -> FrameHealth::Occluded.
        let mut occluded = with_popup.clone();
        draw_rect(&mut occluded, 0, 0, 160, 200, [50, 50, 55, 255]);
        let r3 = gate.evaluate_pending(occluded.as_view(), 3);
        assert!(matches!(r3.health, FrameHealth::Occluded { coverage, .. } if coverage > 0.25));

        // The arm holds still. Perception did not commit the occluded frame, so the baseline is
        // still the clear one and the occlusion keeps being reported.
        let r4 = gate.evaluate_pending(occluded.as_view(), 4);
        assert!(matches!(r4.health, FrameHealth::Occluded { .. }));

        // The arm leaves: back to the baseline, nothing changed.
        let r5 = gate.evaluate_pending(with_popup.as_view(), 5);
        assert_eq!(r5.health, FrameHealth::Clear);
        assert!(r5.dirty_regions.is_empty());
    }

    #[test]
    fn tile_diff_gate_large_textured_dialog_is_not_occlusion() {
        let mut gate = TileDiffGate::default();
        let base = RawFrame::solid(320, 240, [240, 240, 240, 255], 100);
        gate.evaluate(base.as_view());

        // A big dialog with text-like stripes, covering 40% of the frame.
        let mut dialog = base.clone();
        draw_rect(&mut dialog, 40, 30, 240, 150, [255, 255, 255, 255]);
        let mut y = 40;
        while y < 170 {
            let mut x = 50;
            while x < 270 {
                draw_rect(&mut dialog, x, y, 2, 8, [20, 20, 20, 255]);
                x += 5;
            }
            y += 14;
        }
        let r = gate.evaluate(dialog.as_view());
        assert!(r.changed_tile_ratio > 0.25);
        assert_eq!(r.health, FrameHealth::Clear);
    }

    #[test]
    fn modal_scrim_with_sharp_dialog_is_clear() {
        let mut gate = TileDiffGate::default();
        // Rich textured background so prev_edge is high across the whole frame.
        let mut base = RawFrame::solid(320, 240, [240, 240, 240, 255], 100);
        for y in (10..230).step_by(12) {
            for x in (10..310).step_by(8) {
                draw_rect(&mut base, x, y, 3, 6, [60, 60, 60, 255]);
            }
        }
        gate.evaluate(base.as_view());

        // Modal scrim dims the entire frame (touching borders), but a crisp dialog sits in the center.
        let mut modal = RawFrame::solid(320, 240, [80, 80, 80, 255], 101);
        draw_rect(&mut modal, 80, 50, 160, 140, [255, 255, 255, 255]);
        for y in (70..170).step_by(14) {
            for x in (96..224).step_by(6) {
                draw_rect(&mut modal, x, y, 3, 8, [15, 15, 15, 255]);
            }
        }
        let r = gate.evaluate_pending(modal.as_view(), 2);
        assert_eq!(r.health, FrameHealth::Clear);
        assert_eq!(r.occlusion_coverage, 0.0);
    }

    #[test]
    fn a_digit_swapped_inside_one_tile_is_dirty() {
        // A stepper's "1" becoming "2": the same amount of ink, moved within one tile. The
        // tile's mean luma and edge energy hardly change; one 8x8 sub-block does.
        let mut gate = TileDiffGate::default();
        let ink = [230, 230, 230, 255];
        let mut one = RawFrame::solid(320, 240, [24, 36, 60, 255], 100);
        draw_rect(&mut one, 140, 100, 2, 12, ink); // "1": a stroke at the left of the cell
        draw_rect(&mut one, 146, 100, 2, 12, ink);
        gate.evaluate(one.as_view());
        let mut two = RawFrame::solid(320, 240, [24, 36, 60, 255], 100);
        draw_rect(&mut two, 140, 100, 8, 2, ink); // "2": top bar and bottom bar instead
        draw_rect(&mut two, 140, 110, 8, 2, ink);
        let r = gate.evaluate(two.as_view());
        assert_eq!(r.dirty_regions.len(), 1, "{:?}", r.dirty_regions);
        // And the same frame again is clean.
        let again = gate.evaluate(two.as_view());
        assert!(again.dirty_regions.is_empty());
    }

    #[test]
    fn tile_diff_gate_uncommitted_change_stays_dirty() {
        let mut gate = TileDiffGate::default();
        let base = RawFrame::solid(320, 240, [240, 240, 240, 255], 100);
        gate.evaluate(base.as_view());
        let mut changed = base.clone();
        draw_rect(&mut changed, 100, 100, 40, 20, [20, 90, 200, 255]);

        let first = gate.evaluate_pending(changed.as_view(), 7);
        assert_eq!(first.dirty_regions.len(), 1);
        // Not committed: the next look at the same frame still reports the change.
        let again = gate.evaluate_pending(changed.as_view(), 8);
        assert_eq!(again.dirty_regions.len(), 1);
        // A stale token does not commit.
        assert!(!gate.commit_pending(7));
        assert!(gate.commit_pending(8));
        let after = gate.evaluate_pending(changed.as_view(), 9);
        assert!(after.dirty_regions.is_empty());
    }

    #[test]
    fn classical_proposer_finds_synthetic_ui_buttons_and_icons() {
        let mut frame = RawFrame::solid(320, 240, [245, 245, 245, 255], 100);
        // Square icon
        draw_rect(&mut frame, 30, 30, 48, 48, [220, 60, 50, 255]);
        // Wide button
        draw_rect(&mut frame, 140, 120, 110, 36, [30, 110, 230, 255]);

        let proposer = ClassicalProposer::default();
        let proposals = proposer.propose(frame.as_view(), None);

        assert!(
            proposals
                .iter()
                .any(|p| p.bounds.contains(54.0, 54.0) && p.estimated_role == ElementRole::Icon),
            "expected icon proposal, got: {proposals:?}"
        );
        assert!(
            proposals.iter().any(|p| p.bounds.contains(195.0, 138.0) && p.estimated_role == ElementRole::Button),
            "expected button proposal, got: {proposals:?}"
        );
    }

    #[test]
    fn fuzzy_match_scores_exact_substring_and_typos() {
        assert_eq!(fuzzy_match_score("Save", "  save  "), 1.0);
        assert!((fuzzy_match_score("16384 MB", "16384MB") - 0.97).abs() < 1e-5);
        let sub = fuzzy_match_score("chrome", "Google Chrome");
        assert!(sub > 0.85, "expected > 0.85, got {sub}");
        let typo = fuzzy_match_score("Chrom", "Chrome");
        assert!(typo > 0.75, "expected > 0.75, got {typo}");
        assert!(fuzzy_match_score("Settings", "Calculator") < 0.35);
        // Single-character OCR noise tokens must not reverse-match multi-letter queries!
        assert!(fuzzy_match_score("Save", "s") < 0.35);
        assert!(fuzzy_match_score("Comments", "o") < 0.35);
        assert!(fuzzy_match_score("Discord", "d") < 0.35);
        // A label covering only part of the query must not look like a confident match.
        let partial = fuzzy_match_score("Search Wikipedia", "WIKIPEDIA");
        assert!(partial < 0.62, "expected < 0.62, got {partial}");
        assert!(fuzzy_match_score("Search Wikipedia", "Search Wikipedia") > 0.99);

        // Action and control-kind words in the query don't have to be in the label.
        for (q, l) in [
            ("Open menu", "Menu"),
            ("Home tab", "Home"),
            ("Close dialog", "Close"),
            ("Dark mode toggle", "Dark mode"),
        ] {
            let s = fuzzy_match_score(q, l);
            assert!(s >= 0.85, "{q} vs {l}: {s}");
        }
        // ...but they still lose to a label that has them, and content words still count.
        assert!(fuzzy_match_score("Home tab", "Home tab") > fuzzy_match_score("Home tab", "Home"));
        assert!(fuzzy_match_score("Search Wikipedia", "WIKIPEDIA") < 0.62);
        assert!(fuzzy_match_score("Open settings", "Open") < 0.62);
    }

    #[test]
    fn a_different_number_is_not_a_near_match() {
        for (q, l) in [
            ("4:30 PM", "2:30 PM"),
            ("5:30 PM", "2:30PM"),
            ("2:30 PM", "12:30 PM"),
            ("NW-503373", "NW-503873"),
            ("$224.00", "$241.00"),
        ] {
            assert!(fuzzy_match_score(q, l) <= NUMBER_CONFLICT_CAP, "{q} vs {l}");
        }
        for (q, l) in [
            ("4:30 PM", "430PM"),
            ("5:00 PM", "5:OO PM"),
            ("Fri 21", "Fri 21, 7:00 PM"),
            ("Inbox", "Inbox 4"),
        ] {
            // the same number, so the cap stays off (the text score itself is unchanged)
            assert!(!numbers_conflict(q, l), "{q} vs {l}");
            assert_eq!(fuzzy_match_score(q, l), fuzzy_match_score_text(q, l));
        }
    }
}
