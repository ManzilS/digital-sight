pub mod cost;
mod detector;
mod fallback;
mod icon_names;
mod incremental;
mod links;
mod ocr;
mod ort_backend;
mod rects;
mod tickbox;

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sight_core::{BoundingBox, QueryRequest, RawFrame, UiElement};

use crate::detector::OnnxUiDetector;
use crate::fallback::analyze_structural_and_fuse;
use crate::ocr::OnnxOcrEngine;

pub use crate::ocr::{render_text_5x7, set_rec_dump_tag, TextSpan};

/// Raw Tier 1 outputs (UI detections and recognized text lines) of one whole frame, kept so
/// the next frame only re-reads what changed. Fusing them gives the frame's elements.
#[derive(Clone)]
pub struct Tier1Scene {
    frame: Arc<RawFrame>,
    detections: Vec<crate::detector::RawDetection>,
    spans: Vec<TextSpan>,
}

impl Tier1Scene {
    /// The frame these outputs describe.
    pub fn frame(&self) -> &Arc<RawFrame> {
        &self.frame
    }
}

/// How [`Tier1Engine::analyze_scene`] produced a frame's elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneMode {
    /// Every model ran on the whole frame.
    Full,
    /// The models ran only on the changed regions; the rest came from the previous scene.
    Incremental,
    /// No pixel changed: the previous scene's outputs were fused again.
    Unchanged,
}

/// What [`Tier1Engine::analyze_scene`] did for one frame.
#[derive(Debug, Clone)]
pub struct SceneStats {
    pub mode: SceneMode,
    /// Share of the frame's 16x16 tiles that differ from the previous scene's frame (1.0
    /// without a usable previous scene).
    pub changed_fraction: f32,
    /// Share of the frame the text detector re-read (1.0 for a full run).
    pub processed_fraction: f32,
    /// Changed boxes (tile-aligned).
    pub dirty: Vec<BoundingBox>,
    /// Re-read regions (the changed boxes grown over the text and controls they touch).
    pub regions: Vec<BoundingBox>,
    /// UI detector windows run (0 when it saw the whole frame, with its own tiling).
    pub detector_windows: usize,
    /// Model work, as counted by [`cost`] around this call (global counters: valid when
    /// frames are analyzed one at a time).
    pub work: cost::CostCounters,
    /// Text lines answered from the recognition cache during this call.
    pub rec_cache_hits: u64,
    /// FLOPs this call would take if each model ran on inputs exactly the size of the
    /// re-read regions (at the scale the full frame uses) instead of its fixed input sizes:
    /// what fully convolutional, dynamic-shape exports would cost. Equals `work` for full
    /// runs and is 0 for unchanged frames.
    pub exact_size_flops: f64,
    /// Row offset of a scroll the previous outputs were moved by, if one was found.
    pub scroll_dy: Option<i32>,
}

/// Scroll compensation is tried when at least this share of tiles changed.
const SCROLL_MIN_CHANGED: f32 = 0.05;

fn scroll_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("SIGHT_SCROLL").is_ok_and(|v| v == "0"))
}

/// Text lines answered from the recognition cache so far (cumulative, process-wide).
pub fn rec_cache_hits() -> u64 {
    crate::ocr::REC_CACHE_HITS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Above this share of changed tiles (or of re-read area) a frame is analyzed in full: the
/// regions then cover most of the frame and cost about as much as a full run. Override with
/// `SIGHT_INCREMENTAL_MAX` (0.0..=1.0). Incremental analysis is enabled by default unless
/// `SIGHT_INCREMENTAL=0` or `SIGHT_INCREMENTAL=off`.
pub const DEFAULT_MAX_INCREMENTAL_FRACTION: f32 = 0.35;

fn incremental_limit() -> Option<f32> {
    static LIMIT: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        if std::env::var("SIGHT_INCREMENTAL").is_ok_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "off" | "false"
            )
        }) {
            return None;
        }
        Some(
            std::env::var("SIGHT_INCREMENTAL_MAX")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|v| (0.0..=1.0).contains(v))
                .unwrap_or(DEFAULT_MAX_INCREMENTAL_FRACTION),
        )
    })
}

#[derive(Debug)]
pub enum Tier1Error {
    InvalidConfig(String),
    ModelLoad(String),
    Inference(String),
    InvalidFrame(String),
}

impl fmt::Display for Tier1Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(msg) => write!(f, "invalid Tier 1 configuration: {msg}"),
            Self::ModelLoad(msg) => write!(f, "Tier 1 model load failed: {msg}"),
            Self::Inference(msg) => write!(f, "Tier 1 inference failed: {msg}"),
            Self::InvalidFrame(msg) => write!(f, "invalid frame for Tier 1 analysis: {msg}"),
        }
    }
}

impl std::error::Error for Tier1Error {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tier1Config {
    pub models_dir: PathBuf,
    pub confidence_threshold: f32,
    pub iou_threshold: f32,
}

impl Default for Tier1Config {
    fn default() -> Self {
        Self {
            models_dir: PathBuf::from("./models"),
            confidence_threshold: 0.22,
            iou_threshold: 0.45,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tier1Status {
    pub detector_onnx_loaded: bool,
    pub ocr_onnx_loaded: bool,
    pub backend_name: String,
    /// Execution provider each loaded model actually runs on ("directml" or "cpu"). A model
    /// DirectML can't initialize falls back to CPU, so these can differ.
    #[serde(default)]
    pub detector_provider: Option<String>,
    #[serde(default)]
    pub ocr_det_provider: Option<String>,
    #[serde(default)]
    pub ocr_rec_provider: Option<String>,
}

pub struct Tier1Engine {
    detector: Option<OnnxUiDetector>,
    ocr: Option<OnnxOcrEngine>,
}

impl Tier1Engine {
    pub fn new(config: Tier1Config) -> Result<Self, Tier1Error> {
        if !config.confidence_threshold.is_finite()
            || !(0.0..=1.0).contains(&config.confidence_threshold)
        {
            return Err(Tier1Error::InvalidConfig(
                "confidence_threshold must be in 0.0..=1.0".to_string(),
            ));
        }
        if !config.iou_threshold.is_finite() || !(0.05..=0.95).contains(&config.iou_threshold) {
            return Err(Tier1Error::InvalidConfig(
                "iou_threshold must be in 0.05..=0.95".to_string(),
            ));
        }

        let det_path = config.models_dir.join("ui_yolov8n.onnx");
        let detector = if det_path.exists() {
            Some(OnnxUiDetector::load(
                &det_path,
                config.confidence_threshold,
                config.iou_threshold,
            )?)
        } else {
            None
        };

        let ocr_det_path = config.models_dir.join("ppocr_det.onnx");
        let ocr_rec_path = config.models_dir.join("ppocr_rec.onnx");
        let ocr_keys_path = config.models_dir.join("ppocr_keys.txt");
        let ocr = if ocr_rec_path.exists() {
            Some(OnnxOcrEngine::load(
                ocr_det_path.exists().then_some(ocr_det_path.as_path()),
                &ocr_rec_path,
                ocr_keys_path.exists().then_some(ocr_keys_path.as_path()),
            )?)
        } else {
            None
        };

        Ok(Self { detector, ocr })
    }

    /// Compiles the GPU kernels for every input shape Tier 1 uses, so the first queries don't
    /// pay for it (about 0.4 s per shape on DirectML). Blocking; run it on a spare thread.
    pub fn warm_up(&self) {
        let started = std::time::Instant::now();
        std::thread::scope(|scope| {
            if let Some(det) = &self.detector {
                scope.spawn(|| det.warm_up());
            }
            if let Some(ocr) = &self.ocr {
                ocr.warm_up();
            }
        });
        profile("warm-up", started, "");
    }

    /// Runs Tier 1 once on a blank frame of this size, so the input shapes that depend on the
    /// frame's size (the text detector's) are built before the first real frame of that size.
    /// Blocking, like `warm_up`.
    pub fn warm_up_frame_size(&self, width: u32, height: u32) {
        if width == 0 || height == 0 || (self.detector.is_none() && self.ocr.is_none()) {
            return;
        }
        let started = std::time::Instant::now();
        let frame = RawFrame::solid(width, height, [255, 255, 255, 255], 0);
        let _ = self.analyze_rois(&frame, &[], None);
        profile("warm-size", started, format_args!("{width}x{height}"));
    }

    pub fn status(&self) -> Tier1Status {
        let detector_onnx_loaded = self.detector.is_some();
        let ocr_onnx_loaded = self.ocr.is_some();
        let det_ep = self.detector.as_ref().map(|d| d.provider_name());
        let (ocr_det_ep, ocr_rec_ep) = self
            .ocr
            .as_ref()
            .map_or((None, None), |o| o.provider_names());
        let loaded: Vec<&str> = [det_ep, ocr_det_ep, ocr_rec_ep]
            .into_iter()
            .flatten()
            .collect();
        let ep_tag = if !loaded.is_empty() && loaded.iter().all(|&p| p == "directml") {
            "ort-directml"
        } else if loaded.contains(&"directml") {
            "ort-directml+cpu"
        } else {
            "ort-cpu"
        };

        let backend_name = match (detector_onnx_loaded, ocr_onnx_loaded) {
            (true, true) => format!("{ep_tag}(omniparser-yolov8+ppocr-v4)"),
            (true, false) => format!("{ep_tag}(omniparser-yolov8)+builtin-glyph-ocr"),
            (false, true) => format!("builtin-structural+{ep_tag}(ppocr-v4)"),
            (false, false) => "builtin-structural+glyph-ocr".to_string(),
        };

        Tier1Status {
            detector_onnx_loaded,
            ocr_onnx_loaded,
            backend_name,
            detector_provider: det_ep.map(String::from),
            ocr_det_provider: ocr_det_ep.map(String::from),
            ocr_rec_provider: ocr_rec_ep.map(String::from),
        }
    }

    /// Text-line boxes from the DBNet detector alone, or `None` when it is not loaded.
    /// Used to evaluate the classical detector (`sight_core::find_text_lines`) against it.
    pub fn dbnet_text_boxes(
        &self,
        frame: &RawFrame,
        roi: BoundingBox,
    ) -> Result<Option<Vec<BoundingBox>>, Tier1Error> {
        match &self.ocr {
            Some(ocr) => ocr.detect_boxes_dbnet(frame.as_view(), roi),
            None => Ok(None),
        }
    }

    pub fn analyze_rois(
        &self,
        frame: &RawFrame,
        rois: &[BoundingBox],
        query: Option<&QueryRequest>,
    ) -> Result<Vec<UiElement>, Tier1Error> {
        let view = frame.as_view();
        validate_input(frame, query)?;
        let search_rois = crate::fallback::search_regions(view, rois);
        let (onnx_detections, spans) = self.run_models(view, rois, &search_rois)?;
        Ok(self.fuse(view, rois, onnx_detections, spans, query))
    }

    /// Analyzes a whole frame, re-reading only what changed since `prev` (see
    /// [`Tier1Scene`]). Falls back to a full run when there is no previous scene of the same
    /// size, or when the change covers more than [`DEFAULT_MAX_INCREMENTAL_FRACTION`] of the
    /// frame. Returns the frame's elements, its scene for the next call, and what was done.
    pub fn analyze_scene(
        &self,
        frame: &Arc<RawFrame>,
        prev: Option<&Tier1Scene>,
        query: Option<&QueryRequest>,
    ) -> Result<(Vec<UiElement>, Tier1Scene, SceneStats), Tier1Error> {
        validate_input(frame, query)?;
        let before = cost::snapshot();
        let hits_before = rec_cache_hits();
        let view = frame.as_view();
        let (w, h) = (frame.width, frame.height);
        let frame_area = w as f32 * h as f32;

        let mut diff = prev.and_then(|p| {
            crate::incremental::changed_regions(p.frame(), frame).map(|(d, f)| (p, d, f))
        });
        let limit = incremental_limit();

        // A scrolled list or page: move the previous outputs with the content, so only the
        // rows scrolled into view (and whatever else changed) are re-read.
        let mut scrolled: Option<Tier1Scene> = None;
        let mut scroll_dy = None;
        if let (Some((p, d, f)), Some(_)) = (&diff, limit) {
            if *f >= SCROLL_MIN_CHANGED && scroll_enabled() {
                if let Some(mut s) = crate::incremental::detect_scroll(p.frame(), frame, d) {
                    let moved = crate::incremental::scrolled_frame(p.frame(), frame, &mut s);
                    if let Some((d2, f2)) = crate::incremental::changed_regions(&moved, frame) {
                        if f2 < *f * 0.7 {
                            let detections = p
                                .detections
                                .iter()
                                .filter_map(|det| {
                                    let mut det = det.clone();
                                    det.bounds = crate::incremental::scroll_box(&det.bounds, &s)?;
                                    Some(det)
                                })
                                .collect();
                            let spans = p
                                .spans
                                .iter()
                                .filter_map(|sp| {
                                    let mut sp = sp.clone();
                                    sp.bounds = crate::incremental::scroll_box(&sp.bounds, &s)?;
                                    Some(sp)
                                })
                                .collect();
                            scrolled = Some(Tier1Scene {
                                frame: Arc::new(moved),
                                detections,
                                spans,
                            });
                            scroll_dy = Some(s.dy);
                            diff = diff.map(|(p, _, _)| (p, d2, f2));
                        }
                    }
                }
            }
        }
        let diff = match (&scrolled, diff) {
            (Some(sc), Some((_, d, f))) => Some((sc, d, f)),
            (_, other) => other,
        };

        let full = |changed_fraction: f32| -> Result<_, Tier1Error> {
            let search = crate::fallback::search_regions(view, &[]);
            let (dets, spans) = self.run_models(view, &[], &search)?;
            let scene = Tier1Scene {
                frame: Arc::clone(frame),
                detections: dets.clone(),
                spans: spans.clone(),
            };
            let elements = self.fuse(view, &[], dets, spans, query);
            let whole: Vec<BoundingBox> = BoundingBox::new(0.0, 0.0, w as f32, h as f32)
                .into_iter()
                .collect();
            let stats = SceneStats {
                mode: SceneMode::Full,
                changed_fraction,
                processed_fraction: 1.0,
                dirty: whole.clone(),
                regions: whole,
                detector_windows: 0,
                work: cost::snapshot().since(&before),
                rec_cache_hits: rec_cache_hits() - hits_before,
                exact_size_flops: 0.0,
                scroll_dy: None,
            };
            let mut stats = stats;
            stats.exact_size_flops = stats.work.total_flops as f64;
            Ok((elements, scene, stats))
        };

        let (prev, dirty, changed_fraction, limit) = match (diff, limit) {
            (Some((p, d, f)), Some(limit)) if f <= limit => (p, d, f, limit),
            (Some((_, _, f)), _) => return full(f),
            (None, _) => return full(1.0),
        };
        if dirty.is_empty() {
            let scene = Tier1Scene {
                frame: Arc::clone(frame),
                detections: prev.detections.clone(),
                spans: prev.spans.clone(),
            };
            let elements = self.fuse(
                view,
                &[],
                scene.detections.clone(),
                scene.spans.clone(),
                query,
            );
            let stats = SceneStats {
                mode: SceneMode::Unchanged,
                changed_fraction: 0.0,
                processed_fraction: 0.0,
                dirty,
                regions: Vec::new(),
                detector_windows: 0,
                work: cost::snapshot().since(&before),
                rec_cache_hits: rec_cache_hits() - hits_before,
                exact_size_flops: 0.0,
                scroll_dy: None,
            };
            return Ok((elements, scene, stats));
        }

        let cached_lines: Vec<BoundingBox> = prev.spans.iter().map(|s| s.bounds).collect();
        let cached_controls: Vec<BoundingBox> = prev.detections.iter().map(|d| d.bounds).collect();
        let regions = crate::incremental::plan_regions(
            &dirty,
            &cached_lines,
            &cached_controls,
            scroll_dy.map(|_| crate::incremental::MIN_SCROLLED_CONTROL_SHARE),
            w,
            h,
        );
        let processed_fraction = crate::incremental::total_area(&regions) / frame_area;
        if processed_fraction > limit {
            return full(changed_fraction);
        }

        // The text reader re-reads the regions only. The UI detector sees the whole frame: cut
        // out of its card, plain text looks like a button, so a list sorted in place lost its
        // rows. `SIGHT_DET_CROPS=1` gives it the regions only: packed into mosaics (one
        // fixed-size run for many small regions), or, for a region too large for one and for
        // every region with `SIGHT_MOSAIC=0`, windows of the frame.
        let whole_frame = !detector_crops();
        let (mosaics, big_regions) = if self.detector.is_none() || whole_frame {
            (Vec::new(), Vec::new())
        } else if mosaic_enabled() {
            crate::incremental::plan_mosaics(frame, &regions)
        } else {
            (Vec::new(), regions.clone())
        };
        let mut windows: Vec<BoundingBox> = Vec::new();
        for r in &big_regions {
            for win in crate::incremental::detector_windows(r, w, h) {
                if !windows.iter().any(|a| a.iou(&win) > 0.95) {
                    windows.push(win);
                }
            }
        }
        let t = std::time::Instant::now();
        let (det_result, spans) = std::thread::scope(|scope| {
            let ocr_job = scope
                .spawn(|| crate::fallback::collect_text_spans(view, &regions, self.ocr.as_ref()));
            let det = match &self.detector {
                Some(_) if whole_frame => self.run_detector(view, &[]),
                Some(d) => (|| {
                    let mut all = d.detect_windows(view, &windows)?;
                    let mut packed = Vec::new();
                    for m in &mosaics {
                        let cv = m.canvas.as_view();
                        let whole = BoundingBox::new(0.0, 0.0, cv.width as f32, cv.height as f32)
                            .map_err(|e| Tier1Error::InvalidFrame(e.to_string()))?;
                        packed.extend(m.map_back(d.detect_windows(cv, &[whole])?));
                    }
                    // Overlapping pieces of a split region see the same control twice.
                    all.extend(crate::detector::merge_sahi_detections(
                        packed,
                        Tier1Config::default().iou_threshold,
                    ));
                    Ok(all)
                })(),
                None => Ok(Vec::new()),
            };
            (det, ocr_job.join().unwrap_or_default())
        });
        let fresh_dets = det_result?;
        let detections = if whole_frame {
            fresh_dets
        } else {
            crate::incremental::merge_detections(&prev.detections, fresh_dets, &dirty, &regions)
        };
        let spans = crate::incremental::merge_spans(&prev.spans, spans, &dirty, w, h);
        let scene = Tier1Scene {
            frame: Arc::clone(frame),
            detections: detections.clone(),
            spans: spans.clone(),
        };
        let elements = self.fuse(view, &[], detections, spans, query);
        profile(
            "incremental",
            t,
            format_args!(
                "changed={:.1}% read={:.1}% regions={} windows={}",
                changed_fraction * 100.0,
                processed_fraction * 100.0,
                regions.len(),
                windows.len() + mosaics.len()
            ),
        );
        let stats = SceneStats {
            mode: SceneMode::Incremental,
            changed_fraction,
            processed_fraction,
            dirty,
            regions,
            detector_windows: windows.len() + mosaics.len(),
            work: cost::snapshot().since(&before),
            rec_cache_hits: rec_cache_hits() - hits_before,
            exact_size_flops: 0.0,
            scroll_dy,
        };
        let mut stats = stats;
        stats.exact_size_flops = crate::incremental::exact_size_flops(
            &stats.regions,
            w,
            h,
            self.detector.is_some(),
            &stats.work,
        );
        Ok((elements, scene, stats))
    }

    /// Runs the UI detector and the text reader. They don't depend on each other, and they
    /// usually run on different devices (detector on CPU, OCR on the GPU, or both queued on
    /// the GPU), so they run at the same time.
    fn run_models(
        &self,
        view: sight_core::RawFrameView<'_>,
        rois: &[BoundingBox],
        search_rois: &[BoundingBox],
    ) -> Result<(Vec<crate::detector::RawDetection>, Vec<TextSpan>), Tier1Error> {
        let (det_result, spans) = std::thread::scope(|scope| {
            let ocr_job = scope.spawn(|| {
                let t = std::time::Instant::now();
                let spans =
                    crate::fallback::collect_text_spans(view, search_rois, self.ocr.as_ref());
                profile("ocr-total", t, format_args!("spans={}", spans.len()));
                spans
            });
            let det = self.run_detector(view, rois);
            let spans = ocr_job.join().unwrap_or_default();
            (det, spans)
        });
        Ok((det_result?, spans))
    }

    fn fuse(
        &self,
        view: sight_core::RawFrameView<'_>,
        rois: &[BoundingBox],
        detections: Vec<crate::detector::RawDetection>,
        spans: Vec<TextSpan>,
        query: Option<&QueryRequest>,
    ) -> Vec<UiElement> {
        let t_fuse = std::time::Instant::now();
        let out = analyze_structural_and_fuse(
            view,
            rois,
            detections,
            self.ocr.as_ref(),
            query,
            Some(spans),
        );
        profile("fuse", t_fuse, format_args!("elements={}", out.len()));
        out
    }

    fn run_detector(
        &self,
        view: sight_core::RawFrameView<'_>,
        rois: &[BoundingBox],
    ) -> Result<Vec<crate::detector::RawDetection>, Tier1Error> {
        let t = std::time::Instant::now();
        let mut onnx_detections = Vec::new();
        if let Some(detector) = &self.detector {
            let regions: Vec<BoundingBox> = if rois.is_empty() {
                BoundingBox::new(0.0, 0.0, view.width as f32, view.height as f32)
                    .into_iter()
                    .collect()
            } else {
                rois.to_vec()
            };
            for roi in regions {
                let mut dets = detector.detect_roi(view, roi)?;
                onnx_detections.append(&mut dets);
            }
            if regions_exceed_one(rois) {
                onnx_detections = crate::detector::merge_sahi_detections(onnx_detections, 0.45);
            }
        }
        profile(
            "detector",
            t,
            format_args!(
                "{}x{} rois={} dets={}",
                view.width,
                view.height,
                rois.len(),
                onnx_detections.len()
            ),
        );
        Ok(onnx_detections)
    }
}

/// Diagnostic: how the change between two frames looks to incremental analysis (changed
/// share, dirty boxes, detected scroll and the changed share left after compensating it).
#[doc(hidden)]
pub fn explain_change(prev: &RawFrame, cur: &RawFrame) -> String {
    let Some((dirty, f)) = crate::incremental::changed_regions(prev, cur) else {
        return String::from("size differs");
    };
    let mut out = format!("changed={:.1}% dirty={dirty:?}", f * 100.0);
    match crate::incremental::detect_scroll(prev, cur, &dirty) {
        Some(mut s) => {
            let moved = crate::incremental::scrolled_frame(prev, cur, &mut s);
            let left = crate::incremental::changed_regions(&moved, cur).map_or(1.0, |(_, f)| f);
            let n = s.moved_rows.iter().filter(|&&m| m).count();
            out += &format!(
                " scroll dy={} band={:?} moved_rows={n} left={:.1}%",
                s.dy,
                s.band,
                left * 100.0
            );
        }
        None => out += " no scroll",
    }
    out
}

fn detector_crops() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("SIGHT_DET_CROPS").is_ok_and(|v| v == "1"))
}

fn mosaic_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("SIGHT_MOSAIC").is_ok_and(|v| v == "0"))
}

fn validate_input(frame: &RawFrame, query: Option<&QueryRequest>) -> Result<(), Tier1Error> {
    if frame.width == 0 || frame.height == 0 {
        return Err(Tier1Error::InvalidFrame(
            "frame dimensions must be positive".to_string(),
        ));
    }
    if let Some(q) = query {
        q.validate()
            .map_err(|e| Tier1Error::InvalidConfig(e.to_string()))?;
    }
    Ok(())
}

/// Set `SIGHT_PROFILE=1` to print per-stage Tier 1 timings to stderr.
pub(crate) fn profile_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("SIGHT_PROFILE").is_some())
}

pub(crate) fn profile(stage: &str, started: std::time::Instant, detail: impl fmt::Display) {
    if profile_enabled() {
        eprintln!(
            "[t1] {stage:<10} {:>8.1} ms  {detail}",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
}

fn regions_exceed_one(rois: &[BoundingBox]) -> bool {
    rois.len() > 1
}

/// `SIGHT_TEXT_DET=classical` makes OCR find text lines with the classical detector
/// (`sight_core::find_text_lines`) instead of DBNet; the recognizer is unchanged.
pub(crate) fn classical_text_det() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("SIGHT_TEXT_DET").is_ok_and(|v| v.eq_ignore_ascii_case("classical"))
    })
}

/// The classical detector's text lines. `SIGHT_TL_<FIELD>=n` overrides a
/// `sight_core::TextLineConfig` field (for tuning against the bench).
pub(crate) fn classical_text_lines(
    frame: sight_core::RawFrameView<'_>,
    roi: BoundingBox,
) -> Vec<BoundingBox> {
    static CFG: std::sync::OnceLock<sight_core::TextLineConfig> = std::sync::OnceLock::new();
    let cfg = CFG.get_or_init(|| {
        let mut c = sight_core::TextLineConfig::default();
        let get = |k: &str| {
            std::env::var(format!("SIGHT_TL_{k}"))
                .ok()?
                .parse::<u16>()
                .ok()
        };
        macro_rules! knobs {
            ($($f:ident: $t:ty),*) => {$(
                if let Some(v) = get(&stringify!($f).to_ascii_uppercase()) {
                    c.$f = v as $t;
                }
            )*};
        }
        knobs!(edge_threshold: u8, wide_threshold: u8, max_run: u16, gap_num: u16,
               gap_abs: u16, gap_big_num: u16, single_min_aspect: u16, rescans: u16,
               out_h_num: u16, out_h_add: u16, pad_x: u16);
        c
    });
    sight_core::find_text_lines_with(frame, roi, cfg).0
}

#[cfg(test)]
mod tests {
    use super::*;
    use sight_core::{ElementRole, PartKind, TierLevel};

    fn draw_rect(frame: &mut RawFrame, x0: u32, y0: u32, w: u32, h: u32, color: [u8; 4]) {
        for y in y0..(y0 + h).min(frame.height) {
            for x in x0..(x0 + w).min(frame.width) {
                let idx = ((y as usize) * (frame.width as usize) + (x as usize)) * 4;
                frame.rgba[idx..idx + 4].copy_from_slice(&color);
            }
        }
    }

    fn draw_chrome_icon(frame: &mut RawFrame, x0: u32, y0: u32, size: u32) {
        let half = size / 2;
        for dy in 0..size {
            for dx in 0..size {
                let x = x0 + dx;
                let y = y0 + dy;
                if x >= frame.width || y >= frame.height {
                    continue;
                }
                let color =
                    if dx > size / 4 && dx < (3 * size) / 4 && dy > size / 4 && dy < (3 * size) / 4
                    {
                        [45, 130, 235, 255]
                    } else if dy < half {
                        [230, 65, 55, 255]
                    } else if dx < half {
                        [55, 175, 85, 255]
                    } else {
                        [245, 195, 45, 255]
                    };
                let idx = ((y as usize) * (frame.width as usize) + (x as usize)) * 4;
                frame.rgba[idx..idx + 4].copy_from_slice(&color);
            }
        }
    }

    #[test]
    fn engine_runs_offline_and_detects_labeled_buttons_and_icons() {
        let engine = Tier1Engine::new(Tier1Config {
            models_dir: PathBuf::from("./nonexistent-models-dir"),
            ..Tier1Config::default()
        })
        .unwrap();
        let status = engine.status();
        assert!(!status.detector_onnx_loaded);
        assert!(!status.ocr_onnx_loaded);
        assert!(status.backend_name.contains("builtin"));

        let mut frame = RawFrame::solid(420, 220, [242, 244, 248, 255], 100);

        draw_rect(&mut frame, 24, 30, 110, 38, [30, 110, 230, 255]);
        render_text_5x7(&mut frame, 52, 42, 2, "SAVE", [255, 255, 255, 255]);

        draw_rect(&mut frame, 160, 30, 128, 38, [90, 96, 108, 255]);
        render_text_5x7(&mut frame, 184, 42, 2, "CANCEL", [255, 255, 255, 255]);

        draw_chrome_icon(&mut frame, 50, 110, 44);
        render_text_5x7(&mut frame, 36, 160, 2, "CHROME", [20, 24, 30, 255]);

        let q_save = QueryRequest::new("Save", Some(ElementRole::Button), 0.75, 1).unwrap();
        let save_hits = engine.analyze_rois(&frame, &[], Some(&q_save)).unwrap();
        assert!(!save_hits.is_empty());
        let top = &save_hits[0];
        assert_eq!(top.provenance, TierLevel::T1Onnx);
        assert_eq!(top.label.as_deref(), Some("SAVE"));
        assert!(top.bounds.contains(75.0, 49.0));
        assert!(top.safe_point.is_some());
        assert!(top.confidence >= 0.85, "got {}", top.confidence);

        let q_chrome = QueryRequest::new("Chrome", Some(ElementRole::Icon), 0.75, 1).unwrap();
        let chrome_hits = engine.analyze_rois(&frame, &[], Some(&q_chrome)).unwrap();
        assert!(!chrome_hits.is_empty());
        let top_icon = &chrome_hits[0];
        assert_eq!(top_icon.role, ElementRole::Icon);
        assert_eq!(top_icon.label.as_deref(), Some("CHROME"));
        assert!(top_icon.bounds.contains(72.0, 132.0));
        assert!(top_icon.confidence >= 0.85, "got {}", top_icon.confidence);

        // The caption under the icon is kept as its own Text part, so an agent can click the
        // text itself (to rename a shortcut). Text inside a button is not a separate part.
        let icon_part = top_icon.part(PartKind::Icon).expect("icon part");
        assert!(icon_part.bounds.contains(72.0, 132.0));
        let text_part = top_icon.part(PartKind::Text).expect("text part");
        assert_eq!(text_part.label.as_deref(), Some("CHROME"));
        assert!(
            text_part.bounds.contains(70.0, 166.0),
            "{:?}",
            text_part.bounds
        );
        assert!(!text_part.bounds.contains(72.0, 132.0));
        assert!(top.parts.is_empty(), "{:?}", top.parts);

        let mut focused = top_icon.clone();
        assert!(focused.focus_part(PartKind::Text));
        assert_eq!(focused.bounds, text_part.bounds);
        assert!(focused.validate().is_ok());
    }

    #[test]
    fn bordered_white_button_returns_single_unambiguous_candidate() {
        let engine = Tier1Engine::new(Tier1Config {
            models_dir: PathBuf::from("./nonexistent-models-dir"),
            ..Tier1Config::default()
        })
        .unwrap();

        let mut frame = RawFrame::solid(320, 240, [238, 241, 246, 255], 100);
        draw_rect(&mut frame, 32, 48, 108, 42, [255, 255, 255, 255]);
        draw_rect(&mut frame, 32, 48, 108, 2, [35, 95, 215, 255]);
        draw_rect(&mut frame, 32, 88, 108, 2, [35, 95, 215, 255]);
        draw_rect(&mut frame, 32, 48, 2, 42, [35, 95, 215, 255]);
        draw_rect(&mut frame, 138, 48, 2, 42, [35, 95, 215, 255]);
        render_text_5x7(&mut frame, 60, 62, 2, "SAVE", [18, 22, 30, 255]);
        draw_chrome_icon(&mut frame, 24, 156, 40);

        let q = QueryRequest::new("SAVE", None, 0.45, 1).unwrap();
        let hits = engine.analyze_rois(&frame, &[], Some(&q)).unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].label.as_deref(), Some("SAVE"));
        assert!(hits[0].confidence >= 0.85, "got {}", hits[0].confidence);
        let save_count = hits
            .iter()
            .filter(|e| e.label.as_deref() == Some("SAVE"))
            .count();
        assert_eq!(
            save_count, 1,
            "expected 1 deduplicated SAVE candidate, got {hits:?}"
        );
    }

    #[test]
    fn tier1_engine_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Tier1Engine>();
    }
}
