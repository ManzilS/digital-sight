//! Regions: which window or screen bar each element is in.
//!
//! The detector almost never reports whole windows, so windows are found from pixels, starting
//! from something it does find reliably: a window's minimize / maximize / close trio (a
//! `WindowControls` group) marks the window's top-right corner.
//!
//! - **Left edge:** walk left along a row just inside the title bar's top, while the color
//!   stays the title bar's. The first solid run of a different color is the desktop (or another
//!   window) beyond the window's left edge.
//! - **Bottom edge:** walk down the window's right border, where the window's color meets the
//!   desktop's, until that seam ends. A maximized window (its border at the screen edge) uses its
//!   left border instead, or runs to the bottom of the screen.
//!
//! System bars come from layout rows: a row along the bottom of the screen is the taskbar (or a
//! phone's navigation bar), and one along the top of a portrait screen is the status bar.
//!
//! Each element gets the id of the smallest region its center falls in, so a dialog or window in
//! front wins over the one behind it.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::contracts::{
    BoundingBox, ElementGroup, ElementRole, GroupKind, RawFrameView, Region, RegionKind, UiElement,
};

/// Colors closer than this (max channel difference) count as the same surface.
const SAME_COLOR: i32 = 14;
/// Minimum contrast for a border seam between a window and what's behind it.
const SEAM_CONTRAST: i32 = 18;
/// Consecutive different pixels that mean the title bar has ended.
const EDGE_RUN: u32 = 6;
/// Rows without a seam tolerated while following a border down (shadows, rounded corners).
const SEAM_GAP: u32 = 12;

/// Finds windows and screen bars, sets each element's `region`, and returns the regions.
pub fn find_regions(
    frame: RawFrameView<'_>,
    elements: &mut [UiElement],
    groups: &[ElementGroup],
) -> Vec<Region> {
    for el in elements.iter_mut() {
        el.region = None;
    }
    if frame.width < 16 || frame.height < 16 {
        return Vec::new();
    }
    let mut regions: Vec<Region> = Vec::new();

    for g in groups
        .iter()
        .filter(|g| g.kind == GroupKind::WindowControls)
    {
        if let Some(bounds) = window_from_controls(frame, g.bounds) {
            let label = window_title(elements, g, bounds);
            push(&mut regions, RegionKind::Window, label, bounds);
        }
    }

    let portrait = frame.height > frame.width;
    let (fw, fh) = (frame.width as f32, frame.height as f32);
    let rows = groups.iter().filter(|g| g.kind == GroupKind::Row);
    let bottom_rows: Vec<&ElementGroup> = rows
        .clone()
        .filter(|g| g.bounds.center().1 >= fh * 0.90)
        .collect();
    if let Some(top_y) = bottom_rows.iter().map(|g| g.bounds.y).reduce(f32::min) {
        let pad = bottom_rows
            .iter()
            .map(|g| g.bounds.height)
            .fold(0.0, f32::max)
            * 0.25;
        let y = (top_y - pad).max(0.0);
        if let Ok(b) = BoundingBox::new(0.0, y, fw, fh - y) {
            let name = if portrait {
                "navigation bar"
            } else {
                "taskbar"
            };
            push(
                &mut regions,
                RegionKind::SystemBar,
                Some(name.to_string()),
                b,
            );
        }
    }
    if portrait {
        let top_rows: Vec<&ElementGroup> =
            rows.filter(|g| g.bounds.center().1 <= fh * 0.05).collect();
        if let Some(bottom) = top_rows.iter().map(|g| g.bounds.bottom()).reduce(f32::max) {
            let pad = top_rows.iter().map(|g| g.bounds.height).fold(0.0, f32::max) * 0.25;
            if let Ok(b) = BoundingBox::new(0.0, 0.0, fw, (bottom + pad).min(fh)) {
                push(
                    &mut regions,
                    RegionKind::SystemBar,
                    Some("status bar".to_string()),
                    b,
                );
            }
        }
    }

    // A window never extends over the taskbar.
    let bar_top = regions
        .iter()
        .filter(|r| r.kind == RegionKind::SystemBar && r.bounds.y > 0.0)
        .map(|r| r.bounds.y)
        .reduce(f32::min);
    if let Some(bar_top) = bar_top {
        for r in regions.iter_mut().filter(|r| r.kind == RegionKind::Window) {
            if r.bounds.bottom() > bar_top && r.bounds.y < bar_top {
                r.bounds.height = bar_top - r.bounds.y;
            }
        }
    }

    // 0. A card in front of a page that is dimmed but still readable (E139).
    let front = crate::front::find_front_card(frame, elements);
    if let Some(card) = front {
        push_in_front(&mut regions, elements, card);
    }

    // 1. Dialogs / Popups from medium Container elements with >= 3 border seams and >= 2 enclosed elements.
    for el in elements
        .iter()
        .filter(|e| front.is_none() && e.role == ElementRole::Container)
    {
        let b = el.bounds;
        if b.width >= 140.0
            && b.width <= fw * 0.72
            && b.height >= 90.0
            && b.height <= fh * 0.72
            && b.area() <= 0.50 * fw * fh
        {
            let enclosed = elements
                .iter()
                .filter(|other| {
                    other.id != el.id
                        && b.contains(other.bounds.center().0, other.bounds.center().1)
                })
                .count();
            if enclosed >= 2 && count_border_seams(frame, b) >= 3 {
                let label = dialog_title(elements, b).or_else(|| {
                    el.label
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !is_dismiss_label(s) && !s.is_empty())
                        .map(ToString::to_string)
                });
                push(&mut regions, RegionKind::Dialog, label, b);
            }
        }
    }

    // 2. Scrim-backed dialogs: dark/low-contrast outer border ring (48px inset) + brighter/uniform interior card.
    if let Some(dialog_box) = detect_scrim_dialog(frame, elements, &regions) {
        push_in_front(&mut regions, elements, dialog_box);
    }

    // 3. Open Context / Dropdown Menus: Column of >= 3 compact items (width <= 360) with uniform interior + >= 3 seams.
    for g in groups
        .iter()
        .filter(|g| g.kind == GroupKind::Column && g.members.len() >= 3 && g.bounds.width <= 360.0)
    {
        if let Some(menu_box) = detect_menu_box(frame, g.bounds) {
            push(
                &mut regions,
                RegionKind::Dialog,
                Some("menu".to_string()),
                menu_box,
            );
        }
    }

    for el in elements.iter_mut() {
        let (cx, cy) = el.bounds.center();
        el.region = regions
            .iter()
            .filter(|r| r.bounds.contains(cx, cy))
            .min_by(|a, b| a.bounds.area().total_cmp(&b.bounds.area()))
            .map(|r| r.id.clone());
    }
    regions
}

fn push(regions: &mut Vec<Region>, kind: RegionKind, label: Option<String>, bounds: BoundingBox) {
    let id = format!(
        "{}@{},{}",
        kind.slug(),
        (bounds.x / 8.0) as i32 * 8,
        (bounds.y / 8.0) as i32 * 8
    );
    if regions.iter().any(|r| r.id == id) {
        return;
    }
    regions.push(Region {
        id,
        kind,
        label,
        bounds,
        dims_page: false,
    });
}

fn push_in_front(regions: &mut Vec<Region>, elements: &[UiElement], card: BoundingBox) {
    push(
        regions,
        RegionKind::Dialog,
        dialog_title(elements, card),
        card,
    );
    if let Some(r) = regions.last_mut() {
        r.dims_page = r.kind == RegionKind::Dialog;
    }
}

fn diff(a: [u8; 4], b: [u8; 4]) -> i32 {
    (0..3)
        .map(|i| (a[i] as i32 - b[i] as i32).abs())
        .max()
        .unwrap_or(0)
}

fn px(frame: RawFrameView<'_>, x: i64, y: i64) -> Option<[u8; 4]> {
    if x < 0 || y < 0 || x >= frame.width as i64 || y >= frame.height as i64 {
        None
    } else {
        Some(frame.rgba_at(x as u32, y as u32))
    }
}

/// A window's side edge at `x`: from `y0` down, the color on either side of `x` differs on at
/// least half of the rows sampled.
fn is_side_seam(frame: RawFrameView<'_>, x: i64, y0: i64) -> bool {
    let (mut hits, mut samples) = (0u32, 0u32);
    let mut y = y0;
    while y < (y0 + 160).min(frame.height as i64) {
        if let (Some(inside), Some(outside)) = (px(frame, x + 1, y), px(frame, x - 3, y)) {
            samples += 1;
            if diff(inside, outside) > SEAM_CONTRAST {
                hits += 1;
            }
        }
        y += 4;
    }
    samples >= 8 && hits * 2 >= samples
}

fn window_from_controls(frame: RawFrameView<'_>, controls: BoundingBox) -> Option<BoundingBox> {
    let top = controls.y.max(0.0) as i64;
    let right = (controls.right().ceil_to_i64()).min(frame.width as i64);
    let row = top + 3;

    // Left edge: follow the title bar's color leftward from just left of the controls. A tabbed
    // or gradient title bar (Firefox, Chrome, Edge) changes color inside the window too, so a
    // color change only counts as the edge when it carries on down the window's side as a
    // vertical seam; otherwise the walk goes on with the new color. Without this, Firefox's
    // window began at its tab strip's gradient, 720 px in, and split the page in two.
    let start = controls.x as i64 - 6;
    let mut bg = px(frame, start, row)?;
    let mut left = 0i64;
    let mut run = 0u32;
    let mut x = start;
    let below_title = top + controls.height as i64;
    while x >= 0 {
        let p = px(frame, x, row)?;
        if diff(p, bg) > SAME_COLOR {
            run += 1;
            if run >= EDGE_RUN {
                let cand = x + EDGE_RUN as i64;
                if is_side_seam(frame, cand, below_title) {
                    left = cand;
                    break;
                }
                bg = p;
                run = 0;
            }
        } else {
            run = 0;
        }
        x -= 1;
    }

    // Bottom edge: follow a vertical border seam down from the title bar.
    let start_y = top + controls.height as i64;
    let follow = |inside: i64, outside: i64| -> Option<i64> {
        px(frame, outside, start_y)?;
        let mut last = None;
        let mut gap = 0u32;
        let mut y = start_y;
        while y < frame.height as i64 {
            let seam = match (px(frame, inside, y), px(frame, outside, y)) {
                (Some(a), Some(b)) => diff(a, b) > SEAM_CONTRAST,
                _ => false,
            };
            if seam {
                last = Some(y);
                gap = 0;
            } else {
                gap += 1;
                if gap > SEAM_GAP {
                    break;
                }
            }
            y += 1;
        }
        last
    };
    let min_height = controls.height as i64 * 2;
    let bottom = [follow(right - 3, right + 2), follow(left + 2, left - 3)]
        .into_iter()
        .flatten()
        .filter(|&b| b - top >= min_height)
        .max()
        .unwrap_or(frame.height as i64 - 1);

    let (x0, y0) = (left as f32, top as f32);
    BoundingBox::new(x0, y0, right as f32 - x0, (bottom + 1) as f32 - y0).ok()
}

trait CeilToI64 {
    fn ceil_to_i64(self) -> i64;
}

impl CeilToI64 for f32 {
    fn ceil_to_i64(self) -> i64 {
        let t = self as i64;
        if (t as f32) < self {
            t + 1
        } else {
            t
        }
    }
}

/// The window's title: the first text left of the controls in the title bar band.
fn window_title(
    elements: &[UiElement],
    controls: &ElementGroup,
    window: BoundingBox,
) -> Option<String> {
    let band_top = controls.bounds.y - 2.0;
    let band_bottom = controls.bounds.bottom() + 2.0;
    elements
        .iter()
        .filter(|e| !controls.members.contains(&e.id))
        .filter(|e| {
            let (cx, cy) = e.bounds.center();
            cy >= band_top && cy <= band_bottom && cx >= window.x && cx < controls.bounds.x
        })
        .filter_map(|e| {
            let label = e.label.as_deref()?.trim();
            (label.chars().filter(|c| c.is_alphanumeric()).count() >= 2)
                .then_some((e.bounds.x, label))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, l)| l.to_string())
}

fn is_dismiss_label(label: &str) -> bool {
    let t = label.trim();
    t.eq_ignore_ascii_case("close") || t.eq_ignore_ascii_case("x") || t == "×"
}

fn dialog_title(elements: &[UiElement], bounds: BoundingBox) -> Option<String> {
    elements
        .iter()
        .filter(|e| matches!(e.role, ElementRole::TextLabel | ElementRole::Button))
        .filter(|e| {
            let (cx, cy) = e.bounds.center();
            bounds.contains(cx, cy)
        })
        .filter_map(|e| {
            let label = e.label.as_deref()?.trim();
            if is_dismiss_label(label) || label.chars().filter(|c| c.is_alphanumeric()).count() < 2
            {
                None
            } else {
                let role_rank = if e.role == ElementRole::TextLabel {
                    0u8
                } else {
                    1u8
                };
                Some((role_rank, e.bounds.y, e.bounds.x, label))
            }
        })
        .min_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.total_cmp(&b.1))
                .then_with(|| a.2.total_cmp(&b.2))
        })
        .map(|(_, _, _, l)| l.to_string())
}

fn count_border_seams(frame: RawFrameView<'_>, b: BoundingBox) -> u8 {
    let x0 = b.x as i64;
    let y0 = b.y as i64;
    let x1 = (b.right().ceil_to_i64() - 1).max(x0);
    let y1 = (b.bottom().ceil_to_i64() - 1).max(y0);

    let check_horiz = |y_in: i64, y_out: i64| -> bool {
        let span = (x1 - x0 - 8).max(1);
        let step = (span / 10).max(1);
        let mut hits = 0u32;
        let mut total = 0u32;
        let mut x = x0 + 4;
        while x <= x1 - 4 {
            if let (Some(a), Some(c)) = (px(frame, x, y_in), px(frame, x, y_out)) {
                total += 1;
                if diff(a, c) > SEAM_CONTRAST {
                    hits += 1;
                }
            }
            x += step;
        }
        total > 0 && hits * 2 >= total
    };

    let check_vert = |x_in: i64, x_out: i64| -> bool {
        let span = (y1 - y0 - 8).max(1);
        let step = (span / 10).max(1);
        let mut hits = 0u32;
        let mut total = 0u32;
        let mut y = y0 + 4;
        while y <= y1 - 4 {
            if let (Some(a), Some(c)) = (px(frame, x_in, y), px(frame, x_out, y)) {
                total += 1;
                if diff(a, c) > SEAM_CONTRAST {
                    hits += 1;
                }
            }
            y += step;
        }
        total > 0 && hits * 2 >= total
    };

    let mut seams = 0u8;
    if check_horiz(y0 + 2, y0 - 2) {
        seams += 1;
    }
    if check_horiz(y1 - 2, y1 + 2) {
        seams += 1;
    }
    if check_vert(x0 + 2, x0 - 2) {
        seams += 1;
    }
    if check_vert(x1 - 2, x1 + 2) {
        seams += 1;
    }
    seams
}

fn luma_at(p: [u8; 4]) -> f32 {
    0.299 * (p[0] as f32) + 0.587 * (p[1] as f32) + 0.114 * (p[2] as f32)
}

/// Fast pixel-only check for a bright modal card centered inside a dark dimmed scrim.
/// Returns the card's bounding box (padded slightly) when the outer 48px ring is dark
/// (`mean_luma < 110`) and a compact interior rectangle (`12%..65%` of frame area) stands
/// distinctly brighter (`luma >= ring_luma + 55`). Used to prune background SAHI tiles.
pub fn detect_dark_scrim_card(frame: RawFrameView<'_>) -> Option<BoundingBox> {
    let (w, h) = (frame.width as i64, frame.height as i64);
    let inset = 48i64.min(w / 6).min(h / 6);
    if inset < 12 || w < 240 || h < 180 {
        return None;
    }
    let mut ring_sum = 0.0f32;
    let mut ring_n = 0u32;
    let mut y = 4i64;
    while y < h - 4 {
        let mut x = 4i64;
        while x < w - 4 {
            if x < inset || x >= w - inset || y < inset || y >= h - inset {
                if let Some(p) = px(frame, x, y) {
                    ring_sum += luma_at(p);
                    ring_n += 1;
                }
            }
            x += 12;
        }
        y += 12;
    }
    if ring_n == 0 {
        return None;
    }
    let ring_luma = ring_sum / (ring_n as f32);
    if ring_luma >= 105.0 {
        return None;
    }
    let bright_thresh = (ring_luma + 60.0).min(220.0);
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (w, h, 0i64, 0i64);
    let mut bright_n = 0u32;
    let mut y = inset;
    while y < h - inset {
        let mut x = inset;
        while x < w - inset {
            if let Some(p) = px(frame, x, y) {
                if luma_at(p) >= bright_thresh {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                    bright_n += 1;
                }
            }
            x += 8;
        }
        y += 8;
    }
    if bright_n < 40 || max_x <= min_x + 120 || max_y <= min_y + 80 {
        return None;
    }
    let pad = 24.0f32;
    let x0 = (min_x as f32 - pad).max(0.0);
    let y0 = (min_y as f32 - pad).max(0.0);
    let x1 = (max_x as f32 + pad).min(w as f32);
    let y1 = (max_y as f32 + pad).min(h as f32);
    let bw = x1 - x0;
    let bh = y1 - y0;
    let area_ratio = (bw * bh) / ((w * h) as f32);
    if !(0.05..=0.65).contains(&area_ratio) {
        return None;
    }
    let card = BoundingBox::new(x0, y0, bw, bh).ok()?;
    if count_border_seams(frame, card) >= 2 {
        Some(card)
    } else {
        None
    }
}

fn detect_scrim_dialog(
    frame: RawFrameView<'_>,
    elements: &[UiElement],
    existing_regions: &[Region],
) -> Option<BoundingBox> {
    if existing_regions
        .iter()
        .any(|r| r.kind == RegionKind::Dialog)
    {
        return None;
    }
    let inset = 48i64
        .min((frame.width as i64) / 6)
        .min((frame.height as i64) / 6);
    if inset < 8 {
        return None;
    }
    let mut luma_sum = 0.0f32;
    let mut edge_sum = 0.0f32;
    let mut count = 0u32;
    let w = frame.width as i64;
    let h = frame.height as i64;
    let mut y = 2i64;
    while y < h - 1 {
        let mut x = 2i64;
        while x < w - 1 {
            let in_ring = x < inset || x >= w - inset || y < inset || y >= h - inset;
            if in_ring {
                if let (Some(p), Some(pr), Some(pd)) =
                    (px(frame, x, y), px(frame, x + 1, y), px(frame, x, y + 1))
                {
                    let l = luma_at(p);
                    luma_sum += l;
                    edge_sum += (l - luma_at(pr)).abs() + (l - luma_at(pd)).abs();
                    count += 1;
                }
            }
            x += 8;
        }
        y += 8;
    }
    if count == 0 {
        return None;
    }
    let ring_luma = luma_sum / (count as f32);
    let _ring_edge = edge_sum / (count as f32);
    // A dimmed scrim must actually be dark; clean light page margins have low edge energy too.
    if ring_luma >= 115.0 {
        return None;
    }

    // Find interior elements (outside the 48px ring or at least not touching screen edges).
    let interior: Vec<&UiElement> = elements
        .iter()
        .filter(|e| {
            let (cx, cy) = e.bounds.center();
            cx >= inset as f32
                && cx <= (w - inset) as f32
                && cy >= inset as f32
                && cy <= (h - inset) as f32
        })
        .collect();
    if interior.len() < 2 {
        return None;
    }
    let mut u = interior[0].bounds;
    for e in &interior[1..] {
        u = u.union(&e.bounds);
    }

    // Probe just outside the element union to find the card's background color.
    let (ucx, ucy) = u.center();
    let probes = [
        (u.x as i64 - 4, ucy as i64),
        (u.right().ceil_to_i64() + 4, ucy as i64),
        (ucx as i64, u.y as i64 - 4),
        (ucx as i64, u.bottom().ceil_to_i64() + 4),
    ];
    let card_bg = probes
        .into_iter()
        .filter_map(|(px_x, px_y)| px(frame, px_x, px_y))
        .filter(|&p| luma_at(p) > ring_luma + 20.0)
        .max_by(|&a, &b| luma_at(a).total_cmp(&luma_at(b)))?;

    let walk = |start_x: i64, start_y: i64, dx: i64, dy: i64| -> i64 {
        let mut x = start_x;
        let mut y = start_y;
        let mut run = 0u32;
        let mut last_same = if dx != 0 { start_x } else { start_y };
        while x >= 0 && x < w && y >= 0 && y < h {
            if let Some(p) = px(frame, x, y) {
                if diff(p, card_bg) <= SAME_COLOR {
                    run = 0;
                    last_same = if dx != 0 { x } else { y };
                } else {
                    run += 1;
                    if run >= 4 {
                        break;
                    }
                }
            }
            x += dx;
            y += dy;
        }
        last_same
    };

    let left = walk((u.x as i64 - 2).max(0), ucy as i64, -1, 0);
    let right = walk((u.right().ceil_to_i64() + 2).min(w - 1), ucy as i64, 1, 0);
    let top = walk(ucx as i64, (u.y as i64 - 2).max(0), 0, -1);
    let bottom = walk(ucx as i64, (u.bottom().ceil_to_i64() + 2).min(h - 1), 0, 1);

    let bw = (right - left + 1) as f32;
    let bh = (bottom - top + 1) as f32;
    let fw = frame.width as f32;
    let fh = frame.height as f32;
    if bw < 120.0 || bw > fw * 0.92 || bh < 80.0 || bh > fh * 0.92 || bw * bh > 0.85 * fw * fh {
        return None;
    }
    let card = BoundingBox::new(left as f32, top as f32, bw, bh).ok()?;
    if count_border_seams(frame, card) >= 3 {
        Some(card)
    } else {
        None
    }
}

fn detect_menu_box(frame: RawFrameView<'_>, col_bounds: BoundingBox) -> Option<BoundingBox> {
    let fw = frame.width as i64;
    let fh = frame.height as i64;
    let (cx, cy) = col_bounds.center();
    let sample_x = (col_bounds.x as i64 - 2).clamp(0, fw - 1);
    let menu_bg = px(frame, sample_x, (cy as i64).clamp(0, fh - 1))?;

    let walk_edge = |start_x: i64, start_y: i64, dx: i64, dy: i64| -> i64 {
        let mut x = start_x;
        let mut y = start_y;
        let mut last = if dx != 0 { start_x } else { start_y };
        for _ in 0..24 {
            if x < 0 || x >= fw || y < 0 || y >= fh {
                break;
            }
            if let Some(p) = px(frame, x, y) {
                if diff(p, menu_bg) <= SAME_COLOR {
                    last = if dx != 0 { x } else { y };
                } else {
                    break;
                }
            }
            x += dx;
            y += dy;
        }
        last
    };

    let x0 = walk_edge((col_bounds.x as i64 - 1).max(0), cy as i64, -1, 0);
    let x1 = walk_edge(
        (col_bounds.right().ceil_to_i64()).min(fw - 1),
        cy as i64,
        1,
        0,
    );
    let y0 = walk_edge(cx as i64, (col_bounds.y as i64 - 1).max(0), 0, -1);
    let y1 = walk_edge(
        cx as i64,
        (col_bounds.bottom().ceil_to_i64()).min(fh - 1),
        0,
        1,
    );

    let candidate = BoundingBox::new(
        x0 as f32,
        y0 as f32,
        (x1 - x0 + 1) as f32,
        (y1 - y0 + 1) as f32,
    )
    .ok()?;
    if candidate.width > 360.0 || candidate.height < 40.0 {
        return None;
    }
    if count_border_seams(frame, candidate) < 3 {
        return None;
    }
    // Check uniform interior background along a vertical strip inside the left edge.
    let sx = (candidate.x as i64 + 2).min(fw - 1);
    let sy0 = candidate.y as i64 + 3;
    let sy1 = candidate.bottom() as i64 - 3;
    let ref_px = px(frame, sx, sy0)?;
    let mut total = 0u32;
    let mut same = 0u32;
    let mut y = sy0;
    while y <= sy1 {
        if let Some(p) = px(frame, sx, y) {
            total += 1;
            if diff(p, ref_px) <= SAME_COLOR {
                same += 1;
            }
        }
        y += 4;
    }
    if total >= 3 && same * 4 >= total * 3 {
        Some(candidate)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{ElementRole, RawFrame, TierLevel};
    use crate::layout::group_elements;
    use alloc::vec;

    fn fill(frame: &mut RawFrame, x0: u32, y0: u32, w: u32, h: u32, color: [u8; 4]) {
        for y in y0..(y0 + h).min(frame.height) {
            for x in x0..(x0 + w).min(frame.width) {
                let i = ((y as usize) * (frame.width as usize) + x as usize) * 4;
                frame.rgba[i..i + 4].copy_from_slice(&color);
            }
        }
    }

    fn el(id: &str, role: ElementRole, label: &str, x: f32, y: f32, w: f32, h: f32) -> UiElement {
        UiElement {
            id: id.to_string(),
            role,
            label: if label.is_empty() {
                None
            } else {
                Some(label.to_string())
            },
            bounds: BoundingBox::new(x, y, w, h).unwrap(),
            safe_point: None,
            calibrated: None,
            confidence: 0.9,
            provenance: TierLevel::T1Onnx,
            state: None,
            parts: Vec::new(),
            group: None,
            region: None,
        }
    }

    #[test]
    fn finds_window_from_its_controls_and_the_taskbar() {
        // Black desktop, a dark gray window at (300,100) 500x400 with a lighter title bar, and a
        // taskbar along the bottom.
        let mut frame = RawFrame::solid(1200, 800, [0, 0, 0, 255], 1);
        fill(&mut frame, 300, 100, 500, 400, [32, 32, 32, 255]);
        fill(&mut frame, 300, 100, 500, 32, [44, 44, 44, 255]);
        fill(&mut frame, 0, 752, 1200, 48, [28, 28, 40, 255]);
        let mut els = vec![
            el(
                "title",
                ElementRole::TextLabel,
                "Downloads",
                320.0,
                108.0,
                90.0,
                16.0,
            ),
            el(
                "min",
                ElementRole::Icon,
                "Minimize",
                662.0,
                100.0,
                46.0,
                32.0,
            ),
            el(
                "max",
                ElementRole::Icon,
                "Maximize",
                708.0,
                100.0,
                46.0,
                32.0,
            ),
            el(
                "close",
                ElementRole::Icon,
                "Close",
                754.0,
                100.0,
                46.0,
                32.0,
            ),
            el(
                "file",
                ElementRole::TextLabel,
                "notes.txt",
                340.0,
                200.0,
                120.0,
                20.0,
            ),
            el("start", ElementRole::Icon, "", 500.0, 760.0, 32.0, 32.0),
            el("search", ElementRole::Icon, "", 540.0, 760.0, 32.0, 32.0),
            el("files", ElementRole::Icon, "", 580.0, 760.0, 32.0, 32.0),
            el(
                "desk",
                ElementRole::Icon,
                "Recycle Bin",
                10.0,
                10.0,
                70.0,
                74.0,
            ),
        ];
        let groups = group_elements(&mut els);
        let regions = find_regions(frame.as_view(), &mut els, &groups);

        let win = regions
            .iter()
            .find(|r| r.kind == RegionKind::Window)
            .expect("window");
        assert_eq!(win.label.as_deref(), Some("Downloads"));
        let b = win.bounds;
        assert!((b.x - 300.0).abs() <= 2.0, "{b:?}");
        assert!((b.y - 100.0).abs() <= 2.0, "{b:?}");
        assert!((b.right() - 800.0).abs() <= 2.0, "{b:?}");
        assert!((b.bottom() - 500.0).abs() <= 2.0, "{b:?}");

        let bar = regions
            .iter()
            .find(|r| r.kind == RegionKind::SystemBar)
            .expect("taskbar");
        assert_eq!(bar.label.as_deref(), Some("taskbar"));

        let region_of = |id: &str| els.iter().find(|e| e.id == id).unwrap().region.clone();
        assert_eq!(region_of("file"), Some(win.id.clone()));
        assert_eq!(region_of("close"), Some(win.id.clone()));
        assert_eq!(region_of("search"), Some(bar.id.clone()));
        assert_eq!(region_of("desk"), None);
    }

    #[test]
    fn maximized_window_runs_to_the_taskbar() {
        let mut frame = RawFrame::solid(1000, 700, [30, 30, 30, 255], 1);
        fill(&mut frame, 0, 0, 1000, 32, [44, 44, 44, 255]);
        fill(&mut frame, 0, 652, 1000, 48, [28, 28, 40, 255]);
        let mut els = vec![
            el("min", ElementRole::Icon, "Minimize", 862.0, 0.0, 46.0, 32.0),
            el("max", ElementRole::Icon, "Restore", 908.0, 0.0, 46.0, 32.0),
            el("close", ElementRole::Icon, "Close", 954.0, 0.0, 46.0, 32.0),
            el("a", ElementRole::Icon, "", 400.0, 660.0, 32.0, 32.0),
            el("b", ElementRole::Icon, "", 440.0, 660.0, 32.0, 32.0),
            el("c", ElementRole::Icon, "", 480.0, 660.0, 32.0, 32.0),
        ];
        let groups = group_elements(&mut els);
        let regions = find_regions(frame.as_view(), &mut els, &groups);
        let win = regions
            .iter()
            .find(|r| r.kind == RegionKind::Window)
            .expect("window");
        assert!(
            win.bounds.x <= 1.0 && win.bounds.y <= 1.0,
            "{:?}",
            win.bounds
        );
        let bar = regions
            .iter()
            .find(|r| r.kind == RegionKind::SystemBar)
            .expect("taskbar");
        assert!(
            (win.bounds.bottom() - bar.bounds.y).abs() <= 1.0,
            "{:?} {:?}",
            win.bounds,
            bar.bounds
        );
    }

    #[test]
    fn detects_centered_modal_dialog_over_scrim() {
        // Dark scrim across the whole frame, bright modal card centered at (220, 140, 360, 220).
        let mut frame = RawFrame::solid(800, 600, [45, 45, 50, 255], 1);
        fill(&mut frame, 220, 140, 360, 220, [245, 246, 250, 255]);
        let mut els = vec![
            el(
                "close",
                ElementRole::Button,
                "Close",
                540.0,
                150.0,
                24.0,
                24.0,
            ),
            el(
                "title",
                ElementRole::TextLabel,
                "Delete Project",
                240.0,
                155.0,
                150.0,
                24.0,
            ),
            el(
                "ok",
                ElementRole::Button,
                "Confirm",
                440.0,
                310.0,
                100.0,
                32.0,
            ),
            el(
                "cancel",
                ElementRole::Button,
                "Cancel",
                320.0,
                310.0,
                100.0,
                32.0,
            ),
        ];
        let groups = group_elements(&mut els);
        let regions = find_regions(frame.as_view(), &mut els, &groups);
        let dlg = regions
            .iter()
            .find(|r| r.kind == RegionKind::Dialog)
            .expect("dialog region");
        assert_eq!(dlg.label.as_deref(), Some("Delete Project"));
        assert!(dlg.bounds.contains(400.0, 250.0));
        assert_eq!(
            els.iter().find(|e| e.id == "ok").unwrap().region.as_deref(),
            Some(dlg.id.as_str())
        );
    }

    #[test]
    fn detects_popup_menu_dialog_region() {
        // Light desktop with a dark context menu popup at (120, 80, 180, 140).
        let mut frame = RawFrame::solid(800, 600, [235, 235, 235, 255], 1);
        fill(&mut frame, 120, 80, 180, 140, [40, 42, 48, 255]);
        let mut els = vec![
            el("m1", ElementRole::Button, "Cut", 130.0, 90.0, 160.0, 28.0),
            el("m2", ElementRole::Button, "Copy", 130.0, 122.0, 160.0, 28.0),
            el(
                "m3",
                ElementRole::Button,
                "Paste",
                130.0,
                154.0,
                160.0,
                28.0,
            ),
            el(
                "m4",
                ElementRole::Button,
                "Delete",
                130.0,
                186.0,
                160.0,
                28.0,
            ),
        ];
        let groups = group_elements(&mut els);
        let regions = find_regions(frame.as_view(), &mut els, &groups);
        let menu = regions
            .iter()
            .find(|r| r.kind == RegionKind::Dialog && r.label.as_deref() == Some("menu"))
            .expect("menu dialog region");
        for id in ["m1", "m2", "m3", "m4"] {
            assert_eq!(
                els.iter().find(|e| e.id == id).unwrap().region.as_deref(),
                Some(menu.id.as_str())
            );
        }
    }

    #[test]
    fn a_tab_strip_inside_the_title_bar_is_not_the_window_edge() {
        // Black desktop; a window at (200,100) 800x500 whose title bar holds a lighter tab at
        // 260..460 and darker bands further right, like a browser's tab strip.
        let mut frame = RawFrame::solid(1200, 800, [0, 0, 0, 255], 1);
        fill(&mut frame, 200, 100, 800, 500, [32, 32, 32, 255]);
        fill(&mut frame, 200, 100, 800, 32, [60, 40, 70, 255]);
        fill(&mut frame, 600, 100, 260, 32, [80, 50, 50, 255]);
        fill(&mut frame, 260, 104, 200, 28, [120, 110, 130, 255]);
        let mut els = vec![
            el(
                "min",
                ElementRole::Icon,
                "Minimize",
                862.0,
                100.0,
                46.0,
                32.0,
            ),
            el(
                "max",
                ElementRole::Icon,
                "Maximize",
                908.0,
                100.0,
                46.0,
                32.0,
            ),
            el(
                "close",
                ElementRole::Icon,
                "Close",
                954.0,
                100.0,
                46.0,
                32.0,
            ),
        ];
        let groups = group_elements(&mut els);
        let regions = find_regions(frame.as_view(), &mut els, &groups);
        let win = regions
            .iter()
            .find(|r| r.kind == RegionKind::Window)
            .expect("window");
        assert!((win.bounds.x - 200.0).abs() <= 2.0, "{:?}", win.bounds);
    }
}
