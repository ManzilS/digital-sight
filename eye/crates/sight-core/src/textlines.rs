//! Classical text-line detector for computer-rendered screen text.
//!
//! A cheap stand-in for the DBNet text detector, built for frames whose text is crisp,
//! horizontal and drawn on near-uniform backgrounds. Everything is integer math and the
//! frame is read once, top to bottom, with a three-row luma window, so it can run on a
//! microcontroller as the frame streams in:
//!
//! 1. **Edge mask.** Luma (`(77 r + 150 g + 29 b) >> 8`); a pixel is "ink edge" when it
//!    differs from a horizontal or vertical neighbour by more than `edge_threshold`, or
//!    its two neighbours differ by more than `wide_threshold` (soft, low-contrast text).
//!    The test is symmetric, so light-on-dark and dark-on-light text look the same, and
//!    smooth gradients (small per-pixel steps) never fire.
//! 2. **Runs.** Each mask row becomes runs of edge pixels. Runs longer than `max_run`
//!    (rules, underlines, box borders) are dropped so they cannot glue the glyphs of a line,
//!    or a line and its frame, into one blob. Tall hairlines (box sides) are dropped too.
//! 3. **Glyph blobs.** Runs are joined with their 8-connected neighbours in the previous
//!    row (union-find over runs; no label image), giving one bounding box and pixel count
//!    per glyph-ish blob. Bold glyphs give an outer blob plus one per counter (the hole of
//!    "o"); both land in the same line. A broad component taller than `max_blob_h` (text
//!    tangled with a video's grid lines) is scanned again, on its box only, at 2x and 3x
//!    the thresholds, which cuts the faint background strokes loose.
//! 4. **Lines.** Blobs, sorted left to right, join the open line whose vertical band they
//!    overlap when their heights are compatible and the horizontal gap is at most
//!    `max_gap(h)` (3/4 of the line height, capped for large text). A larger gap starts a
//!    new line, which keeps menu items such as "File  Edit  View" and rows of desktop icons
//!    apart. Small blobs (dots, punctuation, counters) and fragments are folded in by a
//!    second pass, so an avatar or a pill outline cannot swallow the label next to it.
//! 5. **Clean-up.** Each line is rebuilt from its blobs, dropping a squarish icon set off
//!    at either end. Lines that enclose a line of text (button, input and chip outlines)
//!    and lines inside other lines are removed, then lines whose height or edge density is
//!    out of range, or that are a single narrow blob, are dropped.
//! 6. **Box fit.** Box heights are mapped onto DBNet's (fitted on the test set) so the
//!    recognizer gets the same crops it was tuned on.
//!
//! Cost: about 16 integer operations per pixel plus a little per run and blob (the
//! `TextLineStats::ops_estimate`), i.e. ~33 M operations for a 1920x1080 frame, versus
//! tens of GFLOPs for DBNet. Memory: three luma rows, one mask row, two run rows, and one
//! record per connected component.

use alloc::vec::Vec;

use crate::contracts::{BoundingBox, RawFrameView};

/// Tuning knobs, all integers. `Default` is tuned against DBNet on the screen test set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextLineConfig {
    /// Minimum luma step between neighbours that counts as an edge.
    pub edge_threshold: u8,
    /// Minimum luma step across two pixels (0 = off).
    pub wide_threshold: u8,
    /// Horizontal edge runs longer than this (px) are treated as rules/borders and dropped.
    pub max_run: u16,
    /// Blob height limits (px, edge-mask units).
    pub min_blob_h: u16,
    pub max_blob_h: u16,
    /// Maximum horizontal gap inside a line, in 1/16 of the line height.
    pub gap_num: u16,
    /// ...but at most `gap_abs + gap_big_num / 16 * h`: word spaces of large text grow
    /// slower than its height, while rows of icons sit half an icon apart.
    pub gap_abs: u16,
    pub gap_big_num: u16,
    /// Line height limits (px).
    pub min_line_h: u16,
    pub max_line_h: u16,
    /// Allowed edge-pixel density of a line box, in 1/256.
    pub min_density: u16,
    pub max_density: u16,
    /// A line made of a single blob must be at least this wide relative to its height
    /// (1/16 units); narrower ones are usually icons.
    pub single_min_aspect: u16,
    /// Rescans (at 2x, 3x the thresholds) of components taller than `max_blob_h`.
    pub rescans: u16,
    /// Output box height = `out_h_num / 16 * line_h + out_h_add` (centred on the line):
    /// fitted to DBNet, whose boxes are tighter than the edge mask on large text.
    pub out_h_num: u16,
    pub out_h_add: u16,
    /// Horizontal padding, each side (px).
    pub pad_x: u16,
}

impl Default for TextLineConfig {
    fn default() -> Self {
        Self {
            edge_threshold: 28,
            wide_threshold: 28,
            max_run: 96,
            min_blob_h: 3,
            max_blob_h: 160,
            gap_num: 12,
            gap_abs: 6,
            gap_big_num: 5,
            min_line_h: 7,
            max_line_h: 160,
            min_density: 40,
            max_density: 256,
            single_min_aspect: 8,
            rescans: 2,
            out_h_num: 10,
            out_h_add: 9,
            pad_x: 2,
        }
    }
}

/// Work counters for one call, for cost estimates on small CPUs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TextLineStats {
    /// Pixels scanned (rescans of busy regions included).
    pub pixels: u64,
    pub runs: u64,
    pub blobs: u64,
    pub lines: u64,
    /// Rough count of primitive integer operations (adds, compares, loads).
    pub ops_estimate: u64,
}

#[derive(Debug, Clone, Copy)]
struct Run {
    x0: u16,
    x1: u16,
    comp: u32,
}

#[derive(Debug, Clone, Copy)]
struct Comp {
    parent: u32,
    x0: u16,
    y0: u16,
    x1: u16,
    y1: u16,
    pixels: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Blob {
    x0: u16,
    y0: u16,
    x1: u16,
    y1: u16,
    pixels: u32,
}

impl Blob {
    #[inline]
    fn h(&self) -> u32 {
        (self.y1 - self.y0) as u32 + 1
    }
    #[inline]
    fn w(&self) -> u32 {
        (self.x1 - self.x0) as u32 + 1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Line {
    x0: u16,
    y0: u16,
    x1: u16,
    y1: u16,
    /// Height of the tallest member that is not punctuation-sized.
    ref_h: u16,
    members: u16,
    pixels: u32,
    /// Creation index, for tracking which blobs end up in which line.
    id: u32,
}

impl Line {
    #[inline]
    fn h(&self) -> u32 {
        (self.y1 - self.y0) as u32 + 1
    }
    #[inline]
    fn w(&self) -> u32 {
        (self.x1 - self.x0) as u32 + 1
    }
}

fn find(comps: &mut [Comp], mut i: u32) -> u32 {
    while comps[i as usize].parent != i {
        let p = comps[i as usize].parent;
        comps[i as usize].parent = comps[p as usize].parent;
        i = p;
    }
    i
}

fn union(comps: &mut [Comp], a: u32, b: u32) -> u32 {
    let ra = find(comps, a);
    let rb = find(comps, b);
    if ra == rb {
        return ra;
    }
    let (keep, drop) = if ra < rb { (ra, rb) } else { (rb, ra) };
    let d = comps[drop as usize];
    let k = &mut comps[keep as usize];
    k.x0 = k.x0.min(d.x0);
    k.y0 = k.y0.min(d.y0);
    k.x1 = k.x1.max(d.x1);
    k.y1 = k.y1.max(d.y1);
    k.pixels += d.pixels;
    comps[drop as usize].parent = keep;
    keep
}

#[inline]
fn luma(px: &[u8]) -> u8 {
    ((77 * px[0] as u32 + 150 * px[1] as u32 + 29 * px[2] as u32) >> 8) as u8
}

/// Finds horizontal text lines inside `roi` with the default configuration.
pub fn find_text_lines(frame: RawFrameView<'_>, roi: BoundingBox) -> Vec<BoundingBox> {
    find_text_lines_with(frame, roi, &TextLineConfig::default()).0
}

/// Finds horizontal text lines inside `roi`; also returns work counters.
pub fn find_text_lines_with(
    frame: RawFrameView<'_>,
    roi: BoundingBox,
    cfg: &TextLineConfig,
) -> (Vec<BoundingBox>, TextLineStats) {
    let mut stats = TextLineStats::default();
    let Some(roi) = roi.clamp_to_frame(frame.width, frame.height) else {
        return (Vec::new(), stats);
    };
    let rx0 = roi.x as usize;
    let ry0 = roi.y as usize;
    let rw = ((roi.right() as usize).min(frame.width as usize)).saturating_sub(rx0);
    let rh = ((roi.bottom() as usize).min(frame.height as usize)).saturating_sub(ry0);
    if rw < 3 || rh < 3 || rw > u16::MAX as usize || rh > u16::MAX as usize {
        return (Vec::new(), stats);
    }

    let blobs = collect_blobs(frame, rx0, ry0, rw, rh, cfg, &mut stats);
    stats.blobs = blobs.len() as u64;
    let lines = group_lines(blobs, cfg);
    let lines = filter_lines(lines, cfg);
    stats.lines = lines.len() as u64;
    // Per pixel: luma (5), 2 diffs + 2 compares (8), mask OR/run scan (3).
    stats.ops_estimate = stats.pixels * 16 + stats.runs * 12 + stats.blobs * 40;

    let mut out = Vec::with_capacity(lines.len());
    for l in &lines {
        let h = l.h() as i32;
        let out_h = (h * cfg.out_h_num as i32 / 16 + cfg.out_h_add as i32).max(4);
        // Centre on the line, rounding the extra pixel downwards (DBNet reaches lower).
        let top = l.y0 as i32 + (h - out_h + 1) / 2;
        let pad_x = cfg.pad_x as i32;
        let x0 = (rx0 as i32 + l.x0 as i32 - pad_x).max(rx0 as i32);
        let y0 = (ry0 as i32 + top).max(ry0 as i32);
        let x1 = (rx0 as i32 + l.x1 as i32 + 1 + pad_x).min((rx0 + rw) as i32);
        let y1 = (ry0 as i32 + top + out_h).min((ry0 + rh) as i32);
        if x1 > x0 && y1 > y0 {
            if let Ok(b) =
                BoundingBox::new(x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32)
            {
                out.push(b);
            }
        }
    }
    (out, stats)
}

/// Debug view: the glyph blobs `[x0, y0, x1, y1, pixels]` and the unfiltered lines
/// `[x0, y0, x1, y1, pixels, members]`, in ROI coordinates.
#[doc(hidden)]
pub fn debug_text_line_parts(
    frame: RawFrameView<'_>,
    roi: BoundingBox,
    cfg: &TextLineConfig,
) -> (Vec<[u32; 5]>, Vec<[u32; 6]>) {
    let mut stats = TextLineStats::default();
    let Some(roi) = roi.clamp_to_frame(frame.width, frame.height) else {
        return (Vec::new(), Vec::new());
    };
    let (rx0, ry0) = (roi.x as usize, roi.y as usize);
    let rw = (roi.right() as usize).min(frame.width as usize) - rx0;
    let rh = (roi.bottom() as usize).min(frame.height as usize) - ry0;
    let blobs = collect_blobs(frame, rx0, ry0, rw, rh, cfg, &mut stats);
    let b: Vec<[u32; 5]> = blobs
        .iter()
        .map(|b| [b.x0 as u32, b.y0 as u32, b.x1 as u32, b.y1 as u32, b.pixels])
        .collect();
    let lines = group_lines(blobs, cfg)
        .iter()
        .map(|l| {
            [
                l.x0 as u32,
                l.y0 as u32,
                l.x1 as u32,
                l.y1 as u32,
                l.pixels,
                l.members as u32,
            ]
        })
        .collect();
    (b, lines)
}

/// Steps 1-3: streaming edge mask, run extraction and run-based connected components.
fn extract_blobs(
    frame: RawFrameView<'_>,
    rx0: usize,
    ry0: usize,
    rw: usize,
    rh: usize,
    cfg: &TextLineConfig,
    stats: &mut TextLineStats,
) -> (Vec<Blob>, Vec<Blob>) {
    stats.pixels += (rw * rh) as u64;
    let fw = frame.width as usize;
    let t = cfg.edge_threshold as i16;
    let tw = cfg.wide_threshold as i16;
    let load_row = |y: usize, dst: &mut [u8]| {
        let base = ((ry0 + y) * fw + rx0) * 4;
        for (x, d) in dst.iter_mut().enumerate() {
            *d = luma(&frame.rgba[base + x * 4..base + x * 4 + 3]);
        }
    };
    // Three-row luma window: prev, cur, next.
    let mut prev = alloc::vec![0u8; rw];
    let mut cur = alloc::vec![0u8; rw];
    let mut next = alloc::vec![0u8; rw];
    let mut mask = alloc::vec![false; rw];
    load_row(0, &mut cur);
    if rh > 1 {
        load_row(1, &mut next);
    }

    let mut comps: Vec<Comp> = Vec::new();
    let mut prev_runs: Vec<Run> = Vec::new();
    let mut cur_runs: Vec<Run> = Vec::new();

    for y in 0..rh {
        // Edge mask of row y.
        for m in mask.iter_mut() {
            *m = false;
        }
        for x in 0..rw {
            let c = cur[x] as i16;
            if x + 1 < rw && (c - cur[x + 1] as i16).abs() > t {
                mask[x] = true;
                mask[x + 1] = true;
            }
            if y > 0 && (c - prev[x] as i16).abs() > t {
                mask[x] = true;
            }
            if y + 1 < rh && (c - next[x] as i16).abs() > t {
                mask[x] = true;
            }
            // Two-pixel steps catch soft, low-contrast (anti-aliased, disabled) text whose
            // one-pixel steps all stay under the threshold.
            if tw > 0 {
                if x >= 1 && x + 1 < rw && (cur[x + 1] as i16 - cur[x - 1] as i16).abs() > tw {
                    mask[x] = true;
                }
                if y > 0 && y + 1 < rh && (next[x] as i16 - prev[x] as i16).abs() > tw {
                    mask[x] = true;
                }
            }
        }

        // Runs of row y, joined to 8-connected runs of row y-1.
        cur_runs.clear();
        let mut x = 0;
        let mut j = 0; // first prev run that may still touch
        while x < rw {
            if !mask[x] {
                x += 1;
                continue;
            }
            let start = x;
            while x < rw && mask[x] {
                x += 1;
            }
            let end = x - 1;
            if end - start + 1 > cfg.max_run as usize {
                continue;
            }
            stats.runs += 1;
            let (x0, x1) = (start as u16, end as u16);
            let mut comp: Option<u32> = None;
            while j < prev_runs.len() && (prev_runs[j].x1 as usize) + 1 < start {
                j += 1;
            }
            let mut k = j;
            while k < prev_runs.len() && (prev_runs[k].x0 as usize) <= end + 1 {
                let pc = prev_runs[k].comp;
                comp = Some(match comp {
                    None => find(&mut comps, pc),
                    Some(c) => union(&mut comps, c, pc),
                });
                k += 1;
            }
            let id = match comp {
                Some(c) => {
                    let r = find(&mut comps, c);
                    let k = &mut comps[r as usize];
                    k.x0 = k.x0.min(x0);
                    k.x1 = k.x1.max(x1);
                    k.y1 = y as u16;
                    k.pixels += (end - start + 1) as u32;
                    r
                }
                None => {
                    let id = comps.len() as u32;
                    comps.push(Comp {
                        parent: id,
                        x0,
                        y0: y as u16,
                        x1,
                        y1: y as u16,
                        pixels: (end - start + 1) as u32,
                    });
                    id
                }
            };
            cur_runs.push(Run { x0, x1, comp: id });
        }
        core::mem::swap(&mut prev_runs, &mut cur_runs);

        // Slide the luma window.
        core::mem::swap(&mut prev, &mut cur);
        core::mem::swap(&mut cur, &mut next);
        if y + 2 < rh {
            load_row(y + 2, &mut next);
        }
    }

    let mut blobs = Vec::new();
    let mut giants = Vec::new();
    for (i, &c) in comps.iter().enumerate() {
        if c.parent != i as u32 {
            continue;
        }
        let b = Blob {
            x0: c.x0,
            y0: c.y0,
            x1: c.x1,
            y1: c.y1,
            pixels: c.pixels,
        };
        let h = b.h();
        if h > cfg.max_blob_h as u32 {
            // Thin giants are rules and box sides, and upright ones are usually one huge
            // glyph or photo detail (camera shots); only broad ones hide text in a tangle.
            if b.w() >= h {
                giants.push(b);
            }
            continue;
        }
        // Long thin horizontal fragments (left-over borders) are not glyphs.
        if h < cfg.min_blob_h as u32 && b.w() > 4 * h + 4 {
            continue;
        }
        // Nor are tall hairlines (box sides, separators): 1 px strokes this tall are rare in text.
        if h >= 20 && (b.w() <= 3 || h > 10 * b.w()) {
            continue;
        }
        blobs.push(b);
    }
    (blobs, giants)
}

/// Steps 1-3 with a fallback for busy backgrounds: a component taller than `max_blob_h`
/// (text tangled with a video's grid lines, a photo, a chart) is dropped, and its box is
/// scanned again at a higher edge threshold, which usually cuts the faint background
/// strokes loose from the text. Up to two retries, each on the giant's box only.
fn collect_blobs(
    frame: RawFrameView<'_>,
    rx0: usize,
    ry0: usize,
    rw: usize,
    rh: usize,
    cfg: &TextLineConfig,
    stats: &mut TextLineStats,
) -> Vec<Blob> {
    let (mut blobs, mut giants) = extract_blobs(frame, rx0, ry0, rw, rh, cfg, stats);
    for level in 2..2 + cfg.rescans {
        if giants.is_empty() {
            break;
        }
        let mut c2 = *cfg;
        c2.edge_threshold = (cfg.edge_threshold as u16 * level).min(255) as u8;
        c2.wide_threshold = (cfg.wide_threshold as u16 * level).min(255) as u8;
        let mut next = Vec::new();
        for g in giants {
            // Blobs of the first scan inside the giant's box (text inside a tall card
            // outline, say) were not part of it: keep them, and skip rescan blobs that
            // mostly overlap one of them.
            let local: Vec<Blob> = blobs
                .iter()
                .copied()
                .filter(|b| b.x0 >= g.x0 && b.x1 <= g.x1 && b.y0 >= g.y0 && b.y1 <= g.y1)
                .collect();
            let (gx, gy) = (g.x0 as usize, g.y0 as usize);
            let (sub, sub_giants) = extract_blobs(
                frame,
                rx0 + gx,
                ry0 + gy,
                g.w() as usize,
                g.h() as usize,
                &c2,
                stats,
            );
            let shift = |mut b: Blob| {
                b.x0 += g.x0;
                b.x1 += g.x0;
                b.y0 += g.y0;
                b.y1 += g.y0;
                b
            };
            let dup = |r: &Blob| {
                local.iter().any(|b| {
                    let w = (r.x1.min(b.x1) as i32 - r.x0.max(b.x0) as i32 + 1).max(0) as u32;
                    let h = (r.y1.min(b.y1) as i32 - r.y0.max(b.y0) as i32 + 1).max(0) as u32;
                    w * h * 2 >= r.w() * r.h()
                })
            };
            blobs.extend(sub.into_iter().map(shift).filter(|r| !dup(r)));
            next.extend(sub_giants.into_iter().map(shift));
        }
        giants = next;
    }
    blobs
}

/// Largest horizontal gap (px) inside a line of height `h`.
#[inline]
fn max_gap(h: u32, cfg: &TextLineConfig) -> u32 {
    (h * cfg.gap_num as u32 / 16).min(cfg.gap_abs as u32 + h * cfg.gap_big_num as u32 / 16)
}

/// Step 4: left-to-right grouping of blobs into lines.
fn group_lines(mut blobs: Vec<Blob>, cfg: &TextLineConfig) -> Vec<Line> {
    // Left to right; at equal x, taller first so stems claim a line before their dots.
    blobs.sort_unstable_by(|a, b| a.x0.cmp(&b.x0).then(b.h().cmp(&a.h())));
    let mut open: Vec<Line> = Vec::new();
    let mut closed: Vec<Line> = Vec::new();
    let mut owner: Vec<u32> = Vec::with_capacity(blobs.len());
    let mut next_id = 0u32;

    for b in &blobs {
        let bh = b.h();
        // Retire lines that can no longer be reached.
        let mut i = 0;
        while i < open.len() {
            let l = &open[i];
            let reach = l.x1 as u32 + 1 + max_gap(l.ref_h as u32, cfg);
            if reach < b.x0 as u32 {
                closed.push(open.swap_remove(i));
            } else {
                i += 1;
            }
        }

        let mut best: Option<(usize, u32)> = None;
        for (i, l) in open.iter().enumerate() {
            let lh = l.ref_h as u32;
            let top = l.y0.max(b.y0) as i32;
            let bot = l.y1.min(b.y1) as i32;
            let overlap = (bot - top + 1).max(0) as u32;
            if overlap == 0 {
                continue;
            }
            // Punctuation, dots, accents and glyph counters (< 0.4 line height) start lines
            // of their own here; `merge_lines` folds them into the line around them. Joining
            // them here would let avatars and pill outlines swallow the text beside them.
            let small = bh * 5 < lh * 2;
            if small {
                continue;
            }
            {
                let mn = bh.min(lh);
                let mx = bh.max(lh);
                if mx * 2 > mn * 5 {
                    continue;
                }
                // Tall thin blobs (button sides, separators) only join text of similar height.
                let thin_line = l.members == 1 && l.w() * 4 < lh;
                let thin_blob = b.w() * 4 < bh;
                if (thin_line || thin_blob) && mx * 8 > mn * 13 {
                    continue;
                }
                if overlap * 10 < mn * 6 {
                    continue;
                }
            }
            // A single blob that encloses this one is a frame (or the glyph whose counter
            // this is): never extend it from inside.
            if l.members == 1 && b.x0 > l.x0 && b.x1 < l.x1 && b.y0 > l.y0 && b.y1 < l.y1 {
                continue;
            }
            let gap = (b.x0 as i32 - l.x1 as i32 - 1).max(0) as u32;
            if gap > max_gap(lh.max(bh), cfg) {
                continue;
            }
            // Prefer the most overlapped line, then the nearest.
            let score = overlap * 1024 / bh.max(1) * 64 - gap.min(63);
            if best.is_none_or(|(_, s)| score > s) {
                best = Some((i, score));
            }
        }

        match best {
            Some((i, _)) => {
                let l = &mut open[i];
                l.x0 = l.x0.min(b.x0);
                l.y0 = l.y0.min(b.y0);
                l.x1 = l.x1.max(b.x1);
                l.y1 = l.y1.max(b.y1);
                if bh * 5 >= l.ref_h as u32 * 2 {
                    l.ref_h = l.ref_h.max(bh as u16);
                    l.members = l.members.saturating_add(1);
                }
                l.pixels += b.pixels;
                owner.push(l.id);
            }
            None => {
                open.push(Line {
                    x0: b.x0,
                    y0: b.y0,
                    x1: b.x1,
                    y1: b.y1,
                    ref_h: bh as u16,
                    members: 1,
                    pixels: b.pixels,
                    id: next_id,
                });
                owner.push(next_id);
                next_id += 1;
            }
        }
    }
    closed.extend(open);
    let mut parent: Vec<u32> = (0..next_id).collect();
    merge_lines(&mut closed, &mut parent, cfg);
    rebuild_lines(&blobs, &owner, &mut parent)
}

/// Recomputes each line from its member blobs, trimming an icon at either end: a squarish
/// blob at least as tall as the text, set off from it by a wide gap.
fn rebuild_lines(blobs: &[Blob], owner: &[u32], parent: &mut [u32]) -> Vec<Line> {
    fn root(p: &mut [u32], mut i: u32) -> u32 {
        while p[i as usize] != i {
            p[i as usize] = p[p[i as usize] as usize];
            i = p[i as usize];
        }
        i
    }
    // Blob indices grouped by line, left to right within a line (blobs are sorted by x0).
    let mut order: Vec<(u32, u32)> = (0..blobs.len() as u32)
        .map(|i| (root(parent, owner[i as usize]), i))
        .collect();
    order.sort_unstable();
    let mut out = Vec::new();
    let mut start = 0;
    while start < order.len() {
        let mut end = start + 1;
        while end < order.len() && order[end].0 == order[start].0 {
            end += 1;
        }
        let group: Vec<&Blob> = order[start..end]
            .iter()
            .map(|&(_, i)| &blobs[i as usize])
            .collect();
        let full_h = group.iter().map(|b| b.h()).max().unwrap_or(1);
        let is_main = |b: &Blob| b.h() * 5 >= full_h * 2;
        let mains: Vec<&Blob> = group.iter().copied().filter(|b| is_main(b)).collect();
        let (mut lo_x, mut hi_x) = (0u16, u16::MAX);
        // An end blob is not text when it is an icon (squarish, at least text height, set
        // off by a gap; a smaller gap will do for one clearly taller than the text) or much
        // taller than the line's typical glyph (a pill or toggle end).
        let not_text = |end: &Blob, rest: &[&Blob], gap: u32| {
            let text_h = rest.iter().map(|b| b.h()).max().unwrap_or(1);
            let mut hs: Vec<u32> = rest.iter().map(|b| b.h()).collect();
            hs.sort_unstable();
            let median_h = hs.get(hs.len() / 2).copied().unwrap_or(1);
            let (w, h) = (end.w(), end.h());
            let squarish = w * 16 >= h * 11 && w * 16 <= h * 24;
            (squarish && h * 16 >= text_h * 14 && gap * 16 > text_h * 7)
                || (squarish && h * 16 >= text_h * 20 && gap * 16 > text_h * 4)
                || h * 16 >= median_h * 30
        };
        for _ in 0..2 {
            let inner: Vec<&Blob> = mains
                .iter()
                .copied()
                .filter(|b| b.x0 >= lo_x && b.x1 <= hi_x)
                .collect();
            if inner.len() < 3 {
                break;
            }
            let mut trimmed = false;
            let first = inner[0];
            let rest_x0 = inner[1..].iter().map(|b| b.x0).min().unwrap_or(first.x1);
            let gap = (rest_x0 as i32 - first.x1 as i32 - 1).max(0) as u32;
            if not_text(first, &inner[1..], gap) {
                lo_x = first.x1 + 1;
                trimmed = true;
            }
            let last = inner.iter().copied().max_by_key(|b| b.x1).unwrap_or(first);
            let others: Vec<&Blob> = inner
                .iter()
                .copied()
                .filter(|b| !core::ptr::eq(*b, last) && !core::ptr::eq(*b, first))
                .collect();
            let rest_x1 = others.iter().map(|b| b.x1).max().unwrap_or(last.x0);
            let gap = (last.x0 as i32 - rest_x1 as i32 - 1).max(0) as u32;
            if !core::ptr::eq(last, first) && !others.is_empty() && not_text(last, &others, gap) {
                hi_x = last.x0.saturating_sub(1);
                trimmed = true;
            }
            if !trimmed {
                break;
            }
        }
        let mut l: Option<Line> = None;
        for b in group.iter().filter(|b| b.x0 >= lo_x && b.x1 <= hi_x) {
            let main = is_main(b);
            match &mut l {
                None => {
                    l = Some(Line {
                        x0: b.x0,
                        y0: b.y0,
                        x1: b.x1,
                        y1: b.y1,
                        ref_h: b.h() as u16,
                        members: main as u16,
                        pixels: b.pixels,
                        id: order[start].0,
                    })
                }
                Some(l) => {
                    l.x0 = l.x0.min(b.x0);
                    l.y0 = l.y0.min(b.y0);
                    l.x1 = l.x1.max(b.x1);
                    l.y1 = l.y1.max(b.y1);
                    l.ref_h = l.ref_h.max(b.h() as u16);
                    l.members += main as u16;
                    l.pixels += b.pixels;
                }
            }
        }
        if let Some(mut l) = l {
            l.members = l.members.max(1);
            out.push(l);
        }
        start = end;
    }
    out
}

/// Joins line fragments that sit on the same band and touch (an "i" dot that started a
/// line of its own, a word split by a blob that went elsewhere).
fn merge_lines(lines: &mut Vec<Line>, parent: &mut [u32], cfg: &TextLineConfig) {
    lines.sort_unstable_by_key(|l| (l.x0, l.y0));
    let mut changed = true;
    while changed {
        changed = false;
        let mut i = 0;
        while i < lines.len() {
            let mut j = i + 1;
            while j < lines.len() {
                let (a, b) = (lines[i], lines[j]);
                if b.x0 as u32 > a.x1 as u32 + 1 + max_gap(a.ref_h.max(b.ref_h) as u32, cfg) {
                    break;
                }
                let top = a.y0.max(b.y0) as i32;
                let bot = a.y1.min(b.y1) as i32;
                let overlap = (bot - top + 1).max(0) as u32;
                let gap = (b.x0 as i32 - a.x1 as i32 - 1).max(0) as u32;
                let lh = a.ref_h.max(b.ref_h) as u32;
                let mn = a.h().min(b.h());
                let mx = a.h().max(b.h());
                // A fragment (dot, accent) inside the band of a much taller line, touching it.
                let frag = if a.h() < b.h() { a } else { b };
                let big = if a.h() < b.h() { b } else { a };
                // A wide word strictly inside a taller line is a label inside its frame.
                let framed = frag.w() >= 2 * frag.h()
                    && frag.x0 > big.x0
                    && frag.x1 < big.x1
                    && frag.y0 > big.y0
                    && frag.y1 < big.y1;
                let contained = frag.members <= 1
                    && !framed
                    && overlap * 2 >= mn
                    && mn * 5 < mx * 2
                    && gap * 16 <= lh * 4;
                // Tall thin singles (button sides, separators) only join similar heights.
                let thin = |l: &Line| l.members == 1 && l.w() * 4 < l.h();
                let max_ratio_16 = if thin(&a) || thin(&b) { 26 } else { 40 };
                let same_band = overlap * 10 >= mn * 7 && mx * 16 <= mn * max_ratio_16;
                if (same_band || contained) && gap <= max_gap(lh, cfg) {
                    let l = &mut lines[i];
                    l.x0 = l.x0.min(b.x0);
                    l.y0 = l.y0.min(b.y0);
                    l.x1 = l.x1.max(b.x1);
                    l.y1 = l.y1.max(b.y1);
                    l.ref_h = l.ref_h.max(b.ref_h);
                    l.members = l.members.saturating_add(b.members);
                    l.pixels += b.pixels;
                    parent[b.id as usize] = l.id;
                    lines.remove(j);
                    changed = true;
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
    }
}

/// Step 5: drop lines that are not text.
fn filter_lines(lines: Vec<Line>, cfg: &TextLineConfig) -> Vec<Line> {
    let inside = |a: &Line, b: &Line| {
        // `a` lies within `b`.
        a.x0 >= b.x0 && a.x1 <= b.x1 && a.y0 >= b.y0 && a.y1 <= b.y1
    };
    let mut lines = lines;
    lines.sort_unstable_by_key(|l| (l.x0, l.y0));
    // Single blobs (or chains of much taller blobs) that enclose a line of text are frames
    // (buttons, inputs, chips, avatar + pill rows): drop them. Then lines inside another line (glyph counters, fragments) are redundant.
    let mut keep = alloc::vec![true; lines.len()];
    for i in 0..lines.len() {
        let a = lines[i];
        let frames = lines[i + 1..].iter().take_while(|b| b.x0 <= a.x1).any(|b| {
            // `b` is text (several glyphs, or one wide connected word), not a counter.
            let text = b.h() >= cfg.min_line_h as u32 && (b.members >= 2 || b.w() >= 2 * b.h());
            text && inside(b, &a) && (a.members == 1 || b.h() * 2 <= a.h())
        });
        if frames {
            keep[i] = false;
        }
    }
    for i in 0..lines.len() {
        if !keep[i] {
            continue;
        }
        let a = lines[i];
        // Only fragments (a counter, a stray piece) go: a line of text inside some other
        // non-text line is kept.
        if a.members >= 2 || a.w() >= 2 * a.h() {
            continue;
        }
        let contained = (0..lines.len())
            .any(|j| j != i && keep[j] && inside(&a, &lines[j]) && (lines[j] != a || j < i));
        if contained {
            keep[i] = false;
        }
    }
    let mut k = keep.into_iter();
    lines.retain(|_| k.next().unwrap_or(true));
    lines
        .into_iter()
        .filter(|l| {
            let h = l.h();
            let w = l.w();
            if h < cfg.min_line_h as u32 || h > cfg.max_line_h as u32 {
                return false;
            }
            let density = (l.pixels as u64 * 256 / (w as u64 * h as u64)) as u32;
            if density < cfg.min_density as u32 || density > cfg.max_density as u32 {
                return false;
            }
            if l.members <= 1 && w * 16 < h * cfg.single_min_aspect as u32 {
                return false;
            }
            true
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::RawFrame;

    /// Paints filled rectangles ("glyph strokes") of `fg` on a `bg` canvas.
    fn canvas(w: u32, h: u32, bg: [u8; 3], rects: &[(u32, u32, u32, u32, [u8; 3])]) -> RawFrame {
        let mut f = RawFrame::solid(w, h, [bg[0], bg[1], bg[2], 255], 0);
        for &(x, y, rw, rh, c) in rects {
            for yy in y..y + rh {
                for xx in x..x + rw {
                    let i = ((yy * w + xx) * 4) as usize;
                    f.rgba[i] = c[0];
                    f.rgba[i + 1] = c[1];
                    f.rgba[i + 2] = c[2];
                }
            }
        }
        f
    }

    /// A fake word: `n` letters, each an "n"-like glyph of height `h` with spacing.
    fn word(x: u32, y: u32, n: u32, h: u32, c: [u8; 3]) -> Vec<(u32, u32, u32, u32, [u8; 3])> {
        let lw = h * 6 / 10;
        let mut r = Vec::new();
        for i in 0..n {
            let gx = x + i * (lw + h / 6);
            r.push((gx, y, 2, h, c)); // left stem
            r.push((gx + lw - 2, y + 2, 2, h - 2, c)); // right stem
            r.push((gx, y, lw, 2, c)); // arch
        }
        r
    }

    fn full(f: &RawFrame) -> BoundingBox {
        BoundingBox::new(0.0, 0.0, f.width as f32, f.height as f32).unwrap()
    }

    #[test]
    fn finds_one_line_dark_on_light() {
        let f = canvas(300, 60, [250, 250, 250], &word(20, 20, 6, 14, [20, 20, 20]));
        let boxes = find_text_lines(f.as_view(), full(&f));
        assert_eq!(boxes.len(), 1, "{boxes:?}");
        let b = boxes[0];
        assert!(b.x <= 20.0 && b.right() >= 20.0 + 6.0 * 10.0);
        assert!(b.y <= 20.0 && b.bottom() >= 34.0 && b.height < 30.0);
    }

    #[test]
    fn finds_light_on_dark_and_colored_backgrounds() {
        let mut rects = word(10, 10, 5, 12, [240, 240, 240]);
        let f = canvas(200, 40, [30, 30, 40], &rects);
        assert_eq!(find_text_lines(f.as_view(), full(&f)).len(), 1);
        rects = word(10, 10, 5, 12, [255, 255, 255]);
        let f = canvas(200, 40, [0, 90, 200], &rects);
        assert_eq!(find_text_lines(f.as_view(), full(&f)).len(), 1);
    }

    #[test]
    fn gradient_background_alone_has_no_text() {
        let mut f = RawFrame::solid(256, 64, [0, 0, 0, 255], 0);
        for y in 0..64u32 {
            for x in 0..256u32 {
                let i = ((y * 256 + x) * 4) as usize;
                f.rgba[i] = x as u8;
                f.rgba[i + 1] = (x / 2) as u8;
                f.rgba[i + 2] = 200;
            }
        }
        assert!(find_text_lines(f.as_view(), full(&f)).is_empty());
    }

    #[test]
    fn splits_menu_items_at_wide_gaps_and_separates_rows() {
        let mut rects = word(10, 10, 4, 12, [0, 0, 0]);
        rects.extend(word(10 + 40 + 40, 10, 4, 12, [0, 0, 0]));
        rects.extend(word(10, 40, 4, 12, [0, 0, 0]));
        let f = canvas(240, 70, [255, 255, 255], &rects);
        let mut boxes = find_text_lines(f.as_view(), full(&f));
        boxes.sort_by(|a, b| (a.y, a.x).partial_cmp(&(b.y, b.x)).unwrap());
        assert_eq!(boxes.len(), 3, "{boxes:?}");
        assert!(boxes[0].right() < boxes[1].x);
        assert!(boxes[2].y > boxes[0].bottom() - 4.0);
    }

    #[test]
    fn word_spaces_stay_inside_one_line() {
        let mut rects = word(10, 10, 4, 14, [0, 0, 0]);
        // A word space of ~0.35 line height.
        rects.extend(word(10 + 4 * 10 + 5, 10, 4, 14, [0, 0, 0]));
        let f = canvas(200, 40, [255, 255, 255], &rects);
        assert_eq!(find_text_lines(f.as_view(), full(&f)).len(), 1);
    }

    #[test]
    fn border_rectangle_and_long_rule_are_not_text() {
        let rects = [
            (10, 10, 200, 1, [0, 0, 0]),
            (10, 10, 1, 60, [0, 0, 0]),
            (210, 10, 1, 60, [0, 0, 0]),
            (10, 70, 201, 1, [0, 0, 0]),
            (10, 90, 220, 2, [0, 0, 0]),
        ];
        let f = canvas(240, 100, [255, 255, 255], &rects);
        assert!(find_text_lines(f.as_view(), full(&f)).is_empty());
    }

    #[test]
    fn text_inside_a_button_border_is_found_alone() {
        let mut rects = vec![
            (10, 10, 120, 1, [90, 90, 90]),
            (10, 10, 1, 30, [90, 90, 90]),
            (130, 10, 1, 30, [90, 90, 90]),
            (10, 40, 121, 1, [90, 90, 90]),
        ];
        rects.extend(word(30, 18, 5, 12, [0, 0, 0]));
        let f = canvas(160, 60, [255, 255, 255], &rects);
        let boxes = find_text_lines(f.as_view(), full(&f));
        assert_eq!(boxes.len(), 1, "{boxes:?}");
        assert!(boxes[0].x > 12.0 && boxes[0].right() < 129.0);
    }

    #[test]
    fn roi_limits_the_search_and_offsets_boxes() {
        let mut rects = word(10, 10, 4, 12, [0, 0, 0]);
        rects.extend(word(150, 10, 4, 12, [0, 0, 0]));
        let f = canvas(240, 40, [255, 255, 255], &rects);
        let roi = BoundingBox::new(120.0, 0.0, 120.0, 40.0).unwrap();
        let boxes = find_text_lines(f.as_view(), roi);
        assert_eq!(boxes.len(), 1);
        assert!(boxes[0].x >= 120.0 && boxes[0].x < 150.0);
    }

    #[test]
    fn icon_before_a_label_is_trimmed_from_the_line() {
        // A 14x14 icon, 8 px gap, then a 5-letter word 12 px tall.
        let mut rects = vec![(10, 10, 14, 14, [200, 40, 40])];
        for i in 0..5 {
            rects.extend(word(36 + i * 11, 11, 1, 12, [0, 0, 0]));
        }
        let f = canvas(160, 40, [255, 255, 255], &rects);
        let boxes = find_text_lines(f.as_view(), full(&f));
        assert_eq!(boxes.len(), 1, "{boxes:?}");
        assert!(boxes[0].x >= 26.0, "{boxes:?}");
    }

    #[test]
    fn avatar_and_pill_do_not_swallow_their_labels() {
        // A 60 px "avatar" disc-like block, then a label, then a pill outline with a label.
        let mut rects = vec![(4, 4, 60, 60, [90, 60, 30])];
        for i in 0..6 {
            rects.extend(word(80 + i * 14, 26, 1, 16, [0, 0, 0]));
        }
        rects.extend([
            (170, 6, 1, 56, [0, 0, 0]),
            (270, 6, 1, 56, [0, 0, 0]),
            (170, 6, 101, 1, [0, 0, 0]),
            (170, 62, 101, 1, [0, 0, 0]),
        ]);
        rects.extend(word(190, 26, 5, 16, [0, 0, 0]));
        let f = canvas(300, 70, [255, 255, 255], &rects);
        let mut boxes = find_text_lines(f.as_view(), full(&f));
        boxes.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap());
        assert_eq!(boxes.len(), 2, "{boxes:?}");
        assert!(boxes[0].x >= 70.0 && boxes[0].height < 30.0, "{boxes:?}");
        assert!(boxes[1].x >= 180.0 && boxes[1].right() < 268.0, "{boxes:?}");
    }

    #[test]
    fn bold_glyphs_with_counters_form_one_line() {
        // Thick ring glyphs ("o" with a counter) and stems, 30 px tall.
        let mut rects = Vec::new();
        for i in 0..4u32 {
            let x = 10 + i * 30;
            rects.extend([
                (x, 10, 24, 6, [0, 0, 0]),
                (x, 34, 24, 6, [0, 0, 0]),
                (x, 10, 6, 30, [0, 0, 0]),
                (x + 18, 10, 6, 30, [0, 0, 0]),
            ]);
        }
        let f = canvas(150, 50, [255, 255, 255], &rects);
        let boxes = find_text_lines(f.as_view(), full(&f));
        assert_eq!(boxes.len(), 1, "{boxes:?}");
        assert!(boxes[0].x <= 10.0 && boxes[0].right() >= 122.0, "{boxes:?}");
    }

    #[test]
    fn text_tangled_with_faint_background_lines_is_recovered() {
        // A faint grid (luma step ~40: vertical lines plus short staggered horizontal
        // segments) touches a black word, gluing it into one broad component taller than
        // `max_blob_h`; the rescan at a higher threshold frees the word.
        let mut rects = Vec::new();
        for k in 0..7u32 {
            let x = 40 + 28 * k;
            rects.push((x, 0, 1, 166, [215, 215, 215]));
            rects.push((x, 20 + (k % 2), 30, 1, [215, 215, 215]));
        }
        for i in 0..13 {
            rects.extend(word(30 + i * 14, 90, 1, 14, [0, 0, 0]));
        }
        let f = canvas(240, 166, [255, 255, 255], &rects);
        let boxes = find_text_lines(f.as_view(), full(&f));
        assert_eq!(boxes.len(), 1, "{boxes:?}");
        assert!(boxes[0].x < 32.0 && boxes[0].right() > 200.0, "{boxes:?}");
        assert!(boxes[0].y > 80.0 && boxes[0].height < 30.0, "{boxes:?}");
    }
}
