//! What the agent sends the hand, and what it gets back.

use serde::{Deserialize, Serialize};
use sight_core::{BoundingBox, PartKind, SessionRevision, UiElement};

/// What to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Click,
    DoubleClick,
    RightClick,
    /// Type `text`. With a target, the hand clicks the target first to focus it.
    Type,
    /// Press `keys`, like `"enter"` or `"ctrl+a"`.
    Key,
    /// Scroll by `scroll` notches (positive is up) over the target, or where the cursor is.
    Scroll,
}

impl ActionKind {
    pub fn is_click(self) -> bool {
        matches!(self, Self::Click | Self::DoubleClick | Self::RightClick)
    }
}

/// An observation's place in the eye's history: `(epoch, sequence)` from its revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevRef {
    pub epoch: u64,
    pub sequence: u64,
}

impl From<&SessionRevision> for RevRef {
    fn from(rev: &SessionRevision) -> Self {
        Self {
            epoch: rev.epoch,
            sequence: rev.sequence,
        }
    }
}

/// Which element to act on, as the agent saw it. Give the `id` and `rev` from the observation
/// the agent read, and the `label` so the hand can find the element again if the screen moved.
/// A target with only a `label` is looked up fresh.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TargetRef {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub rev: Option<RevRef>,
    /// Region id (a window) the element must be in when the hand has to look it up again.
    #[serde(default)]
    pub region: Option<String>,
    /// Aim at one part of the element, like the `Text` caption of a desktop shortcut.
    #[serde(default)]
    pub part: Option<PartKind>,
    /// Where the element was when the agent saw it. If the label now matches more than one
    /// element, the one still at this place is used.
    #[serde(default)]
    pub bounds: Option<BoundingBox>,
}

/// How the hand decides the step worked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Expect {
    /// Something on screen changes (elements added, removed, moved or relabeled).
    Change,
    /// Don't check; return once the input is sent.
    None,
    /// An element whose label contains this text shows up.
    LabelAppears(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActRequest {
    #[serde(rename = "do")]
    pub action: ActionKind,
    #[serde(default)]
    pub target: Option<TargetRef>,
    /// For `type`.
    #[serde(default)]
    pub text: Option<String>,
    /// For `key`.
    #[serde(default)]
    pub keys: Option<String>,
    /// For `scroll`: notches, positive is up.
    #[serde(default)]
    pub scroll: Option<i32>,
    /// Default: `change` for clicks, `none` for the rest.
    #[serde(default)]
    pub expect: Option<Expect>,
    /// How long to wait for a stable frame before acting, and separately how long to wait for
    /// the expected result after. Default 3000, at most 30000.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// The id from an earlier `NeedsUser` answer, after a person approved it at the hand.
    #[serde(default)]
    pub approval_id: Option<String>,
    /// Only send input while the window in front has this in its title (case ignored). Checked
    /// before every input of the step. Adds to the hand's own `HAND_WINDOW`, if set.
    #[serde(default)]
    pub window: Option<String>,
}

impl ActRequest {
    pub fn expect(&self) -> Expect {
        self.expect.clone().unwrap_or(if self.action.is_click() {
            Expect::Change
        } else {
            Expect::None
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActStatus {
    /// The input was sent and the expected result showed up.
    Done,
    /// The input was sent but nothing changed in time.
    NoEffect,
    /// The target isn't on screen any more.
    TargetLost,
    /// More than one element matches; see `candidates`. Nothing was sent.
    Ambiguous,
    /// The frame never settled (blur, glare, something in front). Nothing was sent.
    FrameUnstable,
    /// A person has to approve this step at the hand. Nothing was sent; retry with `approval_id`.
    NeedsUser,
    /// The target was named only by id, and the screen changed since that observation.
    Stale,
    /// The hand won't do this (a malformed step, or typing into a password field).
    Rejected,
    /// The eye or the input backend failed.
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeSummary {
    pub added: usize,
    pub removed: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActResult {
    pub status: ActStatus,
    pub detail: String,
    /// Where the input went, in the input backend's coordinates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub point: Option<Point>,
    /// The element acted on, as the eye saw it just before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub element: Option<UiElement>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub candidates: Vec<UiElement>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<RevRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<RevRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<ChangeSummary>,
    /// Where pixels changed after the step (eye frame pixels), leaving out spots that were
    /// already changing before it.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub changed_areas: Vec<BoundingBox>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
    /// True when the screen was already changing near the target before the step, so a
    /// `Done` from `expect: change` may not be this step's doing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub uncertain: bool,
    /// True when the only pixels that changed are on the target itself: a pressed look, a
    /// highlight, or a real result like a checkbox tick. The hand can't tell which.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub target_only: bool,
    /// True when the backend only recorded the input and sent nothing.
    pub dry_run: bool,
    pub elapsed_ms: u64,
}

impl ActResult {
    pub fn new(status: ActStatus, detail: impl Into<String>) -> Self {
        Self {
            status,
            detail: detail.into(),
            point: None,
            element: None,
            candidates: Vec::new(),
            before: None,
            after: None,
            changes: None,
            changed_areas: Vec::new(),
            approval_id: None,
            uncertain: false,
            target_only: false,
            dry_run: false,
            elapsed_ms: 0,
        }
    }
}
