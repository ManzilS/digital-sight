//! Safety regressions: fake observations and recording input only.
mod common;
use common::*;
use sight_hand::gates::{self, GateCheck, GateMode, GatePolicy};
use std::sync::atomic::{AtomicBool, Ordering};

fn key(combo: &str) -> ActRequest {
    let mut req = step(ActionKind::Key);
    req.keys = Some(combo.into());
    req
}

#[test]
fn activation_keys_use_the_click_gate_in_every_mode() {
    for mode in [GateMode::Strict, GateMode::Guarded, GateMode::Risky] {
        for label in ["Buy", "Delete", "Send", "Place order"] {
            let el = button("b", label, 10.0, 10.0);
            let policy = GatePolicy {
                mode,
                allow_passwords: false,
                allow_checkout_page: false,
            };
            let click_gate = gates::check_with_policy(&step(ActionKind::Click), Some(&el), policy);
            for combo in ["enter", "Return", "space"] {
                let gate = gates::check_with_policy(&key(combo), Some(&el), policy);
                assert_eq!(
                    std::mem::discriminant(&gate),
                    std::mem::discriminant(&click_gate),
                    "{mode:?} {label} {combo}"
                );
            }
        }
    }
}

fn no_check(mut req: ActRequest) -> ActRequest {
    req.expect = Some(Expect::None);
    req
}

fn shop() -> FakeEye {
    one(vec![
        button("b", "Buy", 10.0, 10.0),
        el("s", "Search", ElementRole::TextBox, 10.0, 80.0, None),
    ])
}

#[test]
fn enter_on_a_clicked_buy_button_needs_a_person_like_the_click() {
    let (mut h, log, approvals) = hand(&shop(), false);
    let mut req = no_check(click("b", "Buy"));
    let id = h.act(req.clone()).approval_id.unwrap();
    approvals.approve(&id);
    req.approval_id = Some(id);
    assert_eq!(h.act(req).status, ActStatus::Done);
    let before = log.recorded().len();
    for combo in ["enter", "space"] {
        assert_eq!(h.act(key(combo)).status, ActStatus::NeedsUser);
    }
    assert_eq!(log.recorded().len(), before);
}

#[test]
fn after_tab_the_keys_ask_only_where_a_gated_control_is_on_screen() {
    for navigation in ["tab", "shift+tab", "alt+tab"] {
        let (mut h, _, _) = hand(&shop(), false);
        h.act(no_check(click("s", "Search")));
        assert_eq!(h.act(key("enter")).status, ActStatus::Done);
        h.act(no_check(click("s", "Search")));
        h.act(key(navigation));
        for combo in ["enter", "space"] {
            assert_eq!(
                h.act(key(combo)).status,
                ActStatus::NeedsUser,
                "{navigation} {combo}"
            );
        }
        let (mut h, _, _) = hand(&one(vec![button("n", "Next", 10.0, 10.0)]), false);
        h.act(key(navigation));
        assert_eq!(
            h.act(key("enter")).status,
            ActStatus::Done,
            "{navigation}, nothing gated"
        );
    }
}

#[test]
fn enter_after_typed_words_stays_free() {
    for opener in ["win+r", "ctrl+l", "ctrl+f", "win"] {
        let (mut h, _, _) = hand(&shop(), false);
        h.act(key(opener));
        let mut words = step(ActionKind::Type);
        words.text = Some("notepad".into());
        assert_eq!(h.act(no_check(words)).status, ActStatus::Done);
        h.act(key("down")); // a suggestion under the box
        assert_eq!(h.act(key("enter")).status, ActStatus::Done, "{opener}");
    }
}

#[test]
fn a_key_target_does_not_say_where_the_focus_is() {
    let (mut h, log, _) = hand(&shop(), false);
    let mut req = key("enter");
    req.target = Some(by_label("Search"));
    assert_eq!(h.act(req).status, ActStatus::NeedsUser);
    assert!(log.recorded().is_empty());
}

#[test]
fn masked_text_is_a_password_without_a_password_label() {
    for mask in ["****", "••••", "●●●●", "····", "....", " • • • "] {
        let element = el("p", mask, ElementRole::TextBox, 10.0, 10.0, None);
        let mut req = step(ActionKind::Type);
        req.text = Some("test text".into());
        assert!(
            matches!(gates::check(&req, Some(&element)), GateCheck::Refuse(_)),
            "{mask}"
        );
    }
    for text in ["", "*", "Search", "*.txt", "hello.world"] {
        assert!(!gates::is_password_field(&el(
            "s",
            text,
            ElementRole::TextBox,
            10.0,
            10.0,
            None
        )));
    }
}

#[test]
fn untargeted_typing_remembers_a_password_focus() {
    let eye = one(vec![el(
        "p",
        "••••",
        ElementRole::TextBox,
        10.0,
        10.0,
        None,
    )]);
    let (mut h, log, _) = hand(&eye, false);
    let mut req = click("p", "••••");
    req.expect = Some(Expect::None);
    h.act(req);
    let count = log.recorded().len();
    let mut req = step(ActionKind::Type);
    req.text = Some("test text".into());
    assert_eq!(h.act(req).status, ActStatus::Rejected);
    assert_eq!(log.recorded().len(), count);
}

#[test]
fn an_approval_holds_for_its_control_in_its_place_only() {
    let other: Vec<_> = ["Terms", "Invoice", "Account"]
        .iter()
        .enumerate()
        .map(|(i, n)| button(n, n, 300.0, 100.0 * i as f32))
        .collect();
    let mut elsewhere = vec![button("b", "Buy", 10.0, 10.0)];
    elsewhere.extend(other);
    for (then, holds) in [
        (vec![button("b", "Buy", 12.0, 10.0)], true), // a new frame: a caret, an advert
        (vec![button("b", "Buy", 500.0, 10.0)], false),
        (elsewhere, false), // the same button on another page
    ] {
        let eye = FakeEye::new(vec![
            scene(vec![button("b", "Buy", 10.0, 10.0)]),
            scene(then),
        ]);
        let (mut h, log, approvals) = hand(&eye, false);
        let mut req = no_check(click("b", "Buy"));
        let id = h.act(req.clone()).approval_id.unwrap();
        approvals.approve(&id);
        eye.advance();
        req.approval_id = Some(id);
        assert_eq!(h.act(req).status == ActStatus::Done, holds);
        assert_eq!(log.recorded().is_empty(), !holds);
    }
}

#[test]
fn approved_target_must_not_move_during_hover() {
    let eye = FakeEye::new(vec![
        scene(vec![button("b", "Buy", 10.0, 10.0)]),
        scene(vec![button("b", "Buy", 500.0, 10.0)]),
    ]);
    let log = DryRun::quiet();
    let (mut h, approvals) = hand_with(
        &eye,
        Box::new(Reacting {
            inner: log.clone(),
            eye: eye.clone(),
            on_move: true,
        }),
        fast_cfg(),
    );
    let mut req = click("b", "Buy");
    req.expect = Some(Expect::None);
    let id = h.act(req.clone()).approval_id.unwrap();
    approvals.approve(&id);
    req.approval_id = Some(id);
    assert_eq!(h.act(req).status, ActStatus::Stale);
    assert!(sent(&log).is_empty());
}

struct StopOnInput {
    log: DryRun,
    killed: Arc<AtomicBool>,
    on_type: bool,
}
impl InputBackend for StopOnInput {
    fn name(&self) -> &'static str {
        "stop-on-input"
    }
    fn is_dry_run(&self) -> bool {
        true
    }
    fn send(&mut self, action: &InputAction) -> Result<(), BackendError> {
        self.log.send(action)?;
        if !self.on_type || matches!(action, InputAction::Type { .. }) {
            self.killed.store(true, Ordering::Relaxed);
        }
        Ok(())
    }
}

#[test]
fn kill_switch_stops_in_the_middle_of_a_long_text() {
    let eye = one(vec![]);
    let log = DryRun::quiet();
    let killed = Arc::new(AtomicBool::new(false));
    let mut h = Hand::with_kill_switch(
        Box::new(eye),
        Box::new(StopOnInput {
            log: log.clone(),
            killed: killed.clone(),
            on_type: true,
        }),
        Arc::new(Approvals::new(Duration::from_secs(60), false)),
        fast_cfg(),
        killed,
    );
    let mut req = step(ActionKind::Type);
    req.text = Some("😀".repeat(40));
    assert_eq!(h.act(req).status, ActStatus::Rejected);
    assert_eq!(
        sent(&log),
        vec![InputAction::Type {
            text: "😀".repeat(32)
        }]
    );
}

#[test]
fn kill_switch_stops_result_wait() {
    let eye = one(vec![]);
    let log = DryRun::quiet();
    let killed = Arc::new(AtomicBool::new(false));
    let mut cfg = fast_cfg();
    cfg.default_timeout = Duration::from_secs(2);
    cfg.max_timeout = Duration::from_secs(2);
    let mut h = Hand::with_kill_switch(
        Box::new(eye),
        Box::new(StopOnInput {
            log,
            killed: killed.clone(),
            on_type: false,
        }),
        Arc::new(Approvals::new(Duration::from_secs(60), false)),
        cfg,
        killed,
    );
    let mut req = key("ctrl+a");
    req.expect = Some(Expect::Change);
    let start = std::time::Instant::now();
    assert_eq!(h.act(req).status, ActStatus::Rejected);
    assert!(start.elapsed() < Duration::from_millis(300));
}

#[test]
fn search_enter_stays_usable_after_typing_changes_the_field() {
    let field = el("s", "Search", ElementRole::TextBox, 10.0, 10.0, None);
    let eye = FakeEye::new(vec![scene(vec![field.clone()]), scene(vec![field])]);
    eye.0.lock().unwrap().dirty[1] = Some(vec![bb(10.0, 10.0, 100.0, 20.0)]);
    let (mut h, _, _) = hand(&eye, true);
    let mut req = click("s", "Search");
    req.action = ActionKind::Type;
    req.text = Some("query".into());
    req.expect = Some(Expect::Change);
    assert_eq!(h.act(req).status, ActStatus::Done);
    assert_eq!(h.act(key("enter")).status, ActStatus::Done);
}

#[test]
fn approved_action_requires_a_successful_pre_input_observation() {
    let eye = one(vec![button("b", "Buy", 10.0, 10.0)]);
    let (mut h, log, approvals) = hand(&eye, false);
    let mut req = click("b", "Buy");
    req.expect = Some(Expect::None);
    let id = h.act(req.clone()).approval_id.unwrap();
    approvals.approve(&id);
    eye.0.lock().unwrap().fail_observe_from = Some(2);
    req.approval_id = Some(id);
    assert_eq!(h.act(req).status, ActStatus::Error);
    assert!(sent(&log).is_empty());
}

#[test]
fn a_clicked_control_is_forgotten_when_another_window_comes_up() {
    let (mut h, log, _) = hand(
        &one(vec![
            button("n", "Next", 10.0, 10.0),
            button("b", "Buy", 10.0, 90.0),
        ]),
        false,
    );
    log.set_title(Some("Shop"));
    h.act(no_check(click("n", "Next")));
    assert_eq!(h.act(key("space")).status, ActStatus::Done);
    log.set_title(Some("Checkout"));
    assert_eq!(h.act(key("enter")).status, ActStatus::NeedsUser);
}

struct StopLater(Arc<AtomicBool>);
impl InputBackend for StopLater {
    fn name(&self) -> &'static str {
        "stop-later-fake"
    }
    fn is_dry_run(&self) -> bool {
        true
    }
    fn send(&mut self, _: &InputAction) -> Result<(), BackendError> {
        let killed = self.0.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            killed.store(true, Ordering::Relaxed);
        });
        Ok(())
    }
}

#[test]
fn stop_is_read_during_a_long_poll_interval() {
    let killed = Arc::new(AtomicBool::new(false));
    let cfg = HandConfig {
        poll_interval: Duration::from_millis(500),
        churn_samples: 1,
        ..fast_cfg()
    };
    let mut h = Hand::with_kill_switch(
        Box::new(one(vec![])),
        Box::new(StopLater(killed.clone())),
        Arc::new(Approvals::new(Duration::from_secs(60), false)),
        cfg,
        killed,
    );
    let mut req = key("ctrl+a");
    req.expect = Some(Expect::Change);
    let start = std::time::Instant::now();
    assert_eq!(h.act(req).status, ActStatus::Rejected);
    assert!(start.elapsed() < Duration::from_millis(200));
}

#[test]
fn only_the_checkout_page_opens_and_only_when_allowed_and_asked() {
    let passes = |mode, allowed, asked, action, label: &str| {
        let policy = GatePolicy {
            mode,
            allow_passwords: false,
            allow_checkout_page: allowed,
        };
        let mut req = step(action);
        req.task_asks_checkout = asked;
        let el = button("b", label, 10.0, 10.0);
        !matches!(
            gates::check_with_policy(&req, Some(&el), policy),
            GateCheck::NeedsUser { .. }
        )
    };
    let (guarded, click) = (GateMode::Guarded, ActionKind::Click);
    for label in [
        "Proceed to checkout",
        "PROCEED TO CHECKOUT",
        "Proceed to checkout >",
    ] {
        assert!(passes(guarded, true, true, click, label), "{label}");
        assert!(!passes(guarded, false, true, click, label), "{label}");
        assert!(!passes(guarded, true, false, click, label), "{label}");
        assert!(!passes(GateMode::Strict, true, true, click, label));
        assert!(!passes(guarded, true, true, ActionKind::DoubleClick, label));
    }
    for label in [
        "Checkout",
        "Buy",
        "Buy now",
        "Pay",
        "Place order",
        "Proceed to checkout and pay",
        "Remove",
    ] {
        assert!(!passes(guarded, true, true, click, label), "{label}");
    }
    // a typed address and Enter on the button are no way round
    let policy = GatePolicy {
        mode: guarded,
        allow_passwords: false,
        allow_checkout_page: true,
    };
    let mut address = step(ActionKind::Type);
    address.text = Some("https://shop.example/checkout".into());
    address.task_asks_checkout = true;
    let mut enter = key("enter");
    enter.task_asks_checkout = true;
    let el = button("b", "Proceed to checkout", 10.0, 10.0);
    for (req, el) in [(&address, None), (&enter, Some(&el))] {
        assert!(matches!(
            gates::check_with_policy(req, el, policy),
            GateCheck::NeedsUser { .. }
        ));
    }
}
