//! Side panels: a page's sidebar, found from the long vertical line it ends at.
//!
//! Sidebar items sit at the same heights as the rows of the list beside them, so grouping by
//! geometry alone put a mail app's "Archive" folder in the table row of one email, where it read
//! as that email's Archive button. A sidebar almost always has its own background or a border, and
//! that edge runs down most of the page.

use alloc::vec::Vec;

use crate::contracts::{BoundingBox, RawFrameView};

/// Smallest colour step (largest channel) across a panel's edge. Dark themes go down to ~6.
const EDGE_STEP: i32 = 5;
/// Share of the frame's height the edge must run down, unbroken but for small gaps.
const MIN_RUN: f32 = 0.55;
/// Widest a panel can be, as a share of the frame.
const MAX_WIDTH: f32 = 0.36;
const MIN_WIDTH: f32 = 60.0;

/// The left and right side panels of the frame, if any.
pub fn find_side_panels(frame: RawFrameView<'_>) -> Vec<BoundingBox> {
    let (w, h) = (frame.width, frame.height);
    let mut out = Vec::new();
    if w < 480 || h < 240 {
        return out;
    }
    let reach = (w as f32 * MAX_WIDTH) as u32;
    let from = MIN_WIDTH as u32;
    if let Some((x, y0, y1)) = (from..reach).find_map(|x| edge_run(frame, x)) {
        if let Ok(b) = BoundingBox::new(0.0, y0 as f32, x as f32, (y1 - y0) as f32) {
            out.push(b);
        }
    }
    if let Some((x, y0, y1)) = (w - reach..w - from).rev().find_map(|x| edge_run(frame, x)) {
        if let Ok(b) = BoundingBox::new(x as f32, y0 as f32, (w - x) as f32, (y1 - y0) as f32) {
            out.push(b);
        }
    }
    out
}

/// `(x, top, bottom)` of a long colour step between columns `x - 1` and `x`.
fn edge_run(frame: RawFrameView<'_>, x: u32) -> Option<(u32, u32, u32)> {
    const STEP: u32 = 4;
    let h = frame.height;
    let is_edge = |y: u32| {
        let (a, b) = (frame.rgba_at(x - 1, y), frame.rgba_at(x, y));
        (0..3).any(|c| (a[c] as i32 - b[c] as i32).abs() >= EDGE_STEP)
    };
    let max_gap = (h / 25).max(STEP);
    let (mut best, mut start, mut last, mut hits) = ((0, 0), None, 0, 0u32);
    let mut y = 0;
    while y < h {
        if is_edge(y) {
            if start.is_none() || y - last > max_gap {
                start = Some(y);
                hits = 0;
            }
            hits += 1;
            last = y;
            let s = start.unwrap_or(y);
            // Nearly every row between, so a column of text doesn't add up to an edge.
            if last - s > best.1 - best.0 && hits * STEP * 10 >= (last - s) * 9 {
                best = (s, last);
            }
        }
        y += STEP;
    }
    ((best.1 - best.0) as f32 >= h as f32 * MIN_RUN).then_some((x, best.0, best.1 + STEP))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn page(edge_to: u32) -> Vec<u8> {
        let (w, h) = (800u32, 600u32);
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let c = if x < 190 && y < edge_to { 30 } else { 20 };
                let i = ((y * w + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&[c, c, c, 255]);
            }
        }
        px
    }

    #[test]
    fn a_sidebar_with_its_own_background_is_a_panel() {
        let px = page(600);
        let got = find_side_panels(RawFrameView::new(800, 600, &px).unwrap());
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].x, got[0].width), (0.0, 190.0));
        assert!(got[0].height >= 590.0);
    }

    #[test]
    fn a_short_box_is_not() {
        let px = page(200);
        assert!(find_side_panels(RawFrameView::new(800, 600, &px).unwrap()).is_empty());
    }
}
