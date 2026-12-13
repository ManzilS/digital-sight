//! Layout groups: sets of elements that belong together on screen.
//!
//! An agent often needs more than single elements: "close this window" means the close button of
//! a specific minimize / maximize / close trio, "the third file" means the third row of a list,
//! and a desktop is a grid of shortcuts. This pass finds those sets from geometry alone, after
//! the elements are known:
//!
//! - **WindowControls**: minimize, maximize (or restore) and close side by side.
//! - **Grid**: same-size icons in at least 2 rows and 2 columns (desktop shortcuts, app grids).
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
        && gap >= -2.0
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
        && gap >= -2.0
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
}
