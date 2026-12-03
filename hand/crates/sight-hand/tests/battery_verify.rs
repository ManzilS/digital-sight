//! Battery: deciding whether a step worked.

mod common;

use common::*;

fn base() -> Vec<UiElement> {
    vec![el(
        "t1:1",
        "Compose",
        ElementRole::Button,
        100.0,
        100.0,
        Some("mail"),
    )]
}

/// Frames: 0 = before, then `after` frames that follow the click one by one.
fn eye_with(
    after: Vec<(Vec<UiElement>, FrameHealth)>,
    dirty_after: Vec<Option<Vec<BoundingBox>>>,
) -> FakeEye {
    let mut frames = vec![scene(base())];
    frames.extend(after);
    let eye = FakeEye::new(frames);
    {
        let mut s = eye.0.lock().unwrap();
        s.regions = vec![
            window("mail", 0.0, 0.0, 1000.0, 1000.0),
            window("chat", 1200.0, 0.0, 1000.0, 1000.0),
        ];
        for (i, d) in dirty_after.into_iter().enumerate() {
            s.dirty[i + 1] = d;
        }
    }
    eye
}

fn act(eye: &FakeEye, expect: Option<Expect>, timeout_ms: u64) -> ActResult {
    let (mut h, _, _) = hand(eye, true);
    let mut req = click("t1:1", "Compose");
    req.expect = expect;
    req.timeout_ms = Some(timeout_ms);
    h.act(req)
}

// ---- normal use ----

#[test]
fn a_dialog_opening_is_done_with_its_area() {
    let mut after = base();
    after.push(el(
        "t1:2",
        "New message",
        ElementRole::TextLabel,
        300.0,
        300.0,
        Some("mail"),
    ));
    let eye = eye_with(
        vec![scene(after)],
        vec![Some(vec![bb(288.0, 288.0, 128.0, 64.0)])],
    );
    let r = act(&eye, None, 500);
    assert_eq!(r.status, ActStatus::Done);
    assert!(!r.uncertain && !r.target_only);
    assert_eq!(r.changed_areas, vec![bb(288.0, 288.0, 128.0, 64.0)]);
    assert_eq!(r.changes.map(|c| c.added), Some(1));
    assert!(r.after.unwrap().sequence > r.before.unwrap().sequence);
}

#[test]
fn expect_none_returns_without_watching() {
    let eye = eye_with(vec![scene(base())], vec![None]);
    let r = act(&eye, Some(Expect::None), 5000);
    assert_eq!(r.status, ActStatus::Done);
    assert!(r.elapsed_ms < 1000, "{}", r.elapsed_ms);
    assert!(r.after.is_none());
}

// ---- timing ----

#[test]
fn a_slow_result_inside_the_timeout_is_done() {
    // The result shows up four frames after the click.
    let quiet = || (scene(base()), Some(Vec::new()));
    let mut frames = Vec::new();
    let mut dirty = Vec::new();
    for _ in 0..3 {
        let (f, d) = quiet();
        frames.push(f);
        dirty.push(d);
    }
    frames.push(scene(base()));
    dirty.push(Some(vec![bb(300.0, 300.0, 64.0, 64.0)]));
    let eye = eye_with(frames, dirty);
    eye.0.lock().unwrap().auto_until = 0;
    // The click moves to frame 1; each later look moves on one more.
    let r = {
        let e2 = eye.clone();
        let (mut h, _, _) = hand(&eye, true);
        let t = std::thread::spawn(move || {
            for _ in 0..3 {
                std::thread::sleep(Duration::from_millis(40));
                e2.advance();
            }
        });
        let mut req = click("t1:1", "Compose");
        req.timeout_ms = Some(2000);
        let r = h.act(req);
        t.join().unwrap();
        r
    };
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
}

#[test]
fn a_result_after_the_timeout_is_no_effect() {
    let eye = eye_with(vec![scene(base())], vec![Some(Vec::new())]);
    let r = act(&eye, None, 100);
    assert_eq!(r.status, ActStatus::NoEffect);
    assert!(r.detail.contains("input sent"));
}

#[test]
fn unsteady_frames_after_the_click_are_skipped_until_one_is_clear() {
    let blur = FrameHealth::MotionBlur { score: 0.9 };
    let eye = eye_with(
        vec![(base(), blur.clone()), (base(), blur), scene(base())],
        vec![
            Some(vec![bb(300.0, 300.0, 64.0, 64.0)]),
            Some(vec![bb(300.0, 300.0, 64.0, 64.0)]),
            Some(vec![bb(300.0, 300.0, 64.0, 64.0)]),
        ],
    );
    let e2 = eye.clone();
    let t = std::thread::spawn(move || {
        for _ in 0..2 {
            std::thread::sleep(Duration::from_millis(40));
            e2.advance();
        }
    });
    let r = act(&eye, None, 2000);
    t.join().unwrap();
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
}

// ---- where the change is ----

#[test]
fn a_change_touching_the_window_edge_counts() {
    let eye = eye_with(
        vec![scene(base())],
        vec![Some(vec![bb(1010.0, 500.0, 64.0, 32.0)])],
    );
    // The mail window ends at x=1000; its 24 px margin reaches 1024.
    let r = act(&eye, None, 300);
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
}

#[test]
fn a_change_just_past_the_window_margin_does_not() {
    let eye = eye_with(
        vec![scene(base())],
        vec![Some(vec![bb(1030.0, 500.0, 64.0, 32.0)])],
    );
    let r = act(&eye, None, 300);
    assert_eq!(r.status, ActStatus::NoEffect, "{}", r.detail);
}

#[test]
fn a_target_in_no_window_watches_400px_around_it() {
    let lone = vec![el(
        "t1:1",
        "Compose",
        ElementRole::Button,
        100.0,
        100.0,
        None,
    )];
    for (x, expect) in [(550.0, ActStatus::Done), (700.0, ActStatus::NoEffect)] {
        let eye = FakeEye::new(vec![scene(lone.clone()), scene(lone.clone())]);
        eye.0.lock().unwrap().dirty[1] = Some(vec![bb(x, 100.0, 32.0, 32.0)]);
        let r = act(&eye, None, 300);
        assert_eq!(r.status, expect, "change at x={x}: {}", r.detail);
    }
}

#[test]
fn the_same_dirty_box_reported_twice_is_listed_once() {
    let d = bb(300.0, 300.0, 64.0, 64.0);
    let eye = eye_with(vec![scene(base())], vec![Some(vec![d, d])]);
    let r = act(&eye, None, 300);
    assert_eq!(r.changed_areas, vec![d]);
}

// ---- label_appears ----

#[test]
fn label_appears_is_case_insensitive_and_partial() {
    let mut after = base();
    after.push(el(
        "t1:2",
        "Your MESSAGE was sent!",
        ElementRole::TextLabel,
        10.0,
        900.0,
        Some("mail"),
    ));
    let eye = eye_with(vec![scene(after)], vec![None]);
    let r = act(
        &eye,
        Some(Expect::LabelAppears("message was SENT".into())),
        500,
    );
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
}

#[test]
fn label_appears_anywhere_on_screen_counts() {
    // A toast in another window still counts: labels aren't limited to the target's window.
    let mut after = base();
    after.push(el(
        "t1:2",
        "Saved",
        ElementRole::TextLabel,
        1500.0,
        900.0,
        Some("chat"),
    ));
    let eye = eye_with(vec![scene(after)], vec![None]);
    let r = act(&eye, Some(Expect::LabelAppears("saved".into())), 500);
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
}

#[test]
fn label_appears_needs_one_more_than_before() {
    // Two "Saved" before, two after (one moved): nothing new appeared.
    let two = |y: f32| {
        let mut v = base();
        v.push(el(
            "t1:2",
            "Saved",
            ElementRole::TextLabel,
            10.0,
            500.0,
            Some("mail"),
        ));
        v.push(el(
            "t1:3",
            "Saved",
            ElementRole::TextLabel,
            10.0,
            y,
            Some("mail"),
        ));
        v
    };
    let mut frames = vec![scene(two(600.0)), scene(two(700.0))];
    frames.insert(0, scene(two(600.0)));
    let eye = FakeEye::new(frames);
    eye.0.lock().unwrap().auto_until = 0;
    let (mut h, _, _) = hand(&eye, true);
    let mut req = click("t1:1", "Compose");
    req.expect = Some(Expect::LabelAppears("saved".into()));
    req.timeout_ms = Some(200);
    assert_eq!(h.act(req).status, ActStatus::NoEffect);
}

#[test]
fn an_empty_label_appears_never_counts() {
    let eye = eye_with(
        vec![scene(base())],
        vec![Some(vec![bb(300.0, 300.0, 64.0, 64.0)])],
    );
    let r = act(&eye, Some(Expect::LabelAppears("  ".into())), 200);
    assert_eq!(r.status, ActStatus::NoEffect, "{}", r.detail);
}

// ---- busy screens ----

#[test]
fn a_busy_screen_with_no_result_is_no_effect() {
    let frames: Vec<_> = (0..30).map(|_| scene(base())).collect();
    let eye = FakeEye::new(frames);
    {
        let mut s = eye.0.lock().unwrap();
        s.regions = vec![window("mail", 0.0, 0.0, 1000.0, 1000.0)];
        s.auto_until = 29;
        for (i, d) in s.dirty.iter_mut().enumerate().skip(1) {
            // A clock in the corner and a spinner, every frame.
            *d = Some(vec![
                bb(900.0, 10.0, 64.0, 32.0),
                bb(500.0, 500.0, 32.0, 32.0 + (i % 2) as f32),
            ]);
        }
    }
    let (mut h, _, _) = hand(&eye, false);
    let mut req = click("t1:1", "Compose");
    req.timeout_ms = Some(300);
    assert_eq!(h.act(req).status, ActStatus::NoEffect);
}

// ---- label_appears when the same word is elsewhere (found live: "Paste" in a chat window) ----

fn appears(before_extra: Vec<UiElement>, after_extra: Vec<UiElement>, want: &str) -> ActStatus {
    let mut b = base();
    b.extend(before_extra);
    let mut a = base();
    a.extend(after_extra);
    let eye = FakeEye::new(vec![scene(b), scene(a)]);
    eye.0.lock().unwrap().regions = vec![window("mail", 0.0, 0.0, 2000.0, 1000.0)];
    act(&eye, Some(Expect::LabelAppears(want.into())), 300).status
}

fn text_at(id: &str, label: &str, x: f32, y: f32) -> UiElement {
    el(id, label, ElementRole::TextLabel, x, y, Some("mail"))
}

#[test]
fn a_menu_item_appearing_while_it_covers_the_same_word_elsewhere_counts() {
    // Before: a chat line mentions "paste". After: a menu covers that line and shows "Paste".
    let status = appears(
        vec![text_at("c1", "then paste the text here", 300.0, 400.0)],
        vec![text_at("m1", "Paste", 320.0, 380.0)],
        "paste",
    );
    assert_eq!(status, ActStatus::Done);
}

#[test]
fn the_same_word_reread_at_the_same_place_is_not_new() {
    let status = appears(
        vec![text_at("c1", "Saved", 300.0, 400.0)],
        vec![text_at("c2", "Saved!", 302.0, 401.0)],
        "saved",
    );
    assert_eq!(status, ActStatus::NoEffect);
}

#[test]
fn identical_text_that_moved_is_not_new() {
    // A scroll: the same line, further down.
    let status = appears(
        vec![text_at("c1", "Saved", 300.0, 400.0)],
        vec![text_at("c1", "Saved", 300.0, 700.0)],
        "saved",
    );
    assert_eq!(status, ActStatus::NoEffect);
}

#[test]
fn a_second_copy_appearing_counts() {
    let status = appears(
        vec![text_at("c1", "Saved", 300.0, 400.0)],
        vec![
            text_at("c1", "Saved", 300.0, 400.0),
            text_at("t1", "Saved", 900.0, 900.0),
        ],
        "saved",
    );
    assert_eq!(status, ActStatus::Done);
}

#[test]
fn a_word_disappearing_is_not_appearing() {
    let status = appears(vec![text_at("c1", "Saved", 300.0, 400.0)], vec![], "saved");
    assert_eq!(status, ActStatus::NoEffect);
}
