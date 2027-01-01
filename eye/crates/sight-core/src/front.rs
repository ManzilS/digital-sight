//! A card in front of a dimmed page: a message box, a question, an advert over everything.
//!
//! The page behind is still readable, so its words and buttons are found like any others, and a
//! list of them does not say that none of them can be reached. What a person sees at once is that
//! the page has gone dim around one even rectangle. That is looked for here, in pixels alone:
//! an even-coloured card with edges on three sides or more, and around it nothing nearly as bright
//! as the brightest thing in it. What is bright and close by ("Close" over an advert) is in front too.

use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use crate::{BoundingBox, RawFrameView, UiElement};

const SAME: i32 = 14;
/// Pixels of another colour that a walk over the card steps across (a thin line, a stroke).
const STEP_OVER: u32 = 6;
/// How far around the card the page is looked at.
const RING: i64 = 130;

/// Left, top, right, bottom; the last two are outside.
type Edges = (i64, i64, i64, i64);

struct Look<'a> {
    frame: RawFrameView<'a>,
    w: i64,
    h: i64,
}

impl Look<'_> {
    fn at(&self, x: i64, y: i64) -> Option<[u8; 4]> {
        (x >= 0 && y >= 0 && x < self.w && y < self.h)
            .then(|| self.frame.rgba_at(x as u32, y as u32))
    }

    fn same(&self, x: i64, y: i64, color: [u8; 4]) -> bool {
        self.at(x, y)
            .is_some_and(|p| (0..3).all(|i| (p[i] as i32 - color[i] as i32).abs() <= SAME))
    }

    /// The last point of `color` from here on, in one direction.
    fn walk(&self, x: i64, y: i64, dx: i64, dy: i64, color: [u8; 4]) -> (i64, i64) {
        let (mut at, mut last, mut other) = ((x, y), (x, y), 0);
        while self.at(at.0, at.1).is_some() {
            if self.same(at.0, at.1, color) {
                (last, other) = (at, 0);
            } else {
                other += 1;
                if other > STEP_OVER {
                    break;
                }
            }
            at = (at.0 + dx, at.1 + dy);
        }
        last
    }

    /// The even rectangle that a point lies in.
    fn even_from(&self, x: i64, y: i64) -> Option<Edges> {
        let color = self.at(x, y)?;
        let mut x0 = self.walk(x, y, -1, 0, color).0;
        let mut x1 = self.walk(x, y, 1, 0, color).0;
        let mut y0 = self.walk(x, y, 0, -1, color).1;
        let mut y1 = self.walk(x, y, 0, 1, color).1;
        for _ in 0..2 {
            let (top, bottom) = (y0 + 2, y1 - 2);
            for cx in [x0 + 4, (x0 + x1) / 2, x1 - 4] {
                if self.same(cx, top, color) {
                    y0 = y0.min(self.walk(cx, top, 0, -1, color).1);
                }
                if self.same(cx, bottom, color) {
                    y1 = y1.max(self.walk(cx, bottom, 0, 1, color).1);
                }
            }
            let (left, right) = (x0 + 2, x1 - 2);
            for cy in [y0 + 4, (y0 + y1) / 2, y1 - 4] {
                if self.same(left, cy, color) {
                    x0 = x0.min(self.walk(left, cy, -1, 0, color).0);
                }
                if self.same(right, cy, color) {
                    x1 = x1.max(self.walk(right, cy, 1, 0, color).0);
                }
            }
        }
        Some((x0, y0, x1 + 1, y1 + 1))
    }

    /// The even rectangles right outside `b`, on each side.
    fn even_around(&self, b: Edges) -> impl Iterator<Item = Edges> + '_ {
        let (mx, my) = ((b.0 + b.2) / 2, (b.1 + b.3) / 2);
        [(b.0 - 5, my), (b.2 + 5, my), (mx, b.1 - 5), (mx, b.3 + 5)]
            .into_iter()
            .filter_map(|(x, y)| self.even_from(x, y))
    }

    fn brightness(&self, x: i64, y: i64) -> u8 {
        self.at(x, y).map_or(0, |p| p[0].max(p[1]).max(p[2]))
    }

    /// The color changes along this side of the card, but for its rounded corners.
    fn edges(&self, c: Edges) -> usize {
        let round = 18;
        let changes = |points: &mut dyn Iterator<Item = ((i64, i64), (i64, i64))>| {
            let (mut all, mut other) = (0u32, 0u32);
            for (inside, outside) in points {
                let Some(color) = self.at(inside.0, inside.1) else {
                    continue;
                };
                if self.at(outside.0, outside.1).is_some() {
                    all += 1;
                    other += u32::from(!self.same(outside.0, outside.1, color));
                }
            }
            all >= 8 && other * 10 >= all * 9
        };
        let xs = || (c.0 + round..c.2 - round).step_by(4);
        let ys = || (c.1 + round..c.3 - round).step_by(4);
        [
            changes(&mut xs().map(|x| ((x, c.1 + 3), (x, c.1 - 4)))),
            changes(&mut xs().map(|x| ((x, c.3 - 4), (x, c.3 + 3)))),
            changes(&mut ys().map(|y| ((c.0 + 3, y), (c.0 - 4, y)))),
            changes(&mut ys().map(|y| ((c.2 - 4, y), (c.2 + 3, y)))),
        ]
        .into_iter()
        .filter(|&seen| seen)
        .count()
    }

    /// The brightest inside, if everything around the card is clearly dimmer than that.
    fn stands_out(&self, c: Edges) -> Option<u8> {
        let mut inside = [0u32; 256];
        let mut around = [0u32; 256];
        for y in ((c.1 - RING).max(0)..(c.3 + RING).min(self.h)).step_by(2) {
            for x in ((c.0 - RING).max(0)..(c.2 + RING).min(self.w)).step_by(2) {
                let v = self.brightness(x, y) as usize;
                if x >= c.0 && x < c.2 && y >= c.1 && y < c.3 {
                    inside[v] += 1;
                } else if x < c.0 - 6 || x >= c.2 + 6 || y < c.1 - 6 || y >= c.3 + 6 {
                    around[v] += 1;
                }
            }
        }
        let n: u32 = around.iter().sum();
        if n < 5000 {
            return None;
        }
        let (bright, rest) = (share(&inside, 0.995), share(&around, 0.997));
        let mean = around
            .iter()
            .enumerate()
            .map(|(v, &k)| v as f64 * k as f64)
            .sum::<f64>()
            / n as f64;
        let variance = around
            .iter()
            .enumerate()
            .map(|(v, &k)| (v as f64 - mean) * (v as f64 - mean) * k as f64)
            .sum::<f64>()
            / n as f64;
        // An empty dark area is no dimmed page.
        (bright >= 200 && rest as f32 <= bright as f32 * 0.78 && variance > 6.0)
            .then_some(bright as u8)
    }

    fn brightest_in(&self, b: Edges) -> usize {
        let mut seen = [0u32; 256];
        for y in b.1.max(0)..b.3.min(self.h) {
            for x in b.0.max(0)..b.2.min(self.w) {
                seen[self.brightness(x, y) as usize] += 1;
            }
        }
        share(&seen, 0.98)
    }
}

/// The value that this share of a histogram does not exceed.
fn share(counts: &[u32; 256], part: f64) -> usize {
    let all: u32 = counts.iter().sum();
    let mut sum = 0u32;
    counts
        .iter()
        .position(|&k| {
            sum += k;
            sum as f64 >= all as f64 * part
        })
        .unwrap_or(0)
}

fn edges_of(b: BoundingBox) -> Edges {
    (
        b.x as i64,
        b.y as i64,
        (b.right() + 0.99) as i64,
        (b.bottom() + 0.99) as i64,
    )
}

fn area(c: Edges) -> i64 {
    (c.2 - c.0) * (c.3 - c.1)
}

/// The card in front of a dimmed page, with what stands undimmed right beside it. None when nothing is in front.
pub(crate) fn find_front_card(
    frame: RawFrameView<'_>,
    elements: &[UiElement],
) -> Option<BoundingBox> {
    let look = Look {
        frame,
        w: frame.width as i64,
        h: frame.height as i64,
    };
    let mut seen = BTreeSet::new();
    let mut best: Option<(Edges, u8)> = None;
    for e in elements {
        if e.bounds.height < 8.0 || e.bounds.height > look.h as f32 * 0.09 {
            continue;
        }
        let mut todo: Vec<(Edges, u32)> = look
            .even_around(edges_of(e.bounds))
            .map(|c| (c, 0))
            .collect();
        while let Some((c, grown)) = todo.pop() {
            if !seen.insert((c.0 / 6, c.1 / 6, c.2 / 6, c.3 / 6)) {
                continue;
            }
            let (w, h) = (c.2 - c.0, c.3 - c.1);
            if w < 200 || h < 30 {
                continue;
            }
            if h >= 80
                && c.1 > 40
                && w * 10 <= look.w * 8
                && h * 20 <= look.h * 17
                && area(c) * 20 < look.w * look.h * 11
                && best.is_none_or(|(b, _)| area(c) > area(b))
                && look.edges(c) >= 3
            {
                if let Some(bright) = look.stands_out(c) {
                    best = Some((c, bright));
                }
            }
            if grown == 3 {
                continue;
            }
            // A band of a card of several bands, or a card in a frame.
            for o in look.even_around(c) {
                let near = |a: i64, b: i64| (a - b).abs() <= 8;
                if near(o.0, c.0) && near(o.2, c.2)
                    || near(o.1, c.1) && near(o.3, c.3)
                    || o.0 <= c.0 + 2 && o.1 <= c.1 + 2 && o.2 >= c.2 - 2 && o.3 >= c.3 - 2
                {
                    let whole = (c.0.min(o.0), c.1.min(o.1), c.2.max(o.2), c.3.max(o.3));
                    todo.push((whole, grown + 1));
                }
            }
        }
    }
    let (card, bright) = best?;
    let mut all = card;
    for e in elements {
        let b = edges_of(e.bounds);
        let (cx, cy) = ((b.0 + b.2) / 2, (b.1 + b.3) / 2);
        let close = cx > card.0 - 40 && cx < card.2 + 40 && cy > card.1 - 45 && cy < card.3 + 45;
        let small = (b.2 - b.0) * 5 < (card.2 - card.0) * 2 && b.3 - b.1 <= 70;
        if close && small {
            let outside = cx < card.0 || cx >= card.2 || cy < card.1 || cy >= card.3;
            if outside && look.brightest_in(b) * 10 >= bright as usize * 9 {
                all = (
                    all.0.min(b.0),
                    all.1.min(b.1),
                    all.2.max(b.2),
                    all.3.max(b.3),
                );
            }
        }
    }
    BoundingBox::new(
        all.0 as f32,
        all.1 as f32,
        (all.2 - all.0) as f32,
        (all.3 - all.1) as f32,
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ElementRole, RawFrame, TierLevel};
    use alloc::string::ToString;

    fn fill(f: &mut RawFrame, b: Edges, color: [u8; 3]) {
        for y in b.1..b.3 {
            for x in b.0..b.2 {
                let i = ((y * f.width as i64 + x) * 4) as usize;
                f.rgba[i..i + 3].copy_from_slice(&color);
            }
        }
    }

    fn named(label: &str, b: Edges) -> UiElement {
        let bounds = BoundingBox::new(
            b.0 as f32,
            b.1 as f32,
            (b.2 - b.0) as f32,
            (b.3 - b.1) as f32,
        )
        .unwrap();
        UiElement {
            id: label.to_string(),
            role: ElementRole::Button,
            label: Some(label.to_string()),
            bounds,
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

    /// A page with lines of text, all of it as bright as `light` allows, and a dark box with white words on it.
    fn page(light: f32) -> (RawFrame, Vec<UiElement>) {
        let l = |v: u8| (v as f32 * light) as u8;
        let mut f = RawFrame::solid(1000, 800, [l(255), l(255), l(255), 255], 1);
        let mut els = Vec::new();
        for n in 0..14 {
            let b = (60, 100 + 48 * n, 900, 116 + 48 * n);
            for x in (b.0..b.2).step_by(12) {
                fill(&mut f, (x, b.1, x + 6, b.3), [l(40), l(40), l(90)]);
            }
            els.push(named("line", b));
        }
        fill(&mut f, (340, 300, 690, 430), [20, 20, 22]);
        for (label, b) in [
            ("Product added", (360, 340, 460, 352)),
            ("OK", (630, 385, 660, 400)),
        ] {
            for x in (b.0..b.2).step_by(8) {
                fill(&mut f, (x, b.1, x + 4, b.3), [255, 255, 255]);
            }
            els.push(named(label, b));
        }
        (f, els)
    }

    #[test]
    fn a_box_over_a_dimmed_page_is_in_front() {
        let (f, els) = page(0.5);
        let b = find_front_card(f.as_view(), &els).expect("the box");
        assert!((b.x - 340.0).abs() < 8.0 && (b.y - 300.0).abs() < 8.0);
        assert!((b.width - 350.0).abs() < 12.0 && (b.height - 130.0).abs() < 12.0);
    }

    #[test]
    fn a_dark_box_on_a_page_that_is_not_dimmed_is_part_of_the_page() {
        let (f, els) = page(1.0);
        assert!(find_front_card(f.as_view(), &els).is_none());
    }

    #[test]
    fn what_is_bright_right_beside_the_box_is_in_front_too() {
        let (mut f, mut els) = page(0.5);
        let close = (640, 276, 680, 290);
        for x in (close.0..close.2).step_by(8) {
            fill(&mut f, (x, close.1, x + 3, close.3), [255, 255, 255]);
        }
        els.push(named("Close", close));
        let b = find_front_card(f.as_view(), &els).expect("the box");
        assert!(b.contains(660.0, 283.0));
    }
}
