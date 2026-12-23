//! Links inside a line of text.
//!
//! The control detector boxes whole lines or pieces of words ("olicy" of "Privacy Policy", "hours
//! ago" of "3 hours ago"), and misses many links in a text altogether. A line that was read is
//! cut into its words here, by the gaps that make every word as wide as its letters. Words
//! that differ from the rest of the line in ink or underline, and the items of a "a | b | c" line,
//! are links of their own, named with the exact words.

use sight_core::{BoundingBox, ElementRole, ElementState, RawFrameView, TierLevel, UiElement};

use crate::rects::ControlRect;

#[derive(Clone, Debug)]
struct Word {
    x0: f32,
    x1: f32,
    ink: [f32; 3],
    underlined: bool,
    /// The comma after it is not in its colour: a link ends here.
    ends: bool,
    text: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Link {
    pub bounds: BoundingBox,
    pub text: String,
    /// Names a control that is there, but makes no new one: the whole line, or too weak a sign.
    pub only_names: bool,
}

fn gap(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    (0..3).map(|c| (a[c] - b[c]).powi(2)).sum::<f32>().sqrt()
}

fn spread(c: &[f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn is_separator(t: &str) -> bool {
    matches!(t, "|" | "·" | "•" | "›" | "»" | "/")
}

/// Rough width of a word in units of one lower-case letter.
fn units(word: &str) -> f32 {
    word.chars()
        .map(|c| match c {
            'i' | 'j' | 'l' | '.' | ',' | ':' | ';' | '\'' | '|' | '!' | '`' => 0.5,
            'f' | 't' | 'r' | 'I' | '(' | ')' | '[' | ']' | '-' | '"' | '/' | ' ' => 0.65,
            'm' | 'M' | 'W' | '@' | '%' => 1.6,
            'w' => 1.35,
            c if c.is_uppercase() => 1.25,
            _ => 1.0,
        })
        .sum()
}

/// Which of the `gaps` (width, start) between `first` and `end` are the spaces: the choice under
/// which every word is about as wide as its letters. The widest gaps are not always the spaces: in
/// small text the one beside a "1" is as wide. A piece that is no word (a vote arrow, an icon)
/// may be left out. None when nothing fits well.
fn fit_words(
    tokens: &[&str],
    first: usize,
    end: usize,
    gaps: &[(usize, usize)],
) -> Option<Vec<(usize, usize)>> {
    let n = tokens.len();
    let m = gaps.len() + 1; // pieces of ink
    if m < n || m > 400 {
        return None;
    }
    let from = |p: usize| {
        if p == 0 {
            first
        } else {
            gaps[p - 1].1 + gaps[p - 1].0
        }
    };
    let to = |p: usize| if p + 1 == m { end } else { gaps[p].1 };
    let want: Vec<f32> = tokens.iter().map(|t| units(t)).collect();
    let total = want.iter().sum::<f32>() + 0.5 * (n - 1) as f32;
    let mut best: Option<(f32, Vec<(usize, usize)>)> = None;
    for shrink in [1.0, 0.93, 0.86] {
        let u = (end - first) as f32 / total * shrink; // px per unit; less when a piece is left out
        const SKIP: f32 = 1.6;
        // cost[k][p]: words 0..k placed on pieces 0..p
        let mut cost = vec![vec![f32::INFINITY; m + 1]; n + 1];
        let mut back = vec![vec![usize::MAX; m + 1]; n + 1];
        cost[0][0] = 0.0;
        for k in 0..=n {
            for p in 0..m {
                let c = cost[k][p];
                if !c.is_finite() {
                    continue;
                }
                let skipped = c + SKIP * (1.0 + (to(p) - from(p)) as f32 / (u * 2.0));
                if skipped < cost[k][p + 1] {
                    cost[k][p + 1] = skipped;
                    back[k][p + 1] = usize::MAX;
                }
                if k == n {
                    continue;
                }
                for q in p..m {
                    let width = (to(q) - from(p)) as f32;
                    let off = (width - want[k] * u) / (u * (0.35 + 0.22 * want[k]));
                    if off > 3.0 {
                        break;
                    }
                    // a space is wider than the gaps between letters
                    let space = if q + 1 < m {
                        (0.5 - gaps[q].0 as f32 / u).max(0.0) * 3.0
                    } else {
                        0.0
                    };
                    let c = c + off * off + space;
                    if c < cost[k + 1][q + 1] {
                        cost[k + 1][q + 1] = c;
                        back[k + 1][q + 1] = p;
                    }
                }
            }
        }
        let c = cost[n][m];
        if c.is_finite() && best.as_ref().is_none_or(|b| c < b.0) {
            let (mut k, mut p) = (n, m);
            let mut spans = Vec::with_capacity(n);
            while p > 0 {
                let b = back[k][p];
                if b == usize::MAX {
                    p -= 1;
                } else {
                    spans.push((from(b), to(p - 1)));
                    p = b;
                    k -= 1;
                }
            }
            spans.reverse();
            best = Some((c, spans));
        }
    }
    best.filter(|(c, s)| s.len() == n && *c <= 1.0 * n as f32 + 3.0)
        .map(|b| b.1)
}

/// The words of a line with their places, or None when gaps and text do not agree.
fn words_of(frame: RawFrameView<'_>, line: BoundingBox, text: &str) -> Option<Vec<Word>> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    if tokens.is_empty() || !(7.0..=40.0).contains(&line.height) || line.width < 12.0 {
        return None;
    }
    let x0 = (line.x - 2.0).max(0.0) as usize;
    let x1 = ((line.right() + 2.0) as usize).min(frame.width as usize);
    let y0 = line.y.max(0.0) as usize;
    let y1 = ((line.bottom() + 2.0) as usize).min(frame.height as usize);
    if x1 <= x0 + 8 || y1 <= y0 + 5 {
        return None;
    }
    let (w, h) = (x1 - x0, y1 - y0);
    let px = |x: usize, y: usize| {
        let [r, g, b, _] = frame.rgba_at((x0 + x) as u32, (y0 + y) as u32);
        [r as f32, g as f32, b as f32]
    };
    let mut paper = [0.0; 3];
    for (c, p) in paper.iter_mut().enumerate() {
        let mut v: Vec<f32> = (0..w * h).map(|i| px(i % w, i / w)[c]).collect();
        v.sort_by(f32::total_cmp);
        *p = v[v.len() / 2];
    }
    let mut inked: Vec<bool> = (0..w * h)
        .map(|i| gap(&px(i % w, i / w), &paper) > 40.0)
        .collect();
    // no letter has a bar this long: an underline, which would close every gap
    let bar = (line.height * 1.3).max(14.0) as usize;
    let mut under = vec![false; w];
    for y in h / 2..h {
        let mut x = 0;
        while x < w {
            let start = x;
            while x < w && inked[y * w + x] {
                x += 1;
            }
            if x - start >= bar {
                inked[y * w + start..y * w + x].fill(false);
                under[start..x].fill(true);
            }
            x += 1;
        }
    }
    let col: Vec<bool> = (0..w).map(|x| (0..h).any(|y| inked[y * w + x])).collect();
    let first = col.iter().position(|c| *c)?;
    let last = col.iter().rposition(|c| *c)?;
    let mut gaps: Vec<(usize, usize)> = Vec::new(); // (width, start)
    let mut x = first;
    while x <= last {
        let start = x;
        while x <= last && !col[x] {
            x += 1;
        }
        if x > start {
            gaps.push((x - start, start));
        }
        x += 1;
    }
    let spans = fit_words(&tokens, first, last + 1, &gaps)?;
    let mut words = Vec::with_capacity(tokens.len());
    for (t, (from, to)) in tokens.iter().zip(spans) {
        let mut ink: Vec<[f32; 3]> = (from..to)
            .flat_map(|x| (0..h).map(move |y| (x, y)))
            .filter(|(x, y)| inked[y * w + x])
            .map(|(x, y)| px(x, y))
            .collect();
        ink.sort_by(|a, b| gap(b, &paper).total_cmp(&gap(a, &paper)));
        ink.truncate((ink.len() / 5).max(3));
        let m = ink.len().max(1) as f32;
        let mean = |c: usize| ink.iter().map(|p| p[c]).sum::<f32>() / m;
        words.push(Word {
            x0: (x0 + from) as f32,
            x1: (x0 + to) as f32,
            ink: [mean(0), mean(1), mean(2)],
            underlined: under[from..to].iter().filter(|u| **u).count() * 10 >= (to - from) * 8,
            ends: false,
            text: t.to_string(),
        });
        if t.ends_with(',') {
            let last_ink = (from..to).rev().find(|x| !col[*x]).map_or(to, |x| x + 1);
            let comma: Option<[f32; 3]> = (last_ink..to)
                .flat_map(|x| (0..h).map(move |y| (x, y)))
                .filter(|(x, y)| inked[y * w + x])
                .map(|(x, y)| px(x, y))
                .max_by(|a, b| gap(a, &paper).total_cmp(&gap(b, &paper)));
            if let (Some(c), Some(word)) = (comma, words.last_mut()) {
                word.ends = (to - last_ink) as f32 <= line.height * 0.3
                    && spread(&word.ink) - spread(&c) > 50.0;
            }
        }
    }
    Some(words)
}

/// "3 hours ago": the time of a post is its link on most sites, and looks like the text beside it.
fn is_age(w: &[Word]) -> bool {
    let unit = w[1].text.to_lowercase();
    let unit = unit.trim_end_matches('s');
    w[0].text.chars().all(|c| c.is_ascii_digit())
        && matches!(
            unit,
            "second" | "sec" | "minute" | "min" | "hour" | "day" | "week" | "month" | "year"
        )
        && w[2].text.trim_end_matches(',').eq_ignore_ascii_case("ago")
}

/// Clear enough a link to add one where nothing was detected. Not a lone small word, a list's
/// number or a piece of program code, whose colours mean something else.
fn sure_link(text: &str, word: &Word, main: &Word) -> bool {
    const SMALL: [&str; 24] = [
        "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "in", "is", "it", "of",
        "on", "or", "that", "the", "this", "to", "was", "were", "with", "you",
    ];
    let code = text.contains(['<', '>', '{', '}', '=', '`', '(', ')', '$'])
        || text.starts_with(':')
        || text.contains("__");
    let small = text
        .split_whitespace()
        .all(|w| SMALL.contains(&w.to_lowercase().as_str()));
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let signs = text.chars().filter(|c| c.is_alphanumeric()).count();
    !code
        && !small
        && (letters >= 2 && signs >= 3 || text.starts_with('#'))
        && (word.underlined != main.underlined || gap(&word.ink, &main.ink) >= 90.0)
}

pub(crate) fn links_in_line(frame: RawFrameView<'_>, line: BoundingBox, text: &str) -> Vec<Link> {
    let Some(words) = words_of(frame, line, text) else {
        return Vec::new();
    };
    let bars = words.iter().filter(|w| is_separator(&w.text)).count();
    // items: apart by a separator or by far more than a space
    let wide = (line.height * 0.55).max(8.0);
    let mut items: Vec<&[Word]> = Vec::new();
    let mut from = 0;
    for i in 0..words.len() {
        if is_separator(&words[i].text) {
            items.push(&words[from..i]);
            from = i + 1;
        } else if i > from && words[i].x0 - words[i - 1].x1 >= wide {
            items.push(&words[from..i]);
            from = i;
        }
    }
    items.push(&words[from..]);
    items.retain(|i| !i.is_empty());

    let same = |a: &Word, b: &Word| a.underlined == b.underlined && gap(&a.ink, &b.ink) <= 50.0;
    // the ink of the plain text: the commonest, but a neutral one before a coloured one
    let weight = |a: &Word| {
        words
            .iter()
            .filter(|b| same(a, b))
            .map(|b| b.text.chars().count())
            .sum::<usize>()
    };
    let plain = |a: &&Word| spread(&a.ink) <= 60.0 && !a.underlined;
    let total: usize = words.iter().map(|w| w.text.chars().count()).sum();
    let Some(main) = words
        .iter()
        .filter(plain)
        .max_by_key(|a| weight(a))
        .filter(|a| weight(a) * 4 >= total)
        .or_else(|| words.iter().max_by_key(|a| weight(a)))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in &items {
        let mut runs: Vec<(&[Word], bool)> = Vec::new();
        let mut from = 0;
        let mut i = 0;
        while i < item.len() {
            if i + 3 <= item.len() && is_age(&item[i..i + 3]) {
                if i > from {
                    runs.push((&item[from..i], false));
                }
                runs.push((&item[i..i + 3], true));
                i += 3;
                from = i;
                continue;
            }
            if i > from && (item[i - 1].ends || !same(&item[i - 1], &item[i])) {
                runs.push((&item[from..i], false));
                from = i;
            }
            i += 1;
        }
        if from < item.len() {
            runs.push((&item[from..], false));
        }
        let alone = runs.len() == 1;
        for (run, age) in runs {
            let (a, b) = (&run[0], &run[run.len() - 1]);
            let apart = !same(a, main);
            let coloured = spread(&a.ink) > 60.0;
            let listed = bars >= 2 && alone;
            let link = age || a.underlined || coloured || apart || listed;
            let text = run
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let text = text
                .trim_matches(|c: char| matches!(c, '(' | ')' | ',' | ';' | '"'))
                .trim_end_matches(['.', ':']);
            if !link || text.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
                continue;
            }
            if let Ok(bounds) = BoundingBox::new(a.x0, line.y, b.x1 - a.x0, line.height) {
                out.push(Link {
                    bounds,
                    text: text.to_string(),
                    only_names: run.len() == words.len()
                        || !(age || listed || sure_link(text, a, main)),
                });
            }
        }
    }
    out
}

/// Names the controls that stand on a link with its exact words, and adds the links that have none.
pub(crate) fn add_links(
    elements: &mut Vec<UiElement>,
    frame: RawFrameView<'_>,
    lines: &[(BoundingBox, String)],
    rects: &[ControlRect],
) {
    let mut made = 0;
    for (line, text) in lines {
        let boxed = rects.iter().any(|r| {
            r.bounds.height <= line.height * 4.0
                && r.bounds.contains(line.center().0, line.center().1)
                && r.bounds.width <= line.width * 2.0 + 60.0
        });
        if boxed {
            continue; // the text of a drawn button or field
        }
        for link in links_in_line(frame, *line, text) {
            let b = link.bounds;
            let on = |e: &UiElement| {
                let over = e.bounds.right().min(b.right()) - e.bounds.x.max(b.x);
                (e.bounds.center().1 - b.center().1).abs() <= b.height * 0.5
                    && e.bounds.height <= b.height * 2.2
                    && over >= e.bounds.width.min(b.width) * 0.6
            };
            let control =
                |e: &UiElement| matches!(e.role, ElementRole::Button | ElementRole::Icon) && on(e);
            let fits = |e: &UiElement| e.bounds.width <= b.width * 1.3 + 8.0;
            // a tick box, field or drawn control here is more than a link
            if elements.iter().any(|e| {
                on(e)
                    && !matches!(
                        e.role,
                        ElementRole::Button
                            | ElementRole::Icon
                            | ElementRole::TextLabel
                            | ElementRole::Container
                    )
            }) {
                continue;
            }
            let hit = elements
                .iter()
                .enumerate()
                .filter(|(_, e)| control(e) && fits(e))
                .max_by(|a, c| a.1.bounds.iou(&b).total_cmp(&c.1.bounds.iou(&b)))
                .map(|(i, _)| i);
            if let Some(i) = hit {
                let e = &mut elements[i];
                e.role = ElementRole::Button;
                e.label = Some(link.text.clone());
                e.bounds = b;
                e.safe_point = b.safe_interior_point(1.0);
                let id = e.id.clone();
                elements.retain(|e| e.id == id || !(control(e) && fits(e)));
                continue;
            }
            if link.only_names {
                continue;
            }
            let e = UiElement {
                id: format!("t1:link{made}"),
                role: ElementRole::Button,
                label: Some(link.text),
                bounds: b,
                safe_point: b.safe_interior_point(1.0),
                calibrated: None,
                confidence: 0.80,
                provenance: TierLevel::T1Onnx,
                state: Some(ElementState {
                    enabled: true,
                    checked: None,
                }),
                parts: Vec::new(),
                group: None,
                region: None,
            };
            if e.validate().is_ok() {
                made += 1;
                elements.push(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Words drawn as blocks of 6 px letters 1 px apart, spaces 6 px wide.
    fn draw(words: &[(&str, [u8; 3], bool)]) -> (u32, Vec<u8>, BoundingBox, String) {
        let w = 700_u32;
        let mut px = [255_u8; 4].repeat((w * 30) as usize);
        let mut x = 10_usize;
        for (t, ink, under) in words {
            let end = x + t.len() * 7;
            for xx in x..end {
                let letter = (xx - x) % 7 < 6;
                for y in 8..18_usize {
                    if letter {
                        px[(y * w as usize + xx) * 4..][..3].copy_from_slice(ink);
                    }
                }
                if *under {
                    px[(20 * w as usize + xx) * 4..][..3].copy_from_slice(ink);
                }
            }
            x = end + 5;
        }
        let text = words.iter().map(|w| w.0).collect::<Vec<_>>().join(" ");
        let line = BoundingBox::new(8.0, 6.0, (x - 11) as f32, 16.0).unwrap();
        (w, px, line, text)
    }

    fn found(words: &[(&str, [u8; 3], bool)]) -> Vec<String> {
        let (w, px, line, text) = draw(words);
        let view = RawFrameView::new(w, 30, &px).unwrap();
        links_in_line(view, line, &text)
            .into_iter()
            .map(|l| l.text)
            .collect()
    }

    const K: [u8; 3] = [30, 30, 30];
    const BLUE: [u8; 3] = [20, 80, 220];

    #[test]
    fn a_link_in_a_sentence_is_found_with_its_whole_name() {
        let s = [
            ("Read", K, false),
            ("our", K, false),
            ("Privacy", BLUE, false),
            ("Policy,", BLUE, false),
            ("please", K, false),
        ];
        assert_eq!(found(&s), ["Privacy Policy"]);
        let s = [
            ("Read", K, false),
            ("the", K, false),
            ("terms", K, true),
            ("first", K, false),
        ];
        assert_eq!(found(&s), ["terms"]);
    }

    #[test]
    fn a_ticket_number_is_a_link_and_program_code_is_not() {
        let s = [
            ("gh-162540", BLUE, false),
            ("Implement", K, false),
            ("the", BLUE, false),
            ("new", K, false),
            ("fib(n)", BLUE, false),
            ("syntax", K, false),
        ];
        let (w, px, line, text) = draw(&s);
        let links = links_in_line(RawFrameView::new(w, 30, &px).unwrap(), line, &text);
        let made: Vec<_> = links
            .iter()
            .filter(|l| !l.only_names)
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(made, ["gh-162540"]);
    }

    #[test]
    fn plain_text_has_no_links() {
        let s = [
            ("Your", K, false),
            ("order", K, false),
            ("NW-552890", K, false),
            ("ships", K, false),
        ];
        assert!(found(&s).is_empty());
    }

    #[test]
    fn a_byline_is_cut_into_its_links() {
        let s = [
            ("90", K, false),
            ("points", K, false),
            ("3", K, false),
            ("hours", K, false),
            ("ago", K, false),
            ("|", K, false),
            ("hide", K, false),
            ("|", K, false),
            ("41", K, false),
            ("comments", K, false),
        ];
        assert_eq!(found(&s), ["3 hours ago", "hide", "41 comments"]);
    }
}
