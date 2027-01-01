//! Canonical structured scene and structural diff text serializer (`no_std` + `alloc`).

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

use crate::contracts::{
    ElementGroup, ElementRole, GroupKind, ObservationEnvelope, PartKind, Region, RegionKind,
    UiElement,
};

/// Formats an [`ObservationEnvelope`] (and optional previous envelope for structural diff)
/// into a compact, deterministic, hierarchical text representation.
pub fn format_observation_text(
    obs: &ObservationEnvelope,
    prev: Option<&ObservationEnvelope>,
) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Frame {}x{} rev={}:{} health={:?}",
        obs.frame_width, obs.frame_height, obs.revision.epoch, obs.revision.sequence, obs.health
    );

    if let Some(prev_obs) = prev {
        if let Some(diff_line) = format_structural_diff(prev_obs, obs) {
            let _ = writeln!(out, "{diff_line}");
        }
    }

    let group_map: BTreeMap<&str, &ElementGroup> =
        obs.groups.iter().map(|g| (g.id.as_str(), g)).collect();

    // Order regions: Dialog -> Window -> SystemBar -> Outside / Desktop.
    let mut ordered_regions: Vec<&Region> = obs.regions.iter().collect();
    ordered_regions.sort_by(|a, b| {
        region_rank(a.kind)
            .cmp(&region_rank(b.kind))
            .then_with(|| a.bounds.y.total_cmp(&b.bounds.y))
            .then_with(|| a.bounds.x.total_cmp(&b.bounds.x))
    });

    for region in ordered_regions {
        let members: Vec<&UiElement> = obs
            .elements
            .iter()
            .filter(|e| e.region.as_deref() == Some(region.id.as_str()) && include_element(e))
            .collect();
        if members.is_empty() {
            continue;
        }
        let header = format_region_header(region);
        let _ = writeln!(out, "{header}");
        write_region_members(&mut out, &members, &group_map);
    }

    let outside: Vec<&UiElement> = obs
        .elements
        .iter()
        .filter(|e| e.region.is_none() && include_element(e))
        .collect();
    if !outside.is_empty() {
        let _ = writeln!(out, "[Outside / Desktop]");
        write_region_members(&mut out, &outside, &group_map);
    }

    out
}

fn region_rank(kind: RegionKind) -> u8 {
    match kind {
        RegionKind::Dialog => 0,
        RegionKind::Window => 1,
        RegionKind::SystemBar => 2,
    }
}

fn group_rank(kind: GroupKind) -> u8 {
    match kind {
        GroupKind::WindowControls => 0,
        GroupKind::Row => 1,
        GroupKind::Column => 2,
        GroupKind::Grid => 3,
        GroupKind::TableRow => 4,
    }
}

fn format_region_header(region: &Region) -> String {
    let kind_name = match region.kind {
        RegionKind::Dialog => "Dialog",
        RegionKind::Window => "Window",
        RegionKind::SystemBar => "SystemBar",
    };
    match region
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(lbl) => format!("[{kind_name} \"{lbl}\"]"),
        None => format!("[{kind_name}]"),
    }
}

fn format_group_header(kind: GroupKind) -> &'static str {
    match kind {
        GroupKind::WindowControls => "[WindowControls]",
        GroupKind::Row => "[Row]",
        GroupKind::Column => "[Column]",
        GroupKind::Grid => "[Grid]",
        GroupKind::TableRow => "[TableRow]",
    }
}

fn include_element(el: &UiElement) -> bool {
    if el.label.as_deref().is_some_and(|l| !l.trim().is_empty()) {
        return true;
    }
    matches!(
        el.role,
        ElementRole::TextBox
            | ElementRole::Checkbox
            | ElementRole::Radio
            | ElementRole::Toggle
            | ElementRole::Dropdown
            | ElementRole::Slider
    )
}

fn write_region_members(
    out: &mut String,
    members: &[&UiElement],
    group_map: &BTreeMap<&str, &ElementGroup>,
) {
    let mut grouped: BTreeMap<&str, Vec<&UiElement>> = BTreeMap::new();
    let mut ungrouped: Vec<&UiElement> = Vec::new();

    for &el in members {
        if let Some(gid) = el.group.as_deref() {
            if group_map.contains_key(gid) {
                grouped.entry(gid).or_default().push(el);
                continue;
            }
        }
        ungrouped.push(el);
    }

    let mut group_entries: Vec<(&ElementGroup, Vec<&UiElement>)> = grouped
        .into_iter()
        .filter_map(|(gid, mut els)| {
            let g = *group_map.get(gid)?;
            sort_elements(&mut els);
            Some((g, els))
        })
        .collect();

    group_entries.sort_by(|(ga, _), (gb, _)| {
        group_rank(ga.kind)
            .cmp(&group_rank(gb.kind))
            .then_with(|| ga.bounds.y.total_cmp(&gb.bounds.y))
            .then_with(|| ga.bounds.x.total_cmp(&gb.bounds.x))
    });

    for (g, els) in group_entries {
        let _ = writeln!(out, "  {}", format_group_header(g.kind));
        for el in els {
            let _ = writeln!(out, "    {}", format_element(el));
        }
    }

    if !ungrouped.is_empty() {
        sort_elements(&mut ungrouped);
        let _ = writeln!(out, "  [Ungrouped]");
        for el in ungrouped {
            let _ = writeln!(out, "    {}", format_element(el));
        }
    }
}

fn sort_elements(els: &mut [&UiElement]) {
    els.sort_by(|a, b| {
        a.bounds
            .y
            .total_cmp(&b.bounds.y)
            .then_with(|| a.bounds.x.total_cmp(&b.bounds.x))
    });
}

fn format_element(el: &UiElement) -> String {
    let mut s = format!("{:?}", el.role);
    if let Some(lbl) = el.label.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
        let _ = write!(s, " \"{}\"", lbl);
    }
    let _ = write!(
        s,
        " @({},{},{}x{})",
        el.bounds.x as i32, el.bounds.y as i32, el.bounds.width as i32, el.bounds.height as i32
    );
    if let Some(sp) = el.safe_point {
        let _ = write!(s, " pt=({},{})", sp.x as i32, sp.y as i32);
    }
    if let Some(st) = el.state {
        if !st.enabled {
            s.push_str(" [disabled]");
        }
        match st.checked {
            Some(true) => s.push_str(" [checked]"),
            Some(false) => s.push_str(" [unchecked]"),
            None => {}
        }
    }
    if !el.parts.is_empty() {
        let part_names: Vec<&'static str> = el
            .parts
            .iter()
            .map(|p| match p.kind {
                PartKind::Icon => "icon",
                PartKind::Text => "text",
                PartKind::Control => "control",
            })
            .collect();
        let _ = write!(s, " parts=[{}]", part_names.join(","));
    }
    s
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct NormKey {
    role: &'static str,
    label: String,
    qx: i32,
    qy: i32,
    qw: i32,
    qh: i32,
}

impl NormKey {
    fn from_element(el: &UiElement) -> Self {
        let role = match el.role {
            ElementRole::Button => "Button",
            ElementRole::Icon => "Icon",
            ElementRole::TextBox => "TextBox",
            ElementRole::Toggle => "Toggle",
            ElementRole::Checkbox => "Checkbox",
            ElementRole::Radio => "Radio",
            ElementRole::Dropdown => "Dropdown",
            ElementRole::Slider => "Slider",
            ElementRole::TextLabel => "TextLabel",
            ElementRole::Container => "Container",
            ElementRole::Unknown => "Unknown",
        };
        let label = el
            .label
            .as_deref()
            .map(|l| l.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let q = |v: f32| ((v / 8.0) as i32) * 8;
        Self {
            role,
            label,
            qx: q(el.bounds.x),
            qy: q(el.bounds.y),
            qw: q(el.bounds.width),
            qh: q(el.bounds.height),
        }
    }

    fn summary(&self) -> String {
        if self.label.is_empty() {
            format!("{}@({},{})", self.role, self.qx, self.qy)
        } else {
            format!("{} \"{}\"", self.role, self.label)
        }
    }
}

fn format_structural_diff(
    prev: &ObservationEnvelope,
    curr: &ObservationEnvelope,
) -> Option<String> {
    let mut prev_counts: BTreeMap<NormKey, usize> = BTreeMap::new();
    for el in prev.elements.iter().filter(|e| include_element(e)) {
        *prev_counts.entry(NormKey::from_element(el)).or_insert(0) += 1;
    }
    let mut curr_counts: BTreeMap<NormKey, usize> = BTreeMap::new();
    for el in curr.elements.iter().filter(|e| include_element(e)) {
        *curr_counts.entry(NormKey::from_element(el)).or_insert(0) += 1;
    }

    let mut added: Vec<String> = Vec::new();
    for (k, &c) in &curr_counts {
        let p = prev_counts.get(k).copied().unwrap_or(0);
        if c > p {
            for _ in 0..(c - p) {
                added.push(k.summary());
            }
        }
    }

    let mut removed: Vec<String> = Vec::new();
    for (k, &p) in &prev_counts {
        let c = curr_counts.get(k).copied().unwrap_or(0);
        if p > c {
            for _ in 0..(p - c) {
                removed.push(k.summary());
            }
        }
    }

    if added.is_empty() && removed.is_empty() {
        return None;
    }

    let mut parts: Vec<String> = Vec::new();
    if !added.is_empty() {
        parts.push(format!("+added [{}]", added.join(", ")));
    }
    if !removed.is_empty() {
        parts.push(format!("-removed [{}]", removed.join(", ")));
    }
    Some(format!("Changes: {}", parts.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{
        BoundingBox, ElementPart, ElementState, FrameHealth, SessionRevision, TierLevel,
    };
    use alloc::string::ToString;
    use alloc::vec;

    fn make_el(
        id: &str,
        role: ElementRole,
        label: Option<&str>,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    ) -> UiElement {
        let bounds = BoundingBox::new(x, y, w, h).unwrap();
        UiElement {
            id: id.to_string(),
            role,
            label: label.map(ToString::to_string),
            bounds,
            safe_point: bounds.safe_interior_point(1.0),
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
    fn formats_hierarchical_regions_groups_states_and_parts() {
        let mut cb = make_el(
            "cb",
            ElementRole::Checkbox,
            Some("Remember me"),
            220.0,
            200.0,
            18.0,
            18.0,
        );
        cb.state = Some(ElementState {
            enabled: true,
            checked: Some(true),
        });
        cb.parts = vec![
            ElementPart::new(
                PartKind::Control,
                None,
                BoundingBox::new(220.0, 200.0, 18.0, 18.0).unwrap(),
            ),
            ElementPart::new(
                PartKind::Text,
                Some("Remember me".to_string()),
                BoundingBox::new(244.0, 200.0, 90.0, 18.0).unwrap(),
            ),
        ];
        cb.region = Some("dialog@200,120".to_string());

        let mut tb = make_el("tb", ElementRole::TextBox, None, 220.0, 160.0, 180.0, 28.0);
        tb.state = Some(ElementState {
            enabled: false,
            checked: None,
        });
        tb.region = Some("dialog@200,120".to_string());

        let mut win_btn = make_el(
            "save",
            ElementRole::Button,
            Some("Save"),
            40.0,
            60.0,
            80.0,
            28.0,
        );
        win_btn.region = Some("window@0,0".to_string());
        win_btn.group = Some("row@40,60".to_string());

        let desk = make_el(
            "desk",
            ElementRole::Icon,
            Some("Trash"),
            10.0,
            10.0,
            48.0,
            48.0,
        );

        let obs = ObservationEnvelope {
            revision: SessionRevision {
                session_id: "s".to_string(),
                epoch: 1,
                sequence: 4,
                timestamp_ms: 0,
            },
            frame_width: 800,
            frame_height: 600,
            health: FrameHealth::Clear,
            elements: vec![desk, win_btn, tb, cb],
            dirty_regions: Vec::new(),
            groups: vec![ElementGroup {
                id: "row@40,60".to_string(),
                kind: GroupKind::Row,
                label: None,
                bounds: BoundingBox::new(40.0, 60.0, 80.0, 28.0).unwrap(),
                members: vec!["save".to_string()],
            }],
            regions: vec![
                Region {
                    id: "window@0,0".to_string(),
                    kind: RegionKind::Window,
                    label: Some("Editor".to_string()),
                    bounds: BoundingBox::new(0.0, 0.0, 800.0, 600.0).unwrap(),
                    dims_page: false,
                },
                Region {
                    id: "dialog@200,120".to_string(),
                    kind: RegionKind::Dialog,
                    label: Some("Sign In".to_string()),
                    bounds: BoundingBox::new(200.0, 120.0, 300.0, 200.0).unwrap(),
                    dims_page: false,
                },
            ],
        };

        let text = format_observation_text(&obs, None);
        assert!(text.starts_with("Frame 800x600 rev=1:4 health=Clear\n"));
        let dlg_idx = text.find("[Dialog \"Sign In\"]").unwrap();
        let win_idx = text.find("[Window \"Editor\"]").unwrap();
        let out_idx = text.find("[Outside / Desktop]").unwrap();
        assert!(dlg_idx < win_idx && win_idx < out_idx);
        assert!(text.contains("TextBox @(220,160,180x28)"));
        assert!(text.contains("[disabled]"));
        assert!(text.contains("Checkbox \"Remember me\""));
        assert!(text.contains("[checked]"));
        assert!(text.contains("parts=[control,text]"));
    }

    #[test]
    fn formats_structural_diff_against_previous_observation() {
        let prev = ObservationEnvelope {
            revision: SessionRevision {
                session_id: "s".to_string(),
                epoch: 1,
                sequence: 1,
                timestamp_ms: 0,
            },
            frame_width: 640,
            frame_height: 480,
            health: FrameHealth::Clear,
            elements: vec![make_el(
                "b1",
                ElementRole::Button,
                Some("Cancel"),
                100.0,
                100.0,
                80.0,
                30.0,
            )],
            dirty_regions: Vec::new(),
            groups: Vec::new(),
            regions: Vec::new(),
        };
        let curr = ObservationEnvelope {
            revision: SessionRevision {
                session_id: "s".to_string(),
                epoch: 1,
                sequence: 2,
                timestamp_ms: 0,
            },
            frame_width: 640,
            frame_height: 480,
            health: FrameHealth::Clear,
            elements: vec![make_el(
                "b2",
                ElementRole::Button,
                Some("Confirm"),
                200.0,
                100.0,
                80.0,
                30.0,
            )],
            dirty_regions: Vec::new(),
            groups: Vec::new(),
            regions: Vec::new(),
        };

        let text = format_observation_text(&curr, Some(&prev));
        assert!(text.contains("Changes: +added [Button \"confirm\"] -removed [Button \"cancel\"]"));
    }
}
