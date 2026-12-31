//! The reflex loop: one agent step in, input out, with the eye checked before and after.
//!
//! The hand makes no choices here. It checks the target is still there, finds it again by
//! label if it moved, waits for a steady frame, sends the input and watches for the result.
//! Anything that needs judgment (two matches, a lost target) goes back to the agent.

use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sight_core::{
    BoundingBox, CoordinateSpace, ElementRole, ObservationEnvelope, QueryStatus, TierLevel,
    UiElement,
};

use crate::backend::{parse_combo, Button, InputAction, InputBackend};
use crate::eye::{EyeApi, ObserveOutcome, QueryBody};
use crate::gates::{self, Approvals, GateCheck, GateMode, GatePolicy};
use crate::protocol::{
    ActRequest, ActResult, ActStatus, ActionKind, ChangeSummary, Expect, Point, RevRef, TargetRef,
};

#[derive(Debug, Clone)]
pub struct HandConfig {
    /// Added to every point: where the captured monitor sits on the virtual desktop.
    pub origin: (f32, f32),
    /// Allow acting on raw frame pixels. Right only when the eye captures this screen directly;
    /// turn off when the eye watches through a camera and hasn't been calibrated.
    pub allow_raw_pixels: bool,
    pub poll_interval: Duration,
    /// Pause after the click that focuses a field, before typing.
    pub focus_delay: Duration,
    pub default_timeout: Duration,
    pub max_timeout: Duration,
    /// Observations taken before a step that expects a change, to spot parts of the screen
    /// that are already changing on their own. 1 means just the latest frame.
    pub churn_samples: usize,
    /// Wait after moving the pointer onto the target, before taking the baseline.
    pub hover_settle: Duration,
    /// Only send input while the window in front has this in its title (`HAND_WINDOW`).
    pub required_window: Option<String>,
    /// Operator-configured safety gate policy (`HAND_GATE_MODE`, `HAND_ALLOW_PASSWORDS`).
    pub gate_policy: GatePolicy,
    /// Append-only JSONL audit log for auto-approved gated actions (`HAND_AUDIT_LOG`).
    pub audit_log: Option<PathBuf>,
    /// Optional cap on auto-approved gated actions per 60 seconds (`HAND_MAX_GATED_PER_MIN`).
    pub max_gated_per_min: Option<usize>,
}

impl Default for HandConfig {
    fn default() -> Self {
        Self {
            origin: (0.0, 0.0),
            allow_raw_pixels: true,
            poll_interval: Duration::from_millis(60),
            focus_delay: Duration::from_millis(80),
            default_timeout: Duration::from_millis(3000),
            max_timeout: Duration::from_millis(30_000),
            churn_samples: 3,
            hover_settle: Duration::from_millis(80),
            required_window: None,
            gate_policy: GatePolicy::default(),
            audit_log: None,
            max_gated_per_min: None,
        }
    }
}

pub struct Hand {
    eye: Box<dyn EyeApi>,
    backend: Box<dyn InputBackend>,
    approvals: Arc<Approvals>,
    cfg: HandConfig,
    killed: Arc<AtomicBool>,
    gated_timestamps: Vec<Instant>,
    focus: Focus,
    /// What the screen looked like when a person was asked, by approval id.
    asked: HashMap<String, Asked>,
}

const TYPE_PIECE: usize = 32;

/// What has the keyboard, inferred from the input we sent and never from what a request claims.
#[derive(Debug, Clone, PartialEq)]
enum Focus {
    /// Tab or an arrow key moved it, or nothing was done yet.
    Unknown,
    /// A place for text: Enter and Space belong to what is typed there.
    Text,
    /// The control clicked last, and the window it was in.
    On(Box<UiElement>, Option<String>),
}

/// A person's yes holds for the control they were asked about, in the place where it stood. The frame number is no
/// measure for that: a blinking caret or an advert gives a new one all the time.
struct Asked {
    element: Option<UiElement>,
    labels: HashSet<String>,
}

/// An early answer from a step of the loop.
type Early = Box<ActResult>;

impl Hand {
    pub fn new(
        eye: Box<dyn EyeApi>,
        backend: Box<dyn InputBackend>,
        approvals: Arc<Approvals>,
        cfg: HandConfig,
    ) -> Self {
        Self::with_kill_switch(
            eye,
            backend,
            approvals,
            cfg,
            Arc::new(AtomicBool::new(false)),
        )
    }

    pub fn with_kill_switch(
        eye: Box<dyn EyeApi>,
        backend: Box<dyn InputBackend>,
        approvals: Arc<Approvals>,
        cfg: HandConfig,
        killed: Arc<AtomicBool>,
    ) -> Self {
        Self {
            eye,
            backend,
            approvals,
            cfg,
            killed,
            gated_timestamps: Vec::new(),
            focus: Focus::Unknown,
            asked: HashMap::new(),
        }
    }

    pub fn backend_name(&self) -> &'static str {
        self.backend.name()
    }

    pub fn is_dry_run(&self) -> bool {
        self.backend.is_dry_run()
    }

    pub fn eye_description(&self) -> String {
        self.eye.describe()
    }

    pub fn gate_mode(&self) -> GateMode {
        self.cfg.gate_policy.mode
    }

    pub fn allow_passwords(&self) -> bool {
        self.cfg.gate_policy.allow_passwords
    }

    pub fn is_killed(&self) -> bool {
        self.killed.load(Ordering::Relaxed)
    }

    pub fn trip_kill_switch(&self) {
        self.killed.store(true, Ordering::Relaxed);
    }

    pub fn act(&mut self, req: ActRequest) -> ActResult {
        let start = Instant::now();
        let mut result = match self.act_inner(&req) {
            Ok(r) | Err(r) => *r,
        };
        result.dry_run = self.backend.is_dry_run();
        result.elapsed_ms = start.elapsed().as_millis() as u64;
        result
    }

    fn timeout(&self, req: &ActRequest) -> Duration {
        req.timeout_ms
            .map(Duration::from_millis)
            .unwrap_or(self.cfg.default_timeout)
            .min(self.cfg.max_timeout)
    }

    fn check_kill_switch(&self) -> Result<(), Early> {
        if self.is_killed() {
            return Err(early(
                ActStatus::Rejected,
                "hand kill-switch is active; restart sight-hand to resume",
                None,
            ));
        }
        if self.backend.kill_switch_tripped() {
            self.trip_kill_switch();
            return Err(early(
                ActStatus::Rejected,
                "cursor corner kill-switch triggered at top-left; hand halted",
                None,
            ));
        }
        Ok(())
    }

    fn append_audit(
        &self,
        key: &str,
        reason: &str,
        req: &ActRequest,
        element: Option<&UiElement>,
        result: &ActResult,
    ) {
        let Some(path) = &self.cfg.audit_log else {
            return;
        };
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let record = serde_json::json!({
            "ts_epoch_ms": ts_ms,
            "gate_mode": self.cfg.gate_policy.mode.as_str(),
            "key": key,
            "reason": reason,
            "action": req.action,
            "target_label": element.and_then(|e| e.label.as_deref()),
            "target_bounds": element.map(|e| e.bounds),
            "window": self.backend.foreground_title(),
            "before": result.before,
            "after": result.after,
            "status": result.status,
            "dry_run": self.backend.is_dry_run(),
        });
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{record}");
        }
    }

    fn act_inner(&mut self, req: &ActRequest) -> Result<Early, Early> {
        self.check_kill_switch()?;
        validate(req)?;
        let timeout = self.timeout(req);

        // 1. A steady frame.
        let before = self.wait_clear(Instant::now() + timeout)?;
        let initial_window = self.backend.foreground_title();

        // 2. The target, as it is now.
        let element = match &req.target {
            Some(t) => Some(self.resolve(t, &before)?),
            None => None,
        };
        let gate_element: Option<UiElement> = if gates::is_activation_key(req) {
            self.control_for_key(req, &before)
        } else if req.action == ActionKind::Type && req.target.is_none() {
            match &self.focus {
                Focus::On(e, _) => Some((**e).clone()),
                _ => None,
            }
        } else {
            element.clone()
        };

        // Guard against typing directly into a Dropdown control: agents should click it first.
        if req.action == ActionKind::Type {
            if let Some(el) = &element {
                if el.role == ElementRole::Dropdown {
                    return Err(early(
                        ActStatus::Rejected,
                        "target is a Dropdown, not a text input: click it first to open its menu, then click the desired option",
                        element,
                    ));
                }
            }
        }

        // 3. Gates.
        let mut bypassed_gate: Option<(String, String)> = None;
        match gates::check_with_policy(req, gate_element.as_ref(), self.cfg.gate_policy) {
            GateCheck::Pass => {
                if req.approval_id.is_some() {
                    return Err(early(
                        ActStatus::Stale,
                        "the approved step no longer has the same gate; nothing was sent",
                        element,
                    ));
                }
            }
            GateCheck::AutoApproved { key, reason } => {
                if let Some(limit) = self.cfg.max_gated_per_min {
                    let window = Duration::from_secs(60);
                    self.gated_timestamps.retain(|t| t.elapsed() < window);
                    if self.gated_timestamps.len() >= limit {
                        return Err(early(
                            ActStatus::Rejected,
                            format!(
                                "rate limit reached ({limit} auto-approved gated actions/min); refusing: {reason}"
                            ),
                            element,
                        ));
                    }
                    self.gated_timestamps.push(Instant::now());
                }
                eprintln!(
                    "[hand] AUTO-APPROVED ({}): {reason}",
                    self.cfg.gate_policy.mode.as_str()
                );
                bypassed_gate = Some((key, reason));
            }
            GateCheck::Refuse(why) => return Err(early(ActStatus::Rejected, why, element)),
            GateCheck::NeedsUser { key, reason } => {
                let key = format!(
                    "{key}|{:?}|{}",
                    req.action,
                    initial_window.as_deref().unwrap_or_default()
                );
                let approved = req.approval_id.as_deref().is_some_and(|id| {
                    // looked at first: a yes that no longer fits is not used up for something else
                    self.asked
                        .get(id)
                        .is_some_and(|a| a.still_holds(gate_element.as_ref(), &before))
                        && self.approvals.consume(id, &key)
                });
                if !approved {
                    let id = self.approvals.request(&key, &reason);
                    let open: HashSet<String> =
                        self.approvals.list().into_iter().map(|p| p.id).collect();
                    self.asked.retain(|k, _| open.contains(k));
                    self.asked.insert(
                        id.clone(),
                        Asked {
                            element: gate_element.clone(),
                            labels: label_set(&before),
                        },
                    );
                    let mut r = early(
                        ActStatus::NeedsUser,
                        format!(
                            "{reason}. A person must approve it at the hand (`y {id}`); then retry with approval_id"
                        ),
                        element,
                    );
                    r.approval_id = Some(id);
                    return Err(r);
                }
            }
        }

        // 4. Where.
        let point = match &element {
            Some(el) => Some(
                self.point_for(el)
                    .map_err(|why| early(ActStatus::Rejected, why, element.clone()))?,
            ),
            None => None,
        };
        let to_point = if req.action == ActionKind::Drag {
            let from = point.ok_or_else(|| {
                early(
                    ActStatus::Rejected,
                    "drag needs a starting target",
                    element.clone(),
                )
            })?;
            if let Some(to_ref) = &req.to_target {
                let to_el = self.resolve(to_ref, &before)?;
                Some(
                    self.point_for(&to_el)
                        .map_err(|why| early(ActStatus::Rejected, why, Some(to_el)))?,
                )
            } else {
                let dx = req.dx.unwrap_or(0.0);
                let dy = req.dy.unwrap_or(0.0);
                Some(Point {
                    x: from.x + dx,
                    y: from.y + dy,
                })
            }
        } else {
            None
        };

        // The baseline to compare against: the latest frame just before acting. While getting
        // it, note what's already changing on its own (streaming text, a clock, a video), so
        // those changes aren't mistaken for the result of this step.
        let expect = req.expect();
        let area = element.as_ref().map(|el| watch_area(el, &before));

        // Put the pointer on the target first and let hover effects settle, so a button
        // lighting up under the pointer is part of the "before" picture, not the result.
        if let Err(why) = self.check_window(req) {
            let mut r = early(ActStatus::Rejected, why, element);
            r.point = point;
            return Err(r);
        }
        if let Some(at) = point {
            self.check_kill_switch()?;
            if let Err(e) = self.backend.send(&InputAction::Move { at }) {
                let mut r = early(ActStatus::Error, format!("input failed: {e}"), element);
                r.point = point;
                return Err(r);
            }
            self.wait_interruptibly(self.cfg.hover_settle)?;
        }

        // Typing into what has the focus: the words themselves tell whether they arrived (E123).
        let typed = req
            .text
            .as_deref()
            .filter(|_| element.is_none() && expect == Expect::Change)
            .and_then(|t| Typed::new(t, &before));
        let counted = element
            .as_ref()
            .filter(|_| expect == Expect::Change)
            .map(|e| Counted::new(&e.bounds, &before));

        let mut baseline = before;
        let mut busy: Vec<BoundingBox> = Vec::new();
        let samples = if expect == Expect::Change {
            self.cfg.churn_samples
        } else {
            1
        };
        for i in 0..samples {
            if i > 0 {
                self.wait_interruptibly(self.cfg.poll_interval)?;
            }
            self.check_kill_switch()?;
            let observation = self.eye.observe_fast(Some(rev_of(&baseline)));
            if req.approval_id.is_some() {
                match &observation {
                    Err(e) => {
                        return Err(early(
                            ActStatus::Error,
                            format!("cannot look again before the approved step: {e}"),
                            element,
                        ))
                    }
                    Ok(ObserveOutcome::Changed(env)) if !env.health.is_clear() => {
                        return Err(early(
                            ActStatus::FrameUnstable,
                            "screen became unstable before the approved step",
                            element,
                        ));
                    }
                    _ => {}
                }
            }
            if let Ok(ObserveOutcome::Changed(env)) = observation {
                if env.health.is_clear() {
                    // Pixels the eye saw change, plus elements that changed: both are spots
                    // that move on their own. Except the first look after moving the pointer:
                    // what changed there is the hover effect, which is ours, not churn.
                    let hover_look = point.is_some() && i == 0;
                    if !hover_look {
                        busy.extend(env.dirty_regions.iter().map(|b| grow(b, BUSY_MARGIN)));
                        busy.extend(changed_boxes(&baseline, &env));
                    }
                    baseline = *env;
                }
            }
        }
        self.check_kill_switch()?;
        if req.approval_id.is_some()
            && (self.backend.foreground_title() != initial_window
                || gate_element
                    .as_ref()
                    .is_some_and(|e| !baseline.elements.is_empty() && !stands_there(e, &baseline)))
        {
            return Err(early(
                ActStatus::Stale,
                "the screen changed before the approved step; nothing was sent",
                element,
            ));
        }
        let watch = Watch {
            area,
            busy,
            target: element.as_ref().map(|e| e.bounds),
        };
        if std::env::var_os("SIGHT_HAND_DEBUG").is_some() {
            eprintln!(
                "[hand-debug] act target={:?} area={:?} busy={:?}",
                watch.target, watch.area, watch.busy
            );
        }

        // 5. Act.
        let actions = build_actions(req, point, to_point)?;
        for (i, action) in actions.iter().enumerate() {
            self.check_kill_switch()?;
            // Again before every input: a click can move the focus somewhere else.
            if let Err(why) = self.check_window(req) {
                self.focus = Focus::Unknown;
                let status = if i == 0 {
                    ActStatus::Rejected
                } else {
                    ActStatus::Error
                };
                let mut r = early(status, why, element);
                r.point = point;
                return Err(r);
            }
            let result = if let InputAction::Type { text } = action {
                // In pieces, so that a long text does not hide the stop switch: a third of a second each, up to 1.3 s for signs that no key types.
                let chars: Vec<char> = text.chars().collect();
                for piece in chars.chunks(TYPE_PIECE) {
                    self.check_kill_switch()?;
                    if let Err(why) = self.check_window(req) {
                        self.focus = Focus::Unknown;
                        return Err(early(ActStatus::Error, why, element));
                    }
                    if let Err(e) = self.backend.send(&InputAction::Type {
                        text: piece.iter().collect(),
                    }) {
                        self.focus = Focus::Unknown;
                        return Err(early(
                            ActStatus::Error,
                            format!("input failed: {e}"),
                            element,
                        ));
                    }
                }
                Ok(())
            } else {
                self.backend.send(action)
            };
            if let Err(e) = result {
                self.focus = Focus::Unknown;
                let mut r = early(ActStatus::Error, format!("input failed: {e}"), element);
                r.point = point;
                return Err(r);
            }
            if i + 1 < actions.len() {
                self.wait_interruptibly(self.cfg.focus_delay)?;
            }
        }

        self.focus = self.focus_after(req, element.as_ref());

        // 6. Did it work?
        let mut r = self.verify(
            &baseline,
            &expect,
            &watch,
            typed.as_ref(),
            counted.as_ref(),
            Instant::now() + timeout,
        );
        r.point = point;
        r.to_point = to_point;
        r.element = element.clone();
        r.before = Some(rev_of(&baseline));
        if let Some((key, reason)) = bypassed_gate {
            r.bypassed_gate = Some(reason.clone());
            self.append_audit(&key, &reason, req, element.as_ref(), &r);
        }
        Ok(Box::new(r))
    }

    /// Refuses when the window in front isn't the one the step (or the hand) requires. Real
    /// input that can't tell which window is in front is refused too.
    fn check_window(&self, req: &ActRequest) -> Result<(), String> {
        let wanted: Vec<&str> = [self.cfg.required_window.as_deref(), req.window.as_deref()]
            .into_iter()
            .flatten()
            .filter(|w| !w.trim().is_empty())
            .collect();
        if wanted.is_empty() {
            return Ok(());
        }
        match self.backend.foreground_title() {
            Some(title) => {
                let t = title.to_lowercase();
                match wanted.iter().find(|w| !t.contains(&w.to_lowercase())) {
                    Some(w) => Err(format!(
                        "the window in front is '{title}', not '{w}'; nothing more was sent"
                    )),
                    None => Ok(()),
                }
            }
            None if self.backend.is_dry_run() => Ok(()),
            None => Err("can't tell which window is in front; nothing more was sent".into()),
        }
    }

    fn observe_full(&self) -> Result<ObservationEnvelope, Early> {
        match self.eye.observe(None) {
            Ok(ObserveOutcome::Changed(env)) => Ok(*env),
            Ok(ObserveOutcome::Unchanged) => Err(early(
                ActStatus::Error,
                "eye answered 'unchanged' to a plain observe",
                None,
            )),
            Err(e) => Err(early(ActStatus::Error, e.to_string(), None)),
        }
    }

    /// The control that Enter or Space would press, as far as the hand can tell. After Tab nothing tells which one it is:
    /// then the first control on screen whose click needs a person stands for it, and without one the key is free.
    fn control_for_key(&self, req: &ActRequest, env: &ObservationEnvelope) -> Option<UiElement> {
        match &self.focus {
            Focus::Text => return None,
            Focus::On(e, window)
                if *window == self.backend.foreground_title() && stands_there(e, env) =>
            {
                return Some((**e).clone());
            }
            _ => {}
        }
        env.elements
            .iter()
            .filter(|e| {
                !matches!(
                    e.role,
                    ElementRole::TextLabel | ElementRole::TextBox | ElementRole::Container
                )
            })
            .find(|e| {
                matches!(
                    gates::check_with_policy(req, Some(e), self.cfg.gate_policy),
                    GateCheck::NeedsUser { .. }
                )
            })
            .cloned()
    }

    fn focus_after(&self, req: &ActRequest, element: Option<&UiElement>) -> Focus {
        let combo = req
            .keys
            .as_deref()
            .and_then(|k| parse_combo(k).ok())
            .unwrap_or_default();
        let combo: Vec<&str> = combo.iter().map(String::as_str).collect();
        match req.action {
            ActionKind::Type => Focus::Text, // letters only arrive where text can be written
            ActionKind::Click | ActionKind::DoubleClick => match element {
                Some(e) if e.role == ElementRole::TextBox && !gates::is_password_field(e) => {
                    Focus::Text
                }
                Some(e) => Focus::On(Box::new(e.clone()), self.backend.foreground_title()),
                None => Focus::Unknown,
            },
            ActionKind::RightClick | ActionKind::Drag => Focus::Unknown,
            ActionKind::Key => match combo[..] {
                // an address bar, a search box, the start menu, the Run box
                ["ctrl", "l" | "f" | "k" | "t"] | ["win"] | ["win", "r" | "s"] => Focus::Text,
                ["ctrl", "a" | "c" | "v" | "x" | "z"]
                | ["backspace" | "delete" | "home" | "end" | "space"] => self.focus.clone(),
                // inside a text the arrows move the caret; among controls they move the focus
                ["left" | "right" | "up" | "down"] if self.focus == Focus::Text => Focus::Text,
                _ => Focus::Unknown,
            },
            _ => self.focus.clone(),
        }
    }

    fn wait_interruptibly(&self, duration: Duration) -> Result<(), Early> {
        let until = Instant::now() + duration;
        loop {
            self.check_kill_switch()?;
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(());
            }
            thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    }

    fn wait_clear(&self, deadline: Instant) -> Result<ObservationEnvelope, Early> {
        loop {
            self.check_kill_switch()?;
            let env = self.observe_full()?;
            self.check_kill_switch()?;
            if env.health.is_clear() {
                return Ok(env);
            }
            if Instant::now() >= deadline {
                let mut r = early(
                    ActStatus::FrameUnstable,
                    format!("frame never settled: {:?}", env.health),
                    None,
                );
                r.before = Some(rev_of(&env));
                return Err(r);
            }
            self.wait_interruptibly(self.cfg.poll_interval)?;
        }
    }

    fn resolve(&self, t: &TargetRef, env: &ObservationEnvelope) -> Result<UiElement, Early> {
        // Fast path: the same element is still there under the same id.
        if let Some(id) = &t.id {
            if let Some(el) = env.elements.iter().find(|e| &e.id == id) {
                let same = match &t.label {
                    Some(label) => labels_match(el.label.as_deref(), label),
                    // Ids are only trusted alone on the very frame the agent saw.
                    None => t.rev.is_some_and(|r| r == rev_of(env)),
                };
                let role_ok =
                    t.rev == Some(rev_of(env)) || t.role.is_none_or(|expected| el.role == expected);
                // Ids are list positions and are dealt out again on every frame. When a page moves
                // between the look and the step, the same id and label can be another row's
                // "Select": trust them only if the label is the only one, or still in its place.
                let placed = t.rev == Some(rev_of(env))
                    || t.bounds.is_none_or(|b| center_in(&el.bounds, &b))
                    || !t.in_place
                        && t.label.as_deref().is_some_and(|l| {
                            env.elements
                                .iter()
                                .filter(|e| labels_match(e.label.as_deref(), l))
                                .count()
                                == 1
                        });
                if same && role_ok && placed {
                    let mut el = el.clone();
                    if let Some(kind) = t.part {
                        el.focus_part(kind);
                    }
                    return Ok(el);
                }
            }
        }

        // Bounds-only target: click/act at a specific area on the current revision.
        if t.id.is_none() && t.label.is_none() {
            if let Some(bounds) = t.bounds {
                let same_epoch = t.rev.is_some_and(|r| r.epoch == rev_of(env).epoch);
                if t.rev == Some(rev_of(env)) || t.any_frame && same_epoch {
                    return Ok(UiElement {
                        id: "bounds-target".into(),
                        role: t.role.unwrap_or(ElementRole::TextBox),
                        label: None,
                        bounds,
                        safe_point: bounds.safe_interior_point(1.0),
                        calibrated: None,
                        confidence: 1.0,
                        provenance: TierLevel::T0Classical,
                        state: None,
                        parts: Vec::new(),
                        group: None,
                        region: t.region.clone(),
                    });
                }
                return Err(early(
                    ActStatus::Stale,
                    "the bounds target is for a different frame; observe again",
                    None,
                ));
            }
        }

        // A text box without a name, on a page where something else changed: an advert was drawn anew
        // every second and the box beside it was refused 18 times (metric-conversions.org). The one text
        // box in its very place is the same one. Not so for other controls: when a list moves up by a
        // row, another row's button stands there.
        if t.label.as_deref().is_none_or(|l| l.trim().is_empty())
            && t.role == Some(ElementRole::TextBox)
            && t.rev.is_some_and(|r| r.epoch == rev_of(env).epoch)
        {
            if let Some(b) = t.bounds {
                let mut same = env
                    .elements
                    .iter()
                    .filter(|e| e.role == ElementRole::TextBox && same_box(&e.bounds, &b));
                if let (Some(el), None) = (same.next(), same.next()) {
                    return Ok(el.clone());
                }
            }
        }

        let Some(label) = t.label.as_deref().filter(|l| !l.trim().is_empty()) else {
            return Err(early(
                ActStatus::Stale,
                "the target has no label and its id no longer matches the screen; observe again",
                None,
            ));
        };

        // Look it up again by label.
        let answer = self
            .eye
            .query(&QueryBody {
                target: label.to_string(),
                role_hint: t.role,
                part: t.part,
            })
            .map_err(|e| early(ActStatus::Error, e.to_string(), None))?;

        let mut candidates = answer.candidates;
        if let Some(region) = &t.region {
            candidates.retain(|c| c.region.as_deref() == Some(region.as_str()));
        }
        if t.in_place {
            let place = t.bounds.map(|b| grow(&b, SAME_PLACE));
            candidates.retain(|c| place.is_some_and(|p| center_in(&c.bounds, &p)));
        }
        if candidates.len() > 1 {
            // The same label elsewhere on screen: keep the ones still where the agent saw it.
            if let Some(b) = t.bounds {
                let near: Vec<UiElement> = candidates
                    .iter()
                    .filter(|c| center_in(&c.bounds, &grow(&b, SAME_PLACE)))
                    .cloned()
                    .collect();
                if !near.is_empty() {
                    candidates = near;
                }
            }
            // One control the eye found twice (an icon and its text, say): any will do.
            if candidates
                .iter()
                .all(|a| candidates.iter().all(|b| same_spot(&a.bounds, &b.bounds)))
            {
                candidates.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
                candidates.truncate(1);
            }
        }

        match answer.status {
            QueryStatus::FrameUnstable => {
                return Err(early(
                    ActStatus::FrameUnstable,
                    "frame unstable during lookup",
                    None,
                ))
            }
            QueryStatus::Stale => {
                return Err(early(ActStatus::Stale, "eye's observation is stale", None))
            }
            _ => {}
        }

        match candidates.len() {
            0 => Err(early(
                ActStatus::TargetLost,
                format!("'{label}' isn't on screen"),
                None,
            )),
            1 => Ok(candidates.remove(0)),
            // "Found" ranks by label and role. It can't tell equal labels apart, so with a
            // position given that fits none or several of them, the agent has to look again.
            _ if answer.status == QueryStatus::Found
                && (t.bounds.is_none()
                    || !labels_match(
                        candidates[1].label.as_deref(),
                        candidates[0].label.as_deref().unwrap_or(""),
                    )) =>
            {
                Ok(candidates.remove(0))
            }
            n => {
                let mut r = early(
                    ActStatus::Ambiguous,
                    format!("{n} elements match '{label}'; pick one by id"),
                    None,
                );
                r.candidates = candidates;
                Err(r)
            }
        }
    }

    fn point_for(&self, el: &UiElement) -> Result<Point, String> {
        let (ox, oy) = self.cfg.origin;
        if let Some(c) = &el.calibrated {
            return match c.space {
                CoordinateSpace::CalibratedTargetPixels => Ok(Point {
                    x: c.target_x + ox,
                    y: c.target_y + oy,
                }),
                CoordinateSpace::CalibratedPlaneMm => Err(
                    "the element is calibrated in millimetres (a robot plane); this hand needs screen pixels".into(),
                ),
                CoordinateSpace::RawFramePixels => self.raw_point(el),
            };
        }
        self.raw_point(el)
    }

    fn raw_point(&self, el: &UiElement) -> Result<Point, String> {
        if !self.cfg.allow_raw_pixels {
            return Err(
                "the element has no calibrated point and raw frame pixels are turned off; calibrate the eye first".into(),
            );
        }
        let (ox, oy) = self.cfg.origin;
        let b = el.bounds;
        let (x, y) = match el.safe_point {
            Some(sp) => (sp.x, sp.y),
            None => (b.x + b.width / 2.0, b.y + b.height / 2.0),
        };
        // Keep it inside the box.
        let x = x.clamp(b.x, b.x + (b.width - 1.0).max(0.0));
        let y = y.clamp(b.y, b.y + (b.height - 1.0).max(0.0));
        Ok(Point {
            x: x + ox,
            y: y + oy,
        })
    }

    fn verify(
        &self,
        baseline: &ObservationEnvelope,
        expect: &Expect,
        watch: &Watch,
        typed: Option<&Typed>,
        counted: Option<&Counted>,
        deadline: Instant,
    ) -> ActResult {
        if let Err(stopped) = self.check_kill_switch() {
            return *stopped;
        }
        if *expect == Expect::None {
            return ActResult::new(ActStatus::Done, "input sent");
        }
        let want = match expect {
            Expect::LabelAppears(text) => gates::normalize(text),
            _ => String::new(),
        };
        // A label "appears" when there's one where there wasn't before (see `label_is_new`).
        let before_labels = matching(baseline, &want);
        let mut last = rev_of(baseline);
        // Where pixels changed since the step, added up over every new observation (each
        // observation's dirty regions only compare it with the frame before).
        let mut changed_areas: Vec<BoundingBox> = Vec::new();
        loop {
            if let Err(stopped) = self.wait_interruptibly(self.cfg.poll_interval) {
                return *stopped;
            }
            let obs = if *expect == Expect::Change {
                self.eye.observe_fast(Some(last))
            } else {
                self.eye.observe(Some(last))
            };
            if let Err(stopped) = self.check_kill_switch() {
                return *stopped;
            }
            match obs {
                Ok(ObserveOutcome::Unchanged) => {}
                Ok(ObserveOutcome::Changed(env)) => {
                    last = rev_of(&env);
                    if std::env::var_os("SIGHT_HAND_DEBUG").is_some() {
                        eprintln!(
                            "[hand-debug] verify dirty={:?} clear={}",
                            env.dirty_regions,
                            env.health.is_clear()
                        );
                    }
                    if env.health.is_clear() {
                        for b in &env.dirty_regions {
                            if watch.counts_area(b) && !changed_areas.contains(b) {
                                changed_areas.push(*b);
                            }
                        }
                        // The address bar opens with a movement of its own after ctrl+l, so what
                        // was typed there counted as "moves by itself" and the step as failed.
                        // A product card that lights up under the pointer is ignored whole,
                        // and with it the amount in it that went from 1 to 2.
                        if (typed.is_some() || counted.is_some()) && changed_areas.is_empty() {
                            if let Ok(ObserveOutcome::Changed(full)) = self.eye.observe(None) {
                                last = rev_of(&full);
                                let why = if !full.health.is_clear() {
                                    None
                                } else if typed.is_some_and(|t| t.shows_in(&full)) {
                                    Some("the typed text is on the screen".to_string())
                                } else {
                                    counted
                                        .and_then(|c| c.moved_to(&full))
                                        .map(|(was, is)| format!("beside it {was} became {is}"))
                                };
                                if let Some(why) = why {
                                    let mut r = ActResult::new(ActStatus::Done, why);
                                    r.after = Some(last);
                                    return r;
                                }
                            }
                        }
                        // Only pixels count as "something changed". Element lists alone
                        // aren't trusted: re-reading the same text can differ by a letter.
                        let met = match expect {
                            Expect::Change => !changed_areas.is_empty(),
                            Expect::LabelAppears(_) => {
                                label_is_new(&before_labels, &matching(&env, &want))
                            }
                            Expect::None => true,
                        };
                        if met {
                            let final_env =
                                if *expect == Expect::Change && self.eye.supports_fast_tier0() {
                                    if let Ok(ObserveOutcome::Changed(full_env)) =
                                        self.eye.observe(None)
                                    {
                                        last = rev_of(&full_env);
                                        full_env
                                    } else {
                                        env
                                    }
                                } else {
                                    env
                                };
                            if let Err(stopped) = self.check_kill_switch() {
                                return *stopped;
                            }
                            // What appeared or disappeared where the pixels changed.
                            let changes = diff(
                                &signature_in(baseline, &changed_areas),
                                &signature_in(&final_env, &changed_areas),
                            );
                            let mut r = ActResult::new(ActStatus::Done, "expected result seen");
                            if *expect == Expect::Change && watch.target_only(&changed_areas) {
                                r.target_only = true;
                                r.detail = "only the target itself changed (a pressed look, a tick or a highlight); observe if that matters".into();
                            }
                            // The change sits next to a spot that was already changing, so it
                            // may not be ours.
                            if *expect == Expect::Change && watch.near_busy(&changed_areas) {
                                r.uncertain = true;
                                r.detail = "something changed next to a spot that was already changing before the step, so it may not be this step; check with label_appears or observe again".into();
                            }
                            r.after = Some(last);
                            r.changes = Some(changes);
                            r.changed_areas = changed_areas;
                            return r;
                        }
                    }
                }
                Err(e) => {
                    let mut r = ActResult::new(
                        ActStatus::Error,
                        format!("input sent, but checking the result failed: {e}"),
                    );
                    r.after = Some(last);
                    return r;
                }
            }
            if Instant::now() >= deadline {
                let what = match expect {
                    Expect::LabelAppears(t) => format!("'{t}' didn't appear"),
                    _ => "nothing on screen changed".into(),
                };
                let mut r = ActResult::new(
                    ActStatus::NoEffect,
                    format!("input sent, but {what} in time"),
                );
                r.after = Some(last);
                return r;
            }
        }
    }
}

fn early(status: ActStatus, detail: impl Into<String>, element: Option<UiElement>) -> Early {
    let mut r = ActResult::new(status, detail);
    r.element = element;
    Box::new(r)
}

fn validate(req: &ActRequest) -> Result<(), Early> {
    let bad = |why: &str| Err(early(ActStatus::Rejected, why.to_string(), None));
    match req.action {
        a if a.is_click() && req.target.is_none() => bad("a click needs a target"),
        ActionKind::Hover if req.target.is_none() => bad("`hover` needs a target"),
        ActionKind::Drag if req.target.is_none() => bad("`drag` needs a starting `target`"),
        ActionKind::Drag
            if req.to_target.is_none()
                && req.dx.unwrap_or(0.0).abs() < 1.0
                && req.dy.unwrap_or(0.0).abs() < 1.0 =>
        {
            bad("`drag` needs `to_target` or a non-zero `dx`/`dy` offset")
        }
        ActionKind::Type if req.text.as_deref().is_none_or(str::is_empty) => {
            bad("`type` needs `text`")
        }
        ActionKind::Key if req.keys.as_deref().is_none_or(|k| k.trim().is_empty()) => {
            bad("`key` needs `keys`, like \"ctrl+a\"")
        }
        ActionKind::Scroll if req.scroll.is_none_or(|s| s == 0) => {
            bad("`scroll` needs a non-zero `scroll`")
        }
        _ => Ok(()),
    }
}

fn build_actions(
    req: &ActRequest,
    point: Option<Point>,
    to_point: Option<Point>,
) -> Result<Vec<InputAction>, Early> {
    let click = |button, count| {
        point
            .map(|at| InputAction::Click { at, button, count })
            .ok_or_else(|| early(ActStatus::Rejected, "no point to click", None))
    };
    Ok(match req.action {
        ActionKind::Click => vec![click(Button::Left, 1)?],
        ActionKind::DoubleClick => vec![click(Button::Left, 2)?],
        ActionKind::RightClick => vec![click(Button::Right, 1)?],
        ActionKind::Hover => vec![InputAction::Move {
            at: point.ok_or_else(|| early(ActStatus::Rejected, "no point to hover", None))?,
        }],
        ActionKind::Drag => {
            let from = point.ok_or_else(|| early(ActStatus::Rejected, "no drag start", None))?;
            let to = to_point.ok_or_else(|| early(ActStatus::Rejected, "no drag end", None))?;
            vec![InputAction::Drag { from, to }]
        }
        ActionKind::Type => {
            let mut v = Vec::new();
            if point.is_some() {
                v.push(click(Button::Left, 1)?);
                if req.replace {
                    v.push(InputAction::Key {
                        combo: "ctrl+a".to_string(),
                    });
                }
            }
            v.push(InputAction::Type {
                text: req.text.clone().unwrap_or_default(),
            });
            v
        }
        ActionKind::Key => vec![InputAction::Key {
            combo: req.keys.clone().unwrap_or_default(),
        }],
        ActionKind::Scroll => vec![InputAction::Scroll {
            at: point,
            notches: req.scroll.unwrap_or(0),
        }],
    })
}

impl Asked {
    fn still_holds(&self, element: Option<&UiElement>, env: &ObservationEnvelope) -> bool {
        let same = match (&self.element, element) {
            (Some(a), Some(b)) => {
                a.role == b.role && a.label == b.label && near(&a.bounds, &b.bounds)
            }
            (None, None) => true,
            _ => false,
        };
        let now = label_set(env);
        let kept = self.labels.intersection(&now).count();
        same && kept * 2 >= self.labels.len().max(now.len())
    }
}

fn label_set(env: &ObservationEnvelope) -> HashSet<String> {
    env.elements
        .iter()
        .filter_map(|e| e.label.as_deref())
        .map(gates::normalize)
        .filter(|l| !l.is_empty())
        .collect()
}

fn near(a: &BoundingBox, b: &BoundingBox) -> bool {
    let ((ax, ay), (bx, by)) = (a.center(), b.center());
    (ax - bx).abs() <= 24.0 && (ay - by).abs() <= 24.0
}

/// The same control still stands where it stood.
fn stands_there(e: &UiElement, env: &ObservationEnvelope) -> bool {
    env.elements.iter().any(|o| {
        o.role == e.role
            && near(&o.bounds, &e.bounds)
            && match (&o.label, &e.label) {
                (Some(a), Some(b)) => gates::normalize(a) == gates::normalize(b),
                (a, b) => a.is_none() && b.is_none(),
            }
    })
}

pub fn rev_of(env: &ObservationEnvelope) -> RevRef {
    RevRef::from(&env.revision)
}

pub fn labels_match(seen: Option<&str>, wanted: &str) -> bool {
    seen.is_some_and(|s| gates::normalize(s) == gates::normalize(wanted))
}

/// What the change check looks at: the target's window (or the area around the target), minus
/// spots that were changing on their own before the step.
pub struct Watch {
    pub area: Option<BoundingBox>,
    pub busy: Vec<BoundingBox>,
    /// The target's own box.
    pub target: Option<BoundingBox>,
}

impl Watch {
    fn counts(&self, b: &BoundingBox) -> bool {
        let (cx, cy) = (b.x + b.width / 2.0, b.y + b.height / 2.0);
        let in_area = self.area.is_none_or(|a| contains(&a, cx, cy));
        in_area && !self.busy.iter().any(|z| contains(z, cx, cy))
    }

    /// A changed box counts when it touches the watched area and its middle isn't in a spot
    /// that was already changing.
    fn counts_area(&self, b: &BoundingBox) -> bool {
        let (cx, cy) = (b.x + b.width / 2.0, b.y + b.height / 2.0);
        let touches = self.area.is_none_or(|a| overlaps(&a, b));
        touches && !self.busy.iter().any(|z| contains(z, cx, cy))
    }

    /// Any changed box near (within two tiles of) a spot that was already changing.
    fn near_busy(&self, changed: &[BoundingBox]) -> bool {
        changed.iter().any(|c| {
            let near = grow(c, NEAR_BUSY);
            self.busy.iter().any(|z| overlaps(&near, z))
        })
    }

    /// Every changed box sits on the target itself (within a tile, since the eye diffs in
    /// 32 px tiles).
    fn target_only(&self, changed: &[BoundingBox]) -> bool {
        let Some(t) = self.target else { return false };
        let t = grow(&t, TILE);
        !changed.is_empty()
            && changed.iter().all(|c| {
                c.x >= t.x
                    && c.y >= t.y
                    && c.x + c.width <= t.x + t.width
                    && c.y + c.height <= t.y + t.height
            })
    }
}

/// The start of a typed text and how often it was on the screen before.
pub(crate) struct Typed {
    start: String,
    before: usize,
}

impl Typed {
    /// `None` for a text too short to be told from the rest of the screen.
    fn new(text: &str, before: &ObservationEnvelope) -> Option<Self> {
        let start: String = letters(text).chars().take(24).collect();
        (start.len() >= 5).then(|| Self {
            before: Self::count(&start, before),
            start,
        })
    }

    fn count(start: &str, env: &ObservationEnvelope) -> usize {
        env.elements
            .iter()
            .filter_map(|e| e.label.as_deref())
            .filter(|l| letters(l).contains(start))
            .count()
    }

    fn shows_in(&self, env: &ObservationEnvelope) -> bool {
        Self::count(&self.start, env) > self.before
    }
}

/// The numbers standing close to a target before the step: the amount between a minus and a plus.
pub(crate) struct Counted {
    near: BoundingBox,
    numbers: Vec<(String, BoundingBox)>,
}

impl Counted {
    fn new(target: &BoundingBox, before: &ObservationEnvelope) -> Self {
        let near = grow(target, COUNTER_REACH);
        Self {
            numbers: Self::numbers(&near, before),
            near,
        }
    }

    fn numbers(near: &BoundingBox, env: &ObservationEnvelope) -> Vec<(String, BoundingBox)> {
        env.elements
            .iter()
            .filter(|e| center_in(&e.bounds, near))
            .filter_map(|e| {
                let l = e.label.as_deref()?.trim();
                let number = (1..=3).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_digit());
                number.then(|| (l.to_string(), e.bounds))
            })
            .collect()
    }

    /// A number that is another one now in the same spot: (before, now).
    fn moved_to(&self, env: &ObservationEnvelope) -> Option<(String, String)> {
        let now = Self::numbers(&self.near, env);
        self.numbers.iter().find_map(|(was, at)| {
            let (is, _) = now.iter().find(|(_, b)| same_spot(at, b))?;
            (is != was).then(|| (was.clone(), is.clone()))
        })
    }
}

fn letters(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Margin around a window, for menus and tooltips that hang off its edge.
const WINDOW_MARGIN: f32 = 24.0;
/// Area around a target that isn't in any known window.
const TARGET_REACH: f32 = 400.0;
/// Margin around a spot that was changing on its own.
const BUSY_MARGIN: f32 = 8.0;
/// The eye's tile size: dirty regions snap to it.
const TILE: f32 = 32.0;
/// How close a change has to be to an already-changing spot to be in doubt.
const NEAR_BUSY: f32 = 64.0;
/// How far from a plus or minus its amount stands.
const COUNTER_REACH: f32 = 90.0;
/// How far an element may have shifted and still count as the one the agent saw.
const SAME_PLACE: f32 = 24.0;

/// The part of the screen a step on `el` is expected to change: its window, or the area around
/// it when the eye didn't find its window.
pub fn watch_area(el: &UiElement, env: &ObservationEnvelope) -> BoundingBox {
    let window = el
        .region
        .as_deref()
        .and_then(|id| env.regions.iter().find(|r| r.id == id));
    match window {
        Some(r) => grow(&r.bounds, WINDOW_MARGIN),
        None => grow(&el.bounds, TARGET_REACH),
    }
}

fn grow(b: &BoundingBox, m: f32) -> BoundingBox {
    BoundingBox {
        x: b.x - m,
        y: b.y - m,
        width: b.width + 2.0 * m,
        height: b.height + 2.0 * m,
    }
}

fn contains(b: &BoundingBox, x: f32, y: f32) -> bool {
    x >= b.x && y >= b.y && x <= b.x + b.width && y <= b.y + b.height
}

fn overlaps(a: &BoundingBox, b: &BoundingBox) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

/// Elements whose label contains `want`: (full normalized label, box).
fn matching(env: &ObservationEnvelope, want: &str) -> Vec<(String, BoundingBox)> {
    if want.is_empty() {
        return Vec::new();
    }
    env.elements
        .iter()
        .filter_map(|e| {
            let l = gates::normalize(e.label.as_deref()?);
            l.contains(want).then_some((l, e.bounds))
        })
        .collect()
}

/// Whether a matching label shows up somewhere it wasn't. Each one after the step is paired
/// with one from before: first at the same place (whatever the eye read there this time), then
/// one with the identical text elsewhere (it moved, as in a scroll). Any left unpaired is new.
/// Counting alone fails when the same word is also elsewhere on screen and something covers it.
fn label_is_new(before: &[(String, BoundingBox)], after: &[(String, BoundingBox)]) -> bool {
    let mut used = vec![false; before.len()];
    let mut unpaired: Vec<&(String, BoundingBox)> = Vec::new();
    for a in after {
        let at_same_place = before
            .iter()
            .enumerate()
            .find(|(i, b)| !used[*i] && center_in(&a.1, &grow(&b.1, BUSY_MARGIN)));
        match at_same_place {
            Some((i, _)) => used[i] = true,
            None => unpaired.push(a),
        }
    }
    unpaired.into_iter().any(|a| {
        let moved_from = before
            .iter()
            .enumerate()
            .find(|(i, b)| !used[*i] && b.0 == a.0);
        match moved_from {
            Some((i, _)) => {
                used[i] = true;
                false
            }
            None => true,
        }
    })
}

fn center_in(b: &BoundingBox, area: &BoundingBox) -> bool {
    contains(area, b.x + b.width / 2.0, b.y + b.height / 2.0)
}

/// One box seen twice: every side within a few pixels.
fn same_box(a: &BoundingBox, b: &BoundingBox) -> bool {
    [a.x - b.x, a.y - b.y, a.width - b.width, a.height - b.height]
        .iter()
        .all(|d| d.abs() <= 6.0)
}

/// Two boxes that mark the same thing: one's middle is inside the other.
fn same_spot(a: &BoundingBox, b: &BoundingBox) -> bool {
    center_in(a, b) || center_in(b, a)
}

type Sig = HashMap<String, (usize, BoundingBox)>;

fn sig_key(e: &UiElement) -> String {
    let b = e.bounds;
    format!(
        "{:?}|{}|{}|{}|{}|{}",
        e.role,
        e.label.as_deref().map(gates::normalize).unwrap_or_default(),
        (b.x / 8.0).round() as i64,
        (b.y / 8.0).round() as i64,
        (b.width / 8.0).round() as i64,
        (b.height / 8.0).round() as i64,
    )
}

/// What's on screen inside the watched area, coarse enough that a caret blink or a pixel of
/// jitter doesn't count.
fn signature(env: &ObservationEnvelope, watch: &Watch) -> Sig {
    let mut sig: Sig = HashMap::new();
    for e in env.elements.iter().filter(|e| watch.counts(&e.bounds)) {
        sig.entry(sig_key(e)).or_insert((0, e.bounds)).0 += 1;
    }
    sig
}

/// Elements overlapping any of `areas`.
fn signature_in(env: &ObservationEnvelope, areas: &[BoundingBox]) -> Sig {
    let mut sig: Sig = HashMap::new();
    for e in env
        .elements
        .iter()
        .filter(|e| areas.iter().any(|a| overlaps(a, &e.bounds)))
    {
        sig.entry(sig_key(e)).or_insert((0, e.bounds)).0 += 1;
    }
    sig
}

fn diff(before: &Sig, after: &Sig) -> ChangeSummary {
    let mut added = 0;
    let mut removed = 0;
    for (k, (n, _)) in after {
        added += n.saturating_sub(before.get(k).map_or(0, |v| v.0));
    }
    for (k, (n, _)) in before {
        removed += n.saturating_sub(after.get(k).map_or(0, |v| v.0));
    }
    ChangeSummary { added, removed }
}

/// Boxes of elements that differ between two observations, grown a little.
fn changed_boxes(a: &ObservationEnvelope, b: &ObservationEnvelope) -> Vec<BoundingBox> {
    let everything = Watch {
        area: None,
        busy: Vec::new(),
        target: None,
    };
    let (sa, sb) = (signature(a, &everything), signature(b, &everything));
    let mut out = Vec::new();
    for (k, (n, bounds)) in &sa {
        if sb.get(k).map_or(0, |v| v.0) < *n {
            out.push(grow(bounds, BUSY_MARGIN));
        }
    }
    for (k, (n, bounds)) in &sb {
        if sa.get(k).map_or(0, |v| v.0) < *n {
            out.push(grow(bounds, BUSY_MARGIN));
        }
    }
    out
}
