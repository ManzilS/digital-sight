use alloc::string::ToString;
use alloc::vec::Vec;

use crate::contracts::{BoundingBox, ElementRole, RawFrameView, UiElement};
use crate::math::fabsf;

const WORK_DIM: usize = 24;
const GLYPH_DIM: usize = 16;
const MIN_CLASSIFY_CONF: f32 = 0.76;
const MIN_CLASSIFY_MARGIN: f32 = 0.08;
/// Share of the outer band of the ink box a hollow checkbox fills. A 2 px frame on a 20 px
/// box measures about 0.57 with block sampling; the empty-center test is what separates a
/// checkbox from other square icons.
const CHECKBOX_MIN_BORDER_INK: f32 = 0.55;

/// Common UI iconography recognized purely from polarity-invariant geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommonIcon {
    Back,
    Forward,
    Up,
    Refresh,
    Minimize,
    Maximize,
    Close,
    Menu,
    More,
    Home,
    Search,
    Settings,
    Add,
    Share,
    Bookmark,
    Like,
    Comment,
    ChevronUp,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    Volume,
    ThumbsUp,
    ThumbsDown,
    Check,
}

impl CommonIcon {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Back => "Back",
            Self::Forward => "Forward",
            Self::Up => "Up",
            Self::Refresh => "Refresh",
            Self::Minimize => "Minimize",
            Self::Maximize => "Maximize",
            Self::Close => "Close",
            Self::Menu => "Menu",
            Self::More => "More",
            Self::Home => "Home",
            Self::Search => "Search",
            Self::Settings => "Settings",
            Self::Add => "Add",
            Self::Share => "Share",
            Self::Bookmark => "Bookmark",
            Self::Like => "Like",
            Self::Comment => "Comment",
            Self::ChevronUp => "ChevronUp",
            Self::ChevronDown => "ChevronDown",
            Self::ChevronLeft => "ChevronLeft",
            Self::ChevronRight => "ChevronRight",
            Self::Volume => "Volume",
            Self::ThumbsUp => "ThumbsUp",
            Self::ThumbsDown => "ThumbsDown",
            Self::Check => "Check",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        ALL_ICONS
            .iter()
            .copied()
            .find(|icon| icon.label().eq_ignore_ascii_case(label))
    }
}

const ALL_ICONS: [CommonIcon; 25] = [
    CommonIcon::Back,
    CommonIcon::Forward,
    CommonIcon::Up,
    CommonIcon::Refresh,
    CommonIcon::Minimize,
    CommonIcon::Maximize,
    CommonIcon::Close,
    CommonIcon::Menu,
    CommonIcon::More,
    CommonIcon::Home,
    CommonIcon::Search,
    CommonIcon::Settings,
    CommonIcon::Add,
    CommonIcon::Share,
    CommonIcon::Bookmark,
    CommonIcon::Like,
    CommonIcon::Comment,
    CommonIcon::ChevronUp,
    CommonIcon::ChevronDown,
    CommonIcon::ChevronLeft,
    CommonIcon::ChevronRight,
    CommonIcon::Volume,
    CommonIcon::ThumbsUp,
    CommonIcon::ThumbsDown,
    CommonIcon::Check,
];

/// Classification result from [`classify_icon_crop`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IconMatch {
    pub icon: CommonIcon,
    pub label: &'static str,
    pub confidence: f32,
}

struct Prototype {
    icon: CommonIcon,
    rows: [u16; GLYPH_DIM],
}

const fn parse_glyph(lines: [&str; GLYPH_DIM]) -> [u16; GLYPH_DIM] {
    let mut out = [0u16; GLYPH_DIM];
    let mut y = 0usize;
    while y < GLYPH_DIM {
        let bytes = lines[y].as_bytes();
        let mut row = 0u16;
        let mut x = 0usize;
        while x < GLYPH_DIM && x < bytes.len() {
            if bytes[x] == b'#' {
                row |= 1u16 << (15 - x);
            }
            x += 1;
        }
        out[y] = row;
        y += 1;
    }
    out
}

const PROTOTYPES: &[Prototype] = &[
    // Back (left arrow)
    Prototype {
        icon: CommonIcon::Back,
        rows: parse_glyph([
            "................",
            "......##........",
            ".....##.........",
            "....##..........",
            "...##...........",
            "..##............",
            ".##.............",
            "################",
            "################",
            ".##.............",
            "..##............",
            "...##...........",
            "....##..........",
            ".....##.........",
            "......##........",
            "................",
        ]),
    },
    // Forward (right arrow)
    Prototype {
        icon: CommonIcon::Forward,
        rows: parse_glyph([
            "................",
            "........##......",
            ".........##.....",
            "..........##....",
            "...........##...",
            "............##..",
            ".............##.",
            "################",
            "################",
            ".............##.",
            "............##..",
            "...........##...",
            "..........##....",
            ".........##.....",
            "........##......",
            "................",
        ]),
    },
    // Up (up arrow)
    Prototype {
        icon: CommonIcon::Up,
        rows: parse_glyph([
            ".......##.......",
            "......####......",
            ".....##..##.....",
            "....##.##.##....",
            "...##..##..##...",
            "..##...##...##..",
            ".##....##....##.",
            ".......##.......",
            ".......##.......",
            ".......##.......",
            ".......##.......",
            ".......##.......",
            ".......##.......",
            ".......##.......",
            ".......##.......",
            ".......##.......",
        ]),
    },
    // Refresh (circular arrow)
    Prototype {
        icon: CommonIcon::Refresh,
        rows: parse_glyph([
            ".....######.....",
            "...###....###...",
            "..##.......####.",
            ".##........####.",
            ".##.......#####.",
            "##..............",
            "##..............",
            "##..............",
            "##..............",
            "##..............",
            ".##...........##",
            ".##..........##.",
            "..##........##..",
            "...###....###...",
            ".....######.....",
            "................",
        ]),
    },
    // Minimize (horizontal bar)
    Prototype {
        icon: CommonIcon::Minimize,
        rows: parse_glyph([
            "................",
            "................",
            "................",
            "................",
            "................",
            "................",
            "................",
            "################",
            "################",
            "................",
            "................",
            "................",
            "................",
            "................",
            "................",
            "................",
        ]),
    },
    // Maximize (hollow square)
    Prototype {
        icon: CommonIcon::Maximize,
        rows: parse_glyph([
            "################",
            "################",
            "##............##",
            "##............##",
            "##............##",
            "##............##",
            "##............##",
            "##............##",
            "##............##",
            "##............##",
            "##............##",
            "##............##",
            "##............##",
            "##............##",
            "################",
            "################",
        ]),
    },
    // Maximize / Restore (overlapping squares)
    Prototype {
        icon: CommonIcon::Maximize,
        rows: parse_glyph([
            "....############",
            "....############",
            "....##........##",
            "############..##",
            "############..##",
            "##........##..##",
            "##........##..##",
            "##........##..##",
            "##........##..##",
            "##........##..##",
            "##........######",
            "##........##....",
            "##........##....",
            "##........##....",
            "############....",
            "############....",
        ]),
    },
    // Close (X)
    Prototype {
        icon: CommonIcon::Close,
        rows: parse_glyph([
            "##............##",
            "###..........###",
            ".###........###.",
            "..###......###..",
            "...###....###...",
            "....###..###....",
            ".....######.....",
            "......####......",
            "......####......",
            ".....######.....",
            "....###..###....",
            "...###....###...",
            "..###......###..",
            ".###........###.",
            "###..........###",
            "##............##",
        ]),
    },
    // Menu (3 horizontal bars)
    Prototype {
        icon: CommonIcon::Menu,
        rows: parse_glyph([
            "................",
            "################",
            "################",
            "................",
            "................",
            "................",
            "................",
            "################",
            "################",
            "................",
            "................",
            "................",
            "................",
            "################",
            "################",
            "................",
        ]),
    },
    // More (horizontal 3 dots)
    Prototype {
        icon: CommonIcon::More,
        rows: parse_glyph([
            "................",
            "................",
            "................",
            "................",
            "................",
            "................",
            ".##....##....##.",
            "####..####..####",
            "####..####..####",
            ".##....##....##.",
            "................",
            "................",
            "................",
            "................",
            "................",
            "................",
        ]),
    },
    // More (vertical 3 dots)
    Prototype {
        icon: CommonIcon::More,
        rows: parse_glyph([
            ".......##.......",
            "......####......",
            "......####......",
            ".......##.......",
            "................",
            "................",
            ".......##.......",
            "......####......",
            "......####......",
            ".......##.......",
            "................",
            "................",
            ".......##.......",
            "......####......",
            "......####......",
            ".......##.......",
        ]),
    },
    // Home (house outline)
    Prototype {
        icon: CommonIcon::Home,
        rows: parse_glyph([
            ".......##.......",
            "......####......",
            ".....######.....",
            "....###..###....",
            "...###....###...",
            "..###......###..",
            ".###........###.",
            "###..........###",
            "..##........##..",
            "..##........##..",
            "..##..####..##..",
            "..##..####..##..",
            "..##..#..#..##..",
            "..##..#..#..##..",
            "..############..",
            "..############..",
        ]),
    },
    // Home (solid house)
    Prototype {
        icon: CommonIcon::Home,
        rows: parse_glyph([
            ".......##.......",
            "......####......",
            ".....######.....",
            "....########....",
            "...##########...",
            "..############..",
            ".##############.",
            "################",
            "..############..",
            "..############..",
            "..####....####..",
            "..####....####..",
            "..####....####..",
            "..####....####..",
            "..####....####..",
            "..####....####..",
        ]),
    },
    // Search (magnifying glass, handle bottom-right)
    Prototype {
        icon: CommonIcon::Search,
        rows: parse_glyph([
            "...######.......",
            "..########......",
            ".##......##.....",
            "##........##....",
            "##........##....",
            "##........##....",
            "##........##....",
            "##........##....",
            ".##......##.....",
            "..########......",
            "...######.##....",
            "...........##...",
            "............##..",
            ".............##.",
            "..............##",
            "................",
        ]),
    },
    // Settings (gear ring)
    Prototype {
        icon: CommonIcon::Settings,
        rows: parse_glyph([
            "......####......",
            "..##..####..##..",
            ".####.####.####.",
            "..############..",
            "...###....###...",
            "..###......###..",
            "####........####",
            "####........####",
            "####........####",
            "####........####",
            "..###......###..",
            "...###....###...",
            "..############..",
            ".####.####.####.",
            "..##..####..##..",
            "......####......",
        ]),
    },
    // Add (plus sign)
    Prototype {
        icon: CommonIcon::Add,
        rows: parse_glyph([
            ".......##.......",
            ".......##.......",
            ".......##.......",
            ".......##.......",
            ".......##.......",
            ".......##.......",
            ".......##.......",
            "################",
            "################",
            ".......##.......",
            ".......##.......",
            ".......##.......",
            ".......##.......",
            ".......##.......",
            ".......##.......",
            ".......##.......",
        ]),
    },
    // Share (3 connected nodes)
    Prototype {
        icon: CommonIcon::Share,
        rows: parse_glyph([
            "...........####.",
            "..........######",
            "..........######",
            ".........######.",
            ".......###......",
            ".....###........",
            ".####...........",
            "######..........",
            "######..........",
            ".####...........",
            ".....###........",
            ".......###......",
            ".........######.",
            "..........######",
            "..........######",
            "...........####.",
        ]),
    },
    // Bookmark (ribbon)
    Prototype {
        icon: CommonIcon::Bookmark,
        rows: parse_glyph([
            "..############..",
            "..############..",
            "..##........##..",
            "..##........##..",
            "..##........##..",
            "..##........##..",
            "..##........##..",
            "..##........##..",
            "..##........##..",
            "..##........##..",
            "..##........##..",
            "..##...##...##..",
            "..##..####..##..",
            "..##.##..##.##..",
            "..####....####..",
            "..###......###..",
        ]),
    },
    // Like (heart)
    Prototype {
        icon: CommonIcon::Like,
        rows: parse_glyph([
            "................",
            "..####....####..",
            ".######..######.",
            "################",
            "################",
            "################",
            "################",
            ".##############.",
            "..############..",
            "...##########...",
            "....########....",
            ".....######.....",
            "......####......",
            ".......##.......",
            "................",
            "................",
        ]),
    },
    // Comment (speech bubble)
    Prototype {
        icon: CommonIcon::Comment,
        rows: parse_glyph([
            "..############..",
            ".##############.",
            "##............##",
            "##............##",
            "##............##",
            "##............##",
            "##............##",
            "##............##",
            "##............##",
            ".##############.",
            "..####..######..",
            "..###.##........",
            "..####..........",
            "..###...........",
            "..##............",
            "................",
        ]),
    },
    // ChevronUp
    Prototype {
        icon: CommonIcon::ChevronUp,
        rows: parse_glyph([
            "................",
            "................",
            "................",
            ".......##.......",
            "......####......",
            ".....##..##.....",
            "....##....##....",
            "...##......##...",
            "..##........##..",
            ".##..........##.",
            "##............##",
            "................",
            "................",
            "................",
            "................",
            "................",
        ]),
    },
    // ChevronDown
    Prototype {
        icon: CommonIcon::ChevronDown,
        rows: parse_glyph([
            "................",
            "................",
            "................",
            "................",
            "##............##",
            ".##..........##.",
            "..##........##..",
            "...##......##...",
            "....##....##....",
            ".....##..##.....",
            "......####......",
            ".......##.......",
            "................",
            "................",
            "................",
            "................",
        ]),
    },
    // ChevronLeft
    Prototype {
        icon: CommonIcon::ChevronLeft,
        rows: parse_glyph([
            "..........##....",
            ".........##.....",
            "........##......",
            ".......##.......",
            "......##........",
            ".....##.........",
            "....##..........",
            "...##...........",
            "...##...........",
            "....##..........",
            ".....##.........",
            "......##........",
            ".......##.......",
            "........##......",
            ".........##.....",
            "..........##....",
        ]),
    },
    // ChevronRight
    Prototype {
        icon: CommonIcon::ChevronRight,
        rows: parse_glyph([
            "....##..........",
            ".....##.........",
            "......##........",
            ".......##.......",
            "........##......",
            ".........##.....",
            "..........##....",
            "...........##...",
            "...........##...",
            "..........##....",
            ".........##.....",
            "........##......",
            ".......##.......",
            "......##........",
            ".....##.........",
            "....##..........",
        ]),
    },
    // Volume (speaker + waves)
    Prototype {
        icon: CommonIcon::Volume,
        rows: parse_glyph([
            ".......##.......",
            "......###.......",
            ".....####..##...",
            "....#####...##..",
            "#########....##.",
            "#########.##..##",
            "#########..##.##",
            "#########..##.##",
            "#########..##.##",
            "#########..##.##",
            "#########.##..##",
            "#########....##.",
            "....#####...##..",
            ".....####..##...",
            "......###.......",
            ".......##.......",
        ]),
    },
    // ThumbsUp
    Prototype {
        icon: CommonIcon::ThumbsUp,
        rows: parse_glyph([
            "........##......",
            ".......###......",
            ".......###......",
            "......####......",
            ".....#####......",
            "####.##########.",
            "####.###########",
            "####.###########",
            "####.###########",
            "####.###########",
            "####.###########",
            "####.##########.",
            "####.##########.",
            "####.#########..",
            "####.########...",
            "................",
        ]),
    },
    // ThumbsDown
    Prototype {
        icon: CommonIcon::ThumbsDown,
        rows: parse_glyph([
            "................",
            "####.########...",
            "####.#########..",
            "####.##########.",
            "####.##########.",
            "####.###########",
            "####.###########",
            "####.###########",
            "####.###########",
            "####.###########",
            "####.##########.",
            ".....#####......",
            "......####......",
            ".......###......",
            ".......###......",
            "........##......",
        ]),
    },
    // Check (checkmark)
    Prototype {
        icon: CommonIcon::Check,
        rows: parse_glyph([
            "................",
            "................",
            ".............###",
            "............###.",
            "...........###..",
            "..........###...",
            ".........###....",
            "##......###.....",
            "###....###......",
            ".###..###.......",
            "..######........",
            "...####.........",
            "....##..........",
            "................",
            "................",
            "................",
        ]),
    },
];

struct ExtractedGlyph {
    bits: [u16; GLYPH_DIM],
    soft: [f32; GLYPH_DIM * GLYPH_DIM],
    ink_aspect: f32,
    fill_ratio: f32,
    center_ink: f32,
    border_ink: f32,
    diag_score: f32,
    cross_score: f32,
    top_width_ratio: f32,
    horiz_bands: u8,
    vert_bands: u8,
    left_mass: f32,
    right_mass: f32,
    top_mass: f32,
    bottom_mass: f32,
}

/// Fraction of pixels set across the four 3x3 corners of the 16x16 glyph.
/// Squares (checkboxes, maximize) fill the corners; circles (radio buttons) leave them empty.
fn glyph_corner_ink(bits: &[u16; GLYPH_DIM]) -> f32 {
    let mut hits = 0u32;
    let total = 36u32; // 4 * 3 * 3
    for &r in &[0usize, 1, 2, 13, 14, 15] {
        for &c in &[0usize, 1, 2, 13, 14, 15] {
            if (bits[r] >> (15 - c)) & 1 != 0 {
                hits += 1;
            }
        }
    }
    hits as f32 / total as f32
}

/// True when all four outermost glyph lines are inked along most of their middle (9 of the
/// 12 cells 2..=13): the straight sides of a square or rounded square. A circle touches each
/// edge line for only about 6 of them.
fn glyph_has_straight_sides(bits: &[u16; GLYPH_DIM]) -> bool {
    let on = |r: usize, c: usize| (bits[r] >> (15 - c)) & 1 != 0;
    let side = |f: &dyn Fn(usize) -> bool| (2..=13).filter(|&i| f(i)).count() >= 9;
    side(&|i| on(0, i))
        && side(&|i| on(GLYPH_DIM - 1, i))
        && side(&|i| on(i, 0))
        && side(&|i| on(i, GLYPH_DIM - 1))
}

/// Detect whether a small circular crop (`10..=32 px`) is an unselected (`Some(false)`) or
/// selected (`Some(true)`) radio button (`○` vs `◉`).
pub fn detect_radio(frame: RawFrameView<'_>, bounds: BoundingBox) -> Option<bool> {
    if !(10.0..=32.0).contains(&bounds.width) || !(10.0..=32.0).contains(&bounds.height) {
        return None;
    }
    let box_aspect = bounds.width / bounds.height.max(1.0);
    if !(0.78..=1.28).contains(&box_aspect) {
        return None;
    }
    let glyph = extract_glyph(frame, bounds)?;
    if !(0.78..=1.28).contains(&glyph.ink_aspect) {
        return None;
    }
    // Circles leave the four 3x3 corners mostly empty, unlike square checkboxes; a rounded
    // square can too, but its sides run straight along the glyph's edges.
    if glyph_corner_ink(&glyph.bits) > 0.14 || glyph_has_straight_sides(&glyph.bits) {
        return None;
    }
    let mut ring_hits = 0u32;
    let mut ring_total = 0u32;
    let mut inner_hits = 0u32;
    let mut inner_total = 0u32;
    let mut mid_hits = 0u32;
    let mut mid_total = 0u32;
    for (r, &row) in glyph.bits.iter().enumerate().take(GLYPH_DIM) {
        let dy = r as f32 - 7.5;
        for c in 0..GLYPH_DIM {
            let dx = c as f32 - 7.5;
            let d2 = dx * dx + dy * dy;
            let on = (row >> (15 - c)) & 1 != 0;
            if (14.0..=28.0).contains(&d2) {
                mid_total += 1;
                mid_hits += u32::from(on);
            }
            if (25.0..=64.0).contains(&d2) {
                ring_total += 1;
                if on {
                    ring_hits += 1;
                }
            } else if d2 <= 10.5 {
                inner_total += 1;
                if on {
                    inner_hits += 1;
                }
            }
        }
    }
    let ring_ink = ring_hits as f32 / ring_total.max(1) as f32;
    let inner_ink = inner_hits as f32 / inner_total.max(1) as f32;
    if ring_ink < 0.40 {
        return None;
    }
    // A chosen radio drawn as a thick coloured ring round a light centre (Wikipedia's settings)
    // is inked well inside the outline too; an empty one is only a thin outline.
    let thick_ring = mid_hits as f32 / mid_total.max(1) as f32 >= 0.70;
    if inner_ink <= 0.12 {
        Some(thick_ring)
    } else if inner_ink >= 0.32 {
        Some(true)
    } else {
        None
    }
}

/// Detect whether a small square crop (`10..=32 px`) is an unchecked (`Some(false)`) or checked
/// (`Some(true)`) checkbox so checkboxes get `ElementRole::Checkbox` instead of `Settings`.
pub fn detect_checkbox(frame: RawFrameView<'_>, bounds: BoundingBox) -> Option<bool> {
    if !(10.0..=32.0).contains(&bounds.width) || !(10.0..=32.0).contains(&bounds.height) {
        return None;
    }
    let box_aspect = bounds.width / bounds.height.max(1.0);
    if !(0.78..=1.28).contains(&box_aspect) {
        return None;
    }
    let glyph = extract_glyph(frame, bounds)?;
    // A 1 px outline inks too little of the border band, but its four straight sides still
    // say "box" (light-theme rounded checkboxes, returns `2026-12-22_0827` t2).
    if !(0.78..=1.28).contains(&glyph.ink_aspect)
        || (glyph.border_ink < CHECKBOX_MIN_BORDER_INK && !glyph_has_straight_sides(&glyph.bits))
    {
        return None;
    }
    // Circular radio buttons have empty corners; leave them for detect_radio.
    if glyph_corner_ink(&glyph.bits) <= 0.08 {
        return None;
    }
    if glyph.center_ink <= 0.10 {
        Some(false)
    } else if (0.18..=0.75).contains(&glyph.center_ink) {
        Some(true)
    } else {
        None
    }
}

/// Detect whether a wide rectangular control (`>= 80x22 px`) has a downward-pointing
/// dropdown chevron (`▾`, `⌄`, `v`) near its right edge so closed `<select>` / combo boxes
/// are classified as `ElementRole::Dropdown` instead of plain `TextBox` or `Button`.
pub fn detect_dropdown_chevron(frame: RawFrameView<'_>, bounds: BoundingBox) -> bool {
    if bounds.width < 80.0
        || !(22.0..=58.0).contains(&bounds.height)
        || bounds.width < bounds.height * 2.0
    {
        return false;
    }
    let strip_w = bounds.height.clamp(22.0, 38.0);
    let pad_y = (bounds.height * 0.16).clamp(3.0, 8.0);
    let right_box = BoundingBox {
        x: bounds.x + bounds.width - strip_w - 2.0,
        y: bounds.y + pad_y,
        width: (strip_w - 2.0).max(12.0),
        height: (bounds.height - 2.0 * pad_y).max(12.0),
    };
    let Some(glyph) = extract_glyph(frame, right_box) else {
        return false;
    };
    if !(0.45..=2.8).contains(&glyph.ink_aspect) {
        return false;
    }
    let mut total_ink = 0u32;
    let mut left_ink = 0u32;
    let mut right_ink = 0u32;
    let mut top_min_c = GLYPH_DIM;
    let mut top_max_c = 0usize;
    let mut bot_min_c = GLYPH_DIM;
    let mut bot_max_c = 0usize;
    let mut bot_center_ink = 0u32;
    let mut top_rows_with_ink = 0u32;
    let mut bot_rows_with_ink = 0u32;

    for (r, &row) in glyph.bits.iter().enumerate().take(GLYPH_DIM) {
        let mut row_min = GLYPH_DIM;
        let mut row_max = 0usize;
        let mut row_cnt = 0u32;
        for c in 0..GLYPH_DIM {
            if (row >> (15 - c)) & 1 != 0 {
                row_cnt += 1;
                total_ink += 1;
                if c < 8 {
                    left_ink += 1;
                } else {
                    right_ink += 1;
                }
                if c < row_min {
                    row_min = c;
                }
                if c > row_max {
                    row_max = c;
                }
                if r >= 8 && (5..=10).contains(&c) {
                    bot_center_ink += 1;
                }
            }
        }
        if row_cnt > 0 {
            if r < 8 {
                top_rows_with_ink += 1;
                top_min_c = top_min_c.min(row_min);
                top_max_c = top_max_c.max(row_max);
            } else {
                bot_rows_with_ink += 1;
                bot_min_c = bot_min_c.min(row_min);
                bot_max_c = bot_max_c.max(row_max);
            }
        }
    }

    let density = total_ink as f32 / (GLYPH_DIM * GLYPH_DIM) as f32;
    if !(0.06..=0.52).contains(&density) || top_rows_with_ink == 0 || bot_rows_with_ink == 0 {
        return false;
    }
    let sym_diff =
        (left_ink as i32 - right_ink as i32).unsigned_abs() as f32 / total_ink.max(1) as f32;
    if sym_diff > 0.35 || bot_center_ink == 0 {
        return false;
    }
    let top_span = top_max_c.saturating_sub(top_min_c) as f32;
    let bot_span = bot_max_c.saturating_sub(bot_min_c) as f32;
    top_span >= 6.0 && top_span >= bot_span + 2.0
}

/// The menu sign of a web page: three bars of one width, evenly spaced, and nothing else in the
/// box. Read from the pixels because a small thin one (18 px in a box of 44) scored too low as a
/// prototype and stayed without a name (nodejs.org).
fn is_three_bars(frame: RawFrameView<'_>, bounds: BoundingBox) -> bool {
    let Some(b) = bounds.clamp_to_frame(frame.width, frame.height) else {
        return false;
    };
    let (x0, y0) = (b.x.round() as u32, b.y.round() as u32);
    let (w, h) = (b.width as u32, b.height as u32);
    if !(14..=72).contains(&w) || !(12..=72).contains(&h) {
        return false;
    }
    let (x1, y1) = ((x0 + w).min(frame.width), (y0 + h).min(frame.height));
    let luma = |x: u32, y: u32| -> i32 {
        let [r, g, b, _] = frame.rgba_at(x, y);
        (299 * r as i32 + 587 * g as i32 + 114 * b as i32) / 1000
    };
    let mut all: Vec<i32> = (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .map(|(x, y)| luma(x, y))
        .collect();
    if all.is_empty() {
        return false;
    }
    all.sort_unstable();
    let page = all[all.len() / 2];
    // (top, bottom, left, right) of each run of rows with ink
    let mut bars: Vec<(u32, u32, u32, u32)> = Vec::new();
    for y in y0..y1 {
        let ink: Vec<u32> = (x0..x1)
            .filter(|&x| (luma(x, y) - page).abs() > 60)
            .collect();
        let (Some(&l), Some(&r)) = (ink.first(), ink.last()) else {
            continue;
        };
        if (ink.len() as u32) < r - l + 1 {
            return false; // a gap: letters, a frame, dots
        }
        match bars.last_mut() {
            Some(bar) if bar.1 + 1 == y => {
                if bar.2.abs_diff(l) > 1 || bar.3.abs_diff(r) > 1 {
                    return false;
                }
                bar.1 = y;
            }
            _ => bars.push((y, y, l, r)),
        }
    }
    let [a, m, c] = bars[..] else {
        return false;
    };
    let width = a.3 - a.2 + 1;
    let thick = |bar: (u32, u32, u32, u32)| bar.1 - bar.0 + 1;
    (10..=40).contains(&width)
        && [m, c]
            .iter()
            .all(|n| n.2.abs_diff(a.2) <= 1 && n.3.abs_diff(a.3) <= 1)
        && [a, m, c].iter().all(|&n| thick(n) * 4 <= width)
        && (m.0 - a.0).abs_diff(c.0 - m.0) <= 1
        && c.1 - a.0 < width * 5 / 4
        && c.1 - a.0 >= width / 3
}

/// Boxes around every menu sign (see `is_three_bars`) of the frame, found without the detector,
/// which missed the one of nodejs.org on every other look.
pub fn find_menu_signs(frame: RawFrameView<'_>) -> Vec<BoundingBox> {
    const MIN: u32 = 12;
    const MAX: u32 = 34;
    let luma = |x: u32, y: u32| -> i32 {
        let [r, g, b, _] = frame.rgba_at(x, y);
        (299 * r as i32 + 587 * g as i32 + 114 * b as i32) / 1000
    };
    // Upper edges of short bars: (left, right, y)
    let mut tops: Vec<(u32, u32, u32)> = Vec::new();
    let mut found: Vec<BoundingBox> = Vec::new();
    for y in 1..frame.height.saturating_sub(1) {
        let mut x = 1;
        while x + 1 < frame.width {
            if (luma(x, y) - luma(x, y - 1)).abs() <= 60 {
                x += 1;
                continue;
            }
            let from = x;
            while x + 1 < frame.width && (luma(x, y) - luma(x, y - 1)).abs() > 60 {
                x += 1;
            }
            if (MIN..=MAX).contains(&(x - from)) {
                tops.push((from, x, y));
            }
        }
    }
    for (i, &(l, r, y)) in tops.iter().enumerate() {
        let below = tops[i + 1..]
            .iter()
            .take_while(|t| t.2 <= y + r - l + 4)
            .filter(|t| t.0.abs_diff(l) <= 1 && t.1.abs_diff(r) <= 1 && t.2 > y)
            .count();
        if below < 2 {
            continue;
        }
        let pad = 5.0;
        for height in ((r - l) / 3)..=((r - l) * 5 / 4) {
            let Ok(b) = BoundingBox::new(
                l as f32 - pad,
                y as f32 - pad,
                (r - l) as f32 + 2.0 * pad,
                height as f32 + 2.0 * pad,
            ) else {
                continue;
            };
            if is_three_bars(frame, b) {
                if !found.iter().any(|f| f.iou(&b) > 0.3) {
                    found.push(b);
                }
                break;
            }
        }
    }
    found
}

/// Classify a single icon crop using polarity-invariant foreground extraction,
/// multicolor logo rejection, 16x16 soft-dilated prototype matching, and structural cues.
pub fn classify_icon_crop(frame: RawFrameView<'_>, bounds: BoundingBox) -> Option<IconMatch> {
    if is_three_bars(frame, bounds) {
        return Some(IconMatch {
            icon: CommonIcon::Menu,
            label: CommonIcon::Menu.label(),
            confidence: 0.95,
        });
    }
    let glyph = extract_glyph(frame, bounds)?;

    // Empty square checkboxes (10..=32px) must never be mislabeled as Settings/Maximize.
    if (10.0..=32.0).contains(&bounds.width)
        && (10.0..=32.0).contains(&bounds.height)
        && (0.78..=1.28).contains(&glyph.ink_aspect)
        && glyph.border_ink >= CHECKBOX_MIN_BORDER_INK
        && glyph.center_ink <= 0.10
    {
        return None;
    }

    let (mut best_icon, mut best_score, mut second_score) = score_all_icons(&glyph);

    // If the icon sits inside a bordered button box (>= 26x26 px with perimeter border ink),
    // try an interior inset crop so the outer button border doesn't swallow the inner glyph.
    if bounds.width >= 26.0 && bounds.height >= 26.0 && glyph.border_ink >= 0.35 {
        let inset = (bounds.width.min(bounds.height) * 0.16).clamp(4.0, 9.0);
        let inner = BoundingBox {
            x: bounds.x + inset,
            y: bounds.y + inset,
            width: (bounds.width - 2.0 * inset).max(10.0),
            height: (bounds.height - 2.0 * inset).max(10.0),
        };
        if let Some(inner_glyph) = extract_glyph(frame, inner) {
            let (in_icon, in_best, in_second) = score_all_icons(&inner_glyph);
            if in_best - in_second > best_score - second_score && in_best >= best_score {
                best_icon = in_icon;
                best_score = in_best;
                second_score = in_second;
            }
        }
    }

    let margin = best_score - second_score;
    if best_score >= MIN_CLASSIFY_CONF && margin >= MIN_CLASSIFY_MARGIN {
        Some(IconMatch {
            icon: best_icon,
            label: best_icon.label(),
            confidence: best_score.clamp(0.0, 0.96),
        })
    } else {
        None
    }
}

/// Apply spatial context priors (window-chrome trio, nav cluster, search-in-textbox,
/// kiosk Home+Menu pair) to boost and label common icons without overwriting real OCR labels.
pub fn apply_spatial_icon_priors(elements: &mut [UiElement], frame: RawFrameView<'_>) {
    if elements.len() < 2 {
        return;
    }

    // 1. Window-chrome trio: Minimize, Maximize, Close on the same horizontal row.
    apply_window_chrome_prior(elements, frame);

    // 2. Navigation cluster: Back, Forward, optional Up / Refresh on the same horizontal row.
    apply_nav_cluster_prior(elements, frame);

    // 3. Search icon inside or directly adjacent to a wide TextBox.
    apply_search_textbox_prior(elements, frame);

    // 4. Kiosk / Nav-bar Home + Menu pair.
    apply_home_menu_prior(elements, frame);
}

fn is_in_excluded_system_bar(bounds: BoundingBox, frame: RawFrameView<'_>) -> bool {
    let fh = frame.height.max(1) as f32;
    let in_taskbar = bounds.y > fh * 0.90;
    let in_status_bar = bounds.y < fh * 0.04 && bounds.width.max(bounds.height) < 42.0;
    in_taskbar || in_status_bar
}

fn is_icon_label_mutable(el: &UiElement) -> bool {
    if !matches!(el.role, ElementRole::Icon | ElementRole::Button) {
        return false;
    }
    if el.bounds.width > 320.0 || el.bounds.height > 320.0 {
        return false;
    }
    match el.label.as_deref() {
        None => true,
        Some(lbl) => CommonIcon::from_label(lbl).is_some(),
    }
}

fn is_chrome_label_mutable(el: &UiElement) -> bool {
    if is_icon_label_mutable(el) {
        return true;
    }
    if !matches!(el.role, ElementRole::Icon | ElementRole::Button) {
        return false;
    }
    if let Some(lbl) = el.label.as_deref() {
        let trimmed = lbl.trim();
        matches!(
            trimmed,
            "-" | "_" | "x" | "X" | "o" | "O" | "[]" | "×" | "—" | "Minus"
        )
    } else {
        true
    }
}

fn apply_window_chrome_prior(elements: &mut [UiElement], frame: RawFrameView<'_>) {
    let mut cands: Vec<usize> = elements
        .iter()
        .enumerate()
        .filter(|(_, el)| {
            is_chrome_label_mutable(el)
                && !is_in_excluded_system_bar(el.bounds, frame)
                && el.bounds.width >= 10.0
                && el.bounds.width <= 68.0
                && el.bounds.height >= 10.0
                && el.bounds.height <= 64.0
        })
        .map(|(idx, _)| idx)
        .collect();

    if cands.len() < 3 {
        return;
    }

    cands.sort_by(|&a, &b| {
        let ba = elements[a].bounds;
        let bb = elements[b].bounds;
        ba.x.total_cmp(&bb.x).then_with(|| ba.y.total_cmp(&bb.y))
    });

    // Pre-extract glyphs for chrome candidates so each crop is analyzed at most once.
    let glyphs: Vec<Option<ExtractedGlyph>> = cands
        .iter()
        .map(|&idx| extract_glyph(frame, elements[idx].bounds))
        .collect();

    let mut best_trio: Option<(usize, usize, usize, f32)> = None;

    for a in 0..cands.len() {
        let ia = cands[a];
        let ba = elements[ia].bounds;
        let cya = ba.y + ba.height * 0.5;
        let s_min = score_glyph_or_label(glyphs[a].as_ref(), &elements[ia], CommonIcon::Minimize);
        if s_min < 0.30 {
            continue;
        }
        for b in (a + 1)..cands.len() {
            let ib = cands[b];
            let bb = elements[ib].bounds;
            let cyb = bb.y + bb.height * 0.5;
            if fabsf(cya - cyb) > 10.0 {
                continue;
            }
            let gap_ab = bb.x - ba.right();
            let max_w_ab = ba.width.max(bb.width);
            if gap_ab < -4.0 || gap_ab > max_w_ab * 1.6 {
                continue;
            }
            let s_max =
                score_glyph_or_label(glyphs[b].as_ref(), &elements[ib], CommonIcon::Maximize);
            if s_max < 0.30 {
                continue;
            }
            for c in (b + 1)..cands.len() {
                let ic = cands[c];
                let bc = elements[ic].bounds;
                let cyc = bc.y + bc.height * 0.5;
                if fabsf(cyb - cyc) > 10.0 || fabsf(cya - cyc) > 12.0 {
                    continue;
                }
                let gap_bc = bc.x - bb.right();
                let max_w_bc = bb.width.max(bc.width);
                if gap_bc < -4.0 || gap_bc > max_w_bc * 1.6 {
                    continue;
                }
                let min_h = ba.height.min(bb.height).min(bc.height).max(1.0);
                let max_h = ba.height.max(bb.height).max(bc.height);
                if max_h > min_h * 1.85 {
                    continue;
                }
                let s_close =
                    score_glyph_or_label(glyphs[c].as_ref(), &elements[ic], CommonIcon::Close);
                if s_close < 0.30 {
                    continue;
                }

                let strong_count = usize::from(s_min >= 0.48)
                    + usize::from(s_max >= 0.48)
                    + usize::from(s_close >= 0.48);
                let avg = (s_min + s_max + s_close) / 3.0;
                if strong_count >= 2
                    && avg >= 0.45
                    && best_trio.is_none_or(|(_, _, _, best_avg)| avg > best_avg)
                {
                    best_trio = Some((ia, ib, ic, avg));
                }
            }
        }
    }

    if let Some((ia, ib, ic, avg)) = best_trio {
        let boosted = (0.88 + (avg - 0.45).max(0.0) * 0.15).clamp(0.88, 0.95);
        assign_icon_prior(&mut elements[ia], CommonIcon::Minimize, boosted);
        assign_icon_prior(&mut elements[ib], CommonIcon::Maximize, boosted);
        assign_icon_prior(&mut elements[ic], CommonIcon::Close, boosted);
    }
}

fn apply_nav_cluster_prior(elements: &mut [UiElement], frame: RawFrameView<'_>) {
    let mut cands: Vec<usize> = elements
        .iter()
        .enumerate()
        .filter(|(_, el)| {
            is_icon_label_mutable(el)
                && !is_in_excluded_system_bar(el.bounds, frame)
                && el.bounds.width >= 10.0
                && el.bounds.width <= 72.0
                && el.bounds.height >= 10.0
                && el.bounds.height <= 72.0
        })
        .map(|(idx, _)| idx)
        .collect();

    if cands.len() < 2 {
        return;
    }

    cands.sort_by(|&a, &b| {
        let ba = elements[a].bounds;
        let bb = elements[b].bounds;
        ba.x.total_cmp(&bb.x).then_with(|| ba.y.total_cmp(&bb.y))
    });

    let glyphs: Vec<Option<ExtractedGlyph>> = cands
        .iter()
        .map(|&idx| extract_glyph(frame, elements[idx].bounds))
        .collect();

    let mut updates: Vec<(usize, CommonIcon, f32)> = Vec::new();

    for a in 0..cands.len() {
        let ia = cands[a];
        let ba = elements[ia].bounds;
        let cya = ba.y + ba.height * 0.5;
        let s_back = score_glyph_or_label(glyphs[a].as_ref(), &elements[ia], CommonIcon::Back);
        let s_a_fwd = score_glyph_or_label(glyphs[a].as_ref(), &elements[ia], CommonIcon::Forward);
        if s_back < 0.52 || s_back <= s_a_fwd {
            continue;
        }

        for b in (a + 1)..cands.len() {
            let ib = cands[b];
            let bb = elements[ib].bounds;
            let cyb = bb.y + bb.height * 0.5;
            if fabsf(cya - cyb) > 12.0 {
                continue;
            }
            let gap_ab = bb.x - ba.right();
            let max_w = ba.width.max(bb.width);
            if gap_ab < -4.0 || gap_ab > max_w * 1.6 {
                continue;
            }
            let s_fwd =
                score_glyph_or_label(glyphs[b].as_ref(), &elements[ib], CommonIcon::Forward);
            let s_b_back =
                score_glyph_or_label(glyphs[b].as_ref(), &elements[ib], CommonIcon::Back);
            if s_fwd < 0.52 || s_fwd <= s_b_back {
                continue;
            }

            let boosted =
                (0.86 + ((s_back + s_fwd) * 0.5 - 0.52).max(0.0) * 0.15).clamp(0.86, 0.93);
            updates.push((ia, CommonIcon::Back, boosted));
            updates.push((ib, CommonIcon::Forward, boosted));

            // Look for adjacent Up or Refresh to the right of Forward.
            let mut prev_right = bb.right();
            let mut prev_w = bb.width;
            for c in (b + 1)..cands.len() {
                let ic = cands[c];
                let bc = elements[ic].bounds;
                let cyc = bc.y + bc.height * 0.5;
                if fabsf(cyb - cyc) > 12.0 {
                    continue;
                }
                let gap = bc.x - prev_right;
                if gap < -4.0 || gap > prev_w.max(bc.width) * 1.8 {
                    continue;
                }
                let s_up = score_glyph_or_label(glyphs[c].as_ref(), &elements[ic], CommonIcon::Up);
                let s_ref =
                    score_glyph_or_label(glyphs[c].as_ref(), &elements[ic], CommonIcon::Refresh);
                if s_up >= 0.52 && s_up >= s_ref {
                    updates.push((ic, CommonIcon::Up, boosted));
                    prev_right = bc.right();
                    prev_w = bc.width;
                } else if s_ref >= 0.52 {
                    updates.push((ic, CommonIcon::Refresh, boosted));
                    break;
                }
            }
            break;
        }
    }

    for (idx, icon, conf) in updates {
        assign_icon_prior(&mut elements[idx], icon, conf);
    }
}

fn apply_search_textbox_prior(elements: &mut [UiElement], frame: RawFrameView<'_>) {
    let textboxes: Vec<BoundingBox> = elements
        .iter()
        .filter(|el| {
            el.role == ElementRole::TextBox
                && el.bounds.width >= 120.0
                && el.bounds.width >= el.bounds.height * 2.4
        })
        .map(|el| el.bounds)
        .collect();

    if textboxes.is_empty() {
        return;
    }

    let mut updates: Vec<(usize, f32)> = Vec::new();
    for (idx, el) in elements.iter().enumerate() {
        if !is_icon_label_mutable(el)
            || is_in_excluded_system_bar(el.bounds, frame)
            || el.bounds.width < 10.0
            || el.bounds.width > 64.0
            || el.bounds.height < 10.0
            || el.bounds.height > 64.0
        {
            continue;
        }
        let cx = el.bounds.x + el.bounds.width * 0.5;
        let cy = el.bounds.y + el.bounds.height * 0.5;
        let near_tb = textboxes.iter().any(|tb| {
            let tb_cy = tb.y + tb.height * 0.5;
            let inside = cx >= tb.x - 4.0
                && cx <= tb.right() + 4.0
                && cy >= tb.y - 4.0
                && cy <= tb.bottom() + 4.0;
            let beside = fabsf(cy - tb_cy) <= tb.height * 0.70
                && (fabsf(el.bounds.right() - tb.x) <= tb.height * 1.6
                    || fabsf(el.bounds.x - tb.right()) <= tb.height * 1.6);
            inside || beside
        });
        if !near_tb {
            continue;
        }

        if let Some(glyph) = extract_glyph(frame, el.bounds) {
            let s_search = score_single_icon(&glyph, CommonIcon::Search);
            if s_search >= 0.46 {
                let conf = (0.84 + (s_search - 0.46) * 0.25).clamp(0.84, 0.93);
                updates.push((idx, conf));
            }
        }
    }

    for (idx, conf) in updates {
        assign_icon_prior(&mut elements[idx], CommonIcon::Search, conf);
    }
}

fn apply_home_menu_prior(elements: &mut [UiElement], frame: RawFrameView<'_>) {
    let max_icon_dim = ((frame.width.max(frame.height) as f32) * 0.12).clamp(120.0, 320.0);
    let cands: Vec<usize> = elements
        .iter()
        .enumerate()
        .filter(|(_, el)| {
            is_icon_label_mutable(el)
                && !is_in_excluded_system_bar(el.bounds, frame)
                && el.bounds.width >= 12.0
                && el.bounds.width <= max_icon_dim
                && el.bounds.height >= 12.0
                && el.bounds.height <= max_icon_dim
        })
        .map(|(idx, _)| idx)
        .collect();

    if cands.len() < 2 {
        return;
    }

    let glyphs: Vec<Option<ExtractedGlyph>> = cands
        .iter()
        .map(|&idx| extract_glyph(frame, elements[idx].bounds))
        .collect();

    let mut updates: Vec<(usize, CommonIcon, f32)> = Vec::new();
    let frame_h = frame.height.max(1) as f32;

    for a in 0..cands.len() {
        let ia = cands[a];
        let ba = elements[ia].bounds;
        let cxa = ba.x + ba.width * 0.5;
        let cya = ba.y + ba.height * 0.5;
        let a_home = score_glyph_or_label(glyphs[a].as_ref(), &elements[ia], CommonIcon::Home);
        let a_menu = score_glyph_or_label(glyphs[a].as_ref(), &elements[ia], CommonIcon::Menu);
        if a_home < 0.52 && a_menu < 0.52 {
            continue;
        }

        for b in (a + 1)..cands.len() {
            let ib = cands[b];
            let bb = elements[ib].bounds;
            let cxb = bb.x + bb.width * 0.5;
            let cyb = bb.y + bb.height * 0.5;

            let same_row = fabsf(cya - cyb) <= 18.0;
            let same_col = fabsf(cxa - cxb) <= 18.0;
            let in_nav_band = (cya <= frame_h * 0.18 && cyb <= frame_h * 0.18)
                || (cya >= frame_h * 0.82 && cyb >= frame_h * 0.82);
            if !same_row && !same_col {
                continue;
            }
            let max_dim = ba.width.max(bb.width).max(ba.height).max(bb.height);
            let dist = fabsf(cxa - cxb) + fabsf(cya - cyb);
            if !in_nav_band && dist > max_dim * 6.0 {
                continue;
            }

            let b_home = score_glyph_or_label(glyphs[b].as_ref(), &elements[ib], CommonIcon::Home);
            let b_menu = score_glyph_or_label(glyphs[b].as_ref(), &elements[ib], CommonIcon::Menu);

            if a_home >= 0.52 && b_menu >= 0.52 && a_home >= a_menu && b_menu >= b_home {
                let conf = (0.84 + ((a_home + b_menu) * 0.5 - 0.52) * 0.20).clamp(0.84, 0.93);
                updates.push((ia, CommonIcon::Home, conf));
                updates.push((ib, CommonIcon::Menu, conf));
            } else if a_menu >= 0.52 && b_home >= 0.52 && a_menu >= a_home && b_home >= b_menu {
                let conf = (0.84 + ((a_menu + b_home) * 0.5 - 0.52) * 0.20).clamp(0.84, 0.93);
                updates.push((ia, CommonIcon::Menu, conf));
                updates.push((ib, CommonIcon::Home, conf));
            }
        }
    }

    for (idx, icon, conf) in updates {
        assign_icon_prior(&mut elements[idx], icon, conf);
    }
}

fn assign_icon_prior(el: &mut UiElement, icon: CommonIcon, conf: f32) {
    el.label = Some(icon.label().to_string());
    el.confidence = el.confidence.max(conf);
}

fn score_glyph_or_label(glyph: Option<&ExtractedGlyph>, el: &UiElement, target: CommonIcon) -> f32 {
    let mut score = glyph.map_or(0.0, |g| score_single_icon(g, target));
    if el
        .label
        .as_deref()
        .is_some_and(|l| l.eq_ignore_ascii_case(target.label()))
    {
        score = score.max(0.75);
    }
    score
}

fn extract_glyph(frame: RawFrameView<'_>, bounds: BoundingBox) -> Option<ExtractedGlyph> {
    let clamped = bounds.clamp_to_frame(frame.width, frame.height)?;
    let max_glyph_dim = ((frame.width.max(frame.height) as f32) * 0.14).clamp(160.0, 340.0);
    if clamped.width < 8.0
        || clamped.height < 8.0
        || clamped.width > max_glyph_dim
        || clamped.height > max_glyph_dim
    {
        return None;
    }

    let x0 = clamped.x as usize;
    let y0 = clamped.y as usize;
    let cw = (clamped.width as usize).max(1);
    let ch = (clamped.height as usize).max(1);
    let x1 = (x0 + cw).min(frame.width as usize);
    let y1 = (y0 + ch).min(frame.height as usize);
    if x1 <= x0 + 4 || y1 <= y0 + 4 {
        return None;
    }
    let w = x1 - x0;
    let h = y1 - y0;

    // 1. Sample outer border pixels to estimate background color & luma (works in dark & light mode).
    let mut bg_r = 0.0_f32;
    let mut bg_g = 0.0_f32;
    let mut bg_b = 0.0_f32;
    let mut bg_count = 0.0_f32;
    let mut add_bg = |px: usize, py: usize| {
        let off = (py * frame.width as usize + px) * 4;
        if off + 2 < frame.rgba.len() {
            bg_r += frame.rgba[off] as f32;
            bg_g += frame.rgba[off + 1] as f32;
            bg_b += frame.rgba[off + 2] as f32;
            bg_count += 1.0;
        }
    };
    for x in x0..x1 {
        add_bg(x, y0);
        add_bg(x, y1 - 1);
    }
    for y in (y0 + 1)..(y1 - 1) {
        add_bg(x0, y);
        add_bg(x1 - 1, y);
    }
    if bg_count <= 0.0 {
        return None;
    }
    bg_r /= bg_count;
    bg_g /= bg_count;
    bg_b /= bg_count;
    let bg_luma = 0.299 * bg_r + 0.587 * bg_g + 0.114 * bg_b;

    // 2. Hue buckets, from each grid cell's center pixel, to reject colorful app logos.
    let mut hue_counts = [0u16; 6];
    for gy in 0..WORK_DIM {
        let py = (y0 + (gy * h + h / 2) / WORK_DIM).min(y1 - 1);
        for gx in 0..WORK_DIM {
            let px = (x0 + (gx * w + w / 2) / WORK_DIM).min(x1 - 1);
            let off = (py * frame.width as usize + px) * 4;
            if off + 2 >= frame.rgba.len() {
                continue;
            }
            let (r, g, b) = (
                frame.rgba[off] as f32,
                frame.rgba[off + 1] as f32,
                frame.rgba[off + 2] as f32,
            );
            let max_c = r.max(g).max(b);
            let min_c = r.min(g).min(b);
            let delta = max_c - min_c;
            if max_c >= 50.0 && delta / max_c >= 0.35 {
                let hue = if fabsf(max_c - r) < 1e-3 {
                    let mut h_deg = 60.0 * ((g - b) / delta);
                    if h_deg < 0.0 {
                        h_deg += 360.0;
                    }
                    h_deg
                } else if fabsf(max_c - g) < 1e-3 {
                    60.0 * ((b - r) / delta + 2.0)
                } else {
                    60.0 * ((r - g) / delta + 4.0)
                };
                let shifted = if hue + 30.0 >= 360.0 {
                    hue + 30.0 - 360.0
                } else {
                    hue + 30.0
                };
                hue_counts[((shifted / 60.0) as usize).min(5)] += 1;
            }
        }
    }
    // A hue counts only if it covers a real area of the crop. ClearType draws text and thin
    // glyphs with red and blue edge pixels, which made gray "─ ▢ ✕" look like a rainbow logo.
    let min_hue_cells = (((WORK_DIM * WORK_DIM) as f32) * 0.03) as u16;
    let sat_bucket_count = hue_counts
        .iter()
        .filter(|&&n| n >= min_hue_cells.max(3))
        .count();
    if sat_bucket_count >= 3 {
        return None;
    }

    // 3. Contrast grid. Each cell takes the strongest pixel in its block, not one sample point:
    // with point sampling, 1-2 px strokes (outline icons, the window glyphs) fall between
    // samples and the glyph comes out broken or empty. A pixel's contrast is its distance to
    // the nearest of the given background colors.
    let fw = frame.width as usize;
    let contrast_grid = |bgs: &[[f32; 4]]| -> ([f32; WORK_DIM * WORK_DIM], f32) {
        let mut grid = [0.0_f32; WORK_DIM * WORK_DIM];
        let mut max_c = 0.0_f32;
        for gy in 0..WORK_DIM {
            let by0 = y0 + gy * h / WORK_DIM;
            let by1 = (y0 + (gy + 1) * h / WORK_DIM).max(by0 + 1).min(y1);
            for gx in 0..WORK_DIM {
                let bx0 = x0 + gx * w / WORK_DIM;
                let bx1 = (x0 + (gx + 1) * w / WORK_DIM).max(bx0 + 1).min(x1);
                let mut c = 0.0_f32;
                for qy in by0..by1 {
                    for qx in bx0..bx1 {
                        let o = (qy * fw + qx) * 4;
                        if o + 2 >= frame.rgba.len() {
                            continue;
                        }
                        let (r, g, b) = (
                            frame.rgba[o] as f32,
                            frame.rgba[o + 1] as f32,
                            frame.rgba[o + 2] as f32,
                        );
                        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
                        let mut near = f32::MAX;
                        for bg in bgs {
                            let luma_diff = fabsf(luma - bg[3]);
                            let rgb_diff =
                                (fabsf(r - bg[0]) + fabsf(g - bg[1]) + fabsf(b - bg[2])) / 3.0;
                            near = near.min(luma_diff.max(rgb_diff));
                        }
                        c = c.max(near);
                    }
                }
                grid[gy * WORK_DIM + gx] = c;
                max_c = max_c.max(c);
            }
        }
        (grid, max_c)
    };
    let ink_share = |grid: &[f32; WORK_DIM * WORK_DIM], max_c: f32| {
        let t = (max_c * 0.36).max(16.0);
        grid.iter().filter(|&&c| c >= t).count() as f32 / (WORK_DIM * WORK_DIM) as f32
    };
    let ring = [bg_r, bg_g, bg_b, bg_luma];
    let (mut contrasts, mut max_contrast) = contrast_grid(&[ring]);

    // A glyph on a filled button (a colored FAB, a calculator key) makes the whole fill count
    // as ink against the page around it. Then also measure against the button's own fill, the
    // most common color in the middle of the crop, so only the glyph stands out.
    if ink_share(&contrasts, max_contrast) > 0.55 {
        let mut freq: alloc::collections::BTreeMap<u16, (u32, f32, f32, f32)> =
            alloc::collections::BTreeMap::new();
        for qy in (y0 + h / 5)..(y1 - h / 5) {
            for qx in (x0 + w / 5)..(x1 - w / 5) {
                let o = (qy * fw + qx) * 4;
                if o + 2 >= frame.rgba.len() {
                    continue;
                }
                let (r, g, b) = (frame.rgba[o], frame.rgba[o + 1], frame.rgba[o + 2]);
                let key = ((r as u16 >> 4) << 8) | ((g as u16 >> 4) << 4) | (b as u16 >> 4);
                let e = freq.entry(key).or_insert((0, 0.0, 0.0, 0.0));
                e.0 += 1;
                e.1 += r as f32;
                e.2 += g as f32;
                e.3 += b as f32;
            }
        }
        if let Some(&(n, r, g, b)) = freq.values().max_by_key(|e| e.0) {
            let n = n.max(1) as f32;
            let (r, g, b) = (r / n, g / n, b / n);
            let fill = [r, g, b, 0.299 * r + 0.587 * g + 0.114 * b];
            let (g2, m2) = contrast_grid(&[ring, fill]);
            if m2 >= 22.0 {
                contrasts = g2;
                max_contrast = m2;
            }
        }
    }

    if max_contrast < 22.0 {
        return None;
    }

    let thresh = (max_contrast * 0.36).max(16.0);
    let mut mask = [false; WORK_DIM * WORK_DIM];
    let mut ink_count = 0usize;
    let mut min_gx = WORK_DIM;
    let mut max_gx = 0usize;
    let mut min_gy = WORK_DIM;
    let mut max_gy = 0usize;

    for gy in 0..WORK_DIM {
        for gx in 0..WORK_DIM {
            if contrasts[gy * WORK_DIM + gx] >= thresh {
                mask[gy * WORK_DIM + gx] = true;
                ink_count += 1;
                min_gx = min_gx.min(gx);
                max_gx = max_gx.max(gx);
                min_gy = min_gy.min(gy);
                max_gy = max_gy.max(gy);
            }
        }
    }

    if ink_count == 0 || min_gx > max_gx || min_gy > max_gy {
        return None;
    }

    let ink_w_cells = (max_gx - min_gx + 1) as f32;
    let ink_h_cells = (max_gy - min_gy + 1) as f32;
    let ink_px_w = ink_w_cells * (w as f32 / WORK_DIM as f32);
    let ink_px_h = ink_h_cells * (h as f32 / WORK_DIM as f32);
    let ink_aspect = ink_px_w / ink_px_h.max(1.0);

    let ink_density = ink_count as f32 / (WORK_DIM * WORK_DIM) as f32;
    let min_ink_density = if ink_aspect >= 2.5 { 0.010 } else { 0.025 };
    if !(min_ink_density..=0.72).contains(&ink_density) {
        return None;
    }

    let fill_ratio = ink_count as f32 / (ink_w_cells * ink_h_cells).max(1.0);

    // 3. Structural features on the tight ink bounding box.
    let mut center_hits = 0.0_f32;
    let mut center_total = 0.0_f32;
    let mut border_hits = 0.0_f32;
    let mut border_total = 0.0_f32;
    let mut diag_hits = 0.0_f32;
    let mut cross_hits = 0.0_f32;
    let mut left_hits = 0.0_f32;
    let mut right_hits = 0.0_f32;
    let mut top_hits = 0.0_f32;
    let mut bottom_hits = 0.0_f32;

    let mut row_counts = [0u16; WORK_DIM];
    let mut col_counts = [0u16; WORK_DIM];
    let mut max_row_c = 0u16;
    let mut max_col_c = 0u16;

    let mut top_min_x = WORK_DIM;
    let mut top_max_x = 0usize;
    let mut bot_min_x = WORK_DIM;
    let mut bot_max_x = 0usize;

    for gy in min_gy..=max_gy {
        let ny = if max_gy == min_gy {
            0.5
        } else {
            (gy - min_gy) as f32 / (max_gy - min_gy) as f32
        };
        for gx in min_gx..=max_gx {
            let nx = if max_gx == min_gx {
                0.5
            } else {
                (gx - min_gx) as f32 / (max_gx - min_gx) as f32
            };
            let on = mask[gy * WORK_DIM + gx];
            let is_center = (0.28..=0.72).contains(&nx) && (0.28..=0.72).contains(&ny);
            let is_border = nx <= 0.18 || nx >= 0.82 || ny <= 0.18 || ny >= 0.82;
            if is_center {
                center_total += 1.0;
                if on {
                    center_hits += 1.0;
                }
            }
            if is_border {
                border_total += 1.0;
                if on {
                    border_hits += 1.0;
                }
            }
            if on {
                if ny <= 0.25 {
                    top_min_x = top_min_x.min(gx);
                    top_max_x = top_max_x.max(gx);
                }
                if ny >= 0.50 {
                    bot_min_x = bot_min_x.min(gx);
                    bot_max_x = bot_max_x.max(gx);
                }
                row_counts[gy] += 1;
                col_counts[gx] += 1;
                max_row_c = max_row_c.max(row_counts[gy]);
                max_col_c = max_col_c.max(col_counts[gx]);
                if fabsf(nx - ny) <= 0.22 || fabsf(nx + ny - 1.0) <= 0.22 {
                    diag_hits += 1.0;
                }
                if fabsf(nx - 0.5) <= 0.18 || fabsf(ny - 0.5) <= 0.18 {
                    cross_hits += 1.0;
                }
                if nx < 0.5 {
                    left_hits += 1.0;
                } else {
                    right_hits += 1.0;
                }
                if ny < 0.5 {
                    top_hits += 1.0;
                } else {
                    bottom_hits += 1.0;
                }
            }
        }
    }

    let ink_f = (ink_count as f32).max(1.0);
    let center_ink = if center_total > 0.0 {
        center_hits / center_total
    } else {
        0.0
    };
    let border_ink = if border_total > 0.0 {
        border_hits / border_total
    } else {
        0.0
    };
    let diag_score = diag_hits / ink_f;
    let cross_score = cross_hits / ink_f;
    let left_mass = left_hits / ink_f;
    let right_mass = right_hits / ink_f;
    let top_mass = top_hits / ink_f;
    let bottom_mass = bottom_hits / ink_f;

    let horiz_bands = count_projection_bands(&row_counts[min_gy..=max_gy], max_row_c);
    let vert_bands = count_projection_bands(&col_counts[min_gx..=max_gx], max_col_c);

    // 4. Aspect-preserving rasterization into 16x16 canonical grid.
    let mut bits = [0u16; GLYPH_DIM];
    let max_span = ink_px_w.max(ink_px_h).max(1.0);
    let target_w = (ink_px_w / max_span * (GLYPH_DIM as f32)).clamp(1.0, GLYPH_DIM as f32);
    let target_h = (ink_px_h / max_span * (GLYPH_DIM as f32)).clamp(1.0, GLYPH_DIM as f32);
    let off_x = ((GLYPH_DIM as f32 - target_w) * 0.5).max(0.0);
    let off_y = ((GLYPH_DIM as f32 - target_h) * 0.5).max(0.0);

    for gy in min_gy..=max_gy {
        for gx in min_gx..=max_gx {
            if !mask[gy * WORK_DIM + gx] {
                continue;
            }
            let u = ((gx - min_gx) as f32 + 0.5) / ink_w_cells;
            let v = ((gy - min_gy) as f32 + 0.5) / ink_h_cells;
            let tx = ((off_x + u * target_w) as usize).min(GLYPH_DIM - 1);
            let ty = ((off_y + v * target_h) as usize).min(GLYPH_DIM - 1);
            bits[ty] |= 1u16 << (15 - tx);
        }
    }

    let top_span = if top_min_x <= top_max_x {
        (top_max_x - top_min_x + 1) as f32
    } else {
        0.0
    };
    let bot_span = if bot_min_x <= bot_max_x {
        (bot_max_x - bot_min_x + 1) as f32
    } else {
        1.0
    };
    let top_width_ratio = top_span / bot_span.max(1.0);

    let soft = build_soft_chamfer(&bits);

    Some(ExtractedGlyph {
        bits,
        soft,
        ink_aspect,
        fill_ratio,
        center_ink,
        border_ink,
        diag_score,
        cross_score,
        top_width_ratio,
        horiz_bands,
        vert_bands,
        left_mass,
        right_mass,
        top_mass,
        bottom_mass,
    })
}

fn count_projection_bands(proj: &[u16], max_val: u16) -> u8 {
    if max_val == 0 {
        return 0;
    }
    let thresh = ((max_val as f32) * 0.22).max(1.0) as u16;
    let mut bands = 0u8;
    let mut in_band = false;
    for &v in proj {
        if v >= thresh {
            if !in_band {
                bands = bands.saturating_add(1);
                in_band = true;
            }
        } else {
            in_band = false;
        }
    }
    bands
}

fn build_soft_chamfer(bits: &[u16; GLYPH_DIM]) -> [f32; GLYPH_DIM * GLYPH_DIM] {
    let mut soft = [0.0_f32; GLYPH_DIM * GLYPH_DIM];
    for (y, &row) in bits.iter().enumerate() {
        for x in 0..GLYPH_DIM {
            if (row >> (15 - x)) & 1 == 1 {
                soft[y * GLYPH_DIM + x] = 1.0;
                // 4-connected neighbors = 0.55, diagonal neighbors = 0.25.
                for dy in -1_i32..=1 {
                    for dx in -1_i32..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = x as i32 + dx;
                        let ny = y as i32 + dy;
                        if (0..GLYPH_DIM as i32).contains(&nx)
                            && (0..GLYPH_DIM as i32).contains(&ny)
                        {
                            let val = if dx == 0 || dy == 0 { 0.55 } else { 0.25 };
                            let idx = ny as usize * GLYPH_DIM + nx as usize;
                            if val > soft[idx] {
                                soft[idx] = val;
                            }
                        }
                    }
                }
            }
        }
    }
    soft
}

fn chamfer_f1(glyph: &ExtractedGlyph, proto_bits: &[u16; GLYPH_DIM]) -> f32 {
    let proto_soft = build_soft_chamfer(proto_bits);
    let mut g_count = 0.0_f32;
    let mut p_count = 0.0_f32;
    let mut g_hit = 0.0_f32;
    let mut p_hit = 0.0_f32;

    for (y, (&g_row, &p_row)) in glyph.bits.iter().zip(proto_bits.iter()).enumerate() {
        for x in 0..GLYPH_DIM {
            let idx = y * GLYPH_DIM + x;
            let shift = 15 - x;
            if (g_row >> shift) & 1 == 1 {
                g_count += 1.0;
                g_hit += proto_soft[idx];
            }
            if (p_row >> shift) & 1 == 1 {
                p_count += 1.0;
                p_hit += glyph.soft[idx];
            }
        }
    }

    if g_count <= 0.0 || p_count <= 0.0 {
        return 0.0;
    }
    let precision = g_hit / g_count;
    let recall = p_hit / p_count;
    if precision + recall <= 1e-6 {
        0.0
    } else {
        2.0 * precision * recall / (precision + recall)
    }
}

fn structural_adjustment(glyph: &ExtractedGlyph, icon: CommonIcon) -> f32 {
    match icon {
        CommonIcon::Minimize => {
            if glyph.ink_aspect >= 2.6 && glyph.horiz_bands == 1 && glyph.vert_bands == 1 {
                0.14
            } else if glyph.ink_aspect < 2.0 || glyph.horiz_bands > 1 {
                -0.45
            } else {
                0.0
            }
        }
        CommonIcon::Maximize => {
            if (0.65..=1.55).contains(&glyph.ink_aspect)
                && glyph.border_ink >= 0.35
                && glyph.center_ink <= 0.32
            {
                0.10
            } else if glyph.center_ink > 0.45 || glyph.ink_aspect > 1.8 || glyph.ink_aspect < 0.55 {
                -0.35
            } else {
                0.0
            }
        }
        CommonIcon::Close => {
            if (0.65..=1.55).contains(&glyph.ink_aspect)
                && glyph.diag_score >= 0.48
                && glyph.center_ink >= 0.10
            {
                0.10
            } else if glyph.diag_score < 0.32 {
                -0.30
            } else {
                0.0
            }
        }
        CommonIcon::Menu => {
            if glyph.horiz_bands >= 3 && (0.65..=2.2).contains(&glyph.ink_aspect) {
                0.14
            } else if glyph.horiz_bands < 2 {
                -0.35
            } else {
                0.0
            }
        }
        CommonIcon::More => {
            let horiz_dots = glyph.ink_aspect >= 1.8 && glyph.vert_bands >= 3;
            let vert_dots = glyph.ink_aspect <= 0.60 && glyph.horiz_bands >= 3;
            if horiz_dots || vert_dots {
                0.14
            } else if glyph.vert_bands < 2 && glyph.horiz_bands < 2 {
                -0.35
            } else {
                0.0
            }
        }
        CommonIcon::Add => {
            if (0.65..=1.55).contains(&glyph.ink_aspect)
                && glyph.cross_score >= 0.55
                && glyph.center_ink >= 0.15
            {
                0.10
            } else if glyph.cross_score < 0.35 {
                -0.30
            } else {
                0.0
            }
        }
        CommonIcon::Back => {
            if glyph.left_mass > glyph.right_mass + 0.06 {
                0.06
            } else if glyph.right_mass > glyph.left_mass + 0.05 {
                -0.25
            } else {
                0.0
            }
        }
        CommonIcon::Forward => {
            if glyph.right_mass > glyph.left_mass + 0.06 {
                0.06
            } else if glyph.left_mass > glyph.right_mass + 0.05 {
                -0.25
            } else {
                0.0
            }
        }
        CommonIcon::Up => {
            if glyph.top_mass > glyph.bottom_mass + 0.03 {
                0.05
            } else if glyph.bottom_mass > glyph.top_mass + 0.12 {
                -0.25
            } else {
                0.0
            }
        }
        CommonIcon::ChevronLeft => {
            if glyph.ink_aspect <= 0.95 && glyph.left_mass >= glyph.right_mass - 0.05 {
                0.05
            } else if glyph.ink_aspect > 1.35 {
                -0.20
            } else {
                0.0
            }
        }
        CommonIcon::ChevronRight => {
            if glyph.ink_aspect <= 0.95 && glyph.right_mass >= glyph.left_mass - 0.05 {
                0.05
            } else if glyph.ink_aspect > 1.35 {
                -0.20
            } else {
                0.0
            }
        }
        CommonIcon::ChevronUp
            if glyph.ink_aspect >= 1.15 && glyph.top_mass <= glyph.bottom_mass + 0.25 =>
        {
            0.04
        }
        CommonIcon::ChevronDown
            if glyph.ink_aspect >= 1.15 && glyph.bottom_mass <= glyph.top_mass + 0.25 =>
        {
            0.04
        }
        CommonIcon::Home => {
            if (0.65..=1.45).contains(&glyph.ink_aspect)
                && glyph.top_width_ratio <= 0.72
                && glyph.bottom_mass >= glyph.top_mass
            {
                0.06
            } else if glyph.top_width_ratio > 0.78 || glyph.bottom_mass < glyph.top_mass {
                -0.35
            } else {
                0.0
            }
        }
        CommonIcon::Settings => {
            let radial_sym = fabsf(glyph.left_mass - glyph.right_mass) <= 0.10
                && fabsf(glyph.top_mass - glyph.bottom_mass) <= 0.10;
            if (0.75..=1.35).contains(&glyph.ink_aspect)
                && radial_sym
                && glyph.border_ink < CHECKBOX_MIN_BORDER_INK
                && (0.08..=0.48).contains(&glyph.center_ink)
            {
                0.06
            } else if !radial_sym || glyph.border_ink >= 0.65 || glyph.center_ink < 0.08 {
                -0.35
            } else {
                0.0
            }
        }
        CommonIcon::Search
            if (0.65..=1.45).contains(&glyph.ink_aspect)
                && glyph.top_mass >= glyph.bottom_mass
                && glyph.fill_ratio <= 0.55 =>
        {
            0.06
        }
        _ => 0.0,
    }
}

fn score_single_icon(glyph: &ExtractedGlyph, icon: CommonIcon) -> f32 {
    let mut best_f1 = 0.0_f32;
    for proto in PROTOTYPES {
        if proto.icon == icon {
            let f1 = chamfer_f1(glyph, &proto.rows);
            if f1 > best_f1 {
                best_f1 = f1;
            }
        }
    }
    (best_f1 + structural_adjustment(glyph, icon)).clamp(0.0, 1.0)
}

/// Every common icon's score for a crop, best first (`None` if no glyph could be extracted).
/// For diagnostics and tuning; `classify_icon_crop` is the decision.
pub fn icon_scores(
    frame: RawFrameView<'_>,
    bounds: BoundingBox,
) -> Option<Vec<(&'static str, f32)>> {
    let glyph = extract_glyph(frame, bounds)?;
    let mut out: Vec<(&'static str, f32)> = ALL_ICONS
        .iter()
        .map(|&icon| (icon.label(), score_single_icon(&glyph, icon)))
        .collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    Some(out)
}

fn score_all_icons(glyph: &ExtractedGlyph) -> (CommonIcon, f32, f32) {
    let mut best_icon = CommonIcon::Close;
    let mut best_score = 0.0_f32;
    let mut second_score = 0.0_f32;

    for &icon in &ALL_ICONS {
        let score = score_single_icon(glyph, icon);
        if score > best_score {
            second_score = best_score;
            best_score = score;
            best_icon = icon;
        } else if score > second_score {
            second_score = score;
        }
    }

    (best_icon, best_score, second_score)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{RawFrame, TierLevel};

    fn render_proto_to_frame(
        icon: CommonIcon,
        variant: usize,
        bg: [u8; 4],
        fg: [u8; 4],
        scale: usize,
        pad: usize,
    ) -> (RawFrame, BoundingBox) {
        let proto = PROTOTYPES
            .iter()
            .filter(|p| p.icon == icon)
            .nth(variant)
            .expect("prototype exists");
        let w = GLYPH_DIM * scale + pad * 2;
        let h = GLYPH_DIM * scale + pad * 2;
        let mut frame = RawFrame::solid(w as u32, h as u32, bg, 100);
        for (y, &row) in proto.rows.iter().enumerate() {
            for x in 0..GLYPH_DIM {
                if (row >> (15 - x)) & 1 == 1 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = pad + x * scale + sx;
                            let py = pad + y * scale + sy;
                            let off = (py * w + px) * 4;
                            frame.rgba[off..off + 4].copy_from_slice(&fg);
                        }
                    }
                }
            }
        }
        let bounds = BoundingBox::new(0.0, 0.0, w as f32, h as f32).unwrap();
        (frame, bounds)
    }

    fn blit_proto(
        frame: &mut RawFrame,
        icon: CommonIcon,
        ox: usize,
        oy: usize,
        scale: usize,
        fg: [u8; 4],
    ) -> BoundingBox {
        let proto = PROTOTYPES.iter().find(|p| p.icon == icon).unwrap();
        let pad = 4usize;
        for (y, &row) in proto.rows.iter().enumerate() {
            for x in 0..GLYPH_DIM {
                if (row >> (15 - x)) & 1 == 1 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = ox + pad + x * scale + sx;
                            let py = oy + pad + y * scale + sy;
                            if px < frame.width as usize && py < frame.height as usize {
                                let off = (py * frame.width as usize + px) * 4;
                                frame.rgba[off..off + 4].copy_from_slice(&fg);
                            }
                        }
                    }
                }
            }
        }
        let size = (GLYPH_DIM * scale + pad * 2) as f32;
        BoundingBox::new(ox as f32, oy as f32, size, size).unwrap()
    }

    #[test]
    fn classifies_common_icons_in_both_dark_and_light_mode() {
        let targets = [
            CommonIcon::Back,
            CommonIcon::Forward,
            CommonIcon::Minimize,
            CommonIcon::Maximize,
            CommonIcon::Close,
            CommonIcon::Menu,
            CommonIcon::Home,
            CommonIcon::Search,
            CommonIcon::Add,
        ];

        let themes = [
            ("dark", [24, 24, 28, 255], [235, 238, 245, 255]),
            ("light", [246, 246, 248, 255], [32, 34, 40, 255]),
        ];

        for (theme_name, bg, fg) in themes {
            for icon in targets {
                let (frame, bounds) = render_proto_to_frame(icon, 0, bg, fg, 2, 4);
                let matched = classify_icon_crop(frame.as_view(), bounds)
                    .unwrap_or_else(|| panic!("{theme_name} mode failed to classify {icon:?}"));
                assert_eq!(
                    matched.icon, icon,
                    "{theme_name} mode misclassified {icon:?} as {:?} (conf={})",
                    matched.icon, matched.confidence
                );
                assert!(
                    matched.confidence >= 0.70,
                    "{theme_name} mode low confidence for {icon:?}: {}",
                    matched.confidence
                );
            }
        }
    }

    #[test]
    fn rejects_multicolor_app_logo_and_solid_rectangle() {
        // Multicolor logo with 5 distinct saturated hues.
        let mut logo = RawFrame::solid(40, 40, [255, 255, 255, 255], 100);
        let colors = [
            [230, 30, 30, 255],  // red
            [230, 220, 30, 255], // yellow
            [30, 210, 40, 255],  // green
            [30, 210, 220, 255], // cyan
            [40, 60, 230, 255],  // blue
        ];
        for (idx, c) in colors.iter().enumerate() {
            for y in 6..34 {
                for x in (6 + idx * 5)..(11 + idx * 5) {
                    let off = (y * 40 + x) * 4;
                    logo.rgba[off..off + 4].copy_from_slice(c);
                }
            }
        }
        let b = BoundingBox::new(0.0, 0.0, 40.0, 40.0).unwrap();
        assert!(classify_icon_crop(logo.as_view(), b).is_none());

        // Solid filled monochrome rectangle (>72% ink density).
        let mut solid = RawFrame::solid(40, 40, [250, 250, 250, 255], 100);
        for y in 2..38 {
            for x in 2..38 {
                let off = (y * 40 + x) * 4;
                solid.rgba[off..off + 4].copy_from_slice(&[20, 20, 20, 255]);
            }
        }
        assert!(classify_icon_crop(solid.as_view(), b).is_none());
    }

    #[test]
    fn spatial_window_chrome_trio_prior_labels_and_boosts_without_clobbering_text() {
        let mut frame = RawFrame::solid(320, 80, [30, 32, 36, 255], 100);
        let fg = [235, 235, 240, 255];
        let b_min = blit_proto(&mut frame, CommonIcon::Minimize, 180, 12, 1, fg);
        let b_max = blit_proto(&mut frame, CommonIcon::Maximize, 210, 12, 1, fg);
        let b_cls = blit_proto(&mut frame, CommonIcon::Close, 240, 12, 1, fg);

        let mut elements = alloc::vec![
            UiElement {
                id: "t1:title".to_string(),
                role: ElementRole::Button,
                label: Some("Save".to_string()),
                bounds: BoundingBox::new(10.0, 12.0, 60.0, 24.0).unwrap(),
                safe_point: None,
                calibrated: None,
                confidence: 0.90,
                provenance: TierLevel::T1Onnx,
                state: None,
                parts: Vec::new(),
                group: None,
                region: None,
            },
            UiElement {
                id: "t1:min".to_string(),
                role: ElementRole::Icon,
                label: None,
                bounds: b_min,
                safe_point: None,
                calibrated: None,
                confidence: 0.55,
                provenance: TierLevel::T1Onnx,
                state: None,
                parts: Vec::new(),
                group: None,
                region: None,
            },
            UiElement {
                id: "t1:max".to_string(),
                role: ElementRole::Icon,
                label: None,
                bounds: b_max,
                safe_point: None,
                calibrated: None,
                confidence: 0.55,
                provenance: TierLevel::T1Onnx,
                state: None,
                parts: Vec::new(),
                group: None,
                region: None,
            },
            UiElement {
                id: "t1:cls".to_string(),
                role: ElementRole::Icon,
                label: None,
                bounds: b_cls,
                safe_point: None,
                calibrated: None,
                confidence: 0.55,
                provenance: TierLevel::T1Onnx,
                state: None,
                parts: Vec::new(),
                group: None,
                region: None,
            },
        ];

        apply_spatial_icon_priors(&mut elements, frame.as_view());

        assert_eq!(elements[0].label.as_deref(), Some("Save"));
        assert_eq!(elements[1].label.as_deref(), Some("Minimize"));
        assert_eq!(elements[2].label.as_deref(), Some("Maximize"));
        assert_eq!(elements[3].label.as_deref(), Some("Close"));
        assert!(elements[1].confidence >= 0.88);
        assert!(elements[2].confidence >= 0.88);
        assert!(elements[3].confidence >= 0.88);
    }

    #[test]
    fn empty_checkbox_detected_as_checkbox_and_never_mislabeled_settings() {
        let mut frame = RawFrame::solid(40, 40, [245, 245, 245, 255], 100);
        let fg = [40, 40, 44, 255];
        // Draw 18x18 empty hollow square checkbox at (10, 10).
        for y in 12..28 {
            for x in 12..28 {
                if x <= 13 || x >= 26 || y <= 13 || y >= 26 {
                    let off = (y * 40 + x) * 4;
                    frame.rgba[off..off + 4].copy_from_slice(&fg);
                }
            }
        }
        let b = BoundingBox::new(10.0, 10.0, 20.0, 20.0).unwrap();
        assert_eq!(detect_checkbox(frame.as_view(), b), Some(false));
        assert!(
            classify_icon_crop(frame.as_view(), b).is_none(),
            "empty checkbox must not be mislabeled as Settings/Maximize"
        );
    }

    /// A light-theme checkbox with a 4 px corner radius (returns `2026-12-22_0827` t2, the
    /// "USB-C cable" box). Its corners are as empty as a radio's, so the corner test alone
    /// called it a radio or nothing; it has straight sides, which a circle doesn't.
    const ROUNDED_CHECKBOX_LUMA: [[u8; 25]; 24] = [
        [
            255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            255, 255, 255, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            255, 255, 255, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 255, 255, 244, 255, 244, 251, 255, 250, 253, 255, 249, 243, 255,
            246, 255, 255, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 252, 249, 255, 244, 255, 255, 249, 250, 251, 249, 255, 255, 244,
            255, 249, 252, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 251, 255, 252, 188, 150, 121, 110, 145, 145, 110, 122, 150, 187,
            251, 255, 252, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 255, 233, 173, 209, 234, 255, 255, 251, 250, 255, 255, 234, 207,
            171, 233, 255, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 254, 200, 206, 255, 250, 255, 255, 254, 253, 255, 255, 251, 255,
            203, 200, 255, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 251, 137, 248, 255, 255, 253, 249, 254, 254, 250, 253, 255, 255,
            246, 138, 253, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 255, 123, 255, 250, 255, 254, 248, 255, 255, 248, 253, 255, 250,
            255, 123, 255, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 252, 135, 247, 253, 255, 255, 251, 251, 254, 251, 255, 255, 254,
            249, 136, 250, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 255, 120, 255, 253, 252, 253, 247, 255, 255, 244, 255, 247, 255,
            255, 123, 255, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 251, 133, 236, 255, 255, 255, 255, 247, 247, 255, 255, 255, 255,
            237, 132, 252, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 248, 140, 249, 255, 245, 249, 255, 255, 254, 255, 243, 251, 255,
            254, 136, 250, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 255, 123, 255, 247, 255, 255, 252, 255, 255, 254, 255, 255, 243,
            255, 121, 255, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 251, 139, 251, 249, 255, 251, 238, 249, 250, 236, 254, 255, 253,
            248, 141, 250, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 255, 193, 204, 248, 254, 255, 255, 255, 255, 255, 255, 248, 254,
            199, 197, 253, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 255, 235, 179, 215, 230, 255, 255, 238, 239, 255, 255, 229, 216,
            178, 236, 255, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 247, 255, 245, 193, 143, 129, 126, 137, 136, 129, 125, 148, 188,
            250, 255, 248, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            255, 255, 255, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            255, 255, 255, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            255, 255, 255, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            255, 255, 255, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            255, 255, 255, 255, 255, 255, 255, 255,
        ],
        [
            255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            255, 255, 255, 255, 255, 255, 255, 255,
        ],
    ];

    fn luma_frame(rows: &[[u8; 25]; 24]) -> RawFrame {
        let mut frame = RawFrame::solid(25, 24, [255, 255, 255, 255], 100);
        for (y, row) in rows.iter().enumerate() {
            for (x, &l) in row.iter().enumerate() {
                let off = (y * 25 + x) * 4;
                frame.rgba[off..off + 3].copy_from_slice(&[l, l, l]);
            }
        }
        frame
    }

    #[test]
    fn a_rounded_light_checkbox_is_an_unchecked_checkbox_not_a_radio() {
        let frame = luma_frame(&ROUNDED_CHECKBOX_LUMA);
        let b = BoundingBox::new(2.0, 2.0, 19.0, 19.0).unwrap();
        assert_eq!(detect_checkbox(frame.as_view(), b), Some(false));
        assert_eq!(detect_radio(frame.as_view(), b), None);
    }

    #[test]
    fn three_even_bars_are_the_menu_and_lines_of_other_widths_are_not() {
        let draw = |widths: [u32; 3]| {
            let mut frame = RawFrame::solid(60, 60, [13, 18, 28, 255], 100);
            for (i, w) in widths.iter().enumerate() {
                for y in 0..2 {
                    for x in 0..*w {
                        let off = (((24 + 5 * i as u32 + y) * 60 + 21 + x) * 4) as usize;
                        frame.rgba[off..off + 3].copy_from_slice(&[230, 230, 230]);
                    }
                }
            }
            frame
        };
        let b = BoundingBox::new(8.0, 8.0, 42.0, 44.0).unwrap();
        let menu = classify_icon_crop(draw([18, 18, 18]).as_view(), b);
        assert_eq!(menu.map(|m| m.label), Some("Menu"));
        assert!(!is_three_bars(draw([18, 12, 7]).as_view(), b));
        let signs = find_menu_signs(draw([18, 18, 18]).as_view());
        assert!(signs.len() == 1 && signs[0].contains(30.0, 30.0));
        assert!(find_menu_signs(draw([18, 12, 7]).as_view()).is_empty());
    }
}
