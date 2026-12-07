//! The hand's HTTP API: `POST /act`, `GET /approvals`, `GET /health`.
//! Loopback only, bearer token, same rules as the eye's server.

use std::sync::{Arc, Mutex};

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;

use crate::gates::Approvals;
use crate::protocol::{ActRequest, ActResult, ActStatus};
use crate::reflex::Hand;

#[derive(Clone)]
struct AppState {
    hand: Arc<Mutex<Hand>>,
    approvals: Arc<Approvals>,
    token: Option<Arc<str>>,
}

pub fn build_router(
    hand: Arc<Mutex<Hand>>,
    approvals: Arc<Approvals>,
    token: Option<String>,
) -> Router {
    let state = AppState {
        hand,
        approvals,
        token: token.map(Arc::from),
    };
    Router::new()
        .route("/health", get(health))
        .route("/act", post(act))
        .route("/approvals", get(list_approvals))
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .with_state(state)
}

async fn guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if !is_loopback_authority(host) {
        return forbidden("the hand only answers on loopback");
    }
    if req.headers().contains_key(header::ORIGIN) {
        return forbidden("browser requests from web pages are refused");
    }
    if req.uri().path() != "/health" {
        if let Some(expected) = &state.token {
            let ok = bearer(req.headers())
                .is_some_and(|got| constant_time_eq(got.as_bytes(), expected.as_bytes()));
            if !ok {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error": "unauthorized", "detail": "send Authorization: Bearer <HAND_TOKEN>"})),
                )
                    .into_response();
            }
        }
    }
    next.run(req).await
}

fn forbidden(detail: &str) -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({"error": "forbidden", "detail": detail})),
    )
        .into_response()
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn is_loopback_authority(authority: &str) -> bool {
    let host = if let Some(rest) = authority.strip_prefix('[') {
        match rest.split_once(']') {
            Some((h, _)) => h,
            None => return false,
        }
    } else {
        authority.rsplit_once(':').map_or(authority, |(h, _)| h)
    };
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

async fn health(State(state): State<AppState>) -> impl IntoResponse {
    let hand = Arc::clone(&state.hand);
    let info = tokio::task::spawn_blocking(move || {
        let h = hand.lock().ok()?;
        Some((
            h.backend_name(),
            h.is_dry_run(),
            h.eye_description(),
            h.gate_mode(),
            h.allow_passwords(),
            h.is_killed(),
        ))
    })
    .await
    .ok()
    .flatten();
    match info {
        Some((backend, dry_run, eye, gate_mode, allow_passwords, killed)) => Json(json!({
            "ok": !killed,
            "backend": backend,
            "dry_run": dry_run,
            "eye": eye,
            "gate_mode": gate_mode.as_str(),
            "allow_passwords": allow_passwords,
            "killed": killed,
        })),
        None => Json(json!({"ok": false, "detail": "the hand is busy or failed"})),
    }
}

async fn act(State(state): State<AppState>, Json(req): Json<ActRequest>) -> impl IntoResponse {
    let hand = Arc::clone(&state.hand);
    // One step at a time: the lock makes concurrent requests queue.
    let result = tokio::task::spawn_blocking(move || match hand.lock() {
        Ok(mut h) => h.act(req),
        Err(_) => ActResult::new(
            ActStatus::Error,
            "the hand failed during an earlier step; restart it",
        ),
    })
    .await
    .unwrap_or_else(|e| ActResult::new(ActStatus::Error, format!("act task failed: {e}")));
    Json(result)
}

async fn list_approvals(State(state): State<AppState>) -> impl IntoResponse {
    Json(state.approvals.list())
}
