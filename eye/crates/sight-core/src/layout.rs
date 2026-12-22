//! Layout groups: sets of elements that belong together on screen.
//!
//! An agent often needs more than single elements: "close this window" means the close button of
//! a specific minimize / maximize / close trio, "the third file" means the third row of a list,
//! and a desktop is a grid of shortcuts. This pass finds those sets from geometry alone, after
//! the elements are known:
//!
//! - **WindowControls**: minimize, maximize (or restore) and close side by side.
//! - **Grid**: same-size icons in at least 2 rows and 2 columns (desktop shortcuts, app grids).
//! - **TableRow**: one line of a table. Text on the same line is a row, and it counts as a table
//!   when 3+ rows in a stack have 3+ cells whose left, right or centre edges line up. Without
//!   this, wide gaps between cells kept them out of a Row and the aligned cells were stacked
//!   into Columns instead, so an amount lost its merchant and a price its flight.
//! - **Row**: 3+ similar-height elements in a line with small gaps (toolbars, menu bars, tabs).
//! - **Column**: 3+ similar-height elements stacked with aligned left edges (sidebars, lists).
//!
//! Each element joins at most one group, tried in that order. Group ids come from the kind and
//! position, so the same group keeps its id across frames while the layout doesn't move.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use crate::contracts::{BoundingBox, ElementGroup, ElementRole, GroupKind, UiElement};
use crate::math::fabsf;

const MIN_LINE_MEMBERS: usize = 3;
const MIN_GRID_MEMBERS: usize = 4;

/// Finds layout groups, sets each member's `group` to its group id, and returns the groups.
/// Any `group` already set on an element is replaced.
pub fn group_elements(elements: &mut [UiElement]) -> Vec<ElementGroup> {
    group_elements_in_panels(elements, &[])
}

/// Like [`group_elements`], with the page's side panels known (see `panels::find_side_panels`):
/// everything in one is a Column labelled "sidebar", and no line of the page reaches into it.
pub fn group_elements_in_panels(
    elements: &mut [UiElement],
    panels: &[BoundingBox],
) -> Vec<ElementGroup> {
    for el in elements.iter_mut() {
        el.group = None;
    }
    let mut taken = vec![false; elements.len()];
    for (i, el) in elements.iter().enumerate() {
        // Big panels and page-wide boxes are regions, not members of a layout line.
        if matches!(el.role, ElementRole::Container | ElementRole::Unknown)
            || el.bounds.width > 640.0
            || el.bounds.height > 320.0
        {
            taken[i] = true;
        }
    }

    let mut groups = Vec::new();
    for members in window_controls(elements, &taken) {
        add_group(
            elements,
            &mut taken,
            &mut groups,
            GroupKind::WindowControls,
            members,
        );
    }
    for members in grids(elements, &taken) {
        add_group(elements, &mut taken, &mut groups, GroupKind::Grid, members);
    }
    for panel in panels {
        let members: Vec<usize> = (0..elements.len())
            .filter(|&i| {
                let (cx, cy) = elements[i].bounds.center();
                !taken[i] && panel.contains(cx, cy) && elements[i].bounds.width <= panel.width + 8.0
            })
            .collect();
        if members.len() < MIN_LINE_MEMBERS {
            continue;
        }
        add_group(
            elements,
            &mut taken,
            &mut groups,
            GroupKind::Column,
            members,
        );
        if let Some(g) = groups.last_mut() {
            g.label = Some("sidebar".to_string());
        }
    }
    for members in table_rows(elements, &taken) {
        add_group(
            elements,
            &mut taken,
            &mut groups,
            GroupKind::TableRow,
            members,
        );
    }
    for members in lines(elements, &taken, row_neighbor) {
        add_group(elements, &mut taken, &mut groups, GroupKind::Row, members);
    }
    for members in lines(elements, &taken, column_neighbor) {
        add_group(
            elements,
            &mut taken,
            &mut groups,
            GroupKind::Column,
            members,
        );
    }
    groups
}

fn add_group(
    elements: &mut [UiElement],
    taken: &mut [bool],
    groups: &mut Vec<ElementGroup>,
    kind: GroupKind,
    mut members: Vec<usize>,
) {
    if members.iter().any(|&i| taken[i]) {
        return;
    }
    if kind == GroupKind::TableRow {
        // Cells of one table line read left to right, even when a two-line cell sits higher.
        members.sort_by(|&a, &b| elements[a].bounds.x.total_cmp(&elements[b].bounds.x));
    } else {
        sort_reading_order(elements, &mut members);
    }
    let bounds = members
        .iter()
        .skip(1)
        .fold(elements[members[0]].bounds, |acc, &i| {
            acc.union(&elements[i].bounds)
        });
    let id = format!(
        "{}@{},{}",
        kind.slug(),
        (bounds.x / 8.0) as i32 * 8,
        (bounds.y / 8.0) as i32 * 8
    );
    let label = match kind {
        GroupKind::WindowControls => Some("window controls".to_string()),
        _ => None,
    };
    for &i in &members {
        taken[i] = true;
        elements[i].group = Some(id.clone());
    }
    groups.push(ElementGroup {
        id,
        kind,
        label,
        bounds,
        members: members.iter().map(|&i| elements[i].id.clone()).collect(),
    });
}

fn sort_reading_order(elements: &[UiElement], members: &mut [usize]) {
    // Reading order: transitive two-pass row-band sort (strictly by center_y, then
    // sort each horizontal row band strictly by x) so `sort_by` always obeys total order.
    members.sort_by(|&a, &b| {
        let (ba, bb) = (elements[a].bounds, elements[b].bounds);
        ba.center()
            .1
            .total_cmp(&bb.center().1)
            .then_with(|| ba.x.total_cmp(&bb.x))
    });
    let mut band_start = 0usize;
    while band_start < members.len() {
        let anchor = elements[members[band_start]].bounds;
        let anchor_cy = anchor.center().1;
        let mut band_end = band_start + 1;
        while band_end < members.len() {
            let cur = elements[members[band_end]].bounds;
            let tol = anchor.height.min(cur.height) * 0.5;
            if fabsf(cur.center().1 - anchor_cy) <= tol {
                band_end += 1;
            } else {
                break;
            }
        }
        if band_end - band_start > 1 {
            members[band_start..band_end].sort_by(|&a, &b| {
                let (ba, bb) = (elements[a].bounds, elements[b].bounds);
                ba.x.total_cmp(&bb.x).then_with(|| ba.y.total_cmp(&bb.y))
            });
        }
        band_start = band_end;
    }
}

fn label_lower(el: &UiElement) -> String {
    el.label
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn window_controls(elements: &[UiElement], taken: &[bool]) -> Vec<Vec<usize>> {
    let find = |names: &[&str]| -> Vec<usize> {
        (0..elements.len())
            .filter(|&i| !taken[i] && names.contains(&label_lower(&elements[i]).as_str()))
            .collect()
    };
    let mins = find(&["minimize", "minimise"]);
    let maxs = find(&["maximize", "maximise", "restore", "restore down"]);
    let closes = find(&["close", "x"]);
    let mut out = Vec::new();
    let mut used = vec![false; elements.len()];
    for &mn in &mins {
        let b0 = elements[mn].bounds;
        let next_right = |cands: &[usize], from: BoundingBox, used: &[bool]| -> Option<usize> {
            cands
                .iter()
                .copied()
                .filter(|&i| !used[i])
                .filter(|&i| {
                    let b = elements[i].bounds;
                    let gap = b.x - from.right();
                    fabsf(b.center().1 - from.center().1) <= from.height.max(b.height) * 0.5
                        && gap >= -4.0
                        && gap <= from.width.max(b.width) * 1.5 + 8.0
                })
                .min_by(|&a, &b| elements[a].bounds.x.total_cmp(&elements[b].bounds.x))
        };
        let Some(mx) = next_right(&maxs, b0, &used) else {
            continue;
        };
        let Some(cl) = next_right(&closes, elements[mx].bounds, &used) else {
            continue;
        };
        for i in [mn, mx, cl] {
            used[i] = true;
        }
        out.push(vec![mn, mx, cl]);
    }
    out
}

fn similar(a: f32, b: f32, ratio: f32) -> bool {
    a.max(b) <= a.min(b) * ratio
}

/// `b` continues the row to the right of `a`.
fn row_neighbor(a: &BoundingBox, b: &BoundingBox) -> Option<f32> {
    let h = a.height.min(b.height);
    let gap = b.x - a.right();
    if similar(a.height, b.height, 1.35)
        && fabsf(a.center().1 - b.center().1) <= h * 0.35
        && gap >= -(h * 0.2).max(2.0)
        && gap <= (h * 1.6).max(12.0)
    {
        Some(gap)
    } else {
        None
    }
}

/// `b` continues the column below `a` (left edges line up).
fn column_neighbor(a: &BoundingBox, b: &BoundingBox) -> Option<f32> {
    let h = a.height.min(b.height);
    let gap = b.y - a.bottom();
    if similar(a.height, b.height, 1.35)
        && fabsf(a.x - b.x) <= (a.width.min(b.width) * 0.15).max(6.0)
        // Touching sidebar items are boxed a few px into each other: without this a list read
        // Postbox, Sent, Settings, with Inbox and Archive left out.
        && gap >= -(h * 0.2).max(2.0)
        && gap <= (h * 1.2).max(12.0)
    {
        Some(gap)
    } else {
        None
    }
}

/// Grid cells: same-size icons whose centers line up with a neighbor across or below.
fn grid_neighbor(a: &BoundingBox, b: &BoundingBox) -> bool {
    if !similar(a.width, b.width, 1.35) || !similar(a.height, b.height, 1.35) {
        return false;
    }
    let (acx, acy) = a.center();
    let (bcx, bcy) = b.center();
    let across = fabsf(acy - bcy) <= a.height.min(b.height) * 0.3
        && bcx > acx
        && b.x - a.right() <= a.width.min(b.width) * 0.8 + 4.0;
    let below = fabsf(acx - bcx) <= a.width.min(b.width) * 0.3
        && bcy > acy
        && b.y - a.bottom() <= a.height.min(b.height) * 0.8 + 4.0;
    across || below
}

struct Dsu(Vec<usize>);

impl Dsu {
    fn new(n: usize) -> Self {
        Self((0..n).collect())
    }
    fn find(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }
    fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            self.0[rb] = ra;
        }
    }
    fn components(&mut self, members: &[usize]) -> Vec<Vec<usize>> {
        let mut roots: Vec<(usize, Vec<usize>)> = Vec::new();
        for &i in members {
            let r = self.find(i);
            match roots.iter_mut().find(|(root, _)| *root == r) {
                Some((_, v)) => v.push(i),
                None => roots.push((r, vec![i])),
            }
        }
        roots.into_iter().map(|(_, v)| v).collect()
    }
}

/// Number of distinct positions among `values`, merging those closer than `tol`.
fn distinct(mut values: Vec<f32>, tol: f32) -> usize {
    values.sort_by(|a, b| a.total_cmp(b));
    let mut n = 0;
    let mut last = f32::NEG_INFINITY;
    for v in values {
        if v - last > tol {
            n += 1;
            last = v;
        }
    }
    n
}

fn grids(elements: &[UiElement], taken: &[bool]) -> Vec<Vec<usize>> {
    let icons: Vec<usize> = (0..elements.len())
        .filter(|&i| !taken[i] && elements[i].role == ElementRole::Icon)
        .collect();
    let mut dsu = Dsu::new(elements.len());
    for &a in &icons {
        for &b in &icons {
            if a != b && grid_neighbor(&elements[a].bounds, &elements[b].bounds) {
                dsu.union(a, b);
            }
        }
    }
    dsu.components(&icons)
        .into_iter()
        .filter(|c| {
            if c.len() < MIN_GRID_MEMBERS {
                return false;
            }
            let w = c
                .iter()
                .map(|&i| elements[i].bounds.width)
                .fold(f32::MAX, f32::min);
            let h = c
                .iter()
                .map(|&i| elements[i].bounds.height)
                .fold(f32::MAX, f32::min);
            let rows = distinct(
                c.iter().map(|&i| elements[i].bounds.center().1).collect(),
                h * 0.5,
            );
            let cols = distinct(
                c.iter().map(|&i| elements[i].bounds.center().0).collect(),
                w * 0.5,
            );
            rows >= 2 && cols >= 2
        })
        .collect()
}

const MAX_CELL_HEIGHT: f32 = 64.0;
const MIN_TABLE_ROWS: usize = 3;
const MIN_ALIGNED_CELLS: usize = 3;
const ALIGN_TOL: f32 = 8.0;

/// Two cells line up when their left edges, right edges or centres are within `ALIGN_TOL`
/// (text columns align left, amounts align right, buttons and badges centre).
fn cells_align(a: &BoundingBox, b: &BoundingBox) -> bool {
    fabsf(a.x - b.x) <= ALIGN_TOL
        || fabsf(a.right() - b.right()) <= ALIGN_TOL
        || fabsf(a.center().0 - b.center().0) <= ALIGN_TOL
}

/// Cells of two lines that line up, matched one to one and left to right (both lines sorted by
/// x), so a chance alignment can't pair one cell with several or cross the columns over.
fn matched_cells(elements: &[UiElement], a: &[usize], b: &[usize]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let (ba, bb) = (elements[a[i]].bounds, elements[b[j]].bounds);
        if cells_align(&ba, &bb) {
            out.push((a[i], b[j]));
            i += 1;
            j += 1;
        } else if ba.center().0 < bb.center().0 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// Lines of tables. Each element joins the line whose anchor (its tallest member, placed first)
/// spans the element's centre, so a two-line cell such as an airline over its flight number
/// stays on the line of the price and button beside it. Evenly spaced lines that share 3+
/// aligned cells are one table, which needs 3+ lines and 3+ columns running down 3+ of them. A
/// line keeps only the cells inside the table's columns, so a sidebar item at the same height
/// stays out of it.
fn table_rows(elements: &[UiElement], taken: &[bool]) -> Vec<Vec<usize>> {
    let mut cands: Vec<usize> = (0..elements.len())
        .filter(|&i| !taken[i] && elements[i].bounds.height <= MAX_CELL_HEIGHT)
        .collect();
    cands.sort_by(|&a, &b| {
        elements[b]
            .bounds
            .height
            .total_cmp(&elements[a].bounds.height)
            .then_with(|| elements[a].bounds.y.total_cmp(&elements[b].bounds.y))
    });
    let mut lines: Vec<(BoundingBox, Vec<usize>)> = Vec::new();
    for i in cands {
        let cy = elements[i].bounds.center().1;
        let home = lines
            .iter_mut()
            .filter(|(anchor, _)| cy >= anchor.y && cy <= anchor.bottom())
            .min_by(|(a, _), (b, _)| fabsf(a.center().1 - cy).total_cmp(&fabsf(b.center().1 - cy)));
        match home {
            Some((_, members)) => members.push(i),
            None => lines.push((elements[i].bounds, vec![i])),
        }
    }
    lines.retain(|(_, m)| m.len() >= MIN_ALIGNED_CELLS);
    lines.sort_by(|(a, _), (b, _)| a.center().1.total_cmp(&b.center().1));
    for (_, m) in lines.iter_mut() {
        m.sort_by(|&a, &b| elements[a].bounds.x.total_cmp(&elements[b].bounds.x));
    }

    // Link each line to the nearest line below it that shares enough aligned cells. Table lines
    // are evenly spaced, so a link must be within 1.5x the spacing of the link that reached `a`:
    // that keeps a browser tab strip and toolbar from starting a "table" with the page below.
    let n = lines.len();
    let mut dsu = Dsu::new(n);
    let mut columns = Dsu::new(elements.len());
    let mut spacing_in: Vec<Option<f32>> = vec![None; n];
    for a in 0..n {
        let (anchor_a, members_a) = (lines[a].0, &lines[a].1);
        for b in (a + 1)..n {
            let (anchor_b, members_b) = (lines[b].0, &lines[b].1);
            let spacing = anchor_b.center().1 - anchor_a.center().1;
            let reach = anchor_a.height.max(anchor_b.height) * 4.0 + 24.0;
            if spacing > reach {
                break;
            }
            if spacing_in[a].is_some_and(|prev| !similar(prev, spacing, 1.5)) {
                continue;
            }
            let pairs = matched_cells(elements, members_a, members_b);
            if pairs.len() >= MIN_ALIGNED_CELLS {
                for &(i, j) in &pairs {
                    columns.union(i, j);
                }
                spacing_in[b] = Some(spacing);
                dsu.union(a, b);
                break;
            }
        }
    }

    // A table has 3+ columns that each run down 3+ of its lines (and half of them). Chance alignments between a
    // tab strip, a toolbar and a page header don't line up the same way three lines running.
    let mut out = Vec::new();
    let all: Vec<usize> = (0..n).collect();
    for table in dsu.components(&all) {
        if table.len() < MIN_TABLE_ROWS {
            continue;
        }
        let cells: Vec<usize> = table
            .iter()
            .flat_map(|&li| lines[li].1.iter().copied())
            .collect();
        let mut col_size: Vec<(usize, usize)> = Vec::new();
        for &i in &cells {
            let r = columns.find(i);
            match col_size.iter_mut().find(|(root, _)| *root == r) {
                Some((_, k)) => *k += 1,
                None => col_size.push((r, 1)),
            }
        }
        let mut in_column = vec![false; elements.len()];
        let mut long_columns = 0;
        for &(root, k) in &col_size {
            // A column runs down at least half the table: a sidebar beside a long inbox lines
            // up with itself for a few lines but is not one of the inbox's columns.
            if k >= MIN_TABLE_ROWS && k * 2 >= table.len() {
                long_columns += 1;
                for &i in &cells {
                    if columns.find(i) == root {
                        in_column[i] = true;
                    }
                }
            }
        }
        if long_columns < MIN_ALIGNED_CELLS {
            continue;
        }
        let (mut left, mut right) = (f32::MAX, f32::MIN);
        for &i in cells.iter().filter(|&&i| in_column[i]) {
            left = left.min(elements[i].bounds.x);
            right = right.max(elements[i].bounds.right());
        }
        for &li in &table {
            let line = &lines[li].1;
            if line.iter().filter(|&&i| in_column[i]).count() < 2 {
                continue;
            }
            let row: Vec<usize> = line
                .iter()
                .copied()
                .filter(|&i| {
                    let cx = elements[i].bounds.center().0;
                    cx >= left - ALIGN_TOL && cx <= right + ALIGN_TOL
                })
                .collect();
            if row.len() >= 2 {
                out.push(row);
            }
        }
    }
    out
}

/// Chains each element to its nearest neighbor (per `neighbor`) and keeps chains of 3+.
fn lines(
    elements: &[UiElement],
    taken: &[bool],
    neighbor: fn(&BoundingBox, &BoundingBox) -> Option<f32>,
) -> Vec<Vec<usize>> {
    let free: Vec<usize> = (0..elements.len()).filter(|&i| !taken[i]).collect();
    let mut dsu = Dsu::new(elements.len());
    for &a in &free {
        let next = free
            .iter()
            .copied()
            .filter(|&b| b != a)
            .filter_map(|b| neighbor(&elements[a].bounds, &elements[b].bounds).map(|g| (b, g)))
            .min_by(|x, y| x.1.total_cmp(&y.1));
        if let Some((b, _)) = next {
            dsu.union(a, b);
        }
    }
    dsu.components(&free)
        .into_iter()
        .filter(|c| c.len() >= MIN_LINE_MEMBERS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::TierLevel;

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

    fn group_of<'a>(groups: &'a [ElementGroup], id: &str) -> Option<&'a ElementGroup> {
        groups.iter().find(|g| g.members.iter().any(|m| m == id))
    }

    #[test]
    fn finds_window_controls_grid_row_and_column() {
        let mut els = vec![
            // Window controls at the top right.
            el("min", ElementRole::Icon, "Minimize", 900.0, 0.0, 46.0, 32.0),
            el("max", ElementRole::Icon, "Maximize", 946.0, 0.0, 46.0, 32.0),
            el("close", ElementRole::Icon, "Close", 992.0, 0.0, 46.0, 32.0),
            // Toolbar row.
            el("new", ElementRole::Button, "New", 200.0, 60.0, 60.0, 28.0),
            el("cut", ElementRole::Icon, "", 270.0, 60.0, 28.0, 28.0),
            el("copy", ElementRole::Icon, "", 306.0, 60.0, 28.0, 28.0),
            el("paste", ElementRole::Icon, "", 342.0, 60.0, 28.0, 28.0),
            // Sidebar column.
            el(
                "home",
                ElementRole::Button,
                "Home",
                200.0,
                120.0,
                140.0,
                26.0,
            ),
            el(
                "gallery",
                ElementRole::Button,
                "Gallery",
                200.0,
                150.0,
                120.0,
                26.0,
            ),
            el(
                "desktop",
                ElementRole::Button,
                "Desktop",
                202.0,
                180.0,
                130.0,
                26.0,
            ),
            // Desktop shortcut grid, 2x2.
            el(
                "bin",
                ElementRole::Icon,
                "Recycle Bin",
                0.0,
                400.0,
                70.0,
                74.0,
            ),
            el(
                "discord",
                ElementRole::Icon,
                "Discord",
                70.0,
                400.0,
                70.0,
                74.0,
            ),
            el("edge", ElementRole::Icon, "Edge", 0.0, 485.0, 70.0, 74.0),
            el("steam", ElementRole::Icon, "Steam", 70.0, 485.0, 70.0, 74.0),
            // A lone label far away joins nothing.
            el(
                "lonely",
                ElementRole::TextLabel,
                "Footer",
                600.0,
                700.0,
                80.0,
                18.0,
            ),
        ];
        let groups = group_elements(&mut els);

        let wc = group_of(&groups, "close").expect("window controls");
        assert_eq!(wc.kind, GroupKind::WindowControls);
        assert_eq!(wc.members, ["min", "max", "close"]);
        assert_eq!(wc.label.as_deref(), Some("window controls"));

        let grid = group_of(&groups, "bin").expect("grid");
        assert_eq!(grid.kind, GroupKind::Grid);
        assert_eq!(grid.members, ["bin", "discord", "edge", "steam"]);

        let row = group_of(&groups, "copy").expect("row");
        assert_eq!(row.kind, GroupKind::Row);
        assert_eq!(row.members, ["new", "cut", "copy", "paste"]);

        let col = group_of(&groups, "gallery").expect("column");
        assert_eq!(col.kind, GroupKind::Column);
        assert_eq!(col.members, ["home", "gallery", "desktop"]);

        assert!(group_of(&groups, "lonely").is_none());
        for g in &groups {
            for m in &g.members {
                let e = els.iter().find(|e| &e.id == m).unwrap();
                assert_eq!(e.group.as_deref(), Some(g.id.as_str()));
            }
        }
    }

    #[test]
    fn two_elements_are_not_a_row_and_ids_are_stable() {
        let mut els = vec![
            el("a", ElementRole::Button, "OK", 10.0, 10.0, 60.0, 28.0),
            el("b", ElementRole::Button, "Cancel", 80.0, 10.0, 60.0, 28.0),
        ];
        assert!(group_elements(&mut els).is_empty());
        assert!(els.iter().all(|e| e.group.is_none()));

        let mut row = vec![
            el("a", ElementRole::Button, "A", 10.0, 10.0, 60.0, 28.0),
            el("b", ElementRole::Button, "B", 80.0, 10.0, 60.0, 28.0),
            el("c", ElementRole::Button, "C", 150.0, 10.0, 60.0, 28.0),
        ];
        let first = group_elements(&mut row);
        row[1].bounds.x += 1.0; // a pixel of jitter doesn't change the id
        let second = group_elements(&mut row);
        assert_eq!(first[0].id, second[0].id);
    }

    #[test]
    fn table_lines_keep_their_cells_together() {
        // A bank table: date, merchant, category, amount (right-aligned), with a header line.
        // A sidebar item sits at the height of the second line.
        let mut els = vec![el(
            "side",
            ElementRole::Button,
            "Transfers",
            20.0,
            316.0,
            80.0,
            18.0,
        )];
        let rows = [
            ("h", "DATE", "MERCHANT", "CATEGORY", "AMOUNT"),
            ("r1", "Dec 29", "Green Basket Market", "Groceries", "$37.88"),
            ("r2", "Dec 4", "Riverside Fitness", "Health", "$45.00"),
            ("r3", "Nov 26", "FreshMart", "Groceries", "$115.79"),
        ];
        for (k, (id, d, m, c, a)) in rows.iter().enumerate() {
            let y = 270.0 + 37.0 * k as f32;
            let aw = 8.0 * a.len() as f32;
            els.push(el(
                &format!("{id}d"),
                ElementRole::TextLabel,
                d,
                326.0,
                y,
                50.0,
                18.0,
            ));
            els.push(el(
                &format!("{id}m"),
                ElementRole::TextLabel,
                m,
                437.0,
                y,
                9.0 * m.len() as f32,
                18.0,
            ));
            els.push(el(
                &format!("{id}c"),
                ElementRole::Button,
                c,
                732.0,
                y,
                9.0 * c.len() as f32,
                18.0,
            ));
            els.push(el(
                &format!("{id}a"),
                ElementRole::TextLabel,
                a,
                1044.0 - aw,
                y,
                aw,
                18.0,
            ));
        }
        let groups = group_elements(&mut els);
        for (id, ..) in rows {
            let g = group_of(&groups, &format!("{id}a")).expect("table row");
            assert_eq!(g.kind, GroupKind::TableRow);
            let want: Vec<String> = ["d", "m", "c", "a"]
                .iter()
                .map(|s| format!("{id}{s}"))
                .collect();
            assert_eq!(g.members, want);
        }
        assert!(group_of(&groups, "side").is_none());
    }

    #[test]
    fn two_line_cell_joins_the_line_of_its_button() {
        // Flight results: airline over flight number on the left, then time, stops, price and
        // a tall Select button, all centred on the card.
        let mut els = Vec::new();
        for k in 0..3 {
            let cy = 334.0 + 87.0 * k as f32;
            let f = |s: &str| format!("{s}{k}");
            els.push(el(
                &f("air"),
                ElementRole::TextLabel,
                "Coastline",
                290.0,
                cy - 22.0,
                70.0,
                18.0,
            ));
            els.push(el(
                &f("num"),
                ElementRole::TextLabel,
                "BB707",
                290.0,
                cy - 2.0,
                45.0,
                16.0,
            ));
            els.push(el(
                &f("time"),
                ElementRole::TextLabel,
                "7:00 AM - 11:17 AM",
                483.0,
                cy - 9.0,
                190.0,
                18.0,
            ));
            els.push(el(
                &f("stops"),
                ElementRole::TextLabel,
                "Nonstop",
                719.0,
                cy - 9.0,
                60.0,
                18.0,
            ));
            els.push(el(
                &f("price"),
                ElementRole::TextLabel,
                "$210.00",
                936.0,
                cy - 9.0,
                62.0,
                18.0,
            ));
            els.push(el(
                &f("sel"),
                ElementRole::Button,
                "Select",
                1006.0,
                cy - 20.0,
                75.0,
                40.0,
            ));
        }
        let groups = group_elements(&mut els);
        for k in 0..3 {
            let g = group_of(&groups, &format!("price{k}")).expect("table row");
            assert_eq!(g.kind, GroupKind::TableRow);
            for s in ["air", "num", "time", "stops", "sel"] {
                assert!(
                    g.members.contains(&format!("{s}{k}")),
                    "{s}{k} not in row {k}"
                );
            }
        }
    }

    #[test]
    fn a_form_is_not_a_table() {
        // Label above input, three times: never 3 aligned cells on a line.
        let mut els = Vec::new();
        for (k, name) in ["Name", "Phone", "Email"].iter().enumerate() {
            let y = 200.0 + 60.0 * k as f32;
            els.push(el(
                &format!("l{k}"),
                ElementRole::TextLabel,
                name,
                300.0,
                y,
                60.0,
                18.0,
            ));
            els.push(el(
                &format!("i{k}"),
                ElementRole::TextBox,
                "",
                300.0,
                y + 22.0,
                300.0,
                30.0,
            ));
        }
        let groups = group_elements(&mut els);
        assert!(groups.iter().all(|g| g.kind != GroupKind::TableRow));
    }

    #[test]
    fn a_side_panel_keeps_its_items_out_of_the_rows_beside_them() {
        let mut els = Vec::new();
        for k in 0..4 {
            let y = 80.0 + 34.0 * k as f32;
            els.push(el(
                &format!("nav{k}"),
                ElementRole::Button,
                "Archive",
                0.0,
                y,
                190.0,
                37.0,
            ));
            els.push(el(
                &format!("from{k}"),
                ElementRole::TextLabel,
                "Sender",
                322.0,
                y + 9.0,
                91.0,
                18.0,
            ));
            els.push(el(
                &format!("subj{k}"),
                ElementRole::TextLabel,
                "Subject",
                501.0,
                y + 9.0,
                145.0,
                18.0,
            ));
            els.push(el(
                &format!("date{k}"),
                ElementRole::TextLabel,
                "May 28",
                983.0,
                y + 9.0,
                53.0,
                18.0,
            ));
        }
        let panel = BoundingBox::new(0.0, 0.0, 190.0, 700.0).unwrap();
        let groups = group_elements_in_panels(&mut els, &[panel]);
        let side = group_of(&groups, "nav0").expect("sidebar");
        assert_eq!(side.label.as_deref(), Some("sidebar"));
        assert_eq!(side.members, ["nav0", "nav1", "nav2", "nav3"]);
        let row = group_of(&groups, "subj1").expect("row");
        assert_eq!(row.members, ["from1", "subj1", "date1"]);
    }

    #[test]
    fn a_sidebar_beside_a_long_list_is_not_a_column_of_it() {
        let mut els = Vec::new();
        for (k, name) in ["Inbox", "Sent", "Archive", "Settings"].iter().enumerate() {
            els.push(el(
                &format!("nav{k}"),
                ElementRole::Button,
                name,
                20.0,
                150.0 + 34.0 * k as f32,
                70.0,
                18.0,
            ));
        }
        for k in 0..10 {
            let y = 150.0 + 34.0 * k as f32;
            els.push(el(
                &format!("from{k}"),
                ElementRole::TextLabel,
                "Sender",
                220.0,
                y,
                110.0,
                18.0,
            ));
            els.push(el(
                &format!("subj{k}"),
                ElementRole::TextLabel,
                "Subject line",
                420.0,
                y,
                260.0,
                18.0,
            ));
            els.push(el(
                &format!("date{k}"),
                ElementRole::TextLabel,
                "May 28",
                1000.0,
                y,
                50.0,
                18.0,
            ));
        }
        let groups = group_elements(&mut els);
        for k in 0..10 {
            let g = group_of(&groups, &format!("subj{k}")).expect("table row");
            assert_eq!(g.kind, GroupKind::TableRow);
            assert_eq!(
                g.members,
                [format!("from{k}"), format!("subj{k}"), format!("date{k}")]
            );
        }
        for k in 0..4 {
            let g = group_of(&groups, &format!("nav{k}"));
            assert!(g.is_none_or(|g| g.kind != GroupKind::TableRow));
        }
    }
}
