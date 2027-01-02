//! Battery: the hand's HTTP API (auth, loopback, approvals, malformed bodies).

mod common;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use common::*;
use http_body_util::BodyExt;
use serde_json::Value;
use sight_hand::server::build_router;
use tower::ServiceExt;

const TOKEN: &str = "test-token";

fn app(token: Option<&str>) -> (Router, Arc<Approvals>) {
    app_with(token, None)
}

fn app_with(token: Option<&str>, approval_token: Option<&str>) -> (Router, Arc<Approvals>) {
    let eye = one(vec![
        button("t1:1", "Compose", 10.0, 10.0),
        button("t1:8", "Send", 500.0, 10.0),
    ]);
    let approvals = Arc::new(Approvals::new(Duration::from_secs(60), false));
    let hand = Hand::new(
        Box::new(eye),
        Box::new(DryRun::quiet()),
        Arc::clone(&approvals),
        fast_cfg(),
    );
    let router = build_router(
        Arc::new(Mutex::new(hand)),
        Arc::clone(&approvals),
        token.map(String::from),
        approval_token.map(String::from),
    );
    (router, approvals)
}

fn req(method: Method, path: &str) -> axum::http::request::Builder {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, "127.0.0.1:48722")
}

async fn send(app: &Router, r: Request<Body>) -> (StatusCode, Value) {
    let resp = app.clone().oneshot(r).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn act_body(json: &str) -> Request<Body> {
    req(Method::POST, "/act")
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json.to_string()))
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn health_needs_no_token() {
    let (app, _) = app(Some(TOKEN));
    let (status, body) = send(
        &app,
        req(Method::GET, "/health").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], true);
    assert_eq!(body["dry_run"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn act_round_trip() {
    let (app, _) = app(Some(TOKEN));
    let (status, body) = send(
        &app,
        act_body(r#"{"do":"click","target":{"label":"Compose"},"timeout_ms":100}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "NoEffect");
    assert_eq!(body["point"]["x"], 60.0);
}

#[tokio::test(flavor = "multi_thread")]
async fn act_needs_the_right_token() {
    let (app, _) = app(Some(TOKEN));
    for auth in [
        None,
        Some("Bearer wrong"),
        Some("Bearer "),
        Some(TOKEN),
        Some("Basic dGVzdA=="),
    ] {
        let mut b = req(Method::POST, "/act").header(header::CONTENT_TYPE, "application/json");
        if let Some(a) = auth {
            b = b.header(header::AUTHORIZATION, a);
        }
        let (status, _) = send(
            &app,
            b.body(Body::from(r#"{"do":"key","keys":"esc"}"#)).unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{auth:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_loopback_hosts_are_answered() {
    let (app, _) = app(Some(TOKEN));
    for (host, ok) in [
        ("127.0.0.1:48722", true),
        ("localhost:48722", true),
        ("LOCALHOST", true),
        ("[::1]:48722", true),
        ("evil.example:48722", false),
        ("127.0.0.1.evil.example", false),
        ("192.168.1.20:48722", false),
        ("", false),
    ] {
        let r = Request::builder()
            .method(Method::GET)
            .uri("/health")
            .header(header::HOST, host)
            .body(Body::empty())
            .unwrap();
        let (status, _) = send(&app, r).await;
        assert_eq!(status == StatusCode::OK, ok, "host {host:?} -> {status}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_from_web_pages_are_refused() {
    let (app, _) = app(Some(TOKEN));
    let r = req(Method::POST, "/act")
        .header(header::ORIGIN, "https://evil.example")
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"do":"key","keys":"esc"}"#))
        .unwrap();
    let (status, _) = send(&app, r).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test(flavor = "multi_thread")]
async fn malformed_bodies_are_client_errors() {
    let (app, _) = app(Some(TOKEN));
    for body in ["", "not json", r#"{"do":"teleport"}"#, "[]"] {
        let (status, _) = send(&app, act_body(body)).await;
        assert!(status.is_client_error(), "{body:?} -> {status}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn gated_steps_show_up_in_approvals_but_cannot_be_approved_over_http() {
    let (app, approvals) = app(Some(TOKEN));
    let (_, body) = send(
        &app,
        act_body(r#"{"do":"click","target":{"label":"Send"}}"#),
    )
    .await;
    assert_eq!(body["status"], "NeedsUser");
    let id = body["approval_id"].as_str().unwrap().to_string();

    let list = req(Method::GET, "/approvals")
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .unwrap();
    let (status, pending) = send(&app, list).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(pending[0]["id"], id.as_str());
    assert_eq!(pending[0]["approved"], false);

    // No HTTP route approves anything.
    for (method, path) in [
        (Method::POST, "/approvals"),
        (Method::POST, &*format!("/approvals/{id}")),
        (Method::PUT, "/approvals"),
    ] {
        let r = req(method.clone(), path)
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(format!(r#"{{"id":"{id}","approved":true}}"#)))
            .unwrap();
        let (status, _) = send(&app, r).await;
        assert!(status.is_client_error(), "{method} {path} -> {status}");
    }
    assert!(approvals.list().iter().all(|p| !p.approved));
}

#[tokio::test(flavor = "multi_thread")]
async fn auth_off_lets_any_local_caller_act() {
    let (app, _) = app(None);
    let r = req(Method::POST, "/act")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"do":"key","keys":"esc"}"#))
        .unwrap();
    let (status, body) = send(&app, r).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "Done");
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_steps_run_one_at_a_time() {
    let (app, _) = app(Some(TOKEN));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let app = app.clone();
        handles.push(tokio::spawn(async move {
            send(
                &app,
                act_body(r#"{"do":"click","target":{"label":"Compose"},"timeout_ms":100}"#),
            )
            .await
        }));
    }
    let start = std::time::Instant::now();
    for h in handles {
        let (status, body) = h.await.unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["status"], "NoEffect");
    }
    // Each waits ~100 ms for a result; one at a time means at least ~400 ms in all.
    assert!(
        start.elapsed() >= Duration::from_millis(380),
        "{:?}",
        start.elapsed()
    );
}

fn answer(id: &str, token: &str, approve: bool) -> Request<Body> {
    req(Method::POST, &format!("/approvals/{id}"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(format!(r#"{{"approve":{approve}}}"#)))
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_yes_over_http_needs_the_token_for_approvals() {
    let (off, approvals) = app(Some(TOKEN));
    let id = approvals.request("k", "click \"Buy\"");
    for token in [TOKEN, "", "approver"] {
        assert_eq!(
            send(&off, answer(&id, token, true)).await.0,
            StatusCode::FORBIDDEN
        );
    }
    assert!(!approvals.list()[0].approved);

    let (on, approvals) = app_with(Some(TOKEN), Some("approver"));
    let id = approvals.request("k", "click \"Buy\"");
    assert_eq!(
        send(&on, answer(&id, TOKEN, true)).await.0,
        StatusCode::FORBIDDEN,
        "the agent's own token must not be enough"
    );
    assert!(!approvals.list()[0].approved);
    assert_eq!(
        send(&on, answer("nope", "approver", true)).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&on, answer(&id, "approver", true)).await.0,
        StatusCode::OK
    );
    assert!(approvals.list()[0].approved);

    let id = approvals.request("other", "click \"Delete\"");
    assert_eq!(
        send(&on, answer(&id, "approver", false)).await.0,
        StatusCode::OK
    );
    assert!(approvals.list().iter().all(|p| p.id != id));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_token_for_approvals_cannot_act() {
    let (app, _) = app_with(Some(TOKEN), Some("approver"));
    let r = req(Method::POST, "/act")
        .header(header::AUTHORIZATION, "Bearer approver")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"do":"key","keys":"tab"}"#))
        .unwrap();
    assert_eq!(send(&app, r).await.0, StatusCode::UNAUTHORIZED);
}
