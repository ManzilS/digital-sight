//! The reflex loop: one agent step in, input out, with the eye checked before and after.
//!
//! The hand makes no choices here. It checks the target is still there, finds it again by
//! label if it moved, waits for a steady frame, sends the input and watches for the result.
//! Anything that needs judgment (two matches, a lost target) goes back to the agent.

use std::collections::HashMap;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use sight_core::{BoundingBox, CoordinateSpace, ObservationEnvelope, QueryStatus, UiElement};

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
    /// Observations taken before a step that expects a change, to spot parts of the screen
    /// that are already changing on their own. 1 means just the latest frame.
    pub churn_samples: usize,
    /// Wait after moving the pointer onto the target, before taking the baseline.
    pub hover_settle: Duration,
    /// Only send input while the window in front has this in its title (`HAND_WINDOW`).
    pub required_window: Option<String>,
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
            churn_samples: 3,
            hover_settle: Duration::from_millis(150),
            required_window: None,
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
            Some(el) => Some(
                self.point_for(el)
                    .map_err(|why| early(ActStatus::Rejected, why, element.clone()))?,
            ),
            None => None,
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
            if let Err(e) = self.backend.send(&InputAction::Move { at }) {
                let mut r = early(ActStatus::Error, format!("input failed: {e}"), element);
                r.point = point;
                return Err(r);
            }
            thread::sleep(self.cfg.hover_settle);
        }

        let mut baseline = before;
        let mut busy: Vec<BoundingBox> = Vec::new();
        let samples = if expect == Expect::Change {
            self.cfg.churn_samples
        } else {
            1
        };
        for i in 0..samples {
            if i > 0 {
                thread::sleep(self.cfg.poll_interval);
            }
            if let Ok(ObserveOutcome::Changed(env)) = self.eye.observe(Some(rev_of(&baseline))) {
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
        let watch = Watch {
            area,
            busy,
            target: element.as_ref().map(|e| e.bounds),
        };

        // 5. Act.
        let actions = build_actions(req, point)?;
        for (i, action) in actions.iter().enumerate() {
            // Again before every input: a click can move the focus somewhere else.
            if let Err(why) = self.check_window(req) {
                let status = if i == 0 {
                    ActStatus::Rejected
                } else {
                    ActStatus::Error
                };
                let mut r = early(status, why, element);
                r.point = point;
                return Err(r);
            }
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
        let mut r = self.verify(&baseline, &expect, &watch, Instant::now() + timeout);
        r.point = point;
        r.element = element;
        r.before = Some(rev_of(&baseline));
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

    fn verify(
        &self,
        baseline: &ObservationEnvelope,
        expect: &Expect,
        watch: &Watch,
        deadline: Instant,
    ) -> ActResult {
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
            thread::sleep(self.cfg.poll_interval);
            match self.eye.observe(Some(last)) {
                Ok(ObserveOutcome::Unchanged) => {}
                Ok(ObserveOutcome::Changed(env)) => {
                    last = rev_of(&env);
                    if env.health.is_clear() {
                        for b in &env.dirty_regions {
                            if watch.counts_area(b) && !changed_areas.contains(b) {
                                changed_areas.push(*b);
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
                            // What appeared or disappeared where the pixels changed.
                            let changes = diff(
                                &signature_in(baseline, &changed_areas),
                                &signature_in(&env, &changed_areas),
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
