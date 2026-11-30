use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use half::f16;
use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::TensorRef;

use crate::Tier1Error;

fn ort_env() -> Result<&'static Environment, Tier1Error> {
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

fn build_cpu_session(env: &Environment, path: &Path) -> Result<Session, Tier1Error> {
    let mut builder = Session::builder(env)
        .map_err(|e| Tier1Error::ModelLoad(format!("ORT session builder error: {e}")))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|e| Tier1Error::ModelLoad(format!("ORT optimization level error: {e}")))?
        .with_intra_threads(cpu_threads())
        .map_err(|e| Tier1Error::ModelLoad(format!("ORT intra threads error: {e}")))?;
    // SIGHT_LOW_MEMORY=1: no CPU memory arena. Measured on the benchmark's 12 MP photos: peak
    // memory 952 -> 664 MB, cold queries about 9% slower.
    if std::env::var("SIGHT_LOW_MEMORY").is_ok_and(|v| matches!(v.trim(), "1" | "true" | "yes")) {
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
fn try_build_directml_session(env: &Environment, path: &Path) -> Result<Session, String> {
    let mut last_err = String::new();
    for level in [
        GraphOptimizationLevel::Level3,
        GraphOptimizationLevel::Level2,
        GraphOptimizationLevel::Level1,
        GraphOptimizationLevel::Disable,
    ] {
        match try_build_directml_session_at(env, path, level) {
            Ok(session) => return Ok(session),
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

pub(crate) struct OrtSession {
    model_path: PathBuf,
    inner: Mutex<(Session, &'static str)>,
    prefer_f16_input: AtomicBool,
}

impl OrtSession {
    pub fn load(path: &Path, prefer_gpu: bool) -> Result<Self, Tier1Error> {
        let env = ort_env()?;

        #[cfg(windows)]
        if prefer_gpu {
            match try_build_directml_session(env, path) {
                Ok(session) => {
                    return Ok(Self {
                        model_path: path.to_path_buf(),
                        inner: Mutex::new((session, "directml")),
                        prefer_f16_input: AtomicBool::new(false),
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
            inner: Mutex::new((session, "cpu")),
            prefer_f16_input: AtomicBool::new(false),
        })
    }

    pub fn provider_name(&self) -> &'static str {
        self.inner
            .lock()
            .map(|guard| guard.1)
            .unwrap_or("cpu")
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

        let mut guard = self
            .inner
            .lock()
            .map_err(|_| Tier1Error::Inference("ORT session mutex poisoned".to_string()))?;

        match Self::run_once(&mut guard.0, shape, input, &self.prefer_f16_input) {
            Ok(out) => Ok(out),
            Err(first_err) if guard.1 != "cpu" => {
                // Transparent runtime fallback from DirectML to CPU if a dynamic-shape operator fails on a driver.
                let env = ort_env()?;
                if let Ok(mut cpu_session) = build_cpu_session(env, &self.model_path) {
                    let retry = Self::run_once(&mut cpu_session, shape, input, &self.prefer_f16_input);
                    if let Ok(out) = retry {
                        *guard = (cpu_session, "cpu");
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
