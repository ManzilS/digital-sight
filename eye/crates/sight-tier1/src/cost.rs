//! Work accounting: what every model invocation costs, summed per frame.
//!
//! `OrtSession::run_nchw` calls [`record`] with the model and input shape of each run; callers
//! (the bench) take a [`snapshot`] before and after a frame and subtract. Counters are global
//! and cumulative, so this works across threads; it assumes one frame is processed at a time
//! when the per-frame difference is read. Peaks are reset with [`reset_peaks`].
//!
//! FLOP constants were computed by `tools/model_cost.py` (ONNX graph walk with shapes from a
//! real ONNX Runtime run: FLOPs = 2 x MACs of Conv / ConvTranspose / MatMul / Gemm; other ops,
//! about 2% more, are not counted). The fits are exact (0.00% residual) over the sizes measured:
//!   * ui_yolov8n.onnx (actually OmniParser's YOLO11m icon detector, 20.06M params, fixed
//!     1x3x640x640): 67,764,684,800 FLOPs = 165,441.125 FLOPs/px.
//!   * ppocr_det.onnx (PP-OCRv4 det, 1.17M params, 1x3xHxW): 11,239.375 * H*W + 223,488.
//!   * ppocr_rec.onnx (PP-OCRv4 rec, 1.90M params, Nx3x48xW): per line 288,000 + 4,188,894 * W
//!     + 15 * W^2 (the W^2 term is the SVTR attention); a batch costs N single lines.
//!
//! Peak live activations (int8 = 1 byte per element, as ESP-DL runs them), same tool: detector
//! 48 elems/px (19.7 MB at 640x640), OCR det 24 elems/px, OCR rec 1,536 elems per W per line.

use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

/// Detector FLOPs per input pixel (67,764,684,800 at 640x640 / 409,600 px).
pub const DET_FLOPS_PER_PX: f64 = 165_441.125;
/// PP-OCR det FLOPs: `OCR_DET_FLOPS_PER_PX * H * W + OCR_DET_FLOPS_CONST`.
pub const OCR_DET_FLOPS_PER_PX: f64 = 11_239.375;
pub const OCR_DET_FLOPS_CONST: f64 = 223_488.0;
/// PP-OCR rec FLOPs per text line of width W (height 48): `C0 + C1 * W + C2 * W^2`.
pub const OCR_REC_FLOPS_C0: f64 = 288_000.0;
pub const OCR_REC_FLOPS_C1: f64 = 4_188_894.0;
pub const OCR_REC_FLOPS_C2: f64 = 15.0;
/// Peak live activation elements (= int8 bytes) per input pixel / per line-column.
pub const DET_PEAK_ACT_PER_PX: f64 = 48.0;
pub const OCR_DET_PEAK_ACT_PER_PX: f64 = 24.0;
pub const OCR_REC_PEAK_ACT_PER_COL: f64 = 1_536.0;

/// Sustained int8 throughput of ESP-DL on each chip, in FLOP/s (FLOPs = 2 x MACs), from
/// Espressif's own YOLO11n (6.5 GFLOPs at 640x640, Ultralytics' figure) benchmark in
/// github.com/espressif/esp-dl/blob/master/models/coco_detect/README.md (int8, model time
/// only): ESP32-S3 @240 MHz 3,906.3 ms -> 1.66 GFLOP/s; ESP32-P4 @400 MHz 1,366.0 ms ->
/// 4.76 GFLOP/s. Older coco_detect releases (0.1.0-0.3.2) measured 26,163 ms on the S3
/// (0.25 GFLOP/s); `ESP32_S3_FLOPS_OLD` keeps that pessimistic figure.
pub const ESP32_S3_FLOPS: f64 = 6.5e9 / 3.9063;
pub const ESP32_P4_FLOPS: f64 = 6.5e9 / 1.3660;
pub const ESP32_S3_FLOPS_OLD: f64 = 6.5e9 / 26.1626;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum ModelKind {
    Detector,
    OcrDet,
    OcrRec,
}

impl ModelKind {
    /// Which pipeline model a file is, from its name.
    pub(crate) fn from_file_name(name: &str) -> Self {
        let n = name.to_ascii_lowercase();
        if n.contains("rec") {
            Self::OcrRec
        } else if n.contains("ocr") || (n.contains("det") && !n.contains("yolo")) {
            Self::OcrDet
        } else {
            Self::Detector
        }
    }
}

/// Cumulative work counters (or, after `since`, the work between two snapshots).
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CostCounters {
    pub det_runs: u64,
    pub det_flops: u64,
    pub ocr_det_runs: u64,
    /// Pixels (H*W) fed to the OCR text detector.
    pub ocr_det_pixels: u64,
    pub ocr_det_flops: u64,
    pub ocr_rec_runs: u64,
    /// Text lines recognized (sum of batch sizes).
    pub rec_lines: u64,
    /// Sum of line widths fed to the recognizer (columns of the 48-px-high strips).
    pub rec_cols: u64,
    pub ocr_rec_flops: u64,
    pub total_flops: u64,
    /// Largest input tensor of any single run, bytes as fed (fp32).
    pub peak_input_bytes: u64,
    /// Largest estimated peak live activation set of any single run, int8 bytes.
    pub peak_act_int8_bytes: u64,
}

impl CostCounters {
    /// The work done between `earlier` and `self` (peaks are taken as-is from `self`).
    pub fn since(&self, earlier: &Self) -> Self {
        let d = |a: u64, b: u64| a.saturating_sub(b);
        Self {
            det_runs: d(self.det_runs, earlier.det_runs),
            det_flops: d(self.det_flops, earlier.det_flops),
            ocr_det_runs: d(self.ocr_det_runs, earlier.ocr_det_runs),
            ocr_det_pixels: d(self.ocr_det_pixels, earlier.ocr_det_pixels),
            ocr_det_flops: d(self.ocr_det_flops, earlier.ocr_det_flops),
            ocr_rec_runs: d(self.ocr_rec_runs, earlier.ocr_rec_runs),
            rec_lines: d(self.rec_lines, earlier.rec_lines),
            rec_cols: d(self.rec_cols, earlier.rec_cols),
            ocr_rec_flops: d(self.ocr_rec_flops, earlier.ocr_rec_flops),
            total_flops: d(self.total_flops, earlier.total_flops),
            peak_input_bytes: self.peak_input_bytes,
            peak_act_int8_bytes: self.peak_act_int8_bytes,
        }
    }
}

struct Counters {
    det_runs: AtomicU64,
    det_flops: AtomicU64,
    ocr_det_runs: AtomicU64,
    ocr_det_pixels: AtomicU64,
    ocr_det_flops: AtomicU64,
    ocr_rec_runs: AtomicU64,
    rec_lines: AtomicU64,
    rec_cols: AtomicU64,
    ocr_rec_flops: AtomicU64,
    peak_input_bytes: AtomicU64,
    peak_act_int8_bytes: AtomicU64,
}

static COUNTERS: Counters = Counters {
    det_runs: AtomicU64::new(0),
    det_flops: AtomicU64::new(0),
    ocr_det_runs: AtomicU64::new(0),
    ocr_det_pixels: AtomicU64::new(0),
    ocr_det_flops: AtomicU64::new(0),
    ocr_rec_runs: AtomicU64::new(0),
    rec_lines: AtomicU64::new(0),
    rec_cols: AtomicU64::new(0),
    ocr_rec_flops: AtomicU64::new(0),
    peak_input_bytes: AtomicU64::new(0),
    peak_act_int8_bytes: AtomicU64::new(0),
};

/// FLOPs and estimated peak int8 activation bytes of one run of `kind` on an NCHW `shape`.
pub(crate) fn run_cost(kind: ModelKind, shape: [usize; 4]) -> (f64, f64) {
    let n = shape[0] as f64;
    let (h, w) = (shape[2] as f64, shape[3] as f64);
    match kind {
        ModelKind::Detector => (
            n * DET_FLOPS_PER_PX * h * w,
            n * DET_PEAK_ACT_PER_PX * h * w,
        ),
        ModelKind::OcrDet => (
            n * (OCR_DET_FLOPS_PER_PX * h * w + OCR_DET_FLOPS_CONST),
            n * OCR_DET_PEAK_ACT_PER_PX * h * w,
        ),
        ModelKind::OcrRec => {
            let [c0, c1, c2, act] = rec_cost_coeffs();
            (n * (c0 + c1 * w + c2 * w * w), n * act * w)
        }
    }
}

/// Recognizer cost coefficients `[C0, C1, C2, peak act per column]`: the PP-OCR rec fit, or
/// `SIGHT_REC_COST="c0,c1,c2,act"` for a different recognizer (tools/rec_train/model_cost
/// prints these for its model).
fn rec_cost_coeffs() -> [f64; 4] {
    static C: std::sync::OnceLock<[f64; 4]> = std::sync::OnceLock::new();
    *C.get_or_init(|| {
        let default = [
            OCR_REC_FLOPS_C0,
            OCR_REC_FLOPS_C1,
            OCR_REC_FLOPS_C2,
            OCR_REC_PEAK_ACT_PER_COL,
        ];
        let Ok(v) = std::env::var("SIGHT_REC_COST") else {
            return default;
        };
        let parts: Vec<f64> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
        match parts.as_slice() {
            [a, b, c, d] => [*a, *b, *c, *d],
            [a, b, c] => [*a, *b, *c, default[3]],
            _ => default,
        }
    })
}

/// Count one model invocation.
pub(crate) fn record(kind: ModelKind, shape: [usize; 4]) {
    let c = &COUNTERS;
    let r = Ordering::Relaxed;
    let (flops, act) = run_cost(kind, shape);
    let flops = flops.round() as u64;
    let pixels = (shape[2] * shape[3]) as u64;
    match kind {
        ModelKind::Detector => {
            c.det_runs.fetch_add(1, r);
            c.det_flops.fetch_add(flops, r);
        }
        ModelKind::OcrDet => {
            c.ocr_det_runs.fetch_add(1, r);
            c.ocr_det_pixels.fetch_add(shape[0] as u64 * pixels, r);
            c.ocr_det_flops.fetch_add(flops, r);
        }
        ModelKind::OcrRec => {
            c.ocr_rec_runs.fetch_add(1, r);
            c.rec_lines.fetch_add(shape[0] as u64, r);
            c.rec_cols.fetch_add((shape[0] * shape[3]) as u64, r);
            c.ocr_rec_flops.fetch_add(flops, r);
        }
    }
    let input_bytes = (shape.iter().product::<usize>() * std::mem::size_of::<f32>()) as u64;
    c.peak_input_bytes.fetch_max(input_bytes, r);
    c.peak_act_int8_bytes.fetch_max(act.round() as u64, r);
}

/// Current cumulative counters.
pub fn snapshot() -> CostCounters {
    let c = &COUNTERS;
    let r = Ordering::Relaxed;
    let det_flops = c.det_flops.load(r);
    let ocr_det_flops = c.ocr_det_flops.load(r);
    let ocr_rec_flops = c.ocr_rec_flops.load(r);
    CostCounters {
        det_runs: c.det_runs.load(r),
        det_flops,
        ocr_det_runs: c.ocr_det_runs.load(r),
        ocr_det_pixels: c.ocr_det_pixels.load(r),
        ocr_det_flops,
        ocr_rec_runs: c.ocr_rec_runs.load(r),
        rec_lines: c.rec_lines.load(r),
        rec_cols: c.rec_cols.load(r),
        ocr_rec_flops,
        total_flops: det_flops + ocr_det_flops + ocr_rec_flops,
        peak_input_bytes: c.peak_input_bytes.load(r),
        peak_act_int8_bytes: c.peak_act_int8_bytes.load(r),
    }
}

/// Start a new peak-memory window (call before a frame).
pub fn reset_peaks() {
    COUNTERS.peak_input_bytes.store(0, Ordering::Relaxed);
    COUNTERS.peak_act_int8_bytes.store(0, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_from_file_names() {
        assert_eq!(
            ModelKind::from_file_name("ui_yolov8n.onnx"),
            ModelKind::Detector
        );
        assert_eq!(
            ModelKind::from_file_name("ppocr_det.onnx"),
            ModelKind::OcrDet
        );
        assert_eq!(
            ModelKind::from_file_name("ppocr_rec.onnx"),
            ModelKind::OcrRec
        );
    }

    #[test]
    fn costs_match_model_cost_py() {
        // Values printed by tools/model_cost.py.
        let (det, _) = run_cost(ModelKind::Detector, [1, 3, 640, 640]);
        assert_eq!(det.round() as u64, 67_764_684_800);
        let (od, _) = run_cost(ModelKind::OcrDet, [1, 3, 544, 960]);
        assert_eq!(od.round() as u64, 5_869_874_688);
        let (rec, _) = run_cost(ModelKind::OcrRec, [4, 3, 48, 320]);
        assert_eq!(rec.round() as u64, 5_369_080_320);
    }
}
