//! End to end: the hand against the real eye (`sight-server`) over HTTP, with images from
//! `test-set/`. Input is a dry run. Labels are read from the eye's own answers, so these hold
//! with the ONNX models or with the built-in fallback.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use sight_core::{ObservationEnvelope, UiElement};
use sight_hand::backend::{DryRun, InputAction};
use sight_hand::eye::{EyeApi, HttpEye, ObserveOutcome};
use sight_hand::gates::{normalize, Approvals};
use sight_hand::protocol::{ActRequest, ActStatus, ActionKind, Expect, RevRef, TargetRef};
use sight_hand::reflex::{Hand, HandConfig};
use sight_server::{build_router, ServerConfig, SightEngine};
use sight_tier1::Tier1Config;

const TOKEN: &str = "e2e-token";

/// A real eye on a free loopback port, served from its own thread.
fn start_eye() -> String {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let engine = Arc::new(SightEngine::new(Tier1Config::default(), None).unwrap());
            let cfg = ServerConfig {
                port: 0,
                token: Some(TOKEN.into()),
                token_generated: false,
            };
            let app = build_router(engine, cfg);
            let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
                .await
                .unwrap();
            tx.send(listener.local_addr().unwrap()).unwrap();
            axum::serve(listener, app).await.unwrap();
        });
    });
    format!(
        "http://{}",
        rx.recv_timeout(Duration::from_secs(30)).unwrap()
    )
}

fn http() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .build()
        .into()
}

fn push_session(base: &str) -> String {
    let mut resp = http()
        .post(&format!("{base}/sessions"))
        .header("Authorization", &format!("Bearer {TOKEN}"))
        .send_json(json!({"mode": "push"}))
        .unwrap();
    resp.body_mut().read_json::<serde_json::Value>().unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn show(base: &str, session: &str, image: &str) {
    http()
        .post(&format!("{base}/sessions/{session}/test-image"))
        .header("Authorization", &format!("Bearer {TOKEN}"))
        .send_json(json!({"name": image}))
        .unwrap();
}

struct Rig {
    base: String,
    session: String,
    hand: Hand,
    log: DryRun,
    approvals: Arc<Approvals>,
}

fn rig(image: &str) -> Rig {
    let base = start_eye();
    let session = push_session(&base);
    show(&base, &session, image);
    let log = DryRun::quiet();
    let approvals = Arc::new(Approvals::new(Duration::from_secs(60), false));
    let eye = HttpEye::new(&base, Some(TOKEN.into()), session.clone());
    let cfg = HandConfig {
        hover_settle: Duration::from_millis(0),
        ..HandConfig::default()
    };
    let hand = Hand::new(
        Box::new(eye),
        Box::new(log.clone()),
        Arc::clone(&approvals),
        cfg,
    );
    Rig {
        base,
        session,
        hand,
        log,
        approvals,
    }
}

impl Rig {
    fn observe(&self) -> ObservationEnvelope {
        let eye = HttpEye::new(&self.base, Some(TOKEN.into()), self.session.clone());
        match eye.observe(None).unwrap() {
            ObserveOutcome::Changed(env) => *env,
            ObserveOutcome::Unchanged => unreachable!(),
        }
    }

    fn clicks(&self) -> usize {
        self.log
            .recorded()
            .iter()
            .filter(|a| matches!(a, InputAction::Click { .. }))
            .count()
    }
}

/// Labels that occur exactly once and more than once on screen.
fn label_counts(env: &ObservationEnvelope) -> HashMap<String, Vec<&UiElement>> {
    let mut m: HashMap<String, Vec<&UiElement>> = HashMap::new();
    for e in &env.elements {
        if let Some(l) = e.label.as_deref() {
            let n = normalize(l);
            if n.len() >= 3 {
                m.entry(n).or_default().push(e);
            }
        }
    }
    m
}

fn unique_target(env: &ObservationEnvelope) -> &UiElement {
    let counts = label_counts(env);
    let mut uniques: Vec<&UiElement> = counts
        .values()
        .filter(|v| v.len() == 1)
        .map(|v| v[0])
        .filter(|e| e.safe_point.is_some())
        .collect();
    uniques.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
    uniques
        .first()
        .copied()
        .expect("the test image should have at least one unique label")
}

fn click_of(e: &UiElement, env: &ObservationEnvelope, timeout_ms: u64) -> ActRequest {
    ActRequest {
        action: ActionKind::Click,
        target: Some(TargetRef {
            id: Some(e.id.clone()),
            label: e.label.clone(),
            rev: Some(RevRef::from(&env.revision)),
            region: e.region.clone(),
            part: None,
            in_place: false,
            any_frame: false,
            bounds: Some(e.bounds),
            role: None,
        }),
        to_target: None,
        dx: None,
        dy: None,
        text: None,
        replace: false,
        keys: None,
        scroll: None,
        expect: None,
        timeout_ms: Some(timeout_ms),
        approval_id: None,
        task_asks_checkout: false,
        window: None,
    }
}

#[test]
fn e2e_click_on_a_still_screen_is_no_effect_at_the_eyes_point() {
    let mut rig = rig("edge_buttons.png");
    let env = rig.observe();
    let target = unique_target(&env).clone();
    let r = rig.hand.act(click_of(&target, &env, 800));
    assert_eq!(r.status, ActStatus::NoEffect, "{}", r.detail);
    let sp = target.safe_point.unwrap();
    let p = r.point.unwrap();
    assert!(
        (p.x - sp.x).abs() < 1.5 && (p.y - sp.y).abs() < 1.5,
        "{p:?} vs {sp:?}"
    );
    assert_eq!(rig.clicks(), 1);
}

#[test]
fn e2e_click_then_the_screen_changes_is_done() {
    let mut rig = rig("edge_buttons.png");
    let env = rig.observe();
    let target = unique_target(&env).clone();
    let (base, session) = (rig.base.clone(), rig.session.clone());
    let swap = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(600));
        show(&base, &session, "edge_forms.png");
    });
    let r = rig.hand.act(click_of(&target, &env, 8000));
    swap.join().unwrap();
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert!(!r.changed_areas.is_empty());
}

#[test]
fn e2e_lookup_by_label_only_finds_the_element() {
    let mut rig = rig("edge_buttons.png");
    let env = rig.observe();
    let target = unique_target(&env).clone();
    let mut req = click_of(&target, &env, 500);
    let t = req.target.as_mut().unwrap();
    t.id = None;
    t.rev = None;
    t.region = None;
    let r = rig.hand.act(req);
    assert!(
        matches!(r.status, ActStatus::NoEffect | ActStatus::Ambiguous),
        "the eye should find '{}': {:?} {}",
        target.label.as_deref().unwrap_or(""),
        r.status,
        r.detail
    );
}

#[test]
fn e2e_a_label_not_on_screen_is_target_lost() {
    let mut rig = rig("edge_buttons.png");
    let mut req = click_of(&unique_target(&rig.observe()).clone(), &rig.observe(), 500);
    let t = req.target.as_mut().unwrap();
    t.id = None;
    t.label = Some("zzqx no such control".into());
    let r = rig.hand.act(req);
    assert!(
        matches!(r.status, ActStatus::TargetLost | ActStatus::Ambiguous),
        "{:?} {}",
        r.status,
        r.detail
    );
    assert_eq!(rig.clicks(), 0);
}

#[test]
fn e2e_stale_id_after_the_screen_changed_is_not_clicked_blindly() {
    let mut rig = rig("edge_buttons.png");
    let env = rig.observe();
    let target = unique_target(&env).clone();
    show(&rig.base, &rig.session, "edge_forms.png");
    let mut req = click_of(&target, &env, 500);
    req.target.as_mut().unwrap().label = None;
    let r = rig.hand.act(req);
    assert_eq!(r.status, ActStatus::Stale, "{}", r.detail);
    assert_eq!(rig.clicks(), 0);
}

#[test]
fn e2e_typing_and_keys_go_through() {
    let mut rig = rig("edge_forms.png");
    let mut t = ActRequest {
        action: ActionKind::Type,
        target: None,
        to_target: None,
        dx: None,
        dy: None,
        text: Some("hello".into()),
        replace: false,
        keys: None,
        scroll: None,
        expect: None,
        timeout_ms: Some(500),
        approval_id: None,
        task_asks_checkout: false,
        window: None,
    };
    assert_eq!(rig.hand.act(t.clone()).status, ActStatus::Done);
    t.action = ActionKind::Key;
    t.text = None;
    t.keys = Some("ctrl+enter".into());
    let r = rig.hand.act(t);
    assert_eq!(r.status, ActStatus::NeedsUser);
    assert_eq!(rig.approvals.list().len(), 1);
}

#[test]
fn e2e_label_appears_on_a_new_screen() {
    let mut rig = rig("edge_buttons.png");
    let env = rig.observe();
    let target = unique_target(&env).clone();
    // Pick a label that's on the next screen but not this one.
    show(&rig.base, &rig.session, "edge_forms.png");
    let next = rig.observe();
    let here = label_counts(&env);
    let new_label = label_counts(&next)
        .into_iter()
        .find(|(l, v)| !here.contains_key(l) && v.len() == 1 && l.len() >= 4)
        .map(|(l, _)| l)
        .expect("edge_forms.png should have a label edge_buttons.png lacks");
    show(&rig.base, &rig.session, "edge_buttons.png");
    let env = rig.observe();
    let target = env
        .elements
        .iter()
        .find(|e| e.label == target.label)
        .unwrap()
        .clone();

    let (base, session) = (rig.base.clone(), rig.session.clone());
    let swap = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(600));
        show(&base, &session, "edge_forms.png");
    });
    let mut req = click_of(&target, &env, 8000);
    req.expect = Some(Expect::LabelAppears(new_label.clone()));
    let r = rig.hand.act(req);
    swap.join().unwrap();
    assert_eq!(
        r.status,
        ActStatus::Done,
        "waiting for '{new_label}': {}",
        r.detail
    );
}

#[test]
fn e2e_wrong_eye_token_is_an_error_and_sends_nothing() {
    let rig = rig("edge_buttons.png");
    let eye = HttpEye::new(&rig.base, Some("wrong".into()), rig.session.clone());
    let log = DryRun::quiet();
    let mut hand = Hand::new(
        Box::new(eye),
        Box::new(log.clone()),
        Arc::new(Approvals::new(Duration::from_secs(60), false)),
        HandConfig::default(),
    );
    let mut req = click_of(&unique_target(&rig.observe()).clone(), &rig.observe(), 500);
    req.target.as_mut().unwrap().id = None;
    let r = hand.act(req);
    assert_eq!(r.status, ActStatus::Error);
    assert!(r.detail.contains("401"), "{}", r.detail);
    assert!(log.recorded().is_empty());
}

#[test]
fn e2e_eye_not_running_is_an_error() {
    let eye = HttpEye::new("http://127.0.0.1:9", None, "nope".into());
    let log = DryRun::quiet();
    let mut hand = Hand::new(
        Box::new(eye),
        Box::new(log.clone()),
        Arc::new(Approvals::new(Duration::from_secs(60), false)),
        HandConfig::default(),
    );
    let mut req = ActRequest {
        action: ActionKind::Key,
        target: None,
        to_target: None,
        dx: None,
        dy: None,
        text: None,
        replace: false,
        keys: Some("esc".into()),
        scroll: None,
        expect: None,
        timeout_ms: Some(300),
        approval_id: None,
        task_asks_checkout: false,
        window: None,
    };
    let r = hand.act(req.clone());
    assert_eq!(r.status, ActStatus::Error);
    assert!(log.recorded().is_empty());
    req.target = Some(TargetRef {
        label: Some("x".into()),
        ..TargetRef::default()
    });
    req.action = ActionKind::Click;
    assert_eq!(hand.act(req).status, ActStatus::Error);
}

#[test]
fn e2e_unknown_session_is_an_error() {
    let rig = rig("edge_buttons.png");
    let eye = HttpEye::new(&rig.base, Some(TOKEN.into()), "no-such-session".into());
    let mut hand = Hand::new(
        Box::new(eye),
        Box::new(DryRun::quiet()),
        Arc::new(Approvals::new(Duration::from_secs(60), false)),
        HandConfig::default(),
    );
    let r = hand.act(ActRequest {
        action: ActionKind::Key,
        target: None,
        to_target: None,
        dx: None,
        dy: None,
        text: None,
        replace: false,
        keys: Some("esc".into()),
        scroll: None,
        expect: None,
        timeout_ms: Some(300),
        approval_id: None,
        task_asks_checkout: false,
        window: None,
    });
    assert_eq!(r.status, ActStatus::Error);
    assert!(r.detail.contains("404"), "{}", r.detail);
}

#[test]
fn e2e_observe_fast_tier0_and_role_hint() {
    let mut rig = rig("edge_buttons.png");
    let eye = HttpEye::new(&rig.base, Some(TOKEN.into()), rig.session.clone());
    assert!(eye.supports_fast_tier0());

    let env_t0 = match eye.observe_fast(None).unwrap() {
        ObserveOutcome::Changed(env) => *env,
        ObserveOutcome::Unchanged => panic!("expected Changed from observe_fast(None)"),
    };
    assert!(matches!(
        eye.observe_fast(Some(RevRef::from(&env_t0.revision)))
            .unwrap(),
        ObserveOutcome::Unchanged
    ));

    // Swap frame and verify observe_fast detects dirty_regions without re-running Tier-1 elements.
    show(&rig.base, &rig.session, "edge_forms.png");
    let env_t0_swap = match eye
        .observe_fast(Some(RevRef::from(&env_t0.revision)))
        .unwrap()
    {
        ObserveOutcome::Changed(env) => *env,
        ObserveOutcome::Unchanged => panic!("expected Changed after frame swap"),
    };
    assert!(!env_t0_swap.dirty_regions.is_empty());

    let env = rig.observe();
    let target = unique_target(&env).clone();
    let mut req = click_of(&target, &env, 8000);
    let t = req.target.as_mut().unwrap();
    t.id = None;
    t.rev = None;
    t.region = None;
    t.role = Some(target.role);

    let (base, session) = (rig.base.clone(), rig.session.clone());
    let swap = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1200));
        show(&base, &session, "edge_buttons.png");
    });
    let r = rig.hand.act(req);
    swap.join().unwrap();
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert!(!r.changed_areas.is_empty());
    assert!(r.changes.is_some());
}
