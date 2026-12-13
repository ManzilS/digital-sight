//! Checks incremental Tier 1 against full re-runs on synthetic edit sequences, and reports how
//! much model work each frame needed.
//!
//!     SIGHT_MODELS_DIR=models cargo run --release -p sight-server --example incr_check -- [IMAGE ...]
//!
//! For each screenshot (default: test-set/edge_*.png and test-set/web_*.png) it analyzes the
//! frame in full, then applies a sequence of small edits (a hovered button, typed text, a
//! toast, a checkbox, an unchanged frame), each analyzed incrementally from the previous
//! incremental scene, and compares the elements with a full analysis of the same frame.

use std::sync::Arc;
use std::time::Instant;

use sight_capture::decode_encoded_frame;
use sight_core::{BoundingBox, ElementRole, RawFrame, UiElement};
use sight_tier1::{cost, render_text_5x7, SceneMode, Tier1Config, Tier1Engine};

fn fill(frame: &mut RawFrame, b: BoundingBox, f: impl Fn([u8; 4]) -> [u8; 4]) {
    let x0 = b.x.max(0.0) as u32;
    let y0 = b.y.max(0.0) as u32;
    let x1 = (b.right() as u32).min(frame.width);
    let y1 = (b.bottom() as u32).min(frame.height);
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y * frame.width + x) * 4) as usize;
            let px = [
                frame.rgba[i],
                frame.rgba[i + 1],
                frame.rgba[i + 2],
                frame.rgba[i + 3],
            ];
            frame.rgba[i..i + 4].copy_from_slice(&f(px));
        }
    }
}

fn bb(x: f32, y: f32, w: f32, h: f32) -> BoundingBox {
    BoundingBox::new(x, y, w, h).unwrap()
}

fn norm(s: Option<&str>) -> String {
    s.unwrap_or("")
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Elements of `a` with a twin in `b`: IoU >= 0.6, same role and same label.
fn matched(a: &[UiElement], b: &[UiElement]) -> usize {
    a.iter()
        .filter(|x| {
            b.iter().any(|y| {
                x.bounds.iou(&y.bounds) >= 0.6
                    && x.role == y.role
                    && norm(x.label.as_deref()) == norm(y.label.as_deref())
            })
        })
        .count()
}

type ApplyEdit = Box<dyn Fn(&mut RawFrame, &[UiElement])>;

struct Edit {
    name: &'static str,
    apply: ApplyEdit,
}

fn edits() -> Vec<Edit> {
    vec![
        Edit {
            name: "hover",
            apply: Box::new(|f, els| {
                // Tint the first mid-sized button, like a hover highlight.
                let target = els
                    .iter()
                    .filter(|e| {
                        matches!(e.role, ElementRole::Button)
                            && e.bounds.width >= 40.0
                            && e.bounds.width <= 300.0
                    })
                    .min_by(|a, b| {
                        (a.bounds.y, a.bounds.x)
                            .partial_cmp(&(b.bounds.y, b.bounds.x))
                            .unwrap()
                    })
                    .map(|e| e.bounds)
                    .unwrap_or_else(|| bb(40.0, 40.0, 120.0, 36.0));
                fill(f, target, |p| {
                    [
                        p[0].saturating_sub(28),
                        p[1].saturating_sub(20),
                        p[2].saturating_add(10),
                        255,
                    ]
                });
            }),
        },
        Edit {
            name: "typing",
            apply: Box::new(|f, els| {
                let at = els
                    .iter()
                    .find(|e| e.role == ElementRole::TextBox)
                    .map(|e| {
                        (
                            e.bounds.x + 12.0,
                            e.bounds.y + (e.bounds.height - 14.0).max(0.0) / 2.0,
                        )
                    })
                    .unwrap_or((60.0, f.height as f32 * 0.45));
                render_text_5x7(f, at.0 as u32, at.1 as u32, 2, "HELLO", [20, 20, 20, 255]);
            }),
        },
        Edit {
            name: "toast",
            apply: Box::new(|f, _| {
                let (w, h) = (f.width as f32, f.height as f32);
                let b = bb(w - 400.0, h - 100.0, 360.0, 56.0);
                fill(f, b, |_| [40, 44, 52, 255]);
                render_text_5x7(
                    f,
                    (b.x + 20.0) as u32,
                    (b.y + 21.0) as u32,
                    2,
                    "SAVED SUCCESSFULLY",
                    [250, 250, 250, 255],
                );
            }),
        },
        Edit {
            name: "checkbox",
            apply: Box::new(|f, _| {
                let (x, y) = (f.width as f32 * 0.5, f.height as f32 * 0.3);
                fill(f, bb(x, y, 16.0, 16.0), |_| [30, 110, 230, 255]);
                fill(f, bb(x + 4.0, y + 7.0, 8.0, 3.0), |_| [255, 255, 255, 255]);
            }),
        },
        Edit {
            name: "unchanged",
            apply: Box::new(|_, _| {}),
        },
        Edit {
            name: "toast-gone",
            apply: Box::new(|f, _| {
                let (w, h) = (f.width as f32, f.height as f32);
                fill(f, bb(w - 400.0, h - 100.0, 360.0, 56.0), |_| {
                    [255, 255, 255, 255]
                });
            }),
        },
    ]
}

fn main() {
    let mut images: Vec<String> = std::env::args().skip(1).collect();
    if images.is_empty() {
        let mut found: Vec<String> = std::fs::read_dir("test-set")
            .expect("test-set")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| (n.starts_with("edge_") || n.starts_with("web_")) && n.ends_with(".png"))
            .collect();
        found.sort();
        images = found;
    }
    let models_dir = sight_server::engine::resolve_models_dir();
    let engine = Tier1Engine::new(Tier1Config {
        models_dir,
        ..Tier1Config::default()
    })
    .expect("tier1");
    engine.warm_up();

    let mut gflops: Vec<f64> = Vec::new();
    let mut gflops_exact: Vec<f64> = Vec::new();
    let mut tot_full = 0.0f64;
    let mut tot_incr = 0.0f64;
    let mut tot_full_exact = 0.0f64;
    let mut tot_incr_exact = 0.0f64;
    let (mut m_full, mut n_full, mut m_incr, mut n_incr) = (0usize, 0usize, 0usize, 0usize);
    type EditTotals = (f64, f64, usize, usize, usize, f64, f64);
    let mut per_edit: std::collections::BTreeMap<&'static str, EditTotals> = Default::default();
    println!(
        "{:<28} {:<11} {:>7} {:>7} {:>5} {:>8} {:>8} {:>7} {:>7} {:>7} {:>7}",
        "image",
        "edit",
        "chg%",
        "read%",
        "mode",
        "flops%",
        "exact%",
        "recall",
        "prec",
        "t_inc",
        "t_full"
    );
    for name in &images {
        let bytes = std::fs::read(format!("test-set/{name}")).expect("read image");
        let base = Arc::new(decode_encoded_frame(&bytes, 0).expect("decode"));
        // Cold full analysis: the reference cost of one frame.
        let (els0, mut scene, base_stats) = engine.analyze_scene(&base, None, None).expect("full");
        let full_flops = base_stats.work.total_flops as f64;
        let full_flops_exact = full_flops;
        println!(
            "{name}: cold full frame {:.1} GFLOPs ({} detector runs, {} text det runs, {} lines)",
            full_flops / 1e9,
            base_stats.work.det_runs,
            base_stats.work.ocr_det_runs,
            base_stats.work.rec_lines
        );
        let mut frame = (*base).clone();
        let mut prev_els = els0;
        for edit in edits() {
            (edit.apply)(&mut frame, &prev_els);
            frame.timestamp_ms += 1;
            let cur = Arc::new(frame.clone());
            let t = Instant::now();
            let (inc, next, stats) = engine
                .analyze_scene(&cur, Some(&scene), None)
                .expect("incremental");
            let t_inc = t.elapsed().as_secs_f64() * 1000.0;
            let t = Instant::now();
            let (full, _, _) = engine.analyze_scene(&cur, None, None).expect("full");
            let t_full = t.elapsed().as_secs_f64() * 1000.0;
            let mf = matched(&full, &inc);
            let mi = matched(&inc, &full);
            m_full += mf;
            n_full += full.len();
            m_incr += mi;
            n_incr += inc.len();
            let flops = stats.work.total_flops as f64;
            let flops_exact = stats.exact_size_flops;
            gflops.push(flops / 1e9);
            gflops_exact.push(flops_exact / 1e9);
            tot_full += full_flops;
            tot_incr += flops;
            tot_full_exact += full_flops_exact;
            tot_incr_exact += flops_exact;
            let e = per_edit.entry(edit.name).or_default();
            e.0 += flops / full_flops;
            e.1 += flops_exact / full_flops_exact;
            e.2 += 1;
            e.3 += mf;
            e.4 += full.len();
            e.5 += stats.processed_fraction as f64;
            e.6 += stats.changed_fraction as f64;
            println!(
                "{:<28} {:<11} {:>6.2}% {:>6.2}% {:>5} {:>7.1}% {:>7.2}% {:>6.1}% {:>6.1}% {:>6.0}ms {:>6.0}ms  det={} rec={} hits={}",
                name,
                edit.name,
                stats.changed_fraction * 100.0,
                stats.processed_fraction * 100.0,
                match stats.mode {
                    SceneMode::Full => "FULL",
                    SceneMode::Incremental => "incr",
                    SceneMode::Unchanged => "same",
                },
                100.0 * flops / full_flops,
                100.0 * flops_exact / full_flops_exact,
                100.0 * mf as f64 / full.len().max(1) as f64,
                100.0 * mi as f64 / inc.len().max(1) as f64,
                t_inc,
                t_full,
                stats.work.det_runs,
                stats.work.rec_lines,
                stats.rec_cache_hits,
            );
            if std::env::var_os("INCR_VERBOSE").is_some() {
                for x in full.iter().filter(|x| {
                    !inc.iter().any(|y| {
                        x.bounds.iou(&y.bounds) >= 0.6
                            && x.role == y.role
                            && norm(x.label.as_deref()) == norm(y.label.as_deref())
                    })
                }) {
                    println!("    only-full {:?} {:?} {:?}", x.role, x.label, x.bounds);
                }
                for x in inc.iter().filter(|x| {
                    !full.iter().any(|y| {
                        x.bounds.iou(&y.bounds) >= 0.6
                            && x.role == y.role
                            && norm(x.label.as_deref()) == norm(y.label.as_deref())
                    })
                }) {
                    println!("    only-incr {:?} {:?} {:?}", x.role, x.label, x.bounds);
                }
            }
            scene = next;
            prev_els = inc;
        }
    }
    println!();
    println!("per edit (mean over images): model work vs a cold full frame, agreement with a full re-run");
    for (name, (f, fe, n, m, nf, read, chg)) in &per_edit {
        let n = *n as f64;
        println!(
            "  {:<11} changed={:>5.2}% read={:>5.2}%  work(as run)={:>5.1}%  work(exact-size)={:>5.2}%  recall={:>5.1}%",
            name,
            100.0 * chg / n,
            100.0 * read / n,
            100.0 * f / n,
            100.0 * fe / n,
            100.0 * *m as f64 / (*nf).max(1) as f64
        );
    }
    let med = |v: &mut Vec<f64>| {
        v.sort_by(|a, b| a.total_cmp(b));
        v.get(v.len() / 2).copied().unwrap_or(0.0)
    };
    let mean_g = gflops.iter().sum::<f64>() / gflops.len().max(1) as f64;
    let mean_ge = gflops_exact.iter().sum::<f64>() / gflops_exact.len().max(1) as f64;
    println!(
        "per incremental frame: mean {:.1} GFLOPs (median {:.1}) as run; exact-size inputs mean {:.2} GFLOPs (median {:.2}); ESP32-S3 at {:.2} GFLOP/s: {:.1} s as run, {:.2} s exact-size",
        mean_g,
        med(&mut gflops),
        mean_ge,
        med(&mut gflops_exact),
        cost::ESP32_S3_FLOPS / 1e9,
        mean_g * 1e9 / cost::ESP32_S3_FLOPS,
        mean_ge * 1e9 / cost::ESP32_S3_FLOPS
    );
    println!(
        "TOTAL work(as run)={:.1}% work(exact-size)={:.2}% of full; elements: full matched by incremental {:.1}% ({}/{}), incremental matched by full {:.1}% ({}/{})",
        100.0 * tot_incr / tot_full,
        100.0 * tot_incr_exact / tot_full_exact,
        100.0 * m_full as f64 / n_full.max(1) as f64,
        m_full,
        n_full,
        100.0 * m_incr as f64 / n_incr.max(1) as f64,
        m_incr,
        n_incr
    );
}
