//! Shared kit for the hand tests: a scripted fake eye, reacting backends and builders.
#![allow(dead_code, unused_imports)]

pub use std::sync::{Arc, Mutex};
pub use std::time::Duration;

pub use sight_core::{
    BoundingBox, CalibratedTarget, CoordinateSpace, ElementRole, FrameHealth, ObservationEnvelope,
    QueryResult, QueryStatus, Region, RegionKind, SafePoint, SessionRevision, TierLevel, UiElement,
};
pub use sight_hand::backend::{BackendError, Button, DryRun, InputAction, InputBackend};
pub use sight_hand::eye::{EyeApi, EyeError, ObserveOutcome, QueryBody};
pub use sight_hand::gates::Approvals;
pub use sight_hand::protocol::{
    ActRequest, ActResult, ActStatus, ActionKind, Expect, Point, RevRef, TargetRef,
};
pub use sight_hand::reflex::{labels_match, Hand, HandConfig};

pub fn el(
    id: &str,
    label: &str,
    role: ElementRole,
    x: f32,
    y: f32,
    region: Option<&str>,
) -> UiElement {
    let bounds = BoundingBox::new(x, y, 100.0, 20.0).unwrap();
    UiElement {
        id: id.into(),
        role,
        label: Some(label.into()),
        bounds,
        safe_point: Some(SafePoint::new(x + 50.0, y + 10.0, 2.0).unwrap()),
        calibrated: None,
        confidence: 0.9,
        provenance: TierLevel::T1Onnx,
        state: None,
        parts: Vec::new(),
        group: None,
        region: region.map(str::to_string),
    }
}

pub fn scene(elements: Vec<UiElement>) -> (Vec<UiElement>, FrameHealth) {
    (elements, FrameHealth::Clear)
}

pub struct Script {
    /// Frames in order. The eye shows `frames[idx]`.
    pub frames: Vec<(Vec<UiElement>, FrameHealth)>,
    pub idx: usize,
    /// Observations served so far, which makes each frame's sequence number.
    pub seq: Vec<u64>,
    pub queries: usize,
    /// Each observe moves on one frame until this index: a screen changing on its own.
    pub auto_until: usize,
    pub regions: Vec<Region>,
    /// Dirty regions reported with frame `i` (vs the frame before it). `None`: worked out from
    /// which elements differ from the frame before, like pixels would.
    pub dirty: Vec<Option<Vec<BoundingBox>>>,
    /// Observe calls so far.
    pub observe_calls: usize,
    /// From this observe call on (0-based), the eye is unreachable.
    pub fail_observe_from: Option<usize>,
    /// Every query fails (eye unreachable).
    pub fail_query: bool,
    /// Override the status of every query answer.
    pub query_status: Option<QueryStatus>,
    /// Last query sent to the eye.
    pub last_query: Option<QueryBody>,
    /// Report this frame width/height.
    pub frame_size: (u32, u32),
}

#[derive(Clone)]
pub struct FakeEye(pub Arc<Mutex<Script>>);

impl FakeEye {
    pub fn new(frames: Vec<(Vec<UiElement>, FrameHealth)>) -> Self {
        let n = frames.len();
        Self(Arc::new(Mutex::new(Script {
            frames,
            idx: 0,
            seq: (1..=n as u64).collect(),
            queries: 0,
            auto_until: 0,
            regions: Vec::new(),
            dirty: vec![None; n],
            observe_calls: 0,
            fail_observe_from: None,
            fail_query: false,
            query_status: None,
            last_query: None,
            frame_size: (1920, 1080),
        })))
    }

    /// Show the next frame (called when input lands, or by a test).
    pub fn advance(&self) {
        let mut s = self.0.lock().unwrap();
        if s.idx + 1 < s.frames.len() {
            s.idx += 1;
        }
    }

    pub fn queries(&self) -> usize {
        self.0.lock().unwrap().queries
    }

    pub fn envelope(s: &Script) -> ObservationEnvelope {
        let (elements, health) = s.frames[s.idx].clone();
        ObservationEnvelope {
            revision: SessionRevision {
                session_id: "s".into(),
                epoch: 1,
                sequence: s.seq[s.idx],
                timestamp_ms: 0,
            },
            frame_width: s.frame_size.0,
            frame_height: s.frame_size.1,
            health,
            elements,
            dirty_regions: s.dirty[s.idx].clone().unwrap_or_else(|| {
                if s.idx == 0 {
                    return Vec::new();
                }
                let (prev, cur) = (&s.frames[s.idx - 1].0, &s.frames[s.idx].0);
                let same =
                    |a: &UiElement, b: &UiElement| a.label == b.label && a.bounds == b.bounds;
                cur.iter()
                    .filter(|e| !prev.iter().any(|p| same(p, e)))
                    .chain(prev.iter().filter(|p| !cur.iter().any(|e| same(p, e))))
                    .map(|e| e.bounds)
                    .collect()
            }),
            groups: Vec::new(),
            regions: s.regions.clone(),
        }
    }
}

impl EyeApi for FakeEye {
    fn observe(&self, since: Option<RevRef>) -> Result<ObserveOutcome, EyeError> {
        let mut s = self.0.lock().unwrap();
        let call = s.observe_calls;
        s.observe_calls += 1;
        if s.fail_observe_from.is_some_and(|n| call >= n) {
            return Err(EyeError::Transport("connection refused (fake)".into()));
        }
        let env = Self::envelope(&s);
        if s.idx < s.auto_until {
            s.idx += 1;
        }
        if since
            == Some(RevRef {
                epoch: 1,
                sequence: env.revision.sequence,
            })
        {
            return Ok(ObserveOutcome::Unchanged);
        }
        Ok(ObserveOutcome::Changed(Box::new(env)))
    }

    fn query(&self, body: &QueryBody) -> Result<QueryResult, EyeError> {
        let mut s = self.0.lock().unwrap();
        s.queries += 1;
        s.last_query = Some(body.clone());
        if s.fail_query {
            return Err(EyeError::Status(503, "/query (fake)".into()));
        }
        let env = Self::envelope(&s);
        let mut candidates: Vec<UiElement> = env
            .elements
            .iter()
            .filter(|e| labels_match(e.label.as_deref(), &body.target))
            .cloned()
            .collect();
        if let Some(role) = body.role_hint {
            let role_matched: Vec<UiElement> = candidates
                .iter()
                .filter(|e| e.role == role)
                .cloned()
                .collect();
            if !role_matched.is_empty() {
                candidates = role_matched;
            }
        }
        let status = s.query_status.unwrap_or(match candidates.len() {
            0 => QueryStatus::NotObserved,
            1 => QueryStatus::Found,
            _ => QueryStatus::Ambiguous,
        });
        Ok(QueryResult {
            status,
            revision: env.revision,
            health: env.health,
            candidates,
            tier_used: TierLevel::T1Onnx,
            route_trace: Vec::new(),
            latency_us: 0,
        })
    }

    fn describe(&self) -> String {
        "fake".into()
    }
}

/// A dry-run backend that also moves the fake eye to its next frame, like a real click would.
pub struct Reacting {
    pub inner: DryRun,
    pub eye: FakeEye,
    /// Also move on to the next frame when the pointer only moves (a hover effect).
    pub on_move: bool,
}

impl InputBackend for Reacting {
    fn name(&self) -> &'static str {
        "reacting"
    }
    fn is_dry_run(&self) -> bool {
        true
    }
    fn send(&mut self, action: &InputAction) -> Result<(), BackendError> {
        self.inner.send(action)?;
        if self.on_move || !matches!(action, InputAction::Move { .. }) {
            self.eye.advance();
        }
        Ok(())
    }
}

/// Input sent, leaving out pointer moves.
pub fn sent(log: &DryRun) -> Vec<InputAction> {
    log.recorded()
        .into_iter()
        .filter(|a| !matches!(a, InputAction::Move { .. }))
        .collect()
}

pub fn fast_cfg() -> HandConfig {
    HandConfig {
        poll_interval: Duration::from_millis(5),
        focus_delay: Duration::from_millis(0),
        default_timeout: Duration::from_millis(200),
        hover_settle: Duration::from_millis(0),
        ..HandConfig::default()
    }
}

pub fn hand(eye: &FakeEye, react: bool) -> (Hand, DryRun, Arc<Approvals>) {
    let log = DryRun::quiet();
    let backend: Box<dyn InputBackend> = if react {
        Box::new(Reacting {
            inner: log.clone(),
            eye: eye.clone(),
            on_move: false,
        })
    } else {
        Box::new(log.clone())
    };
    let approvals = Arc::new(Approvals::new(Duration::from_secs(60), false));
    let h = Hand::new(
        Box::new(eye.clone()),
        backend,
        Arc::clone(&approvals),
        fast_cfg(),
    );
    (h, log, approvals)
}

pub fn click(id: &str, label: &str) -> ActRequest {
    ActRequest {
        action: ActionKind::Click,
        target: Some(TargetRef {
            id: Some(id.into()),
            label: Some(label.into()),
            rev: Some(RevRef {
                epoch: 1,
                sequence: 1,
            }),
            ..TargetRef::default()
        }),
        to_target: None,
        dx: None,
        dy: None,
        text: None,
        replace: false,
        keys: None,
        scroll: None,
        expect: None,
        timeout_ms: None,
        approval_id: None,
        task_asks_checkout: false,
        window: None,
    }
}

pub fn inbox() -> Vec<UiElement> {
    vec![
        el(
            "t1:1",
            "Compose",
            ElementRole::Button,
            10.0,
            10.0,
            Some("w"),
        ),
        el(
            "t1:2",
            "James Carter | Can't wait for Thursday",
            ElementRole::Container,
            200.0,
            100.0,
            Some("w"),
        ),
        el(
            "t1:3",
            "Amazon | Your order shipped",
            ElementRole::Container,
            200.0,
            130.0,
            Some("w"),
        ),
    ]
}

pub fn window(id: &str, x: f32, y: f32, w: f32, h: f32) -> Region {
    Region {
        id: id.into(),
        kind: RegionKind::Window,
        label: None,
        bounds: BoundingBox::new(x, y, w, h).unwrap(),
        dims_page: false,
    }
}

/// Two windows side by side: the mail window (left) and a chat window (right) that streams.
pub fn two_windows(eye: &FakeEye) {
    let mut s = eye.0.lock().unwrap();
    s.regions = vec![
        window("mail", 0.0, 0.0, 1000.0, 1000.0),
        window("chat", 1200.0, 0.0, 1000.0, 1000.0),
    ];
}

pub fn chat_line(n: usize) -> UiElement {
    el(
        &format!("c{n}"),
        &format!("streamed line {n}"),
        ElementRole::TextLabel,
        1300.0,
        100.0 + 30.0 * n as f32,
        Some("chat"),
    )
}

pub fn mail_screen(chat_lines: usize) -> Vec<UiElement> {
    let mut v = vec![el(
        "t1:1",
        "Compose",
        ElementRole::Button,
        10.0,
        10.0,
        Some("mail"),
    )];
    v.extend((0..chat_lines).map(chat_line));
    v
}

pub fn bb(x: f32, y: f32, w: f32, h: f32) -> BoundingBox {
    BoundingBox::new(x, y, w, h).unwrap()
}

pub fn checkbox_screen() -> Vec<UiElement> {
    vec![el(
        "t1:1",
        "Remember me",
        ElementRole::Checkbox,
        100.0,
        100.0,
        Some("mail"),
    )]
}

pub fn hover_hand(eye: &FakeEye) -> (Hand, DryRun) {
    let log = DryRun::quiet();
    let h = Hand::new(
        Box::new(eye.clone()),
        Box::new(Reacting {
            inner: log.clone(),
            eye: eye.clone(),
            on_move: true,
        }),
        Arc::new(Approvals::new(Duration::from_secs(60), false)),
        fast_cfg(),
    );
    (h, log)
}

/// A backend whose input fails for the action kinds listed (by `InputAction` kind name:
/// "move", "click", "type", "key", "scroll").
pub struct Failing {
    pub log: DryRun,
    pub fail_on: Vec<&'static str>,
}

pub fn kind_of(a: &InputAction) -> &'static str {
    match a {
        InputAction::Move { .. } => "move",
        InputAction::Click { .. } => "click",
        InputAction::Type { .. } => "type",
        InputAction::Key { .. } => "key",
        InputAction::Scroll { .. } => "scroll",
        InputAction::Drag { .. } => "drag",
    }
}

impl InputBackend for Failing {
    fn name(&self) -> &'static str {
        "failing"
    }
    fn is_dry_run(&self) -> bool {
        true
    }
    fn send(&mut self, action: &InputAction) -> Result<(), BackendError> {
        if self.fail_on.contains(&kind_of(action)) {
            return Err(BackendError(format!("{} blocked (fake)", kind_of(action))));
        }
        self.log.send(action)
    }
}

/// A hand with any backend and config.
pub fn hand_with(
    eye: &FakeEye,
    backend: Box<dyn InputBackend>,
    cfg: HandConfig,
) -> (Hand, Arc<Approvals>) {
    let approvals = Arc::new(Approvals::new(Duration::from_secs(60), false));
    (
        Hand::new(Box::new(eye.clone()), backend, Arc::clone(&approvals), cfg),
        approvals,
    )
}

/// A step with only an action and no target.
pub fn step(action: ActionKind) -> ActRequest {
    ActRequest {
        action,
        target: None,
        to_target: None,
        dx: None,
        dy: None,
        text: None,
        replace: false,
        keys: None,
        scroll: None,
        expect: None,
        timeout_ms: None,
        approval_id: None,
        task_asks_checkout: false,
        window: None,
    }
}

/// A target by label only.
pub fn by_label(label: &str) -> TargetRef {
    TargetRef {
        label: Some(label.into()),
        ..TargetRef::default()
    }
}

pub fn one(elements: Vec<UiElement>) -> FakeEye {
    FakeEye::new(vec![scene(elements)])
}

pub fn button(id: &str, label: &str, x: f32, y: f32) -> UiElement {
    el(id, label, ElementRole::Button, x, y, None)
}
