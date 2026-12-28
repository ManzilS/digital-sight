//! Battery: finding the target and turning it into a point.

mod common;

use common::*;
use sight_core::{ElementPart, PartKind};

fn act_on(eye: &FakeEye, req: ActRequest) -> (ActResult, Vec<InputAction>, usize) {
    let (mut h, log, _) = hand(eye, false);
    let r = h.act(req);
    (r, sent(&log), eye.queries())
}

// ---- normal use ----

#[test]
fn normal_click_by_id_and_label() {
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    let (r, sent, queries) = act_on(&eye, click("t1:1", "Compose"));
    assert_eq!(r.point, Some(Point { x: 60.0, y: 20.0 }));
    assert_eq!(sent.len(), 1);
    assert_eq!(queries, 0);
}

#[test]
fn normal_click_by_label_only() {
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    let mut req = step(ActionKind::Click);
    req.target = Some(by_label("Compose"));
    let (r, sent, queries) = act_on(&eye, req);
    assert_eq!(r.point, Some(Point { x: 60.0, y: 20.0 }));
    assert_eq!(sent.len(), 1);
    assert_eq!(queries, 1);
}

// ---- labels ----

#[test]
fn label_match_ignores_case_spacing_and_punctuation() {
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    let (r, _, queries) = act_on(&eye, click("t1:1", "  COMPOSE!! "));
    assert!(r.point.is_some(), "{}", r.detail);
    assert_eq!(queries, 0, "should match on the fast path");
}

#[test]
fn unicode_labels_match() {
    let eye = one(vec![button("t1:1", "Envoyer → Ünïcode", 10.0, 10.0)]);
    let (r, _, queries) = act_on(&eye, click("t1:1", "envoyer ÜNÏCODE"));
    assert!(r.point.is_some(), "{}", r.detail);
    assert_eq!(queries, 0);
}

#[test]
fn a_one_letter_misread_is_not_a_match() {
    // Exact match after normalizing: the eye reading "Cornpose" isn't trusted as "Compose".
    let eye = one(vec![button("t1:1", "Cornpose", 10.0, 10.0)]);
    let (r, sent, _) = act_on(&eye, click("t1:1", "Compose"));
    assert_eq!(r.status, ActStatus::TargetLost, "{}", r.detail);
    assert!(sent.is_empty());
}

#[test]
fn blank_label_and_no_id_is_stale() {
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    let mut req = step(ActionKind::Click);
    req.target = Some(by_label("   "));
    let (r, sent, _) = act_on(&eye, req);
    assert_eq!(r.status, ActStatus::Stale);
    assert!(sent.is_empty());
}

#[test]
fn label_not_on_screen_is_target_lost() {
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    let mut req = step(ActionKind::Click);
    req.target = Some(by_label("Inbox"));
    let (r, sent, _) = act_on(&eye, req);
    assert_eq!(r.status, ActStatus::TargetLost);
    assert!(sent.is_empty());
}

// ---- ids and revisions ----

#[test]
fn id_alone_is_trusted_on_the_same_frame() {
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    let mut req = click("t1:1", "x");
    req.target.as_mut().unwrap().label = None; // rev (1, 1) is the current frame
    let (r, sent, _) = act_on(&eye, req);
    assert_ne!(r.status, ActStatus::Stale, "{}", r.detail);
    assert_eq!(sent.len(), 1);
}

#[test]
fn id_alone_without_a_rev_is_stale() {
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    let mut req = click("t1:1", "x");
    let t = req.target.as_mut().unwrap();
    t.label = None;
    t.rev = None;
    let (r, sent, _) = act_on(&eye, req);
    assert_eq!(r.status, ActStatus::Stale);
    assert!(sent.is_empty());
}

/// A nameless control seen on an earlier frame under another id, at (10, 10).
fn nameless(role: ElementRole, now: Vec<UiElement>) -> (ActResult, Vec<InputAction>) {
    let eye = one(now);
    let mut req = click("t1:7", "x");
    let t = req.target.as_mut().unwrap();
    t.label = None;
    t.role = Some(role);
    t.bounds = Some(BoundingBox::new(10.0, 10.0, 100.0, 20.0).unwrap());
    t.rev = Some(RevRef {
        epoch: 1,
        sequence: 99,
    });
    let (r, sent, _) = act_on(&eye, req);
    (r, sent)
}

fn blank(id: &str, role: ElementRole, x: f32, y: f32) -> UiElement {
    let mut e = el(id, "x", role, x, y, None);
    e.label = None;
    e
}

#[test]
fn a_nameless_text_box_is_found_again_in_its_place() {
    let field = ElementRole::TextBox;
    let (r, sent) = nameless(field, vec![blank("t1:9", field, 12.0, 11.0)]);
    assert_eq!(r.point, Some(Point { x: 62.0, y: 21.0 }), "{}", r.detail);
    assert_eq!(sent.len(), 1);
    // moved away, or two of them there
    for now in [
        vec![blank("t1:9", field, 10.0, 40.0)],
        vec![
            blank("t1:8", field, 10.0, 10.0),
            blank("t1:9", field, 12.0, 11.0),
        ],
    ] {
        let (r, sent) = nameless(field, now);
        assert_eq!(r.status, ActStatus::Stale);
        assert!(sent.is_empty());
    }
}

#[test]
fn a_nameless_button_in_the_same_place_is_not_trusted() {
    let b = ElementRole::Button;
    let (r, sent) = nameless(b, vec![blank("t1:9", b, 10.0, 10.0)]);
    assert_eq!(r.status, ActStatus::Stale);
    assert!(sent.is_empty());
}

#[test]
fn id_gone_but_label_present_is_found_again() {
    let eye = one(vec![button("t1:9", "Compose", 400.0, 10.0)]);
    let (r, _, queries) = act_on(&eye, click("t1:1", "Compose"));
    assert_eq!(r.point, Some(Point { x: 450.0, y: 20.0 }));
    assert_eq!(queries, 1);
}

// ---- lookups ----

#[test]
fn region_filter_that_removes_everything_is_target_lost() {
    let eye = one(vec![el(
        "t1:1",
        "Compose",
        ElementRole::Button,
        10.0,
        10.0,
        Some("mail"),
    )]);
    let mut req = step(ActionKind::Click);
    req.target = Some(TargetRef {
        region: Some("chat".into()),
        ..by_label("Compose")
    });
    let (r, sent, _) = act_on(&eye, req);
    assert_eq!(r.status, ActStatus::TargetLost);
    assert!(sent.is_empty());
}

#[test]
fn eye_says_found_with_several_candidates_takes_its_first() {
    let eye = one(vec![
        button("t1:1", "Compose", 10.0, 10.0),
        button("t1:2", "Compose", 500.0, 10.0),
    ]);
    eye.0.lock().unwrap().query_status = Some(QueryStatus::Found);
    let mut req = step(ActionKind::Click);
    req.target = Some(by_label("Compose"));
    let (r, _, _) = act_on(&eye, req);
    assert_eq!(r.point, Some(Point { x: 60.0, y: 20.0 }));
}

#[test]
fn eye_says_ambiguous_returns_every_candidate() {
    let eye = one(vec![
        button("t1:1", "OK", 10.0, 10.0),
        button("t1:2", "OK", 500.0, 10.0),
        button("t1:3", "OK", 900.0, 10.0),
    ]);
    let mut req = step(ActionKind::Click);
    req.target = Some(by_label("OK"));
    let (r, sent, _) = act_on(&eye, req);
    assert_eq!(r.status, ActStatus::Ambiguous);
    assert_eq!(r.candidates.len(), 3);
    assert!(sent.is_empty());
}

#[test]
fn lookup_during_an_unstable_frame_is_frame_unstable() {
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    eye.0.lock().unwrap().query_status = Some(QueryStatus::FrameUnstable);
    let mut req = step(ActionKind::Click);
    req.target = Some(by_label("Compose"));
    let (r, sent, _) = act_on(&eye, req);
    assert_eq!(r.status, ActStatus::FrameUnstable);
    assert!(sent.is_empty());
}

#[test]
fn lookup_on_a_stale_eye_is_stale() {
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    eye.0.lock().unwrap().query_status = Some(QueryStatus::Stale);
    let mut req = step(ActionKind::Click);
    req.target = Some(by_label("Compose"));
    let (r, sent, _) = act_on(&eye, req);
    assert_eq!(r.status, ActStatus::Stale);
    assert!(sent.is_empty());
}

#[test]
fn many_elements_still_take_the_fast_path() {
    let mut els: Vec<UiElement> = (0..2000)
        .map(|i| {
            button(
                &format!("t1:{i}"),
                &format!("row {i}"),
                (i % 20) as f32 * 100.0,
                (i / 20) as f32 * 25.0,
            )
        })
        .collect();
    els.push(button("t1:target", "Compose", 5.0, 5.0));
    let eye = one(els);
    let (r, _, queries) = act_on(&eye, click("t1:target", "Compose"));
    assert_eq!(r.point, Some(Point { x: 55.0, y: 15.0 }));
    assert_eq!(queries, 0);
}

// ---- parts ----

fn shortcut() -> UiElement {
    let mut e = el("t1:1", "Recycle Bin", ElementRole::Icon, 0.0, 0.0, None);
    e.bounds = BoundingBox::new(0.0, 0.0, 70.0, 70.0).unwrap();
    e.safe_point = Some(SafePoint::new(35.0, 25.0, 2.0).unwrap());
    e.parts = vec![
        ElementPart::new(
            PartKind::Icon,
            None,
            BoundingBox::new(0.0, 0.0, 70.0, 50.0).unwrap(),
        ),
        ElementPart::new(
            PartKind::Text,
            Some("Recycle Bin".into()),
            BoundingBox::new(2.0, 52.0, 66.0, 16.0).unwrap(),
        ),
    ];
    e
}

#[test]
fn part_text_aims_at_the_caption() {
    let eye = one(vec![shortcut()]);
    let mut req = click("t1:1", "Recycle Bin");
    req.target.as_mut().unwrap().part = Some(PartKind::Text);
    let (r, _, _) = act_on(&eye, req);
    let p = r.point.unwrap();
    assert!(
        p.y >= 52.0 && p.y <= 68.0,
        "should click the caption, got {p:?}"
    );
}

#[test]
fn asking_for_a_part_the_element_lacks_keeps_the_element() {
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    let mut req = click("t1:1", "Compose");
    req.target.as_mut().unwrap().part = Some(PartKind::Text);
    let (r, _, _) = act_on(&eye, req);
    assert_eq!(r.point, Some(Point { x: 60.0, y: 20.0 }));
}

// ---- points ----

#[test]
fn no_safe_point_uses_the_box_center() {
    let mut b = button("t1:1", "Compose", 10.0, 10.0);
    b.safe_point = None;
    let eye = one(vec![b]);
    let (r, _, _) = act_on(&eye, click("t1:1", "Compose"));
    assert_eq!(r.point, Some(Point { x: 60.0, y: 20.0 }));
}

#[test]
fn a_safe_point_outside_its_box_is_pulled_inside() {
    let mut b = button("t1:1", "Compose", 10.0, 10.0);
    b.safe_point = Some(SafePoint::new(5000.0, -50.0, 0.0).unwrap());
    let eye = one(vec![b]);
    let (r, _, _) = act_on(&eye, click("t1:1", "Compose"));
    assert_eq!(r.point, Some(Point { x: 109.0, y: 10.0 }));
}

#[test]
fn raw_pixels_turned_off_refuses_uncalibrated_targets() {
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    let log = DryRun::quiet();
    let cfg = HandConfig {
        allow_raw_pixels: false,
        ..fast_cfg()
    };
    let (mut h, _) = hand_with(&eye, Box::new(log.clone()), cfg);
    let r = h.act(click("t1:1", "Compose"));
    assert_eq!(r.status, ActStatus::Rejected);
    assert!(log.recorded().is_empty(), "not even a pointer move");
}

#[test]
fn calibrated_in_raw_space_uses_the_safe_point() {
    let mut b = button("t1:1", "Compose", 10.0, 10.0);
    b.calibrated = Some(CalibratedTarget {
        target_x: 9999.0,
        target_y: 9999.0,
        space: CoordinateSpace::RawFramePixels,
        reprojection_error: 0.0,
        transform_version: 1,
        calibrated_bounds: None,
    });
    let eye = one(vec![b]);
    let (r, _, _) = act_on(&eye, click("t1:1", "Compose"));
    assert_eq!(r.point, Some(Point { x: 60.0, y: 20.0 }));
}

#[test]
fn a_monitor_left_of_the_main_one_gives_negative_points() {
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    let cfg = HandConfig {
        origin: (-2560.0, -97.0),
        ..fast_cfg()
    };
    let (mut h, _) = hand_with(&eye, Box::new(DryRun::quiet()), cfg);
    let r = h.act(click("t1:1", "Compose"));
    assert_eq!(
        r.point,
        Some(Point {
            x: -2500.0,
            y: -77.0
        })
    );
}

#[test]
fn the_pointer_moves_to_the_same_point_it_clicks() {
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    let (mut h, log, _) = hand(&eye, false);
    h.act(click("t1:1", "Compose"));
    let rec = log.recorded();
    assert_eq!(rec.len(), 2);
    let InputAction::Move { at: moved } = rec[0] else {
        panic!("first should be a move: {rec:?}")
    };
    let InputAction::Click { at: clicked, .. } = rec[1] else {
        panic!("second should be a click: {rec:?}")
    };
    assert_eq!(moved, clicked);
}

// ---- the same label elsewhere on screen (found live: a chat window showing the word "File") ----

fn file_twice() -> FakeEye {
    let mut chat = el("t1:50", "File", ElementRole::TextLabel, 1500.0, 600.0, None);
    chat.confidence = 0.95;
    one(vec![
        el("t1:2", "File", ElementRole::Icon, 204.0, 190.0, None),
        chat,
    ])
}

fn file_by_label(bounds: Option<BoundingBox>) -> ActRequest {
    let mut req = step(ActionKind::Click);
    req.target = Some(TargetRef {
        bounds,
        ..by_label("File")
    });
    req
}

#[test]
fn same_label_elsewhere_is_ambiguous_without_a_position() {
    let (r, sent, _) = act_on(&file_twice(), file_by_label(None));
    assert_eq!(r.status, ActStatus::Ambiguous);
    assert!(sent.is_empty());
}

#[test]
fn same_label_elsewhere_picks_the_one_where_the_agent_saw_it() {
    // The id changed between looks (the screen was busy), so the lookup runs; the position
    // the agent passed picks the right "File".
    let mut req = file_by_label(Some(BoundingBox::new(204.0, 190.0, 100.0, 20.0).unwrap()));
    req.target.as_mut().unwrap().id = Some("t1:999".into());
    let (r, sent, _) = act_on(&file_twice(), req);
    assert_eq!(r.point, Some(Point { x: 254.0, y: 200.0 }), "{}", r.detail);
    assert_eq!(sent.len(), 1);
}

#[test]
fn a_small_shift_still_counts_as_the_same_place() {
    let req = file_by_label(Some(BoundingBox::new(190.0, 180.0, 100.0, 20.0).unwrap()));
    let (r, _, _) = act_on(&file_twice(), req);
    assert_eq!(r.point, Some(Point { x: 254.0, y: 200.0 }), "{}", r.detail);
}

#[test]
fn a_position_where_neither_is_now_stays_ambiguous() {
    let req = file_by_label(Some(BoundingBox::new(800.0, 800.0, 100.0, 20.0).unwrap()));
    let (r, sent, _) = act_on(&file_twice(), req);
    assert_eq!(r.status, ActStatus::Ambiguous);
    assert!(sent.is_empty());
}

#[test]
fn a_reused_id_on_a_list_that_moved_is_not_clicked() {
    // Firefox's survey bar went away between the look and the click: every row moved up 40 px and
    // ids were dealt again, so "t1:7" is now another row's "Select" (flights 2026-12-22_1532 t3
    // picked the $239 flight for the $214 one).
    let eye = one(vec![
        button("t1:7", "Select", 1010.0, 390.0),
        button("t1:3", "Select", 1010.0, 480.0),
        button("t1:5", "Select", 1010.0, 560.0),
    ]);
    let mut req = click("t1:7", "Select");
    let t = req.target.as_mut().unwrap();
    t.rev = Some(RevRef {
        epoch: 1,
        sequence: 99,
    });
    t.bounds = Some(BoundingBox::new(1010.0, 520.0, 100.0, 20.0).unwrap());
    let (r, sent, _) = act_on(&eye, req);
    assert!(sent.is_empty(), "{:?} {}", r.point, r.detail);
}

#[test]
fn a_reused_id_still_in_its_place_is_clicked_without_a_lookup() {
    let eye = one(vec![
        button("t1:7", "Select", 1010.0, 520.0),
        button("t1:3", "Select", 1010.0, 440.0),
    ]);
    let mut req = click("t1:7", "Select");
    let t = req.target.as_mut().unwrap();
    t.rev = Some(RevRef {
        epoch: 1,
        sequence: 99,
    });
    t.bounds = Some(BoundingBox::new(1010.0, 522.0, 100.0, 20.0).unwrap());
    let (r, sent, queries) = act_on(&eye, req);
    assert_eq!(
        r.point,
        Some(Point {
            x: 1060.0,
            y: 530.0
        }),
        "{}",
        r.detail
    );
    assert_eq!((sent.len(), queries), (1, 0));
}

#[test]
fn two_neighbours_with_the_same_label_are_not_merged() {
    // Two separate "OK" buttons side by side: a position near both doesn't pick one.
    let eye = one(vec![
        button("t1:1", "OK", 100.0, 100.0),
        button("t1:2", "OK", 210.0, 100.0),
    ]);
    let (r, sent, _) = act_on(
        &eye,
        file_by_label(None).tap_label(
            "OK",
            Some(BoundingBox::new(150.0, 100.0, 100.0, 20.0).unwrap()),
        ),
    );
    assert_eq!(r.status, ActStatus::Ambiguous, "{}", r.detail);
    assert!(sent.is_empty());
}

#[test]
fn one_control_found_twice_is_one_target() {
    // The eye reports an icon and its text for the same control, overlapping.
    let mut text = el("t1:3", "File", ElementRole::TextLabel, 210.0, 195.0, None);
    text.confidence = 0.95;
    let mut icon = el("t1:2", "File", ElementRole::Icon, 204.0, 190.0, None);
    icon.confidence = 0.6;
    let eye = one(vec![icon, text]);
    let (r, sent, _) = act_on(&eye, file_by_label(None));
    assert_eq!(
        r.point,
        Some(Point { x: 260.0, y: 205.0 }),
        "the more confident one: {}",
        r.detail
    );
    assert_eq!(sent.len(), 1);
}

trait TapLabel {
    fn tap_label(self, label: &str, bounds: Option<BoundingBox>) -> Self;
}

impl TapLabel for ActRequest {
    fn tap_label(mut self, label: &str, bounds: Option<BoundingBox>) -> Self {
        self.target = Some(TargetRef {
            bounds,
            ..by_label(label)
        });
        self
    }
}

// ---- role_hint and bounds-only targets ----

#[test]
fn role_hint_is_forwarded_and_disambiguates_textbox_from_icon() {
    let eye = one(vec![
        el("t1:1", "Search", ElementRole::Icon, 10.0, 10.0, None),
        el("t1:2", "Search", ElementRole::TextBox, 200.0, 10.0, None),
    ]);
    let mut req = step(ActionKind::Click);
    req.target = Some(TargetRef {
        role: Some(ElementRole::TextBox),
        ..by_label("Search")
    });
    let (r, sent, queries) = act_on(&eye, req);
    assert_eq!(r.point, Some(Point { x: 250.0, y: 20.0 }), "{}", r.detail);
    assert_eq!(sent.len(), 1);
    assert_eq!(queries, 1);
    assert_eq!(
        eye.0
            .lock()
            .unwrap()
            .last_query
            .as_ref()
            .and_then(|q| q.role_hint),
        Some(ElementRole::TextBox)
    );
}

#[test]
fn cached_id_with_mismatched_role_on_different_rev_requeries() {
    let eye = one(vec![
        el("t1:1", "Search", ElementRole::Icon, 10.0, 10.0, None),
        el("t1:2", "Search", ElementRole::TextBox, 200.0, 10.0, None),
    ]);
    let mut req = click("t1:1", "Search");
    let t = req.target.as_mut().unwrap();
    t.rev = Some(RevRef {
        epoch: 1,
        sequence: 99,
    });
    t.role = Some(ElementRole::TextBox);
    let (r, sent, queries) = act_on(&eye, req);
    assert_eq!(r.point, Some(Point { x: 250.0, y: 20.0 }), "{}", r.detail);
    assert_eq!(sent.len(), 1);
    assert_eq!(queries, 1);
}

#[test]
fn bounds_only_target_resolves_on_current_rev_and_is_stale_on_old_rev() {
    let eye = one(vec![]);
    let bounds = BoundingBox::new(100.0, 200.0, 400.0, 300.0).unwrap();

    let mut req = step(ActionKind::Click);
    req.target = Some(TargetRef {
        bounds: Some(bounds),
        rev: Some(RevRef {
            epoch: 1,
            sequence: 1,
        }),
        ..TargetRef::default()
    });
    let (r, sent, queries) = act_on(&eye, req);
    assert_eq!(r.point, Some(Point { x: 300.0, y: 350.0 }), "{}", r.detail);
    assert_eq!(
        r.element.as_ref().map(|e| (e.id.as_str(), e.role)),
        Some(("bounds-target", ElementRole::TextBox))
    );
    assert_eq!(sent.len(), 1);
    assert_eq!(queries, 0);

    let mut stale_req = step(ActionKind::Click);
    stale_req.target = Some(TargetRef {
        bounds: Some(bounds),
        rev: Some(RevRef {
            epoch: 1,
            sequence: 99,
        }),
        ..TargetRef::default()
    });
    let (r_stale, sent_stale, _) = act_on(&eye, stale_req);
    assert_eq!(r_stale.status, ActStatus::Stale);
    assert!(sent_stale.is_empty());

    // the caller has checked that the page stands still: a later frame will do, another epoch not
    let later = |epoch: u64| {
        let mut req = step(ActionKind::Click);
        req.target = Some(TargetRef {
            bounds: Some(bounds),
            rev: Some(RevRef {
                epoch,
                sequence: 99,
            }),
            any_frame: true,
            ..TargetRef::default()
        });
        act_on(&eye, req)
    };
    let (r, sent, _) = later(1);
    assert_eq!(r.point, Some(Point { x: 300.0, y: 350.0 }), "{}", r.detail);
    assert_eq!(sent.len(), 1);
    let (r, sent, _) = later(2);
    assert_eq!(r.status, ActStatus::Stale);
    assert!(sent.is_empty());
}

#[test]
fn in_place_never_takes_the_same_name_elsewhere() {
    // a new frame, the id gone; the only "Menu" left is the browser's own
    let at = |x: f32| {
        let eye = one(vec![button("t1:9", "Menu", x, 10.0)]);
        let mut req = click("t1:1", "Menu");
        let t = req.target.as_mut().unwrap();
        t.bounds = Some(BoundingBox {
            x: 400.0,
            y: 10.0,
            width: 100.0,
            height: 20.0,
        });
        t.in_place = true;
        act_on(&eye, req)
    };
    let (r, sent, _) = at(900.0);
    assert_eq!(r.status, ActStatus::TargetLost);
    assert!(sent.is_empty());
    let (r, sent, _) = at(404.0);
    assert!(!sent.is_empty(), "{}", r.detail);
}
