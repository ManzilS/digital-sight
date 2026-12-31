use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use half::f16;
use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::TensorRef;

use crate::cost::{self, ModelKind};
use crate::Tier1Error;

pub(crate) fn ort_env() -> Result<&'static Environment, Tier1Error> {
    static ENV: OnceLock<Result<Environment, String>> = OnceLock::new();
    ENV.get_or_init(|| ort::init().build().map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|msg| Tier1Error::ModelLoad(msg.clone()))
}

/// CPU inference threads: half the logical cores (about one per physical core), at least 2
/// and at most 12. `SIGHT_CPU_THREADS` overrides it.
fn cpu_threads() -> usize {
    if let Some(n) = std::env::var("SIGHT_CPU_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
    {
        return n;
    }
    let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
    (logical / 2).clamp(2, 12)
}

/// `SIGHT_LOW_MEMORY=1`: no CPU memory arena and no extra per-shape DirectML sessions.
pub(crate) fn low_memory() -> bool {
    static LOW: OnceLock<bool> = OnceLock::new();
    *LOW.get_or_init(|| {
        std::env::var("SIGHT_LOW_MEMORY").is_ok_and(|v| matches!(v.trim(), "1" | "true" | "yes"))
    })
}

/// `SIGHT_FORCE_CPU=1`: never use DirectML (e.g. for int8 QDQ models).
fn force_cpu() -> bool {
    static CPU: OnceLock<bool> = OnceLock::new();
    *CPU.get_or_init(|| {
        std::env::var("SIGHT_FORCE_CPU").is_ok_and(|v| matches!(v.trim(), "1" | "true" | "yes"))
    })
}

/// `SIGHT_DUMP_INPUTS=<dir>`: write every model input as `<model>_<n>_<NxCxHxW>.f32` (raw
/// little-endian f32) into `<dir>`, for int8 calibration. A path ending in `.txt` instead
/// appends one shape line per run (for FLOP accounting with tools/compress/flops.py).
fn dump_input(model_path: &Path, shape: [usize; 4], input: &[f32]) {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let Some(dir) = DIR
        .get_or_init(|| std::env::var_os("SIGHT_DUMP_INPUTS").map(PathBuf::from))
        .as_ref()
    else {
        return;
    };
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let stem = model_path
        .file_stem()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    if dir.extension().is_some_and(|e| e == "txt") {
        // Shapes only: one "<model> NxCxHxW" line per non-warm-up run.
        if input.iter().any(|&v| v != 0.0) {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir)
            {
                // One write per line so lines from parallel runs don't interleave.
                let line = format!(
                    "{stem} {}x{}x{}x{}\n",
                    shape[0], shape[1], shape[2], shape[3]
                );
                let _ = f.write_all(line.as_bytes());
            }
        }
        return;
    }
    let name = format!(
        "{stem}_{n:06}_{}x{}x{}x{}.f32",
        shape[0], shape[1], shape[2], shape[3]
    );
    let bytes: Vec<u8> = input.iter().flat_map(|v| v.to_le_bytes()).collect();
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join(name), bytes);
}

fn build_cpu_session(env: &Environment, path: &Path) -> Result<Session, Tier1Error> {
    let mut builder = Session::builder(env)
        .map_err(|e| Tier1Error::ModelLoad(format!("ORT session builder error: {e}")))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|e| Tier1Error::ModelLoad(format!("ORT optimization level error: {e}")))?
        .with_intra_threads(cpu_threads())
        .map_err(|e| Tier1Error::ModelLoad(format!("ORT intra threads error: {e}")))?;
    if low_memory() {
        builder = builder
            .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(false).build()])
            .map_err(|e| Tier1Error::ModelLoad(format!("ORT CPU provider error: {e}")))?;
    }

    builder
        .commit_from_file(path)
        .map_err(|e| Tier1Error::ModelLoad(format!("failed to load ONNX model {:?}: {e}", path)))
}

/// Some graph fusions produce operators DirectML rejects ("The parameter is incorrect"), so
/// retry with fewer optimizations before giving up on the GPU.
#[cfg(windows)]
fn try_build_directml_session(
    env: &Environment,
    path: &Path,
) -> Result<(Session, GraphOptimizationLevel), String> {
    let mut last_err = String::new();
    for level in [
        GraphOptimizationLevel::Level3,
        GraphOptimizationLevel::Level2,
        GraphOptimizationLevel::Level1,
        GraphOptimizationLevel::Disable,
    ] {
        match try_build_directml_session_at(env, path, level) {
            Ok(session) => return Ok((session, level)),
            Err(err) => last_err = err,
        }
    }
    Err(last_err)
}

#[cfg(windows)]
fn try_build_directml_session_at(
    env: &Environment,
    path: &Path,
    level: GraphOptimizationLevel,
) -> Result<Session, String> {
    let dml = ort::ep::DirectML::default()
        .with_performance_preference(ort::ep::directml::PerformancePreference::HighPerformance)
        .build()
        .error_on_failure();

    let mut builder = Session::builder(env)
        .map_err(|e| e.to_string())?
        .with_parallel_execution(false)
        .map_err(|e| e.to_string())?
        .with_memory_pattern(false)
        .map_err(|e| e.to_string())?
        .with_optimization_level(level)
        .map_err(|e| e.to_string())?
        .with_execution_providers([dml])
        .map_err(|e| e.to_string())?;

    builder.commit_from_file(path).map_err(|e| e.to_string())
}

/// Most per-shape DirectML sessions kept for one model (see `OrtSession::shaped`).
const MAX_SHAPE_SESSIONS: usize = 32;

type ShapeKey = [usize; 4];

pub(crate) struct OrtSession {
    model_path: PathBuf,
    /// Which pipeline model this is, for work accounting (`cost::record`).
    kind: ModelKind,
    /// The main session, its provider, and the first input shape it ran.
    inner: Mutex<(Session, &'static str, Option<ShapeKey>)>,
    prefer_f16_input: AtomicBool,
    /// DirectML runs a session at full speed only for the first input shape it sees; later
    /// shapes run 2-5x slower (measured on an RTX 3060: an 8x640 OCR batch took 60 ms in a
    /// session that had seen another shape first, 26 ms in a fresh one). So each further
    /// shape gets its own session, built on first use (about 0.4 s) and kept.
    #[cfg(windows)]
    shaped: Mutex<HashMap<ShapeKey, Arc<Mutex<Session>>>>,
    #[cfg(windows)]
    dml_level: Option<GraphOptimizationLevel>,
}

impl OrtSession {
    pub fn load(path: &Path, prefer_gpu: bool) -> Result<Self, Tier1Error> {
        let env = ort_env()?;
        let kind = ModelKind::from_file_name(
            &path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );

        #[cfg(windows)]
        if prefer_gpu && !force_cpu() {
            match try_build_directml_session(env, path) {
                Ok((session, level)) => {
                    return Ok(Self {
                        model_path: path.to_path_buf(),
                        kind,
                        inner: Mutex::new((session, "directml", None)),
                        prefer_f16_input: AtomicBool::new(false),
                        shaped: Mutex::new(HashMap::new()),
                        dml_level: Some(level),
                    });
                }
                Err(err) => {
                    let name = path.file_name().map_or_else(
                        || path.display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    );
                    let first = err.lines().next().unwrap_or("").trim().to_string();
                    eprintln!("note: DirectML could not load {name}; running it on CPU ({first})");
                }
            }
        }

        #[cfg(not(windows))]
        let _ = prefer_gpu;

        let session = build_cpu_session(env, path)?;
        Ok(Self {
            model_path: path.to_path_buf(),
            kind,
            inner: Mutex::new((session, "cpu", None)),
            prefer_f16_input: AtomicBool::new(false),
            #[cfg(windows)]
            shaped: Mutex::new(HashMap::new()),
            #[cfg(windows)]
            dml_level: None,
        })
    }

    /// The DirectML session for `shape` when the main session is busy with another shape.
    /// `None` means use the main session.
    #[cfg(windows)]
    fn shape_session(
        &self,
        main_first_shape: Option<ShapeKey>,
        shape: ShapeKey,
    ) -> Option<Arc<Mutex<Session>>> {
        let level = self.dml_level?;
        if low_memory() || main_first_shape.is_none_or(|first| first == shape) {
            return None;
        }
        let mut map = self.shaped.lock().ok()?;
        if let Some(found) = map.get(&shape) {
            return Some(Arc::clone(found));
        }
        if map.len() >= MAX_SHAPE_SESSIONS {
            return None;
        }
        let env = ort_env().ok()?;
        let session = try_build_directml_session_at(env, &self.model_path, level).ok()?;
        let session = Arc::new(Mutex::new(session));
        map.insert(shape, Arc::clone(&session));
        if crate::profile_enabled() {
            let name = self
                .model_path
                .file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default();
            eprintln!(
                "[t1] new-shape-session {name} {shape:?} (total {})",
                map.len()
            );
        }
        Some(session)
    }

    pub fn provider_name(&self) -> &'static str {
        self.inner.lock().map(|guard| guard.1).unwrap_or("cpu")
    }

    pub fn run_nchw(
        &self,
        shape: [usize; 4],
        input: &[f32],
    ) -> Result<(Vec<usize>, Vec<f32>), Tier1Error> {
        let expected = shape[0] * shape[1] * shape[2] * shape[3];
        if input.len() != expected {
            return Err(Tier1Error::Inference(format!(
                "input buffer length {} does not match shape {:?}",
                input.len(),
                shape
            )));
        }
        dump_input(&self.model_path, shape, input);
        cost::record(self.kind, shape);

        let mut guard = self
            .inner
            .lock()
            .map_err(|_| Tier1Error::Inference("ORT session mutex poisoned".to_string()))?;

        #[cfg(windows)]
        if guard.1 == "directml" {
            if guard.2.is_none() {
                guard.2 = Some(shape);
                if crate::profile_enabled() {
                    let name = self
                        .model_path
                        .file_name()
                        .map(|n| n.to_string_lossy())
                        .unwrap_or_default();
                    eprintln!("[t1] main-session-shape {name} {shape:?}");
                }
            }
            let first = guard.2;
            drop(guard);
            if let Some(shaped) = self.shape_session(first, shape) {
                let mut session = shaped
                    .lock()
                    .map_err(|_| Tier1Error::Inference("ORT session mutex poisoned".to_string()))?;
                if let Ok(out) = Self::run_once(&mut session, shape, input, &self.prefer_f16_input)
                {
                    return Ok(out);
                }
            }
            guard = self
                .inner
                .lock()
                .map_err(|_| Tier1Error::Inference("ORT session mutex poisoned".to_string()))?;
        }

        match Self::run_once(&mut guard.0, shape, input, &self.prefer_f16_input) {
            Ok(out) => Ok(out),
            Err(first_err) if guard.1 != "cpu" => {
                // Transparent runtime fallback from DirectML to CPU if a dynamic-shape operator fails on a driver.
                let env = ort_env()?;
                if let Ok(mut cpu_session) = build_cpu_session(env, &self.model_path) {
                    let retry =
                        Self::run_once(&mut cpu_session, shape, input, &self.prefer_f16_input);
                    if let Ok(out) = retry {
                        *guard = (cpu_session, "cpu", None);
                        return Ok(out);
                    }
                }
                Err(first_err)
            }
            Err(err) => Err(err),
        }
    }

    fn run_once(
        session: &mut Session,
        shape: [usize; 4],
        input: &[f32],
        prefer_f16_input: &AtomicBool,
    ) -> Result<(Vec<usize>, Vec<f32>), Tier1Error> {
        if prefer_f16_input.load(Ordering::Relaxed) {
            return Self::run_f16(session, shape, input);
        }

        let f32_outcome = {
            let tensor_ref = TensorRef::from_array_view((shape, input))
                .map_err(|e| Tier1Error::Inference(format!("ORT f32 input tensor error: {e}")))?;
            match session.run(ort::inputs![tensor_ref]) {
                Ok(outputs) => Ok(extract_first_output(&outputs)?),
                Err(err) => Err(err.to_string()),
            }
        };

        match f32_outcome {
            Ok(out) => Ok(out),
            Err(msg) => {
                if msg.contains("float16") || msg.contains(" Float16") || msg.contains("fp16") {
                    let res = Self::run_f16(session, shape, input)?;
                    prefer_f16_input.store(true, Ordering::Relaxed);
                    Ok(res)
                } else {
                    Err(Tier1Error::Inference(format!("ORT run error: {msg}")))
                }
            }
        }
    }

    fn run_f16(
        session: &mut Session,
        shape: [usize; 4],
        input: &[f32],
    ) -> Result<(Vec<usize>, Vec<f32>), Tier1Error> {
        let f16_buf: Vec<f16> = input.iter().copied().map(f16::from_f32).collect();
        let tensor_ref = TensorRef::from_array_view((shape, f16_buf.as_slice()))
            .map_err(|e| Tier1Error::Inference(format!("ORT f16 input tensor error: {e}")))?;
        let outputs = session
            .run(ort::inputs![tensor_ref])
            .map_err(|e| Tier1Error::Inference(format!("ORT f16 run error: {e}")))?;
        extract_first_output(&outputs)
    }
}

fn extract_first_output(
    outputs: &ort::session::SessionOutputs<'_>,
) -> Result<(Vec<usize>, Vec<f32>), Tier1Error> {
    if outputs.len() == 0 {
        return Ok((Vec::new(), Vec::new()));
    }
    let val = &outputs[0];
    if let Ok((shape, data)) = val.try_extract_tensor::<f32>() {
        let dims: Vec<usize> = shape.iter().map(|&d| d.max(0) as usize).collect();
        return Ok((dims, data.to_vec()));
    }
    if let Ok((shape, data)) = val.try_extract_tensor::<f16>() {
        let dims: Vec<usize> = shape.iter().map(|&d| d.max(0) as usize).collect();
        let converted: Vec<f32> = data.iter().copied().map(f16::to_f32).collect();
        return Ok((dims, converted));
    }
    Err(Tier1Error::Inference(
        "unsupported ONNX output tensor element type (expected f32 or f16)".to_string(),
    ))
}
