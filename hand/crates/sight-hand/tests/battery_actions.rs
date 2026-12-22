//! Battery: each kind of step, malformed steps, and timeouts.

mod common;

use common::*;
use std::time::Instant;

fn screen() -> FakeEye {
    one(vec![
        button("t1:1", "Compose", 10.0, 10.0),
        el(
            "t1:2",
            "Message body",
            ElementRole::TextBox,
            10.0,
            100.0,
            None,
        ),
        el(
            "t1:3",
            "Inbox list",
            ElementRole::Container,
            10.0,
            200.0,
            None,
        ),
    ])
}

fn run(req: ActRequest) -> (ActResult, Vec<InputAction>) {
    let eye = screen();
    let (mut h, log, _) = hand(&eye, false);
    let r = h.act(req);
    (r, log.recorded())
}

fn on(action: ActionKind, id: &str, label: &str) -> ActRequest {
    let mut r = click(id, label);
    r.action = action;
    r
}

// ---- normal use ----

#[test]
fn click_moves_then_clicks_left_once() {
    let (_, rec) = run(click("t1:1", "Compose"));
    assert!(matches!(rec[0], InputAction::Move { .. }));
    assert_eq!(
        rec[1],
        InputAction::Click {
            at: Point { x: 60.0, y: 20.0 },
            button: Button::Left,
            count: 1
        }
    );
}

#[test]
fn double_click_clicks_twice() {
    let (_, rec) = run(on(ActionKind::DoubleClick, "t1:1", "Compose"));
    assert!(matches!(
        rec[1],
        InputAction::Click {
            button: Button::Left,
            count: 2,
            ..
        }
    ));
}

#[test]
fn right_click_uses_the_right_button() {
    let (_, rec) = run(on(ActionKind::RightClick, "t1:1", "Compose"));
    assert!(matches!(
        rec[1],
        InputAction::Click {
            button: Button::Right,
            count: 1,
            ..
        }
    ));
}

#[test]
fn type_into_a_field_clicks_it_first() {
    let mut req = on(ActionKind::Type, "t1:2", "Message body");
    req.text = Some("hello".into());
    let (r, rec) = run(req);
    assert_eq!(r.status, ActStatus::Done);
    assert!(matches!(rec[1], InputAction::Click { .. }));
    assert_eq!(
        rec[2],
        InputAction::Type {
            text: "hello".into()
        }
    );
}

#[test]
fn type_with_replace_selects_the_old_text_first() {
    let mut req = on(ActionKind::Type, "t1:2", "Message body");
    req.text = Some("hello".into());
    req.replace = true;
    let (r, rec) = run(req);
    assert_eq!(r.status, ActStatus::Done);
    assert!(matches!(rec[1], InputAction::Click { .. }));
    assert_eq!(
        rec[2],
        InputAction::Key {
            combo: "ctrl+a".into()
        }
    );
    assert_eq!(
        rec[3],
        InputAction::Type {
            text: "hello".into()
        }
    );
}

#[test]
fn type_without_a_target_types_where_the_focus_is() {
    let mut req = step(ActionKind::Type);
    req.text = Some("hello".into());
    let (r, rec) = run(req);
    assert_eq!(r.status, ActStatus::Done);
    assert_eq!(
        rec,
        vec![InputAction::Type {
            text: "hello".into()
        }],
        "no move, no click"
    );
}

#[test]
fn type_keeps_unicode_and_emoji_intact() {
    let mut req = step(ActionKind::Type);
    req.text = Some("Ça va? 👍 日本語".into());
    let (_, rec) = run(req);
    assert_eq!(
        rec,
        vec![InputAction::Type {
            text: "Ça va? 👍 日本語".into()
        }]
    );
}

#[test]
fn key_without_a_target_just_presses() {
    let mut req = step(ActionKind::Key);
    req.keys = Some("ctrl+a".into());
    let (r, rec) = run(req);
    assert_eq!(r.status, ActStatus::Done);
    assert_eq!(
        rec,
        vec![InputAction::Key {
            combo: "ctrl+a".into()
        }]
    );
}

#[test]
fn key_with_a_target_moves_there_but_does_not_click() {
    let mut req = on(ActionKind::Key, "t1:2", "Message body");
    req.keys = Some("ctrl+a".into());
    let (_, rec) = run(req);
    assert!(matches!(rec[0], InputAction::Move { .. }));
    assert_eq!(
        rec[1],
        InputAction::Key {
            combo: "ctrl+a".into()
        }
    );
    assert_eq!(rec.len(), 2);
}

#[test]
fn scroll_over_a_target_keeps_direction() {
    for notches in [3, -3] {
        let mut req = on(ActionKind::Scroll, "t1:3", "Inbox list");
        req.scroll = Some(notches);
        let (r, rec) = run(req);
        assert_eq!(r.status, ActStatus::Done);
        assert_eq!(
            rec[1],
            InputAction::Scroll {
                at: Some(Point { x: 60.0, y: 210.0 }),
                notches
            }
        );
    }
}

#[test]
fn scroll_without_a_target_scrolls_where_the_pointer_is() {
    let mut req = step(ActionKind::Scroll);
    req.scroll = Some(-5);
    let (_, rec) = run(req);
    assert_eq!(
        rec,
        vec![InputAction::Scroll {
            at: None,
            notches: -5
        }]
    );
}

#[test]
fn defaults_for_expect() {
    let c = click("t1:1", "x");
    assert_eq!(c.expect(), Expect::Change);
    for a in [ActionKind::Type, ActionKind::Key, ActionKind::Scroll] {
        assert_eq!(step(a).expect(), Expect::None);
    }
}

// ---- malformed steps: refused before looking at the screen ----

#[test]
fn malformed_steps_are_rejected_and_send_nothing() {
    let mut cases = Vec::new();
    for a in [
        ActionKind::Click,
        ActionKind::DoubleClick,
        ActionKind::RightClick,
    ] {
        cases.push((format!("{a:?} without target"), step(a)));
    }
    let mut t = step(ActionKind::Type);
    cases.push(("type without text".into(), t.clone()));
    t.text = Some(String::new());
    cases.push(("type with empty text".into(), t));
    let mut k = step(ActionKind::Key);
    cases.push(("key without keys".into(), k.clone()));
    k.keys = Some("   ".into());
    cases.push(("key with blank keys".into(), k));
    let mut s = step(ActionKind::Scroll);
    cases.push(("scroll without amount".into(), s.clone()));
    s.scroll = Some(0);
    cases.push(("scroll by zero".into(), s));

    for (name, req) in cases {
        let eye = screen();
        let (mut h, log, _) = hand(&eye, false);
        let r = h.act(req);
        assert_eq!(r.status, ActStatus::Rejected, "{name}");
        assert!(log.recorded().is_empty(), "{name}");
        assert_eq!(
            eye.0.lock().unwrap().observe_calls,
            0,
            "{name}: shouldn't even look"
        );
    }
}

#[test]
fn malformed_json_is_refused_by_the_parser() {
    for bad in [
        r#"{"do":"teleport"}"#,
        r#"{"target":{"label":"x"}}"#,
        r#"{"do":"scroll","scroll":"lots"}"#,
        r#"{"do":"click","expect":"maybe"}"#,
        r#"{"do":"click","timeout_ms":-5}"#,
    ] {
        assert!(serde_json::from_str::<ActRequest>(bad).is_err(), "{bad}");
    }
}

#[test]
fn unknown_extra_fields_are_ignored() {
    let r: ActRequest =
        serde_json::from_str(r#"{"do":"key","keys":"esc","why":"close menu"}"#).unwrap();
    assert_eq!(r.action, ActionKind::Key);
}

#[test]
fn results_leave_out_empty_fields() {
    let eye = screen();
    let (mut h, _, _) = hand(&eye, false);
    let mut req = step(ActionKind::Key);
    req.keys = Some("esc".into());
    let json = serde_json::to_value(h.act(req)).unwrap();
    let obj = json.as_object().unwrap();
    for absent in [
        "point",
        "candidates",
        "approval_id",
        "changed_areas",
        "uncertain",
        "target_only",
    ] {
        assert!(
            !obj.contains_key(absent),
            "{absent} should be left out: {json}"
        );
    }
    assert_eq!(obj["status"], "Done");
}

// ---- timeouts ----

#[test]
fn huge_timeouts_are_capped() {
    let eye = screen();
    let cfg = HandConfig {
        max_timeout: Duration::from_millis(150),
        ..fast_cfg()
    };
    let (mut h, _) = hand_with(&eye, Box::new(DryRun::quiet()), cfg);
    let mut req = click("t1:1", "Compose");
    req.timeout_ms = Some(600_000);
    let start = Instant::now();
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::NoEffect);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "took {:?}",
        start.elapsed()
    );
}

#[test]
fn zero_timeout_still_acts_once_on_a_steady_screen() {
    let eye = screen();
    let (mut h, log, _) = hand(&eye, false);
    let mut req = click("t1:1", "Compose");
    req.timeout_ms = Some(0);
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::NoEffect);
    assert_eq!(sent(&log).len(), 1);
}

#[test]
fn elapsed_time_is_reported() {
    let eye = screen();
    let (mut h, _, _) = hand(&eye, false);
    let mut req = click("t1:1", "Compose");
    req.timeout_ms = Some(100);
    let r = h.act(req);
    assert!(r.elapsed_ms >= 100, "{}", r.elapsed_ms);
    assert!(r.dry_run);
}

#[test]
fn hover_moves_without_clicking() {
    let eye = screen();
    let (mut h, log, _) = hand(&eye, false);
    let mut req = click("t1:1", "Compose");
    req.action = ActionKind::Hover;
    req.expect = Some(Expect::None);
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    let rec = log.recorded();
    assert!(!rec.is_empty());
    assert!(rec.iter().all(|a| matches!(a, InputAction::Move { .. })));
}

#[test]
fn drag_between_two_targets_records_from_and_to() {
    let eye = screen();
    let (mut h, log, _) = hand(&eye, false);
    let mut req = click("t1:1", "Compose");
    req.action = ActionKind::Drag;
    req.to_target = Some(TargetRef {
        id: Some("t1:2".into()),
        label: Some("Message body".into()),
        rev: Some(RevRef {
            epoch: 1,
            sequence: 1,
        }),
        ..Default::default()
    });
    req.expect = Some(Expect::None);
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert!(r.point.is_some());
    assert!(r.to_point.is_some());
    assert!(log
        .recorded()
        .iter()
        .any(|a| matches!(a, InputAction::Drag { .. })));
}

#[test]
fn drag_without_destination_is_rejected() {
    let eye = screen();
    let (mut h, log, _) = hand(&eye, false);
    let mut req = click("t1:1", "Compose");
    req.action = ActionKind::Drag;
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::Rejected, "{}", r.detail);
    assert!(log.recorded().is_empty());
}
