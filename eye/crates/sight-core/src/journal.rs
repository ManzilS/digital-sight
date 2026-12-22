use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

use crate::contracts::{
    BoundingBox, CoreError, ElementRole, FrameHealth, ObservationEnvelope, RawFrameView,
    SessionRevision, UiElement,
};
use crate::math::{fabsf, sqrtf};

pub const DEFAULT_JOURNAL_CAPACITY: usize = 1024;
pub const MAX_JOURNAL_CAPACITY: usize = 1024;
pub const MAX_CHANGES_PER_EVENT: usize = 256;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DiffChange {
    ElementAdded {
        id: String,
        role: ElementRole,
        bounds: BoundingBox,
    },
    ElementRemoved {
        id: String,
    },
    ElementMoved {
        id: String,
        from: BoundingBox,
        to: BoundingBox,
    },
    LabelChanged {
        id: String,
        previous: Option<String>,
        current: Option<String>,
    },
    HealthChanged {
        previous: FrameHealth,
        current: FrameHealth,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffEvent {
    pub epoch: u64,
    pub sequence: u64,
    pub timestamp_ms: u64,
    pub changes: Vec<DiffChange>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    pub epoch: u64,
    pub sequence: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReplayStatus {
    Current,
    Replay,
    Gap,
    EpochChanged,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplayBatch {
    pub status: ReplayStatus,
    pub latest_cursor: Cursor,
    pub events: Vec<DiffEvent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReadStatus {
    Changed,
    Unchanged,
    Stale,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadResult {
    pub status: ReadStatus,
    pub observation: Option<ObservationEnvelope>,
    pub age_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct DiffJournal {
    epoch: u64,
    capacity: usize,
    latest_sequence: u64,
    events: VecDeque<DiffEvent>,
}

impl DiffJournal {
    pub fn new(epoch: u64, capacity: usize) -> Result<Self, CoreError> {
        if epoch == 0 {
            return Err(CoreError::InvalidArgument("journal epoch must be positive"));
        }
        if capacity == 0 || capacity > MAX_JOURNAL_CAPACITY {
            return Err(CoreError::InvalidArgument(
                "journal capacity must be in 1..=1024",
            ));
        }
        Ok(Self {
            epoch,
            capacity,
            latest_sequence: 0,
            events: VecDeque::with_capacity(capacity.min(128)),
        })
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn latest_cursor(&self) -> Cursor {
        Cursor {
            epoch: self.epoch,
            sequence: self.latest_sequence,
        }
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn append(
        &mut self,
        previous: Option<&ObservationEnvelope>,
        current: &ObservationEnvelope,
    ) -> Result<&DiffEvent, CoreError> {
        if current.revision.epoch != self.epoch {
            return Err(CoreError::InvalidArgument(
                "observation epoch does not match journal epoch",
            ));
        }
        if current.revision.sequence != self.latest_sequence + 1 {
            return Err(CoreError::InvalidArgument(
                "observation sequence must increment monotonically by 1",
            ));
        }

        let (changes, truncated) = compute_diff(previous, current);
        let event = DiffEvent {
            epoch: self.epoch,
            sequence: current.revision.sequence,
            timestamp_ms: current.revision.timestamp_ms,
            changes,
            truncated,
        };

        if self.events.len() == self.capacity {
            self.events.pop_front();
        }
        self.events.push_back(event);
        self.latest_sequence = current.revision.sequence;
        Ok(self.events.back().expect("just pushed event"))
    }

    pub fn replay(&self, after: Option<Cursor>, max_events: usize) -> ReplayBatch {
        let latest = self.latest_cursor();
        let limit = max_events.max(1);

        if let Some(cursor) = after {
            if cursor.epoch != self.epoch {
                return ReplayBatch {
                    status: ReplayStatus::EpochChanged,
                    latest_cursor: latest,
                    events: Vec::new(),
                };
            }
            if cursor.sequence > self.latest_sequence {
                return ReplayBatch {
                    status: ReplayStatus::Gap,
                    latest_cursor: latest,
                    events: Vec::new(),
                };
            }
            if self.is_before_retained(cursor.sequence) {
                return ReplayBatch {
                    status: ReplayStatus::Gap,
                    latest_cursor: latest,
                    events: Vec::new(),
                };
            }
            let events: Vec<DiffEvent> = self
                .events
                .iter()
                .filter(|ev| ev.sequence > cursor.sequence)
                .take(limit)
                .cloned()
                .collect();
            let status = if events.is_empty() {
                ReplayStatus::Current
            } else {
                ReplayStatus::Replay
            };
            return ReplayBatch {
                status,
                latest_cursor: latest,
                events,
            };
        }

        // No cursor: replay from start of epoch; if early events were evicted, report Gap.
        if let Some(oldest) = self.events.front() {
            if oldest.sequence > 1 {
                return ReplayBatch {
                    status: ReplayStatus::Gap,
                    latest_cursor: latest,
                    events: Vec::new(),
                };
            }
        }

        let events: Vec<DiffEvent> = self.events.iter().take(limit).cloned().collect();
        let status = if events.is_empty() {
            ReplayStatus::Current
        } else {
            ReplayStatus::Replay
        };
        ReplayBatch {
            status,
            latest_cursor: latest,
            events,
        }
    }

    fn is_before_retained(&self, sequence: u64) -> bool {
        if let Some(oldest) = self.events.front() {
            sequence + 1 < oldest.sequence
        } else {
            false
        }
    }
}

#[derive(Debug, Clone)]
pub struct SessionStore {
    session_id: String,
    epoch: u64,
    sequence: u64,
    journal_capacity: usize,
    latest: Option<ObservationEnvelope>,
    journal: DiffJournal,
}

impl SessionStore {
    pub fn new(
        session_id: impl Into<String>,
        epoch: u64,
        journal_capacity: usize,
    ) -> Result<Self, CoreError> {
        let session_id = session_id.into();
        if session_id.trim().is_empty() {
            return Err(CoreError::InvalidArgument("session_id cannot be empty"));
        }
        let journal = DiffJournal::new(epoch, journal_capacity)?;
        Ok(Self {
            session_id,
            epoch,
            sequence: 0,
            journal_capacity,
            latest: None,
            journal,
        })
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn latest(&self) -> Option<&ObservationEnvelope> {
        self.latest.as_ref()
    }

    pub fn latest_cursor(&self) -> Cursor {
        self.journal.latest_cursor()
    }

    pub fn publish(
        &mut self,
        frame_width: u32,
        frame_height: u32,
        health: FrameHealth,
        elements: Vec<UiElement>,
        dirty_regions: Vec<BoundingBox>,
        timestamp_ms: u64,
    ) -> Result<ObservationEnvelope, CoreError> {
        self.publish_with_frame(
            frame_width,
            frame_height,
            health,
            elements,
            dirty_regions,
            timestamp_ms,
            None,
        )
    }

    /// Like `publish`, and with the frame's pixels also finds regions (windows, system bars).
    #[allow(clippy::too_many_arguments)]
    pub fn publish_with_frame(
        &mut self,
        frame_width: u32,
        frame_height: u32,
        health: FrameHealth,
        mut elements: Vec<UiElement>,
        dirty_regions: Vec<BoundingBox>,
        timestamp_ms: u64,
        frame: Option<RawFrameView<'_>>,
    ) -> Result<ObservationEnvelope, CoreError> {
        if frame_width == 0 || frame_height == 0 {
            return Err(CoreError::InvalidFrame(
                "frame width and height must be positive",
            ));
        }
        for elem in &elements {
            elem.validate()?;
        }

        let next_seq = self
            .sequence
            .checked_add(1)
            .ok_or(CoreError::InvalidArgument("sequence overflow"))?;
        let revision = SessionRevision {
            session_id: self.session_id.clone(),
            epoch: self.epoch,
            sequence: next_seq,
            timestamp_ms,
        };
        let panels = match frame {
            Some(f) if f.width == frame_width && f.height == frame_height => {
                crate::panels::find_side_panels(f)
            }
            _ => Vec::new(),
        };
        let groups = crate::layout::group_elements_in_panels(&mut elements, &panels);
        let regions = match frame {
            Some(f) if f.width == frame_width && f.height == frame_height => {
                crate::regions::find_regions(f, &mut elements, &groups)
            }
            _ => Vec::new(),
        };
        let envelope = ObservationEnvelope {
            revision,
            frame_width,
            frame_height,
            health,
            elements,
            dirty_regions,
            groups,
            regions,
        };

        self.journal.append(self.latest.as_ref(), &envelope)?;
        self.sequence = next_seq;
        self.latest = Some(envelope.clone());
        Ok(envelope)
    }

    pub fn advance_epoch(&mut self) -> Result<u64, CoreError> {
        let next_epoch = self
            .epoch
            .checked_add(1)
            .ok_or(CoreError::InvalidArgument("epoch overflow"))?;
        self.journal = DiffJournal::new(next_epoch, self.journal_capacity)?;
        self.epoch = next_epoch;
        self.sequence = 0;
        self.latest = None;
        Ok(next_epoch)
    }

    pub fn read(&self, if_sequence: Option<u64>, now_ms: u64, max_age_ms: u64) -> ReadResult {
        let Some(obs) = &self.latest else {
            return ReadResult {
                status: ReadStatus::Unavailable,
                observation: None,
                age_ms: None,
            };
        };

        if now_ms < obs.revision.timestamp_ms {
            return ReadResult {
                status: ReadStatus::Stale,
                observation: Some(obs.clone()),
                age_ms: None,
            };
        }

        let age_ms = now_ms - obs.revision.timestamp_ms;
        if age_ms > max_age_ms {
            return ReadResult {
                status: ReadStatus::Stale,
                observation: Some(obs.clone()),
                age_ms: Some(age_ms),
            };
        }

        if if_sequence == Some(obs.revision.sequence) {
            return ReadResult {
                status: ReadStatus::Unchanged,
                observation: None,
                age_ms: Some(age_ms),
            };
        }

        ReadResult {
            status: ReadStatus::Changed,
            observation: Some(obs.clone()),
            age_ms: Some(age_ms),
        }
    }

    pub fn replay(&self, after: Option<Cursor>, max_events: usize) -> ReplayBatch {
        self.journal.replay(after, max_events)
    }
}

fn compute_diff(
    previous: Option<&ObservationEnvelope>,
    current: &ObservationEnvelope,
) -> (Vec<DiffChange>, bool) {
    let mut changes = Vec::new();
    let mut truncated = false;

    let mut push = |change: DiffChange| -> bool {
        if changes.len() >= MAX_CHANGES_PER_EVENT {
            truncated = true;
            return false;
        }
        changes.push(change);
        true
    };

    let Some(prev) = previous else {
        if !current.health.is_clear() {
            let _ = push(DiffChange::HealthChanged {
                previous: FrameHealth::Clear,
                current: current.health.clone(),
            });
        }
        for el in &current.elements {
            if !push(DiffChange::ElementAdded {
                id: el.id.clone(),
                role: el.role,
                bounds: el.bounds,
            }) {
                break;
            }
        }
        return (changes, truncated);
    };

    if prev.health != current.health
        && !push(DiffChange::HealthChanged {
            previous: prev.health.clone(),
            current: current.health.clone(),
        })
    {
        return (changes, truncated);
    }

    // Greedy spatial/semantic matching so volatile detection IDs (e.g. "t1:N") never shift
    // into fabricated ElementMoved / LabelChanged events when 1 element is inserted or removed.
    let mut pairs: Vec<(usize, usize, f32)> = Vec::new();
    for (p_idx, old) in prev.elements.iter().enumerate() {
        let (ox, oy) = old.bounds.center();
        let old_norm = normalize_diff_label(old.label.as_deref());
        let old_volatile = old.id.starts_with("t1:");

        for (c_idx, curr) in current.elements.iter().enumerate() {
            let (cx, cy) = curr.bounds.center();
            let dist = sqrtf((cx - ox) * (cx - ox) + (cy - oy) * (cy - oy));
            let iou = old.bounds.iou(&curr.bounds);
            let curr_norm = normalize_diff_label(curr.label.as_deref());

            let same_stable_id = !old_volatile && !curr.id.starts_with("t1:") && old.id == curr.id;
            let same_label_near = !old_norm.is_empty() && old_norm == curr_norm && dist <= 120.0;
            let spatial_overlap = iou >= 0.45 && roles_compatible(old.role, curr.role);

            if !same_stable_id && !same_label_near && !spatial_overlap {
                continue;
            }

            let mut score = 0.0_f32;
            if same_stable_id {
                score += 10.0;
            }
            if same_label_near {
                score += 5.0 - (dist / 120.0).min(1.0);
            }
            if spatial_overlap {
                score += 2.0 + iou;
                if !old_norm.is_empty() && old_norm == curr_norm {
                    score += 1.5;
                }
            }
            if old.role == curr.role {
                score += 0.25;
            }
            pairs.push((p_idx, c_idx, score));
        }
    }

    pairs.sort_by(|a, b| {
        b.2.total_cmp(&a.2)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    });

    let mut prev_matched = vec![false; prev.elements.len()];
    let mut curr_matched: Vec<Option<usize>> = vec![None; current.elements.len()];
    for (p_idx, c_idx, _) in pairs {
        if !prev_matched[p_idx] && curr_matched[c_idx].is_none() {
            prev_matched[p_idx] = true;
            curr_matched[c_idx] = Some(p_idx);
        }
    }

    for (c_idx, el) in current.elements.iter().enumerate() {
        match curr_matched[c_idx] {
            None => {
                if !push(DiffChange::ElementAdded {
                    id: el.id.clone(),
                    role: el.role,
                    bounds: el.bounds,
                }) {
                    return (changes, truncated);
                }
            }
            Some(p_idx) => {
                let old = &prev.elements[p_idx];
                if bounds_moved(&old.bounds, &el.bounds)
                    && !push(DiffChange::ElementMoved {
                        id: el.id.clone(),
                        from: old.bounds,
                        to: el.bounds,
                    })
                {
                    return (changes, truncated);
                }
                if old.label != el.label
                    && !push(DiffChange::LabelChanged {
                        id: el.id.clone(),
                        previous: old.label.clone(),
                        current: el.label.clone(),
                    })
                {
                    return (changes, truncated);
                }
            }
        }
    }

    for (p_idx, old) in prev.elements.iter().enumerate() {
        if !prev_matched[p_idx] && !push(DiffChange::ElementRemoved { id: old.id.clone() }) {
            return (changes, truncated);
        }
    }

    (changes, truncated)
}

fn normalize_diff_label(label: Option<&str>) -> String {
    let Some(raw) = label else {
        return String::new();
    };
    raw.trim().chars().flat_map(char::to_lowercase).collect()
}

#[inline]
fn roles_compatible(a: ElementRole, b: ElementRole) -> bool {
    if a == b {
        return true;
    }
    let interactive = |r: ElementRole| {
        matches!(
            r,
            ElementRole::Button
                | ElementRole::Icon
                | ElementRole::TextBox
                | ElementRole::Toggle
                | ElementRole::Checkbox
                | ElementRole::Radio
                | ElementRole::Dropdown
                | ElementRole::Slider
        )
    };
    interactive(a) && interactive(b)
}

#[inline]
fn bounds_moved(a: &BoundingBox, b: &BoundingBox) -> bool {
    fabsf(a.x - b.x) > 0.5
        || fabsf(a.y - b.y) > 0.5
        || fabsf(a.width - b.width) > 0.5
        || fabsf(a.height - b.height) > 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::TierLevel;
    use alloc::vec;

    fn make_elem(id: &str, label: Option<&str>, x: f32, y: f32) -> UiElement {
        let bounds = BoundingBox::new(x, y, 40.0, 40.0).unwrap();
        UiElement {
            id: String::from(id),
            role: ElementRole::Icon,
            label: label.map(String::from),
            bounds,
            safe_point: bounds.safe_interior_point(4.0),
            calibrated: None,
            confidence: 0.9,
            provenance: TierLevel::T0Memory,
            state: None,
            parts: Vec::new(),
            group: None,
            region: None,
        }
    }

    #[test]
    fn session_store_revisions_staleness_and_conditional_read() {
        let mut store = SessionStore::new("sess-1", 1, 16).unwrap();
        assert_eq!(store.read(None, 1000, 5000).status, ReadStatus::Unavailable);

        let e1 = store
            .publish(
                640,
                480,
                FrameHealth::Clear,
                vec![make_elem("chrome", Some("Chrome"), 20.0, 20.0)],
                vec![],
                1000,
            )
            .unwrap();
        assert_eq!(e1.revision.sequence, 1);

        let fresh = store.read(None, 2500, 5000);
        assert_eq!(fresh.status, ReadStatus::Changed);
        assert_eq!(fresh.age_ms, Some(1500));

        let unchanged = store.read(Some(1), 2500, 5000);
        assert_eq!(unchanged.status, ReadStatus::Unchanged);
        assert!(unchanged.observation.is_none());

        let stale = store.read(Some(1), 7000, 5000);
        assert_eq!(stale.status, ReadStatus::Stale);
        assert_eq!(stale.age_ms, Some(6000));
    }

    #[test]
    fn diff_journal_tracks_add_move_label_remove_health_gap_and_epoch() {
        let mut store = SessionStore::new("sess-1", 1, 2).unwrap();

        store
            .publish(
                640,
                480,
                FrameHealth::Clear,
                vec![make_elem("chrome", Some("Chrome"), 20.0, 20.0)],
                vec![],
                100,
            )
            .unwrap();
        store
            .publish(
                640,
                480,
                FrameHealth::Clear,
                vec![make_elem("chrome", Some("Google Chrome"), 140.0, 80.0)],
                vec![],
                200,
            )
            .unwrap();

        let batch = store.replay(
            Some(Cursor {
                epoch: 1,
                sequence: 1,
            }),
            10,
        );
        assert_eq!(batch.status, ReplayStatus::Replay);
        assert_eq!(batch.events.len(), 1);
        let changes = &batch.events[0].changes;
        assert!(changes
            .iter()
            .any(|c| matches!(c, DiffChange::ElementMoved { id, .. } if id == "chrome")));
        assert!(changes
            .iter()
            .any(|c| matches!(c, DiffChange::LabelChanged { id, .. } if id == "chrome")));

        // Push 2 more events into capacity-2 ring buffer -> evicts seq 1 and 2.
        store
            .publish(
                640,
                480,
                FrameHealth::MotionBlur { score: 0.8 },
                vec![],
                vec![],
                300,
            )
            .unwrap();
        store
            .publish(640, 480, FrameHealth::Clear, vec![], vec![], 400)
            .unwrap();

        // Both cursor=1 and cursor=None must report Gap (no silent history loss!).
        assert_eq!(
            store
                .replay(
                    Some(Cursor {
                        epoch: 1,
                        sequence: 1
                    }),
                    10
                )
                .status,
            ReplayStatus::Gap
        );
        assert_eq!(store.replay(None, 10).status, ReplayStatus::Gap);

        // Sequence 3..4 replay cleanly from cursor=2.
        let ok = store.replay(
            Some(Cursor {
                epoch: 1,
                sequence: 2,
            }),
            10,
        );
        assert_eq!(ok.status, ReplayStatus::Replay);
        assert_eq!(ok.events.len(), 2);
        assert!(ok.events[0]
            .changes
            .iter()
            .any(|c| matches!(c, DiffChange::ElementRemoved { id } if id == "chrome")));
        assert!(ok.events[0]
            .changes
            .iter()
            .any(|c| matches!(c, DiffChange::HealthChanged { .. })));

        // Epoch change detected explicitly.
        store.advance_epoch().unwrap();
        let epoch_batch = store.replay(
            Some(Cursor {
                epoch: 1,
                sequence: 4,
            }),
            10,
        );
        assert_eq!(epoch_batch.status, ReplayStatus::EpochChanged);
        assert_eq!(
            epoch_batch.latest_cursor,
            Cursor {
                epoch: 2,
                sequence: 0
            }
        );
    }

    #[test]
    fn spatial_semantic_diff_does_not_fabricate_moves_on_volatile_id_shift() {
        let mut store = SessionStore::new("sess-shift", 1, 16).unwrap();

        // Frame 1: two buttons with volatile t1:0, t1:1 IDs.
        store
            .publish(
                640,
                480,
                FrameHealth::Clear,
                vec![
                    make_elem("t1:0", Some("Save"), 40.0, 40.0),
                    make_elem("t1:1", Some("Cancel"), 160.0, 40.0),
                ],
                vec![],
                100,
            )
            .unwrap();

        // Frame 2: new "Help" button inserted at index 0, shifting IDs to t1:0, t1:1, t1:2.
        store
            .publish(
                640,
                480,
                FrameHealth::Clear,
                vec![
                    make_elem("t1:0", Some("Help"), 280.0, 40.0),
                    make_elem("t1:1", Some("Save"), 40.0, 40.0),
                    make_elem("t1:2", Some("Cancel"), 160.0, 40.0),
                ],
                vec![],
                200,
            )
            .unwrap();

        let batch = store.replay(
            Some(Cursor {
                epoch: 1,
                sequence: 1,
            }),
            10,
        );
        assert_eq!(batch.events.len(), 1);
        let changes = &batch.events[0].changes;
        assert_eq!(
            changes.len(),
            1,
            "expected only 1 ElementAdded, got {changes:?}"
        );
        assert!(matches!(
            &changes[0],
            DiffChange::ElementAdded { id, bounds, .. }
                if id == "t1:0" && (bounds.x - 280.0).abs() < 1e-3
        ));
    }
}
