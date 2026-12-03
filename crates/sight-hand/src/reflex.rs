//! The reflex loop: one agent step in, input out, with the eye checked before and after.
//!
//! The hand makes no choices here. It checks the target is still there, finds it again by
//! label if it moved, waits for a steady frame, sends the input and watches for the result.
//! Anything that needs judgment (two matches, a lost target) goes back to the agent.

use std::collections::HashMap;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use sight_core::{CoordinateSpace, ObservationEnvelope, QueryStatus, UiElement};

use crate::backend::{Button, InputAction, InputBackend};
use crate::eye::{EyeApi, ObserveOutcome, QueryBody};
use crate::gates::{self, Approvals, GateCheck};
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
}

impl Default for HandConfig {
    fn default() -> Self {
        Self {
            origin: (0.0, 0.0),
            allow_raw_pixels: true,
            poll_interval: Duration::from_millis(120),
            focus_delay: Duration::from_millis(80),
            default_timeout: Duration::from_millis(3000),
            max_timeout: Duration::from_millis(30_000),
        }
    }
}

pub struct Hand {
    eye: Box<dyn EyeApi>,
    backend: Box<dyn InputBackend>,
    approvals: Arc<Approvals>,
    cfg: HandConfig,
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
        Self {
            eye,
            backend,
            approvals,
            cfg,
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

    fn act_inner(&mut self, req: &ActRequest) -> Result<Early, Early> {
        validate(req)?;
        let timeout = self.timeout(req);

        // 1. A steady frame.
        let before = self.wait_clear(Instant::now() + timeout)?;

        // 2. The target, as it is now.
        let element = match &req.target {
            Some(t) => Some(self.resolve(t, &before)?),
            None => None,
        };

        // 3. Gates.
        match gates::check(req, element.as_ref()) {
            GateCheck::Pass => {}
            GateCheck::Refuse(why) => return Err(early(ActStatus::Rejected, why, element)),
            GateCheck::NeedsUser { key, reason } => {
                let approved = req
                    .approval_id
                    .as_deref()
                    .is_some_and(|id| self.approvals.consume(id, &key));
                if !approved {
                    let id = self.approvals.request(&key, &reason);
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
            Some(el) => Some(self.point_for(el).map_err(|why| early(ActStatus::Rejected, why, element.clone()))?),
            None => None,
        };

        // The baseline to compare against: the latest frame just before acting.
        let mut baseline = before;
        if let Ok(ObserveOutcome::Changed(env)) = self.eye.observe(Some(rev_of(&baseline))) {
            baseline = *env;
        }

        // 5. Act.
        let actions = build_actions(req, point)?;
        for (i, action) in actions.iter().enumerate() {
            if let Err(e) = self.backend.send(action) {
                let mut r = early(ActStatus::Error, format!("input failed: {e}"), element);
                r.point = point;
                return Err(r);
            }
            if i + 1 < actions.len() {
                thread::sleep(self.cfg.focus_delay);
            }
        }

        // 6. Did it work?
        let mut r = self.verify(&baseline, &req.expect(), Instant::now() + timeout);
        r.point = point;
        r.element = element;
        r.before = Some(rev_of(&baseline));
        Ok(Box::new(r))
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

    fn wait_clear(&self, deadline: Instant) -> Result<ObservationEnvelope, Early> {
        loop {
            let env = self.observe_full()?;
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
            thread::sleep(self.cfg.poll_interval);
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
                if same {
                    let mut el = el.clone();
                    if let Some(kind) = t.part {
                        el.focus_part(kind);
                    }
                    return Ok(el);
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
                part: t.part,
            })
            .map_err(|e| early(ActStatus::Error, e.to_string(), None))?;

        let mut candidates = answer.candidates;
        if let Some(region) = &t.region {
            candidates.retain(|c| c.region.as_deref() == Some(region.as_str()));
        }

        match answer.status {
            QueryStatus::FrameUnstable => {
                return Err(early(ActStatus::FrameUnstable, "frame unstable during lookup", None))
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
            _ if answer.status == QueryStatus::Found => Ok(candidates.remove(0)),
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

    fn verify(&self, baseline: &ObservationEnvelope, expect: &Expect, deadline: Instant) -> ActResult {
        if *expect == Expect::None {
            return ActResult::new(ActStatus::Done, "input sent");
        }
        let before_sig = signature(baseline);
        let mut last = rev_of(baseline);
        loop {
            thread::sleep(self.cfg.poll_interval);
            match self.eye.observe(Some(last)) {
                Ok(ObserveOutcome::Unchanged) => {}
                Ok(ObserveOutcome::Changed(env)) => {
                    last = rev_of(&env);
                    if env.health.is_clear() {
                        let changes = diff(&before_sig, &signature(&env));
                        let met = match expect {
                            Expect::Change => changes.added + changes.removed > 0,
                            Expect::LabelAppears(text) => {
                                let want = gates::normalize(text);
                                env.elements.iter().any(|e| {
                                    e.label
                                        .as_deref()
                                        .is_some_and(|l| gates::normalize(l).contains(&want))
                                })
                            }
                            Expect::None => true,
                        };
                        if met {
                            let mut r = ActResult::new(ActStatus::Done, "expected result seen");
                            r.after = Some(last);
                            r.changes = Some(changes);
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
                let mut r = ActResult::new(ActStatus::NoEffect, format!("input sent, but {what} in time"));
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

fn build_actions(req: &ActRequest, point: Option<Point>) -> Result<Vec<InputAction>, Early> {
    let click = |button, count| {
        point
            .map(|at| InputAction::Click { at, button, count })
            .ok_or_else(|| early(ActStatus::Rejected, "no point to click", None))
    };
    Ok(match req.action {
        ActionKind::Click => vec![click(Button::Left, 1)?],
        ActionKind::DoubleClick => vec![click(Button::Left, 2)?],
        ActionKind::RightClick => vec![click(Button::Right, 1)?],
        ActionKind::Type => {
            let mut v = Vec::new();
            if point.is_some() {
                v.push(click(Button::Left, 1)?);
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

pub fn rev_of(env: &ObservationEnvelope) -> RevRef {
    RevRef::from(&env.revision)
}

pub fn labels_match(seen: Option<&str>, wanted: &str) -> bool {
    seen.is_some_and(|s| gates::normalize(s) == gates::normalize(wanted))
}

type Sig = HashMap<String, usize>;

/// What's on screen, coarse enough that a caret blink or a pixel of jitter doesn't count.
fn signature(env: &ObservationEnvelope) -> Sig {
    let mut sig = HashMap::new();
    for e in &env.elements {
        let b = e.bounds;
        let key = format!(
            "{:?}|{}|{}|{}|{}|{}",
            e.role,
            e.label.as_deref().map(gates::normalize).unwrap_or_default(),
            (b.x / 8.0).round() as i64,
            (b.y / 8.0).round() as i64,
            (b.width / 8.0).round() as i64,
            (b.height / 8.0).round() as i64,
        );
        *sig.entry(key).or_insert(0) += 1;
    }
    sig
}

fn diff(before: &Sig, after: &Sig) -> ChangeSummary {
    let mut added = 0;
    let mut removed = 0;
    for (k, &n) in after {
        added += n.saturating_sub(before.get(k).copied().unwrap_or(0));
    }
    for (k, &n) in before {
        removed += n.saturating_sub(after.get(k).copied().unwrap_or(0));
    }
    ChangeSummary { added, removed }
}
