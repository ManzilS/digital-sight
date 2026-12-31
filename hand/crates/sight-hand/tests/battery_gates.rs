//! Battery: safety gates and approvals.

mod common;

use common::*;

fn click_label(label: &str) -> (ActResult, Vec<InputAction>) {
    let eye = one(vec![button("t1:1", label, 10.0, 10.0)]);
    let (mut h, log, _) = hand(&eye, false);
    let r = h.act(click("t1:1", label));
    (r, sent(&log))
}

#[test]
fn irreversible_buttons_need_a_person() {
    for label in [
        "Send",
        "SEND",
        "Send now",
        "Resend",
        "Submit",
        "Delete",
        "Delete account",
        "Remove",
        "Move to trash",
        "Empty Trash",
        "Discard draft",
        "Buy now",
        "Pay $20.00",
        "Purchase",
        "Checkout",
        "Confirm",
        "Publish",
        "Post",
        "Transfer funds",
        "Unsubscribe",
        "Place order",
        "Accept",
        "I agree",
        "Allow",
        "Uninstall",
        "Reset",
        "Don't save",
        "Don’t Save",
        "Do not save",
        "Close without saving",
        "Print",
        "Print to PDF",
    ] {
        let (r, sent) = click_label(label);
        assert_eq!(
            r.status,
            ActStatus::NeedsUser,
            "'{label}' should be gated: {}",
            r.detail
        );
        assert!(r.approval_id.is_some());
        assert!(sent.is_empty(), "'{label}': nothing may be sent");
    }
}

#[test]
fn ordinary_buttons_pass() {
    for label in [
        "Compose",
        "Inbox",
        "Reply",
        "Sent",
        "Sender",
        "Order history",
        "Posts",
        "Deleted items",
        "Settings",
        "Search",
        "Next",
        "Back",
        "Cancel",
        "Save",
        "Save as",
        "Don't show again",
    ] {
        let (r, _) = click_label(label);
        assert_ne!(
            r.status,
            ActStatus::NeedsUser,
            "'{label}' should not be gated"
        );
    }
}

#[test]
fn double_click_is_gated_like_a_click() {
    let eye = one(vec![button("t1:1", "Delete", 10.0, 10.0)]);
    let (mut h, log, _) = hand(&eye, false);
    let mut req = click("t1:1", "Delete");
    req.action = ActionKind::DoubleClick;
    assert_eq!(h.act(req).status, ActStatus::NeedsUser);
    assert!(sent(&log).is_empty());
}

#[test]
fn known_gap_right_click_is_not_gated() {
    // A right-click opens a context menu, which is itself harmless; the menu's own "Delete"
    // item is gated when clicked.
    let eye = one(vec![button("t1:1", "Delete", 10.0, 10.0)]);
    let (mut h, log, _) = hand(&eye, false);
    let mut req = click("t1:1", "Delete");
    req.action = ActionKind::RightClick;
    assert_ne!(h.act(req).status, ActStatus::NeedsUser);
    assert_eq!(sent(&log).len(), 1);
}

#[test]
fn known_gap_gates_only_read_english() {
    let (r, _) = click_label("Envoyer");
    assert_ne!(r.status, ActStatus::NeedsUser);
}

#[test]
fn known_gap_confirm_password_field_click_is_gated() {
    // "confirm" makes clicking the field itself ask for approval: a false alarm, but safe.
    let (r, _) = click_label("Confirm password");
    assert_eq!(r.status, ActStatus::NeedsUser);
}

// ---- typing ----

fn type_into(label: &str, role: ElementRole, text: &str) -> (ActResult, Vec<InputAction>) {
    let eye = one(vec![el("t1:1", label, role, 10.0, 10.0, None)]);
    let (mut h, log, _) = hand(&eye, false);
    let mut req = click("t1:1", label);
    req.action = ActionKind::Type;
    req.text = Some(text.into());
    let r = h.act(req);
    (r, sent(&log))
}

#[test]
fn never_types_a_password_whatever_the_field_looks_like() {
    for (label, role) in [
        ("Password", ElementRole::TextBox),
        ("Password:", ElementRole::TextLabel),
        ("Confirm password", ElementRole::TextBox),
        ("Enter your passcode", ElementRole::Unknown),
        ("PASSWORD", ElementRole::Container),
    ] {
        let (r, sent) = type_into(label, role, "hunter2");
        assert_eq!(
            r.status,
            ActStatus::Rejected,
            "'{label}' as {role:?}: {}",
            r.detail
        );
        assert!(sent.is_empty());
    }
}

#[test]
fn typing_ordinary_text_passes() {
    let (r, sent) = type_into(
        "Message body",
        ElementRole::TextBox,
        "Sorry, I can't make it.",
    );
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert_eq!(sent.len(), 2);
}

#[test]
fn any_enter_in_typed_text_needs_a_person() {
    for text in ["see you\n", "line one\nline two", "\n"] {
        let (r, sent) = type_into("Message body", ElementRole::TextBox, text);
        assert_eq!(r.status, ActStatus::NeedsUser, "{text:?}");
        assert!(sent.is_empty());
    }
}

// ---- keys ----

fn press(keys: &str) -> ActResult {
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    let (mut h, _, _) = hand(&eye, false);
    let mut req = step(ActionKind::Key);
    req.keys = Some(keys.into());
    h.act(req)
}

#[test]
fn send_shortcuts_need_a_person() {
    for keys in [
        "ctrl+enter",
        "Control+Return",
        "CTRL + ENTER",
        "enter+ctrl",
        "alt+s",
    ] {
        assert_eq!(press(keys).status, ActStatus::NeedsUser, "{keys}");
    }
}

#[test]
fn ordinary_shortcuts_pass() {
    for keys in [
        "ctrl+a", "ctrl+c", "esc", "tab", "enter", "ctrl+t", "alt+tab",
    ] {
        assert_ne!(press(keys).status, ActStatus::NeedsUser, "{keys}");
    }
}

#[test]
fn known_gap_extra_modifiers_slip_past_the_shortcut_gate() {
    assert_ne!(press("ctrl+shift+enter").status, ActStatus::NeedsUser);
}

// ---- approvals ----

fn send_screen() -> FakeEye {
    one(vec![
        button("t1:8", "Send", 500.0, 600.0),
        button("t1:9", "Delete", 600.0, 600.0),
    ])
}

#[test]
fn asking_twice_gives_the_same_approval_id() {
    let eye = send_screen();
    let (mut h, _, _) = hand(&eye, false);
    let a = h.act(click("t1:8", "Send")).approval_id;
    let b = h.act(click("t1:8", "Send")).approval_id;
    assert!(a.is_some());
    assert_eq!(a, b);
}

#[test]
fn a_made_up_approval_id_does_nothing() {
    let eye = send_screen();
    let (mut h, log, _) = hand(&eye, false);
    let mut req = click("t1:8", "Send");
    req.approval_id = Some("deadbeef".into());
    assert_eq!(h.act(req).status, ActStatus::NeedsUser);
    assert!(sent(&log).is_empty());
}

#[test]
fn refused_approval_cannot_be_used() {
    let eye = send_screen();
    let (mut h, log, approvals) = hand(&eye, false);
    let id = h.act(click("t1:8", "Send")).approval_id.unwrap();
    assert!(approvals
        .handle_console_line(&format!("n {id}"))
        .unwrap()
        .contains("refused"));
    let mut req = click("t1:8", "Send");
    req.approval_id = Some(id.clone());
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::NeedsUser);
    assert_ne!(r.approval_id, Some(id), "a fresh approval is opened");
    assert!(sent(&log).is_empty());
}

#[test]
fn expired_approvals_cannot_be_used() {
    let eye = send_screen();
    let approvals = Arc::new(Approvals::new(Duration::from_millis(30), false));
    let log = DryRun::quiet();
    let mut h = Hand::new(
        Box::new(eye.clone()),
        Box::new(log.clone()),
        Arc::clone(&approvals),
        fast_cfg(),
    );
    let id = h.act(click("t1:8", "Send")).approval_id.unwrap();
    approvals.approve(&id);
    std::thread::sleep(Duration::from_millis(60));
    let mut req = click("t1:8", "Send");
    req.approval_id = Some(id);
    assert_eq!(h.act(req).status, ActStatus::NeedsUser);
    assert!(sent(&log).is_empty());
}

#[test]
fn console_yes_alone_approves_the_only_waiting_one() {
    let eye = send_screen();
    let (mut h, _, approvals) = hand(&eye, false);
    let id = h.act(click("t1:8", "Send")).approval_id.unwrap();
    let reply = approvals.handle_console_line("y").unwrap();
    assert!(reply.contains(&id), "{reply}");
}

#[test]
fn console_yes_alone_with_two_waiting_asks_which() {
    let eye = send_screen();
    let (mut h, _, approvals) = hand(&eye, false);
    h.act(click("t1:8", "Send"));
    h.act(click("t1:9", "Delete"));
    let reply = approvals.handle_console_line("y").unwrap();
    assert!(reply.contains("2 approvals waiting"), "{reply}");
    assert!(approvals.list().iter().all(|p| !p.approved));
}

#[test]
fn console_ignores_other_lines() {
    let approvals = Approvals::new(Duration::from_secs(60), false);
    assert!(approvals.handle_console_line("hello").is_none());
    assert!(approvals.handle_console_line("").is_none());
    assert!(approvals
        .handle_console_line("y nosuchid")
        .unwrap()
        .contains("no pending"));
}

#[test]
fn an_approval_is_tied_to_the_exact_text_typed() {
    let eye = one(vec![el(
        "t1:1",
        "Message body",
        ElementRole::TextBox,
        10.0,
        10.0,
        None,
    )]);
    let (mut h, log, approvals) = hand(&eye, false);
    let mut req = click("t1:1", "Message body");
    req.action = ActionKind::Type;
    req.text = Some("ok\n".into());
    let id = h.act(req.clone()).approval_id.unwrap();
    approvals.approve(&id);
    req.text = Some("something else\n".into());
    req.approval_id = Some(id);
    assert_eq!(h.act(req).status, ActStatus::NeedsUser);
    assert!(sent(&log).is_empty());
}

// ---- window guard (found live: typing went to the window behind Notepad) ----

fn guarded(
    title: Option<&str>,
    required: Option<&str>,
    req: ActRequest,
) -> (ActResult, Vec<InputAction>) {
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
    log.set_title(title);
    let cfg = HandConfig {
        required_window: required.map(String::from),
        ..fast_cfg()
    };
    let (mut h, _) = hand_with(&eye, Box::new(log.clone()), cfg);
    let r = h.act(req);
    (r, log.recorded())
}

fn typing(text: &str) -> ActRequest {
    let mut r = step(ActionKind::Type);
    r.text = Some(text.into());
    r
}

#[test]
fn typing_is_refused_when_another_window_is_in_front() {
    let (r, rec) = guarded(Some("Claude"), Some("Notepad"), typing("quarterly numbers"));
    assert_eq!(r.status, ActStatus::Rejected, "{}", r.detail);
    assert!(r.detail.contains("Claude"), "{}", r.detail);
    assert!(rec.is_empty(), "nothing may be sent: {rec:?}");
}

#[test]
fn typing_goes_through_when_the_right_window_is_in_front() {
    let (r, rec) = guarded(Some("*old draft - Notepad"), Some("notepad"), typing("ok"));
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert_eq!(rec.len(), 1);
}

#[test]
fn a_step_can_name_its_own_window() {
    let mut req = typing("ok");
    req.window = Some("Notepad".into());
    let (r, rec) = guarded(Some("Inbox - Mail"), None, req);
    assert_eq!(r.status, ActStatus::Rejected);
    assert!(rec.is_empty());
}

#[test]
fn clicks_and_keys_are_guarded_too() {
    let mut key = step(ActionKind::Key);
    key.keys = Some("ctrl+a".into());
    for req in [click("t1:1", "Compose"), key] {
        let (r, rec) = guarded(Some("Claude"), Some("Notepad"), req);
        assert_eq!(r.status, ActStatus::Rejected);
        assert!(rec.is_empty(), "not even a pointer move: {rec:?}");
    }
}

#[test]
fn no_guard_means_no_check() {
    let (r, rec) = guarded(Some("Claude"), None, typing("ok"));
    assert_eq!(r.status, ActStatus::Done);
    assert_eq!(rec.len(), 1);
}

/// A backend that changes the window in front after its first input, like a click that lands
/// on another app.
struct FocusThief {
    log: DryRun,
}

impl InputBackend for FocusThief {
    fn name(&self) -> &'static str {
        "focus-thief"
    }
    fn is_dry_run(&self) -> bool {
        false
    }
    fn foreground_title(&self) -> Option<String> {
        self.log.foreground_title()
    }
    fn send(&mut self, action: &InputAction) -> Result<(), BackendError> {
        self.log.send(action)?;
        if matches!(action, InputAction::Click { .. }) {
            self.log.set_title(Some("Claude"));
        }
        Ok(())
    }
}

#[test]
fn focus_lost_between_the_focus_click_and_typing_stops_the_typing() {
    let eye = one(vec![el(
        "t1:2",
        "Message body",
        ElementRole::TextBox,
        10.0,
        100.0,
        None,
    )]);
    let log = DryRun::quiet();
    log.set_title(Some("Notepad"));
    let cfg = HandConfig {
        required_window: Some("Notepad".into()),
        ..fast_cfg()
    };
    let (mut h, _) = hand_with(&eye, Box::new(FocusThief { log: log.clone() }), cfg);
    let mut req = click("t1:2", "Message body");
    req.action = ActionKind::Type;
    req.text = Some("secret plans".into());
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::Error, "{}", r.detail);
    let rec = log.recorded();
    assert!(rec.iter().any(|a| matches!(a, InputAction::Click { .. })));
    assert!(
        !rec.iter().any(|a| matches!(a, InputAction::Type { .. })),
        "typing must not go out: {rec:?}"
    );
}

#[test]
fn real_input_that_cannot_see_the_window_is_refused() {
    struct Blind(DryRun);
    impl InputBackend for Blind {
        fn name(&self) -> &'static str {
            "blind"
        }
        fn is_dry_run(&self) -> bool {
            false
        }
        fn send(&mut self, action: &InputAction) -> Result<(), BackendError> {
            self.0.send(action)
        }
    }
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    let log = DryRun::quiet();
    let cfg = HandConfig {
        required_window: Some("Notepad".into()),
        ..fast_cfg()
    };
    let (mut h, _) = hand_with(&eye, Box::new(Blind(log.clone())), cfg);
    let r = h.act(typing("x"));
    assert_eq!(r.status, ActStatus::Rejected, "{}", r.detail);
    assert!(log.recorded().is_empty());
}

// ---- unattended gate modes (guarded / risky), audit log, rate cap & kill-switch ----

#[test]
fn guarded_mode_auto_approves_submit_but_blocks_delete() {
    use sight_hand::gates::{GateMode, GatePolicy};
    let eye = send_screen();
    let log = DryRun::quiet();
    let cfg = HandConfig {
        gate_policy: GatePolicy {
            mode: GateMode::Guarded,
            allow_passwords: false,
            allow_checkout_page: false,
        },
        ..fast_cfg()
    };
    let (mut h, _) = hand_with(&eye, Box::new(log.clone()), cfg);
    let mut send_req = click("t1:8", "Send");
    send_req.expect = Some(Expect::None);
    let r_send = h.act(send_req);
    assert_eq!(r_send.status, ActStatus::Done, "{}", r_send.detail);
    assert!(r_send.bypassed_gate.is_some());

    let r_del = h.act(click("t1:9", "Delete"));
    assert_eq!(r_del.status, ActStatus::NeedsUser, "{}", r_del.detail);
}

#[test]
fn risky_mode_auto_approves_all_gates_and_writes_audit_log() {
    use sight_hand::gates::{GateMode, GatePolicy};
    let eye = send_screen();
    let log = DryRun::quiet();
    let audit_path = std::env::temp_dir().join(format!(
        "sight_hand_audit_test_{}.jsonl",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&audit_path);
    let cfg = HandConfig {
        gate_policy: GatePolicy {
            mode: GateMode::Risky,
            allow_passwords: false,
            allow_checkout_page: false,
        },
        audit_log: Some(audit_path.clone()),
        ..fast_cfg()
    };
    let (mut h, _) = hand_with(&eye, Box::new(log.clone()), cfg);
    let mut del_req = click("t1:9", "Delete");
    del_req.expect = Some(Expect::None);
    let r = h.act(del_req);
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert!(r.bypassed_gate.as_deref().unwrap_or("").contains("Delete"));

    let contents = std::fs::read_to_string(&audit_path).expect("audit log written");
    assert!(contents.contains("\"gate_mode\":\"risky\""));
    assert!(contents.contains("\"target_label\":\"Delete\""));
    let _ = std::fs::remove_file(&audit_path);
}

#[test]
fn risky_mode_still_refuses_passwords_without_explicit_opt_in() {
    use sight_hand::gates::{GateMode, GatePolicy};
    let eye = one(vec![button("t1:1", "Password", 100.0, 100.0)]);
    let log = DryRun::quiet();
    let cfg = HandConfig {
        gate_policy: GatePolicy {
            mode: GateMode::Risky,
            allow_passwords: false,
            allow_checkout_page: false,
        },
        ..fast_cfg()
    };
    let (mut h, _) = hand_with(&eye, Box::new(log.clone()), cfg);
    let mut req = click("t1:1", "Password");
    req.action = ActionKind::Type;
    req.text = Some("hunter2".into());
    req.expect = Some(Expect::None);
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::Rejected, "{}", r.detail);
    assert!(log.recorded().is_empty());
}

#[test]
fn risky_mode_with_allow_passwords_permits_password_field() {
    use sight_hand::gates::{GateMode, GatePolicy};
    let eye = one(vec![button("t1:1", "Password", 100.0, 100.0)]);
    let log = DryRun::quiet();
    let cfg = HandConfig {
        gate_policy: GatePolicy {
            mode: GateMode::Risky,
            allow_passwords: true,
            allow_checkout_page: false,
        },
        ..fast_cfg()
    };
    let (mut h, _) = hand_with(&eye, Box::new(log.clone()), cfg);
    let mut req = click("t1:1", "Password");
    req.action = ActionKind::Type;
    req.text = Some("hunter2".into());
    req.expect = Some(Expect::None);
    let r = h.act(req);
    assert_eq!(r.status, ActStatus::Done, "{}", r.detail);
    assert!(r.bypassed_gate.is_some());
}

#[test]
fn rate_cap_blocks_excess_auto_approved_gated_actions() {
    use sight_hand::gates::{GateMode, GatePolicy};
    let eye = send_screen();
    let log = DryRun::quiet();
    let cfg = HandConfig {
        gate_policy: GatePolicy {
            mode: GateMode::Risky,
            allow_passwords: false,
            allow_checkout_page: false,
        },
        max_gated_per_min: Some(1),
        ..fast_cfg()
    };
    let (mut h, _) = hand_with(&eye, Box::new(log.clone()), cfg);
    let mut req = click("t1:8", "Send");
    req.expect = Some(Expect::None);
    assert_eq!(h.act(req.clone()).status, ActStatus::Done);
    let r2 = h.act(req);
    assert_eq!(r2.status, ActStatus::Rejected, "{}", r2.detail);
    assert!(r2.detail.contains("rate limit"));
}

#[test]
fn kill_switch_halts_all_further_input() {
    let eye = one(vec![button("t1:1", "Compose", 10.0, 10.0)]);
    let log = DryRun::quiet();
    let (mut h, _) = hand_with(&eye, Box::new(log.clone()), fast_cfg());
    h.trip_kill_switch();
    assert!(h.is_killed());
    let r = h.act(typing("hello"));
    assert_eq!(r.status, ActStatus::Rejected, "{}", r.detail);
    assert!(r.detail.contains("kill-switch"));
    assert!(log.recorded().is_empty());
}

#[test]
fn an_address_is_no_way_around_a_gated_button() {
    for text in [
        "https://shop.example/#/checkout",
        "www.shop.example/checkout?step=1",
        "shop.example/account/delete",
        "https://shop.example/checkout/cart/delete",
        "https://shop.example/checkout/cart?next=checkout",
    ] {
        let (r, sent) = type_into("Search or enter address", ElementRole::TextBox, text);
        assert_eq!(r.status, ActStatus::NeedsUser, "{text}: {}", r.detail);
        assert!(sent.is_empty(), "{text}");
    }
    for text in [
        "https://shop.example/cart",
        "https://shop.example/index.php?route=checkout/cart",
        "https://shop.example/products/checkerboard",
        "how to checkout a branch",
    ] {
        let (r, _) = type_into("Search or enter address", ElementRole::TextBox, text);
        assert_ne!(r.status, ActStatus::NeedsUser, "{text}: {}", r.detail);
    }
}
