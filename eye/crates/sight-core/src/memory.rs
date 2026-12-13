use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

use crate::contracts::{BoundingBox, ElementRole, RawFrameView};
use crate::math::{ceilf, floorf, sqrtf};

pub const PATCH_SIZE: usize = 32;
pub const PATCH_LEN: usize = PATCH_SIZE * PATCH_SIZE;
pub const DEFAULT_MAX_ENTRIES: usize = 128;
/// Most looks kept per label by [`VisualMemory::remember_variant`].
pub const MAX_VARIANTS_PER_LABEL: usize = 4;
/// Patches whose luma standard deviation (0..255) is below this are flat colour. Matching
/// them by colour alone hits any same-coloured area, so they are never remembered.
pub const MIN_PATCH_LUMA_STD: f32 = 4.0;
/// Separates a label from its variant number in internal keys. Not whitespace, so
/// `normalize_key` never produces it from a query.
const VARIANT_SEP: char = '\u{1f}';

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
        let mut patch = Self {
            luma_norm: vec![0.0_f32; PATCH_LEN],
            mean_rgb: [0.0; 3],
            std_rgb: [0.0; 3],
            aspect_ratio: 0.0,
            has_variance: false,
        };
        patch.extract_into(frame, bounds).then_some(patch)
    }

    /// [`Self::extract`] into an existing patch, reusing its buffer. Returns false (leaving the
    /// patch in an unspecified state) where `extract` returns `None`.
    fn extract_into(&mut self, frame: RawFrameView<'_>, bounds: BoundingBox) -> bool {
        let Some(clamped) = bounds.clamp_to_frame(frame.width, frame.height) else {
            return false;
        };
        if clamped.width < 2.0 || clamped.height < 2.0 {
            return false;
        }

        self.luma_norm.resize(PATCH_LEN, 0.0);
        let luma = &mut self.luma_norm[..PATCH_LEN];
        let mut r_sum = 0.0_f32;
        let mut g_sum = 0.0_f32;
        let mut b_sum = 0.0_f32;
        let mut r_sq = 0.0_f32;
        let mut g_sq = 0.0_f32;
        let mut b_sq = 0.0_f32;
        let mut luma_sum = 0.0_f32;

        let max_x = (frame.width - 1) as f32;
        let max_y = (frame.height - 1) as f32;
        let stride = frame.width as usize * 4;

        // Horizontal sample positions are the same on every row: byte offsets of the left and
        // right neighbours, and the blend weight.
        let mut cols = [(0_usize, 0_usize, 0.0_f32); PATCH_SIZE];
        for (px, col) in cols.iter_mut().enumerate() {
            let u = ((px as f32) + 0.5) / (PATCH_SIZE as f32);
            let sx = (clamped.x + u * clamped.width).clamp(0.0, max_x);
            let x0 = floorf(sx) as u32;
            let x1 = (x0 + 1).min(frame.width - 1);
            let wx = sx - (x0 as f32);
            *col = (x0 as usize * 4, x1 as usize * 4, wx);
        }

        for (py, luma_row) in luma.as_chunks_mut::<PATCH_SIZE>().0.iter_mut().enumerate() {
            let v = ((py as f32) + 0.5) / (PATCH_SIZE as f32);
            let sy = (clamped.y + v * clamped.height).clamp(0.0, max_y);
            let y0 = floorf(sy) as u32;
            let y1 = (y0 + 1).min(frame.height - 1);
            let wy = sy - (y0 as f32);
            let row0 = &frame.rgba[y0 as usize * stride..(y0 as usize + 1) * stride];
            let row1 = &frame.rgba[y1 as usize * stride..(y1 as usize + 1) * stride];

            for (&(o0, o1, wx), out) in cols.iter().zip(luma_row.iter_mut()) {
                let c00 = &row0[o0..o0 + 3];
                let c10 = &row0[o1..o1 + 3];
                let c01 = &row1[o0..o0 + 3];
                let c11 = &row1[o1..o1 + 3];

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
                *out = y_val;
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
        for val in luma.iter_mut() {
            *val -= mean_luma;
            norm_sq += (*val) * (*val);
        }

        let norm = sqrtf(norm_sq);
        let luma_std = sqrtf(norm_sq / n);
        let has_variance = norm > 1e-3;
        if has_variance {
            let inv = 1.0 / norm;
            for val in luma.iter_mut() {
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

        self.mean_rgb = [mr, mg, mb];
        self.std_rgb = [sr, sg, sb];
        self.aspect_ratio = clamped.width / clamped.height;
        self.has_variance = has_variance && luma_std >= 0.5;
        true
    }

    /// True when the patch has enough luma texture to be matched by shape, not colour alone.
    pub fn is_distinctive(&self) -> bool {
        if !self.has_variance {
            return false;
        }
        let [r, g, b] = self.std_rgb;
        // std_rgb is on a 0..1 scale; compare on the 0..255 luma scale.
        (0.299 * r + 0.587 * g + 0.114 * b) * 255.0 >= MIN_PATCH_LUMA_STD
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

    /// Removes a label and all its variants.
    pub fn remove(&mut self, query: &str) -> bool {
        let key = normalize_key(query);
        let keys = self.keys_for(&key);
        let mut removed = false;
        for k in keys {
            removed |= self.entries.remove(&k).is_some();
        }
        removed
    }

    /// The base key plus every `key<SEP>n` variant key that exists.
    fn keys_for(&self, key: &str) -> Vec<String> {
        let mut out = Vec::new();
        if self.entries.contains_key(key) {
            out.push(String::from(key));
        }
        let mut prefix = String::from(key);
        prefix.push(VARIANT_SEP);
        for k in self.entries.range(prefix.clone()..).map(|(k, _)| k) {
            if !k.starts_with(&prefix) {
                break;
            }
            out.push(k.clone());
        }
        out
    }

    /// Like [`Self::remember`], but keeps up to [`MAX_VARIANTS_PER_LABEL`] different looks
    /// for one label instead of overwriting: "close" taught in two apps keeps both patches.
    /// A new patch that matches an existing look (NCC >= 0.85) refreshes that look.
    pub fn remember_variant(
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
        if !patch.is_distinctive() {
            return false;
        }
        let keys = self.keys_for(&key);
        let same_look = keys
            .iter()
            .filter_map(|k| self.entries.get(k).map(|e| (k, e.patch.ncc(&patch))))
            .filter(|(_, ncc)| *ncc >= 0.85)
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(k, _)| k.clone());
        let target_key = match same_look {
            Some(k) => k,
            None if keys.is_empty() => key.clone(),
            None if keys.len() < MAX_VARIANTS_PER_LABEL => {
                let mut n = keys.len();
                loop {
                    let mut candidate = key.clone();
                    candidate.push(VARIANT_SEP);
                    candidate.push_str(&n.to_string());
                    if !self.entries.contains_key(&candidate) {
                        break candidate;
                    }
                    n += 1;
                }
            }
            None => keys
                .iter()
                .min_by_key(|k| self.entries.get(*k).map_or(0, |e| e.last_used_tick))
                .cloned()
                .unwrap_or_else(|| key.clone()),
        };
        self.store_patch(target_key, patch, bounds, role, label)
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
        // Remember a text element under a query only when its label IS the query: a box
        // labelled "Keep me signed in" or a merged OCR line "Save All Undo Redo" that answered
        // "Sign in" / "Save All" by fuzzy match would otherwise be replayed as a confident hit
        // on every later frame.
        if let Some(l) = label.as_deref() {
            if !label_agrees(query, l) {
                return false;
            }
        }
        let Some(patch) = VisualPatch::extract(frame, bounds) else {
            return false;
        };
        if !patch.is_distinctive() {
            return false;
        }
        self.store_patch(key, patch, bounds, role, label)
    }

    fn store_patch(
        &mut self,
        key: String,
        patch: VisualPatch,
        bounds: BoundingBox,
        role: ElementRole,
        label: Option<String>,
    ) -> bool {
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
        self.locate_with_hints(query, frame, top_k, role_hint, &[])
    }

    /// [`Self::locate_with_role`] that also probes `hints`, boxes where elements are known to
    /// be in this frame (scene elements, proposals): a remembered row that scrolled far away is
    /// found there with a few dozen patches instead of a full-frame scan.
    pub fn locate_with_hints(
        &mut self,
        query: &str,
        frame: RawFrameView<'_>,
        top_k: usize,
        role_hint: Option<ElementRole>,
        hints: &[BoundingBox],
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

        let mut all: Vec<MemoryMatch> = Vec::new();
        for entry_key in self.keys_for(&key) {
            let Some(entry_snapshot) = self.entries.get_mut(&entry_key).and_then(|entry| {
                if let Some(hint) = role_hint {
                    if entry.role != hint {
                        return None;
                    }
                }
                entry.last_used_tick = current_tick;
                Some(entry.clone())
            }) else {
                continue;
            };
            let mut kept = locate_entry(frame, &entry_snapshot, top_k, hints);
            if kept.is_empty() {
                // The element may be drawn at another size (DPI or zoom change, a camera moved
                // closer or further). Retry the full-frame search at two other scales.
                for scale in [0.8_f32, 1.25] {
                    let mut scaled = entry_snapshot.clone();
                    let (cx, cy) = scaled.last_bounds.center();
                    let w = scaled.last_bounds.width * scale;
                    let h = scaled.last_bounds.height * scale;
                    let Ok(b) =
                        BoundingBox::new((cx - w / 2.0).max(0.0), (cy - h / 2.0).max(0.0), w, h)
                    else {
                        continue;
                    };
                    scaled.last_bounds = b;
                    kept = locate_entry(frame, &scaled, top_k, hints);
                    if !kept.is_empty() {
                        break;
                    }
                }
            }

            // Update cached position when we have a single unambiguous strong match.
            if let Some(best) = kept.first() {
                let margin = if kept.len() >= 2 {
                    best.combined_score - kept[1].combined_score
                } else {
                    best.combined_score
                };
                if best.combined_score >= 0.82 && margin >= 0.12 {
                    if let Some(entry) = self.entries.get_mut(&entry_key) {
                        entry.last_bounds = best.bounds;
                        entry.hits = entry.hits.saturating_add(1);
                    }
                }
            }
            all.extend(kept);
        }

        all.sort_by(|a, b| b.combined_score.total_cmp(&a.combined_score));
        let mut merged: Vec<MemoryMatch> = Vec::new();
        for m in all {
            if !merged.iter().any(|k| k.bounds.iou(&m.bounds) > 0.45) {
                merged.push(m);
                if merged.len() >= top_k {
                    break;
                }
            }
        }
        merged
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

/// Side of the coarse grid: candidate positions are first scored on a 16x16 grid of
/// nearest-neighbour integer luma samples (256 reads, integer sums) before any full 32x32
/// bilinear patch is built. Only the best few coarse peaks pay for full patches.
const COARSE: usize = 16;
const COARSE_LEN: usize = COARSE * COARSE;
/// Most coarse positions one full-frame scan may sample; its stride grows to fit, so the scan
/// costs at most ~1.5M integer reads whatever the frame size.
const MAX_GLOBAL_POSITIONS: f32 = 6000.0;
/// Most coarse peaks refined with full patches per search phase.
const MAX_REFINE_PEAKS: usize = 10;
/// A textured remembered patch must correlate at least this well with the current frame to be
/// answered from memory. Other strings of text in the same font and colour correlate about
/// 0.70-0.78 and still score >= 0.78 combined (colour is shared), so they were returned as
/// confident hits; a ticked checkbox or hovered button beside its label stays above 0.83.
pub const MIN_MATCH_NCC: f32 = 0.80;

/// The remembered patch reduced to the coarse grid: zero-mean luma, fixed point (x1024).
struct CoarseTarget {
    luma: [i32; COARSE_LEN],
    mean_rgb: [f32; 3],
    has_variance: bool,
}

impl CoarseTarget {
    fn new(patch: &VisualPatch) -> Self {
        let mut f = [0.0_f32; COARSE_LEN];
        if patch.luma_norm.len() == PATCH_LEN {
            for (i, v) in patch.luma_norm.iter().enumerate() {
                let (x, y) = (i % PATCH_SIZE, i / PATCH_SIZE);
                f[(y / 2) * COARSE + x / 2] += *v;
            }
        }
        let mean = f.iter().sum::<f32>() / COARSE_LEN as f32;
        let mut sq = 0.0_f32;
        for v in f.iter_mut() {
            *v -= mean;
            sq += *v * *v;
        }
        let norm = sqrtf(sq);
        let mut luma = [0_i32; COARSE_LEN];
        if norm > 1e-6 {
            for (o, v) in luma.iter_mut().zip(f.iter()) {
                *o = (*v / norm * 1024.0) as i32;
            }
        }
        Self {
            luma,
            mean_rgb: patch.mean_rgb,
            has_variance: patch.has_variance && norm > 1e-6,
        }
    }
}

/// Sample offsets (pixels from the box origin) of the coarse grid for a `w` x `h` box.
fn coarse_offsets(w: f32, h: f32) -> ([u32; COARSE], [u32; COARSE]) {
    let mut cols = [0_u32; COARSE];
    let mut rows = [0_u32; COARSE];
    for i in 0..COARSE {
        let t = ((2 * i + 1) as f32) / ((2 * COARSE) as f32);
        cols[i] = (t * w) as u32;
        rows[i] = (t * h) as u32;
    }
    (cols, rows)
}

/// Coarse score of the box at integer (x, y): 0.5 * coarse NCC + 0.5 * mean-colour similarity,
/// on the same scale as the full score. Integer reads and sums except the final ratio.
fn coarse_score(
    frame: RawFrameView<'_>,
    target: &CoarseTarget,
    offs: &([u32; COARSE], [u32; COARSE]),
    x: u32,
    y: u32,
) -> f32 {
    let max_x = frame.width - 1;
    let max_y = frame.height - 1;
    let stride = frame.width as usize * 4;
    let (mut rs, mut gs, mut bs) = (0_u32, 0_u32, 0_u32);
    let mut lsum = 0_i64;
    let mut lsq = 0_i64;
    let mut dot = 0_i64;
    for (gy, &oy) in offs.1.iter().enumerate() {
        let sy = (y + oy).min(max_y) as usize;
        let row = &frame.rgba[sy * stride..(sy + 1) * stride];
        let trow = &target.luma[gy * COARSE..(gy + 1) * COARSE];
        for (&ox, &t) in offs.0.iter().zip(trow.iter()) {
            let sx = (x + ox).min(max_x) as usize * 4;
            let (r, g, b) = (row[sx] as u32, row[sx + 1] as u32, row[sx + 2] as u32);
            rs += r;
            gs += g;
            bs += b;
            let l = ((77 * r + 150 * g + 29 * b) >> 8) as i64;
            lsum += l;
            lsq += l * l;
            dot += l * t as i64;
        }
    }
    let denom = (COARSE_LEN as f32) * 255.0;
    let dr = rs as f32 / denom - target.mean_rgb[0];
    let dg = gs as f32 / denom - target.mean_rgb[1];
    let db = bs as f32 / denom - target.mean_rgb[2];
    let color = (1.0 - sqrtf(dr * dr + dg * dg + db * db) / sqrtf(3.0)).clamp(0.0, 1.0);
    if color < 0.60 {
        return color * 0.4;
    }
    if !target.has_variance {
        return 0.85 * color;
    }
    // The target is zero-mean, so dot(target, l - mean(l)) == dot(target, l).
    let var = (lsq * COARSE_LEN as i64 - lsum * lsum) as f32 / COARSE_LEN as f32;
    let ncc = if var > 1.0 {
        (dot as f32 / 1024.0 / sqrtf(var)).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    (0.50 * ncc.max(0.0) + 0.50 * color).clamp(0.0, 1.0)
}

/// Full 32x32 score of the entry-sized box at (x, y).
fn full_match(
    frame: RawFrameView<'_>,
    entry: &MemoryEntry,
    scratch: &mut VisualPatch,
    (x, y): (f32, f32),
    from_local: bool,
) -> Option<MemoryMatch> {
    let w = entry.last_bounds.width;
    let h = entry.last_bounds.height;
    let bounds = BoundingBox::new(x, y, w, h).ok()?;
    if !scratch.extract_into(frame, bounds) {
        return None;
    }
    let ncc = entry.patch.ncc(scratch);
    let color = entry.patch.color_similarity(scratch);
    let combined = combine_patch_scores(entry.patch.has_variance, ncc, color);
    let diag = sqrtf(
        (frame.width as f32) * (frame.width as f32) + (frame.height as f32) * (frame.height as f32),
    )
    .max(1.0);
    let (pcx, pcy) = entry.last_bounds.center();
    let (cx, cy) = bounds.center();
    let dist = sqrtf((cx - pcx) * (cx - pcx) + (cy - pcy) * (cy - pcy));
    Some(MemoryMatch {
        bounds,
        ncc_score: ncc.max(0.0),
        color_similarity: color,
        combined_score: combined,
        spatial_distance_norm: (dist / diag).clamp(0.0, 1.0),
        role: entry.role,
        label: entry.label.clone(),
        from_local_search: from_local,
    })
}

/// Picks up to `max` coarse peaks at least half a box apart, best first.
fn coarse_peaks(mut coarse: Vec<(f32, u32, u32)>, w: f32, h: f32, max: usize) -> Vec<(u32, u32)> {
    coarse.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (hw, hh) = ((w * 0.5).max(1.0) as i64, (h * 0.5).max(1.0) as i64);
    let mut peaks: Vec<(u32, u32)> = Vec::new();
    for &(_, x, y) in &coarse {
        let near = |&(px, py): &(u32, u32)| {
            (px as i64 - x as i64).abs() < hw && (py as i64 - y as i64).abs() < hh
        };
        if !peaks.iter().any(near) {
            peaks.push((x, y));
            if peaks.len() >= max {
                break;
            }
        }
    }
    peaks
}

/// Hill-climbs a coarse peak with full patches at halving steps (step/2, ..., 1): 8 full
/// patches per level instead of a dense (step+1)^2 neighbourhood.
fn refine_peak(
    frame: RawFrameView<'_>,
    entry: &MemoryEntry,
    scratch: &mut VisualPatch,
    (px, py): (u32, u32),
    step: u32,
    from_local: bool,
) -> Option<MemoryMatch> {
    let w = entry.last_bounds.width;
    let h = entry.last_bounds.height;
    let max_x = ((frame.width as f32) - w).max(0.0) as i64;
    let max_y = ((frame.height as f32) - h).max(0.0) as i64;
    let mut best = full_match(frame, entry, scratch, (px as f32, py as f32), from_local)?;
    let (mut bx, mut by) = (px as i64, py as i64);
    let mut s = (step / 2).max(1) as i64;
    loop {
        let (cx, cy) = (bx, by);
        for dy in [-s, 0, s] {
            for dx in [-s, 0, s] {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let (nx, ny) = (cx + dx, cy + dy);
                if nx < 0 || ny < 0 || nx > max_x || ny > max_y {
                    continue;
                }
                if let Some(m) =
                    full_match(frame, entry, scratch, (nx as f32, ny as f32), from_local)
                {
                    if m.combined_score > best.combined_score {
                        best = m;
                        bx = nx;
                        by = ny;
                    }
                }
            }
        }
        if s == 1 {
            break;
        }
        s /= 2;
    }
    Some(best)
}

/// Coarse scan of the box origins in `[x0, x1] x [y0, y1]` at `step`, then refinement of the
/// best separated peaks.
#[allow(clippy::too_many_arguments)]
fn search_region(
    frame: RawFrameView<'_>,
    entry: &MemoryEntry,
    target: &CoarseTarget,
    offs: &([u32; COARSE], [u32; COARSE]),
    scratch: &mut VisualPatch,
    (x0, y0, x1, y1): (u32, u32, u32, u32),
    step: u32,
    from_local: bool,
    max_peaks: usize,
) -> Vec<MemoryMatch> {
    let step = step.max(1);
    let mut coarse: Vec<(f32, u32, u32)> = Vec::new();
    let mut y = y0;
    while y <= y1 {
        let mut x = x0;
        while x <= x1 {
            let s = coarse_score(frame, target, offs, x, y);
            if s >= 0.35 {
                coarse.push((s, x, y));
            }
            x += step;
        }
        y += step;
    }
    let w = entry.last_bounds.width;
    let h = entry.last_bounds.height;
    coarse_peaks(coarse, w, h, max_peaks)
        .into_iter()
        .filter_map(|p| refine_peak(frame, entry, scratch, p, step, from_local))
        .collect()
}

/// Searches one memory entry: at its last position, at the caller's candidate boxes
/// (`hints`: current scene elements and proposals), then, only when none of those is a strong
/// hit, a bounded coarse scan of the whole frame.
fn locate_entry(
    frame: RawFrameView<'_>,
    entry_snapshot: &MemoryEntry,
    top_k: usize,
    hints: &[BoundingBox],
) -> Vec<MemoryMatch> {
    let w = entry_snapshot.last_bounds.width;
    let h = entry_snapshot.last_bounds.height;
    if w > (frame.width as f32) || h > (frame.height as f32) || w < 2.0 || h < 2.0 {
        return Vec::new();
    }
    let max_x = ((frame.width as f32) - w) as u32;
    let max_y = ((frame.height as f32) - h) as u32;
    let target = CoarseTarget::new(&entry_snapshot.patch);
    let offs = coarse_offsets(w, h);
    let mut scratch = entry_snapshot.patch.clone();
    let mut candidates: Vec<MemoryMatch> = Vec::new();
    let strong = |c: &[MemoryMatch]| {
        c.iter()
            .any(|m| m.combined_score >= 0.95 && m.ncc_score >= 0.95)
    };

    // Phase 1: the last known position, exactly, then a +/- 48 px window around it.
    let lx = (entry_snapshot.last_bounds.x.max(0.0) as u32).min(max_x);
    let ly = (entry_snapshot.last_bounds.y.max(0.0) as u32).min(max_y);
    if let Some(m) = full_match(
        frame,
        entry_snapshot,
        &mut scratch,
        (lx as f32, ly as f32),
        true,
    ) {
        candidates.push(m);
    }
    if !strong(&candidates) {
        let r = 48_u32;
        let window = (
            lx.saturating_sub(r),
            ly.saturating_sub(r),
            (lx + r).min(max_x),
            (ly + r).min(max_y),
        );
        candidates.extend(search_region(
            frame,
            entry_snapshot,
            &target,
            &offs,
            &mut scratch,
            window,
            4,
            true,
            4,
        ));
    }

    // Phase 2: where the current scene says boxes are. A scrolled or re-filtered list moves
    // its rows far beyond the local window, but they land on detected element/proposal boxes.
    if !strong(&candidates) && !hints.is_empty() {
        let mut coarse: Vec<(f32, u32, u32)> = Vec::new();
        for hb in hints {
            if hb.width < w * 0.6
                || hb.height < h * 0.6
                || hb.width > w * 4.0
                || hb.height > h * 3.0
            {
                continue;
            }
            let anchors = [
                (hb.x, hb.y),
                (hb.x, hb.y + (hb.height - h) * 0.5),
                (hb.x + (hb.width - w) * 0.5, hb.y + (hb.height - h) * 0.5),
            ];
            for (ax, ay) in anchors {
                let (ax, ay) = (ax.max(0.0) as u32, ay.max(0.0) as u32);
                if ax > max_x || ay > max_y {
                    continue;
                }
                let s = coarse_score(frame, &target, &offs, ax, ay);
                if s >= 0.5 {
                    coarse.push((s, ax, ay));
                }
            }
        }
        for p in coarse_peaks(coarse, w, h, MAX_REFINE_PEAKS) {
            if let Some(m) = refine_peak(frame, entry_snapshot, &mut scratch, p, 8, false) {
                candidates.push(m);
            }
        }
    }

    // Phase 3: bounded full-frame scan (moved icon, or twins to rule out ambiguity).
    let textured = entry_snapshot.patch.has_variance;
    let best = candidates
        .iter()
        .filter(|m| !textured || m.ncc_score >= MIN_MATCH_NCC)
        .map(|m| m.combined_score)
        .fold(0.0_f32, f32::max);
    if best < 0.88 {
        let positions = ((max_x + 1) as f32) * ((max_y + 1) as f32);
        let base = (w.min(h) * 0.25).clamp(4.0, 16.0);
        let stride = ceilf(base.max(sqrtf(positions / MAX_GLOBAL_POSITIONS))).max(1.0) as u32;
        candidates.extend(search_region(
            frame,
            entry_snapshot,
            &target,
            &offs,
            &mut scratch,
            (0, 0, max_x, max_y),
            stride,
            false,
            MAX_REFINE_PEAKS,
        ));
    }

    candidates.sort_by(|a, b| b.combined_score.total_cmp(&a.combined_score));

    // Spatial NMS (IoU > 0.45) to keep distinct peak locations (e.g., twin icons). A textured
    // patch that does not correlate like the remembered element is not a match at all.
    let mut kept: Vec<MemoryMatch> = Vec::new();
    for cand in candidates {
        if cand.combined_score < 0.35 {
            break;
        }
        if textured && cand.ncc_score < MIN_MATCH_NCC {
            continue;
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
    kept
}

#[inline]
fn combine_patch_scores(has_variance: bool, ncc: f32, color_sim: f32) -> f32 {
    if has_variance {
        (0.72 * ncc.max(0.0) + 0.28 * color_sim).clamp(0.0, 1.0)
    } else {
        (0.85 * color_sim).clamp(0.0, 1.0)
    }
}

/// True when `label` names `query` itself: the same characters ignoring case, punctuation
/// and spacing, up to one OCR misread per ~6 characters ("8AVE" for "SAVE", "Contract
/// singned"). A label that merely contains the query or shares words with it ("Keep me
/// signed in" for "Sign in", "Forgot password?" for "Password", a merged line "Save All Undo
/// Redo") does not agree.
pub fn label_agrees(query: &str, label: &str) -> bool {
    fn chars(s: &str) -> Vec<char> {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(|c| c.to_lowercase())
            .collect()
    }
    let q = chars(query);
    let l = chars(label);
    if q.is_empty() {
        return false;
    }
    let allowed = match q.len() {
        0..=3 => 0,
        4..=11 => 1,
        n => n / 6,
    };
    if l.len().abs_diff(q.len()) > allowed {
        return false;
    }
    // Levenshtein distance, one row at a time.
    let mut prev: Vec<usize> = (0..=l.len()).collect();
    let mut cur = vec![0_usize; l.len() + 1];
    for (i, qc) in q.iter().enumerate() {
        cur[0] = i + 1;
        for (j, lc) in l.iter().enumerate() {
            let sub = prev[j] + usize::from(qc != lc);
            cur[j + 1] = sub.min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        core::mem::swap(&mut prev, &mut cur);
    }
    prev[l.len()] <= allowed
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
                let color =
                    if dx > size / 4 && dx < (3 * size) / 4 && dy > size / 4 && dy < (3 * size) / 4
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

    fn draw_rect(frame: &mut RawFrame, x0: u32, y0: u32, w: u32, h: u32, color: [u8; 4]) {
        for y in y0..(y0 + h).min(frame.height) {
            for x in x0..(x0 + w).min(frame.width) {
                let idx = ((y as usize) * (frame.width as usize) + (x as usize)) * 4;
                frame.rgba[idx..idx + 4].copy_from_slice(&color);
            }
        }
    }

    #[test]
    fn visual_memory_refuses_flat_colour_patches() {
        let mut frame = RawFrame::solid(200, 120, [240, 240, 240, 255], 1);
        draw_rect(&mut frame, 40, 40, 30, 30, [30, 110, 230, 255]);
        let mut memory = VisualMemory::default();
        // Inside the solid blue square: no texture, would match any blue area.
        let flat = BoundingBox::new(45.0, 45.0, 20.0, 20.0).unwrap();
        assert!(!memory.remember("blue", frame.as_view(), flat, ElementRole::Icon, None));
        assert!(!memory.remember_variant("blue", frame.as_view(), flat, ElementRole::Icon, None));
        assert!(memory.is_empty());
    }

    #[test]
    fn visual_memory_variants_keep_two_looks_for_one_label() {
        let mut light = RawFrame::solid(320, 240, [240, 240, 242, 255], 1);
        draw_chrome_like_icon(&mut light, 24, 24, 32);
        let mut other = RawFrame::solid(320, 240, [20, 20, 24, 255], 2);
        // A different look for the same label: a ring.
        draw_rect(&mut other, 100, 100, 32, 32, [250, 250, 250, 255]);
        draw_rect(&mut other, 108, 108, 16, 16, [20, 20, 24, 255]);

        let mut memory = VisualMemory::default();
        let b1 = BoundingBox::new(24.0, 24.0, 32.0, 32.0).unwrap();
        let b2 = BoundingBox::new(100.0, 100.0, 32.0, 32.0).unwrap();
        assert!(memory.remember_variant("close", light.as_view(), b1, ElementRole::Icon, None));
        assert!(memory.remember_variant("close", other.as_view(), b2, ElementRole::Icon, None));
        assert_eq!(memory.len(), 2, "second look must not overwrite the first");

        // Both looks are found in their own screens.
        let m1 = memory.locate("close", light.as_view(), 2);
        assert!(m1.first().is_some_and(|m| (m.bounds.x - 24.0).abs() <= 2.0));
        let m2 = memory.locate("close", other.as_view(), 2);
        assert!(m2
            .first()
            .is_some_and(|m| (m.bounds.x - 100.0).abs() <= 2.0));

        // Removing the label removes every look.
        assert!(memory.remove("CLOSE"));
        assert!(memory.is_empty());
    }

    #[test]
    fn visual_memory_finds_icon_drawn_at_a_larger_scale() {
        let mut frame1 = RawFrame::solid(320, 240, [240, 240, 242, 255], 1);
        draw_chrome_like_icon(&mut frame1, 24, 24, 32);
        let mut memory = VisualMemory::default();
        let b = BoundingBox::new(24.0, 24.0, 32.0, 32.0).unwrap();
        assert!(memory.remember("chrome", frame1.as_view(), b, ElementRole::Icon, None));

        // Same icon at 125% (40 px), as after a display scaling change.
        let mut frame2 = RawFrame::solid(320, 240, [240, 240, 242, 255], 2);
        draw_chrome_like_icon(&mut frame2, 200, 150, 40);
        let matches = memory.locate("chrome", frame2.as_view(), 2);
        let top = matches.first().expect("scaled icon should be found");
        let (cx, cy) = top.bounds.center();
        assert!(
            (cx - 220.0).abs() <= 4.0 && (cy - 170.0).abs() <= 4.0,
            "got {cx},{cy}"
        );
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
        assert!(
            top.ncc_score > 0.90,
            "expected ncc > 0.90, got {}",
            top.ncc_score
        );
        assert!(top.combined_score > 0.90);
        assert!(
            (top.bounds.x - 220.0).abs() <= 2.0,
            "got x={}",
            top.bounds.x
        );
        assert!(
            (top.bounds.y - 160.0).abs() <= 2.0,
            "got y={}",
            top.bounds.y
        );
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

    #[test]
    fn label_agreement_is_exact_up_to_an_ocr_misread() {
        assert!(label_agrees("Password", "Password."));
        assert!(label_agrees("SAVE", "8AVE"));
        assert!(label_agrees("Contract signed", "Contract singned"));
        assert!(!label_agrees("Sign in", "Keep me signed in"));
        assert!(!label_agrees("Password", "Forgot password?"));
        assert!(!label_agrees("Save All", "sSave All UndoC Redo"));
        assert!(!label_agrees("Run", "Rust"));
    }
}
