//! Battery: the eye going away, bad frames, and input that fails.

mod common;

use common::*;

fn screen() -> Vec<UiElement> {
    vec![button("t1:1", "Compose", 10.0, 10.0)]
}

#[test]
fn eye_unreachable_from_the_start_sends_nothing() {
    let eye = one(screen());
    eye.0.lock().unwrap().fail_observe_from = Some(0);
    let (mut h, log, _) = hand(&eye, false);
    let r = h.act(click("t1:1", "Compose"));
    assert_eq!(r.status, ActStatus::Error);
    assert!(r.detail.contains("unreachable"), "{}", r.detail);
    assert!(log.recorded().is_empty());
}

#[test]
fn eye_lookup_failing_sends_nothing() {
    let eye = one(screen());
    eye.0.lock().unwrap().fail_query = true;
    let (mut h, log, _) = hand(&eye, false);
    let mut req = step(ActionKind::Click);
    req.target = Some(by_label("Compose"));
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::Error);
    assert!(r.detail.contains("503"), "{}", r.detail);
    assert!(log.recorded().is_empty());
}

#[test]
fn eye_going_away_after_the_click_says_input_was_sent() {
    let eye = one(screen());
    let (mut h, log, _) = hand(&eye, false);
    // wait_clear (1) + three samples before acting (3), then the eye dies.
    eye.0.lock().unwrap().fail_observe_from = Some(4);
    let r = h.act(click("t1:1", "Compose"));
    assert_eq!(r.status, ActStatus::Error);
    assert!(r.detail.contains("input sent"), "{}", r.detail);
    assert_eq!(sent(&log).len(), 1);
    assert!(r.point.is_some());
}

#[test]
fn eye_failing_while_taking_the_baseline_still_acts_and_says_so() {
    // Only the first look (the steady-frame check) works. Failed looks while sampling are
    // skipped, the click goes out, and the result check reports the eye problem.
    let eye = one(screen());
    eye.0.lock().unwrap().fail_observe_from = Some(1);
    let (mut h, log, _) = hand(&eye, false);
    let r = h.act(click("t1:1", "Compose"));
    assert_eq!(sent(&log).len(), 1, "{}", r.detail);
    assert_eq!(r.status, ActStatus::Error);
    assert!(r.detail.contains("input sent"), "{}", r.detail);
}

#[test]
fn every_kind_of_bad_frame_is_waited_out() {
    let bad = [
        FrameHealth::MotionBlur { score: 0.9 },
        FrameHealth::GlareOrDark { ratio: 0.8 },
        FrameHealth::Occluded {
            coverage: 0.4,
            region: BoundingBox::new(0.0, 0.0, 500.0, 500.0).unwrap(),
        },
    ];
    for health in bad {
        let eye = FakeEye::new(vec![(screen(), health.clone())]);
        let (mut h, log, _) = hand(&eye, false);
        let r = h.act(click("t1:1", "Compose"));
        assert_eq!(r.status, ActStatus::FrameUnstable, "{health:?}");
        assert!(r.before.is_some());
        assert!(log.recorded().is_empty());
    }
}

#[test]
fn a_frame_that_settles_in_time_is_used() {
    let blurry = (screen(), FrameHealth::MotionBlur { score: 0.9 });
    let eye = FakeEye::new(vec![blurry.clone(), blurry, scene(screen())]);
    eye.0.lock().unwrap().auto_until = 2;
    let (mut h, log, _) = hand(&eye, false);
    let r = h.act(click("t1:1", "Compose"));
    assert_eq!(sent(&log).len(), 1, "{}", r.detail);
}

fn failing(fail_on: Vec<&'static str>) -> (Hand, DryRun) {
    let eye = one(vec![
        button("t1:1", "Compose", 10.0, 10.0),
        el(
            "t1:2",
            "Message body",
            ElementRole::TextBox,
            10.0,
            100.0,
            None,
        ),
    ]);
    let log = DryRun::quiet();
    let (h, _) = hand_with(
        &eye,
        Box::new(Failing {
            log: log.clone(),
            fail_on,
        }),
        fast_cfg(),
    );
    (h, log)
}

#[test]
fn pointer_move_failing_stops_before_the_click() {
    let (mut h, log) = failing(vec!["move"]);
    let r = h.act(click("t1:1", "Compose"));
    assert_eq!(r.status, ActStatus::Error);
    assert!(r.detail.contains("move blocked"), "{}", r.detail);
    assert!(log.recorded().is_empty());
}

#[test]
fn click_failing_is_an_error_with_the_point() {
    let (mut h, _) = failing(vec!["click"]);
    let r = h.act(click("t1:1", "Compose"));
    assert_eq!(r.status, ActStatus::Error);
    assert_eq!(r.point, Some(Point { x: 60.0, y: 20.0 }));
}

#[test]
fn typing_failing_after_the_focus_click_is_an_error() {
    let (mut h, log) = failing(vec!["type"]);
    let mut req = click("t1:2", "Message body");
    req.action = ActionKind::Type;
    req.text = Some("hi".into());
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::Error);
    assert_eq!(sent(&log).len(), 1, "the focus click went through");
}

#[test]
fn a_failed_step_does_not_break_the_next_one() {
    let eye = one(screen());
    let (mut h, log, _) = hand(&eye, false);
    eye.0.lock().unwrap().fail_observe_from = Some(0);
    assert_eq!(h.act(click("t1:1", "Compose")).status, ActStatus::Error);
    {
        let mut s = eye.0.lock().unwrap();
        s.fail_observe_from = None;
    }
    assert_eq!(h.act(click("t1:1", "Compose")).status, ActStatus::NoEffect);
    assert_eq!(sent(&log).len(), 1);
}
