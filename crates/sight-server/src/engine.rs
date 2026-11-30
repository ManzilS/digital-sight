use std::collections::HashMap;
use std::fmt;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sight_capture::{
    encode_frame_jpeg, list_available_sources, open_source, CaptureConfig, CaptureError,
    FrameSource, SourceDescriptor, SourceKind,
};
use sight_core::{
    fuzzy_match_score, BoundingBox, ClassicalProposer, CoordinateSpace, CoreError, Cursor,
    DecisionContext, DecisionFeatures, DecisionRouter, DiffEvent, ElementRole, FrameHealth,
    Homography3x3, MemoryEntry, ObservationEnvelope, QueryRequest, QueryResult, QueryStatus,
    RawFrame, ReadResult, ReplayBatch, RouteAction, SessionStore, TierLevel, TileDiffGate,
    UiElement, VisualMemory,
};
use sight_tier1::{Tier1Config, Tier1Engine, Tier1Error, Tier1Status};
use sight_tier2::{Tier2Client, Tier2Config, Tier2Error};
use tokio::sync::{broadcast, Mutex, RwLock};
use uuid::Uuid;

const MAX_SESSIONS: usize = 16;
const MAX_SCENE_ELEMENTS: usize = 350;
const JOURNAL_CAPACITY: usize = 1024;
const WATCH_BROADCAST_CAPACITY: usize = 256;

#[derive(Debug)]
pub enum EngineError {
    NotFound(String),
    BadRequest(String),
    CapacityExceeded(String),
    Capture(CaptureError),
    Core(CoreError),
    Tier1(Tier1Error),
    Tier2(Tier2Error),
    Internal(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(msg) => write!(f, "not found: {msg}"),
            Self::BadRequest(msg) => write!(f, "bad request: {msg}"),
            Self::CapacityExceeded(msg) => write!(f, "capacity exceeded: {msg}"),
            Self::Capture(err) => write!(f, "capture error: {err}"),
            Self::Core(err) => write!(f, "core error: {err}"),
            Self::Tier1(err) => write!(f, "tier1 error: {err}"),
            Self::Tier2(err) => write!(f, "tier2 error: {err}"),
            Self::Internal(msg) => write!(f, "internal error: {msg}"),
        }
    }
}

impl std::error::Error for EngineError {}

impl From<CaptureError> for EngineError {
    fn from(value: CaptureError) -> Self {
        Self::Capture(value)
    }
}

impl From<CoreError> for EngineError {
    fn from(value: CoreError) -> Self {
        Self::Core(value)
    }
}

impl From<Tier1Error> for EngineError {
    fn from(value: Tier1Error) -> Self {
        Self::Tier1(value)
    }
}

impl From<Tier2Error> for EngineError {
    fn from(value: Tier2Error) -> Self {
        Self::Tier2(value)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tier2Status {
    pub configured: bool,
    pub endpoint: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub visual_only: bool,
    pub version: String,
    pub uptime_secs: u64,
    pub active_sessions: usize,
    pub tier1: Tier1Status,
    pub tier2: Tier2Status,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub source: SourceDescriptor,
    pub created_at_ms: u64,
    pub calibrated: bool,
    pub calibration_space: Option<CoordinateSpace>,
    pub transform_version: u64,
    pub memory_entries: usize,
    pub memory_hits: u64,
    pub total_queries: u64,
    pub epoch: u64,
    pub sequence: u64,
    pub last_tier_used: Option<TierLevel>,
    pub last_latency_us: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameUploadResponse {
    pub session_id: String,
    pub width: u32,
    pub height: u32,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibrateRequest {
    pub corners: [(f32, f32); 4],
    pub target_width: f32,
    pub target_height: f32,
    #[serde(default = "default_calibration_space")]
    pub space: CoordinateSpace,
}

fn default_calibration_space() -> CoordinateSpace {
    CoordinateSpace::CalibratedPlaneMm
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibrateResponse {
    pub session_id: String,
    pub space: CoordinateSpace,
    pub target_width: f32,
    pub target_height: f32,
    pub reprojection_error: f32,
    pub transform_version: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryApiRequest {
    pub target: String,
    #[serde(default)]
    pub role_hint: Option<ElementRole>,
    #[serde(default = "default_min_confidence")]
    pub min_confidence: f32,
    #[serde(default = "default_max_tier")]
    pub max_tier: u8,
}

fn default_min_confidence() -> f32 {
    0.70
}

fn default_max_tier() -> u8 {
    2
}

impl QueryApiRequest {
    pub fn into_core(self) -> Result<QueryRequest, CoreError> {
        QueryRequest::new(self.target, self.role_hint, self.min_confidence, self.max_tier)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryApiResponse {
    #[serde(flatten)]
    pub result: QueryResult,
    pub memory_entries: usize,
    pub memory_hits: u64,
    pub calibrated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeachIconRequest {
    pub session_id: String,
    pub label: String,
    pub bounds: BoundingBox,
    #[serde(default = "default_teach_role")]
    pub role: ElementRole,
}

fn default_teach_role() -> ElementRole {
    ElementRole::Icon
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeachIconResponse {
    pub label: String,
    pub role: ElementRole,
    pub persisted: bool,
    pub persistent_entries: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistentIconItem {
    pub label: String,
    pub role: ElementRole,
    pub hits: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteIconResponse {
    pub label: String,
    pub removed: bool,
    pub persistent_entries: usize,
}

struct SessionState {
    created_at_ms: u64,
    last_frame: Option<RawFrame>,
    last_tier1_observed_frame_hash: u64,
    tile_gate: TileDiffGate,
    proposer: ClassicalProposer,
    memory: VisualMemory,
    router: DecisionRouter,
    homography: Option<Homography3x3>,
    transform_version: u64,
    store: SessionStore,
    memory_hits: u64,
    total_queries: u64,
    last_tier_used: Option<TierLevel>,
    last_latency_us: Option<u64>,
}

struct ObservationSession {
    id: String,
    source: Arc<dyn FrameSource>,
    state: Mutex<SessionState>,
    events_tx: broadcast::Sender<DiffEvent>,
}

pub struct SightEngine {
    tier1: Arc<Tier1Engine>,
    tier2: Option<Arc<Tier2Client>>,
    sessions: RwLock<HashMap<String, Arc<ObservationSession>>>,
    persistent_icons: Mutex<VisualMemory>,
    persistent_memory_path: Option<PathBuf>,
    started_at: Instant,
}

impl SightEngine {
    pub fn new(
        tier1_config: Tier1Config,
        tier2_config: Option<Tier2Config>,
    ) -> Result<Self, EngineError> {
        Self::new_with_persistence(tier1_config, tier2_config, None)
    }

    pub fn new_with_persistence(
        tier1_config: Tier1Config,
        tier2_config: Option<Tier2Config>,
        persistent_memory_path: Option<PathBuf>,
    ) -> Result<Self, EngineError> {
        let tier1 = Arc::new(Tier1Engine::new(tier1_config)?);
        let tier2 = match tier2_config {
            Some(cfg) => Some(Arc::new(Tier2Client::new(cfg)?)),
            None => None,
        };
        let mut persistent_icons = VisualMemory::default();
        if let Some(ref path) = persistent_memory_path {
            if let Some(entries) = load_persistent_memory(path) {
                persistent_icons.import_entries(entries);
            }
        }
        Ok(Self {
            tier1,
            tier2,
            sessions: RwLock::new(HashMap::new()),
            persistent_icons: Mutex::new(persistent_icons),
            persistent_memory_path,
            started_at: Instant::now(),
        })
    }

    pub fn from_env() -> Result<Self, EngineError> {
        let models_dir = resolve_models_dir();
        let persistent_memory_path = Some(models_dir.join("icon_memory.json"));
        let tier1_config = Tier1Config {
            models_dir,
            ..Tier1Config::default()
        };
        let tier2_config = Tier2Config::from_env().or_else(probe_local_ollama_vision);
        Self::new_with_persistence(tier1_config, tier2_config, persistent_memory_path)
    }

    pub async fn health(&self) -> HealthResponse {
        let active_sessions = self.sessions.read().await.len();
        let tier2 = match &self.tier2 {
            Some(client) => {
                let cfg = client.config();
                Tier2Status {
                    configured: true,
                    endpoint: Some(cfg.endpoint.clone()),
                    model: Some(cfg.model.clone()),
                }
            }
            None => Tier2Status {
                configured: false,
                endpoint: None,
                model: None,
            },
        };
        HealthResponse {
            status: String::from("ready"),
            visual_only: true,
            version: String::from(env!("CARGO_PKG_VERSION")),
            uptime_secs: self.started_at.elapsed().as_secs(),
            active_sessions,
            tier1: self.tier1.status(),
            tier2,
        }
    }

    pub async fn list_sources(&self) -> Vec<SourceDescriptor> {
        tokio::task::spawn_blocking(list_available_sources)
            .await
            .unwrap_or_default()
    }

    pub async fn create_session(
        &self,
        config: CaptureConfig,
    ) -> Result<SessionSummary, EngineError> {
        {
            let guard = self.sessions.read().await;
            if guard.len() >= MAX_SESSIONS {
                return Err(EngineError::CapacityExceeded(format!(
                    "maximum concurrent sessions ({MAX_SESSIONS}) reached"
                )));
            }
        }

        let source = tokio::task::spawn_blocking(move || open_source(config))
            .await
            .map_err(|err| EngineError::Internal(format!("source open task failed: {err}")))??;
        let source: Arc<dyn FrameSource> = Arc::from(source);

        let id = Uuid::new_v4().to_string();
        let store = SessionStore::new(&id, 1, JOURNAL_CAPACITY)?;
        let (events_tx, _) = broadcast::channel(WATCH_BROADCAST_CAPACITY);
        let created_at_ms = now_epoch_ms();

        let mut proposer = ClassicalProposer::new();
        proposer.max_proposals = 192;

        let session = Arc::new(ObservationSession {
            id: id.clone(),
            source,
            state: Mutex::new(SessionState {
                created_at_ms,
                last_frame: None,
                last_tier1_observed_frame_hash: 0,
                tile_gate: TileDiffGate::default(),
                proposer,
                memory: VisualMemory::default(),
                router: DecisionRouter::new(),
                homography: None,
                transform_version: 0,
                store,
                memory_hits: 0,
                total_queries: 0,
                last_tier_used: None,
                last_latency_us: None,
            }),
            events_tx,
        });

        let summary = build_summary(&session).await;
        let mut guard = self.sessions.write().await;
        if guard.len() >= MAX_SESSIONS {
            return Err(EngineError::CapacityExceeded(format!(
                "maximum concurrent sessions ({MAX_SESSIONS}) reached"
            )));
        }
        guard.insert(id, session);
        Ok(summary)
    }

    pub async fn list_sessions(&self) -> Vec<SessionSummary> {
        let sessions: Vec<Arc<ObservationSession>> =
            self.sessions.read().await.values().cloned().collect();
        let mut out = Vec::with_capacity(sessions.len());
        for session in sessions {
            out.push(build_summary(&session).await);
        }
        out.sort_by_key(|s| s.created_at_ms);
        out
    }

    pub async fn delete_session(&self, id: &str) -> Result<(), EngineError> {
        let removed = self.sessions.write().await.remove(id);
        if removed.is_none() {
            return Err(EngineError::NotFound(format!("session '{id}' not found")));
        }
        Ok(())
    }

    pub async fn reset_session_visual_state(&self, id: &str) -> Result<(), EngineError> {
        let session = self.get_session(id).await?;
        let mut state = session.state.lock().await;
        reset_state_visual_memory(&mut state)?;
        Ok(())
    }

    pub async fn push_frame_bytes(
        &self,
        id: &str,
        bytes: Vec<u8>,
    ) -> Result<FrameUploadResponse, EngineError> {
        self.push_frame_bytes_with_reset(id, bytes, false).await
    }

    pub async fn push_frame_bytes_with_reset(
        &self,
        id: &str,
        bytes: Vec<u8>,
        reset_memory: bool,
    ) -> Result<FrameUploadResponse, EngineError> {
        if bytes.is_empty() {
            return Err(EngineError::BadRequest(String::from(
                "frame payload cannot be empty",
            )));
        }
        let session = self.get_session(id).await?;
        let source = Arc::clone(&session.source);
        let timestamp_ms = now_epoch_ms();
        let frame = tokio::task::spawn_blocking(move || {
            source.push_encoded_frame(&bytes, timestamp_ms)
        })
        .await
        .map_err(|err| EngineError::Internal(format!("frame decode task failed: {err}")))??;

        let resp = FrameUploadResponse {
            session_id: session.id.clone(),
            width: frame.width,
            height: frame.height,
            timestamp_ms: frame.timestamp_ms,
        };
        let mut state = session.state.lock().await;
        let dims_changed = state
            .last_frame
            .as_ref()
            .is_some_and(|prev| prev.width != frame.width || prev.height != frame.height);
        if reset_memory || dims_changed {
            reset_state_visual_memory(&mut state)?;
        }
        state.last_frame = Some(frame);
        Ok(resp)
    }

    pub async fn teach_icon(
        &self,
        req: TeachIconRequest,
    ) -> Result<TeachIconResponse, EngineError> {
        let label = req.label.trim();
        if label.is_empty() || label.len() > 128 {
            return Err(EngineError::BadRequest(String::from(
                "label must be non-empty and at most 128 characters",
            )));
        }
        if !req.bounds.is_valid() {
            return Err(EngineError::BadRequest(String::from(
                "bounds must be finite and have positive dimensions",
            )));
        }

        let session = self.get_session(&req.session_id).await?;
        let frame = capture_session_frame(&session).await?;
        let clamped = req
            .bounds
            .clamp_to_frame(frame.width, frame.height)
            .ok_or_else(|| {
                EngineError::BadRequest(String::from("bounds lie outside the current frame"))
            })?;

        {
            let mut state = session.state.lock().await;
            let _ = state.memory.remember(
                label,
                frame.as_view(),
                clamped,
                req.role,
                Some(String::from(label)),
            );
        }

        let (persisted, persistent_entries) = self
            .remember_persistent_icon(label, &frame, clamped, req.role)
            .await;

        Ok(TeachIconResponse {
            label: String::from(label),
            role: req.role,
            persisted,
            persistent_entries,
        })
    }

    async fn remember_persistent_icon(
        &self,
        label: &str,
        frame: &RawFrame,
        bounds: BoundingBox,
        role: ElementRole,
    ) -> (bool, usize) {
        let (entries, count) = {
            let mut persistent = self.persistent_icons.lock().await;
            let ok = persistent.remember(
                label,
                frame.as_view(),
                bounds,
                role,
                Some(String::from(label)),
            );
            let count = persistent.len();
            let snapshot = if ok && self.persistent_memory_path.is_some() {
                Some(persistent.export_entries())
            } else {
                None
            };
            (snapshot, count)
        };

        let persisted = if let (Some(path), Some(entries)) =
            (self.persistent_memory_path.clone(), entries)
        {
            tokio::task::spawn_blocking(move || save_persistent_memory(&path, &entries))
                .await
                .unwrap_or(false)
        } else {
            false
        };

        (persisted, count)
    }

    pub async fn list_persistent_icons(&self) -> Vec<PersistentIconItem> {
        let persistent = self.persistent_icons.lock().await;
        let mut items: Vec<PersistentIconItem> = persistent
            .export_entries()
            .into_iter()
            .map(|entry| PersistentIconItem {
                label: entry.label.unwrap_or(entry.key),
                role: entry.role,
                hits: entry.hits,
            })
            .collect();
        items.sort_by_key(|item| item.label.to_ascii_lowercase());
        items
    }

    pub async fn delete_persistent_icon(
        &self,
        label: &str,
    ) -> Result<DeleteIconResponse, EngineError> {
        let trimmed = label.trim();
        if trimmed.is_empty() {
            return Err(EngineError::BadRequest(String::from(
                "label cannot be empty",
            )));
        }

        let (removed, entries, count) = {
            let mut persistent = self.persistent_icons.lock().await;
            let removed = persistent.remove(trimmed);
            let count = persistent.len();
            let snapshot = if removed && self.persistent_memory_path.is_some() {
                Some(persistent.export_entries())
            } else {
                None
            };
            (removed, snapshot, count)
        };

        if !removed {
            return Err(EngineError::NotFound(format!(
                "persistent icon '{trimmed}' not found"
            )));
        }

        if let (Some(path), Some(entries)) = (self.persistent_memory_path.clone(), entries) {
            let _ = tokio::task::spawn_blocking(move || save_persistent_memory(&path, &entries))
                .await;
        }

        Ok(DeleteIconResponse {
            label: String::from(trimmed),
            removed: true,
            persistent_entries: count,
        })
    }

    pub async fn push_raw_frame(
        &self,
        id: &str,
        frame: RawFrame,
    ) -> Result<FrameUploadResponse, EngineError> {
        let session = self.get_session(id).await?;
        let resp = FrameUploadResponse {
            session_id: session.id.clone(),
            width: frame.width,
            height: frame.height,
            timestamp_ms: frame.timestamp_ms,
        };
        session.source.push_raw_frame(frame.clone())?;
        let mut state = session.state.lock().await;
        state.last_frame = Some(frame);
        Ok(resp)
    }

    pub async fn get_frame_jpeg(&self, id: &str, quality: u8) -> Result<Vec<u8>, EngineError> {
        let session = self.get_session(id).await?;
        let frame = capture_session_frame(&session).await?;
        let q = quality.clamp(10, 100);
        let jpeg = tokio::task::spawn_blocking(move || encode_frame_jpeg(&frame, q))
            .await
            .map_err(|err| EngineError::Internal(format!("jpeg encode task failed: {err}")))??;
        Ok(jpeg)
    }

    pub async fn calibrate_session(
        &self,
        id: &str,
        req: CalibrateRequest,
    ) -> Result<CalibrateResponse, EngineError> {
        let session = self.get_session(id).await?;
        let mut state = session.state.lock().await;
        let next_version = state.transform_version.saturating_add(1).max(1);
        let homography = Homography3x3::from_quad(
            req.corners,
            req.target_width,
            req.target_height,
            req.space,
            next_version,
        )?;
        let resp = CalibrateResponse {
            session_id: session.id.clone(),
            space: homography.space(),
            target_width: homography.target_width(),
            target_height: homography.target_height(),
            reprojection_error: homography.reprojection_error(),
            transform_version: homography.transform_version(),
        };
        state.transform_version = next_version;
        state.homography = Some(homography);
        Ok(resp)
    }

    pub async fn observe_session(
        &self,
        id: &str,
        if_sequence: Option<u64>,
        max_age_ms: u64,
    ) -> Result<ReadResult, EngineError> {
        let session = self.get_session(id).await?;
        let now = now_epoch_ms();

        // Support conditional read when caller passes if_sequence and cached observation is fresh.
        if let Some(seq) = if_sequence {
            let state = session.state.lock().await;
            let cached = state.store.read(Some(seq), now, max_age_ms);
            if cached.status == sight_core::ReadStatus::Unchanged {
                return Ok(cached);
            }
        }

        let frame = capture_session_frame(&session).await?;
        let frame_hash = hash_frame(&frame);
        let diff_report = {
            let mut state = session.state.lock().await;
            state.tile_gate.evaluate(frame.as_view())
        };

        // Pass empty ROI slice (`&[]`) so Tier 1 runs full-frame perception (including SAHI tiling
        // on 2560x1080+ ultrawide screens) without dropping icons outside top-16 Sobel boxes.
        let tier1 = Arc::clone(&self.tier1);
        let frame_for_t1 = frame.clone();
        let mut elements = tokio::task::spawn_blocking(move || {
            tier1.analyze_rois(&frame_for_t1, &[], None)
        })
        .await
        .map_err(|err| EngineError::Internal(format!("tier1 observe task failed: {err}")))??;

        let mut state = session.state.lock().await;
        state.last_tier1_observed_frame_hash = frame_hash;
        apply_calibration_and_sanitize(&mut elements, &frame, state.homography.as_ref());

        // Opportunistically seed VisualMemory for clearly labeled elements found during observe.
        for el in &elements {
            if el.confidence >= 0.75 {
                if let Some(label) = &el.label {
                    let _ = state.memory.remember(
                        label,
                        frame.as_view(),
                        el.bounds,
                        el.role,
                        Some(label.clone()),
                    );
                }
            }
        }

        let envelope = publish_and_broadcast(
            &mut state,
            &session.events_tx,
            frame.width,
            frame.height,
            diff_report.health,
            elements,
            diff_report.dirty_regions,
            frame.timestamp_ms,
        )?;
        let age_ms = now_epoch_ms().saturating_sub(envelope.revision.timestamp_ms);
        Ok(ReadResult {
            status: sight_core::ReadStatus::Changed,
            observation: Some(envelope),
            age_ms: Some(age_ms),
        })
    }

    pub async fn query_session(
        &self,
        id: &str,
        req: QueryRequest,
    ) -> Result<QueryApiResponse, EngineError> {
        req.validate()?;
        let session = self.get_session(id).await?;
        let started = Instant::now();
        let mut route_trace: Vec<String> = Vec::new();

        // 1. Capture latest frame from visual source (Screen / Window / Camera / Push).
        let frame = capture_session_frame(&session).await?;
        let frame_hash = hash_frame(&frame);
        let full_frame_box =
            BoundingBox::new(0.0, 0.0, frame.width as f32, frame.height as f32)?;

        // 2. Run Tier 0: TileDiffGate + Duplicate-Control Ambiguity Check + VisualMemory (32x32 NCC)
        //    + ClassicalProposer + DecisionRouter.
        let (
            diff_report,
            t0_candidates,
            t0_decision,
            t0_tier,
            t0_proposals,
            unchanged_t1_cached,
            cached_scene_elements,
            cached_ambiguous_response,
        ) = {
            let mut state = session.state.lock().await;
            state.total_queries = state.total_queries.saturating_add(1);

            let diff_report = state.tile_gate.evaluate(frame.as_view());
            route_trace.push(format!(
                "T0:tile_diff changed={:.1}% dirty={} health={:?}",
                diff_report.changed_tile_ratio * 100.0,
                diff_report.dirty_regions.len(),
                diff_report.health
            ));

            let unchanged_t1_cached = diff_report.changed_tile_ratio == 0.0
                && state.last_tier1_observed_frame_hash == frame_hash
                && state.store.latest().is_some();
            let cached_scene_elements: Vec<UiElement> = state
                .store
                .latest()
                .map(|env| env.elements.clone())
                .unwrap_or_default();

            // Check cached scene elements BEFORE letting T0Memory short-circuit to a single Found:
            // if >= 2 distinct elements match req.target within 0.08 of the top score, return Ambiguous!
            let cached_ranked = rank_elements_for_query(&cached_scene_elements, &req);
            let mut skip_t0_memory = false;
            let mut cached_ambiguous: Option<QueryApiResponse> = None;
            if cached_ranked.len() >= 2 {
                let top_score = cached_ranked[0].0;
                let close_floor = (top_score - 0.08).max((req.min_confidence * 0.85).min(0.60));
                let mut close_matches: Vec<UiElement> = cached_ranked
                    .iter()
                    .filter(|(s, _, _)| *s >= close_floor)
                    .map(|(s, el, _)| {
                        let mut c = el.clone();
                        c.confidence = s.clamp(0.0, 1.0);
                        c.provenance = TierLevel::T0Classical;
                        c
                    })
                    .collect();
                if close_matches.len() >= 2 && top_score >= req.min_confidence {
                    skip_t0_memory = true;
                    if diff_report.changed_tile_ratio == 0.0 {
                        apply_calibration_and_sanitize(
                            &mut close_matches,
                            &frame,
                            state.homography.as_ref(),
                        );
                        route_trace.push(format!(
                            "T0:scene_ambiguous matches={} top={:.3}",
                            close_matches.len(),
                            top_score
                        ));
                        let revision = state
                            .store
                            .latest()
                            .map(|env| env.revision.clone())
                            .ok_or_else(|| {
                                EngineError::Internal(String::from("missing cached revision"))
                            })?;
                        let latency_us = started.elapsed().as_micros() as u64;
                        state.last_tier_used = Some(TierLevel::T0Classical);
                        state.last_latency_us = Some(latency_us);
                        cached_ambiguous = Some(QueryApiResponse {
                            result: QueryResult {
                                status: QueryStatus::Ambiguous,
                                revision,
                                health: diff_report.health.clone(),
                                candidates: close_matches,
                                tier_used: TierLevel::T0Classical,
                                route_trace: route_trace.clone(),
                                latency_us,
                            },
                            memory_entries: state.memory.len(),
                            memory_hits: state.memory_hits,
                            calibrated: state.homography.is_some(),
                        });
                    }
                }
            }

            let proposals = state.proposer.propose(frame.as_view(), None);
            let mut mem_matches = if skip_t0_memory {
                Vec::new()
            } else {
                state
                    .memory
                    .locate_with_role(&req.target, frame.as_view(), 4, req.role_hint)
            };
            let mut from_persistent_memory = false;

            if !skip_t0_memory && mem_matches.is_empty() {
                let mut persistent = self.persistent_icons.lock().await;
                let persistent_hits: Vec<_> = persistent
                    .locate_with_role(&req.target, frame.as_view(), 4, req.role_hint)
                    .into_iter()
                    .filter(|m| m.ncc_score >= 0.90 && m.color_similarity >= 0.88)
                    .collect();
                if !persistent_hits.is_empty() {
                    from_persistent_memory = true;
                    mem_matches = persistent_hits;
                }
            }
            if let Some(hint) = req.role_hint {
                mem_matches.retain(|m| m.role == hint);
            }

            route_trace.push(format!(
                "T0:memory_lookup entries={} matches={} persistent={} proposals={}",
                state.memory.len(),
                mem_matches.len(),
                from_persistent_memory,
                proposals.len()
            ));

            // Build Tier 0 candidates (VisualMemory hits take precedence; else static cached elements).
            let mut candidates: Vec<UiElement> = Vec::new();
            let mut features = DecisionFeatures {
                changed_tile_ratio: diff_report.changed_tile_ratio,
                motion_blur_score: diff_report.motion_blur_score,
                occlusion_score: diff_report.occlusion_coverage,
                glare_dark_ratio: diff_report.glare_dark_ratio,
                ..DecisionFeatures::default()
            };
            let mut current_tier = TierLevel::T0Classical;
            let mut top1_top2_margin = 0.0_f32;
            let mut competing_above = 0usize;

            if !mem_matches.is_empty() {
                current_tier = TierLevel::T0Memory;
                let m0 = &mem_matches[0];
                top1_top2_margin = if mem_matches.len() >= 2 {
                    (m0.combined_score - mem_matches[1].combined_score).max(0.0)
                } else {
                    m0.combined_score
                };
                competing_above = mem_matches
                    .iter()
                    .filter(|m| m.combined_score >= (req.min_confidence * 0.85).min(0.65))
                    .count();

                let overlapping_edge = proposals
                    .iter()
                    .find(|p| p.bounds.iou(&m0.bounds) > 0.25)
                    .map(|p| p.edge_density)
                    .unwrap_or(if m0.ncc_score > 0.85 { 0.72 } else { 0.35 });
                let role_compat = match req.role_hint {
                    Some(hint) if hint == m0.role => 1.0,
                    Some(_) => 0.45,
                    None => 0.90,
                };
                let sp = m0.bounds.safe_interior_point(2.0);
                let hit_margin = sp
                    .map(|p| (p.edge_margin_px / 12.0).clamp(0.0, 1.0))
                    .unwrap_or(0.2);
                let crop_adequacy = (m0.bounds.width.min(m0.bounds.height) / 24.0).clamp(0.0, 1.0);

                features.memory_ncc_score = m0.ncc_score;
                features.classical_edge_density = overlapping_edge;
                features.aspect_ratio_compat = role_compat;
                features.color_similarity = m0.color_similarity;
                features.spatial_prior_proximity = (1.0 - m0.spatial_distance_norm).clamp(0.25, 1.0);
                features.hit_margin_score = hit_margin;
                features.top1_top2_margin = top1_top2_margin;
                features.competing_candidates_norm =
                    ((competing_above.saturating_sub(1)) as f32 / 4.0).clamp(0.0, 1.0);
                features.crop_resolution_adequacy = crop_adequacy;

                let slug: String = req
                    .target
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .map(|c| c.to_ascii_lowercase())
                    .collect();
                let base_id = if slug.is_empty() {
                    String::from("target")
                } else {
                    slug
                };
                for (idx, m) in mem_matches
                    .iter()
                    .filter(|m| m.combined_score >= 0.78)
                    .enumerate()
                {
                    let safe_point = m.bounds.safe_interior_point(2.0);
                    let id = if idx == 0 {
                        format!("mem-{base_id}")
                    } else {
                        format!("mem-{base_id}-{idx}")
                    };
                    candidates.push(UiElement {
                        id,
                        role: m.role,
                        label: m.label.clone().or_else(|| Some(req.target.clone())),
                        bounds: m.bounds,
                        safe_point,
                        calibrated: None,
                        confidence: m.combined_score.clamp(0.0, 1.0),
                        provenance: TierLevel::T0Memory,
                        state: None,
                    });
                }
                route_trace.push(format!(
                    "T0:memory_top ncc={:.3} color={:.3} combined={:.3} margin={:.3}",
                    m0.ncc_score, m0.color_similarity, m0.combined_score, top1_top2_margin
                ));
            } else if diff_report.dirty_regions.is_empty() {
                // Static frame: check cached elements from latest observation before escalating.
                if let Some(latest) = state.store.latest() {
                    let mut raw_scored: Vec<(f32, UiElement, f32)> = latest
                        .elements
                        .iter()
                        .filter_map(|el| {
                            if let Some(hint) = req.role_hint {
                                if el.role != hint {
                                    return None;
                                }
                            }
                            let label = el.label.as_deref()?;
                            let s = fuzzy_match_score(&req.target, label);
                            if s >= 0.72 {
                                let role_bonus = match req.role_hint {
                                    Some(hint) if hint == el.role => 0.06,
                                    Some(_) => -0.18,
                                    None => 0.0,
                                };
                                let conf = (0.82 * s + 0.18 * el.confidence + role_bonus)
                                    .clamp(0.0, 1.0);
                                let mut cloned = el.clone();
                                cloned.confidence = conf;
                                cloned.provenance = TierLevel::T0Classical;
                                Some((conf, cloned, s))
                            } else {
                                None
                            }
                        })
                        .collect();
                    raw_scored.sort_by(|a, b| {
                        let a_key = a.0
                            + if !matches!(a.1.role, ElementRole::TextLabel | ElementRole::Unknown)
                            {
                                0.025
                            } else {
                                0.0
                            };
                        let b_key = b.0
                            + if !matches!(b.1.role, ElementRole::TextLabel | ElementRole::Unknown)
                            {
                                0.025
                            } else {
                                0.0
                            };
                        b_key
                            .total_cmp(&a_key)
                            .then_with(|| b.0.total_cmp(&a.0))
                            .then_with(|| a.1.id.cmp(&b.1.id))
                    });

                    let mut scored: Vec<(f32, UiElement, f32)> =
                        Vec::with_capacity(raw_scored.len());
                    for cand in raw_scored {
                        if !scored
                            .iter()
                            .any(|(_, kept, _)| is_same_visual_element(&kept.bounds, &cand.1.bounds))
                        {
                            scored.push(cand);
                        }
                    }

                    if !scored.is_empty() {
                        let (s0, ref best_el, ocr_s0) = scored[0];
                        top1_top2_margin = if scored.len() >= 2 {
                            (s0 - scored[1].0).max(0.0)
                        } else {
                            s0
                        };
                        competing_above = scored
                            .iter()
                            .filter(|(s, _, _)| *s >= (req.min_confidence * 0.85).min(0.65))
                            .count();

                        let overlapping_edge = proposals
                            .iter()
                            .find(|p| p.bounds.iou(&best_el.bounds) > 0.25)
                            .map(|p| p.edge_density)
                            .unwrap_or(0.70);
                        let role_compat = match req.role_hint {
                            Some(hint) if hint == best_el.role => 1.0,
                            Some(_) => 0.45,
                            None => 0.92,
                        };
                        let sp = best_el
                            .safe_point
                            .or_else(|| best_el.bounds.safe_interior_point(2.0));
                        let hit_margin = sp
                            .map(|p| (p.edge_margin_px / 12.0).clamp(0.0, 1.0))
                            .unwrap_or(0.5);
                        let crop_adequacy =
                            (best_el.bounds.width.min(best_el.bounds.height) / 24.0)
                                .clamp(0.35, 1.0);

                        features.classical_edge_density = overlapping_edge;
                        features.aspect_ratio_compat = role_compat;
                        features.color_similarity = s0;
                        features.spatial_prior_proximity = 0.90;
                        features.tier1_detector_score = best_el.confidence;
                        features.tier1_ocr_match_score = ocr_s0;
                        features.label_association_score = s0;
                        features.hit_margin_score = hit_margin;
                        features.top1_top2_margin = top1_top2_margin;
                        features.competing_candidates_norm =
                            ((competing_above.saturating_sub(1)) as f32 / 4.0).clamp(0.0, 1.0);
                        features.crop_resolution_adequacy = crop_adequacy;

                        candidates = scored.into_iter().take(4).map(|(_, el, _)| el).collect();
                        route_trace.push(format!(
                            "T0:static_cache_hit candidates={} top={:.3} margin={:.3}",
                            candidates.len(),
                            s0,
                            top1_top2_margin
                        ));
                    }
                }
            }

            let candidate_rois = if !candidates.is_empty() {
                candidates.iter().map(|c| c.bounds).collect()
            } else {
                build_tier1_rois(&frame, &proposals, &diff_report.dirty_regions, true)
            };

            let ctx = DecisionContext {
                health: diff_report.health.clone(),
                target_bounds: candidates.first().map(|c| c.bounds),
                candidate_rois,
                current_tier,
                min_confidence: req.min_confidence,
                max_tier: req.max_tier,
                top1_top2_margin,
                competing_above_threshold: competing_above,
            };

            let decision = state.router.evaluate(&features, &ctx);
            route_trace.push(format!(
                "T0:router conf={:.3} action={:?} reason=\"{}\"",
                decision.confidence, decision.action, decision.reason
            ));

            (
                diff_report,
                candidates,
                decision,
                current_tier,
                proposals,
                unchanged_t1_cached,
                cached_scene_elements,
                cached_ambiguous,
            )
        };

        if let Some(ambiguous_resp) = cached_ambiguous_response {
            return Ok(ambiguous_resp);
        }

        // 3. Handle DeferFrameUnstable immediately.
        if matches!(t0_decision.action, RouteAction::DeferFrameUnstable) {
            let mut state = session.state.lock().await;
            let envelope = publish_and_broadcast(
                &mut state,
                &session.events_tx,
                frame.width,
                frame.height,
                diff_report.health.clone(),
                Vec::new(),
                diff_report.dirty_regions,
                frame.timestamp_ms,
            )?;
            let latency_us = started.elapsed().as_micros() as u64;
            state.last_tier_used = Some(t0_tier);
            state.last_latency_us = Some(latency_us);
            return Ok(QueryApiResponse {
                result: QueryResult {
                    status: QueryStatus::FrameUnstable,
                    revision: envelope.revision,
                    health: diff_report.health,
                    candidates: Vec::new(),
                    tier_used: t0_tier,
                    route_trace,
                    latency_us,
                },
                memory_entries: state.memory.len(),
                memory_hits: state.memory_hits,
                calibrated: state.homography.is_some(),
            });
        }

        // 4. Handle Tier 0 ReturnImmediate (or max_tier == 0).
        if matches!(t0_decision.action, RouteAction::ReturnImmediate) || req.max_tier == 0 {
            let mut candidates = t0_candidates;
            if t0_tier == TierLevel::T0Memory {
                candidates.retain(|c| c.confidence >= 0.78);
            }
            let mut state = session.state.lock().await;
            apply_calibration_and_sanitize(&mut candidates, &frame, state.homography.as_ref());

            let status = classify_query_status(&candidates, req.min_confidence);
            if status == QueryStatus::NotObserved {
                candidates.clear();
            }
            if status == QueryStatus::Found {
                if t0_tier == TierLevel::T0Memory {
                    state.memory_hits = state.memory_hits.saturating_add(1);
                } else if let Some(best) = candidates.first() {
                    let unambiguous = candidates.len() == 1
                        || (best.confidence - candidates[1].confidence) >= 0.12;
                    if unambiguous && best.confidence >= 0.65 {
                        let remembered = state.memory.remember(
                            &req.target,
                            frame.as_view(),
                            best.bounds,
                            best.role,
                            best.label.clone().or_else(|| Some(req.target.clone())),
                        );
                        if remembered {
                            route_trace.push(format!(
                                "T0:memory_store target=\"{}\" entries={}",
                                req.target,
                                state.memory.len()
                            ));
                        }
                    }
                }
            }

            let mut published_elements: Vec<UiElement> = if let Some(latest) = state.store.latest()
            {
                latest
                    .elements
                    .iter()
                    .filter(|prior| {
                        !candidates.iter().any(|cand| {
                            overlaps_for_memory_merge(&prior.bounds, &cand.bounds)
                                || prior.id == cand.id
                                || (!diff_report.dirty_regions.is_empty()
                                    && labels_match_case_insensitive(
                                        prior.label.as_deref(),
                                        cand.label.as_deref(),
                                    )
                                    && diff_report
                                        .dirty_regions
                                        .iter()
                                        .any(|d| d.intersection(&prior.bounds).is_some()))
                        })
                    })
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            };
            published_elements.extend(candidates.iter().cloned());
            apply_calibration_and_sanitize(
                &mut published_elements,
                &frame,
                state.homography.as_ref(),
            );

            let envelope = publish_and_broadcast(
                &mut state,
                &session.events_tx,
                frame.width,
                frame.height,
                diff_report.health.clone(),
                published_elements,
                diff_report.dirty_regions,
                frame.timestamp_ms,
            )?;
            let latency_us = started.elapsed().as_micros() as u64;
            state.last_tier_used = Some(t0_tier);
            state.last_latency_us = Some(latency_us);

            return Ok(QueryApiResponse {
                result: QueryResult {
                    status,
                    revision: envelope.revision,
                    health: diff_report.health,
                    candidates,
                    tier_used: t0_tier,
                    route_trace,
                    latency_us,
                },
                memory_entries: state.memory.len(),
                memory_hits: state.memory_hits,
                calibrated: state.homography.is_some(),
            });
        }

        // 5. Escalate to Tier 1 (ONNX OmniParser + PP-OCRv4 SAHI / Structural + Glyph Analyzer).
        // If the frame is unchanged and Tier 1 already observed this exact frame hash, reuse cached
        // Tier 1 elements directly (< 2 ms) instead of re-running ONNX.
        let (tier1_rois, all_t1_elements, ran_full_t1) = if unchanged_t1_cached {
            route_trace.push(String::from("T1:unchanged_frame_cache_hit"));
            (Vec::new(), cached_scene_elements, false)
        } else {
            let mut rois: Vec<BoundingBox> = match &t0_decision.action {
                RouteAction::EscalateTier1Roi(rois)
                    if !t0_candidates.is_empty() && !rois.is_empty() =>
                {
                    build_tier1_rois(&frame, &t0_proposals, rois, false)
                }
                _ => Vec::new(),
            };

            let tier1 = Arc::clone(&self.tier1);
            let frame_for_t1 = frame.clone();
            let rois_for_t1 = rois.clone();
            let req_for_t1 = req.clone();
            let mut detected = tokio::task::spawn_blocking(move || {
                tier1.analyze_rois(&frame_for_t1, &rois_for_t1, Some(&req_for_t1))
            })
            .await
            .map_err(|err| EngineError::Internal(format!("tier1 query task failed: {err}")))??;

            // If targeted sub-ROIs missed the requested target, retry once across the full frame.
            if !rois.is_empty() && rank_elements_for_query(&detected, &req).is_empty() {
                route_trace.push(String::from("T1:sub_roi_miss_retrying_full_frame"));
                rois.clear();
                let tier1_retry = Arc::clone(&self.tier1);
                let frame_retry = frame.clone();
                let req_retry = req.clone();
                detected = tokio::task::spawn_blocking(move || {
                    tier1_retry.analyze_rois(&frame_retry, &[], Some(&req_retry))
                })
                .await
                .map_err(|err| {
                    EngineError::Internal(format!("tier1 full-frame retry failed: {err}"))
                })??;
            }

            let full_ran = rois.is_empty();
            (rois, detected, full_ran)
        };

        let (ranked_t1, t1_decision, t1_top_ocr) = {
            let state = session.state.lock().await;
            let ranked = rank_elements_for_query(&all_t1_elements, &req);

            let mut features = DecisionFeatures {
                changed_tile_ratio: diff_report.changed_tile_ratio,
                motion_blur_score: diff_report.motion_blur_score,
                occlusion_score: diff_report.occlusion_coverage,
                glare_dark_ratio: diff_report.glare_dark_ratio,
                ..DecisionFeatures::default()
            };

            let (top1_top2_margin, competing_above, top_ocr) = if let Some((best_score, best_el, ocr_s)) =
                ranked.first()
            {
                let margin = if ranked.len() >= 2 {
                    (*best_score - ranked[1].0).max(0.0)
                } else {
                    *best_score
                };
                let competing = ranked
                    .iter()
                    .filter(|(s, _, _)| *s >= (req.min_confidence * 0.85).min(0.60))
                    .count();
                let sp = best_el.safe_point.or_else(|| best_el.bounds.safe_interior_point(2.0));
                let hit_margin = sp
                    .map(|p| (p.edge_margin_px / 12.0).clamp(0.0, 1.0))
                    .unwrap_or(0.2);
                let crop_adequacy =
                    (best_el.bounds.width.min(best_el.bounds.height) / 24.0).clamp(0.0, 1.0);

                features.tier1_detector_score = best_el.confidence;
                features.tier1_ocr_match_score = *ocr_s;
                features.label_association_score = *best_score;
                features.hit_margin_score = hit_margin;
                features.top1_top2_margin = margin;
                features.competing_candidates_norm =
                    ((competing.saturating_sub(1)) as f32 / 4.0).clamp(0.0, 1.0);
                features.crop_resolution_adequacy = crop_adequacy;

                (margin, competing, *ocr_s)
            } else {
                (0.0, 0, 0.0)
            };

            let candidate_rois: Vec<BoundingBox> = if !ranked.is_empty() {
                ranked.iter().take(6).map(|(_, el, _)| el.bounds).collect()
            } else {
                tier1_rois.iter().take(6).copied().collect()
            };

            let ctx = DecisionContext {
                health: diff_report.health.clone(),
                target_bounds: ranked.first().map(|(_, el, _)| el.bounds),
                candidate_rois,
                current_tier: TierLevel::T1Onnx,
                min_confidence: req.min_confidence,
                max_tier: req.max_tier,
                top1_top2_margin,
                competing_above_threshold: competing_above,
            };

            let decision = state.router.evaluate(&features, &ctx);
            (ranked, decision, top_ocr)
        };

        route_trace.push(format!(
            "T1:analyze rois={} detected={} matched={} top_ocr={:.3} router_conf={:.3} action={:?}",
            tier1_rois.len(),
            all_t1_elements.len(),
            ranked_t1.len(),
            t1_top_ocr,
            t1_decision.confidence,
            t1_decision.action
        ));

        let mut t1_candidates: Vec<UiElement> = ranked_t1
            .into_iter()
            .take(8)
            .map(|(score, mut el, _)| {
                el.confidence = score.clamp(0.0, 1.0);
                el.provenance = TierLevel::T1Onnx;
                el
            })
            .collect();

        // 6. Optional Tier 2 VLM escalation when Tier 1 is uncertain/ambiguous and max_tier >= 2.
        if let RouteAction::EscalateTier2Vlm(vlm_rois) = &t1_decision.action {
            if req.max_tier >= 2 {
                if let Some(tier2_client) = &self.tier2 {
                    let rois_for_vlm = if vlm_rois.is_empty() {
                        vec![full_frame_box]
                    } else {
                        vlm_rois.clone()
                    };
                    route_trace.push(format!(
                        "T2:escalate rois={} model={}",
                        rois_for_vlm.len(),
                        tier2_client.config().model
                    ));
                    match tier2_client
                        .ground_candidates(&frame, &rois_for_vlm, &req)
                        .await
                    {
                        Ok(mut vlm_candidates) if !vlm_candidates.is_empty() => {
                            let mut state = session.state.lock().await;
                            if ran_full_t1 {
                                state.last_tier1_observed_frame_hash = frame_hash;
                            }
                            if let Some(hint) = req.role_hint {
                                vlm_candidates.retain(|c| c.role == hint);
                            }
                            apply_calibration_and_sanitize(
                                &mut vlm_candidates,
                                &frame,
                                state.homography.as_ref(),
                            );
                            vlm_candidates.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
                            let status = classify_query_status(&vlm_candidates, req.min_confidence);
                            if status == QueryStatus::NotObserved {
                                vlm_candidates.clear();
                            }

                            let mut vlm_to_persist: Option<(String, BoundingBox, ElementRole)> =
                                None;
                            if let Some(best) = vlm_candidates.first() {
                                if best.confidence >= 0.55 {
                                    let learned_label = best
                                        .label
                                        .clone()
                                        .unwrap_or_else(|| req.target.clone());
                                    let remembered = state.memory.remember(
                                        &req.target,
                                        frame.as_view(),
                                        best.bounds,
                                        best.role,
                                        Some(learned_label.clone()),
                                    );
                                    if remembered {
                                        route_trace.push(format!(
                                            "T0:memory_store target=\"{}\" entries={}",
                                            req.target,
                                            state.memory.len()
                                        ));
                                    }
                                    vlm_to_persist =
                                        Some((learned_label, best.bounds, best.role));
                                }
                            }

                            let mut published_elements = merge_roi_elements_with_cached(
                                state.store.latest(),
                                all_t1_elements.clone(),
                                &tier1_rois,
                            );
                            for c in &vlm_candidates {
                                published_elements.retain(|prior| {
                                    prior.id != c.id && prior.bounds.iou(&c.bounds) < 0.35
                                });
                                published_elements.push(c.clone());
                            }
                            apply_calibration_and_sanitize(
                                &mut published_elements,
                                &frame,
                                state.homography.as_ref(),
                            );

                            let envelope = publish_and_broadcast(
                                &mut state,
                                &session.events_tx,
                                frame.width,
                                frame.height,
                                diff_report.health.clone(),
                                published_elements,
                                diff_report.dirty_regions,
                                frame.timestamp_ms,
                            )?;
                            let latency_us = started.elapsed().as_micros() as u64;
                            state.last_tier_used = Some(TierLevel::T2Vlm);
                            state.last_latency_us = Some(latency_us);
                            let memory_entries = state.memory.len();
                            let memory_hits = state.memory_hits;
                            let calibrated = state.homography.is_some();
                            drop(state);

                            if let Some((label, bounds, role)) = vlm_to_persist {
                                let (persisted, p_entries) = self
                                    .remember_persistent_icon(&label, &frame, bounds, role)
                                    .await;
                                if persisted {
                                    route_trace.push(format!(
                                        "T0:persistent_store label=\"{label}\" entries={p_entries}"
                                    ));
                                }
                            }

                            return Ok(QueryApiResponse {
                                result: QueryResult {
                                    status,
                                    revision: envelope.revision,
                                    health: diff_report.health,
                                    candidates: vlm_candidates,
                                    tier_used: TierLevel::T2Vlm,
                                    route_trace,
                                    latency_us,
                                },
                                memory_entries,
                                memory_hits,
                                calibrated,
                            });
                        }
                        Ok(_) => {
                            route_trace.push(String::from("T2:vlm_no_candidates"));
                        }
                        Err(err) => {
                            route_trace.push(format!("T2:vlm_error {err}"));
                        }
                    }
                } else {
                    route_trace.push(String::from("T2:unconfigured_returning_T1"));
                }
            }
        }

        // 7. Finalize Tier 1 result, cache winning visual patch into VisualMemory, commit & broadcast.
        let mut state = session.state.lock().await;
        if ran_full_t1 {
            state.last_tier1_observed_frame_hash = frame_hash;
        }
        apply_calibration_and_sanitize(&mut t1_candidates, &frame, state.homography.as_ref());

        let status = classify_query_status(&t1_candidates, req.min_confidence);
        if status == QueryStatus::NotObserved {
            t1_candidates.clear();
        }
        if status == QueryStatus::Found {
            if let Some(best) = t1_candidates.first() {
                let unambiguous = t1_candidates.len() == 1
                    || (best.confidence - t1_candidates[1].confidence) >= 0.10;
                if best.confidence >= (req.min_confidence * 0.75).min(0.50) && unambiguous {
                    let remembered = state.memory.remember(
                        &req.target,
                        frame.as_view(),
                        best.bounds,
                        best.role,
                        best.label.clone().or_else(|| Some(req.target.clone())),
                    );
                    if remembered {
                        route_trace.push(format!(
                            "T0:memory_store target=\"{}\" entries={}",
                            req.target,
                            state.memory.len()
                        ));
                    }
                }
            }
        }

        let mut published_elements = merge_roi_elements_with_cached(
            state.store.latest(),
            all_t1_elements,
            &tier1_rois,
        );
        apply_calibration_and_sanitize(&mut published_elements, &frame, state.homography.as_ref());
        let envelope = publish_and_broadcast(
            &mut state,
            &session.events_tx,
            frame.width,
            frame.height,
            diff_report.health.clone(),
            published_elements,
            diff_report.dirty_regions,
            frame.timestamp_ms,
        )?;
        let latency_us = started.elapsed().as_micros() as u64;
        state.last_tier_used = Some(TierLevel::T1Onnx);
        state.last_latency_us = Some(latency_us);

        Ok(QueryApiResponse {
            result: QueryResult {
                status,
                revision: envelope.revision,
                health: diff_report.health,
                candidates: t1_candidates,
                tier_used: TierLevel::T1Onnx,
                route_trace,
                latency_us,
            },
            memory_entries: state.memory.len(),
            memory_hits: state.memory_hits,
            calibrated: state.homography.is_some(),
        })
    }

    pub async fn replay_watch(
        &self,
        id: &str,
        after_sequence: Option<u64>,
        epoch: Option<u64>,
        max_events: usize,
    ) -> Result<ReplayBatch, EngineError> {
        let session = self.get_session(id).await?;
        let state = session.state.lock().await;
        let cursor = after_sequence.map(|seq| Cursor {
            epoch: epoch.unwrap_or_else(|| state.store.epoch()),
            sequence: seq,
        });
        Ok(state.store.replay(cursor, max_events.clamp(1, 256)))
    }

    pub async fn subscribe_watch(
        &self,
        id: &str,
    ) -> Result<(ReplayBatch, broadcast::Receiver<DiffEvent>), EngineError> {
        let session = self.get_session(id).await?;
        let rx = session.events_tx.subscribe();
        let state = session.state.lock().await;
        let initial = state.store.replay(None, 32);
        Ok((initial, rx))
    }

    async fn get_session(&self, id: &str) -> Result<Arc<ObservationSession>, EngineError> {
        self.sessions
            .read()
            .await
            .get(id)
            .cloned()
            .ok_or_else(|| EngineError::NotFound(format!("session '{id}' not found")))
    }
}

async fn capture_session_frame(session: &ObservationSession) -> Result<RawFrame, EngineError> {
    if session.source.kind() == SourceKind::Push {
        let state = session.state.lock().await;
        if let Some(frame) = &state.last_frame {
            return Ok(frame.clone());
        }
    }

    let source = Arc::clone(&session.source);
    let frame = tokio::task::spawn_blocking(move || source.capture_frame())
        .await
        .map_err(|err| EngineError::Internal(format!("capture task failed: {err}")))??;
    let mut state = session.state.lock().await;
    state.last_frame = Some(frame.clone());
    Ok(frame)
}

async fn build_summary(session: &ObservationSession) -> SessionSummary {
    let state = session.state.lock().await;
    SessionSummary {
        id: session.id.clone(),
        source: session.source.description(),
        created_at_ms: state.created_at_ms,
        calibrated: state.homography.is_some(),
        calibration_space: state.homography.as_ref().map(|h| h.space()),
        transform_version: state.transform_version,
        memory_entries: state.memory.len(),
        memory_hits: state.memory_hits,
        total_queries: state.total_queries,
        epoch: state.store.epoch(),
        sequence: state.store.sequence(),
        last_tier_used: state.last_tier_used,
        last_latency_us: state.last_latency_us,
    }
}

fn build_tier1_rois(
    frame: &RawFrame,
    proposals: &[sight_core::Proposal],
    extra_regions: &[BoundingBox],
    include_full_frame_fallback: bool,
) -> Vec<BoundingBox> {
    let mut rois: Vec<BoundingBox> = Vec::new();
    let pad = 16.0_f32;

    for region in extra_regions.iter().take(12) {
        if let Some(padded) = expand_and_clamp(region, pad, frame.width, frame.height) {
            if !rois
                .iter()
                .any(|existing| existing.iou(&padded) > 0.85 || is_mostly_contained(&padded, existing))
            {
                rois.push(padded);
            }
        }
    }

    for prop in proposals.iter().take(16) {
        if let Some(padded) = expand_and_clamp(&prop.bounds, pad, frame.width, frame.height) {
            if !rois
                .iter()
                .any(|existing| existing.iou(&padded) > 0.85 || is_mostly_contained(&padded, existing))
            {
                rois.push(padded);
            }
        }
    }

    if rois.is_empty() && include_full_frame_fallback {
        if let Ok(full) = BoundingBox::new(0.0, 0.0, frame.width as f32, frame.height as f32) {
            rois.push(full);
        }
    }

    rois
}

fn is_mostly_contained(inner: &BoundingBox, outer: &BoundingBox) -> bool {
    let Some(inter) = inner.intersection(outer) else {
        return false;
    };
    let inner_area = inner.area();
    inner_area > 0.0 && (inter.area() / inner_area) >= 0.90
}

fn is_same_visual_element(a: &BoundingBox, b: &BoundingBox) -> bool {
    if a.iou(b) > 0.45 {
        return true;
    }
    let Some(inter) = a.intersection(b) else {
        return false;
    };
    let min_area = a.area().min(b.area());
    min_area > 0.0 && (inter.area() / min_area) >= 0.70
}

fn overlaps_for_memory_merge(a: &BoundingBox, b: &BoundingBox) -> bool {
    if a.iou(b) >= 0.35 {
        return true;
    }
    let Some(inter) = a.intersection(b) else {
        return false;
    };
    let min_area = a.area().min(b.area());
    min_area > 0.0 && (inter.area() / min_area) >= 0.70
}

fn labels_match_case_insensitive(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(la), Some(lb)) => la.trim().eq_ignore_ascii_case(lb.trim()),
        _ => false,
    }
}

fn merge_roi_elements_with_cached(
    cached: Option<&ObservationEnvelope>,
    fresh_elements: Vec<UiElement>,
    analyzed_rois: &[BoundingBox],
) -> Vec<UiElement> {
    if analyzed_rois.is_empty() {
        return fresh_elements;
    }
    let Some(latest) = cached else {
        return fresh_elements;
    };

    let mut merged: Vec<UiElement> = latest
        .elements
        .iter()
        .filter(|prior| {
            let (cx, cy) = prior.bounds.center();
            let inside_roi = analyzed_rois.iter().any(|roi| roi.contains(cx, cy));
            if inside_roi {
                return false;
            }
            !fresh_elements
                .iter()
                .any(|fresh| prior.bounds.iou(&fresh.bounds) >= 0.35 || prior.id == fresh.id)
        })
        .cloned()
        .collect();

    for (idx, mut fresh) in fresh_elements.into_iter().enumerate() {
        if merged.iter().any(|existing| existing.id == fresh.id) {
            fresh.id = format!("roi-{idx}-{}", fresh.id);
        }
        merged.push(fresh);
    }

    merged
}

fn expand_and_clamp(
    bbox: &BoundingBox,
    pad: f32,
    frame_width: u32,
    frame_height: u32,
) -> Option<BoundingBox> {
    let x = (bbox.x - pad).max(0.0);
    let y = (bbox.y - pad).max(0.0);
    let right = (bbox.right() + pad).min(frame_width as f32);
    let bottom = (bbox.bottom() + pad).min(frame_height as f32);
    BoundingBox::new(x, y, (right - x).max(1.0), (bottom - y).max(1.0))
        .ok()
        .and_then(|b| b.clamp_to_frame(frame_width, frame_height))
}

fn rank_elements_for_query(
    elements: &[UiElement],
    req: &QueryRequest,
) -> Vec<(f32, UiElement, f32)> {
    let mut ranked: Vec<(f32, UiElement, f32)> = Vec::new();

    for el in elements {
        if let Some(hint) = req.role_hint {
            if el.role != hint {
                continue;
            }
        }
        let ocr_score = el
            .label
            .as_deref()
            .map(|lbl| fuzzy_match_score(&req.target, lbl))
            .unwrap_or(0.0);

        let role_adj = match req.role_hint {
            Some(hint) if hint == el.role => 0.08,
            Some(_) => -0.18,
            None => 0.0,
        };

        // Keep elements with meaningful semantic/label match OR role match.
        let combined = if ocr_score > 0.0 {
            (0.68 * ocr_score + 0.32 * el.confidence + role_adj).clamp(0.0, 1.0)
        } else if req.role_hint == Some(el.role) {
            (0.55 * el.confidence).clamp(0.0, 1.0)
        } else {
            0.0
        };

        if combined >= 0.35 {
            ranked.push((combined, el.clone(), ocr_score));
        }
    }

    ranked.sort_by(|a, b| {
        let a_key = a.0
            + if !matches!(a.1.role, ElementRole::TextLabel | ElementRole::Unknown) {
                0.025
            } else {
                0.0
            };
        let b_key = b.0
            + if !matches!(b.1.role, ElementRole::TextLabel | ElementRole::Unknown) {
                0.025
            } else {
                0.0
            };
        b_key
            .total_cmp(&a_key)
            .then_with(|| b.0.total_cmp(&a.0))
            .then_with(|| a.1.id.cmp(&b.1.id))
    });

    // Deduplicate spatially nested/overlapping hits (e.g., an inner text span inside its own button)
    // while preserving distinct twin controls at separate screen locations.
    let mut deduped: Vec<(f32, UiElement, f32)> = Vec::with_capacity(ranked.len());
    for cand in ranked {
        if !deduped
            .iter()
            .any(|(_, kept, _)| is_same_visual_element(&kept.bounds, &cand.1.bounds))
        {
            deduped.push(cand);
        }
    }
    deduped
}

fn classify_query_status(candidates: &[UiElement], min_confidence: f32) -> QueryStatus {
    let Some(top) = candidates.first() else {
        return QueryStatus::NotObserved;
    };
    if top.confidence < min_confidence {
        return QueryStatus::NotObserved;
    }
    if candidates.len() >= 2 {
        let second = &candidates[1];
        if second.confidence >= (min_confidence * 0.85)
            && (top.confidence - second.confidence) < 0.12
        {
            return QueryStatus::Ambiguous;
        }
    }
    QueryStatus::Found
}

fn apply_calibration_and_sanitize(
    elements: &mut Vec<UiElement>,
    frame: &RawFrame,
    homography: Option<&Homography3x3>,
) {
    let mut sanitized = Vec::with_capacity(elements.len());
    for (idx, mut el) in elements.drain(..).enumerate() {
        if el.id.trim().is_empty() {
            el.id = format!("el-{idx}");
        }
        let Some(clamped) = el.bounds.clamp_to_frame(frame.width, frame.height) else {
            continue;
        };
        el.bounds = clamped;
        el.confidence = if el.confidence.is_finite() {
            el.confidence.clamp(0.0, 1.0)
        } else {
            0.0
        };

        // Ensure safe_point lies strictly within bounds.
        el.safe_point = el
            .safe_point
            .filter(|sp| sp.is_valid() && el.bounds.contains(sp.x, sp.y))
            .or_else(|| el.bounds.safe_interior_point(1.0));

        if let (Some(h), Some(sp)) = (homography, &el.safe_point) {
            el.calibrated = h.map_safe_point(sp).ok().map(|mut cal| {
                if cal.calibrated_bounds.is_none() {
                    cal.calibrated_bounds = map_calibrated_bounds(h, &el.bounds);
                }
                cal
            });
        } else {
            el.calibrated = None;
        }

        if el.validate().is_ok() {
            sanitized.push(el);
        }
    }
    if sanitized.len() > MAX_SCENE_ELEMENTS {
        sanitized.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
        sanitized.truncate(MAX_SCENE_ELEMENTS);
    }
    *elements = sanitized;
}

#[allow(clippy::too_many_arguments)]
fn publish_and_broadcast(
    state: &mut SessionState,
    events_tx: &broadcast::Sender<DiffEvent>,
    frame_width: u32,
    frame_height: u32,
    health: FrameHealth,
    elements: Vec<UiElement>,
    dirty_regions: Vec<BoundingBox>,
    timestamp_ms: u64,
) -> Result<ObservationEnvelope, CoreError> {
    let prev_seq = state.store.sequence();
    let epoch = state.store.epoch();
    let envelope = state.store.publish(
        frame_width,
        frame_height,
        health,
        elements,
        dirty_regions,
        timestamp_ms,
    )?;

    let batch = state.store.replay(
        Some(Cursor {
            epoch,
            sequence: prev_seq,
        }),
        1,
    );
    if let Some(event) = batch.events.into_iter().last() {
        let _ = events_tx.send(event);
    }

    Ok(envelope)
}

pub fn resolve_models_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("SIGHT_MODELS_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    let mut candidates: Vec<PathBuf> = vec![PathBuf::from("./models")];
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            candidates.push(exe_dir.join("models"));
            candidates.push(exe_dir.join("../models"));
            candidates.push(exe_dir.join("../../models"));
            candidates.push(exe_dir.join("../../../models"));
        }
    }
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../models"));

    for candidate in &candidates {
        if has_onnx_models(candidate) {
            return candidate.clone();
        }
    }
    for candidate in &candidates {
        if candidate.is_dir() {
            return candidate.clone();
        }
    }
    PathBuf::from("./models")
}

fn has_onnx_models(dir: &std::path::Path) -> bool {
    dir.is_dir()
        && (dir.join("ui_yolov8n.onnx").is_file()
            || dir.join("ppocr_det.onnx").is_file()
            || dir.join("ppocr_rec.onnx").is_file())
}

fn load_persistent_memory(path: &Path) -> Option<Vec<MemoryEntry>> {
    let data = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<Vec<MemoryEntry>>(&data).ok()
}

fn save_persistent_memory(path: &Path, entries: &[MemoryEntry]) -> bool {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && std::fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    let Ok(json) = serde_json::to_string_pretty(entries) else {
        return false;
    };
    std::fs::write(path, json).is_ok()
}

fn probe_local_ollama_vision() -> Option<Tier2Config> {
    let addr = SocketAddr::from(([127, 0, 0, 1], 11_434));
    let timeout = Duration::from_millis(500);
    let mut stream = TcpStream::connect_timeout(&addr, timeout).ok()?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    stream
        .write_all(b"GET /api/tags HTTP/1.1\r\nHost: 127.0.0.1:11434\r\nConnection: close\r\n\r\n")
        .ok()?;

    let mut raw = Vec::with_capacity(4096);
    let mut buf = [0u8; 4096];
    while raw.len() < 256 * 1024 {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(_) => break,
        }
    }

    let text = String::from_utf8_lossy(&raw);
    let (_, body) = text.split_once("\r\n\r\n")?;
    let body_trimmed = body.trim();
    let json_start = body_trimmed.find('{')?;
    let json_end = body_trimmed.rfind('}')?;
    if json_end < json_start {
        return None;
    }

    #[derive(Deserialize)]
    struct OllamaTags {
        #[serde(default)]
        models: Vec<OllamaModel>,
    }
    #[derive(Deserialize)]
    struct OllamaModel {
        name: String,
    }

    let parsed: OllamaTags = serde_json::from_str(&body_trimmed[json_start..=json_end]).ok()?;
    let vision_patterns = ["vl", "llava", "vision", "minicpm-v", "gemma3", "moondream"];
    let matched = parsed.models.into_iter().find(|m| {
        let lower = m.name.to_ascii_lowercase();
        vision_patterns.iter().any(|pat| lower.contains(pat))
    })?;

    Some(Tier2Config {
        endpoint: String::from("http://127.0.0.1:11434/v1/chat/completions"),
        model: matched.name,
        api_key: None,
        timeout_ms: 20_000,
    })
}

fn reset_state_visual_memory(state: &mut SessionState) -> Result<(), CoreError> {
    state.memory.clear();
    state.memory_hits = 0;
    state.last_tier1_observed_frame_hash = 0;
    state.tile_gate.reset();
    let _ = state.store.advance_epoch()?;
    state.last_tier_used = None;
    state.last_latency_us = None;
    Ok(())
}

fn hash_frame(frame: &RawFrame) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let prime: u64 = 0x0000_0100_0000_01b3;
    for b in frame.width.to_le_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(prime);
    }
    for b in frame.height.to_le_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(prime);
    }
    let bytes = &frame.rgba;
    let step = (bytes.len() / 4096).max(1);
    let mut i = 0usize;
    while i < bytes.len() {
        h ^= u64::from(bytes[i]);
        h = h.wrapping_mul(prime);
        i += step;
    }
    if h == 0 {
        1
    } else {
        h
    }
}

fn map_calibrated_bounds(h: &Homography3x3, bounds: &BoundingBox) -> Option<BoundingBox> {
    let corners = [
        h.project(bounds.x, bounds.y).ok()?,
        h.project(bounds.right(), bounds.y).ok()?,
        h.project(bounds.right(), bounds.bottom()).ok()?,
        h.project(bounds.x, bounds.bottom()).ok()?,
    ];
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for (cx, cy) in corners {
        if !cx.is_finite() || !cy.is_finite() {
            return None;
        }
        min_x = min_x.min(cx);
        max_x = max_x.max(cx);
        min_y = min_y.min(cy);
        max_y = max_y.max(cy);
    }
    BoundingBox::new(min_x, min_y, (max_x - min_x).max(0.01), (max_y - min_y).max(0.01)).ok()
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
