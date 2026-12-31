//! Core reflex-loop behavior against a scripted fake eye.

mod common;

use common::*;

#[test]
fn click_same_id_hits_safe_point_and_sees_change() {
    let opened = vec![el(
        "t1:9",
        "Reply",
        ElementRole::Button,
        300.0,
        400.0,
        Some("w"),
    )];
    let eye = FakeEye::new(vec![scene(inbox()), scene(opened)]);
    let (mut h, log, _) = hand(&eye, true);

    let r = h.act(click("t1:2", "James Carter | Can't wait for Thursday"));

    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert_eq!(r.point, Some(Point { x: 250.0, y: 110.0 }));
    assert_eq!(eye.queries(), 0, "the fast path shouldn't need a lookup");
    let ch = r.changes.unwrap();
    assert_eq!((ch.added, ch.removed), (1, 3));
    assert!(r.dry_run);
    assert_eq!(
        sent(&log),
        vec![InputAction::Click {
            at: Point { x: 250.0, y: 110.0 },
            button: Button::Left,
            count: 1
        }]
    );
}

#[test]
fn moved_element_is_found_again_by_label() {
    // Same label, new id and position (the list scrolled).
    let mut moved = inbox();
    moved[1] = el(
        "t1:7",
        "James Carter | Can't wait for Thursday",
        ElementRole::Container,
        200.0,
        300.0,
        Some("w"),
    );
    let eye = FakeEye::new(vec![scene(moved), scene(vec![])]);
    let (mut h, _, _) = hand(&eye, true);

    let r = h.act(click("t1:2", "James Carter | Can't wait for Thursday"));

    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert_eq!(r.point, Some(Point { x: 250.0, y: 310.0 }));
    assert_eq!(eye.queries(), 1);
}

#[test]
fn reused_id_with_a_different_label_is_not_trusted() {
    let mut shifted = inbox();
    shifted[1].label = Some("Amazon | Your order shipped".into());
    shifted[2].label = Some("Newsletter".into());
    let eye = FakeEye::new(vec![scene(shifted)]);
    let (mut h, log, _) = hand(&eye, true);

    let r = h.act(click("t1:2", "James Carter | Can't wait for Thursday"));

    assert_eq!(r.status, ActStatus::TargetLost, "{}", r.detail);
    assert!(sent(&log).is_empty(), "nothing may be sent");
}

#[test]
fn two_matches_come_back_ambiguous_and_region_narrows_them() {
    let mut two = inbox();
    two.push(el(
        "t1:4",
        "Compose",
        ElementRole::Button,
        900.0,
        10.0,
        Some("other"),
    ));
    let eye = FakeEye::new(vec![scene(two), scene(vec![])]);
    let (mut h, log, _) = hand(&eye, true);

    let mut req = click("missing", "Compose");
    let r = h.act(req.clone());
    assert_eq!(r.status, ActStatus::Ambiguous);
    assert_eq!(r.candidates.len(), 2);
    assert!(sent(&log).is_empty());

    req.target.as_mut().unwrap().region = Some("other".into());
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert_eq!(r.point, Some(Point { x: 950.0, y: 20.0 }));
}

#[test]
fn id_without_label_on_a_newer_frame_is_stale() {
    let eye = FakeEye::new(vec![scene(inbox())]);
    let (mut h, log, _) = hand(&eye, false);
    let mut req = click("t1:2", "x");
    let t = req.target.as_mut().unwrap();
    t.label = None;
    t.rev = Some(RevRef {
        epoch: 1,
        sequence: 99,
    });
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::Stale);
    assert!(sent(&log).is_empty());
}

#[test]
fn unsteady_frame_waits_then_gives_up() {
    let eye = FakeEye::new(vec![(inbox(), FrameHealth::MotionBlur { score: 0.9 })]);
    let (mut h, log, _) = hand(&eye, false);
    let r = h.act(click("t1:1", "Compose"));
    assert_eq!(r.status, ActStatus::FrameUnstable);
    assert!(sent(&log).is_empty());
}

#[test]
fn no_change_is_reported_as_no_effect() {
    let eye = FakeEye::new(vec![scene(inbox())]);
    let (mut h, log, _) = hand(&eye, false);
    let r = h.act(click("t1:1", "Compose"));
    assert_eq!(r.status, ActStatus::NoEffect);
    assert_eq!(sent(&log).len(), 1, "the click was still sent");
}

#[test]
fn label_appears_waits_for_that_label() {
    let sent = vec![el(
        "t1:5",
        "Message sent",
        ElementRole::TextLabel,
        10.0,
        900.0,
        None,
    )];
    let eye = FakeEye::new(vec![scene(inbox()), scene(sent)]);
    let (mut h, _, _) = hand(&eye, true);
    let mut req = click("t1:1", "Compose");
    req.expect = Some(Expect::LabelAppears("message sent".into()));
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
}

#[test]
fn send_needs_a_person_and_the_approval_works_once() {
    let mut screen = inbox();
    screen.push(el(
        "t1:8",
        "Send",
        ElementRole::Button,
        500.0,
        600.0,
        Some("w"),
    ));
    let eye = FakeEye::new(vec![scene(screen.clone()), scene(vec![]), scene(screen)]);
    let (mut h, log, approvals) = hand(&eye, true);

    let r = h.act(click("t1:8", "Send"));
    assert_eq!(r.status, ActStatus::NeedsUser);
    assert!(sent(&log).is_empty());
    let id = r.approval_id.clone().unwrap();

    // The agent can't skip the person: retrying with the id before approval still blocks.
    let mut retry = click("t1:8", "Send");
    retry.approval_id = Some(id.clone());
    assert_eq!(h.act(retry.clone()).status, ActStatus::NeedsUser);

    assert!(approvals
        .handle_console_line(&format!("y {id}"))
        .unwrap()
        .contains("approved"));
    let r = h.act(retry.clone());
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert_eq!(sent(&log).len(), 1);

    // Single use.
    eye.advance();
    assert_eq!(h.act(retry).status, ActStatus::NeedsUser);
}

#[test]
fn approval_for_one_step_does_not_cover_another() {
    let mut screen = inbox();
    screen.push(el(
        "t1:8",
        "Send",
        ElementRole::Button,
        500.0,
        600.0,
        Some("w"),
    ));
    screen.push(el(
        "t1:9",
        "Delete",
        ElementRole::Button,
        600.0,
        600.0,
        Some("w"),
    ));
    let eye = FakeEye::new(vec![scene(screen)]);
    let (mut h, log, approvals) = hand(&eye, false);

    let id = h.act(click("t1:8", "Send")).approval_id.unwrap();
    approvals.approve(&id);
    let mut other = click("t1:9", "Delete");
    other.approval_id = Some(id);
    assert_eq!(h.act(other).status, ActStatus::NeedsUser);
    assert!(sent(&log).is_empty());
}

#[test]
fn never_types_into_a_password_field() {
    let screen = vec![el(
        "t1:1",
        "Password",
        ElementRole::TextBox,
        10.0,
        10.0,
        None,
    )];
    let eye = FakeEye::new(vec![scene(screen)]);
    let (mut h, log, _) = hand(&eye, false);
    let mut req = click("t1:1", "Password");
    req.action = ActionKind::Type;
    req.text = Some("hunter2".into());
    assert_eq!(h.act(req).status, ActStatus::Rejected);
    assert!(sent(&log).is_empty());
}

#[test]
fn type_with_target_clicks_then_types() {
    let screen = vec![el(
        "t1:1",
        "Message body",
        ElementRole::TextBox,
        10.0,
        10.0,
        None,
    )];
    let eye = FakeEye::new(vec![scene(screen)]);
    let (mut h, log, _) = hand(&eye, false);
    let mut req = click("t1:1", "Message body");
    req.action = ActionKind::Type;
    req.text = Some("Sorry, I can't make it.".into());
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    let rec = sent(&log);
    assert!(matches!(rec[0], InputAction::Click { .. }));
    assert_eq!(
        rec[1],
        InputAction::Type {
            text: "Sorry, I can't make it.".into()
        }
    );
}

#[test]
fn ctrl_enter_is_gated() {
    let eye = FakeEye::new(vec![scene(inbox())]);
    let (mut h, log, _) = hand(&eye, false);
    let req = ActRequest {
        action: ActionKind::Key,
        target: None,
        to_target: None,
        dx: None,
        dy: None,
        text: None,
        replace: false,
        keys: Some("Control+Return".into()),
        scroll: None,
        expect: None,
        timeout_ms: None,
        approval_id: None,
        task_asks_checkout: false,
        window: None,
    };
    assert_eq!(h.act(req).status, ActStatus::NeedsUser);
    assert!(sent(&log).is_empty());
}

#[test]
fn calibrated_point_and_origin_are_used() {
    let mut e = el("t1:1", "Compose", ElementRole::Button, 10.0, 10.0, None);
    e.calibrated = Some(CalibratedTarget {
        target_x: 1000.0,
        target_y: 500.0,
        space: CoordinateSpace::CalibratedTargetPixels,
        reprojection_error: 0.5,
        transform_version: 1,
        calibrated_bounds: None,
    });
    let eye = FakeEye::new(vec![scene(vec![e.clone()]), scene(vec![])]);
    let log = DryRun::quiet();
    let cfg = HandConfig {
        origin: (1920.0, 0.0),
        ..fast_cfg()
    };
    let mut h = Hand::new(
        Box::new(eye.clone()),
        Box::new(Reacting {
            inner: log.clone(),
            eye: eye.clone(),
            on_move: false,
        }),
        Arc::new(Approvals::new(Duration::from_secs(60), false)),
        cfg,
    );
    let r = h.act(click("t1:1", "Compose"));
    assert_eq!(
        r.point,
        Some(Point {
            x: 2920.0,
            y: 500.0
        })
    );

    // Millimetre calibration is refused rather than clicked.
    e.calibrated.as_mut().unwrap().space = CoordinateSpace::CalibratedPlaneMm;
    let eye = FakeEye::new(vec![scene(vec![e])]);
    let (mut h, log, _) = hand(&eye, false);
    assert_eq!(h.act(click("t1:1", "Compose")).status, ActStatus::Rejected);
    assert!(sent(&log).is_empty());
}

#[test]
fn bad_steps_are_rejected_before_looking() {
    let eye = FakeEye::new(vec![scene(inbox())]);
    let (mut h, _, _) = hand(&eye, false);
    let mut req = click("t1:1", "Compose");
    req.target = None;
    assert_eq!(h.act(req).status, ActStatus::Rejected);
}

#[test]
fn request_json_reads_naturally() {
    let req: ActRequest = serde_json::from_str(
        r#"{"do":"click","target":{"id":"t1:31","label":"James Carter","rev":{"epoch":3,"sequence":118}},
            "expect":{"label_appears":"Reply"},"timeout_ms":3000}"#,
    )
    .unwrap();
    assert_eq!(req.action, ActionKind::Click);
    assert_eq!(req.expect(), Expect::LabelAppears("Reply".into()));
    let t: ActRequest =
        serde_json::from_str(r#"{"do":"type","text":"hi","expect":"change"}"#).unwrap();
    assert_eq!(t.expect(), Expect::Change);
}

#[test]
fn changes_in_another_window_do_not_count() {
    // The chat window keeps streaming; the click on Compose does nothing.
    let frames = (0..40).map(|n| scene(mail_screen(n))).collect();
    let eye = FakeEye::new(frames);
    two_windows(&eye);
    eye.0.lock().unwrap().auto_until = 39;
    let (mut h, log, _) = hand(&eye, false);

    let r = h.act(click("t1:1", "Compose"));

    assert_eq!(r.status, ActStatus::NoEffect, "{}", r.detail);
    assert_eq!(sent(&log).len(), 1);
}

#[test]
fn changes_in_the_target_window_still_count() {
    let mut opened = mail_screen(0);
    opened.push(el(
        "t1:5",
        "New message",
        ElementRole::TextLabel,
        300.0,
        300.0,
        Some("mail"),
    ));
    let eye = FakeEye::new(vec![scene(mail_screen(0)), scene(opened)]);
    two_windows(&eye);
    let (mut h, _, _) = hand(&eye, true);

    let r = h.act(click("t1:1", "Compose"));

    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert!(!r.uncertain);
    assert_eq!(r.changes.map(|c| c.added), Some(1));
}

#[test]
fn a_window_already_changing_makes_done_uncertain() {
    // Streaming text in the same window as the target.
    let busy = |n: usize| {
        let mut v = vec![el(
            "t1:1",
            "Memory",
            ElementRole::Button,
            10.0,
            10.0,
            Some("mail"),
        )];
        v.extend((0..n).map(|i| {
            el(
                &format!("s{i}"),
                &format!("token {i}"),
                ElementRole::TextLabel,
                300.0,
                100.0 + 30.0 * i as f32,
                Some("mail"),
            )
        }));
        v
    };
    let frames = (0..40).map(|n| scene(busy(n))).collect();
    let eye = FakeEye::new(frames);
    two_windows(&eye);
    eye.0.lock().unwrap().auto_until = 39;
    let (mut h, _, _) = hand(&eye, false);

    let r = h.act(click("t1:1", "Memory"));

    // It may still see "a change", but it must say it can't tell whose.
    if r.status == ActStatus::Done {
        assert!(
            r.uncertain,
            "streaming in the target's window must make Done uncertain"
        );
    } else {
        assert_eq!(r.status, ActStatus::NoEffect, "{}", r.detail);
    }
}

#[test]
fn label_already_on_screen_does_not_count_as_appearing() {
    let mut screen = mail_screen(0);
    screen.push(el(
        "t1:2",
        "Save",
        ElementRole::Button,
        500.0,
        10.0,
        Some("mail"),
    ));
    let mut menu = screen.clone();
    menu.push(el(
        "t1:3",
        "Save as",
        ElementRole::TextLabel,
        20.0,
        60.0,
        Some("mail"),
    ));

    // Nothing happens: "Save" was already there, so this is NoEffect.
    let eye = FakeEye::new(vec![scene(screen.clone())]);
    let (mut h, _, _) = hand(&eye, false);
    let mut req = click("t1:1", "Compose");
    req.expect = Some(Expect::LabelAppears("save".into()));
    assert_eq!(h.act(req.clone()).status, ActStatus::NoEffect);

    // A new "Save as" shows up: that counts.
    let eye = FakeEye::new(vec![scene(screen), scene(menu)]);
    let (mut h, _, _) = hand(&eye, true);
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
}

#[test]
fn a_change_with_no_new_text_still_counts() {
    // Ticking a checkbox: the element list is identical, only pixels inside its box change.
    let eye = FakeEye::new(vec![scene(checkbox_screen()), scene(checkbox_screen())]);
    two_windows(&eye);
    eye.0.lock().unwrap().dirty[1] = Some(vec![bb(96.0, 96.0, 32.0, 32.0)]);
    let (mut h, _, _) = hand(&eye, true);

    let r = h.act(click("t1:1", "Remember me"));

    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert_eq!(r.changed_areas, vec![bb(96.0, 96.0, 32.0, 32.0)]);
    assert!(r.target_only, "only the checkbox itself changed");
    assert_eq!(r.changes.map(|c| c.added + c.removed), Some(0));
}

#[test]
fn hover_highlight_is_not_mistaken_for_the_result() {
    // Frame 1: the pointer arrives and the target lights up. Frame 2: the click does nothing.
    let s = checkbox_screen();
    let eye = FakeEye::new(vec![scene(s.clone()), scene(s.clone()), scene(s)]);
    two_windows(&eye);
    eye.0.lock().unwrap().dirty[1] = Some(vec![bb(96.0, 96.0, 128.0, 32.0)]);
    let (mut h, log) = hover_hand(&eye);

    let r = h.act(click("t1:1", "Remember me"));

    assert_eq!(r.status, ActStatus::NoEffect, "{}", r.detail);
    // The pointer moved first, then clicked.
    let rec = log.recorded();
    assert!(matches!(rec[0], InputAction::Move { .. }));
    assert!(matches!(rec[1], InputAction::Click { .. }));
}

#[test]
fn a_tick_after_a_hover_still_counts() {
    // Hover lights the box up (frame 1), then the click ticks it (frame 2), same spot.
    let s = checkbox_screen();
    let eye = FakeEye::new(vec![scene(s.clone()), scene(s.clone()), scene(s)]);
    two_windows(&eye);
    {
        let mut st = eye.0.lock().unwrap();
        st.dirty[1] = Some(vec![bb(96.0, 96.0, 128.0, 32.0)]);
        st.dirty[2] = Some(vec![bb(96.0, 96.0, 32.0, 32.0)]);
    }
    let (mut h, _) = hover_hand(&eye);

    let r = h.act(click("t1:1", "Remember me"));

    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert!(!r.uncertain);
}

#[test]
fn pixels_changing_in_another_window_do_not_count() {
    let eye = FakeEye::new(vec![scene(checkbox_screen()), scene(checkbox_screen())]);
    two_windows(&eye);
    eye.0.lock().unwrap().dirty[1] = Some(vec![bb(1500.0, 500.0, 64.0, 32.0)]);
    let (mut h, _, _) = hand(&eye, true);

    let r = h.act(click("t1:1", "Remember me"));

    assert_eq!(r.status, ActStatus::NoEffect, "{}", r.detail);
}

#[test]
fn pixels_already_changing_before_the_click_are_masked() {
    // A spinner in the mail window changes on every frame, before and after the click.
    let s = checkbox_screen();
    let frames = (0..40).map(|_| scene(s.clone())).collect();
    let eye = FakeEye::new(frames);
    two_windows(&eye);
    {
        let mut st = eye.0.lock().unwrap();
        st.auto_until = 39;
        for d in st.dirty.iter_mut().skip(1) {
            *d = Some(vec![bb(600.0, 600.0, 32.0, 32.0)]);
        }
    }
    let (mut h, _, _) = hand(&eye, false);

    let r = h.act(click("t1:1", "Remember me"));

    assert_eq!(r.status, ActStatus::NoEffect, "{}", r.detail);
}

#[test]
fn text_read_differently_without_pixel_changes_is_no_effect() {
    // The eye re-reads a label one letter differently, but no pixels changed.
    let mut reread = checkbox_screen();
    reread[0].label = Some("Rernember me".into());
    let eye = FakeEye::new(vec![scene(checkbox_screen()), scene(reread)]);
    two_windows(&eye);
    eye.0.lock().unwrap().dirty[1] = Some(Vec::new());
    let (mut h, _, _) = hand(&eye, true);

    let r = h.act(click("t1:1", "Remember me"));

    assert_eq!(r.status, ActStatus::NoEffect, "{}", r.detail);
}

#[test]
fn a_spinner_far_away_does_not_make_a_real_result_uncertain() {
    // A spinner at (600, 600) changes on every frame. The click opens a menu at (100, 300).
    let s = checkbox_screen();
    let eye = FakeEye::new((0..5).map(|_| scene(s.clone())).collect());
    two_windows(&eye);
    {
        let mut st = eye.0.lock().unwrap();
        st.auto_until = 3;
        for d in &mut st.dirty[1..=3] {
            *d = Some(vec![bb(600.0, 600.0, 32.0, 32.0)]);
        }
        st.dirty[4] = Some(vec![
            bb(600.0, 600.0, 32.0, 32.0),
            bb(96.0, 288.0, 224.0, 160.0),
        ]);
    }
    let (mut h, _, _) = hand(&eye, true);

    let r = h.act(click("t1:1", "Remember me"));

    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert!(!r.uncertain, "{}", r.detail);
    assert!(!r.target_only);
    assert_eq!(r.changed_areas, vec![bb(96.0, 288.0, 224.0, 160.0)]);
}

#[test]
fn a_change_right_next_to_a_busy_spot_is_uncertain() {
    // Streaming text: lines appear one under another, so the next line lands right below the
    // ones that were already changing.
    let s = checkbox_screen();
    let eye = FakeEye::new((0..5).map(|_| scene(s.clone())).collect());
    two_windows(&eye);
    {
        let mut st = eye.0.lock().unwrap();
        st.auto_until = 3;
        for (i, d) in st.dirty.iter_mut().enumerate().take(4).skip(1) {
            *d = Some(vec![bb(300.0, 300.0 + 32.0 * i as f32, 400.0, 32.0)]);
        }
        st.dirty[4] = Some(vec![bb(300.0, 448.0, 400.0, 32.0)]);
    }
    let (mut h, _, _) = hand(&eye, true);

    let r = h.act(click("t1:1", "Remember me"));

    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert!(r.uncertain, "{}", r.detail);
}

/// The address bar opens with a movement of its own (ctrl+l); the text typed next lands on that spot.
fn typed_on_a_moving_spot(shown: &str) -> ActStatus {
    let mut after = checkbox_screen();
    after.push(el(
        "a1",
        shown,
        ElementRole::TextBox,
        300.0,
        60.0,
        Some("mail"),
    ));
    let eye = FakeEye::new(vec![
        scene(checkbox_screen()),
        scene(checkbox_screen()),
        scene(checkbox_screen()),
        scene(after),
    ]);
    two_windows(&eye);
    {
        let mut st = eye.0.lock().unwrap();
        st.auto_until = 2;
        for d in st.dirty.iter_mut().skip(1) {
            *d = Some(vec![bb(300.0, 50.0, 400.0, 32.0)]);
        }
    }
    let (mut h, _, _) = hand(&eye, true);
    let mut req = click("t1:1", "Remember me");
    req.action = ActionKind::Type;
    req.target = None;
    req.text = Some("https://example.com/shop/lamps".into());
    req.expect = Some(Expect::Change);
    req.timeout_ms = Some(300);
    h.act(req).status
}

#[test]
fn text_typed_where_something_moved_counts_when_it_can_be_read() {
    assert_eq!(
        typed_on_a_moving_spot("https://example.com/shop/lamps"),
        ActStatus::Done
    );
    assert_eq!(
        typed_on_a_moving_spot("example.org/other"),
        ActStatus::NoEffect
    );
}

/// The card around a "+" lights up under the pointer and is ignored; the amount in it counts.
fn plus_on_a_card_that_lights_up(amount_after: &str) -> ActResult {
    let card = |amount: &str| {
        let mut v = checkbox_screen();
        v.push(el(
            "p1",
            "Add",
            ElementRole::Icon,
            300.0,
            300.0,
            Some("mail"),
        ));
        v.push(el(
            "n1",
            amount,
            ElementRole::TextBox,
            250.0,
            300.0,
            Some("mail"),
        ));
        scene(v)
    };
    let eye = FakeEye::new(vec![card("1"), card("1"), card("1"), card(amount_after)]);
    two_windows(&eye);
    {
        let mut st = eye.0.lock().unwrap();
        st.auto_until = 2;
        for d in st.dirty.iter_mut().skip(1) {
            *d = Some(vec![bb(200.0, 100.0, 300.0, 400.0)]);
        }
    }
    let (mut h, _, _) = hand(&eye, true);
    let mut req = click("p1", "Add");
    req.timeout_ms = Some(300);
    h.act(req)
}

#[test]
fn an_amount_that_changed_beside_the_button_counts_on_a_card_that_lights_up() {
    let r = plus_on_a_card_that_lights_up("2");
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert_eq!(r.detail, "beside it 1 became 2");
    assert_eq!(
        plus_on_a_card_that_lights_up("1").status,
        ActStatus::NoEffect
    );
}
