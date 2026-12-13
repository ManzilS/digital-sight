//! Labeled accuracy/latency benchmark for the AgentDigitalSight query pipeline.
//!
//! Usage (from the workspace root):
//!   cargo run --release -p sight-server --bin bench -- [--labels bench/labels.json]
//!       [--images test-set] [--max-tier 1] [--min-confidence 0.70]
//!       [--filter <id-substring>] [--out bench/results/latest.json] [--no-warmup]
//!   cargo run --release -p sight-server --bin bench -- --label-all bench/labels_auto.json
//!
//! `--label-all FILE` doesn't score anything: it runs a full observe on every image in
//! labels.json and writes a copy of labels.json to FILE with every element the engine found
//! added as a draft case (tagged "auto"), except ones that overlap an existing label. The
//! drafts are meant to be checked and fixed in review.html. Cases tagged "auto" are skipped
//! when scoring, so unchecked drafts never count.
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
use sight_tier1::cost::{self as work, CostCounters};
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
    /// Model work for the cold frame (frame push + first query), from `sight_tier1::cost`.
    cost: Option<CostCounters>,
    /// Model work for the warm repeat query (normally zero: served from memory).
    warm_cost: Option<CostCounters>,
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
    label_all: Option<PathBuf>,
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
        label_all: None,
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
            "--label-all" => args.label_all = Some(PathBuf::from(value())),
            "-h" | "--help" => {
                println!(
                    "bench [--labels FILE] [--images DIR] [--max-tier 0|1|2] \
                     [--min-confidence F] [--filter SUBSTR] [--out FILE] [--no-warmup] \
                     [--label-all FILE]"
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

/// Same element: boxes overlap well, or each box contains the other's center.
fn same_element(a: [f32; 4], b: [f32; 4]) -> bool {
    iou(a, b) >= 0.3 || (inside(center(a), b) && inside(center(b), a))
}

/// `--label-all`: write labels.json plus every element the engine finds as "auto" drafts.
async fn label_all(engine: &SightEngine, raw: &str, args: &Args, out: &std::path::Path) {
    let labels: LabelFile = serde_json::from_str(raw).expect("labels.json is not valid");
    let mut doc: serde_json::Value = serde_json::from_str(raw).expect("labels.json is not valid");
    let mut drafts = Vec::new();
    for (image, &[dw, dh]) in &labels.images {
        if args
            .filter
            .as_ref()
            .is_some_and(|f| !image.contains(f.as_str()))
        {
            continue;
        }
        let bytes = match std::fs::read(args.images.join(image)) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{image}: cannot read ({e}), skipped");
                continue;
            }
        };
        let session = engine
            .create_session(CaptureConfig::Push)
            .await
            .expect("create session failed");
        let started = Instant::now();
        let observed = async {
            let frame = engine
                .push_frame_bytes(&session.id, bytes)
                .await
                .map_err(|e| format!("frame push failed: {e}"))?;
            let read = engine
                .observe_session(&session.id, None, None, 0)
                .await
                .map_err(|e| format!("observe failed: {e}"))?;
            let obs = read.observation.ok_or("no observation")?;
            Ok::<_, String>((frame.width as f32 / dw, frame.height as f32 / dh, obs))
        }
        .await;
        let _ = engine.delete_session(&session.id).await;
        let (sx, sy, obs) = match observed {
            Ok(v) => v,
            Err(e) => {
                eprintln!("{image}: {e}, skipped");
                continue;
            }
        };

        let existing: Vec<[f32; 4]> = labels
            .cases
            .iter()
            .filter(|c| &c.image == image)
            .map(|c| c.bbox)
            .collect();
        let stem: String = image
            .rsplit_once('.')
            .map_or(image.as_str(), |(s, _)| s)
            .to_lowercase()
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
            .collect();
        let scale = |b: sight_core::BoundingBox| {
            [
                (b.x / sx).round(),
                (b.y / sy).round(),
                (b.width / sx).round().max(1.0),
                (b.height / sy).round().max(1.0),
            ]
        };
        // Folders for review.html: the engine's regions (windows, bars) and layout groups, with
        // ids prefixed by the image so they stay unique across images.
        let fid = |id: &str| format!("{stem}:{id}");
        for r in &obs.regions {
            doc["regions"][fid(&r.id)] = serde_json::json!({
                "name": r.label.clone().unwrap_or_else(|| r.kind.slug().to_string()),
                "kind": r.kind,
                "image": image,
                "box": scale(r.bounds),
            });
        }
        for g in &obs.groups {
            doc["groups"][fid(&g.id)] = serde_json::json!({
                "name": g.label.clone().unwrap_or_else(|| g.kind.slug().replace('-', " ")),
                "kind": g.kind,
                "image": image,
            });
        }
        // Checked labels join the folders of the engine element they match.
        if let Some(cases) = doc["cases"].as_array_mut() {
            for c in cases.iter_mut().filter(|c| c["image"] == image.as_str()) {
                let Some(cb) = c["box"].as_array().and_then(|v| {
                    let f: Vec<f32> = v
                        .iter()
                        .filter_map(|x| x.as_f64().map(|x| x as f32))
                        .collect();
                    <[f32; 4]>::try_from(f).ok()
                }) else {
                    continue;
                };
                let twin = obs
                    .elements
                    .iter()
                    .filter(|e| same_element(cb, scale(e.bounds)))
                    .max_by(|a, b| iou(cb, scale(a.bounds)).total_cmp(&iou(cb, scale(b.bounds))));
                if let Some(e) = twin {
                    if c.get("group").is_none() {
                        if let Some(g) = &e.group {
                            c["group"] = fid(g).into();
                        }
                    }
                    if c.get("region").is_none() {
                        if let Some(r) = &e.region {
                            c["region"] = fid(r).into();
                        }
                    }
                }
            }
        }
        let mut elements: Vec<&UiElement> = obs.elements.iter().collect();
        // Reading order: rows of roughly equal y, then left to right.
        elements.sort_by(|a, b| {
            let row = |e: &UiElement| (e.bounds.y / (24.0 * sy.max(0.01))).floor();
            row(a)
                .total_cmp(&row(b))
                .then(a.bounds.x.total_cmp(&b.bounds.x))
        });
        let (mut added, mut skipped) = (0usize, 0usize);
        for el in elements {
            let bx = scale(el.bounds);
            if existing.iter().any(|&e| same_element(e, bx)) {
                skipped += 1;
                continue;
            }
            added += 1;
            let mut draft = serde_json::json!({
                "id": format!("auto-{stem}-{added:03}"),
                "image": image,
                "target": el.label.clone().unwrap_or_default(),
                "role_hint": el.role,
                "box": bx,
                "difficulty": "unrated",
                "tags": ["auto"],
                "auto": { "confidence": (el.confidence * 1000.0).round() / 1000.0, "tier": el.provenance },
            });
            if let Some(g) = &el.group {
                draft["group"] = fid(g).into();
            }
            if let Some(r) = &el.region {
                draft["region"] = fid(r).into();
            }
            if !el.parts.is_empty() {
                draft["parts"] = el
                    .parts
                    .iter()
                    .map(|p| serde_json::json!({ "kind": p.kind, "label": p.label, "box": scale(p.bounds) }))
                    .collect();
            }
            drafts.push(draft);
        }
        println!(
            "{image:40} {:5.0} ms  {added:3} drafts  ({skipped} already labeled)",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
    let total = drafts.len();
    // Keep each image's cases together: its checked labels first, then its drafts.
    let mut all: Vec<serde_json::Value> = doc["cases"]
        .as_array()
        .expect("labels.json has no cases array")
        .clone();
    all.extend(drafts);
    let image_of = |c: &serde_json::Value| c["image"].as_str().unwrap_or_default().to_string();
    let mut order: Vec<String> = Vec::new();
    for c in &all {
        let img = image_of(c);
        if !order.contains(&img) {
            order.push(img);
        }
    }
    all.sort_by_key(|c| order.iter().position(|i| *i == image_of(c)));
    doc["cases"] = serde_json::Value::Array(all);
    let text = serde_json::to_string_pretty(&doc).expect("serialize labels") + "\n";
    std::fs::write(out, text).unwrap_or_else(|e| panic!("cannot write {}: {e}", out.display()));
    println!("wrote {} ({total} drafts added)", out.display());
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
            [
                b.x / scale.sx,
                b.y / scale.sy,
                b.width / scale.sx,
                b.height / scale.sy,
            ]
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
        cost: None,
        warm_cost: None,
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
        work::reset_peaks();
        let before = work::snapshot();
        let frame = engine
            .push_frame_bytes(&session.id, bytes)
            .await
            .map_err(|e| format!("frame push failed: {e}"))?;
        let [dw, dh] = display_size.ok_or_else(|| {
            format!(
                "labels.json \"images\" has no display size for {}",
                case.image
            )
        })?;
        let scale = FrameScale {
            sx: frame.width as f32 / dw,
            sy: frame.height as f32 / dh,
        };
        let cold = run_query(engine, &session.id, case, scale, args).await?;
        let after_cold = work::snapshot();
        work::reset_peaks();
        let warm = run_query(engine, &session.id, case, scale, args).await?;
        let after_warm = work::snapshot();
        Ok::<_, String>((
            cold,
            warm,
            after_cold.since(&before),
            after_warm.since(&after_cold),
        ))
    }
    .await;

    match outcome {
        Ok((cold, warm, cold_cost, warm_cost)) => {
            result.cold = Some(cold);
            result.warm = Some(warm);
            result.cost = Some(cold_cost);
            result.warm_cost = Some(warm_cost);
        }
        Err(e) => result.error = Some(e),
    }
    let _ = engine.delete_session(&session.id).await;
    result
}

fn mean_median(mut v: Vec<f64>) -> (f64, f64) {
    if v.is_empty() {
        return (0.0, 0.0);
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    let mid = v.len() / 2;
    let median = if v.len().is_multiple_of(2) {
        (v[mid - 1] + v[mid]) / 2.0
    } else {
        v[mid]
    };
    (mean, median)
}

/// Model work per cold frame and what it would take on an ESP32 (throughputs and their
/// sources are documented on the constants in `sight_tier1::cost`).
fn print_cost_summary(results: &[CaseResult]) {
    let costs: Vec<&CostCounters> = results.iter().filter_map(|r| r.cost.as_ref()).collect();
    if costs.is_empty() {
        return;
    }
    let g = |f: fn(&CostCounters) -> u64| {
        mean_median(costs.iter().map(|c| f(c) as f64 / 1e9).collect())
    };
    let (total_mean, total_median) = g(|c| c.total_flops);
    let (det, _) = g(|c| c.det_flops);
    let (ocr_det, _) = g(|c| c.ocr_det_flops);
    let (ocr_rec, _) = g(|c| c.ocr_rec_flops);
    let n = costs.len() as f64;
    let avg = |f: fn(&CostCounters) -> u64| costs.iter().map(|c| f(c) as f64).sum::<f64>() / n;
    let peak_act = costs
        .iter()
        .map(|c| c.peak_act_int8_bytes)
        .max()
        .unwrap_or(0);
    let warm_total: u64 = results
        .iter()
        .filter_map(|r| r.warm_cost.map(|c| c.total_flops))
        .sum();
    println!();
    println!(
        "== Work per cold frame (n={}) == GFLOPs mean={total_mean:.1} median={total_median:.1} | det={det:.1} ocr_det={ocr_det:.1} ocr_rec={ocr_rec:.1} (means) | runs/frame det={:.2} ocr_det={:.2} rec_batches={:.1} rec_lines={:.1} | peak int8 activations {:.1} MB | warm queries total {:.1} GFLOPs",
        costs.len(),
        avg(|c| c.det_runs),
        avg(|c| c.ocr_det_runs),
        avg(|c| c.ocr_rec_runs),
        avg(|c| c.rec_lines),
        peak_act as f64 / 1e6,
        warm_total as f64 / 1e9,
    );
    println!(
        "   implied s/frame (mean / median): ESP32-S3 {:.1} / {:.1} s, ESP32-P4 {:.1} / {:.1} s (ESP-DL int8 at {:.2} / {:.2} GFLOP/s; S3 at the older {:.2} GFLOP/s: {:.0} s). 1 fps needs <= {:.2} GFLOPs/frame on S3, <= {:.2} on P4.",
        total_mean * 1e9 / work::ESP32_S3_FLOPS,
        total_median * 1e9 / work::ESP32_S3_FLOPS,
        total_mean * 1e9 / work::ESP32_P4_FLOPS,
        total_median * 1e9 / work::ESP32_P4_FLOPS,
        work::ESP32_S3_FLOPS / 1e9,
        work::ESP32_P4_FLOPS / 1e9,
        work::ESP32_S3_FLOPS_OLD / 1e9,
        total_mean * 1e9 / work::ESP32_S3_FLOPS_OLD,
        work::ESP32_S3_FLOPS / 1e9,
        work::ESP32_P4_FLOPS / 1e9,
    );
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
        .filter(|c| {
            args.filter
                .as_ref()
                .is_none_or(|f| c.id.contains(f.as_str()))
        })
        .filter(|c| !c.tags.iter().any(|t| t == "auto"))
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
        engine
            .warm_up_in_background()
            .join()
            .expect("warm-up thread panicked");
        println!("Tier 1 warm-up: {:.1} s", started.elapsed().as_secs_f64());
    }
    if let Some(out) = &args.label_all {
        label_all(&engine, &raw, &args, out).await;
        return;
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
                        cost: None,
                        warm_cost: None,
                        error: Some(format!("cannot read image: {e}")),
                    });
                    continue;
                }
            },
        };

        sight_tier1::set_rec_dump_tag(&case.image);
        let r = run_case(
            &engine,
            case,
            bytes,
            image_sizes.get(&case.image).copied(),
            &args,
        )
        .await;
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
            by_difficulty
                .entry(r.difficulty.clone())
                .or_default()
                .add(c);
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
    print_cost_summary(&results);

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
