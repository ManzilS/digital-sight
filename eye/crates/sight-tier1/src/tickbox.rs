//! Strict pixel reading of a checkbox or radio button.
//!
//! `detect_checkbox` and `detect_radio` compare a coarse 16x16 glyph, which also fits icons that
//! are square or round (GitHub's "Projects" table and "Actions" play button read as ticked). A
//! real one is simpler than any icon: an empty outline, a solid fill with one mark in it, a ring
//! with a centred dot, or a thick ring.

use sight_core::{BoundingBox, ElementRole, RawFrameView};

/// Colour distance (largest channel) from the page that counts as drawn.
const INK: i32 = 24;

fn diff(a: [i32; 3], b: [i32; 3]) -> i32 {
    (0..3).map(|c| (a[c] - b[c]).abs()).max().unwrap_or(0)
}

/// Reads the shape drawn inside `area` (page colour at its rim): checkbox or radio, and on or off.
/// `None` when it is anything else.
pub(crate) fn read_tick_box(
    frame: RawFrameView<'_>,
    area: BoundingBox,
) -> Option<(ElementRole, bool)> {
    let px = |x: i32, y: i32| -> [i32; 3] {
        let x = x.clamp(0, frame.width as i32 - 1) as u32;
        let y = y.clamp(0, frame.height as i32 - 1) as u32;
        let [r, g, b, _] = frame.rgba_at(x, y);
        [r as i32, g as i32, b as i32]
    };
    let (x0, y0) = (area.x.round() as i32, area.y.round() as i32);
    let (x1, y1) = (
        x0 + area.width.round() as i32 - 1,
        y0 + area.height.round() as i32 - 1,
    );
    if x1 - x0 < 10 || y1 - y0 < 10 {
        return None;
    }
    // The page: the colour most of the area's rim has.
    let mut rim: Vec<[i32; 3]> = (x0..=x1).flat_map(|x| [px(x, y0), px(x, y1)]).collect();
    rim.extend((y0..=y1).flat_map(|y| [px(x0, y), px(x1, y)]));
    rim.sort_unstable_by_key(|c| c.iter().sum::<i32>());
    let page = rim[rim.len() / 2];
    let ink = |x: i32, y: i32| diff(px(x, y), page) > INK;
    // Clear page all round: the left end of a text field, cut out as a square, is an edge with
    // a letter in it and would pass as a ticked box.
    if rim.iter().filter(|c| diff(**c, page) > INK).count() * 20 > rim.len() {
        return None;
    }

    let (mut l, mut t, mut r, mut b) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for y in y0..=y1 {
        for x in x0..=x1 {
            if ink(x, y) {
                (l, t, r, b) = (l.min(x), t.min(y), r.max(x), b.max(y));
            }
        }
    }
    if l > r {
        return None;
    }
    let (w, h) = (r - l + 1, b - t + 1);
    if !(10..=32).contains(&w) || !(10..=32).contains(&h) || (w - h).abs() > 2 {
        return None;
    }

    // Square: every side drawn along its middle part.
    let side = |along: i32, depth: i32, at: &dyn Fn(i32, i32) -> (i32, i32)| -> bool {
        let (a, z) = (along / 4, along - along / 4);
        let hits = (a..z)
            .filter(|&k| (0..depth).any(|d| ink(at(k, d).0, at(k, d).1)))
            .count() as i32;
        hits >= (z - a) - (z - a) / 8
    };
    let four_sides = |depth: i32| {
        side(w, depth, &|k, d| (l + k, t + d))
            && side(w, depth, &|k, d| (l + k, b - d))
            && side(h, depth, &|k, d| (l + d, t + k))
            && side(h, depth, &|k, d| (r - d, t + k))
    };
    let (cx, cy) = ((l + r) as f32 / 2.0, (t + b) as f32 / 2.0);
    let radius = (w.min(h) as f32) / 2.0;
    // Drawn share of the corners outside the inscribed circle: a disc leaves them empty.
    let (mut corner, mut corner_ink) = (0, 0);
    // By distance from the centre, as a share of the radius: pixels and drawn pixels.
    let mut bands = [(0, 0); 10];
    let mut inner: Vec<[i32; 3]> = Vec::new();
    for y in t..=b {
        for x in l..=r {
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt() / radius;
            let on = ink(x, y);
            if d > 1.12 {
                corner += 1;
                corner_ink += i32::from(on);
            } else {
                let k = ((d * 10.0) as usize).min(9);
                bands[k].0 += 1;
                bands[k].1 += i32::from(on);
            }
            if x >= l + 3 && x <= r - 3 && y >= t + 3 && y <= b - 3 {
                inner.push(px(x, y));
            }
        }
    }
    let share = |from: usize, to: usize| {
        let (n, k) = bands[from..to]
            .iter()
            .fold((0, 0), |acc, b| (acc.0 + b.0, acc.1 + b.1));
        k as f32 / (n as f32).max(1.0)
    };
    // The colour most of the inside has, and how much of the inside has it.
    let main = *inner
        .iter()
        .max_by_key(|c| inner.iter().filter(|o| diff(**o, **c) <= 10).count())?;
    let main_share =
        inner.iter().filter(|c| diff(**c, main) <= 10).count() as f32 / inner.len() as f32;
    let far_share =
        inner.iter().filter(|c| diff(**c, main) > 60).count() as f32 / inner.len() as f32;

    let round = corner == 0 || (corner_ink as f32) < 0.25 * corner as f32;
    // A circle's edge falls away from its box within the middle part; a square's doesn't.
    if !four_sides(if round { 3 } else { 1 }) {
        return None;
    }
    if round {
        let empty = share(0, 6) <= 0.05;
        if empty && share(7, 10) >= 0.3 {
            return Some((ElementRole::Radio, false));
        }
        // ring and dot: solid middle, clear gap, ring. Chromium's dot is so large that at 13 px the
        // gap is one pixel of blurred colour: what has less than half the dot's colour is gap.
        let half = diff(main, page) / 2;
        let (mut gap, mut filled) = (0, 0);
        for y in t..=b {
            for x in l..=r {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt() / radius;
                if (0.6..0.8).contains(&d) {
                    gap += 1;
                    filled += i32::from(diff(px(x, y), page) > half.max(INK));
                }
            }
        }
        let dot = share(0, 3) >= 0.95 && filled as f32 <= 0.45 * gap as f32 && share(9, 10) >= 0.5;
        // thick ring or disc with a light middle
        let ring = share(0, 2) <= 0.10 && share(5, 9) >= 0.92;
        // solid disc with a dot of another colour in the middle
        let centre = px(cx.round() as i32, cy.round() as i32);
        let disc =
            share(4, 9) >= 0.97 && diff(centre, main) > 60 && (0.08..=0.5).contains(&far_share);
        if dot || ring || disc {
            return Some((ElementRole::Radio, true));
        }
        return None;
    }
    // The small "+" or "-" box that opens a branch of a list (the module index of docs.python.org,
    // 10 px): the sign looks the same mirrored both ways and runs through the middle row; a tick
    // doesn't. Read as a ticked box it took the name of the link beside it.
    if !round && w <= 13 {
        let mark = |x: i32, y: i32| diff(px(x, y), main) > 60;
        let (mut marks, mut odd) = (0, 0);
        for y in t + 2..=b - 2 {
            for x in l + 2..=r - 2 {
                if mark(x, y) {
                    marks += 1;
                    odd += i32::from(!mark(l + r - x, y)) + i32::from(!mark(x, t + b - y));
                }
            }
        }
        let my = (t + b) / 2;
        let through = (l + w / 4..=r - w / 4).all(|x| (my..=my + (h + 1) % 2).any(|y| mark(x, y)));
        if marks >= 4 && odd * 6 <= marks && through {
            return None;
        }
    }
    // Nothing inside: an outline, or a plain grey fill (Firefox on dark pages).
    if main_share >= 0.95 && far_share <= 0.02 {
        // A plain fill is an unchecked box only in grey, or a colour swatch would be one.
        let grey = main.iter().max()? - main.iter().min()? <= 40;
        let outlined = diff(main, page) <= INK
            || diff(px(l + w / 2, t), main) > 16
            || diff(px(l + w / 2, t + 1), main) > 16;
        return (outlined || grey).then_some((ElementRole::Checkbox, false));
    }
    // A solid fill with one mark of a contrasting colour.
    let filled = diff(main, page) > INK;
    if filled && main_share >= 0.40 && (0.06..=0.50).contains(&far_share) {
        return Some((ElementRole::Checkbox, true));
    }
    // An outline with a tick or cross: the mark reaches both the left and right half and leaves
    // the four edge middles clear, which the ruled lines of a table or book icon don't.
    if !filled && main_share >= 0.45 && (0.08..=0.50).contains(&far_share) {
        let third = |ax: i32, ay: i32| {
            (0..3).any(|d| {
                (-1..=1).any(|s| {
                    let (x, y) = (ax + if ax == l + 2 { d } else { 0 }, ay);
                    ink(x, y + s)
                })
            })
        };
        let top_clear = (l + w / 3..=r - w / 3).all(|x| !ink(x, t + 3));
        let left_clear = !third(l + 2, t + h / 4) || w < 14;
        if top_clear && left_clear {
            return Some((ElementRole::Checkbox, true));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 24x24 page of 250 with `ink(dx, dy)` giving the value of a pixel from the centre.
    fn read(shape: impl Fn(i32, i32) -> Option<u8>) -> Option<(ElementRole, bool)> {
        let mut px = vec![250u8; 24 * 24 * 4];
        for y in 0..24i32 {
            for x in 0..24i32 {
                if let Some(v) = shape(x - 12, y - 12) {
                    let o = ((y * 24 + x) * 4) as usize;
                    px[o..o + 3].copy_from_slice(&[v, v, v]);
                }
            }
        }
        let frame = RawFrameView::new(24, 24, &px).unwrap();
        read_tick_box(frame, BoundingBox::new(1.0, 1.0, 22.0, 22.0).unwrap())
    }

    fn edge(x: i32, y: i32) -> i32 {
        x.abs().max(y.abs())
    }

    #[test]
    fn the_plus_and_minus_of_a_list_branch_are_no_ticked_boxes() {
        let at = |x: i32, y: i32, sign: &dyn Fn(i32, i32) -> bool| {
            (edge(x, y) <= 5).then(|| if sign(x, y) { 240 } else { 40 })
        };
        assert_eq!(read(|x, y| at(x, y, &|x, y| y == 0 && x.abs() <= 3)), None);
        assert_eq!(
            read(|x, y| at(x, y, &|x, y| (y == 0 && x.abs() <= 3)
                || (x == 0 && y.abs() <= 3))),
            None
        );
        // a tick in a box of the same size stays one
        let tick =
            |x: i32, y: i32| x.abs() <= 3 && ((x < -1 && y == x + 3) || (x >= -1 && y == 1 - x));
        assert_eq!(
            read(|x, y| at(x, y, &tick)),
            Some((ElementRole::Checkbox, true))
        );
    }

    #[test]
    fn plain_boxes_and_rings_are_read() {
        let outline = |x, y| (edge(x, y) == 7).then_some(120);
        assert_eq!(read(outline), Some((ElementRole::Checkbox, false)));
        let ticked = |x: i32, y: i32| {
            (edge(x, y) <= 7).then_some(if (x + y).abs() <= 1 && x.abs() <= 4 {
                255
            } else {
                80
            })
        };
        assert_eq!(read(ticked), Some((ElementRole::Checkbox, true)));
        let d = |x: i32, y: i32| ((x * x + y * y) as f32).sqrt();
        let ring = |x, y| (6.0..=7.4).contains(&d(x, y)).then_some(120);
        assert_eq!(read(ring), Some((ElementRole::Radio, false)));
        let dot = |x, y| (d(x, y) <= 3.4 || (6.0..=7.4).contains(&d(x, y))).then_some(80);
        assert_eq!(read(dot), Some((ElementRole::Radio, true)));
        let thick = |x, y| (3.0..=7.4).contains(&d(x, y)).then_some(80);
        assert_eq!(read(thick), Some((ElementRole::Radio, true)));
    }

    #[test]
    fn a_table_icon_and_a_play_button_are_not() {
        let table = |x: i32, y: i32| (edge(x, y) == 7 || y == -3 || x == -2).then_some(80);
        assert_eq!(read(table), None);
        let d = |x: i32, y: i32| ((x * x + y * y) as f32).sqrt();
        let play = |x: i32, y: i32| {
            ((6.4..=7.6).contains(&d(x, y))
                || ((-2..=3).contains(&x) && y.abs() <= (3 - x) * 3 / 4))
                .then_some(80)
        };
        assert_eq!(read(play), None);
    }
}
