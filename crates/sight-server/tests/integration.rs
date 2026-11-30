use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sight_capture::encode_frame_png;
use sight_core::{
    CoordinateSpace, ObservationEnvelope, QueryStatus, RawFrame, ReplayBatch, TierLevel,
};
use sight_server::{
    build_router, CalibrateResponse, HealthResponse, QueryApiResponse, ServerConfig,
    SessionSummary, SightEngine,
};
use sight_tier1::Tier1Config;
use tower::ServiceExt;

fn draw_rect(frame: &mut RawFrame, x0: u32, y0: u32, w: u32, h: u32, color: [u8; 4]) {
    for y in y0..(y0 + h).min(frame.height) {
        for x in x0..(x0 + w).min(frame.width) {
            let idx = ((y as usize) * (frame.width as usize) + (x as usize)) * 4;
            frame.rgba[idx..idx + 4].copy_from_slice(&color);
        }
    }
}

fn draw_rect_border(
    frame: &mut RawFrame,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
    thickness: u32,
    color: [u8; 4],
) {
    draw_rect(frame, x0, y0, w, thickness, color);
    draw_rect(frame, x0, y0 + h.saturating_sub(thickness), w, thickness, color);
    draw_rect(frame, x0, y0, thickness, h, color);
    draw_rect(frame, x0 + w.saturating_sub(thickness), y0, thickness, h, color);
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        'S' => [0b01110, 0b10001, 0b10000, 0b01110, 0b00001, 0b10001, 0b01110],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        _ => [0; 7],
    }
}

fn draw_button_with_text(
    frame: &mut RawFrame,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
    text: &str,
) {
    // High-contrast solid primary button with crisp white 2x-scaled 5x7 glyphs.
    draw_rect(frame, x0, y0, w, h, [30, 110, 230, 255]);

    let scale = 2u32;
    let char_w = 5 * scale;
    let spacing = 4u32;
    let total_w = (text.len() as u32) * char_w + (text.len().saturating_sub(1) as u32) * spacing;
    let start_x = x0 + (w.saturating_sub(total_w)) / 2;
    let start_y = y0 + (h.saturating_sub(7 * scale)) / 2;

    for (i, ch) in text.chars().enumerate() {
        let rows = glyph_5x7(ch);
        let cx = start_x + (i as u32) * (char_w + spacing);
        for (ry, row_bits) in rows.iter().enumerate() {
            for rx in 0..5u32 {
                if (row_bits >> (4 - rx)) & 1 == 1 {
                    draw_rect(
                        frame,
                        cx + rx * scale,
                        start_y + (ry as u32) * scale,
                        scale,
                        scale,
                        [255, 255, 255, 255],
                    );
                }
            }
        }
    }
}

fn draw_chrome_icon(frame: &mut RawFrame, x0: u32, y0: u32, size: u32) {
    let half = size / 2;
    draw_rect(frame, x0, y0, size, half, [230, 65, 55, 255]);
    draw_rect(frame, x0, y0 + half, half, half, [55, 175, 85, 255]);
    draw_rect(frame, x0 + half, y0 + half, half, half, [245, 195, 45, 255]);
    draw_rect(
        frame,
        x0 + size / 4,
        y0 + size / 4,
        half,
        half,
        [45, 130, 235, 255],
    );
    draw_rect_border(frame, x0, y0, size, size, 2, [20, 24, 30, 255]);
}

async fn send_json(
    app: &axum::Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut builder = Request::builder().method(method).uri(uri);
    let req_body = if let Some(val) = body {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from(val.to_string())
    } else {
        Body::empty()
    };
    let req = builder.body(req_body).unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, headers, bytes)
}

#[tokio::test]
async fn full_push_calibrate_query_memory_relocation_observe_jpeg_and_hud() {
    let engine = Arc::new(SightEngine::new(Tier1Config::default(), None).unwrap());
    let app = build_router(engine, ServerConfig::default());

    // 1. Verify embedded Live Visual HUD on GET /.
    let (status, _, hud_bytes) = send_json(&app, Method::GET, "/", None).await;
    assert_eq!(status, StatusCode::OK);
    let hud = String::from_utf8(hud_bytes).unwrap();
    assert!(hud.contains("AgentDigitalSight v2"));
    assert!(hud.contains("hudCanvas"));

    // 2. Verify GET /health and GET /sources.
    let (status, _, bytes) = send_json(&app, Method::GET, "/health", None).await;
    assert_eq!(status, StatusCode::OK);
    let health: HealthResponse = serde_json::from_slice(&bytes).unwrap();
    assert!(health.visual_only);
    assert_eq!(health.status, "ready");

    let (status, _, bytes) = send_json(&app, Method::GET, "/sources", None).await;
    assert_eq!(status, StatusCode::OK);
    let sources: Vec<Value> = serde_json::from_slice(&bytes).unwrap();
    assert!(sources.iter().any(|s| s["kind"] == "push"));

    // 3. Create a Push session.
    let (status, _, bytes) = send_json(
        &app,
        Method::POST,
        "/sessions",
        Some(json!({ "mode": "push" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let session: SessionSummary = serde_json::from_slice(&bytes).unwrap();
    let sid = session.id;

    // 4. Calibrate 4 corners of a 320x240 frame to a 320mm x 240mm physical plane.
    let (status, _, bytes) = send_json(
        &app,
        Method::POST,
        &format!("/sessions/{sid}/calibrate"),
        Some(json!({
            "corners": [[0.0, 0.0], [320.0, 0.0], [320.0, 240.0], [0.0, 240.0]],
            "target_width": 320.0,
            "target_height": 240.0,
            "space": "CalibratedPlaneMm"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let calib: CalibrateResponse = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(calib.transform_version, 1);
    assert_eq!(calib.space, CoordinateSpace::CalibratedPlaneMm);
    assert!(calib.reprojection_error < 0.05);

    // 5. Push Frame 1 containing a crisp "SAVE" button at (32, 48, 108, 42) + Chrome icon.
    let mut frame1 = RawFrame::solid(320, 240, [238, 241, 246, 255], 1_000);
    draw_button_with_text(&mut frame1, 32, 48, 108, 42, "SAVE");
    draw_chrome_icon(&mut frame1, 24, 156, 40);
    let png1 = encode_frame_png(&frame1).unwrap();

    let req1 = Request::builder()
        .method(Method::POST)
        .uri(format!("/sessions/{sid}/frame"))
        .header(header::CONTENT_TYPE, "image/png")
        .body(Body::from(png1))
        .unwrap();
    let resp1 = app.clone().oneshot(req1).await.unwrap();
    assert_eq!(resp1.status(), StatusCode::OK);

    // 6. Query 1 (cold VisualMemory): must escalate to Tier 1, locate SAVE, map calibration, and cache patch!
    let (status, _, bytes) = send_json(
        &app,
        Method::POST,
        &format!("/sessions/{sid}/query"),
        Some(json!({
            "target": "SAVE",
            "min_confidence": 0.45,
            "max_tier": 1
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let q1: QueryApiResponse = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(q1.result.tier_used, TierLevel::T1Onnx);
    assert_eq!(q1.result.status, QueryStatus::Found);
    assert!(q1.calibrated);
    assert!(
        q1.memory_entries >= 1,
        "expected VisualMemory to cache SAVE patch after Tier 1 discovery, trace={:?}",
        q1.result.route_trace
    );
    let top1 = &q1.result.candidates[0];
    let cal1 = top1.calibrated.expect("calibrated target expected");
    assert_eq!(cal1.space, CoordinateSpace::CalibratedPlaneMm);
    assert!((cal1.target_x - 86.0).abs() < 25.0, "got target_x={}", cal1.target_x);
    assert!((cal1.target_y - 69.0).abs() < 25.0, "got target_y={}", cal1.target_y);

    // 7. Push Frame 2 where the "SAVE" button MOVED across the screen to (176, 148, 108, 42)!
    let mut frame2 = RawFrame::solid(320, 240, [238, 241, 246, 255], 2_000);
    draw_button_with_text(&mut frame2, 176, 148, 108, 42, "SAVE");
    draw_chrome_icon(&mut frame2, 24, 156, 40);
    let png2 = encode_frame_png(&frame2).unwrap();

    let req2 = Request::builder()
        .method(Method::POST)
        .uri(format!("/sessions/{sid}/frame"))
        .header(header::CONTENT_TYPE, "image/png")
        .body(Body::from(png2))
        .unwrap();
    let resp2 = app.clone().oneshot(req2).await.unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);

    // 8. Query 2 on moved Frame 2: must resolve via T0Memory fast path and track the new position!
    let (status, _, bytes) = send_json(
        &app,
        Method::POST,
        &format!("/sessions/{sid}/query"),
        Some(json!({
            "target": "SAVE",
            "min_confidence": 0.70,
            "max_tier": 2
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let q2: QueryApiResponse = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        q2.result.tier_used,
        TierLevel::T0Memory,
        "expected T0Memory fast path on moved button, trace={:?}",
        q2.result.route_trace
    );
    assert_eq!(q2.result.status, QueryStatus::Found);
    assert!(q2.memory_hits >= 1);
    let top2 = &q2.result.candidates[0];
    assert!(
        (top2.bounds.x - 176.0).abs() <= 16.0,
        "expected relocated x near 176, got {}",
        top2.bounds.x
    );
    assert!(
        (top2.bounds.y - 148.0).abs() <= 16.0,
        "expected relocated y near 148, got {}",
        top2.bounds.y
    );
    let cal2 = top2.calibrated.expect("calibrated target expected on frame 2");
    assert!((cal2.target_x - 230.0).abs() < 25.0, "got target_x={}", cal2.target_x);
    assert!((cal2.target_y - 169.0).abs() < 25.0, "got target_y={}", cal2.target_y);

    // 9. Verify GET /sessions/{id}/observe returns ObservationEnvelope.
    let (status, headers, bytes) =
        send_json(&app, Method::GET, &format!("/sessions/{sid}/observe"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
    let env: ObservationEnvelope = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(env.frame_width, 320);
    assert_eq!(env.frame_height, 240);
    assert!(!env.elements.is_empty());

    // 10. Verify GET /sessions/{id}/frame.jpg returns JPEG with Cache-Control: no-store.
    let (status, headers, jpeg) =
        send_json(&app, Method::GET, &format!("/sessions/{sid}/frame.jpg"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(header::CONTENT_TYPE).unwrap(), "image/jpeg");
    assert_eq!(headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
    assert!(jpeg.len() > 2 && jpeg[0] == 0xFF && jpeg[1] == 0xD8);

    // 11. Verify GET /sessions/{id}/watch?after_sequence=0 returns JSON ReplayBatch.
    let (status, _, bytes) = send_json(
        &app,
        Method::GET,
        &format!("/sessions/{sid}/watch?after_sequence=0"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let batch: ReplayBatch = serde_json::from_slice(&bytes).unwrap();
    assert!(!batch.events.is_empty());

    // 12. Delete session cleanly.
    let (status, _, _) =
        send_json(&app, Method::DELETE, &format!("/sessions/{sid}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}
