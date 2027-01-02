use std::io::BufRead;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sight_hand::backend::{DryRun, InputBackend};
use sight_hand::eye::HttpEye;
use sight_hand::gates::{Approvals, GateMode, GatePolicy};
use sight_hand::reflex::{Hand, HandConfig};
use sight_hand::server::build_router;

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("sight-hand: {msg}");
    std::process::exit(1);
}

fn backend_from_env() -> Box<dyn InputBackend> {
    match env("HAND_BACKEND").as_deref().unwrap_or("dry_run") {
        "dry_run" | "dryrun" | "dry-run" => Box::new(DryRun::new()),
        "win32" => {
            #[cfg(windows)]
            {
                Box::new(sight_hand::win32::Win32Input::new())
            }
            #[cfg(not(windows))]
            {
                fail("HAND_BACKEND=win32 only works on Windows")
            }
        }
        other => fail(format!(
            "unknown HAND_BACKEND '{other}' (use dry_run or win32)"
        )),
    }
}

fn parse_origin(raw: &str) -> (f32, f32) {
    let mut it = raw.split(',').map(|p| p.trim().parse::<f32>());
    match (it.next(), it.next(), it.next()) {
        (Some(Ok(x)), Some(Ok(y)), None) => (x, y),
        _ => fail(format!("HAND_ORIGIN must look like `x,y`, got '{raw}'")),
    }
}

#[tokio::main]
async fn main() {
    let eye_url = env("SIGHT_EYE_URL").unwrap_or_else(|| "http://127.0.0.1:48721".into());
    let eye_token = env("SIGHT_TOKEN").filter(|t| t != "none");
    let session = match env("HAND_EYE_SESSION") {
        Some(s) => s,
        None => {
            let (url, token) = (eye_url.clone(), eye_token.clone());
            tokio::task::spawn_blocking(move || {
                HttpEye::create_screen_session(&url, token.as_deref())
            })
            .await
            .unwrap_or_else(|e| fail(e))
            .unwrap_or_else(|e| fail(format!("couldn't open a screen session on the eye: {e}")))
        }
    };

    let mut cfg = HandConfig::default();
    if let Some(o) = env("HAND_ORIGIN") {
        cfg.origin = parse_origin(&o);
    }
    if env("HAND_RAW_PIXELS").as_deref() == Some("0") {
        cfg.allow_raw_pixels = false;
    }
    cfg.required_window = env("HAND_WINDOW");

    // Operator-configured gate mode: env var or CLI flag (`--risky`, `--guarded`, `--strict`).
    let mut gate_mode = match env("HAND_GATE_MODE") {
        Some(raw) => GateMode::parse(&raw).unwrap_or_else(|e| fail(e)),
        None => GateMode::Strict,
    };
    let mut allow_passwords = env("HAND_ALLOW_PASSWORDS").as_deref() == Some("1");
    let allow_checkout_page = env("HAND_ALLOW_CHECKOUT_PAGE").as_deref() == Some("1");
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--risky" => gate_mode = GateMode::Risky,
            "--guarded" => gate_mode = GateMode::Guarded,
            "--strict" => gate_mode = GateMode::Strict,
            "--allow-passwords" => allow_passwords = true,
            other => fail(format!(
                "unknown flag '{other}' (use --strict, --guarded, --risky, --allow-passwords)"
            )),
        }
    }
    cfg.gate_policy = GatePolicy {
        mode: gate_mode,
        allow_passwords,
        allow_checkout_page,
    };
    cfg.audit_log = env("HAND_AUDIT_LOG").map(PathBuf::from);
    if let Some(raw) = env("HAND_MAX_GATED_PER_MIN") {
        cfg.max_gated_per_min = Some(
            raw.parse::<usize>()
                .unwrap_or_else(|_| fail("bad HAND_MAX_GATED_PER_MIN")),
        );
    }

    let cfg_window = cfg.required_window.clone();
    let cfg_audit = cfg.audit_log.clone();
    let cfg_rate = cfg.max_gated_per_min;
    let approvals = Arc::new(Approvals::new(Duration::from_secs(300), true));
    let killed = Arc::new(AtomicBool::new(false));
    let backend = backend_from_env();
    let (backend_name, dry_run) = (backend.name(), backend.is_dry_run());
    let eye = HttpEye::new(&eye_url, eye_token, session.clone());
    let hand = Arc::new(Mutex::new(Hand::with_kill_switch(
        Box::new(eye),
        backend,
        Arc::clone(&approvals),
        cfg,
        Arc::clone(&killed),
    )));

    let (hand_token, generated) = match env("HAND_TOKEN") {
        Some(t) if t == "none" => (None, false),
        Some(t) => (Some(t), false),
        None => (Some(uuid::Uuid::new_v4().simple().to_string()), true),
    };
    let port: u16 = env("HAND_PORT").map_or(48722, |p| {
        p.parse().unwrap_or_else(|_| fail("bad HAND_PORT"))
    });
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    // For a person's answer from elsewhere (Cue on a phone). Whoever holds it can say yes, so it must not be the agent's token.
    let approval_token = env("HAND_APPROVAL_TOKEN");
    if approval_token.is_some() && approval_token == hand_token {
        fail("HAND_APPROVAL_TOKEN must differ from HAND_TOKEN: the agent has that one");
    }
    let answers_elsewhere = approval_token.is_some();
    let app = build_router(
        hand,
        Arc::clone(&approvals),
        hand_token.clone(),
        approval_token,
    );
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| fail(format!("failed to bind {addr}: {e}")));

    println!("sight-hand listening on http://{addr}");
    println!("  Eye: {eye_url} (session {session})");
    println!(
        "  Input: {backend_name}{}",
        if dry_run {
            " (nothing is sent; set HAND_BACKEND=win32 for real input)"
        } else {
            " (REAL INPUT)"
        }
    );
    match (&hand_token, generated) {
        (Some(t), true) => println!("  Token: {t} (set HAND_TOKEN to choose one)"),
        (Some(_), false) => println!("  Auth: bearer token (HAND_TOKEN)"),
        (None, _) => println!("  Auth: OFF (HAND_TOKEN=none). Any local process can drive input."),
    }
    if let Some(w) = &cfg_window {
        println!("  Window guard: input only while '{w}' is in front (HAND_WINDOW)");
    }
    println!(
        "  Gates: {}{}",
        gate_mode.as_str(),
        match gate_mode {
            GateMode::Strict => " (human approval required for gated actions)",
            GateMode::Guarded =>
                " (routine submit/send/confirm auto-approved; financial/destructive still gated)",
            GateMode::Risky => " (WARNING: ALL GATED ACTIONS AUTO-APPROVED WITHOUT HUMAN INPUT)",
        }
    );
    if allow_passwords {
        println!("  Passwords: ALLOWED in risky mode (HAND_ALLOW_PASSWORDS=1)");
    }
    if allow_checkout_page && gate_mode == GateMode::Guarded {
        println!(
            "  Checkout page: \"Proceed to checkout\" may be pressed when the task asks for it"
        );
    }
    if let Some(path) = &cfg_audit {
        println!("  Audit log: {}", path.display());
    }
    if let Some(limit) = cfg_rate {
        println!("  Rate cap: max {limit} auto-approved gated actions/min");
    }
    println!("  Console: `y <id>` / `n <id>` for approvals, `stop` / `kill` for immediate halt.");

    if answers_elsewhere {
        println!("  Approvals are also taken from whoever holds HAND_APPROVAL_TOKEN (Cue)");
    }

    // A person approves gated steps or trips the kill-switch here, at the hand's own console.
    let console = Arc::clone(&approvals);
    let console_kill = Arc::clone(&killed);
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let trimmed = line.trim().to_ascii_lowercase();
            if matches!(trimmed.as_str(), "stop" | "kill" | "halt") {
                console_kill.store(true, Ordering::Relaxed);
                eprintln!("[hand] KILL-SWITCH ACTIVATED: all further input will be rejected.");
                continue;
            }
            if let Some(reply) = console.handle_console_line(&line) {
                eprintln!("[hand] {reply}");
            }
        }
    });

    if let Err(e) = axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
    {
        fail(format!("server error: {e}"));
    }
}
