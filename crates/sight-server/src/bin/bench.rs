//! Labeled accuracy/latency benchmark for the AgentDigitalSight query pipeline.
//!
//! Usage (from the workspace root):
//!   cargo run --release -p sight-server --bin bench -- [--labels bench/labels.json]
//!       [--images test-set] [--max-tier 1] [--min-confidence 0.70]
//!       [--filter <id-substring>] [--out bench/results/latest.json] [--no-warmup]
//!
//! Tier 1 warm-up (GPU kernel compilation per input shape, as the server does at startup)
//! finishes before timing starts, so the numbers are a running server's. `--no-warmup`
//! measures a server's first queries instead.
//!
//! Each case runs on a fresh Push session (cold: no visual memory), then the same
//! query is repeated on that session (warm: exercises the Tier 0 memory/cache path).
//! A query is a "hit" when the top candidate's safe point (or box center) lies inside
//! the labeled box. Persistent icon memory is disabled so runs are reproducible.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use sight_capture::CaptureConfig;
use sight_core::{ElementRole, QueryRequest, QueryStatus, TierLevel, UiElement};
use sight_server::{resolve_models_dir, SightEngine};
use sight_tier1::Tier1Config;
use sight_tier2::Tier2Config;

#[derive(Debug, Deserialize)]
struct LabelFile {
    /// Display size [width, height] of each image (EXIF rotation applied, full resolution).
    #[serde(default)]
    images: BTreeMap<String, [f32; 2]>,
    cases: Vec<LabelCase>,
}

#[derive(Debug, Clone, Deserialize)]
struct LabelCase {
    id: String,
    image: String,
    target: String,
    #[serde(default)]
    role_hint: Option<ElementRole>,
    /// [x, y, width, height] in display pixels (EXIF rotation applied, full resolution).
    #[serde(rename = "box")]
    bbox: [f32; 4],
    #[serde(default = "default_difficulty")]
    difficulty: String,
    #[serde(default)]
    tags: Vec<String>,
}

fn default_difficulty() -> String {
    String::from("unrated")
}

impl LabelCase {
    fn gt_box(&self) -> [f32; 4] {
        self.bbox
    }
}

#[derive(Debug, Clone, Serialize)]
struct RunOutcome {
    status: QueryStatus,
    tier_used: TierLevel,
    /// Engine-reported pipeline latency.
    latency_ms: f64,
    /// Wall-clock time for the whole query call.
    wall_ms: f64,
    top_hit: bool,
    any_hit: bool,
    top_label: Option<String>,
    top_confidence: Option<f32>,
    /// Top candidate's point, in label (display) pixels.
    top_point: Option<(f32, f32)>,
    /// Top candidate's box `[x, y, w, h]` in label coordinates.
    top_box: Option<[f32; 4]>,
    candidates: usize,
    route_trace: Vec<String>,
}

impl RunOutcome {
    /// Returned Found but pointed at the wrong element (the dangerous failure).
    fn wrong_found(&self) -> bool {
        self.status == QueryStatus::Found && !self.top_hit
    }
    fn correct_found(&self) -> bool {
        self.status == QueryStatus::Found && self.top_hit
    }
}

#[derive(Debug, Clone, Serialize)]
struct CaseResult {
    id: String,
    image: String,
    target: String,
    difficulty: String,
    tags: Vec<String>,
    gt_box: [f32; 4],
    cold: Option<RunOutcome>,
    warm: Option<RunOutcome>,
    error: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize)]
struct Summary {
    cases: usize,
    errors: usize,
    top_hit: usize,
    any_hit: usize,
    correct_found: usize,
    wrong_found: usize,
    abstained: usize,
    latency_ms: Vec<f64>,
}

impl Summary {
    fn add(&mut self, outcome: &RunOutcome) {
        self.cases += 1;
        self.top_hit += usize::from(outcome.top_hit);
        self.any_hit += usize::from(outcome.any_hit);
        self.correct_found += usize::from(outcome.correct_found());
        self.wrong_found += usize::from(outcome.wrong_found());
        self.abstained += usize::from(outcome.status != QueryStatus::Found);
        self.latency_ms.push(outcome.wall_ms);
    }

    fn percentile(&self, p: f64) -> f64 {
        if self.latency_ms.is_empty() {
            return 0.0;
        }
        let mut v = self.latency_ms.clone();
        v.sort_by(|a, b| a.total_cmp(b));
        let idx = ((p / 100.0) * (v.len() - 1) as f64).round() as usize;
        v[idx.min(v.len() - 1)]
    }

    fn pct(&self, n: usize) -> String {
        if self.cases == 0 {
            return String::from("  -  ");
        }
        format!("{:5.1}%", 100.0 * n as f64 / self.cases as f64)
    }

    fn row(&self, name: &str) -> String {
        format!(
            "{name:<16} n={:<3} top1={} any={} found_ok={} WRONG_found={} abstain={} p50={:>8.1}ms p95={:>8.1}ms",
            self.cases,
            self.pct(self.top_hit),
            self.pct(self.any_hit),
            self.pct(self.correct_found),
            self.pct(self.wrong_found),
            self.pct(self.abstained),
            self.percentile(50.0),
            self.percentile(95.0),
        )
    }
}

#[derive(Debug, Serialize)]
struct Report {
    max_tier: u8,
    min_confidence: f32,
    tier1_backend: String,
    tier2_configured: bool,
    total_wall_s: f64,
    results: Vec<CaseResult>,
}

struct Args {
    labels: PathBuf,
    images: PathBuf,
    max_tier: u8,
    min_confidence: f32,
    filter: Option<String>,
    out: PathBuf,
    warmup: bool,
}

fn parse_args() -> Args {
    let mut args = Args {
        labels: PathBuf::from("bench/labels.json"),
        images: PathBuf::from("test-set"),
        max_tier: 1,
        min_confidence: 0.70,
        filter: None,
        out: PathBuf::from("bench/results/latest.json"),
        warmup: true,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = || {
            it.next().unwrap_or_else(|| {
                eprintln!("missing value for {flag}");
                std::process::exit(2);
            })
        };
        match flag.as_str() {
            "--labels" => args.labels = PathBuf::from(value()),
            "--images" => args.images = PathBuf::from(value()),
            "--max-tier" => args.max_tier = value().parse().expect("--max-tier must be 0..=2"),
            "--min-confidence" => {
                args.min_confidence = value().parse().expect("--min-confidence must be a float")
            }
            "--filter" => args.filter = Some(value()),
            "--out" => args.out = PathBuf::from(value()),
            "--no-warmup" => args.warmup = false,
            "-h" | "--help" => {
                println!(
                    "bench [--labels FILE] [--images DIR] [--max-tier 0|1|2] \
                     [--min-confidence F] [--filter SUBSTR] [--out FILE] [--no-warmup]"
                );
                std::process::exit(0);
            }
            other => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
    }
    args
}

fn point_of(el: &UiElement) -> (f32, f32) {
    el.safe_point
        .map(|sp| (sp.x, sp.y))
        .unwrap_or_else(|| el.bounds.center())
}

fn inside(pt: (f32, f32), b: [f32; 4]) -> bool {
    pt.0 >= b[0] && pt.0 <= b[0] + b[2] && pt.1 >= b[1] && pt.1 <= b[1] + b[3]
}

/// Scale from label (display) pixels to the engine's working frame, which may be downscaled.
#[derive(Debug, Clone, Copy)]
struct FrameScale {
    sx: f32,
    sy: f32,
}

impl FrameScale {
    fn to_label(self, pt: (f32, f32)) -> (f32, f32) {
        (pt.0 / self.sx, pt.1 / self.sy)
    }
}

async fn run_query(
    engine: &SightEngine,
    session_id: &str,
    case: &LabelCase,
    scale: FrameScale,
    args: &Args,
) -> Result<RunOutcome, String> {
    let req = QueryRequest::new(
        case.target.clone(),
        case.role_hint,
        args.min_confidence,
        args.max_tier,
    )
    .map_err(|e| format!("invalid query: {e}"))?;
    let started = Instant::now();
    let resp = engine
        .query_session(session_id, req)
        .await
        .map_err(|e| format!("query failed: {e}"))?;
    let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
    let r = resp.result;
    let gt = case.gt_box();
    let top = r.candidates.first();
    let label_pt = |el: &UiElement| scale.to_label(point_of(el));
    Ok(RunOutcome {
        status: r.status,
        tier_used: r.tier_used,
        latency_ms: r.latency_us as f64 / 1000.0,
        wall_ms,
        top_hit: top.is_some_and(|el| inside(label_pt(el), gt)),
        any_hit: r.candidates.iter().any(|el| inside(label_pt(el), gt)),
        top_label: top.and_then(|el| el.label.clone()),
        top_confidence: top.map(|el| el.confidence),
        top_point: top.map(label_pt),
        top_box: top.map(|el| {
            let b = el.bounds;
            [b.x / scale.sx, b.y / scale.sy, b.width / scale.sx, b.height / scale.sy]
        }),
        candidates: r.candidates.len(),
        route_trace: r.route_trace,
    })
}

async fn run_case(
    engine: &SightEngine,
    case: &LabelCase,
    bytes: Vec<u8>,
    display_size: Option<[f32; 2]>,
    args: &Args,
) -> CaseResult {
    let mut result = CaseResult {
        id: case.id.clone(),
        image: case.image.clone(),
        target: case.target.clone(),
        difficulty: case.difficulty.clone(),
        tags: case.tags.clone(),
        gt_box: case.gt_box(),
        cold: None,
        warm: None,
        error: None,
    };

    let session = match engine.create_session(CaptureConfig::Push).await {
        Ok(s) => s,
        Err(e) => {
            result.error = Some(format!("create session failed: {e}"));
            return result;
        }
    };

    let outcome = async {
        let frame = engine
            .push_frame_bytes(&session.id, bytes)
            .await
            .map_err(|e| format!("frame push failed: {e}"))?;
        let [dw, dh] = display_size.ok_or_else(|| {
            format!("labels.json \"images\" has no display size for {}", case.image)
        })?;
        let scale = FrameScale {
            sx: frame.width as f32 / dw,
            sy: frame.height as f32 / dh,
        };
        let cold = run_query(engine, &session.id, case, scale, args).await?;
        let warm = run_query(engine, &session.id, case, scale, args).await?;
        Ok::<_, String>((cold, warm))
    }
    .await;

    match outcome {
        Ok((cold, warm)) => {
            result.cold = Some(cold);
            result.warm = Some(warm);
        }
        Err(e) => result.error = Some(e),
    }
    let _ = engine.delete_session(&session.id).await;
    result
}

fn mark(o: &RunOutcome) -> &'static str {
    if o.correct_found() {
        "OK"
    } else if o.wrong_found() {
        "WRONG"
    } else if o.top_hit {
        "hit/abstain"
    } else {
        "miss"
    }
}

#[tokio::main]
async fn main() {
    let args = parse_args();

    let raw = std::fs::read_to_string(&args.labels)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", args.labels.display()));
    let labels: LabelFile = serde_json::from_str(&raw).expect("labels.json is not valid");
    let image_sizes = labels.images.clone();
    let cases: Vec<LabelCase> = labels
        .cases
        .into_iter()
        .filter(|c| args.filter.as_ref().is_none_or(|f| c.id.contains(f.as_str())))
        .collect();

    let tier2 = if args.max_tier >= 2 {
        Tier2Config::from_env()
    } else {
        None
    };
    let engine = SightEngine::new_with_persistence(
        Tier1Config {
            models_dir: resolve_models_dir(),
            ..Tier1Config::default()
        },
        tier2,
        None,
    )
    .expect("engine init failed");
    if args.warmup {
        let started = std::time::Instant::now();
        engine.warm_up_in_background().join().expect("warm-up thread panicked");
        println!("Tier 1 warm-up: {:.1} s", started.elapsed().as_secs_f64());
    }
    let health = engine.health().await;
    println!(
        "Tier 1: {} (detector_onnx={}, ocr_onnx={}) | Tier 2: {} | max_tier={} min_conf={:.2} | {} cases",
        health.tier1.backend_name,
        health.tier1.detector_onnx_loaded,
        health.tier1.ocr_onnx_loaded,
        if health.tier2.configured { "on" } else { "off" },
        args.max_tier,
        args.min_confidence,
        cases.len()
    );

    let mut image_cache: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let total_start = Instant::now();
    let mut results = Vec::with_capacity(cases.len());

    for case in &cases {
        let bytes = match image_cache.get(&case.image) {
            Some(b) => b.clone(),
            None => match std::fs::read(args.images.join(&case.image)) {
                Ok(b) => {
                    image_cache.insert(case.image.clone(), b.clone());
                    b
                }
                Err(e) => {
                    results.push(CaseResult {
                        id: case.id.clone(),
                        image: case.image.clone(),
                        target: case.target.clone(),
                        difficulty: case.difficulty.clone(),
                        tags: case.tags.clone(),
                        gt_box: case.gt_box(),
                        cold: None,
                        warm: None,
                        error: Some(format!("cannot read image: {e}")),
                    });
                    continue;
                }
            },
        };

        let r = run_case(&engine, case, bytes, image_sizes.get(&case.image).copied(), &args).await;
        match (&r.cold, &r.warm, &r.error) {
            (Some(c), Some(w), _) => println!(
                "{:<24} cold {:<11} {:>8.1}ms {:?}/{:?}  warm {:<11} {:>8.1}ms  top={:?}",
                r.id,
                mark(c),
                c.wall_ms,
                c.status,
                c.tier_used,
                mark(w),
                w.wall_ms,
                c.top_label.as_deref().unwrap_or("-"),
            ),
            (_, _, Some(e)) => println!("{:<24} ERROR {e}", r.id),
            _ => println!("{:<24} ERROR (no outcome)", r.id),
        }
        results.push(r);
    }

    let mut overall_cold = Summary::default();
    let mut overall_warm = Summary::default();
    let mut by_difficulty: BTreeMap<String, Summary> = BTreeMap::new();
    for r in &results {
        if r.error.is_some() {
            overall_cold.errors += 1;
            continue;
        }
        if let Some(c) = &r.cold {
            overall_cold.add(c);
            by_difficulty.entry(r.difficulty.clone()).or_default().add(c);
        }
        if let Some(w) = &r.warm {
            overall_warm.add(w);
        }
    }

    println!();
    println!("== Summary (top1 = top candidate inside label box; WRONG_found = Found but wrong target) ==");
    println!("{}", overall_cold.row("cold (all)"));
    for (name, s) in &by_difficulty {
        println!("{}", s.row(&format!("cold/{name}")));
    }
    println!("{}", overall_warm.row("warm (repeat)"));
    if overall_cold.errors > 0 {
        println!("errors: {}", overall_cold.errors);
    }

    let report = Report {
        max_tier: args.max_tier,
        min_confidence: args.min_confidence,
        tier1_backend: health.tier1.backend_name.clone(),
        tier2_configured: health.tier2.configured,
        total_wall_s: total_start.elapsed().as_secs_f64(),
        results,
    };
    if let Some(parent) = args.out.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match serde_json::to_string_pretty(&report) {
        Ok(json) => match std::fs::write(&args.out, json) {
            Ok(()) => println!("wrote {}", args.out.display()),
            Err(e) => eprintln!("failed to write {}: {e}", args.out.display()),
        },
        Err(e) => eprintln!("failed to serialize report: {e}"),
    }
}
