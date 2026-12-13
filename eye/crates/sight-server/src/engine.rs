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
    DecisionContext, DecisionFeatures, DecisionRouter, DiffEvent, ElementGroup, ElementRole,
    FrameHealth, Homography3x3, MemoryEntry, ObservationEnvelope, PartKind, QueryRequest,
    QueryResult, QueryStatus, RawFrame, ReadResult, Region, ReplayBatch, RouteAction, SessionStore,
    TierLevel, TileDiffGate, UiElement, VisualMemory,
};
use sight_tier1::{
    SceneMode, SceneStats, Tier1Config, Tier1Engine, Tier1Error, Tier1Scene, Tier1Status,
};
use sight_tier2::{Tier2Client, Tier2Config, Tier2Error};
use std::sync::Mutex as StdMutex;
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
    /// `"Text"`, `"Icon"` or `"Control"`: answer with that part of the element, e.g. the
    /// caption of a desktop shortcut when the agent wants to rename it.
    #[serde(default)]
    pub part: Option<PartKind>,
}

fn default_min_confidence() -> f32 {
    0.70
}

fn default_max_tier() -> u8 {
    2
}

impl QueryApiRequest {
    pub fn into_core(self) -> Result<QueryRequest, CoreError> {
        QueryRequest::new(
            self.target,
            self.role_hint,
            self.min_confidence,
            self.max_tier,
        )
        .map(|q| q.with_part(self.part))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryApiResponse {
    #[serde(flatten)]
    pub result: QueryResult,
    pub memory_entries: usize,
    pub memory_hits: u64,
    pub calibrated: bool,
    /// The layout groups the candidates belong to (each candidate's `group` names one).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<ElementGroup>,
    /// The regions (windows, system bars) the candidates are in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<Region>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeachIconRequest {
    pub session_id: String,
    pub label: String,
    pub bounds: BoundingBox,
    #[serde(default = "default_teach_role")]
    pub role: ElementRole,
    /// Timestamp of the frame the box was drawn on (from `frame.jpg`'s `X-Frame-Timestamp`
    /// header or an observation). When given, teaching fails if the session has moved on to
    /// a different frame, instead of saving whatever is under the box now.
    #[serde(default)]
    pub frame_timestamp_ms: Option<u64>,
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
    // Shared, so a query hands the frame to Tier 1 / Tier 2 without copying megabytes.
    last_frame: Option<Arc<RawFrame>>,
    /// Hash of the frame full-frame Tier 1 last ran on (0 = none).
    last_tier1_observed_frame_hash: u64,
    /// Hash of the frame the latest published observation describes (0 = none).
    published_frame_hash: u64,
    /// Raw Tier 1 outputs of the last frame Tier 1 analyzed as a whole, so the next frame
    /// only re-reads what changed (see `Tier1Engine::analyze_scene`).
    t1_scene: Option<Arc<Tier1Scene>>,
    tile_gate: TileDiffGate,
    proposer: ClassicalProposer,
    memory: VisualMemory,
    router: DecisionRouter,
    homography: Option<Homography3x3>,
    transform_version: u64,
    store: SessionStore,
    prev_observation: Option<ObservationEnvelope>,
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
    // A std mutex: it is never held across an await, and lookups run on a blocking-capable
    // thread (see `cpu_bound`).
    persistent_icons: StdMutex<VisualMemory>,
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
            persistent_icons: StdMutex::new(persistent_icons),
            persistent_memory_path,
            started_at: Instant::now(),
        })
    }

    /// Starts Tier 1 warm-up (GPU kernel compilation for each input shape) on its own
    /// thread. Queries still work meanwhile; they just may pay part of that cost. Besides the
    /// fixed shapes it warms each monitor's resolution, since screen capture sessions send
    /// frames of that size (the first one would otherwise build its text-detector session,
    /// about 0.4 s on DirectML).
    pub fn warm_up_in_background(&self) -> std::thread::JoinHandle<()> {
        let tier1 = Arc::clone(&self.tier1);
        std::thread::Builder::new()
            .name("tier1-warm-up".to_string())
            .spawn(move || {
                tier1.warm_up();
                let mut sizes: Vec<(u32, u32)> = list_available_sources()
                    .into_iter()
                    .filter(|s| s.kind == SourceKind::Screen)
                    .filter_map(|s| Some((s.width?, s.height?)))
                    .collect();
                sizes.sort_unstable();
                sizes.dedup();
                for (w, h) in sizes {
                    tier1.warm_up_frame_size(w, h);
                }
            })
            .expect("spawn warm-up thread")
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
                t1_scene: None,
                published_frame_hash: 0,
                tile_gate: TileDiffGate::default(),
                proposer,
                memory: VisualMemory::default(),
                router: DecisionRouter::new(),
                homography: None,
                transform_version: 0,
                store,
                prev_observation: None,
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
        let frame =
            tokio::task::spawn_blocking(move || source.push_encoded_frame(&bytes, timestamp_ms))
                .await
                .map_err(|err| {
                    EngineError::Internal(format!("frame decode task failed: {err}"))
                })??;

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
        // Teach from the frame the user drew the box on (the last frame shown or observed), not
        // a fresh capture: on a live screen a fresh capture may show something else under the box.
        let shown = session.state.lock().await.last_frame.clone();
        let frame = match shown {
            Some(frame) => frame,
            None => capture_session_frame(&session).await?,
        };
        if let Some(ts) = req.frame_timestamp_ms {
            if ts != frame.timestamp_ms {
                return Err(EngineError::BadRequest(format!(
                    "the session frame changed (box drawn on frame {ts}, current frame {}); \
                     reload the frame and draw the box again",
                    frame.timestamp_ms
                )));
            }
        }
        let clamped = req
            .bounds
            .clamp_to_frame(frame.width, frame.height)
            .ok_or_else(|| {
                EngineError::BadRequest(String::from("bounds lie outside the current frame"))
            })?;

        {
            let mut state = session.state.lock().await;
            let remembered = state.memory.remember(
                label,
                frame.as_view(),
                clamped,
                req.role,
                Some(String::from(label)),
            );
            if !remembered {
                return Err(EngineError::BadRequest(String::from(
                    "the box holds flat colour with no visible shape; draw it around the icon itself",
                )));
            }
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
            let mut persistent = lock_ignore_poison(&self.persistent_icons);
            let ok = persistent.remember_variant(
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

        let persisted =
            if let (Some(path), Some(entries)) = (self.persistent_memory_path.clone(), entries) {
                tokio::task::spawn_blocking(move || save_persistent_memory(&path, &entries))
                    .await
                    .unwrap_or(false)
            } else {
                false
            };

        (persisted, count)
    }

    pub async fn list_persistent_icons(&self) -> Vec<PersistentIconItem> {
        let persistent = lock_ignore_poison(&self.persistent_icons);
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
            let mut persistent = lock_ignore_poison(&self.persistent_icons);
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
            let _ =
                tokio::task::spawn_blocking(move || save_persistent_memory(&path, &entries)).await;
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
        state.last_frame = Some(Arc::new(frame));
        Ok(resp)
    }

    /// Returns the JPEG and the timestamp of the frame it shows.
    pub async fn get_frame_jpeg(
        &self,
        id: &str,
        quality: u8,
    ) -> Result<(Vec<u8>, u64), EngineError> {
        let session = self.get_session(id).await?;
        let frame = capture_session_frame(&session).await?;
        let ts = frame.timestamp_ms;
        let q = quality.clamp(10, 100);
        let jpeg = tokio::task::spawn_blocking(move || encode_frame_jpeg(&frame, q))
            .await
            .map_err(|err| EngineError::Internal(format!("jpeg encode task failed: {err}")))??;
        Ok((jpeg, ts))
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

    /// Observes the session's current frame.
    ///
    /// `if_sequence` (with `if_epoch`) makes it conditional: when the frame is unchanged since
    /// that observation, the result is `Unchanged` (HTTP 304). The frame is always captured
    /// first, so a changed screen is never reported as unchanged. Without `if_epoch` a 304 is
    /// only possible before the session's first reset, because sequence numbers restart at
    /// each new epoch. `max_age_ms` is kept for API compatibility.
    pub async fn observe_session(
        &self,
        id: &str,
        if_sequence: Option<u64>,
        if_epoch: Option<u64>,
        _max_age_ms: u64,
    ) -> Result<ReadResult, EngineError> {
        self.observe_session_with_tier(id, if_sequence, if_epoch, _max_age_ms, 1)
            .await
    }

    pub async fn previous_observation(&self, id: &str) -> Option<ObservationEnvelope> {
        let session = self.get_session(id).await.ok()?;
        let state = session.state.lock().await;
        state.prev_observation.clone()
    }

    pub async fn observe_session_with_tier(
        &self,
        id: &str,
        if_sequence: Option<u64>,
        if_epoch: Option<u64>,
        _max_age_ms: u64,
        max_tier: u8,
    ) -> Result<ReadResult, EngineError> {
        let session = self.get_session(id).await?;
        let frame = capture_session_frame(&session).await?;
        let frame_hash = hash_frame(&frame);

        // Fast path: this exact frame was already perceived/published.
        {
            let state = session.state.lock().await;
            if let Some(latest) = state.store.latest() {
                let hash_matches = state.published_frame_hash == frame_hash
                    && (max_tier == 0 || state.last_tier1_observed_frame_hash == frame_hash);
                if hash_matches {
                    let epoch_ok = match if_epoch {
                        Some(e) => e == state.store.epoch(),
                        None => state.store.epoch() == 1,
                    };
                    let age_ms = now_epoch_ms().saturating_sub(latest.revision.timestamp_ms);
                    if epoch_ok && if_sequence == Some(latest.revision.sequence) {
                        return Ok(ReadResult {
                            status: sight_core::ReadStatus::Unchanged,
                            observation: None,
                            age_ms: Some(age_ms),
                        });
                    }
                    return Ok(ReadResult {
                        status: sight_core::ReadStatus::Changed,
                        observation: Some(latest.clone()),
                        age_ms: Some(age_ms),
                    });
                }
            }
        }

        if max_tier == 0 {
            let mut state = session.state.lock().await;
            let mut diff_report = cpu_bound(|| {
                state
                    .tile_gate
                    .evaluate_pending(frame.as_view(), frame_hash)
            });
            normalize_health_for_source(session.source.kind(), &mut diff_report);
            if !diff_report.health.is_unstable() {
                state.tile_gate.commit_pending(frame_hash);
            }
            let elements = state
                .store
                .latest()
                .map(|env| env.elements.clone())
                .unwrap_or_default();
            let envelope = publish_and_broadcast(
                &mut state,
                &session.events_tx,
                &frame,
                diff_report.health,
                elements,
                diff_report.dirty_regions,
                frame.timestamp_ms,
                frame_hash,
            )?;
            let age_ms = now_epoch_ms().saturating_sub(envelope.revision.timestamp_ms);
            return Ok(ReadResult {
                status: sight_core::ReadStatus::Changed,
                observation: Some(envelope),
                age_ms: Some(age_ms),
            });
        }

        // Tier 1 describes the whole frame, re-reading only what changed since the last frame
        // it analyzed (a full run when there is none or most of the frame changed). It doesn't
        // depend on the tile diff, so it starts first and the diff runs meanwhile.
        let prev_scene = session.state.lock().await.t1_scene.clone();
        let tier1 = Arc::clone(&self.tier1);
        let frame_for_t1 = frame.clone();
        let t1_job = tokio::task::spawn_blocking(move || {
            tier1.analyze_scene(&frame_for_t1, prev_scene.as_deref(), None)
        });

        let mut diff_report = {
            let mut state = session.state.lock().await;
            cpu_bound(|| {
                state
                    .tile_gate
                    .evaluate_pending(frame.as_view(), frame_hash)
            })
        };
        normalize_health_for_source(session.source.kind(), &mut diff_report);

        let (mut elements, scene, _stats) = t1_job
            .await
            .map_err(|err| EngineError::Internal(format!("tier1 observe task failed: {err}")))??;

        let mut state = session.state.lock().await;
        state.t1_scene = Some(Arc::new(scene));
        state.last_tier1_observed_frame_hash = frame_hash;
        if !diff_report.health.is_unstable() {
            state.tile_gate.commit_pending(frame_hash);
        }
        apply_calibration_and_sanitize(&mut elements, &frame, state.homography.as_ref());

        // Opportunistically seed VisualMemory for clearly labeled elements found during observe.
        cpu_bound(|| {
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
        });

        let envelope = publish_and_broadcast(
            &mut state,
            &session.events_tx,
            &frame,
            diff_report.health,
            elements,
            diff_report.dirty_regions,
            frame.timestamp_ms,
            frame_hash,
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
        let part = req.part;
        let mut resp = self.query_session_whole(id, req).await?;
        let session = self.get_session(id).await?;
        let state = session.state.lock().await;
        // Groups are found when a scene is published; give each candidate the group of the
        // matching scene element (same frame only) and return those groups with the answer.
        if let Some(scene) = state
            .store
            .latest()
            .filter(|env| env.revision == resp.result.revision)
        {
            for el in &mut resp.result.candidates {
                let twin = scene
                    .elements
                    .iter()
                    .map(|s| (s.bounds.iou(&el.bounds), s))
                    .filter(|(iou, _)| *iou >= 0.5)
                    .max_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, s)| s);
                if el.group.is_none() {
                    el.group = twin.and_then(|s| s.group.clone());
                }
                if el.region.is_none() {
                    el.region = twin.and_then(|s| s.region.clone());
                }
                if let Some(r) = &el.region {
                    if !resp.regions.iter().any(|x| &x.id == r) {
                        if let Some(found) = scene.regions.iter().find(|x| &x.id == r) {
                            resp.regions.push(found.clone());
                        }
                    }
                }
                if let Some(g) = &el.group {
                    if !resp.groups.iter().any(|x| &x.id == g) {
                        if let Some(found) = scene.groups.iter().find(|x| &x.id == g) {
                            resp.groups.push(found.clone());
                        }
                    }
                }
            }
        }
        if let Some(kind) = part {
            for el in &mut resp.result.candidates {
                if el.focus_part(kind) {
                    calibrate_element(el, state.homography.as_ref());
                }
            }
        }
        drop(state);
        Ok(resp)
    }

    async fn query_session_whole(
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
        let _ = BoundingBox::new(0.0, 0.0, frame.width as f32, frame.height as f32)?;

        // A session that has seen nothing yet (no scene, no remembered patches) has nothing for
        // Tier 0 to match, so it ends up running full-frame Tier 1. Start that now, while Tier 0
        // runs, instead of after it. The result is used only when Tier 0 does escalate to a
        // full-frame Tier 1 run with this same request; otherwise it is dropped.
        let (speculative_t1, prev_scene) = {
            let state = session.state.lock().await;
            let cold = state.store.latest().is_none() && state.memory.is_empty();
            let prev_scene = state.t1_scene.clone();
            drop(state);
            let job = (cold && req.max_tier >= 1).then(|| {
                let tier1 = Arc::clone(&self.tier1);
                let frame_for_t1 = Arc::clone(&frame);
                let req_for_t1 = req.clone();
                tokio::task::spawn_blocking(move || {
                    tier1
                        .analyze_scene(&frame_for_t1, None, Some(&req_for_t1))
                        .map(|(els, scene, stats)| (els, Some((scene, stats))))
                })
            });
            (job, prev_scene)
        };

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
            cpu_bound(|| -> Result<_, EngineError> {
                state.total_queries = state.total_queries.saturating_add(1);

                let mut diff_report = state
                    .tile_gate
                    .evaluate_pending(frame.as_view(), frame_hash);
                normalize_health_for_source(session.source.kind(), &mut diff_report);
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
                let cached_ranked =
                    rank_elements_for_query(&cached_scene_elements, &req, Some(frame.as_view()));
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
                                groups: Vec::new(),
                                regions: Vec::new(),
                            });
                        }
                    }
                }

                let proposals = state.proposer.propose(frame.as_view(), None);
                let mut mem_matches = if skip_t0_memory {
                    Vec::new()
                } else {
                    // Probe known element boxes first: moved list rows land on them.
                    let hints: Vec<BoundingBox> = cached_scene_elements
                        .iter()
                        .map(|e| e.bounds)
                        .chain(proposals.iter().map(|p| p.bounds))
                        .collect();
                    state.memory.locate_with_hints(
                        &req.target,
                        frame.as_view(),
                        4,
                        req.role_hint,
                        &hints,
                    )
                };
                let mut from_persistent_memory = false;

                if !skip_t0_memory && mem_matches.is_empty() {
                    let mut persistent = lock_ignore_poison(&self.persistent_icons);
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
                    let crop_adequacy =
                        (m0.bounds.width.min(m0.bounds.height) / 24.0).clamp(0.0, 1.0);

                    features.memory_ncc_score = m0.ncc_score;
                    features.classical_edge_density = overlapping_edge;
                    features.aspect_ratio_compat = role_compat;
                    features.color_similarity = m0.color_similarity;
                    features.spatial_prior_proximity =
                        (1.0 - m0.spatial_distance_norm).clamp(0.25, 1.0);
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
                            // Memory matches only know the icon; take the parts (e.g. the caption)
                            // from the same element in the current scene, when it's the same frame.
                            parts: if diff_report.changed_tile_ratio == 0.0 {
                                parts_from_scene(&m.bounds, &cached_scene_elements)
                            } else {
                                Vec::new()
                            },
                            group: None,
                            region: None,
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
                                // Answer from the cached scene only on an exact label: a fuzzy
                                // near-miss ("Forgot password?" for "Password") escalates, where
                                // Tier 1 ranks all candidates the way a cold query does.
                                if !sight_core::label_agrees(&req.target, label) {
                                    return None;
                                }
                                let s = fuzzy_match_score(&req.target, label);
                                if s >= 0.72 {
                                    let role_bonus = match req.role_hint {
                                        Some(hint) if hint == el.role => 0.06,
                                        Some(_) => -0.18,
                                        None => 0.0,
                                    };
                                    let conf = (0.82 * s + 0.18 * el.confidence + role_bonus)
                                        .clamp(0.0, 1.0);
                                    let mut cloned =
                                        localized_for_query(el, &req.target, Some(frame.as_view()));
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
                                + if !matches!(
                                    a.1.role,
                                    ElementRole::TextLabel | ElementRole::Unknown
                                ) {
                                    0.025
                                } else {
                                    0.0
                                };
                            let b_key = b.0
                                + if !matches!(
                                    b.1.role,
                                    ElementRole::TextLabel | ElementRole::Unknown
                                ) {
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
                            if !scored.iter().any(|(_, kept, _)| {
                                is_same_visual_element(&kept.bounds, &cand.1.bounds)
                            }) {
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
                            let crop_adequacy = (best_el.bounds.width.min(best_el.bounds.height)
                                / 24.0)
                                .clamp(0.35, 1.0);

                            features.classical_edge_density = overlapping_edge;
                            features.aspect_ratio_compat = role_compat;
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

                Ok((
                    diff_report,
                    candidates,
                    decision,
                    current_tier,
                    proposals,
                    unchanged_t1_cached,
                    cached_scene_elements,
                    cached_ambiguous,
                ))
            })?
        };

        profile_stage("t0", started);
        if let Some(ambiguous_resp) = cached_ambiguous_response {
            return Ok(ambiguous_resp);
        }

        // 3. Handle DeferFrameUnstable immediately.
        if matches!(t0_decision.action, RouteAction::DeferFrameUnstable) {
            let mut state = session.state.lock().await;
            // The frame can't be trusted, but the scene behind it hasn't gone anywhere: keep the
            // last known elements and only report the new health. Publishing an empty list
            // would tell watchers every element was removed.
            let kept_elements: Vec<UiElement> = state
                .store
                .latest()
                .map(|env| env.elements.clone())
                .unwrap_or_default();
            let envelope = publish_and_broadcast(
                &mut state,
                &session.events_tx,
                &frame,
                diff_report.health.clone(),
                kept_elements,
                diff_report.dirty_regions,
                frame.timestamp_ms,
                frame_hash,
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
                groups: Vec::new(),
                regions: Vec::new(),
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
                &frame,
                diff_report.health.clone(),
                published_elements,
                diff_report.dirty_regions,
                frame.timestamp_ms,
                frame_hash,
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
                groups: Vec::new(),
                regions: Vec::new(),
            });
        }

        // 5. Escalate to Tier 1 (ONNX OmniParser + PP-OCRv4 SAHI / Structural + Glyph Analyzer).
        // If the frame is unchanged and Tier 1 already observed this exact frame hash, reuse cached
        // Tier 1 elements directly (< 2 ms) instead of re-running ONNX.
        let (tier1_rois, all_t1_elements, ran_full_t1) = if unchanged_t1_cached {
            route_trace.push(String::from("T1:unchanged_frame_cache_hit"));
            (Vec::new(), cached_scene_elements, false)
        } else {
            // With a previous whole-frame Tier 1 result, re-read only the changed regions and
            // describe the whole frame. Without one, Tier 1 looks at the Tier 0 candidates'
            // regions if there are any, else at the whole frame.
            let mut rois: Vec<BoundingBox> = match &t0_decision.action {
                RouteAction::EscalateTier1Roi(rois)
                    if prev_scene.is_none() && !t0_candidates.is_empty() && !rois.is_empty() =>
                {
                    build_tier1_rois(&frame, &t0_proposals, rois, false)
                }
                _ => Vec::new(),
            };

            let t1_job = match speculative_t1 {
                Some(job) if rois.is_empty() => {
                    route_trace.push(String::from("T1:started_with_t0"));
                    job
                }
                _ if rois.is_empty() => {
                    let tier1 = Arc::clone(&self.tier1);
                    let frame_for_t1 = frame.clone();
                    let req_for_t1 = req.clone();
                    let prev = prev_scene.clone();
                    tokio::task::spawn_blocking(move || {
                        tier1
                            .analyze_scene(&frame_for_t1, prev.as_deref(), Some(&req_for_t1))
                            .map(|(els, scene, stats)| (els, Some((scene, stats))))
                    })
                }
                _ => {
                    let tier1 = Arc::clone(&self.tier1);
                    let frame_for_t1 = frame.clone();
                    let rois_for_t1 = rois.clone();
                    let req_for_t1 = req.clone();
                    tokio::task::spawn_blocking(move || {
                        tier1
                            .analyze_rois(&frame_for_t1, &rois_for_t1, Some(&req_for_t1))
                            .map(|els| (els, None))
                    })
                }
            };
            let (mut detected, scene) = t1_job.await.map_err(|err| {
                EngineError::Internal(format!("tier1 query task failed: {err}"))
            })??;
            profile_stage("t1-done", started);
            if let Some((scene, stats)) = scene {
                route_trace.push(scene_trace(&stats));
                session.state.lock().await.t1_scene = Some(Arc::new(scene));
            }

            // If targeted sub-ROIs missed the requested target, retry once across the full frame.
            if !rois.is_empty() && rank_elements_for_query(&detected, &req, None).is_empty() {
                route_trace.push(String::from("T1:sub_roi_miss_retrying_full_frame"));
                rois.clear();
                let tier1_retry = Arc::clone(&self.tier1);
                let frame_retry = frame.clone();
                let req_retry = req.clone();
                let (retry_elements, scene, _stats) = tokio::task::spawn_blocking(move || {
                    tier1_retry.analyze_scene(&frame_retry, None, Some(&req_retry))
                })
                .await
                .map_err(|err| {
                    EngineError::Internal(format!("tier1 full-frame retry failed: {err}"))
                })??;
                detected = retry_elements;
                session.state.lock().await.t1_scene = Some(Arc::new(scene));
            }

            let full_ran = rois.is_empty();
            (rois, detected, full_ran)
        };

        let (ranked_t1, t1_decision, t1_top_ocr) = {
            let state = session.state.lock().await;
            let ranked = rank_elements_for_query(&all_t1_elements, &req, Some(frame.as_view()));

            let mut features = DecisionFeatures {
                changed_tile_ratio: diff_report.changed_tile_ratio,
                motion_blur_score: diff_report.motion_blur_score,
                occlusion_score: diff_report.occlusion_coverage,
                glare_dark_ratio: diff_report.glare_dark_ratio,
                ..DecisionFeatures::default()
            };

            let (top1_top2_margin, competing_above, top_ocr) =
                if let Some((best_score, best_el, ocr_s)) = ranked.first() {
                    let margin = if ranked.len() >= 2 {
                        (*best_score - ranked[1].0).max(0.0)
                    } else {
                        *best_score
                    };
                    let competing = ranked
                        .iter()
                        .filter(|(s, _, _)| *s >= (req.min_confidence * 0.85).min(0.60))
                        .count();
                    let sp = best_el
                        .safe_point
                        .or_else(|| best_el.bounds.safe_interior_point(2.0));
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
                // When OCR did not match any label (e.g. icon-only buttons like Settings, Search,
                // Delete, Like), pass detected compact Icon/Button boxes as Set-of-Marks candidates
                // (unlabeled icons first) rather than empty/full-frame ROIs.
                let max_w = frame.width as f32 * 0.45;
                let max_h = frame.height as f32 * 0.35;
                let mut icon_pool: Vec<&UiElement> = all_t1_elements
                    .iter()
                    .filter(|el| {
                        matches!(
                            el.role,
                            ElementRole::Icon | ElementRole::Button | ElementRole::Toggle
                        ) && el.bounds.width <= max_w
                            && el.bounds.height <= max_h
                    })
                    .collect();
                icon_pool.sort_by(|a, b| {
                    let a_prio = u8::from(a.role == ElementRole::Icon) * 2
                        + u8::from(a.label.as_deref().is_none_or(|s| s.trim().is_empty()));
                    let b_prio = u8::from(b.role == ElementRole::Icon) * 2
                        + u8::from(b.label.as_deref().is_none_or(|s| s.trim().is_empty()));
                    b_prio
                        .cmp(&a_prio)
                        .then_with(|| b.confidence.total_cmp(&a.confidence))
                });
                icon_pool.into_iter().take(12).map(|el| el.bounds).collect()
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
                    // Keep `vlm_rois` empty when there are no candidate boxes so `render_som`
                    // enters full-frame normalized `[x, y, width, height]` mode instead of
                    // drawing a useless `[1]` badge around the entire screen.
                    let rois_for_vlm: Vec<BoundingBox> = vlm_rois
                        .iter()
                        .copied()
                        .filter(|b| {
                            b.width < frame.width as f32 * 0.92
                                || b.height < frame.height as f32 * 0.92
                        })
                        .collect();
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
                            if perceived_all_changes(&diff_report, ran_full_t1, &tier1_rois) {
                                state.tile_gate.commit_pending(frame_hash);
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

                            // A VLM answer is only cached for this session, and only when it
                            // passed the caller's threshold as an unambiguous Found. It is never
                            // written to persistent memory: on-screen text can steer the model,
                            // and a wrong answer saved there would be reused everywhere.
                            if status == QueryStatus::Found {
                                if let Some(best) = vlm_candidates.first() {
                                    let learned_label =
                                        best.label.clone().unwrap_or_else(|| req.target.clone());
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
                                &frame,
                                diff_report.health.clone(),
                                published_elements,
                                diff_report.dirty_regions,
                                frame.timestamp_ms,
                                frame_hash,
                            )?;
                            let latency_us = started.elapsed().as_micros() as u64;
                            state.last_tier_used = Some(TierLevel::T2Vlm);
                            state.last_latency_us = Some(latency_us);
                            let memory_entries = state.memory.len();
                            let memory_hits = state.memory_hits;
                            let calibrated = state.homography.is_some();
                            drop(state);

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
                                groups: Vec::new(),
                                regions: Vec::new(),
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
        if perceived_all_changes(&diff_report, ran_full_t1, &tier1_rois) {
            state.tile_gate.commit_pending(frame_hash);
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

        let mut published_elements =
            merge_roi_elements_with_cached(state.store.latest(), all_t1_elements, &tier1_rois);
        apply_calibration_and_sanitize(&mut published_elements, &frame, state.homography.as_ref());
        let envelope = publish_and_broadcast(
            &mut state,
            &session.events_tx,
            &frame,
            diff_report.health.clone(),
            published_elements,
            diff_report.dirty_regions,
            frame.timestamp_ms,
            frame_hash,
        )?;
        let latency_us = started.elapsed().as_micros() as u64;
        state.last_tier_used = Some(TierLevel::T1Onnx);
        state.last_latency_us = Some(latency_us);
        profile_stage("t1-query", started);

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
            groups: Vec::new(),
            regions: Vec::new(),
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

async fn capture_session_frame(session: &ObservationSession) -> Result<Arc<RawFrame>, EngineError> {
    if session.source.kind() == SourceKind::Push {
        let state = session.state.lock().await;
        if let Some(frame) = &state.last_frame {
            return Ok(Arc::clone(frame));
        }
    }

    let source = Arc::clone(&session.source);
    let frame = tokio::task::spawn_blocking(move || source.capture_frame())
        .await
        .map_err(|err| EngineError::Internal(format!("capture task failed: {err}")))??;
    let mut state = session.state.lock().await;
    let frame = Arc::new(frame);
    state.last_frame = Some(Arc::clone(&frame));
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
            if !rois.iter().any(|existing| {
                existing.iou(&padded) > 0.85 || is_mostly_contained(&padded, existing)
            }) {
                rois.push(padded);
            }
        }
    }

    for prop in proposals.iter().take(16) {
        if let Some(padded) = expand_and_clamp(&prop.bounds, pad, frame.width, frame.height) {
            if !rois.iter().any(|existing| {
                existing.iou(&padded) > 0.85 || is_mostly_contained(&padded, existing)
            }) {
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

/// Route-trace entry describing how Tier 1 analyzed the frame.
fn scene_trace(stats: &SceneStats) -> String {
    let mode = match stats.mode {
        SceneMode::Full => "full",
        SceneMode::Incremental => "incremental",
        SceneMode::Unchanged => "unchanged",
    };
    format!(
        "T1:scene mode={mode} changed={:.1}% reread={:.1}% regions={} scroll={} gflops={:.1}",
        stats.changed_fraction * 100.0,
        stats.processed_fraction * 100.0,
        stats.regions.len(),
        stats
            .scroll_dy
            .map_or_else(|| String::from("-"), |d| d.to_string()),
        stats.work.total_flops as f64 / 1e9
    )
}

/// Digital screen and window captures cannot exhibit physical camera motion blur or
/// foreground hand/arm occlusion; treating large UI page loads or modals as unstable
/// would wedge the baseline permanently.
fn normalize_health_for_source(source_kind: SourceKind, diff: &mut sight_core::TileDiffReport) {
    if matches!(source_kind, SourceKind::Screen | SourceKind::Window)
        && matches!(
            diff.health,
            FrameHealth::MotionBlur { .. } | FrameHealth::Occluded { .. }
        )
    {
        diff.health = FrameHealth::Clear;
        diff.motion_blur_score = 0.0;
        diff.occlusion_coverage = 0.0;
    }
}

/// True when Tier 1 looked at every changed region of this frame, so the change gate may take
/// it as its new baseline. An unstable frame is never taken.
fn perceived_all_changes(
    diff: &sight_core::TileDiffReport,
    ran_full_frame: bool,
    rois: &[BoundingBox],
) -> bool {
    if diff.health.is_unstable() {
        return false;
    }
    ran_full_frame
        || diff
            .dirty_regions
            .iter()
            .all(|d| rois.iter().any(|r| is_mostly_contained(d, r)))
}

/// `SIGHT_PROFILE=1`: prints when each query stage finished, in ms since the query started.
fn profile_stage(stage: &str, started: Instant) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("SIGHT_PROFILE").is_some()) {
        eprintln!(
            "[q]  {stage:<10} {:>8.1} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
}

/// Runs CPU-heavy work (patch search, proposals, tile diffs) without stalling the async
/// reactor. On the multi-threaded runtime the worker hands its other tasks to another thread.
fn cpu_bound<R>(f: impl FnOnce() -> R) -> R {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(f)
        }
        _ => f(),
    }
}

fn lock_ignore_poison<T>(m: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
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

fn norm_alnum_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                cur.push(lc);
            }
        } else if !cur.is_empty() {
            words.push(core::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

fn is_exact_target_match(label: &str, target: &str) -> bool {
    let lw = norm_alnum_words(label);
    if lw.is_empty() {
        return false;
    }
    let mut tw = norm_alnum_words(target);
    if lw == tw {
        return true;
    }
    const ROLE_WORDS: &[&str] = &[
        "button", "btn", "icon", "field", "input", "textbox", "checkbox", "radio", "toggle",
        "switch", "dropdown", "slider", "link", "tab", "menu",
    ];
    while tw.len() > 1 && tw.last().is_some_and(|w| ROLE_WORDS.contains(&w.as_str())) {
        tw.pop();
    }
    lw == tw
}

fn rank_elements_for_query(
    elements: &[UiElement],
    req: &QueryRequest,
    frame: Option<sight_core::RawFrameView<'_>>,
) -> Vec<(f32, UiElement, f32)> {
    let mut ranked: Vec<(f32, UiElement, f32)> = Vec::new();
    let names_control = sight_core::query_names_labeled_control(&req.target);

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
        let mut combined = if ocr_score > 0.0 {
            (0.68 * ocr_score + 0.32 * el.confidence + role_adj).clamp(0.0, 1.0)
        } else if req.role_hint == Some(el.role) {
            (0.55 * el.confidence).clamp(0.0, 1.0)
        } else {
            0.0
        };

        // "Dark mode toggle" matches the text "Dark mode", but the toggle is what to click.
        // When the match isn't that kind of control, trust it less, so the engine abstains
        // rather than pointing at the label. (Moving to the control beside the label needs a
        // better label box than the detector gives; see bench/edge/NOTES.md.)
        let is_control = matches!(
            el.role,
            ElementRole::Toggle
                | ElementRole::Checkbox
                | ElementRole::Slider
                | ElementRole::TextBox
                | ElementRole::Dropdown
                | ElementRole::Radio
        );
        if !is_control && ocr_score > 0.0 && names_control {
            combined *= 0.75;
        }

        if let Some(lbl) = el.label.as_deref() {
            if is_exact_target_match(lbl, &req.target) {
                combined = (combined + 0.06).clamp(0.0, 1.0);
            }
        }

        if combined >= 0.35 {
            ranked.push((
                combined,
                localized_for_query(el, &req.target, frame),
                ocr_score,
            ));
        }
    }

    let has_dialog_cand = ranked.iter().any(|(_, e, _)| {
        e.region
            .as_deref()
            .is_some_and(|r| r.starts_with("dialog@"))
    });
    if has_dialog_cand {
        for (score, e, _) in &mut ranked {
            if e.region
                .as_deref()
                .is_some_and(|r| r.starts_with("dialog@"))
            {
                *score = (*score + 0.08).clamp(0.0, 1.0);
            } else {
                *score = (*score * 0.82).clamp(0.0, 1.0);
            }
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

/// OCR often reads a row of separate controls as one line ("new | past | comments | submit",
/// "SIGN UP | LOG IN"). When the query is a small part of such a line, returns a copy whose box
/// covers just the matched words, so the safe point lands on them rather than mid-row.
/// Character positions are mapped to x proportionally, which is close enough for UI fonts.
fn localized_for_query(
    el: &UiElement,
    query: &str,
    frame: Option<sight_core::RawFrameView<'_>>,
) -> UiElement {
    let mut out = el.clone();
    if let Some(sub) = matched_text_subbox(el, query, frame) {
        out.bounds = sub;
        out.safe_point = None;
        out.calibrated = None;
    }
    out
}

fn matched_text_subbox(
    el: &UiElement,
    query: &str,
    frame: Option<sight_core::RawFrameView<'_>>,
) -> Option<BoundingBox> {
    if matches!(
        el.role,
        ElementRole::Icon
            | ElementRole::TextBox
            | ElementRole::Checkbox
            | ElementRole::Radio
            | ElementRole::Toggle
            | ElementRole::Slider
    ) {
        return None;
    }
    let label = el.label.as_deref()?;
    let b = el.bounds;
    // Single text line only: a wide, short box (relaxed when '|' delimiters are present).
    let min_aspect = if label.contains('|') { 2.0 } else { 3.0 };
    if b.height <= 0.0 || b.width / b.height < min_aspect {
        return None;
    }
    // Normalize like the matcher (lowercase alphanumerics, single spaces) and remember which
    // original character each normalized character came from.
    let chars: Vec<char> = label.chars().collect();
    let mut norm: Vec<char> = Vec::with_capacity(chars.len());
    let mut origin: Vec<usize> = Vec::with_capacity(chars.len());
    let mut last_space = true;
    for (i, ch) in chars.iter().enumerate() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                norm.push(lc);
                origin.push(i);
            }
            last_space = false;
        } else if !last_space {
            norm.push(' ');
            origin.push(i);
            last_space = true;
        }
    }
    while norm.last() == Some(&' ') {
        norm.pop();
        origin.pop();
    }
    let q: Vec<char> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .chars()
        .collect();
    if q.is_empty() || norm.len() < q.len() * 2 {
        // The query is most of the line already; nothing to narrow.
        return None;
    }
    // First whole-word occurrence of the query in the line.
    let pos = (0..=norm.len() - q.len()).find(|&p| {
        norm[p..p + q.len()] == q[..]
            && (p == 0 || norm[p - 1] == ' ')
            && (p + q.len() == norm.len() || norm[p + q.len()] == ' ')
    })?;
    // A second whole-word occurrence means the line itself is ambiguous; leave it alone.
    let again = (pos + 1..=norm.len() - q.len()).any(|p| {
        norm[p..p + q.len()] == q[..]
            && (p == 0 || norm[p - 1] == ' ')
            && (p + q.len() == norm.len() || norm[p + q.len()] == ' ')
    });
    if again {
        return None;
    }
    let first_char = origin[pos];
    let last_char = origin[pos + q.len() - 1];

    // Best case: the pixels show one ink run per word. Then the matched words map straight
    // onto their runs, wherever the font puts them.
    if let Some(frame) = frame {
        let words = word_char_ranges(&chars);
        let runs = ink_runs(frame, &b);
        if words.len() >= 2 && runs.len() >= 2 {
            let w0 = words
                .iter()
                .position(|&(s, e)| first_char >= s && first_char < e)?;
            let w1 = words
                .iter()
                .position(|&(s, e)| last_char >= s && last_char < e)?;
            let map = align_words_to_runs(&chars, &words, &runs);
            if let (Some(r0), Some(r1)) = (map[w0], map[w1]) {
                let pad = (b.height * 0.15).max(1.0);
                let x0 = (runs[r0].0 - pad).max(b.x);
                let x1 = (runs[r1].1 + pad).min(b.right());
                return BoundingBox::new(x0, b.y, (x1 - x0).max(2.0), b.height).ok();
            }
        }
    }

    // Otherwise estimate by typical glyph width rather than character count: "|", "i" and
    // spaces are narrow, capitals and "m"/"w" wide.
    let widths: Vec<f32> = chars.iter().map(|&c| glyph_width(c)).collect();
    let total: f32 = widths.iter().sum::<f32>().max(1e-3);
    let start: f32 = widths[..first_char].iter().sum();
    let end: f32 = widths[..=last_char].iter().sum();
    let unit = b.width / total;
    let x0 = (b.x + start * unit - 0.3 * unit).max(b.x);
    let x1 = (b.x + end * unit + 0.3 * unit).min(b.right());
    BoundingBox::new(x0, b.y, (x1 - x0).max(2.0), b.height).ok()
}

/// Character ranges `[start, end)` of the whitespace-separated words of a label.
fn word_char_ranges(chars: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in chars.iter().enumerate() {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(i),
            (true, Some(s)) => {
                out.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((s, chars.len()));
    }
    out
}

/// Horizontal runs of "ink" (pixels that differ from the line's background) in a text box,
/// as `[x0, x1)` frame coordinates. Gaps narrower than a fraction of the text height are
/// letter spacing and are bridged, so each run is roughly one word.
fn ink_runs(frame: sight_core::RawFrameView<'_>, b: &BoundingBox) -> Vec<(f32, f32)> {
    let Some(b) = b.clamp_to_frame(frame.width, frame.height) else {
        return Vec::new();
    };
    let x0 = b.x.floor() as u32;
    let x1 = (b.right().ceil() as u32).min(frame.width);
    let y0 = b.y.floor() as u32;
    let y1 = (b.bottom().ceil() as u32).min(frame.height);
    if x1 <= x0 + 2 || y1 <= y0 + 2 {
        return Vec::new();
    }
    // Background: median luma of the box's top and bottom rows.
    let mut border: Vec<f32> = Vec::with_capacity(2 * (x1 - x0) as usize);
    for x in x0..x1 {
        border.push(frame.luma_at(x, y0));
        border.push(frame.luma_at(x, y1 - 1));
    }
    border.sort_by(|a, c| a.total_cmp(c));
    let bg = border[border.len() / 2];
    let ink: Vec<bool> = (x0..x1)
        .map(|x| (y0 + 1..y1 - 1).any(|y| (frame.luma_at(x, y) - bg).abs() > 45.0))
        .collect();
    let bridge = ((y1 - y0) as f32 * 0.22).max(2.0) as usize;
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i < ink.len() {
        if !ink[i] {
            i += 1;
            continue;
        }
        let start = i;
        while i < ink.len() && ink[i] {
            i += 1;
        }
        match runs.last_mut() {
            Some(last) if start - last.1 <= bridge => last.1 = i,
            _ => runs.push((start, i)),
        }
    }
    runs.into_iter()
        .map(|(s, e)| (x0 as f32 + s as f32, x0 as f32 + e as f32))
        .collect()
}

/// Matches each OCR word to an ink run, in order. OCR may add or drop words (a misread "|", a
/// logo read as a letter), so this is a monotone alignment on relative position: words are
/// placed by estimated glyph width along the text, runs by where their ink is, and either side
/// may skip entries. Returns, per word, the index of its run.
fn align_words_to_runs(
    chars: &[char],
    words: &[(usize, usize)],
    runs: &[(f32, f32)],
) -> Vec<Option<usize>> {
    let n = words.len();
    let m = runs.len();
    let widths: Vec<f32> = chars.iter().map(|&c| glyph_width(c)).collect();
    let text_start: f32 = widths[..words[0].0].iter().sum();
    let text_end: f32 = widths[..words[n - 1].1].iter().sum();
    let text_len = (text_end - text_start).max(1e-3);
    let word_center: Vec<f32> = words
        .iter()
        .map(|&(s, e)| {
            let a: f32 = widths[..s].iter().sum();
            let b: f32 = widths[..e].iter().sum();
            ((a + b) / 2.0 - text_start) / text_len
        })
        .collect();
    let ink_start = runs[0].0;
    let ink_len = (runs[m - 1].1 - ink_start).max(1e-3);
    let run_center: Vec<f32> = runs
        .iter()
        .map(|&(a, b)| ((a + b) / 2.0 - ink_start) / ink_len)
        .collect();

    const SKIP: f32 = 0.06;
    let mut cost = vec![vec![f32::INFINITY; m + 1]; n + 1];
    let mut step = vec![vec![0u8; m + 1]; n + 1]; // 1 = match, 2 = skip word, 3 = skip run
    cost[0][0] = 0.0;
    for i in 0..=n {
        for j in 0..=m {
            let here = cost[i][j];
            if !here.is_finite() {
                continue;
            }
            if i < n && j < m {
                let c = here + (word_center[i] - run_center[j]).abs();
                if c < cost[i + 1][j + 1] {
                    cost[i + 1][j + 1] = c;
                    step[i + 1][j + 1] = 1;
                }
            }
            if i < n && here + SKIP < cost[i + 1][j] {
                cost[i + 1][j] = here + SKIP;
                step[i + 1][j] = 2;
            }
            if j < m && here + SKIP < cost[i][j + 1] {
                cost[i][j + 1] = here + SKIP;
                step[i][j + 1] = 3;
            }
        }
    }
    let mut map = vec![None; n];
    let (mut i, mut j) = (n, m);
    while i > 0 || j > 0 {
        match step[i][j] {
            1 => {
                map[i - 1] = Some(j - 1);
                i -= 1;
                j -= 1;
            }
            2 => i -= 1,
            3 => j -= 1,
            _ => break,
        }
    }
    map
}

/// Rough relative advance width of a character in common UI fonts (lowercase "n" = 1.0).
fn glyph_width(c: char) -> f32 {
    match c {
        'i' | 'l' | 'j' | '|' | '!' | '.' | ',' | ':' | ';' | '\'' | 'I' | '1' => 0.45,
        ' ' => 0.55,
        'f' | 't' | 'r' => 0.65,
        'm' | 'w' | 'M' | 'W' => 1.45,
        c if c.is_uppercase() => 1.2,
        c if c.is_ascii_digit() => 1.0,
        _ => 1.0,
    }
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

/// Parts of the scene element that is the same thing as `bounds` (IoU >= 0.5), if any.
fn parts_from_scene(bounds: &BoundingBox, scene: &[UiElement]) -> Vec<sight_core::ElementPart> {
    scene
        .iter()
        .filter(|el| !el.parts.is_empty())
        .map(|el| (el.bounds.iou(bounds), el))
        .filter(|(iou, _)| *iou >= 0.5)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, el)| el.parts.clone())
        .unwrap_or_default()
}

/// Maps the element's safe point and bounds through the calibration homography, if any.
fn calibrate_element(el: &mut UiElement, homography: Option<&Homography3x3>) {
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

        calibrate_element(&mut el, homography);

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
    frame: &RawFrame,
    health: FrameHealth,
    elements: Vec<UiElement>,
    dirty_regions: Vec<BoundingBox>,
    timestamp_ms: u64,
    frame_hash: u64,
) -> Result<ObservationEnvelope, CoreError> {
    let prev_seq = state.store.sequence();
    let epoch = state.store.epoch();
    state.prev_observation = state.store.latest().cloned();
    let envelope = state.store.publish_with_frame(
        frame.width,
        frame.height,
        health,
        elements,
        dirty_regions,
        timestamp_ms,
        Some(frame.as_view()),
    )?;
    state.published_frame_hash = frame_hash;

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
    match serde_json::from_str::<Vec<MemoryEntry>>(&data) {
        Ok(entries) => Some(entries),
        Err(err) => {
            // Don't let the next save overwrite what was taught: set the bad file aside.
            let backup = path.with_extension(format!("corrupt-{}.json", now_epoch_ms()));
            let moved = std::fs::rename(path, &backup).is_ok();
            eprintln!(
                "warning: could not parse icon memory {}: {err}. {}",
                path.display(),
                if moved {
                    format!("Moved it to {} and starting empty.", backup.display())
                } else {
                    String::from("Starting empty.")
                }
            );
            None
        }
    }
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
    // Write a temp file next to the target, flush it to disk, then rename over the target, so
    // a crash mid-write leaves the old file intact instead of a truncated one.
    let tmp = path.with_extension("json.tmp");
    let written = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.sync_all()?;
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    std::fs::rename(&tmp, path).is_ok()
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
    state.t1_scene = None;
    state.tile_gate.reset();
    let _ = state.store.advance_epoch()?;
    state.last_tier_used = None;
    state.last_latency_us = None;
    Ok(())
}

/// Hashes every pixel. Sampling (as before) missed small changes such as a button's label.
/// Processes 8 bytes per step, so a 1080p frame takes about a millisecond.
fn hash_frame(frame: &RawFrame) -> u64 {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut h: u64 = (u64::from(frame.width) << 32) ^ u64::from(frame.height) ^ K;
    let (chunks, tail) = frame.rgba.as_chunks::<8>();
    for c in chunks {
        h = (h.rotate_left(5) ^ u64::from_le_bytes(*c)).wrapping_mul(K);
    }
    for &b in tail {
        h = (h.rotate_left(5) ^ u64::from(b)).wrapping_mul(K);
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
    BoundingBox::new(
        min_x,
        min_y,
        (max_x - min_x).max(0.01),
        (max_y - min_y).max(0.01),
    )
    .ok()
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
