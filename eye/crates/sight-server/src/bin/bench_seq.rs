//! Sequence (warm-state) benchmark: feeds multi-frame agent sessions through the engine.
//!
//! Usage (from the workspace root):
//!   cargo run --release -p sight-server --bin bench_seq -- [--sequences bench/sequences.json]
//!       [--images test-set] [--max-tier 1] [--min-confidence 0.70] [--filter <seq-substring>]
//!       [--observe] [--reference] [--out bench/results/seq_latest.json] [--no-warmup]
//!
//! `bench/sequences.json` comes from `bench/capture_sequences.py`: a list of sequences, each a
//! list of frames with the ground-truth query cases visible in that frame.
//!
//! Incremental mode (always run): each sequence gets ONE Push session on one engine, the way the
//! server ingests a live screen. Its frames are pushed in order and every case of a frame is
//! queried after that frame's push, so the engine's per-session state (tile diff, element journal,
//! memory, cached scene) carries over from frame to frame. The first frame of a sequence is cold;
//! the rest are what incremental processing should make cheap.
//!
//! `--observe` also runs a full observe after each push (what the HUD / watch loop does) before
//! the queries, and times it separately.
//!
//! `--reference` adds a second pass where every frame is analysed cold: a fresh session per
//! frame. All perception state lives in the session (the engine only shares model sessions, and
//! persistent icon memory is disabled here), so a fresh session is a full cold re-analysis
//! without reloading the models. Each case then reports whether the incremental answer equals
//! the full one (same status, and the same element when both return one).
//!
//! Scoring is bench.rs's: a query is a hit when the top candidate's safe point (or box center)
//! lies inside the labeled box; found_ok = Found and hit, WRONG = Found but not a hit (the
//! dangerous failure), abstain = any other status.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use sight_capture::CaptureConfig;
use sight_core::{QueryRequest, QueryStatus, TierLevel, UiElement};
use sight_server::{resolve_models_dir, SightEngine};
use sight_tier1::Tier1Config;
use sight_tier2::Tier2Config;

#[derive(Debug, Deserialize)]
struct SequenceFile {
    /// Label coordinate space [width, height] (CSS pixels of the captured viewport).
    viewport: [f32; 2],
    sequences: Vec<Sequence>,
}

#[derive(Debug, Deserialize)]
struct Sequence {
    name: String,
    #[serde(default)]
    description: String,
    frames: Vec<Frame>,
}

#[derive(Debug, Deserialize)]
struct Frame {
    image: String,
    #[serde(default)]
    step: String,
    cases: Vec<Case>,
}

#[derive(Debug, Clone, Deserialize)]
struct Case {
    id: String,
    target: String,
    /// [x, y, width, height] in label pixels.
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

#[derive(Debug, Clone, Serialize)]
struct Outcome {
    status: QueryStatus,
    tier_used: TierLevel,
    /// Engine-reported pipeline latency.
    latency_ms: f64,
    /// Wall-clock time for the whole query call.
    wall_ms: f64,
    top_hit: bool,
    top_label: Option<String>,
    top_confidence: Option<f32>,
    /// Top candidate's box `[x, y, w, h]` in label coordinates.
    top_box: Option<[f32; 4]>,
    route_trace: Vec<String>,
}

impl Outcome {
    fn found_ok(&self) -> bool {
        self.status == QueryStatus::Found && self.top_hit
    }
    fn wrong(&self) -> bool {
        self.status == QueryStatus::Found && !self.top_hit
    }
    fn mark(&self) -> &'static str {
        if self.found_ok() {
            "OK"
        } else if self.wrong() {
            "WRONG"
        } else {
            "abstain"
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct CaseResult {
    id: String,
    target: String,
    difficulty: String,
    tags: Vec<String>,
    gt_box: [f32; 4],
    incremental: Option<Outcome>,
    reference: Option<Outcome>,
    /// Incremental answer equals the full cold answer (only with `--reference`).
    agree: Option<bool>,
    error: Option<String>,
}

/// Timing of one frame in one pass.
#[derive(Debug, Clone, Default, Serialize)]
struct FrameTiming {
    push_ms: f64,
    observe_ms: Option<f64>,
    /// The first query after the push: it pays whatever analysis the frame needs.
    first_query_ms: Option<f64>,
    queries_ms: f64,
    /// push + observe + all queries of the frame.
    total_ms: f64,
    /// Changed tile share reported by the Tier 0 tile diff on the first query (percent).
    changed_tiles_pct: Option<f64>,
    /// Model work of the whole frame (push, observe, queries), GFLOPs (`sight_tier1::cost`).
    gflops: f64,
    /// How Tier 1 analyzed the frame, from the first `T1:scene` route-trace entry.
    t1_scene: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct FrameResult {
    index: usize,
    image: String,
    step: String,
    incremental: FrameTiming,
    reference: Option<FrameTiming>,
    cases: Vec<CaseResult>,
}

#[derive(Debug, Serialize)]
struct SequenceResult {
    name: String,
    description: String,
    frames: Vec<FrameResult>,
}

#[derive(Debug, Default, Clone, Serialize)]
struct Score {
    cases: usize,
    found_ok: usize,
    wrong: usize,
    abstain: usize,
}

impl Score {
    fn add(&mut self, o: &Outcome) {
        self.cases += 1;
        self.found_ok += usize::from(o.found_ok());
        self.wrong += usize::from(o.wrong());
        self.abstain += usize::from(o.status != QueryStatus::Found);
    }
    fn pct(&self, n: usize) -> f64 {
        if self.cases == 0 {
            0.0
        } else {
            100.0 * n as f64 / self.cases as f64
        }
    }
    fn row(&self, name: &str) -> String {
        format!(
            "{name:<26} n={:<5} found_ok={:5.1}% WRONG={:5.1}% abstain={:5.1}%",
            self.cases,
            self.pct(self.found_ok),
            self.pct(self.wrong),
            self.pct(self.abstain),
        )
    }
}

#[derive(Debug, Default, Clone, Serialize)]
struct LatencyStats {
    n: usize,
    mean_ms: f64,
    p50_ms: f64,
    p95_ms: f64,
    max_ms: f64,
}

fn stats(values: &[f64]) -> LatencyStats {
    if values.is_empty() {
        return LatencyStats::default();
    }
    let mut v = values.to_vec();
    v.sort_by(|a, b| a.total_cmp(b));
    let pick = |p: f64| v[(((p / 100.0) * (v.len() - 1) as f64).round() as usize).min(v.len() - 1)];
    LatencyStats {
        n: v.len(),
        mean_ms: v.iter().sum::<f64>() / v.len() as f64,
        p50_ms: pick(50.0),
        p95_ms: pick(95.0),
        max_ms: *v.last().unwrap_or(&0.0),
    }
}

fn stats_row(name: &str, s: &LatencyStats) -> String {
    format!(
        "{name:<26} n={:<4} mean={:>8.1}ms p50={:>8.1}ms p95={:>8.1}ms max={:>8.1}ms",
        s.n, s.mean_ms, s.p50_ms, s.p95_ms, s.max_ms
    )
}

/// Accuracy and latency of one pass, split into first frames (cold) and later frames.
#[derive(Debug, Default, Serialize)]
struct PassSummary {
    all: Score,
    first_frames: Score,
    later_frames: Score,
    by_sequence: BTreeMap<String, Score>,
    frame_total_first: LatencyStats,
    frame_total_later: LatencyStats,
    first_query_first: LatencyStats,
    first_query_later: LatencyStats,
    per_query_later: LatencyStats,
    /// Model work per frame (the `_ms` fields hold GFLOPs here).
    gflops_first: LatencyStats,
    gflops_later: LatencyStats,
}

#[derive(Debug, Serialize)]
struct Agreement {
    compared: usize,
    agree: usize,
    agree_pct: f64,
    /// Cases right in the full analysis but not incrementally (and the reverse).
    ok_full_not_incremental: usize,
    ok_incremental_not_full: usize,
    by_sequence: BTreeMap<String, (usize, usize)>,
}

#[derive(Debug, Serialize)]
struct Report {
    max_tier: u8,
    min_confidence: f32,
    observe: bool,
    tier1_backend: String,
    tier2_configured: bool,
    total_wall_s: f64,
    incremental: PassSummary,
    reference: Option<PassSummary>,
    agreement: Option<Agreement>,
    sequences: Vec<SequenceResult>,
}

struct Args {
    sequences: PathBuf,
    images: PathBuf,
    max_tier: u8,
    min_confidence: f32,
    filter: Option<String>,
    observe: bool,
    reference: bool,
    out: PathBuf,
    warmup: bool,
}

fn parse_args() -> Args {
    let mut args = Args {
        sequences: PathBuf::from("bench/sequences.json"),
        images: PathBuf::from("test-set"),
        max_tier: 1,
        min_confidence: 0.70,
        filter: None,
        observe: false,
        reference: false,
        out: PathBuf::from("bench/results/seq_latest.json"),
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
            "--sequences" => args.sequences = PathBuf::from(value()),
            "--images" => args.images = PathBuf::from(value()),
            "--max-tier" => args.max_tier = value().parse().expect("--max-tier must be 0..=2"),
            "--min-confidence" => {
                args.min_confidence = value().parse().expect("--min-confidence must be a float")
            }
            "--filter" => args.filter = Some(value()),
            "--observe" => args.observe = true,
            "--reference" => args.reference = true,
            "--out" => args.out = PathBuf::from(value()),
            "--no-warmup" => args.warmup = false,
            "-h" | "--help" => {
                println!(
                    "bench_seq [--sequences FILE] [--images DIR] [--max-tier 0|1|2] \
                     [--min-confidence F] [--filter SEQ_SUBSTR] [--observe] [--reference] \
                     [--out FILE] [--no-warmup]"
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

fn inside(pt: (f32, f32), b: [f32; 4]) -> bool {
    pt.0 >= b[0] && pt.0 <= b[0] + b[2] && pt.1 >= b[1] && pt.1 <= b[1] + b[3]
}

fn iou(a: [f32; 4], b: [f32; 4]) -> f32 {
    let ix = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
    let iy = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
    if ix <= 0.0 || iy <= 0.0 {
        return 0.0;
    }
    let inter = ix * iy;
    inter / (a[2] * a[3] + b[2] * b[3] - inter)
}

fn center(b: [f32; 4]) -> (f32, f32) {
    (b[0] + b[2] / 2.0, b[1] + b[3] / 2.0)
}

/// Same element: boxes overlap well, or each box contains the other's center (as in bench.rs).
fn same_element(a: [f32; 4], b: [f32; 4]) -> bool {
    iou(a, b) >= 0.3 || (inside(center(a), b) && inside(center(b), a))
}

/// The incremental answer equals the full one: same status and, when both point somewhere,
/// the same element.
fn same_answer(inc: &Outcome, full: &Outcome) -> bool {
    if inc.status != full.status {
        return false;
    }
    match (inc.top_box, full.top_box) {
        (Some(a), Some(b)) => same_element(a, b),
        (None, None) => true,
        _ => inc.status != QueryStatus::Found,
    }
}

fn point_of(el: &UiElement) -> (f32, f32) {
    el.safe_point
        .map(|sp| (sp.x, sp.y))
        .unwrap_or_else(|| el.bounds.center())
}

fn changed_tiles_pct(trace: &[String]) -> Option<f64> {
    trace.iter().find_map(|t| {
        let rest = t.strip_prefix("T0:tile_diff changed=")?;
        rest.split('%').next()?.parse().ok()
    })
}

async fn run_query(
    engine: &SightEngine,
    session_id: &str,
    case: &Case,
    (sx, sy): (f32, f32),
    args: &Args,
) -> Result<Outcome, String> {
    let req = QueryRequest::new(
        case.target.clone(),
        None,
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
    let top = r.candidates.first();
    Ok(Outcome {
        status: r.status,
        tier_used: r.tier_used,
        latency_ms: r.latency_us as f64 / 1000.0,
        wall_ms,
        top_hit: top.is_some_and(|el| {
            let (x, y) = point_of(el);
            inside((x / sx, y / sy), case.bbox)
        }),
        top_label: top.and_then(|el| el.label.clone()),
        top_confidence: top.map(|el| el.confidence),
        top_box: top.map(|el| {
            let b = el.bounds;
            [b.x / sx, b.y / sy, b.width / sx, b.height / sy]
        }),
        route_trace: r.route_trace,
    })
}

/// Pushes one frame into `session_id` and queries all its cases.
async fn run_frame(
    engine: &SightEngine,
    session_id: &str,
    frame: &Frame,
    bytes: Vec<u8>,
    viewport: [f32; 2],
    args: &Args,
) -> Result<(FrameTiming, Vec<Result<Outcome, String>>), String> {
    let mut timing = FrameTiming::default();
    let work_before = sight_tier1::cost::snapshot();
    let started = Instant::now();
    let pushed = engine
        .push_frame_bytes(session_id, bytes)
        .await
        .map_err(|e| format!("frame push failed: {e}"))?;
    timing.push_ms = started.elapsed().as_secs_f64() * 1000.0;
    let scale = (
        pushed.width as f32 / viewport[0],
        pushed.height as f32 / viewport[1],
    );
    if args.observe {
        let t = Instant::now();
        engine
            .observe_session(session_id, None, None, 0)
            .await
            .map_err(|e| format!("observe failed: {e}"))?;
        timing.observe_ms = Some(t.elapsed().as_secs_f64() * 1000.0);
    }
    let mut outcomes = Vec::with_capacity(frame.cases.len());
    for case in &frame.cases {
        let o = run_query(engine, session_id, case, scale, args).await;
        if let Ok(o) = &o {
            timing.queries_ms += o.wall_ms;
            if timing.first_query_ms.is_none() {
                timing.first_query_ms = Some(o.wall_ms);
                timing.changed_tiles_pct = changed_tiles_pct(&o.route_trace);
            }
            if timing.t1_scene.is_none() {
                timing.t1_scene = o
                    .route_trace
                    .iter()
                    .find_map(|t| t.strip_prefix("T1:scene ").map(String::from));
            }
        }
        outcomes.push(o);
    }
    timing.total_ms = started.elapsed().as_secs_f64() * 1000.0;
    timing.gflops = sight_tier1::cost::snapshot()
        .since(&work_before)
        .total_flops as f64
        / 1e9;
    Ok((timing, outcomes))
}

fn summarize(results: &[SequenceResult], reference: bool) -> PassSummary {
    let mut s = PassSummary::default();
    let (mut tot_first, mut tot_later, mut fq_first, mut fq_later, mut per_q) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for seq in results {
        for f in &seq.frames {
            let timing = if reference {
                match &f.reference {
                    Some(t) => t,
                    None => continue,
                }
            } else {
                &f.incremental
            };
            let first = f.index == 0;
            if first {
                tot_first.push(timing.total_ms);
                fq_first.extend(timing.first_query_ms);
            } else {
                tot_later.push(timing.total_ms);
                fq_later.extend(timing.first_query_ms);
            }
            for c in &f.cases {
                let o = if reference {
                    &c.reference
                } else {
                    &c.incremental
                };
                let Some(o) = o else { continue };
                s.all.add(o);
                s.by_sequence.entry(seq.name.clone()).or_default().add(o);
                if first {
                    s.first_frames.add(o);
                } else {
                    s.later_frames.add(o);
                    per_q.push(o.wall_ms);
                }
            }
        }
    }
    let mut g_first: Vec<f64> = Vec::new();
    let mut g_later: Vec<f64> = Vec::new();
    for seq in results {
        for f in &seq.frames {
            let t = if reference {
                f.reference.as_ref()
            } else {
                Some(&f.incremental)
            };
            if let Some(t) = t {
                if f.index == 0 {
                    g_first.push(t.gflops)
                } else {
                    g_later.push(t.gflops)
                }
            }
        }
    }
    s.gflops_first = stats(&g_first);
    s.gflops_later = stats(&g_later);
    s.frame_total_first = stats(&tot_first);
    s.frame_total_later = stats(&tot_later);
    s.first_query_first = stats(&fq_first);
    s.first_query_later = stats(&fq_later);
    s.per_query_later = stats(&per_q);
    s
}

fn gflops_row(name: &str, s: &LatencyStats) -> String {
    format!(
        "{name:<26} n={:<4} mean={:>8.2} p50={:>8.2} p95={:>8.2} GFLOPs  (ESP32-S3 mean {:.1} s)",
        s.n,
        s.mean_ms,
        s.p50_ms,
        s.p95_ms,
        s.mean_ms * 1e9 / sight_tier1::cost::ESP32_S3_FLOPS
    )
}

fn print_pass(name: &str, s: &PassSummary) {
    println!("== {name} ==");
    println!("{}", s.all.row("all frames"));
    println!("{}", s.first_frames.row("first frame of sequence"));
    println!("{}", s.later_frames.row("later frames"));
    for (seq, sc) in &s.by_sequence {
        println!("{}", sc.row(&format!("  {seq}")));
    }
    println!("{}", gflops_row("GFLOPs/frame, first", &s.gflops_first));
    println!("{}", gflops_row("GFLOPs/frame, later", &s.gflops_later));
    println!("{}", stats_row("frame total, first", &s.frame_total_first));
    println!("{}", stats_row("frame total, later", &s.frame_total_later));
    println!(
        "{}",
        stats_row("1st query, first frame", &s.first_query_first)
    );
    println!(
        "{}",
        stats_row("1st query, later frames", &s.first_query_later)
    );
    println!(
        "{}",
        stats_row("any query, later frames", &s.per_query_later)
    );
}

#[tokio::main]
async fn main() {
    let args = parse_args();
    let raw = std::fs::read_to_string(&args.sequences)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", args.sequences.display()));
    let file: SequenceFile = serde_json::from_str(&raw).expect("sequences.json is not valid");
    let sequences: Vec<&Sequence> = file
        .sequences
        .iter()
        .filter(|s| {
            args.filter
                .as_ref()
                .is_none_or(|f| s.name.contains(f.as_str()))
        })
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
        let started = Instant::now();
        engine
            .warm_up_in_background()
            .join()
            .expect("warm-up thread panicked");
        println!("Tier 1 warm-up: {:.1} s", started.elapsed().as_secs_f64());
    }
    let health = engine.health().await;
    let n_frames: usize = sequences.iter().map(|s| s.frames.len()).sum();
    let n_cases: usize = sequences
        .iter()
        .flat_map(|s| &s.frames)
        .map(|f| f.cases.len())
        .sum();
    println!(
        "Tier 1: {} (detector_onnx={}, ocr_onnx={}) | Tier 2: {} | max_tier={} min_conf={:.2} | \
         {} sequences, {n_frames} frames, {n_cases} cases | observe={} reference={}",
        health.tier1.backend_name,
        health.tier1.detector_onnx_loaded,
        health.tier1.ocr_onnx_loaded,
        if health.tier2.configured { "on" } else { "off" },
        args.max_tier,
        args.min_confidence,
        sequences.len(),
        args.observe,
        args.reference,
    );

    let total_start = Instant::now();
    let mut results: Vec<SequenceResult> = Vec::new();
    for seq in &sequences {
        println!(
            "-- {} ({} frames): {}",
            seq.name,
            seq.frames.len(),
            seq.description
        );
        let session = engine
            .create_session(CaptureConfig::Push)
            .await
            .expect("create session failed");
        let mut frames_out = Vec::new();
        for (index, frame) in seq.frames.iter().enumerate() {
            let mut fr = FrameResult {
                index,
                image: frame.image.clone(),
                step: frame.step.clone(),
                incremental: FrameTiming::default(),
                reference: None,
                cases: frame
                    .cases
                    .iter()
                    .map(|c| CaseResult {
                        id: c.id.clone(),
                        target: c.target.clone(),
                        difficulty: c.difficulty.clone(),
                        tags: c.tags.clone(),
                        gt_box: c.bbox,
                        incremental: None,
                        reference: None,
                        agree: None,
                        error: None,
                    })
                    .collect(),
            };
            let bytes = match std::fs::read(args.images.join(&frame.image)) {
                Ok(b) => b,
                Err(e) => {
                    for c in &mut fr.cases {
                        c.error = Some(format!("cannot read image: {e}"));
                    }
                    println!("  {index:3} ERROR cannot read {}: {e}", frame.image);
                    frames_out.push(fr);
                    continue;
                }
            };

            // Incremental: the sequence's one long-lived session.
            match run_frame(
                &engine,
                &session.id,
                frame,
                bytes.clone(),
                file.viewport,
                &args,
            )
            .await
            {
                Ok((timing, outcomes)) => {
                    fr.incremental = timing;
                    for (c, o) in fr.cases.iter_mut().zip(outcomes) {
                        match o {
                            Ok(o) => c.incremental = Some(o),
                            Err(e) => c.error = Some(e),
                        }
                    }
                }
                Err(e) => {
                    for c in &mut fr.cases {
                        c.error = Some(e.clone());
                    }
                }
            }

            // Reference: a fresh session, i.e. a full cold analysis of this frame alone.
            if args.reference {
                let cold = engine
                    .create_session(CaptureConfig::Push)
                    .await
                    .expect("create session failed");
                if let Ok((timing, outcomes)) =
                    run_frame(&engine, &cold.id, frame, bytes, file.viewport, &args).await
                {
                    fr.reference = Some(timing);
                    for (c, o) in fr.cases.iter_mut().zip(outcomes) {
                        if let Ok(o) = o {
                            c.agree = c.incremental.as_ref().map(|inc| same_answer(inc, &o));
                            c.reference = Some(o);
                        }
                    }
                }
                let _ = engine.delete_session(&cold.id).await;
            }

            let mut sc = Score::default();
            for o in fr.cases.iter().filter_map(|c| c.incremental.as_ref()) {
                sc.add(o);
            }
            let disagree = fr.cases.iter().filter(|c| c.agree == Some(false)).count();
            let wrong: Vec<&str> = fr
                .cases
                .iter()
                .filter(|c| c.incremental.as_ref().is_some_and(Outcome::wrong))
                .map(|c| c.target.as_str())
                .collect();
            println!(
                "  {index:3} {:<44} gflops={:>6.1}{} tiles={:>5}  frame={:>7.1}ms 1st_q={:>7.1}ms{}  ok={}/{} wrong={}{}{}",
                truncate(&frame.step, 44),
                fr.incremental.gflops,
                fr.reference
                    .as_ref()
                    .map_or_else(String::new, |r| format!(" (ref {:.1})", r.gflops)),
                fr.incremental
                    .changed_tiles_pct
                    .map_or_else(|| String::from("-"), |p| format!("{p:.1}%")),
                fr.incremental.total_ms,
                fr.incremental.first_query_ms.unwrap_or(0.0),
                fr.reference
                    .as_ref()
                    .map_or_else(String::new, |r| format!(" ref={:>7.1}ms", r.total_ms)),
                sc.found_ok,
                sc.cases,
                sc.wrong,
                if args.reference {
                    format!(" disagree={disagree}")
                } else {
                    String::new()
                },
                if wrong.is_empty() {
                    String::new()
                } else {
                    format!(" WRONG:{wrong:?}")
                },
            );
            frames_out.push(fr);
        }
        let _ = engine.delete_session(&session.id).await;
        results.push(SequenceResult {
            name: seq.name.clone(),
            description: seq.description.clone(),
            frames: frames_out,
        });
    }

    let errors = results
        .iter()
        .flat_map(|s| &s.frames)
        .flat_map(|f| &f.cases)
        .filter(|c| c.error.is_some())
        .count();
    let incremental = summarize(&results, false);
    println!();
    print_pass("incremental (one warm session per sequence)", &incremental);
    let reference = args.reference.then(|| summarize(&results, true));
    if let Some(r) = &reference {
        println!();
        print_pass("reference (full cold analysis of every frame)", r);
    }
    let agreement = args.reference.then(|| {
        let mut a = Agreement {
            compared: 0,
            agree: 0,
            agree_pct: 0.0,
            ok_full_not_incremental: 0,
            ok_incremental_not_full: 0,
            by_sequence: BTreeMap::new(),
        };
        for seq in &results {
            for c in seq.frames.iter().flat_map(|f| &f.cases) {
                let (Some(inc), Some(full), Some(agree)) = (&c.incremental, &c.reference, c.agree)
                else {
                    continue;
                };
                a.compared += 1;
                a.agree += usize::from(agree);
                let e = a.by_sequence.entry(seq.name.clone()).or_default();
                e.0 += usize::from(agree);
                e.1 += 1;
                a.ok_full_not_incremental += usize::from(full.found_ok() && !inc.found_ok());
                a.ok_incremental_not_full += usize::from(inc.found_ok() && !full.found_ok());
            }
        }
        a.agree_pct = if a.compared == 0 {
            0.0
        } else {
            100.0 * a.agree as f64 / a.compared as f64
        };
        a
    });
    if let Some(a) = &agreement {
        println!();
        println!(
            "== incremental vs full: {}/{} answers equal ({:.1}%); OK only in full: {}, OK only incremental: {} ==",
            a.agree, a.compared, a.agree_pct, a.ok_full_not_incremental, a.ok_incremental_not_full
        );
        for (seq, (agree, n)) in &a.by_sequence {
            println!("  {seq:<24} {agree}/{n}");
        }
    }
    if errors > 0 {
        println!("errors: {errors}");
    }
    let marks: BTreeMap<&str, usize> = results
        .iter()
        .flat_map(|s| &s.frames)
        .flat_map(|f| &f.cases)
        .filter_map(|c| c.incremental.as_ref())
        .fold(BTreeMap::new(), |mut m, o| {
            *m.entry(o.mark()).or_default() += 1;
            m
        });
    println!("incremental marks: {marks:?}");

    let report = Report {
        max_tier: args.max_tier,
        min_confidence: args.min_confidence,
        observe: args.observe,
        tier1_backend: health.tier1.backend_name.clone(),
        tier2_configured: health.tier2.configured,
        total_wall_s: total_start.elapsed().as_secs_f64(),
        incremental,
        reference,
        agreement,
        sequences: results,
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

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n - 1).chain(std::iter::once('~')).collect()
    }
}
