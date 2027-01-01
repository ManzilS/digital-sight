use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use serde::{Deserialize, Serialize};

use crate::math::{ceilf, floorf};

#[derive(Debug, Clone, PartialEq)]
pub enum CoreError {
    InvalidArgument(&'static str),
    InvalidBounds(&'static str),
    InvalidFrame(&'static str),
    SingularHomography,
    ProjectionOutOfDomain,
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArgument(msg) => write!(f, "invalid argument: {msg}"),
            Self::InvalidBounds(msg) => write!(f, "invalid bounds: {msg}"),
            Self::InvalidFrame(msg) => write!(f, "invalid frame: {msg}"),
            Self::SingularHomography => write!(f, "homography quad is singular or collinear"),
            Self::ProjectionOutOfDomain => write!(f, "homography projection denominator near zero"),
        }
    }
}

impl core::error::Error for CoreError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRevision {
    pub session_id: String,
    pub epoch: u64,
    pub sequence: u64,
    pub timestamp_ms: u64,
}

impl SessionRevision {
    pub fn new(
        session_id: impl Into<String>,
        epoch: u64,
        sequence: u64,
        timestamp_ms: u64,
    ) -> Result<Self, CoreError> {
        let session_id = session_id.into();
        if session_id.trim().is_empty() {
            return Err(CoreError::InvalidArgument("session_id cannot be empty"));
        }
        if epoch == 0 {
            return Err(CoreError::InvalidArgument("epoch must be positive"));
        }
        Ok(Self {
            session_id,
            epoch,
            sequence,
            timestamp_ms,
        })
    }

    pub fn is_valid(&self) -> bool {
        !self.session_id.trim().is_empty() && self.epoch > 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoordinateSpace {
    RawFramePixels,
    CalibratedPlaneMm,
    CalibratedTargetPixels,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SafePoint {
    pub x: f32,
    pub y: f32,
    pub edge_margin_px: f32,
}

impl SafePoint {
    pub fn new(x: f32, y: f32, edge_margin_px: f32) -> Result<Self, CoreError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(CoreError::InvalidBounds(
                "safe point coordinates must be finite",
            ));
        }
        if !edge_margin_px.is_finite() || edge_margin_px < 0.0 {
            return Err(CoreError::InvalidBounds(
                "safe point edge margin must be finite and non-negative",
            ));
        }
        Ok(Self {
            x,
            y,
            edge_margin_px,
        })
    }

    pub fn is_valid(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.edge_margin_px.is_finite()
            && self.edge_margin_px >= 0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BoundingBox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl BoundingBox {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Result<Self, CoreError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(CoreError::InvalidBounds("box origin must be finite"));
        }
        if !width.is_finite() || width <= 0.0 || !height.is_finite() || height <= 0.0 {
            return Err(CoreError::InvalidBounds(
                "box width and height must be finite and positive",
            ));
        }
        if !(x + width).is_finite() || !(y + height).is_finite() {
            return Err(CoreError::InvalidBounds(
                "box right/bottom edge must be finite",
            ));
        }
        Ok(Self {
            x,
            y,
            width,
            height,
        })
    }

    #[inline]
    pub fn is_valid(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.width > 0.0
            && self.height > 0.0
            && (self.x + self.width).is_finite()
            && (self.y + self.height).is_finite()
    }

    #[inline]
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    #[inline]
    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    #[inline]
    pub fn area(&self) -> f32 {
        if !self.is_valid() {
            return 0.0;
        }
        self.width * self.height
    }

    #[inline]
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.width * 0.5, self.y + self.height * 0.5)
    }

    #[inline]
    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.is_valid()
            && x.is_finite()
            && y.is_finite()
            && x >= self.x
            && x < self.right()
            && y >= self.y
            && y < self.bottom()
    }

    pub fn intersection(&self, other: &Self) -> Option<Self> {
        if !self.is_valid() || !other.is_valid() {
            return None;
        }
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        let width = right - left;
        let height = bottom - top;
        if width > 0.0 && height > 0.0 {
            Self::new(left, top, width, height).ok()
        } else {
            None
        }
    }

    pub fn iou(&self, other: &Self) -> f32 {
        let Some(inter) = self.intersection(other) else {
            return 0.0;
        };
        let inter_area = inter.area();
        let union_area = self.area() + other.area() - inter_area;
        if union_area <= 0.0 || !union_area.is_finite() {
            0.0
        } else {
            (inter_area / union_area).clamp(0.0, 1.0)
        }
    }

    pub fn union(&self, other: &Self) -> Self {
        let left = self.x.min(other.x);
        let top = self.y.min(other.y);
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Self {
            x: left,
            y: top,
            width: (right - left).max(1.0),
            height: (bottom - top).max(1.0),
        }
    }

    pub fn clamp_to_frame(&self, frame_width: u32, frame_height: u32) -> Option<Self> {
        if !self.is_valid() || frame_width == 0 || frame_height == 0 {
            return None;
        }
        let fw = frame_width as f32;
        let fh = frame_height as f32;
        let left = floorf(self.x).clamp(0.0, fw);
        let top = floorf(self.y).clamp(0.0, fh);
        let right = ceilf(self.right()).clamp(0.0, fw);
        let bottom = ceilf(self.bottom()).clamp(0.0, fh);
        let width = right - left;
        let height = bottom - top;
        if width > 0.0 && height > 0.0 {
            Self::new(left, top, width, height).ok()
        } else {
            None
        }
    }

    pub fn safe_interior_point(&self, min_margin_px: f32) -> Option<SafePoint> {
        if !self.is_valid() || !min_margin_px.is_finite() || min_margin_px < 0.0 {
            return None;
        }
        let margin = (self.width * 0.5).min(self.height * 0.5);
        if margin < min_margin_px {
            return None;
        }
        let (cx, cy) = self.center();
        if !self.contains(cx, cy) {
            return None;
        }
        SafePoint::new(cx, cy, margin).ok()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CalibratedTarget {
    pub target_x: f32,
    pub target_y: f32,
    pub space: CoordinateSpace,
    pub reprojection_error: f32,
    pub transform_version: u64,
    #[serde(default)]
    pub calibrated_bounds: Option<BoundingBox>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ElementRole {
    Button,
    Icon,
    TextBox,
    Toggle,
    Checkbox,
    Radio,
    Dropdown,
    Slider,
    TextLabel,
    Container,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElementState {
    pub enabled: bool,
    pub checked: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TierLevel {
    T0Memory = 0,
    T0Classical = 1,
    T1Onnx = 2,
    T2Vlm = 3,
}

impl TierLevel {
    #[inline]
    pub fn tier_number(self) -> u8 {
        match self {
            Self::T0Memory | Self::T0Classical => 0,
            Self::T1Onnx => 1,
            Self::T2Vlm => 2,
        }
    }
}

/// What a piece of an element is: the picture, the text, or the clickable control itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PartKind {
    Icon,
    Text,
    Control,
}

/// One visible piece of an element, with its own box. A desktop shortcut has an Icon part
/// (open or drag it) and a Text part (its caption, which is where you click to rename it).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElementPart {
    pub kind: PartKind,
    #[serde(default)]
    pub label: Option<String>,
    pub bounds: BoundingBox,
    #[serde(default)]
    pub safe_point: Option<SafePoint>,
}

impl ElementPart {
    pub fn new(kind: PartKind, label: Option<String>, bounds: BoundingBox) -> Self {
        let safe_point = bounds
            .safe_interior_point(1.0)
            .or_else(|| bounds.safe_interior_point(0.0));
        Self {
            kind,
            label,
            bounds,
            safe_point,
        }
    }
}

/// A kind of layout set (see `layout::group_elements`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GroupKind {
    /// Minimize, maximize (or restore) and close side by side.
    WindowControls,
    /// Same-size icons in rows and columns, like desktop shortcuts.
    Grid,
    /// Elements in a line left to right: toolbars, menu bars, tab strips.
    Row,
    /// Elements stacked with aligned left edges: sidebars, lists.
    Column,
    /// One line of a table: cells on the same line whose columns line up with the lines above
    /// and below, so a price stays with its flight and an amount with its merchant.
    TableRow,
}

impl GroupKind {
    pub fn slug(self) -> &'static str {
        match self {
            Self::WindowControls => "window-controls",
            Self::Grid => "grid",
            Self::Row => "row",
            Self::Column => "column",
            Self::TableRow => "table-row",
        }
    }
}

/// A set of elements that belong together. `members` are element ids in reading order, and
/// `bounds` covers them all.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElementGroup {
    pub id: String,
    pub kind: GroupKind,
    #[serde(default)]
    pub label: Option<String>,
    pub bounds: BoundingBox,
    pub members: Vec<String>,
}

/// A kind of screen region (see `regions::find_regions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RegionKind {
    /// An application window, found from its minimize / maximize / close buttons.
    Window,
    /// A modal dialog, popup, or context menu.
    Dialog,
    /// A taskbar, phone navigation bar or status bar.
    SystemBar,
}

impl RegionKind {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::Dialog => "dialog",
            Self::SystemBar => "system-bar",
        }
    }
}

/// An area of the screen elements can be in: a window or a system bar. `label` is the window's
/// title, or the bar's name ("taskbar", "status bar", "navigation bar").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Region {
    pub id: String,
    pub kind: RegionKind,
    #[serde(default)]
    pub label: Option<String>,
    pub bounds: BoundingBox,
    /// A dialog with the page dimmed behind it: nothing outside it can be reached until it is answered.
    #[serde(default)]
    pub dims_page: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiElement {
    pub id: String,
    pub role: ElementRole,
    pub label: Option<String>,
    pub bounds: BoundingBox,
    pub safe_point: Option<SafePoint>,
    pub calibrated: Option<CalibratedTarget>,
    pub confidence: f32,
    pub provenance: TierLevel,
    #[serde(default)]
    pub state: Option<ElementState>,
    /// The pieces this element is made of, when it has more than one (an icon and its caption,
    /// a control and the label beside it). Empty for simple elements. `bounds` stays the
    /// element's main clickable box.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<ElementPart>,
    /// Id of the layout group this element belongs to (see `ObservationEnvelope::groups`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Id of the region (window or system bar) this element is in (see
    /// `ObservationEnvelope::regions`). None for elements on the desktop or a plain page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
}

impl UiElement {
    pub fn part(&self, kind: PartKind) -> Option<&ElementPart> {
        self.parts.iter().find(|p| p.kind == kind)
    }

    /// Points the element at one of its parts: `bounds` and `safe_point` become the part's.
    /// Returns false (and changes nothing) if the element has no such part. Any calibrated
    /// target is cleared, since it was computed for the old point.
    pub fn focus_part(&mut self, kind: PartKind) -> bool {
        let Some(part) = self.part(kind).cloned() else {
            return false;
        };
        self.bounds = part.bounds;
        self.safe_point = part.safe_point;
        self.calibrated = None;
        true
    }

    pub fn validate(&self) -> Result<(), CoreError> {
        if self.id.trim().is_empty() {
            return Err(CoreError::InvalidArgument("element id cannot be empty"));
        }
        if !self.bounds.is_valid() {
            return Err(CoreError::InvalidBounds("element bounds are invalid"));
        }
        if !self.confidence.is_finite() || !(0.0..=1.0).contains(&self.confidence) {
            return Err(CoreError::InvalidArgument(
                "element confidence must be within 0.0..=1.0",
            ));
        }
        if let Some(sp) = self.safe_point {
            if !sp.is_valid() || !self.bounds.contains(sp.x, sp.y) {
                return Err(CoreError::InvalidBounds(
                    "safe point must lie within element bounds",
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FrameHealth {
    Clear,
    MotionBlur { score: f32 },
    Occluded { coverage: f32, region: BoundingBox },
    GlareOrDark { ratio: f32 },
}

impl FrameHealth {
    #[inline]
    pub fn is_clear(&self) -> bool {
        matches!(self, Self::Clear)
    }

    #[inline]
    pub fn is_unstable(&self) -> bool {
        !self.is_clear()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObservationEnvelope {
    pub revision: SessionRevision,
    pub frame_width: u32,
    pub frame_height: u32,
    pub health: FrameHealth,
    pub elements: Vec<UiElement>,
    pub dirty_regions: Vec<BoundingBox>,
    /// Layout groups found among `elements`; each member's `group` names its group.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<ElementGroup>,
    /// Windows and system bars; each element's `region` names the one it's in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<Region>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryRequest {
    pub target: String,
    pub role_hint: Option<ElementRole>,
    pub min_confidence: f32,
    pub max_tier: u8,
    /// Ask for one part of the element (for example `Text` to rename a shortcut). Candidates
    /// that have that part come back with its box and point; others are unchanged.
    #[serde(default)]
    pub part: Option<PartKind>,
}

impl QueryRequest {
    pub fn new(
        target: impl Into<String>,
        role_hint: Option<ElementRole>,
        min_confidence: f32,
        max_tier: u8,
    ) -> Result<Self, CoreError> {
        let target = target.into();
        if target.trim().is_empty() {
            return Err(CoreError::InvalidArgument("query target cannot be empty"));
        }
        if !min_confidence.is_finite() || !(0.0..=1.0).contains(&min_confidence) {
            return Err(CoreError::InvalidArgument(
                "min_confidence must be in 0.0..=1.0",
            ));
        }
        if max_tier > 2 {
            return Err(CoreError::InvalidArgument("max_tier must be 0, 1, or 2"));
        }
        Ok(Self {
            target,
            role_hint,
            min_confidence,
            max_tier,
            part: None,
        })
    }

    pub fn with_part(mut self, part: Option<PartKind>) -> Self {
        self.part = part;
        self
    }

    pub fn validate(&self) -> Result<(), CoreError> {
        if self.target.trim().is_empty() {
            return Err(CoreError::InvalidArgument("query target cannot be empty"));
        }
        if !self.min_confidence.is_finite() || !(0.0..=1.0).contains(&self.min_confidence) {
            return Err(CoreError::InvalidArgument(
                "min_confidence must be in 0.0..=1.0",
            ));
        }
        if self.max_tier > 2 {
            return Err(CoreError::InvalidArgument("max_tier must be 0, 1, or 2"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QueryStatus {
    Found,
    Ambiguous,
    NotObserved,
    FrameUnstable,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryResult {
    pub status: QueryStatus,
    pub revision: SessionRevision,
    pub health: FrameHealth,
    pub candidates: Vec<UiElement>,
    pub tier_used: TierLevel,
    pub route_trace: Vec<String>,
    pub latency_us: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawFrameView<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba: &'a [u8],
}

impl<'a> RawFrameView<'a> {
    pub fn new(width: u32, height: u32, rgba: &'a [u8]) -> Result<Self, CoreError> {
        if width == 0 || height == 0 {
            return Err(CoreError::InvalidFrame(
                "frame width and height must be positive",
            ));
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or(CoreError::InvalidFrame("frame dimensions overflow"))?;
        if rgba.len() != expected {
            return Err(CoreError::InvalidFrame(
                "rgba buffer length does not match width * height * 4",
            ));
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    #[inline]
    pub fn rgba_at(&self, x: u32, y: u32) -> [u8; 4] {
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        [
            self.rgba[idx],
            self.rgba[idx + 1],
            self.rgba[idx + 2],
            self.rgba[idx + 3],
        ]
    }

    #[inline]
    pub fn luma_at(&self, x: u32, y: u32) -> f32 {
        let [r, g, b, _] = self.rgba_at(x, y);
        0.299 * (r as f32) + 0.587 * (g as f32) + 0.114 * (b as f32)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub timestamp_ms: u64,
}

impl RawFrame {
    pub fn new(
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        timestamp_ms: u64,
    ) -> Result<Self, CoreError> {
        let _ = RawFrameView::new(width, height, &rgba)?;
        Ok(Self {
            width,
            height,
            rgba,
            timestamp_ms,
        })
    }

    pub fn solid(width: u32, height: u32, rgba_pixel: [u8; 4], timestamp_ms: u64) -> Self {
        let count = (width as usize) * (height as usize);
        let mut rgba = Vec::with_capacity(count * 4);
        for _ in 0..count {
            rgba.extend_from_slice(&rgba_pixel);
        }
        Self {
            width,
            height,
            rgba,
            timestamp_ms,
        }
    }

    pub fn as_view(&self) -> RawFrameView<'_> {
        RawFrameView {
            width: self.width,
            height: self.height,
            rgba: &self.rgba,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn bounding_box_math_and_safe_point() {
        let a = BoundingBox::new(10.0, 20.0, 100.0, 40.0).unwrap();
        let b = BoundingBox::new(60.0, 20.0, 100.0, 40.0).unwrap();

        assert_eq!(a.right(), 110.0);
        assert_eq!(a.bottom(), 60.0);
        assert_eq!(a.area(), 4000.0);
        assert_eq!(a.center(), (60.0, 40.0));
        assert!(a.contains(10.0, 20.0));
        assert!(!a.contains(110.0, 20.0));

        let inter = a.intersection(&b).unwrap();
        assert_eq!(inter, BoundingBox::new(60.0, 20.0, 50.0, 40.0).unwrap());
        let expected_iou = 2000.0 / 6000.0;
        assert!((a.iou(&b) - expected_iou).abs() < 1e-5);

        let sp = a.safe_interior_point(4.0).unwrap();
        assert_eq!(sp.x, 60.0);
        assert_eq!(sp.y, 40.0);
        assert_eq!(sp.edge_margin_px, 20.0);
        assert!(a.safe_interior_point(25.0).is_none());
    }

    #[test]
    fn rejects_invalid_bounds_and_frames() {
        assert!(BoundingBox::new(0.0, 0.0, 0.0, 10.0).is_err());
        assert!(BoundingBox::new(f32::NAN, 0.0, 10.0, 10.0).is_err());
        assert!(BoundingBox::new(f32::MAX, 0.0, f32::MAX, 10.0).is_err());
        assert!(RawFrameView::new(0, 10, &[]).is_err());
        assert!(RawFrameView::new(2, 2, &[0u8; 12]).is_err());
        assert!(QueryRequest::new("  ", None, 0.8, 2).is_err());
        assert!(QueryRequest::new("Save", None, 1.2, 2).is_err());
        assert!(QueryRequest::new("Save", None, 0.8, 3).is_err());
    }

    #[test]
    fn contracts_round_trip_serde_json() {
        let rev = SessionRevision::new("sess-1", 1, 7, 1_700_000_000).unwrap();
        let bounds = BoundingBox::new(12.0, 24.0, 80.0, 32.0).unwrap();
        let elem = UiElement {
            id: String::from("el-1"),
            role: ElementRole::Button,
            label: Some(String::from("Save")),
            bounds,
            safe_point: bounds.safe_interior_point(4.0),
            calibrated: Some(CalibratedTarget {
                target_x: 42.5,
                target_y: 18.25,
                space: CoordinateSpace::CalibratedPlaneMm,
                reprojection_error: 0.12,
                transform_version: 3,
                calibrated_bounds: Some(BoundingBox::new(30.0, 10.0, 25.0, 16.5).unwrap()),
            }),
            confidence: 0.94,
            provenance: TierLevel::T0Memory,
            state: Some(ElementState {
                enabled: true,
                checked: None,
            }),
            parts: Vec::new(),
            group: None,
            region: None,
        };
        elem.validate().unwrap();

        let env = ObservationEnvelope {
            revision: rev.clone(),
            frame_width: 640,
            frame_height: 480,
            health: FrameHealth::Clear,
            elements: vec![elem],
            dirty_regions: vec![bounds],
            groups: Vec::new(),
            regions: Vec::new(),
        };
        let json = serde_json::to_string(&env).unwrap();
        let decoded: ObservationEnvelope = serde_json::from_str(&json).unwrap();
        assert_eq!(env, decoded);
    }
}
