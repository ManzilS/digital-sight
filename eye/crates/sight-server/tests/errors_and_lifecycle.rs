//! HTTP error paths and session lifecycle for sight-server.
//!
//! `integration.rs` covers the happy path (push -> query -> observe) and the auth guards.
//! These tests pin down what happens when a client gets it wrong: unknown sessions, bad
//! bodies and bad images must come back as 4xx, never as a 5xx or a hang.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sight_capture::encode_frame_png;
use sight_core::RawFrame;
use sight_server::{build_router, ServerConfig, SessionSummary, SightEngine};
use sight_tier1::Tier1Config;
use tower::ServiceExt;

fn app() -> axum::Router {
    let engine = Arc::new(SightEngine::new(Tier1Config::default(), None).unwrap());
    build_router(engine, ServerConfig::default())
}

async fn send(app: &axum::Router, req: Request<Body>) -> (StatusCode, Vec<u8>) {
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, bytes)
}

fn json_req(method: Method, uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn empty_req(method: Method, uri: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .unwrap()
}

fn png_req(uri: &str, bytes: Vec<u8>) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::CONTENT_TYPE, "image/png")
        .body(Body::from(bytes))
        .unwrap()
}

async fn create_push_session(app: &axum::Router) -> String {
    let (status, bytes) = send(
        app,
        json_req(Method::POST, "/sessions", json!({ "mode": "push" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    serde_json::from_slice::<SessionSummary>(&bytes).unwrap().id
}

fn assert_client_error(status: StatusCode, what: &str) {
    assert!(
        status.is_client_error(),
        "{what}: expected a 4xx, got {status}"
    );
}

#[tokio::test]
async fn unknown_session_is_404_on_every_session_route() {
    let app = app();
    let sid = "does-not-exist";

    let (status, _) = send(
        &app,
        empty_req(Method::GET, &format!("/sessions/{sid}/observe")),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "observe");

    let (status, _) = send(
        &app,
        json_req(
            Method::POST,
            &format!("/sessions/{sid}/query"),
            json!({ "target": "Save" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "query");

    let png = encode_frame_png(&RawFrame::solid(64, 48, [255, 255, 255, 255], 1)).unwrap();
    let (status, _) = send(&app, png_req(&format!("/sessions/{sid}/frame"), png)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "frame upload");

    let (status, _) = send(
        &app,
        empty_req(Method::GET, &format!("/sessions/{sid}/frame.jpg")),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "frame.jpg");

    let (status, _) = send(&app, empty_req(Method::DELETE, &format!("/sessions/{sid}"))).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "delete");
}

#[tokio::test]
async fn create_list_delete_roundtrip() {
    let app = app();
    let sid = create_push_session(&app).await;

    let (status, bytes) = send(&app, empty_req(Method::GET, "/sessions")).await;
    assert_eq!(status, StatusCode::OK);
    let listed: Value = serde_json::from_slice(&bytes).unwrap();
    let text = listed.to_string();
    assert!(text.contains(&sid), "new session missing from list: {text}");

    let (status, _) = send(&app, empty_req(Method::DELETE, &format!("/sessions/{sid}"))).await;
    assert!(status.is_success(), "delete returned {status}");

    let (status, bytes) = send(&app, empty_req(Method::GET, "/sessions")).await;
    assert_eq!(status, StatusCode::OK);
    let text = String::from_utf8(bytes).unwrap();
    assert!(!text.contains(&sid), "deleted session still listed: {text}");

    // Once deleted, the session behaves like any unknown one.
    let (status, _) = send(
        &app,
        empty_req(Method::GET, &format!("/sessions/{sid}/observe")),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn bad_session_requests_are_client_errors() {
    let app = app();

    let (status, _) = send(
        &app,
        json_req(Method::POST, "/sessions", json!({ "mode": "teleport" })),
    )
    .await;
    assert_client_error(status, "unknown mode");

    let (status, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri("/sessions")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{not json"))
            .unwrap(),
    )
    .await;
    assert_client_error(status, "malformed JSON");
}

#[tokio::test]
async fn bad_frames_are_client_errors() {
    let app = app();
    let sid = create_push_session(&app).await;
    let uri = format!("/sessions/{sid}/frame");

    let (status, _) = send(&app, png_req(&uri, b"definitely not a png".to_vec())).await;
    assert_client_error(status, "garbage bytes as PNG");

    let (status, _) = send(&app, png_req(&uri, Vec::new())).await;
    assert_client_error(status, "empty frame body");

    // A good frame still works after the bad ones.
    let png = encode_frame_png(&RawFrame::solid(64, 48, [255, 255, 255, 255], 1)).unwrap();
    let (status, _) = send(&app, png_req(&uri, png)).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn query_with_bad_body_is_client_error() {
    let app = app();
    let sid = create_push_session(&app).await;
    let png = encode_frame_png(&RawFrame::solid(64, 48, [255, 255, 255, 255], 1)).unwrap();
    assert_eq!(
        send(&app, png_req(&format!("/sessions/{sid}/frame"), png))
            .await
            .0,
        StatusCode::OK
    );

    let (status, _) = send(
        &app,
        Request::builder()
            .method(Method::POST)
            .uri(format!("/sessions/{sid}/query"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("[]"))
            .unwrap(),
    )
    .await;
    assert_client_error(status, "query with wrong JSON shape");
}

#[tokio::test]
async fn observe_before_any_frame_does_not_5xx() {
    let app = app();
    let sid = create_push_session(&app).await;
    let (status, bytes) = send(
        &app,
        empty_req(Method::GET, &format!("/sessions/{sid}/observe")),
    )
    .await;
    assert!(
        !status.is_server_error(),
        "observe with no frame yet returned {status}: {}",
        String::from_utf8_lossy(&bytes)
    );
}
