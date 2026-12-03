use std::io::BufRead;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sight_hand::backend::{DryRun, InputBackend};
use sight_hand::eye::HttpEye;
use sight_hand::gates::Approvals;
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

    let cfg_window = cfg.required_window.clone();
    let approvals = Arc::new(Approvals::new(Duration::from_secs(300), true));
    let backend = backend_from_env();
    let (backend_name, dry_run) = (backend.name(), backend.is_dry_run());
    let eye = HttpEye::new(&eye_url, eye_token, session.clone());
    let hand = Arc::new(Mutex::new(Hand::new(
        Box::new(eye),
        backend,
        Arc::clone(&approvals),
        cfg,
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
    let app = build_router(hand, Arc::clone(&approvals), hand_token.clone());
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
    println!("  Approvals: type `y <id>` or `n <id>` here when a step needs one.");

    // A person approves gated steps here, at the hand's own console.
    let console = Arc::clone(&approvals);
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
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
