//! Drawn control boxes, found from pixels.
//!
//! The UI detector's boxes are a few px loose, sometimes cover half a button ("t time" for
//! "Choose start time") and miss plain bordered fields. Most controls are drawn as a rectangle
//! though: a border or a fill with straight, single-colour edges. This finds those exactly, so
//! fusion can snap the detector's boxes to them and add the ones it missed.
//!
//! A box is a horizontal colour step (its top edge) and the reverse step 14-72 px below it with
//! the same left and right ends, closed on both sides. Rounded corners shorten the top and bottom
//! edges by the same amount left and right, which is allowed up to a full pill.
//!
//! The box for a longer message is taller than that. An outline up to 420 px high counts too, when
//! nothing but a first line of words is in it: a card or a picture has more inside.

use sight_core::{BoundingBox, RawFrameView};
use std::collections::HashMap;

/// Smallest colour step (largest channel difference) that is an edge. Dark-theme field borders
/// are 18 above their page, light grey ones about 12.
const EDGE_STEP: i32 = 7;
/// Colour drift allowed from one pixel to the next along an edge.
const FLAT_STEP: i32 = 5;
const MIN_RUN: usize = 6;
const MIN_H: i32 = 15;
const MAX_H: i32 = 72;
/// Tallest and narrowest box for a longer message.
const MAX_MESSAGE_H: i32 = 420;
const MIN_MESSAGE_W: i32 = 120;
/// Room for its first line of words, from its top.
const FIRST_LINE: i32 = 34;
const MIN_W: i32 = 15;
const MAX_W: i32 = 1150;
/// A border at least this thick is a fill.
const FILL_DEPTH: i32 = 5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ControlRect {
    pub bounds: BoundingBox,
    /// Filled with one colour from its edge inwards, rather than outlined.
    pub filled: bool,
    /// The colour inside its edge.
    pub inside: [u8; 3],
}

struct Pixels<'a>(RawFrameView<'a>);

impl Pixels<'_> {
    fn at(&self, x: i32, y: i32) -> [i32; 3] {
        let [r, g, b, _] = self.0.rgba_at(x as u32, y as u32);
        [r as i32, g as i32, b as i32]
    }
}

fn diff(a: [i32; 3], b: [i32; 3]) -> i32 {
    (0..3).map(|c| (a[c] - b[c]).abs()).max().unwrap_or(0)
}

impl ControlRect {
    /// An empty box for several lines of words, or one with its first line only.
    pub(crate) fn for_message(&self) -> bool {
        self.bounds.height > MAX_H as f32
    }
}

/// What a drawn box is, going by what stands in it and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Drawn {
    /// Empty, or with words that begin at its left side and leave room behind them.
    Field,
    /// A small arrow at its right end, with a value at the left or none yet.
    List,
}

/// A box to type in or a closed list. A button's caption stands in the middle; a row of a table or a
/// card has a frame of its own colour or is higher.
pub(crate) fn drawn_as(frame: RawFrameView<'_>, r: &ControlRect) -> Option<Drawn> {
    const IN: i32 = 4;
    const INK: i32 = 40;
    let b = r.bounds;
    let (x, y, w, h) = (b.x as i32, b.y as i32, b.width as i32, b.height as i32);
    if !(15..=58).contains(&h) || w < 34 || w * 10 < h * 14 {
        return None;
    }
    let px = Pixels(frame);
    let paper = [r.inside[0] as i32, r.inside[1] as i32, r.inside[2] as i32];
    // Without an outline it is a soft grey box, a little off the page's own colour.
    let mut list_only = false;
    if r.filled {
        let page = px.at((x - 3).max(0), y + h / 2);
        let tint = paper.iter().max().unwrap_or(&0) - paper.iter().min().unwrap_or(&0);
        if w < 100 || h < 20 || tint > 14 {
            return None;
        }
        list_only = diff(page, paper) > 40;
    }
    let is_ink = |i: usize, yy: i32| diff(px.at(x + IN + i as i32, yy), paper) > INK;
    let lines = y + IN..y + h - IN;
    let inked: Vec<bool> = (0..(w - 2 * IN).max(0) as usize)
        .map(|i| lines.clone().any(|yy| is_ink(i, yy)))
        .collect();
    let n = inked.len();
    // nothing in it, or a lone caret
    if inked.iter().filter(|&&i| i).count() <= 2 {
        return (!list_only).then_some(Drawn::Field);
    }
    let first = inked.iter().position(|&i| i).unwrap_or(0);
    let last = inked.iter().rposition(|&i| i).unwrap_or(0);
    // The sign at the right end: from the last gap of four empty columns on.
    let from = (first..last)
        .rev()
        .find(|&i| i + 1 >= 4 && i >= first + 3 && !(i - 3..=i).any(|k| inked[k]))
        .map_or(first, |i| i + 1);
    let rows: Vec<i32> = lines
        .clone()
        .filter(|&yy| (from..=last).any(|i| is_ink(i, yy)))
        .collect();
    let tall = match (rows.first(), rows.last()) {
        (Some(a), Some(b)) => b - a + 1,
        _ => 0,
    };
    let wide = (last + 1 - from) as i32;
    let end = (n - 1 - last) as i32;
    let middle = rows
        .first()
        .map_or(0, |a| (2 * a + tall - 2 * y - h).abs() / 2);
    let alone = from == first && first as i32 >= w / 2;
    let value_at_left = from > first && first as i32 + IN <= 22;
    if (5..=14).contains(&wide)
        && (3..=9).contains(&tall)
        && wide > tall
        && end <= 22
        && middle <= 4
        && (alone || value_at_left)
        && points_down(
            &(from..=last)
                .map(|i| {
                    rows.iter()
                        .filter(|&&yy| is_ink(i, yy))
                        .map(|yy| yy - rows[0])
                        .max()
                        .unwrap_or(-1)
                })
                .collect::<Vec<_>>(),
        )
    {
        return Some(Drawn::List);
    }
    if list_only {
        return None;
    }
    if first as i32 + IN > 18 || w < 60 {
        return None;
    }
    if end >= (w * 15 / 100).max(first as i32 * 2 + 8) {
        return Some(Drawn::Field);
    }
    // Something stands at the right end too: a magnifying glass or a unit ("base 10") in a field.
    let (mut gap, mut from, mut run) = (0, 0, 0);
    for (i, &ink) in inked.iter().enumerate().skip(first) {
        run = if ink { 0 } else { run + 1 };
        if run > gap {
            (gap, from) = (run, i + 1);
        }
    }
    if from >= n || gap < (w * 35 / 100).max(24) {
        return None;
    }
    let rows = lines
        .filter(|&yy| (from..=last).any(|i| is_ink(i, yy)))
        .count();
    let wide = last + 1 - from;
    (!r.filled && (wide >= 24 && rows >= 8 || wide >= 12 && rows >= 13)).then_some(Drawn::Field)
}

/// A field and the list of its units often stand in one outline with a line between them: two boxes.
pub(crate) fn split_at_line(frame: RawFrameView<'_>, r: &ControlRect) -> Option<[ControlRect; 2]> {
    let b = r.bounds;
    let (x, y, w, h) = (b.x as i32, b.y as i32, b.width as i32, b.height as i32);
    if r.filled || !(20..=58).contains(&h) || w < 100 {
        return None;
    }
    let px = Pixels(frame);
    let is_line = |xx: i32| {
        (y + 3..y + h - 3).all(|yy| {
            diff(px.at(xx, yy), px.at(xx - 2, yy)) >= 8
                && diff(px.at(xx, yy), px.at(xx + 2, yy)) >= 8
                && diff(px.at(xx, yy), px.at(xx, y + h / 2)) <= 6
        })
    };
    let lines: Vec<i32> = (x + 34..x + w - 34).filter(|&xx| is_line(xx)).collect();
    let (&at, &end) = (lines.first()?, lines.last()?);
    if end - at > 2 {
        return None; // several lines: a row of a table
    }
    let part = |from: i32, to: i32| {
        let c = px.at(from + 5, y + 5);
        Some(ControlRect {
            bounds: BoundingBox::new(from as f32, b.y, (to - from) as f32, b.height).ok()?,
            filled: false,
            inside: [c[0] as u8, c[1] as u8, c[2] as u8],
        })
    };
    Some([part(x, at)?, part(at, x + w)?])
}

/// The lowest ink of each column goes down to the middle and up again: "v", not "^" or a dash.
fn points_down(lowest: &[i32]) -> bool {
    let n = lowest.len();
    if n < 5 {
        return false;
    }
    let mid = lowest[n / 2 - 1..=n / 2].iter().max().copied().unwrap_or(0);
    mid >= lowest[0] + 2 && mid >= lowest[n - 1] + 2
}

/// Nothing but its first line is in the outline `(l, y)..(r, y2)`. The grip in its lower right corner,
/// with which it is made larger, is left out.
fn is_empty_below_first_line(px: &Pixels<'_>, l: i32, y: i32, r: i32, y2: i32) -> bool {
    const IN: i32 = 5;
    const GRIP: i32 = 24;
    let paper = px.at((l + r) / 2, y2 - IN - 1);
    (y + FIRST_LINE..y2 - IN).step_by(2).all(|yy| {
        let end = if yy > y2 - GRIP { r - GRIP } else { r - IN };
        (l + IN..end)
            .step_by(3)
            .all(|x| diff(px.at(x, yy), paper) <= 12)
    })
}

/// Every drawn box of control size in the frame, larger ones first.
pub(crate) fn find_control_rects(frame: RawFrameView<'_>) -> Vec<ControlRect> {
    let (w, h) = (frame.width as i32, frame.height as i32);
    if w < 32 || h < 32 {
        return Vec::new();
    }
    let px = Pixels(frame);
    // Runs along which the row differs from the row above and both rows keep their colour.
    let mut runs: Vec<(i32, i32, i32)> = Vec::new();
    for y in 1..h {
        let mut start: Option<i32> = None;
        let (mut up_prev, mut lo_prev) = (px.at(0, y - 1), px.at(0, y));
        let mut edge_prev = diff(up_prev, lo_prev) >= EDGE_STEP;
        for x in 1..=w {
            let joined = x < w && {
                let (up, lo) = (px.at(x, y - 1), px.at(x, y));
                let edge = diff(up, lo) >= EDGE_STEP;
                let ok = edge
                    && edge_prev
                    && diff(up, up_prev) <= FLAT_STEP
                    && diff(lo, lo_prev) <= FLAT_STEP;
                (up_prev, lo_prev, edge_prev) = (up, lo, edge);
                ok
            };
            match (joined, start) {
                (true, None) => start = Some(x - 1),
                (false, Some(s)) => {
                    if (x - s) as usize > MIN_RUN {
                        runs.push((y, s, x - 1));
                    }
                    start = None;
                }
                _ => {}
            }
        }
    }
    let mut by_x: HashMap<i32, Vec<usize>> = HashMap::new();
    for (i, r) in runs.iter().enumerate() {
        by_x.entry(r.1 / 4).or_default().push(i);
    }
    let near = |a: [i32; 3], b: [i32; 3]| diff(a, b) <= 12;
    let same = |a: [i32; 3], b: [i32; 3]| diff(a, b) < EDGE_STEP;

    let mut found: Vec<ControlRect> = Vec::new();
    for &(y, x0, x1) in &runs {
        let mid = (x0 + x1) / 2;
        let (outer, edge) = (px.at(mid, y - 1), px.at(mid, y));
        let mut depth = 0;
        while depth < FILL_DEPTH && y + depth < h && near(px.at(mid, y + depth), edge) {
            depth += 1;
        }
        let filled = depth >= FILL_DEPTH;
        let mut bottoms: Vec<(i32, i32, i32)> = (x0 / 4 - 2..=x0 / 4 + 2)
            .filter_map(|k| by_x.get(&k))
            .flatten()
            .map(|&i| runs[i])
            .filter(|&(y2, u0, u1)| {
                (MIN_H..=MAX_MESSAGE_H).contains(&(y2 - y))
                    && (y2 - y <= MAX_H || !filled && x1 - x0 >= MIN_MESSAGE_W)
                    && (u0 - x0).abs() <= 6
                    && (u1 - x1).abs() <= 6
            })
            .collect();
        bottoms.sort_unstable();
        for (y2, _, _) in bottoms {
            let bh = y2 - y;
            // A filled button may stand on a darker shadow line.
            if !near(px.at(mid, y2 - 1), edge) || (!filled && diff(px.at(mid, y2), outer) > 40) {
                continue;
            }
            let reach = bh / 2 + 2;
            // The outside colour ends at `x` on row `ym`, coming from the left or the right. Not
            // where the border colour starts: on a pill's curve the border is a blend of the two.
            let ends_at = |x: i32, ym: i32, from_left: bool| {
                let out = if from_left { x - 1 } else { x + 1 };
                x > 0 && x < w - 1 && !same(px.at(x, ym), outer) && same(px.at(out, ym), outer)
            };
            let ends_near =
                |x: i32, ym: i32, from_left: bool| (-2..=2).any(|d| ends_at(x + d, ym, from_left));
            let ym = y + bh / 2;
            let lefts: Vec<i32> = (x0 - reach..=x0 + 1)
                .rev()
                .filter(|&x| ends_at(x, ym, true))
                .collect();
            let rights: Vec<i32> = (x1 - 1..=x1 + reach)
                .filter(|&x| ends_at(x, ym, false))
                .collect();
            // A caption's outer letters are candidates too ("P" and "e" of a centred "Price"), so
            // take the first pair that is closed all the way down between its corners. That also
            // turns down the top of one grid cell paired with the top of the next.
            let closed = |l: i32, r: i32| {
                let corner = (x0 - l).max(r - x1).max(0) + 1;
                let (from, to) = (y + corner, y2 - 1 - corner);
                let open = (from..=to)
                    .filter(|&ym| !ends_near(l, ym, true) || !ends_near(r, ym, false))
                    .count() as i32;
                open * 25 <= (to - from).max(0)
                    && [0.35_f32, 0.65].iter().all(|f| {
                        let ym = y + (bh as f32 * f) as i32;
                        ends_near(l, ym, true) && ends_near(r, ym, false)
                    })
            };
            let sides = lefts
                .iter()
                .flat_map(|&l| rights.iter().map(move |&r| (l, r)))
                .filter(|&(l, r)| {
                    ((x0 - l) - (r - x1)).abs() <= 6 && (MIN_W..=MAX_W).contains(&(r - l + 1))
                })
                .find(|&(l, r)| closed(l, r));
            let Some((l0, r1)) = sides else { continue };
            let bw = r1 - l0 + 1;
            if bh > MAX_H && !is_empty_below_first_line(&px, l0, y, r1, y2) {
                continue;
            }
            // The side runs on above or below: a row of a ruled list, not a box of its own.
            if y > 5
                && y2 + 5 < h
                && !same(outer, edge)
                && (same(px.at(l0, y - 4), edge) || same(px.at(l0, y2 + 3), edge))
            {
                continue;
            }
            if let Ok(bounds) = BoundingBox::new(l0 as f32, y as f32, bw as f32, bh as f32) {
                let c = px.at(mid, (y + depth.min(FILL_DEPTH) + 1).min(h - 1));
                found.push(ControlRect {
                    bounds,
                    filled,
                    inside: [c[0] as u8, c[1] as u8, c[2] as u8],
                });
            }
            break;
        }
    }
    // The outer and inner edge of one border give the same box twice: keep the outer.
    found.sort_by(|a, b| b.bounds.area().total_cmp(&a.bounds.area()));
    let mut kept: Vec<ControlRect> = Vec::new();
    for r in found {
        let twin = kept.iter().any(|k| {
            (k.bounds.x - r.bounds.x).abs() <= 4.0
                && (k.bounds.y - r.bounds.y).abs() <= 4.0
                && (k.bounds.width - r.bounds.width).abs() <= 8.0
                && (k.bounds.height - r.bounds.height).abs() <= 8.0
        });
        if !twin {
            kept.push(r);
        }
    }
    // The picked cell of a tight grid is filled; the edges of the cells above and below it then
    // close into an outline a few pixels larger. That outline is no box of its own.
    let filled: Vec<BoundingBox> = kept.iter().filter(|r| r.filled).map(|r| r.bounds).collect();
    kept.retain(|k| {
        k.filled
            || !filled.iter().any(|f| {
                let margins = [
                    f.x - k.bounds.x,
                    f.y - k.bounds.y,
                    k.bounds.right() - f.right(),
                    k.bounds.bottom() - f.bottom(),
                ];
                margins.iter().all(|m| (0.0..=7.0).contains(m))
            })
    });
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 300;
    const H: u32 = 120;

    fn page(c: u8) -> Vec<u8> {
        [c, c, c, 255].repeat((W * H) as usize)
    }

    fn fill(px: &mut [u8], x: u32, y: u32, w: u32, h: u32, c: u8) {
        for yy in y..y + h {
            for xx in x..x + w {
                let i = ((yy * W + xx) * 4) as usize;
                px[i..i + 3].copy_from_slice(&[c, c, c]);
            }
        }
    }

    fn found(px: &[u8]) -> Vec<(f32, f32, f32, f32, bool)> {
        let view = RawFrameView::new(W, H, px).unwrap();
        find_control_rects(view)
            .iter()
            .map(|r| {
                let b = r.bounds;
                (b.x, b.y, b.width, b.height, r.filled)
            })
            .collect()
    }

    fn outline(px: &mut [u8], x: u32, y: u32, w: u32, h: u32) {
        fill(px, x, y, w, h, 118);
        fill(px, x + 1, y + 1, w - 2, h - 2, 255);
    }

    fn fields(px: &[u8]) -> usize {
        let view = RawFrameView::new(W, H, px).unwrap();
        find_control_rects(view)
            .iter()
            .filter(|r| drawn_as(view, r) == Some(Drawn::Field))
            .count()
    }

    fn arrow(px: &mut [u8], x: u32, y: u32, down: bool) {
        for i in 0..5 {
            let yy = if down { y + i } else { y + 4 - i };
            fill(px, x + i, yy, 2, 1, 0);
            fill(px, x + 9 - i, yy, 2, 1, 0);
        }
    }

    #[test]
    fn a_box_with_an_arrow_down_at_its_end_is_a_list() {
        let is = |px: &[u8]| {
            let view = RawFrameView::new(W, H, px).unwrap();
            find_control_rects(view)
                .iter()
                .find_map(|r| drawn_as(view, r))
        };
        // no value yet, soft grey without an outline
        let mut px = page(255);
        fill(&mut px, 20, 40, 151, 40, 235);
        arrow(&mut px, 152, 58, true);
        assert_eq!(is(&px), Some(Drawn::List));
        // with a value
        fill(&mut px, 30, 54, 40, 10, 0);
        assert_eq!(is(&px), Some(Drawn::List));
        // the arrow up closes something that is open
        let mut px = page(255);
        fill(&mut px, 20, 40, 151, 40, 235);
        arrow(&mut px, 152, 58, false);
        assert_ne!(is(&px), Some(Drawn::List));
    }

    #[test]
    fn a_field_and_its_units_in_one_outline_are_two() {
        let mut px = page(238);
        outline(&mut px, 20, 40, 200, 36);
        fill(&mut px, 150, 41, 1, 34, 200);
        fill(&mut px, 160, 53, 8, 10, 0);
        arrow(&mut px, 198, 56, true);
        let view = RawFrameView::new(W, H, &px).unwrap();
        let whole = find_control_rects(view)[0];
        let [a, b] = split_at_line(view, &whole).unwrap();
        assert_eq!(drawn_as(view, &a), Some(Drawn::Field));
        assert_eq!(drawn_as(view, &b), Some(Drawn::List));
    }

    #[test]
    fn a_small_empty_box_is_a_field_and_a_button_is_none() {
        // the amount of a loan calculator: 67 by 17 px
        let mut px = page(238);
        outline(&mut px, 100, 40, 67, 17);
        assert_eq!(fields(&px), 1);
        // with a number typed at its left
        fill(&mut px, 105, 45, 24, 8, 0);
        assert_eq!(fields(&px), 1);
        // a caption in the middle
        let mut px = page(238);
        outline(&mut px, 100, 40, 90, 28);
        fill(&mut px, 125, 50, 40, 8, 0);
        assert_eq!(fields(&px), 0);
        // a list: its value at the left, its arrow at the right
        let mut px = page(238);
        outline(&mut px, 100, 40, 120, 28);
        fill(&mut px, 108, 50, 40, 8, 0);
        fill(&mut px, 206, 52, 6, 4, 0);
        assert_eq!(fields(&px), 0);
        // a unit at the right end, larger than an arrow
        fill(&mut px, 191, 48, 24, 10, 0);
        assert_eq!(fields(&px), 1);
        // an empty square is a tick box
        let mut px = page(238);
        outline(&mut px, 100, 40, 17, 17);
        assert_eq!(fields(&px), 0);
    }

    #[test]
    fn an_outlined_field_and_a_filled_button_are_found_exactly() {
        let mut px = page(34);
        fill(&mut px, 20, 20, 200, 38, 52);
        fill(&mut px, 21, 21, 198, 36, 34);
        fill(&mut px, 20, 70, 90, 32, 120);
        let got = found(&px);
        assert_eq!(
            got,
            [
                (20.0, 20.0, 200.0, 38.0, false),
                (20.0, 70.0, 90.0, 32.0, true)
            ]
        );
    }

    #[test]
    fn the_box_for_a_message_is_found_and_a_card_is_not() {
        let mut px = page(255);
        fill(&mut px, 20, 10, 200, 100, 118);
        fill(&mut px, 21, 11, 198, 98, 255);
        // the grip in its corner
        fill(&mut px, 208, 98, 8, 2, 130);
        assert_eq!(found(&px), [(20.0, 10.0, 200.0, 100.0, false)]);
        // with its first line
        fill(&mut px, 28, 20, 60, 10, 40);
        assert_eq!(found(&px), [(20.0, 10.0, 200.0, 100.0, false)]);
        // a card holds more
        fill(&mut px, 28, 60, 90, 10, 40);
        assert!(found(&px).is_empty());
    }

    #[test]
    fn a_large_filled_panel_is_no_box_for_a_message() {
        let mut px = page(255);
        fill(&mut px, 20, 10, 200, 100, 230);
        assert!(found(&px).is_empty());
    }

    #[test]
    fn a_grid_of_outlined_cells_gives_each_cell_once() {
        let mut px = page(34);
        for (cx, cy) in [(20, 10), (62, 10), (20, 48), (62, 48)] {
            fill(&mut px, cx, cy, 38, 34, 60);
            fill(&mut px, cx + 1, cy + 1, 36, 32, 34);
        }
        let mut got: Vec<_> = found(&px).iter().map(|r| (r.0, r.1, r.2, r.3)).collect();
        got.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let cell = |x: f32, y: f32| (x, y, 38.0, 34.0);
        assert_eq!(
            got,
            [
                cell(20.0, 10.0),
                cell(20.0, 48.0),
                cell(62.0, 10.0),
                cell(62.0, 48.0)
            ]
        );
    }

    #[test]
    fn the_edges_around_a_filled_cell_are_no_box() {
        // the picked day: filled, with the borders of its neighbours 4 px away
        let mut px = page(34);
        fill(&mut px, 62, 38, 38, 34, 180);
        fill(&mut px, 57, 33, 48, 1, 60);
        fill(&mut px, 57, 76, 48, 1, 60);
        fill(&mut px, 57, 33, 1, 44, 60);
        fill(&mut px, 104, 33, 1, 44, 60);
        assert_eq!(found(&px), [(62.0, 38.0, 38.0, 34.0, true)]);
    }

    #[test]
    fn two_rules_and_a_row_of_a_bordered_list_are_not_boxes() {
        let mut px = page(255);
        fill(&mut px, 20, 20, 200, 1, 200);
        fill(&mut px, 20, 60, 200, 1, 200);
        assert!(found(&px).is_empty());
        // a list with sides running past the row between its rules
        let mut px = page(255);
        for y in [5, 40, 75, 110] {
            fill(&mut px, 20, y, 200, 1, 200);
        }
        fill(&mut px, 20, 5, 1, 105, 200);
        fill(&mut px, 219, 5, 1, 106, 200);
        assert!(!found(&px).iter().any(|r| r.1 == 40.0));
    }
}
