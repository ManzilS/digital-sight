//! Compares the classical text-line detector (`sight_core::find_text_lines`) with DBNet.
//!
//! ```text
//! SIGHT_MODELS_DIR=models cargo run --release -p sight-server --example textline_eval -- \
//!     [--images test-set] [--filter NAME] [--overlay DIR] [--all] [--reps 5]
//! ```
//!
//! For every image (equipment photos named `camera*` are skipped unless `--all`), DBNet's
//! boxes are the reference. Reports, per image and in total:
//! - recall / precision at IoU >= 0.5 (a reference box is found when some classical box
//!   overlaps it at IoU >= 0.5, and vice versa),
//! - pixel coverage: share of the DBNet box area covered by classical boxes (recall) and of
//!   the classical area covered by DBNet boxes (precision),
//! - classical runtime per frame (single thread, best of `--reps`) and its operation estimate.
//!
//! `--overlay DIR` writes PNGs with DBNet boxes in green and classical boxes in red.
//! `TL_<FIELD>=n` environment variables override `TextLineConfig` fields for sweeps.

use std::path::PathBuf;
use std::time::Instant;

use sight_core::{find_text_lines_with, BoundingBox, RawFrame, TextLineConfig};
use sight_tier1::{Tier1Config, Tier1Engine};

fn iou(a: &BoundingBox, b: &BoundingBox) -> f32 {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a.right().min(b.right());
    let y1 = a.bottom().min(b.bottom());
    if x1 <= x0 || y1 <= y0 {
        return 0.0;
    }
    let inter = (x1 - x0) * (y1 - y0);
    inter / (a.area() + b.area() - inter)
}

fn mask(boxes: &[BoundingBox], w: usize, h: usize) -> Vec<bool> {
    let mut m = vec![false; w * h];
    for b in boxes {
        let (x0, y0) = (b.x.max(0.0) as usize, b.y.max(0.0) as usize);
        let (x1, y1) = ((b.right() as usize).min(w), (b.bottom() as usize).min(h));
        for y in y0..y1 {
            m[y * w + x0..y * w + x1].fill(true);
        }
    }
    m
}

fn env_cfg() -> TextLineConfig {
    let mut c = TextLineConfig::default();
    let get = |k: &str| {
        std::env::var(format!("TL_{k}"))
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
    };
    if let Some(v) = get("EDGE_THRESHOLD") {
        c.edge_threshold = v as u8;
    }
    if let Some(v) = get("WIDE_THRESHOLD") {
        c.wide_threshold = v as u8;
    }
    macro_rules! f {
        ($($n:ident),*) => {$(
            if let Some(v) = get(&stringify!($n).to_ascii_uppercase()) { c.$n = v; }
        )*};
    }
    f!(
        max_run,
        min_blob_h,
        max_blob_h,
        gap_num,
        gap_abs,
        gap_big_num,
        min_line_h,
        max_line_h,
        min_density,
        max_density,
        single_min_aspect,
        rescans,
        out_h_num,
        out_h_add,
        pad_x
    );
    c
}

fn draw(frame: &mut RawFrame, b: &BoundingBox, c: [u8; 3]) {
    let (w, h) = (frame.width as i32, frame.height as i32);
    let (x0, y0, x1, y1) = (
        b.x as i32,
        b.y as i32,
        b.right() as i32 - 1,
        b.bottom() as i32 - 1,
    );
    let mut put = |x: i32, y: i32| {
        if x >= 0 && y >= 0 && x < w && y < h {
            let i = ((y * w + x) * 4) as usize;
            frame.rgba[i..i + 3].copy_from_slice(&c);
        }
    };
    for x in x0..=x1 {
        put(x, y0);
        put(x, y1);
    }
    for y in y0..=y1 {
        put(x0, y);
        put(x1, y);
    }
}

fn main() {
    let mut images = PathBuf::from("test-set");
    let mut filter: Option<String> = None;
    let mut overlay: Option<PathBuf> = None;
    let mut all = false;
    let mut reps = 5usize;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--images" => images = PathBuf::from(args.next().expect("--images DIR")),
            "--filter" => filter = args.next(),
            "--overlay" => overlay = args.next().map(PathBuf::from),
            "--all" => all = true,
            "--reps" => reps = args.next().and_then(|v| v.parse().ok()).unwrap_or(5),
            _ => {
                eprintln!(
                    "textline_eval [--images DIR] [--filter S] [--overlay DIR] [--all] [--reps N]"
                );
                std::process::exit(2);
            }
        }
    }
    let models = std::env::var("SIGHT_MODELS_DIR").unwrap_or_else(|_| "models".into());
    let engine = Tier1Engine::new(Tier1Config {
        models_dir: PathBuf::from(models),
        ..Tier1Config::default()
    })
    .expect("Tier 1 engine failed to load");
    let cfg = env_cfg();
    eprintln!("{cfg:?}");
    if let Some(dir) = &overlay {
        std::fs::create_dir_all(dir).expect("overlay dir");
    }

    let mut names: Vec<String> = std::fs::read_dir(&images)
        .expect("images dir")
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|n| {
            let l = n.to_ascii_lowercase();
            (l.ends_with(".png") || l.ends_with(".jpg") || l.ends_with(".jpeg"))
                && (all || !l.starts_with("camera"))
        })
        .filter(|n| filter.as_ref().is_none_or(|f| n.contains(f.as_str())))
        .collect();
    names.sort();

    println!(
        "{:<30} {:>9} {:>5} {:>5} {:>6} {:>6} {:>6} {:>6} {:>8} {:>8} {:>7}",
        "image", "size", "dbnet", "ours", "R@.5", "P@.5", "covR", "covP", "ms", "dbnet_ms", "Mops"
    );
    let (mut td, mut tc, mut tr, mut tp) = (0usize, 0usize, 0usize, 0usize);
    let (mut cov_r_num, mut cov_r_den, mut cov_p_num, mut cov_p_den) = (0u64, 0u64, 0u64, 0u64);
    let (mut t_ms, mut t_px, mut t_ops, mut t_db_ms) = (0f64, 0u64, 0u64, 0f64);
    for name in &names {
        let bytes = std::fs::read(images.join(name)).expect("read image");
        let mut frame = match sight_capture::decode_encoded_frame(&bytes, 0) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("{name}: {e}");
                continue;
            }
        };
        let (w, h) = (frame.width as usize, frame.height as usize);
        let roi = BoundingBox::new(0.0, 0.0, w as f32, h as f32).unwrap();
        // `TL_DBNET_CACHE=DIR` keeps DBNet's boxes per image between runs.
        let cache = std::env::var("TL_DBNET_CACHE")
            .ok()
            .map(|d| PathBuf::from(d).join(format!("{name}.txt")));
        let cached: Option<Vec<BoundingBox>> = cache
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|s| {
                s.lines()
                    .filter_map(|l| {
                        let v: Vec<f32> = l.split(' ').filter_map(|t| t.parse().ok()).collect();
                        (v.len() == 4).then(|| BoundingBox::new(v[0], v[1], v[2], v[3]).ok())?
                    })
                    .collect()
            });
        let t0 = Instant::now();
        let dbnet = match cached {
            Some(b) => b,
            None => {
                let b = engine
                    .dbnet_text_boxes(&frame, roi)
                    .expect("dbnet failed")
                    .expect("ppocr_det.onnx not loaded");
                if let Some(p) = &cache {
                    let _ = std::fs::create_dir_all(p.parent().unwrap());
                    let s: String = b
                        .iter()
                        .map(|b| {
                            format!(
                                "{} {} {} {}
",
                                b.x, b.y, b.width, b.height
                            )
                        })
                        .collect();
                    let _ = std::fs::write(p, s);
                }
                b
            }
        };
        let db_ms = t0.elapsed().as_secs_f64() * 1e3;
        if let Ok(spec) = std::env::var("TL_DEBUG_AT") {
            // "x,y": print blobs and raw lines whose box contains that point (+-40 px).
            let v: Vec<u32> = spec.split(',').filter_map(|t| t.parse().ok()).collect();
            let (parts_b, parts_l) =
                sight_core::textlines::debug_text_line_parts(frame.as_view(), roi, &cfg);
            let near = |x0: u32, y0: u32, x1: u32, y1: u32| {
                x0 <= v[0] + 40 && x1 + 40 >= v[0] && y0 <= v[1] + 40 && y1 + 40 >= v[1]
            };
            for b in parts_b.iter().filter(|b| near(b[0], b[1], b[2], b[3])) {
                println!("   blob {b:?} w={} h={}", b[2] - b[0] + 1, b[3] - b[1] + 1);
            }
            for l in parts_l.iter().filter(|l| near(l[0], l[1], l[2], l[3])) {
                println!("   line {l:?} w={} h={}", l[2] - l[0] + 1, l[3] - l[1] + 1);
            }
        }

        let mut best = f64::MAX;
        let mut ours = Vec::new();
        let mut stats = Default::default();
        for _ in 0..reps.max(1) {
            let t = Instant::now();
            let (o, s) = find_text_lines_with(frame.as_view(), roi, &cfg);
            best = best.min(t.elapsed().as_secs_f64() * 1e3);
            ours = o;
            stats = s;
        }
        let stats: sight_core::TextLineStats = stats;

        if let Ok(spec) = std::env::var("TL_BOXES_AT") {
            // "x,y,w,h": print both detectors' boxes that intersect that rectangle.
            let v: Vec<f32> = spec.split(',').filter_map(|t| t.parse().ok()).collect();
            if let Ok(q) = BoundingBox::new(v[0], v[1], v[2], v[3]) {
                let hit = |b: &BoundingBox| {
                    b.x < q.right() && b.right() > q.x && b.y < q.bottom() && b.bottom() > q.y
                };
                for d in dbnet.iter().filter(|b| hit(b)) {
                    println!(
                        "   dbnet {:.0},{:.0} {:.0}x{:.0}",
                        d.x, d.y, d.width, d.height
                    );
                }
                for o in ours.iter().filter(|b| hit(b)) {
                    println!(
                        "   ours  {:.0},{:.0} {:.0}x{:.0}",
                        o.x, o.y, o.width, o.height
                    );
                }
            }
        }
        let r = dbnet
            .iter()
            .filter(|d| ours.iter().any(|o| iou(d, o) >= 0.5))
            .count();
        let p = ours
            .iter()
            .filter(|o| dbnet.iter().any(|d| iou(d, o) >= 0.5))
            .count();
        let md = mask(&dbnet, w, h);
        let mo = mask(&ours, w, h);
        let both = md.iter().zip(&mo).filter(|(a, b)| **a && **b).count() as u64;
        let nd = md.iter().filter(|a| **a).count() as u64;
        let no = mo.iter().filter(|a| **a).count() as u64;
        let pct = |a: usize, b: usize| {
            if b == 0 {
                100.0
            } else {
                100.0 * a as f64 / b as f64
            }
        };
        let pct64 = |a: u64, b: u64| {
            if b == 0 {
                100.0
            } else {
                100.0 * a as f64 / b as f64
            }
        };
        println!(
            "{:<30} {:>9} {:>5} {:>5} {:>5.1}% {:>5.1}% {:>5.1}% {:>5.1}% {:>8.2} {:>8.1} {:>7.1}",
            name,
            format!("{w}x{h}"),
            dbnet.len(),
            ours.len(),
            pct(r, dbnet.len()),
            pct(p, ours.len()),
            pct64(both, nd),
            pct64(both, no),
            best,
            db_ms,
            stats.ops_estimate as f64 / 1e6
        );
        if std::env::var("TL_VERBOSE").is_ok() {
            for d in dbnet
                .iter()
                .filter(|d| !ours.iter().any(|o| iou(d, o) >= 0.5))
            {
                let bo = ours.iter().map(|o| iou(d, o)).fold(0.0f32, f32::max);
                println!(
                    "   miss {:.0},{:.0} {:.0}x{:.0} best_iou={bo:.2}",
                    d.x, d.y, d.width, d.height
                );
            }
            for o in ours
                .iter()
                .filter(|o| !dbnet.iter().any(|d| iou(d, o) >= 0.5))
            {
                let bo = dbnet.iter().map(|d| iou(d, o)).fold(0.0f32, f32::max);
                println!(
                    "   extra {:.0},{:.0} {:.0}x{:.0} best_iou={bo:.2}",
                    o.x, o.y, o.width, o.height
                );
            }
        }
        // Size calibration: for matched pairs, DBNet height / width minus ours.
        if std::env::var("TL_CALIB").is_ok() {
            let mut dh = Vec::new();
            let mut dw = Vec::new();
            for d in &dbnet {
                if let Some(o) = ours
                    .iter()
                    .filter(|o| iou(d, o) >= 0.5)
                    .max_by(|a, b| iou(d, a).total_cmp(&iou(d, b)))
                {
                    dh.push(((d.height - o.height) / o.height * 100.0) as i32);
                    dw.push((d.width - o.width) as i32);
                }
            }
            dh.sort();
            dw.sort();
            if !dh.is_empty() {
                println!(
                    "   calib: median dH {}% of ours, median dW {} px",
                    dh[dh.len() / 2],
                    dw[dw.len() / 2]
                );
            }
        }
        // `TL_PAIRS=FILE` appends matched (IoU >= 0.3) DBNet/classical box pairs as CSV,
        // for fitting the output padding.
        if let Ok(path) = std::env::var("TL_PAIRS") {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .expect("pairs file");
            for d in &dbnet {
                if let Some(o) = ours
                    .iter()
                    .filter(|o| iou(d, o) >= 0.3)
                    .max_by(|a, b| iou(d, a).total_cmp(&iou(d, b)))
                {
                    let _ = writeln!(
                        f,
                        "{name},{},{},{},{},{},{},{},{}",
                        d.x, d.y, d.width, d.height, o.x, o.y, o.width, o.height
                    );
                }
            }
        }
        if let Some(dir) = &overlay {
            for d in &dbnet {
                draw(&mut frame, d, [0, 200, 0]);
            }
            for o in &ours {
                draw(&mut frame, o, [255, 0, 0]);
            }
            // `TL_CROP=x,y,w,h` writes only that part of the overlay.
            let crop: Vec<u32> = std::env::var("TL_CROP")
                .unwrap_or_default()
                .split(',')
                .filter_map(|t| t.parse().ok())
                .collect();
            if let [cx, cy, cw, ch] = crop[..] {
                let (cw, ch) = (cw.min(frame.width - cx), ch.min(frame.height - cy));
                let mut out = Vec::with_capacity((cw * ch * 4) as usize);
                for y in cy..cy + ch {
                    let i = ((y * frame.width + cx) * 4) as usize;
                    out.extend_from_slice(&frame.rgba[i..i + (cw * 4) as usize]);
                }
                frame = RawFrame::new(cw, ch, out, 0).expect("crop");
            }
            let png = sight_capture::encode_frame_png(&frame).expect("png");
            let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
            std::fs::write(dir.join(format!("{stem}.png")), png).expect("write overlay");
        }

        td += dbnet.len();
        tc += ours.len();
        tr += r;
        tp += p;
        cov_r_num += both;
        cov_r_den += nd;
        cov_p_num += both;
        cov_p_den += no;
        t_ms += best;
        t_db_ms += db_ms;
        t_px += (w * h) as u64;
        t_ops += stats.ops_estimate;
    }
    let n = names.len().max(1) as f64;
    println!(
        "TOTAL {} images: dbnet={} ours={} recall@.5={:.1}% precision@.5={:.1}% coverage R={:.1}% P={:.1}%",
        names.len(),
        td,
        tc,
        100.0 * tr as f64 / td.max(1) as f64,
        100.0 * tp as f64 / tc.max(1) as f64,
        100.0 * cov_r_num as f64 / cov_r_den.max(1) as f64,
        100.0 * cov_p_num as f64 / cov_p_den.max(1) as f64,
    );
    println!(
        "classical: {:.2} ms/frame avg (single thread), {:.2} ms per 1080p-equivalent, {:.1} Mops/frame avg ({:.1} ops/px); dbnet {:.1} ms/frame avg",
        t_ms / n,
        t_ms / (t_px as f64 / (1920.0 * 1080.0)),
        t_ops as f64 / n / 1e6,
        t_ops as f64 / t_px.max(1) as f64,
        t_db_ms / n
    );
}
