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
    BoundingBox, ElementGroup, GroupKind, RawFrameView, Region, RegionKind, UiElement,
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

    for g in groups.iter().filter(|g| g.kind == GroupKind::WindowControls) {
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
        let pad = bottom_rows.iter().map(|g| g.bounds.height).fold(0.0, f32::max) * 0.25;
        let y = (top_y - pad).max(0.0);
        if let Ok(b) = BoundingBox::new(0.0, y, fw, fh - y) {
            let name = if portrait { "navigation bar" } else { "taskbar" };
            push(&mut regions, RegionKind::SystemBar, Some(name.to_string()), b);
        }
    }
    if portrait {
        let top_rows: Vec<&ElementGroup> = rows
            .filter(|g| g.bounds.center().1 <= fh * 0.05)
            .collect();
        if let Some(bottom) = top_rows.iter().map(|g| g.bounds.bottom()).reduce(f32::max) {
            let pad = top_rows.iter().map(|g| g.bounds.height).fold(0.0, f32::max) * 0.25;
            if let Ok(b) = BoundingBox::new(0.0, 0.0, fw, (bottom + pad).min(fh)) {
                push(&mut regions, RegionKind::SystemBar, Some("status bar".to_string()), b);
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
    regions.push(Region { id, kind, label, bounds });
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

fn window_from_controls(frame: RawFrameView<'_>, controls: BoundingBox) -> Option<BoundingBox> {
    let top = controls.y.max(0.0) as i64;
    let right = (controls.right().ceil_to_i64()).min(frame.width as i64);
    let row = top + 3;

    // Left edge: follow the title bar's color leftward from just left of the controls.
    let start = controls.x as i64 - 6;
    let bg = px(frame, start, row)?;
    let mut left = 0i64;
    let mut run = 0u32;
    let mut x = start;
    while x >= 0 {
        let p = px(frame, x, row)?;
        if diff(p, bg) > SAME_COLOR {
            run += 1;
            if run >= EDGE_RUN {
                left = x + EDGE_RUN as i64;
                break;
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
fn window_title(elements: &[UiElement], controls: &ElementGroup, window: BoundingBox) -> Option<String> {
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
            (label.chars().filter(|c| c.is_alphanumeric()).count() >= 2).then_some((e.bounds.x, label))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, l)| l.to_string())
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
            label: if label.is_empty() { None } else { Some(label.to_string()) },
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
            el("title", ElementRole::TextLabel, "Downloads", 320.0, 108.0, 90.0, 16.0),
            el("min", ElementRole::Icon, "Minimize", 662.0, 100.0, 46.0, 32.0),
            el("max", ElementRole::Icon, "Maximize", 708.0, 100.0, 46.0, 32.0),
            el("close", ElementRole::Icon, "Close", 754.0, 100.0, 46.0, 32.0),
            el("file", ElementRole::TextLabel, "notes.txt", 340.0, 200.0, 120.0, 20.0),
            el("start", ElementRole::Icon, "", 500.0, 760.0, 32.0, 32.0),
            el("search", ElementRole::Icon, "", 540.0, 760.0, 32.0, 32.0),
            el("files", ElementRole::Icon, "", 580.0, 760.0, 32.0, 32.0),
            el("desk", ElementRole::Icon, "Recycle Bin", 10.0, 10.0, 70.0, 74.0),
        ];
        let groups = group_elements(&mut els);
        let regions = find_regions(frame.as_view(), &mut els, &groups);

        let win = regions.iter().find(|r| r.kind == RegionKind::Window).expect("window");
        assert_eq!(win.label.as_deref(), Some("Downloads"));
        let b = win.bounds;
        assert!((b.x - 300.0).abs() <= 2.0, "{b:?}");
        assert!((b.y - 100.0).abs() <= 2.0, "{b:?}");
        assert!((b.right() - 800.0).abs() <= 2.0, "{b:?}");
        assert!((b.bottom() - 500.0).abs() <= 2.0, "{b:?}");

        let bar = regions.iter().find(|r| r.kind == RegionKind::SystemBar).expect("taskbar");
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
        let win = regions.iter().find(|r| r.kind == RegionKind::Window).expect("window");
        assert!(win.bounds.x <= 1.0 && win.bounds.y <= 1.0, "{:?}", win.bounds);
        let bar = regions.iter().find(|r| r.kind == RegionKind::SystemBar).expect("taskbar");
        assert!((win.bounds.bottom() - bar.bounds.y).abs() <= 1.0, "{:?} {:?}", win.bounds, bar.bounds);
    }
}
