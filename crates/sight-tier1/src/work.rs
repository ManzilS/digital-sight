//! Process-wide counters of how much model input Tier 1 processed, a proxy for compute on a
//! small device. Read a snapshot before and after a call and subtract; with several calls
//! running at once the difference includes all of them.

use std::sync::atomic::{AtomicU64, Ordering};

static DET_RUNS: AtomicU64 = AtomicU64::new(0);
static DET_CONTENT_PX: AtomicU64 = AtomicU64::new(0);
static TEXT_DET_RUNS: AtomicU64 = AtomicU64::new(0);
static TEXT_DET_PX: AtomicU64 = AtomicU64::new(0);
static TEXT_DET_CONTENT_PX: AtomicU64 = AtomicU64::new(0);
static REC_ITEMS: AtomicU64 = AtomicU64::new(0);
static REC_PX: AtomicU64 = AtomicU64::new(0);
static REC_CACHE_HITS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn add_detector_run(content_px: u64) {
    DET_RUNS.fetch_add(1, Ordering::Relaxed);
    DET_CONTENT_PX.fetch_add(content_px, Ordering::Relaxed);
}

pub(crate) fn add_text_detector_run(input_px: u64, content_px: u64) {
    TEXT_DET_RUNS.fetch_add(1, Ordering::Relaxed);
    TEXT_DET_PX.fetch_add(input_px, Ordering::Relaxed);
    TEXT_DET_CONTENT_PX.fetch_add(content_px, Ordering::Relaxed);
}

pub(crate) fn add_rec_item(content_px: u64) {
    REC_ITEMS.fetch_add(1, Ordering::Relaxed);
    REC_PX.fetch_add(content_px, Ordering::Relaxed);
}

pub(crate) fn add_rec_cache_hit() {
    REC_CACHE_HITS.fetch_add(1, Ordering::Relaxed);
}

/// Model work done so far (or between two snapshots, see [`WorkCounters::since`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkCounters {
    /// UI detector runs (each a fixed 640x640 input).
    pub detector_runs: u64,
    /// Frame pixels those runs covered, at model scale (letterbox padding excluded).
    pub detector_content_px: u64,
    /// Text detector runs.
    pub text_detector_runs: u64,
    /// Text detector input pixels as run (padded to the fixed input buckets).
    pub text_detector_px: u64,
    /// Text detector input pixels that hold frame content (what an exact-size run would cost).
    pub text_detector_content_px: u64,
    /// Text line crops sent to the recognizer.
    pub rec_items: u64,
    /// Recognizer input pixels of those crops (48 px high, width bucket padding excluded).
    pub rec_px: u64,
    /// Text line crops answered from the recognition cache instead.
    pub rec_cache_hits: u64,
}

impl WorkCounters {
    pub fn now() -> Self {
        Self {
            detector_runs: DET_RUNS.load(Ordering::Relaxed),
            detector_content_px: DET_CONTENT_PX.load(Ordering::Relaxed),
            text_detector_runs: TEXT_DET_RUNS.load(Ordering::Relaxed),
            text_detector_px: TEXT_DET_PX.load(Ordering::Relaxed),
            text_detector_content_px: TEXT_DET_CONTENT_PX.load(Ordering::Relaxed),
            rec_items: REC_ITEMS.load(Ordering::Relaxed),
            rec_px: REC_PX.load(Ordering::Relaxed),
            rec_cache_hits: REC_CACHE_HITS.load(Ordering::Relaxed),
        }
    }

    /// Work done between `earlier` and this snapshot.
    pub fn since(&self, earlier: &Self) -> Self {
        Self {
            detector_runs: self.detector_runs.saturating_sub(earlier.detector_runs),
            detector_content_px: self.detector_content_px.saturating_sub(earlier.detector_content_px),
            text_detector_runs: self.text_detector_runs.saturating_sub(earlier.text_detector_runs),
            text_detector_px: self.text_detector_px.saturating_sub(earlier.text_detector_px),
            text_detector_content_px: self
                .text_detector_content_px
                .saturating_sub(earlier.text_detector_content_px),
            rec_items: self.rec_items.saturating_sub(earlier.rec_items),
            rec_px: self.rec_px.saturating_sub(earlier.rec_px),
            rec_cache_hits: self.rec_cache_hits.saturating_sub(earlier.rec_cache_hits),
        }
    }

    /// Estimated multiply-adds x2 (FLOPs) of this work, from per-pixel costs of the models:
    /// YOLOv8n ~8.7 GFLOPs per 640x640 input, PP-OCRv4 mobile det ~2.2 kFLOPs per input pixel,
    /// PP-OCRv4 mobile rec ~0.6 GFLOPs per 48x320 crop. Rough, for comparing frames only.
    pub fn estimated_flops(&self, exact_size: bool) -> f64 {
        const YOLO_PER_RUN: f64 = 8.7e9;
        const YOLO_PER_PX: f64 = 8.7e9 / (640.0 * 640.0);
        const DET_PER_PX: f64 = 2.2e3;
        const REC_PER_PX: f64 = 0.6e9 / (48.0 * 320.0);
        let yolo = if exact_size {
            self.detector_content_px as f64 * YOLO_PER_PX
        } else {
            self.detector_runs as f64 * YOLO_PER_RUN
        };
        let det_px = if exact_size {
            self.text_detector_content_px
        } else {
            self.text_detector_px
        };
        yolo + det_px as f64 * DET_PER_PX + self.rec_px as f64 * REC_PER_PX
    }
}
