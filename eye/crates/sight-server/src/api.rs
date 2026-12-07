use std::convert::Infallible;
use std::path::{Component, Path as FsPath, PathBuf};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use sight_capture::CaptureConfig;
use sight_core::{ElementRole, ObservationEnvelope, ReadStatus};
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

use crate::engine::{
    CalibrateRequest, EngineError, QueryApiRequest, SightEngine, TeachIconRequest,
};

const DEFAULT_PORT: u16 = 48_721;
const MAX_JSON_BODY_BYTES: usize = 512 * 1024;
const MAX_FRAME_BODY_BYTES: usize = 64 * 1024 * 1024;
const HUD_HTML: &str = include_str!("hud.html");

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub port: u16,
    /// Bearer token every API call must present. `None` turns auth off (tests, or
    /// `SIGHT_TOKEN=none` for a trusted machine).
    pub token: Option<String>,
    /// True when the token was generated at startup rather than set by the user.
    pub token_generated: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            token: None,
            token_generated: false,
        }
    }
}

impl ServerConfig {
    pub fn from_env() -> Self {
        let port = std::env::var("SIGHT_PORT")
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .filter(|&p| p > 0)
            .unwrap_or(DEFAULT_PORT);
        // Auth is on by default: an unset SIGHT_TOKEN gets a random per-run token, because
        // otherwise any local process (or a DNS-rebound web page) could read the screen.
        let raw = std::env::var("SIGHT_TOKEN")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let (token, token_generated) = match raw {
            Some(v) if v.eq_ignore_ascii_case("none") => (None, false),
            Some(v) => (Some(v), false),
            None => (Some(generate_token()), true),
        };
        Self {
            port,
            token,
            token_generated,
        }
    }
}

fn generate_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

#[derive(Clone)]
struct AppState {
    engine: Arc<SightEngine>,
    token: Option<Arc<String>>,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    error: String,
    detail: String,
}

struct ApiError {
    status: StatusCode,
    error: &'static str,
    detail: String,
}

impl ApiError {
    fn bad_request(detail: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            error: "bad_request",
            detail: detail.into(),
        }
    }
}

impl From<EngineError> for ApiError {
    fn from(err: EngineError) -> Self {
        match err {
            EngineError::NotFound(detail) => Self {
                status: StatusCode::NOT_FOUND,
                error: "not_found",
                detail,
            },
            EngineError::BadRequest(detail) => Self {
                status: StatusCode::BAD_REQUEST,
                error: "bad_request",
                detail,
            },
            EngineError::CapacityExceeded(detail) => Self {
                status: StatusCode::SERVICE_UNAVAILABLE,
                error: "capacity_exceeded",
                detail,
            },
            EngineError::Core(core_err) => Self {
                status: StatusCode::BAD_REQUEST,
                error: "invalid_parameters",
                detail: core_err.to_string(),
            },
            EngineError::Capture(cap_err) => Self {
                status: StatusCode::BAD_REQUEST,
                error: "capture_error",
                detail: cap_err.to_string(),
            },
            EngineError::Tier1(t1_err) => Self {
                status: StatusCode::INTERNAL_SERVER_ERROR,
                error: "tier1_error",
                detail: t1_err.to_string(),
            },
            EngineError::Tier2(t2_err) => Self {
                status: StatusCode::BAD_GATEWAY,
                error: "tier2_error",
                detail: t2_err.to_string(),
            },
            EngineError::Internal(detail) => Self {
                status: StatusCode::INTERNAL_SERVER_ERROR,
                error: "internal_error",
                detail,
            },
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Json(ErrorBody {
            error: String::from(self.error),
            detail: self.detail,
        });
        (self.status, body).into_response()
    }
}

pub fn build_router(engine: Arc<SightEngine>, config: ServerConfig) -> Router {
    let state = AppState {
        engine,
        token: config.token.map(Arc::new),
    };

    let frame_upload_route = Router::new()
        .route("/sessions/{id}/frame", post(upload_frame))
        .layer(DefaultBodyLimit::max(MAX_FRAME_BODY_BYTES));

    let api_routes = Router::new()
        .route("/", get(serve_hud))
        .route("/health", get(health))
        .route("/sources", get(list_sources))
        .route("/test-set", get(list_test_set))
        .route("/memory", get(list_persistent_icons))
        .route("/memory/teach", post(teach_icon))
        .route("/memory/{label}", delete(delete_persistent_icon))
        .route("/sessions", post(create_session).get(list_sessions))
        .route("/sessions/{id}", delete(delete_session))
        .route("/sessions/{id}/test-image", post(load_test_image))
        .route("/sessions/{id}/frame.jpg", get(get_frame_jpeg))
        .route("/sessions/{id}/calibrate", post(calibrate_session))
        .route("/sessions/{id}/query", post(query_session))
        .route("/sessions/{id}/observe", get(observe_session))
        .route("/sessions/{id}/watch", get(watch_session))
        .layer(DefaultBodyLimit::max(MAX_JSON_BODY_BYTES))
        .merge(frame_upload_route);

    // No CORS layer: the HUD is served from this origin, so cross-origin reads stay blocked
    // by the browser. The origin/host guard runs first so a rebound or foreign page is
    // refused before auth is even considered.
    api_routes
        .layer(middleware::from_fn_with_state(state.clone(), auth_middleware))
        .layer(middleware::from_fn(origin_guard))
        .with_state(state)
}

/// Rejects requests whose `Host` is not a loopback name (DNS rebinding) and requests whose
/// `Origin` names a different site (cross-site calls from a web page).
async fn origin_guard(req: Request, next: Next) -> Response {
    let headers = req.headers();
    if let Some(host) = headers.get(header::HOST) {
        let ok = host.to_str().ok().is_some_and(is_loopback_authority);
        if !ok {
            return forbidden("Host header must be 127.0.0.1, localhost or [::1].");
        }
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let ok = origin.to_str().ok().is_some_and(|o| {
            o.strip_prefix("http://")
                .or_else(|| o.strip_prefix("https://"))
                .is_some_and(is_loopback_authority)
        });
        if !ok {
            return forbidden("Cross-origin requests are not allowed.");
        }
    }
    next.run(req).await
}

fn is_loopback_authority(authority: &str) -> bool {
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

fn forbidden(detail: &str) -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(ErrorBody {
            error: String::from("forbidden"),
            detail: String::from(detail),
        }),
    )
        .into_response()
}

async fn auth_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let Some(expected) = &state.token else {
        return next.run(req).await;
    };

    let path = req.uri().path();
    if path == "/" || path == "/health" {
        return next.run(req).await;
    }

    // Header only: a token in the URL would end up in history, logs and Referer headers.
    let presented = extract_bearer_token(req.headers());

    match presented {
        Some(token) if constant_time_eq(token.as_bytes(), expected.as_bytes()) => {
            next.run(req).await
        }
        _ => {
            let mut resp = (
                StatusCode::UNAUTHORIZED,
                Json(ErrorBody {
                    error: String::from("unauthorized"),
                    detail: String::from("Valid Bearer token required."),
                }),
            )
                .into_response();
            resp.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Bearer"),
            );
            resp
        }
    }
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, value) = raw.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    None
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn serve_hud() -> impl IntoResponse {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    (headers, Html(HUD_HTML))
}

async fn health(State(state): State<AppState>) -> impl IntoResponse {
    let health = state.engine.health().await;
    Json(health)
}

async fn list_sources(State(state): State<AppState>) -> impl IntoResponse {
    let sources = state.engine.list_sources().await;
    Json(sources)
}

#[derive(Debug, Deserialize)]
struct LoadTestImageRequest {
    name: String,
}

async fn list_test_set() -> Result<impl IntoResponse, ApiError> {
    let names = tokio::task::spawn_blocking(scan_test_set_images)
        .await
        .map_err(|err| EngineError::Internal(format!("test-set scan failed: {err}")))?;
    Ok((StatusCode::OK, no_store_headers(), Json(names)))
}

async fn load_test_image(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<LoadTestImageRequest>,
) -> Result<Response, ApiError> {
    let clean_name = validate_test_image_name(&req.name)?;
    let file_path = resolve_test_set_dir().join(&clean_name);
    let name_for_err = clean_name.clone();
    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, EngineError> {
        if !file_path.is_file() {
            return Err(EngineError::NotFound(format!(
                "test image '{name_for_err}' not found in test-set"
            )));
        }
        std::fs::read(&file_path)
            .map_err(|err| EngineError::Internal(format!("failed to read '{name_for_err}': {err}")))
    })
    .await
    .map_err(|err| EngineError::Internal(format!("test image read task failed: {err}")))??;

    state.engine.reset_session_visual_state(&id).await?;
    state.engine.push_frame_bytes(&id, bytes).await?;
    let read = state.engine.observe_session(&id, None, None, 10_000).await?;
    let envelope = read.observation.ok_or_else(|| {
        EngineError::Internal(String::from("observation missing after loading test image"))
    })?;
    let resp = ObserveApiResponse::from_envelope(envelope);
    Ok((StatusCode::OK, no_store_headers(), Json(resp)).into_response())
}

#[derive(Debug, Serialize)]
struct ObserveApiResponse {
    #[serde(flatten)]
    envelope: ObservationEnvelope,
    unknown_icon_count: usize,
}

impl ObserveApiResponse {
    fn from_envelope(envelope: ObservationEnvelope) -> Self {
        let unknown_icon_count = envelope
            .elements
            .iter()
            .filter(|el| el.role == ElementRole::Icon && el.label.is_none())
            .count();
        Self {
            envelope,
            unknown_icon_count,
        }
    }
}

async fn teach_icon(
    State(state): State<AppState>,
    Json(req): Json<TeachIconRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let resp = state.engine.teach_icon(req).await?;
    Ok((StatusCode::OK, no_store_headers(), Json(resp)))
}

async fn list_persistent_icons(State(state): State<AppState>) -> impl IntoResponse {
    let items = state.engine.list_persistent_icons().await;
    (StatusCode::OK, no_store_headers(), Json(items))
}

async fn delete_persistent_icon(
    State(state): State<AppState>,
    Path(label): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let resp = state.engine.delete_persistent_icon(&label).await?;
    Ok((StatusCode::OK, no_store_headers(), Json(resp)))
}

fn validate_test_image_name(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
        || trimmed.contains('\0')
        || trimmed.contains("..")
    {
        return Err(ApiError::bad_request(
            "test image name must be a plain image filename without path separators",
        ));
    }

    let mut components = FsPath::new(trimmed).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(os)), None) if os.to_str() == Some(trimmed) => {}
        _ => {
            return Err(ApiError::bad_request(
                "test image name must be a single normal filename",
            ));
        }
    }

    if !is_supported_image_filename(trimmed) {
        return Err(ApiError::bad_request(
            "test image must end in .jpg, .jpeg, .png, or .webp",
        ));
    }

    Ok(String::from(trimmed))
}

fn resolve_test_set_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("SIGHT_TEST_SET_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    let mut candidates: Vec<PathBuf> = vec![PathBuf::from("./test-set")];
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            candidates.push(exe_dir.join("test-set"));
            candidates.push(exe_dir.join("../test-set"));
            candidates.push(exe_dir.join("../../test-set"));
            candidates.push(exe_dir.join("../../../test-set"));
        }
    }
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../test-set"));

    for candidate in &candidates {
        if dir_has_supported_images(candidate) {
            return candidate.clone();
        }
    }
    for candidate in &candidates {
        if candidate.is_dir() {
            return candidate.clone();
        }
    }
    PathBuf::from("./test-set")
}

fn dir_has_supported_images(dir: &FsPath) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry.path().is_file()
            && entry
                .file_name()
                .to_str()
                .is_some_and(is_supported_image_filename)
    })
}

fn scan_test_set_images() -> Vec<String> {
    let dir = resolve_test_set_dir();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            if !entry.path().is_file() {
                return None;
            }
            let name = entry.file_name().into_string().ok()?;
            is_supported_image_filename(&name).then_some(name)
        })
        .collect();
    names.sort_by_key(|a| a.to_ascii_lowercase());
    names
}

fn is_supported_image_filename(name: &str) -> bool {
    FsPath::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
                || ext.eq_ignore_ascii_case("png")
                || ext.eq_ignore_ascii_case("webp")
        })
}

async fn create_session(
    State(state): State<AppState>,
    Json(config): Json<CaptureConfig>,
) -> Result<impl IntoResponse, ApiError> {
    let summary = state.engine.create_session(config).await?;
    Ok((StatusCode::CREATED, Json(summary)))
}

async fn list_sessions(State(state): State<AppState>) -> impl IntoResponse {
    let sessions = state.engine.list_sessions().await;
    Json(sessions)
}

async fn delete_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    state.engine.delete_session(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct FrameUploadQuery {
    #[serde(default)]
    reset_memory: bool,
}

async fn upload_frame(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<FrameUploadQuery>,
    req: Request,
) -> Result<impl IntoResponse, ApiError> {
    let content_type = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    let bytes = if content_type.starts_with("multipart/form-data") {
        let mut multipart = Multipart::from_request(req, &state)
            .await
            .map_err(|err| ApiError::bad_request(format!("invalid multipart body: {err}")))?;
        let mut uploaded = None;
        while let Some(field) = multipart
            .next_field()
            .await
            .map_err(|err| ApiError::bad_request(format!("multipart read error: {err}")))?
        {
            let data = field
                .bytes()
                .await
                .map_err(|err| ApiError::bad_request(format!("multipart field error: {err}")))?;
            if !data.is_empty() {
                uploaded = Some(data.to_vec());
                break;
            }
        }
        uploaded.ok_or_else(|| ApiError::bad_request("multipart body contained no image bytes"))?
    } else {
        let body = Bytes::from_request(req, &state)
            .await
            .map_err(|err| ApiError::bad_request(format!("failed to read frame body: {err}")))?;
        body.to_vec()
    };

    let resp = state
        .engine
        .push_frame_bytes_with_reset(&id, bytes, query.reset_memory)
        .await?;
    Ok((StatusCode::OK, no_store_headers(), Json(resp)))
}

#[derive(Debug, Deserialize)]
struct FrameJpegQuery {
    #[serde(default = "default_jpeg_quality")]
    quality: u8,
}

fn default_jpeg_quality() -> u8 {
    80
}

async fn get_frame_jpeg(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<FrameJpegQuery>,
) -> Result<Response, ApiError> {
    let (jpeg, frame_ts) = state.engine.get_frame_jpeg(&id, query.quality).await?;
    let mut headers = no_store_headers();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    // Lets a client teach an icon against exactly this frame (`frame_timestamp_ms`).
    if let Ok(v) = HeaderValue::from_str(&frame_ts.to_string()) {
        headers.insert("x-frame-timestamp", v);
    }
    Ok((StatusCode::OK, headers, jpeg).into_response())
}

async fn calibrate_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<CalibrateRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let resp = state.engine.calibrate_session(&id, req).await?;
    Ok((StatusCode::OK, no_store_headers(), Json(resp)))
}

async fn query_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<QueryApiRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let core_req = req.into_core().map_err(EngineError::from)?;
    let resp = state.engine.query_session(&id, core_req).await?;
    Ok((StatusCode::OK, no_store_headers(), Json(resp)))
}

#[derive(Debug, Deserialize)]
struct ObserveQuery {
    if_sequence: Option<u64>,
    /// Epoch of the observation `if_sequence` refers to. Sequence numbers restart after a
    /// reset, so without it a 304 is only given before the first reset.
    if_epoch: Option<u64>,
    #[serde(default = "default_max_age_ms")]
    max_age_ms: u64,
    tier: Option<u8>,
    format: Option<String>,
}

fn default_max_age_ms() -> u64 {
    10_000
}

async fn observe_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<ObserveQuery>,
) -> Result<Response, ApiError> {
    let max_tier = query.tier.unwrap_or(1).min(1);
    let read = state
        .engine
        .observe_session_with_tier(
            &id,
            query.if_sequence,
            query.if_epoch,
            query.max_age_ms,
            max_tier,
        )
        .await?;

    if read.status == ReadStatus::Unchanged {
        return Ok((StatusCode::NOT_MODIFIED, no_store_headers()).into_response());
    }

    let envelope = read
        .observation
        .ok_or_else(|| EngineError::Internal(String::from("observation missing after capture")))?;
    if query
        .format
        .as_deref()
        .is_some_and(|f| f.eq_ignore_ascii_case("text"))
    {
        let prev_env = state.engine.previous_observation(&id).await;
        let text = sight_core::format_observation_text(&envelope, prev_env.as_ref());
        let mut headers = no_store_headers();
        headers.insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("text/plain; charset=utf-8"),
        );
        return Ok((StatusCode::OK, headers, text).into_response());
    }
    let resp = ObserveApiResponse::from_envelope(envelope);
    Ok((StatusCode::OK, no_store_headers(), Json(resp)).into_response())
}

#[derive(Debug, Deserialize)]
struct WatchQuery {
    after_sequence: Option<u64>,
    epoch: Option<u64>,
    #[serde(default = "default_max_watch_events")]
    max_events: usize,
}

fn default_max_watch_events() -> usize {
    64
}

async fn watch_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<WatchQuery>,
) -> Result<Response, ApiError> {
    if query.after_sequence.is_some() {
        let batch = state
            .engine
            .replay_watch(&id, query.after_sequence, query.epoch, query.max_events)
            .await?;
        return Ok((StatusCode::OK, no_store_headers(), Json(batch)).into_response());
    }

    let (initial, rx) = state.engine.subscribe_watch(&id).await?;
    let mut initial_events: Vec<Result<Event, Infallible>> = Vec::new();
    if let Ok(json) = serde_json::to_string(&initial) {
        initial_events.push(Ok(Event::default().event("replay").data(json)));
    }

    // A slow client can fall behind the broadcast buffer. Tell it how many events it missed
    // so it can resync through `?after_sequence=` instead of silently drifting.
    let live_stream = BroadcastStream::new(rx).filter_map(|msg| match msg {
        Ok(diff_event) => serde_json::to_string(&diff_event)
            .ok()
            .map(|json| Ok(Event::default().event("diff").data(json))),
        Err(tokio_stream::wrappers::errors::BroadcastStreamRecvError::Lagged(missed)) => Some(Ok(
            Event::default()
                .event("lagged")
                .data(format!("{{\"missed\":{missed}}}")),
        )),
    });

    let stream = tokio_stream::iter(initial_events).chain(live_stream);
    let sse = Sse::new(stream).keep_alive(KeepAlive::default());
    Ok((no_store_headers(), sse).into_response())
}

fn no_store_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    headers
}
