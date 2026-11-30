use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

use crate::contracts::{BoundingBox, ElementRole, RawFrameView};
use crate::math::{ceilf, floorf, sqrtf};

pub const PATCH_SIZE: usize = 32;
pub const PATCH_LEN: usize = PATCH_SIZE * PATCH_SIZE;
pub const DEFAULT_MAX_ENTRIES: usize = 128;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VisualPatch {
    pub luma_norm: Vec<f32>,
    pub mean_rgb: [f32; 3],
    pub std_rgb: [f32; 3],
    pub aspect_ratio: f32,
    pub has_variance: bool,
}

impl VisualPatch {
    pub fn extract(frame: RawFrameView<'_>, bounds: BoundingBox) -> Option<Self> {
        let clamped = bounds.clamp_to_frame(frame.width, frame.height)?;
        if clamped.width < 2.0 || clamped.height < 2.0 {
            return None;
        }

        let mut luma = vec![0.0_f32; PATCH_LEN];
        let mut r_sum = 0.0_f32;
        let mut g_sum = 0.0_f32;
        let mut b_sum = 0.0_f32;
        let mut r_sq = 0.0_f32;
        let mut g_sq = 0.0_f32;
        let mut b_sq = 0.0_f32;
        let mut luma_sum = 0.0_f32;

        let max_x = (frame.width - 1) as f32;
        let max_y = (frame.height - 1) as f32;

        for py in 0..PATCH_SIZE {
            let v = ((py as f32) + 0.5) / (PATCH_SIZE as f32);
            let sy = (clamped.y + v * clamped.height).clamp(0.0, max_y);
            let y0 = floorf(sy) as u32;
            let y1 = (y0 + 1).min(frame.height - 1);
            let wy = sy - (y0 as f32);

            for px in 0..PATCH_SIZE {
                let u = ((px as f32) + 0.5) / (PATCH_SIZE as f32);
                let sx = (clamped.x + u * clamped.width).clamp(0.0, max_x);
                let x0 = floorf(sx) as u32;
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

                let r = (c00[0] as f32) * w00
                    + (c10[0] as f32) * w10
                    + (c01[0] as f32) * w01
                    + (c11[0] as f32) * w11;
                let g = (c00[1] as f32) * w00
                    + (c10[1] as f32) * w10
                    + (c01[1] as f32) * w01
                    + (c11[1] as f32) * w11;
                let b = (c00[2] as f32) * w00
                    + (c10[2] as f32) * w10
                    + (c01[2] as f32) * w01
                    + (c11[2] as f32) * w11;

                let y_val = 0.299 * r + 0.587 * g + 0.114 * b;
                luma[py * PATCH_SIZE + px] = y_val;
                luma_sum += y_val;

                let rn = r / 255.0;
                let gn = g / 255.0;
                let bn = b / 255.0;
                r_sum += rn;
                g_sum += gn;
                b_sum += bn;
                r_sq += rn * rn;
                g_sq += gn * gn;
                b_sq += bn * bn;
            }
        }

        let n = PATCH_LEN as f32;
        let mean_luma = luma_sum / n;
        let mut norm_sq = 0.0_f32;
        for val in &mut luma {
            *val -= mean_luma;
            norm_sq += (*val) * (*val);
        }

        let norm = sqrtf(norm_sq);
        let has_variance = norm > 1e-3;
        if has_variance {
            let inv = 1.0 / norm;
            for val in &mut luma {
                *val *= inv;
            }
        } else {
            luma.fill(0.0);
        }

        let mr = r_sum / n;
        let mg = g_sum / n;
        let mb = b_sum / n;
        let sr = sqrtf((r_sq / n - mr * mr).max(0.0));
        let sg = sqrtf((g_sq / n - mg * mg).max(0.0));
        let sb = sqrtf((b_sq / n - mb * mb).max(0.0));

        Some(Self {
            luma_norm: luma,
            mean_rgb: [mr, mg, mb],
            std_rgb: [sr, sg, sb],
            aspect_ratio: clamped.width / clamped.height,
            has_variance,
        })
    }

    pub fn ncc(&self, other: &Self) -> f32 {
        if !self.has_variance || !other.has_variance {
            return 0.0;
        }
        if self.luma_norm.len() != PATCH_LEN || other.luma_norm.len() != PATCH_LEN {
            return 0.0;
        }
        let mut dot = 0.0_f32;
        for (a, b) in self.luma_norm.iter().zip(other.luma_norm.iter()) {
            dot += a * b;
        }
        dot.clamp(-1.0, 1.0)
    }

    pub fn color_similarity(&self, other: &Self) -> f32 {
        let dr = self.mean_rgb[0] - other.mean_rgb[0];
        let dg = self.mean_rgb[1] - other.mean_rgb[1];
        let db = self.mean_rgb[2] - other.mean_rgb[2];
        let dsr = self.std_rgb[0] - other.std_rgb[0];
        let dsg = self.std_rgb[1] - other.std_rgb[1];
        let dsb = self.std_rgb[2] - other.std_rgb[2];

        let mean_dist = sqrtf(dr * dr + dg * dg + db * db) / sqrtf(3.0);
        let std_dist = sqrtf(dsr * dsr + dsg * dsg + dsb * dsb) / sqrtf(3.0);
        (1.0 - (0.75 * mean_dist + 0.25 * std_dist)).clamp(0.0, 1.0)
    }
}

fn default_unknown_role() -> ElementRole {
    ElementRole::Unknown
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryEntry {
    pub key: String,
    pub patch: VisualPatch,
    pub last_bounds: BoundingBox,
    #[serde(default = "default_unknown_role")]
    pub role: ElementRole,
    pub label: Option<String>,
    pub last_used_tick: u64,
    pub hits: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryMatch {
    pub bounds: BoundingBox,
    pub ncc_score: f32,
    pub color_similarity: f32,
    pub combined_score: f32,
    pub spatial_distance_norm: f32,
    pub role: ElementRole,
    pub label: Option<String>,
    pub from_local_search: bool,
}

#[derive(Debug, Clone)]
pub struct VisualMemory {
    max_entries: usize,
    tick: u64,
    entries: BTreeMap<String, MemoryEntry>,
}

impl Default for VisualMemory {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_ENTRIES)
    }
}

impl VisualMemory {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.clamp(1, DEFAULT_MAX_ENTRIES),
            tick: 0,
            entries: BTreeMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn remove(&mut self, query: &str) -> bool {
        let key = normalize_key(query);
        self.entries.remove(&key).is_some()
    }

    pub fn get(&self, query: &str) -> Option<&MemoryEntry> {
        let key = normalize_key(query);
        self.entries.get(&key)
    }

    pub fn export_entries(&self) -> Vec<MemoryEntry> {
        self.entries.values().cloned().collect()
    }

    pub fn import_entries(&mut self, entries: Vec<MemoryEntry>) {
        for mut entry in entries {
            let key = normalize_key(&entry.key);
            if key.is_empty() || entry.patch.luma_norm.len() != PATCH_LEN {
                continue;
            }
            entry.key = key.clone();
            if entry.last_used_tick > self.tick {
                self.tick = entry.last_used_tick;
            }
            if !self.entries.contains_key(&key) && self.entries.len() >= self.max_entries {
                self.evict_lru();
            }
            self.entries.insert(key, entry);
        }
    }

    pub fn remember(
        &mut self,
        query: &str,
        frame: RawFrameView<'_>,
        bounds: BoundingBox,
        role: ElementRole,
        label: Option<String>,
    ) -> bool {
        let key = normalize_key(query);
        if key.is_empty() {
            return false;
        }
        let Some(patch) = VisualPatch::extract(frame, bounds) else {
            return false;
        };

        self.tick = self.tick.saturating_add(1);
        let current_tick = self.tick;

        if let Some(existing) = self.entries.get_mut(&key) {
            existing.patch = patch;
            existing.last_bounds = bounds;
            existing.role = role;
            existing.label = label;
            existing.last_used_tick = current_tick;
            existing.hits = existing.hits.saturating_add(1);
            return true;
        }

        if self.entries.len() >= self.max_entries {
            self.evict_lru();
        }

        self.entries.insert(
            key.clone(),
            MemoryEntry {
                key,
                patch,
                last_bounds: bounds,
                role,
                label,
                last_used_tick: current_tick,
                hits: 1,
            },
        );
        true
    }

    pub fn remember_with_role(
        &mut self,
        query: &str,
        frame: RawFrameView<'_>,
        bounds: BoundingBox,
        role: Option<ElementRole>,
        label: Option<String>,
    ) -> bool {
        self.remember(
            query,
            frame,
            bounds,
            role.unwrap_or(ElementRole::Unknown),
            label,
        )
    }

    pub fn locate(
        &mut self,
        query: &str,
        frame: RawFrameView<'_>,
        top_k: usize,
    ) -> Vec<MemoryMatch> {
        self.locate_with_role(query, frame, top_k, None)
    }

    pub fn locate_with_role(
        &mut self,
        query: &str,
        frame: RawFrameView<'_>,
        top_k: usize,
        role_hint: Option<ElementRole>,
    ) -> Vec<MemoryMatch> {
        if top_k == 0 {
            return Vec::new();
        }
        let key = normalize_key(query);
        if key.is_empty() {
            return Vec::new();
        }

        self.tick = self.tick.saturating_add(1);
        let current_tick = self.tick;

        let Some(entry_snapshot) = self.entries.get_mut(&key).and_then(|entry| {
            if let Some(hint) = role_hint {
                if entry.role != hint {
                    return None;
                }
            }
            entry.last_used_tick = current_tick;
            Some(entry.clone())
        }) else {
            return Vec::new();
        };

        let w = entry_snapshot.last_bounds.width;
        let h = entry_snapshot.last_bounds.height;
        if w > (frame.width as f32) || h > (frame.height as f32) {
            return Vec::new();
        }

        let mut candidates = Vec::new();

        // Phase 1: Fast local search window around last known position (+/- 48 px).
        let local_radius = 48.0_f32;
        let lx0 = (entry_snapshot.last_bounds.x - local_radius).max(0.0);
        let ly0 = (entry_snapshot.last_bounds.y - local_radius).max(0.0);
        let lx1 = (entry_snapshot.last_bounds.x + local_radius).min((frame.width as f32) - w);
        let ly1 = (entry_snapshot.last_bounds.y + local_radius).min((frame.height as f32) - h);

        if lx1 >= lx0 && ly1 >= ly0 {
            let local_best = search_region(
                frame,
                &entry_snapshot,
                lx0,
                ly0,
                lx1,
                ly1,
                4.0,
                true,
                top_k.max(2),
            );
            candidates.extend(local_best);
        }

        let best_local_score = candidates
            .first()
            .map(|m| m.combined_score)
            .unwrap_or(0.0);

        // Phase 2: Full-frame strided NCC fallback when icon/window moved OR to check for twin icons.
        // Fast path: a strong local hit near the last known position skips the full-frame scan.
        let needs_global = best_local_score < 0.88;
        if needs_global {
            let stride = ((w.min(h) * 0.25).clamp(4.0, 16.0)) as u32 as f32;
            let global_hits = search_region(
                frame,
                &entry_snapshot,
                0.0,
                0.0,
                (frame.width as f32) - w,
                (frame.height as f32) - h,
                stride,
                false,
                top_k.max(4),
            );
            candidates.extend(global_hits);
        }

        candidates.sort_by(|a, b| b.combined_score.total_cmp(&a.combined_score));

        // Spatial NMS (IoU > 0.45) to keep distinct peak locations (e.g., twin icons).
        let mut kept: Vec<MemoryMatch> = Vec::new();
        for cand in candidates {
            if cand.combined_score < 0.35 {
                break;
            }
            if !kept.iter().any(|k| k.bounds.iou(&cand.bounds) > 0.45) {
                kept.push(cand);
                if kept.len() >= top_k {
                    break;
                }
            }
        }

        // Drop weak secondary ghosts: keep only matches that are strong and close to the top score.
        if let Some(top_score) = kept.first().map(|m| m.combined_score) {
            kept.retain(|m| m.combined_score >= 0.78 && m.combined_score >= top_score - 0.12);
        }

        // Update cached position when we have a single unambiguous strong match.
        if let Some(best) = kept.first() {
            let margin = if kept.len() >= 2 {
                best.combined_score - kept[1].combined_score
            } else {
                best.combined_score
            };
            if best.combined_score >= 0.82 && margin >= 0.12 {
                if let Some(entry) = self.entries.get_mut(&key) {
                    entry.last_bounds = best.bounds;
                    entry.hits = entry.hits.saturating_add(1);
                }
            }
        }

        kept
    }

    fn evict_lru(&mut self) {
        let oldest_key = self
            .entries
            .iter()
            .min_by_key(|(_, entry)| entry.last_used_tick)
            .map(|(k, _)| k.clone());
        if let Some(key) = oldest_key {
            self.entries.remove(&key);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn search_region(
    frame: RawFrameView<'_>,
    entry: &MemoryEntry,
    x_min: f32,
    y_min: f32,
    x_max: f32,
    y_max: f32,
    stride: f32,
    from_local: bool,
    top_k: usize,
) -> Vec<MemoryMatch> {
    let w = entry.last_bounds.width;
    let h = entry.last_bounds.height;
    let step = stride.max(1.0);
    let diag = sqrtf((frame.width as f32) * (frame.width as f32) + (frame.height as f32) * (frame.height as f32))
        .max(1.0);
    let (prev_cx, prev_cy) = entry.last_bounds.center();

    let mut coarse: Vec<(f32, f32, f32)> = Vec::new();
    let mut y = y_min;
    while y <= y_max {
        let mut x = x_min;
        while x <= x_max {
            if let Ok(bounds) = BoundingBox::new(x, y, w, h) {
                if let Some(score) = quick_score(frame, &entry.patch, bounds) {
                    if score >= 0.35 {
                        coarse.push((score, x, y));
                    }
                }
            }
            x += step;
        }
        y += step;
    }

    // Ensure the exact prior coordinate is always probed during local search.
    if from_local {
        let px = entry.last_bounds.x.clamp(x_min, x_max);
        let py = entry.last_bounds.y.clamp(y_min, y_max);
        if let Ok(bounds) = BoundingBox::new(px, py, w, h) {
            if let Some(score) = quick_score(frame, &entry.patch, bounds) {
                coarse.push((score, px, py));
            }
        }
    }

    coarse.sort_by(|a, b| b.0.total_cmp(&a.0));

    // Keep spatially separated coarse peaks before fine refinement.
    let mut peaks: Vec<(f32, f32)> = Vec::new();
    for &(_, cx, cy) in &coarse {
        if let Ok(cand_box) = BoundingBox::new(cx, cy, w, h) {
            if !peaks.iter().any(|&(px, py)| {
                BoundingBox::new(px, py, w, h)
                    .map(|b| b.iou(&cand_box) > 0.35)
                    .unwrap_or(false)
            }) {
                peaks.push((cx, cy));
                if peaks.len() >= top_k.max(8) {
                    break;
                }
            }
        }
    }

    // Fine 1-pixel refinement around each coarse peak (covers full half-stride midpoint + 1px margin).
    let fine_radius = ceilf(step * 0.5 + 1.0);
    let mut refined = Vec::new();
    for (px, py) in peaks {
        let mut best_match: Option<MemoryMatch> = None;
        let fy0 = (py - fine_radius).max(0.0);
        let fy1 = (py + fine_radius).min((frame.height as f32) - h);
        let fx0 = (px - fine_radius).max(0.0);
        let fx1 = (px + fine_radius).min((frame.width as f32) - w);

        let mut fy = fy0;
        while fy <= fy1 {
            let mut fx = fx0;
            while fx <= fx1 {
                if let Ok(bounds) = BoundingBox::new(fx, fy, w, h) {
                    if let Some(patch) = VisualPatch::extract(frame, bounds) {
                        let ncc = entry.patch.ncc(&patch);
                        let color = entry.patch.color_similarity(&patch);
                        let combined = combine_patch_scores(entry.patch.has_variance, ncc, color);
                        let (cx, cy) = bounds.center();
                        let dist = sqrtf((cx - prev_cx) * (cx - prev_cx) + (cy - prev_cy) * (cy - prev_cy));
                        let dist_norm = (dist / diag).clamp(0.0, 1.0);

                        let is_better = best_match
                            .as_ref()
                            .map(|b| combined > b.combined_score)
                            .unwrap_or(true);
                        if is_better {
                            best_match = Some(MemoryMatch {
                                bounds,
                                ncc_score: ncc.max(0.0),
                                color_similarity: color,
                                combined_score: combined,
                                spatial_distance_norm: dist_norm,
                                role: entry.role,
                                label: entry.label.clone(),
                                from_local_search: from_local,
                            });
                        }
                    }
                }
                fx += 1.0;
            }
            fy += 1.0;
        }
        if let Some(m) = best_match {
            refined.push(m);
        }
    }

    refined.sort_by(|a, b| b.combined_score.total_cmp(&a.combined_score));
    refined
}

fn quick_score(frame: RawFrameView<'_>, target: &VisualPatch, bounds: BoundingBox) -> Option<f32> {
    // Fast 8x8 sub-sampled color & luma pre-filter before full 32x32 refinement.
    let clamped = bounds.clamp_to_frame(frame.width, frame.height)?;
    let mut r_sum = 0.0_f32;
    let mut g_sum = 0.0_f32;
    let mut b_sum = 0.0_f32;
    let mut count = 0u32;

    for gy in 0..8u32 {
        let sy = (clamped.y + ((gy as f32 + 0.5) / 8.0) * clamped.height)
            .clamp(0.0, (frame.height - 1) as f32) as u32;
        for gx in 0..8u32 {
            let sx = (clamped.x + ((gx as f32 + 0.5) / 8.0) * clamped.width)
                .clamp(0.0, (frame.width - 1) as f32) as u32;
            let [r, g, b, _] = frame.rgba_at(sx, sy);
            r_sum += r as f32;
            g_sum += g as f32;
            b_sum += b as f32;
            count += 1;
        }
    }

    let denom = (count.max(1) as f32) * 255.0;
    let mr = r_sum / denom;
    let mg = g_sum / denom;
    let mb = b_sum / denom;
    let dr = mr - target.mean_rgb[0];
    let dg = mg - target.mean_rgb[1];
    let db = mb - target.mean_rgb[2];
    let color_sim = (1.0 - sqrtf(dr * dr + dg * dg + db * db) / sqrtf(3.0)).clamp(0.0, 1.0);
    if color_sim < 0.60 {
        return Some(color_sim * 0.4);
    }

    let patch = VisualPatch::extract(frame, clamped)?;
    let ncc = target.ncc(&patch);
    let exact_color = target.color_similarity(&patch);
    if target.has_variance {
        Some((0.50 * ncc.max(0.0) + 0.50 * exact_color).clamp(0.0, 1.0))
    } else {
        Some((0.85 * exact_color).clamp(0.0, 1.0))
    }
}

#[inline]
fn combine_patch_scores(has_variance: bool, ncc: f32, color_sim: f32) -> f32 {
    if has_variance {
        (0.72 * ncc.max(0.0) + 0.28 * color_sim).clamp(0.0, 1.0)
    } else {
        (0.85 * color_sim).clamp(0.0, 1.0)
    }
}

fn normalize_key(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    let mut last_space = true;
    for ch in query.chars() {
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            last_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::RawFrame;

    fn draw_chrome_like_icon(frame: &mut RawFrame, x0: u32, y0: u32, size: u32) {
        let half = size / 2;
        for dy in 0..size {
            for dx in 0..size {
                let x = x0 + dx;
                let y = y0 + dy;
                if x >= frame.width || y >= frame.height {
                    continue;
                }
                let color = if dx > size / 4
                    && dx < (3 * size) / 4
                    && dy > size / 4
                    && dy < (3 * size) / 4
                {
                    [45, 130, 235, 255] // blue center
                } else if dy < half {
                    [230, 65, 55, 255] // red top
                } else if dx < half {
                    [55, 175, 85, 255] // green bottom-left
                } else {
                    [245, 195, 45, 255] // yellow bottom-right
                };
                let idx = ((y as usize) * (frame.width as usize) + (x as usize)) * 4;
                frame.rgba[idx..idx + 4].copy_from_slice(&color);
            }
        }
    }

    #[test]
    fn visual_memory_relocates_moved_icon_via_full_frame_ncc() {
        let mut frame1 = RawFrame::solid(320, 240, [240, 240, 242, 255], 100);
        draw_chrome_like_icon(&mut frame1, 24, 24, 32);

        let mut memory = VisualMemory::default();
        let initial_bounds = BoundingBox::new(24.0, 24.0, 32.0, 32.0).unwrap();
        assert!(memory.remember(
            "Google Chrome",
            frame1.as_view(),
            initial_bounds,
            ElementRole::Icon,
            Some(String::from("Google Chrome")),
        ));

        // Move the Chrome icon across the desktop (far outside +/- 48px local window).
        let mut frame2 = RawFrame::solid(320, 240, [240, 240, 242, 255], 200);
        draw_chrome_like_icon(&mut frame2, 220, 160, 32);

        let matches = memory.locate("  google   chrome ", frame2.as_view(), 2);
        assert!(!matches.is_empty());
        let top = &matches[0];
        assert!(top.ncc_score > 0.90, "expected ncc > 0.90, got {}", top.ncc_score);
        assert!(top.combined_score > 0.90);
        assert!((top.bounds.x - 220.0).abs() <= 2.0, "got x={}", top.bounds.x);
        assert!((top.bounds.y - 160.0).abs() <= 2.0, "got y={}", top.bounds.y);
    }

    #[test]
    fn visual_memory_enforces_lru_capacity_bound() {
        let mut frame = RawFrame::solid(128, 128, [230, 230, 230, 255], 100);
        draw_chrome_like_icon(&mut frame, 16, 16, 32);
        let bounds = BoundingBox::new(16.0, 16.0, 32.0, 32.0).unwrap();

        let mut memory = VisualMemory::new(2);
        memory.remember("a", frame.as_view(), bounds, ElementRole::Icon, None);
        memory.remember("b", frame.as_view(), bounds, ElementRole::Icon, None);
        // Touch "a" so "b" becomes LRU.
        let _ = memory.locate("a", frame.as_view(), 1);
        memory.remember("c", frame.as_view(), bounds, ElementRole::Icon, None);

        assert_eq!(memory.len(), 2);
        assert!(memory.get("a").is_some());
        assert!(memory.get("b").is_none());
        assert!(memory.get("c").is_some());
    }

    #[test]
    fn visual_memory_export_and_import_round_trip() {
        let mut frame = RawFrame::solid(160, 120, [240, 240, 242, 255], 100);
        draw_chrome_like_icon(&mut frame, 32, 28, 32);
        let bounds = BoundingBox::new(32.0, 28.0, 32.0, 32.0).unwrap();

        let mut src = VisualMemory::default();
        assert!(src.remember(
            "Minimize",
            frame.as_view(),
            bounds,
            ElementRole::Icon,
            Some(String::from("Minimize")),
        ));

        let exported = src.export_entries();
        assert_eq!(exported.len(), 1);

        let mut dst = VisualMemory::default();
        dst.import_entries(exported);
        assert_eq!(dst.len(), 1);
        let hits = dst.locate("minimize", frame.as_view(), 1);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].ncc_score > 0.95);
    }
}
