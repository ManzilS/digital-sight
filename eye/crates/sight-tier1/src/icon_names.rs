//! Names for icons without words (cart, bag, minus, trash ...), from a small network trained on open icon sets (E122).
//!
//! The older rules in `sight_core::icons` compare one drawing per name and know no cart, bag or trash. The network is part of
//! the program (about 1 MB) and runs on the CPU in a fraction of a millisecond per icon. It has a class for "none of these",
//! so that logos and letters get no name.

use std::sync::{Mutex, OnceLock};

use ort::session::Session;
use ort::value::TensorRef;
use sight_core::{BoundingBox, RawFrameView};

static MODEL: &[u8] = include_bytes!("../assets/icon_names.onnx");
/// In the order of the network's outputs; the last one is "none of these".
const NAMES: [&str; 40] = [
    "Cart",
    "Close",
    "Menu",
    "Search",
    "Account",
    "Like",
    "Minus",
    "Add",
    "Settings",
    "Home",
    "Share",
    "Delete",
    "Edit",
    "Download",
    "Play",
    "Pause",
    "Filter",
    "Calendar",
    "Notifications",
    "Location",
    "Mail",
    "Phone",
    "ChevronLeft",
    "ChevronRight",
    "ChevronDown",
    "ChevronUp",
    "Back",
    "Forward",
    "Up",
    "More",
    "Refresh",
    "Bookmark",
    "Comment",
    "Volume",
    "Help",
    "ThumbsUp",
    "ThumbsDown",
    "Check",
    "Maximize",
    "",
];
const SIDE: usize = 32;
const MIN_CONF: f32 = 0.6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum IconName {
    Known(&'static str, f32),
    /// Certain that it is none of the names.
    NoneOfThese,
    Unsure,
}

fn session() -> Option<&'static Mutex<Session>> {
    static S: OnceLock<Option<Mutex<Session>>> = OnceLock::new();
    S.get_or_init(|| {
        let built = Session::builder(crate::ort_backend::ort_env().ok()?)
            .ok()?
            .with_intra_threads(1)
            .ok()?
            .commit_from_memory(MODEL);
        match built {
            Ok(s) => Some(Mutex::new(s)),
            Err(e) => {
                eprintln!(
                    "note: the icon names could not be loaded ({e}); icons keep the older rules"
                );
                None
            }
        }
    })
    .as_ref()
}

/// The square around `b` in grey, brought to `SIDE` pixels, as the difference from the colour at its edge (-1..1).
/// What lies outside the frame is black.
fn crop(frame: RawFrameView<'_>, b: BoundingBox) -> Vec<f32> {
    let s = b.width.max(b.height).max(4.0);
    let (cx, cy) = b.center();
    let (x0, y0) = ((cx - s / 2.0).round(), (cy - s / 2.0).round());
    let n = ((cx + s / 2.0).round() - x0).max(1.0);
    let grey = |x: i64, y: i64| -> f32 {
        if x < 0 || y < 0 || x >= i64::from(frame.width) || y >= i64::from(frame.height) {
            return 0.0;
        }
        let [r, g, bl, _] = frame.rgba_at(x as u32, y as u32);
        (0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(bl)) / 255.0
    };
    let step = n / SIDE as f32;
    let mut out = vec![0.0f32; SIDE * SIDE];
    for v in 0..SIDE {
        for u in 0..SIDE {
            let (fx, fy) = (x0 + u as f32 * step, y0 + v as f32 * step);
            out[v * SIDE + u] = if step > 1.0 {
                // the mean of the pixels it covers, each by the part that is covered
                let (mut sum, mut area) = (0.0, 0.0);
                for y in fy.floor() as i64..(fy + step).ceil() as i64 {
                    let h = (fy + step).min(y as f32 + 1.0) - fy.max(y as f32);
                    for x in fx.floor() as i64..(fx + step).ceil() as i64 {
                        let w = (fx + step).min(x as f32 + 1.0) - fx.max(x as f32);
                        if w > 0.0 && h > 0.0 {
                            sum += grey(x, y) * w * h;
                            area += w * h;
                        }
                    }
                }
                sum / area.max(1e-6)
            } else {
                // between pixel centres, held at the edge of the crop
                let hold = |p: f32, lo: f32| (p + step / 2.0 - 0.5).clamp(lo, lo + n - 1.0);
                let (px, py) = (hold(fx, x0), hold(fy, y0));
                let (ix, iy) = (px.floor(), py.floor());
                let (ax, ay) = (px - ix, py - iy);
                let (ix, iy) = (ix as i64, iy as i64);
                let row = |y: i64| {
                    grey(ix, y) * (1.0 - ax) + if ax > 0.0 { grey(ix + 1, y) * ax } else { 0.0 }
                };
                row(iy) * (1.0 - ay) + if ay > 0.0 { row(iy + 1) * ay } else { 0.0 }
            };
        }
    }
    let mut edge: Vec<f32> = (0..SIDE)
        .flat_map(|i| {
            [
                out[i],
                out[(SIDE - 1) * SIDE + i],
                out[i * SIDE],
                out[i * SIDE + SIDE - 1],
            ]
        })
        .collect();
    edge.sort_by(f32::total_cmp);
    let page = edge[(edge.len() - 1) / 2];
    let most = out.iter().map(|v| (v - page).abs()).fold(0.08, f32::max);
    out.iter_mut().for_each(|v| *v = (*v - page) / most);
    out
}

pub(crate) fn name_icon(frame: RawFrameView<'_>, bounds: BoundingBox) -> IconName {
    let Some(session) = session() else {
        return IconName::Unsure;
    };
    let x = crop(frame, bounds);
    let Ok(input) = TensorRef::from_array_view(([1usize, 1, SIDE, SIDE], x.as_slice())) else {
        return IconName::Unsure;
    };
    let mut session = session.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(out) = session.run(ort::inputs![input]) else {
        return IconName::Unsure;
    };
    let Ok((_, p)) = out[0].try_extract_tensor::<f32>() else {
        return IconName::Unsure;
    };
    best(p)
}

/// `p`: how likely each name is, adding up to 1.
fn best(p: &[f32]) -> IconName {
    let Some((i, &c)) = p.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)) else {
        return IconName::Unsure;
    };
    match NAMES.get(i) {
        Some(&"") if c >= 0.9 => IconName::NoneOfThese,
        Some(&n) if !n.is_empty() && c >= MIN_CONF => IconName::Known(n, c.min(0.95)),
        _ => IconName::Unsure,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(ink: impl Fn(i32, i32) -> bool) -> Vec<u8> {
        (0..40 * 40)
            .flat_map(|i| {
                let v = if ink(i % 40, i / 40) { 30 } else { 245 };
                [v, v, v, 255]
            })
            .collect()
    }

    fn named(px: &[u8]) -> IconName {
        let b = BoundingBox::new(4.0, 4.0, 32.0, 32.0).unwrap();
        name_icon(RawFrameView::new(40, 40, px).unwrap(), b)
    }

    #[test]
    fn plus_and_minus_are_told_apart_and_an_empty_box_gets_no_name() {
        let bar = |x: i32, y: i32| (12..28).contains(&x) && (19..21).contains(&y);
        assert!(matches!(named(&draw(bar)), IconName::Known("Minus", _)));
        let plus = draw(|x, y| bar(x, y) || bar(y, x));
        assert!(matches!(named(&plus), IconName::Known("Add", _)));
        assert!(!matches!(named(&draw(|_, _| false)), IconName::Known(..)));
    }

    #[test]
    fn a_name_needs_enough_certainty() {
        let mut p = [0.0; 40];
        p[0] = 0.55;
        assert_eq!(best(&p), IconName::Unsure);
        p[0] = 0.7;
        assert_eq!(best(&p), IconName::Known("Cart", 0.7));
        p[0] = 0.05;
        p[39] = 0.95;
        assert_eq!(best(&p), IconName::NoneOfThese);
    }
}
