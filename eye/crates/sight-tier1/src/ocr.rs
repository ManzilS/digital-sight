use std::path::Path;

use sight_core::{BoundingBox, RawFrame, RawFrameView};

use crate::ort_backend::OrtSession;
use crate::Tier1Error;

const REC_HEIGHT: usize = 48;
const REC_MAX_WIDTH: usize = 1280;
const REC_MAX_BATCH: usize = 24;
/// Recognizer batch sizes on DirectML (one session per width bucket and batch size).
const REC_DML_BATCH: usize = 8;
const REC_DML_HALF_BATCH: usize = 4;
/// Recognizer width buckets: each line is padded on the right to the smallest that fits.
const REC_WIDTH_BUCKETS: [usize; 5] = [160, 320, 640, 960, 1280];
const DET_MAX_TILE_DIM: f32 = 1280.0;
const DET_MAX_SIDE: usize = 1280;

/// Longest side of a text-detector input. `SIGHT_OCR_DET_MAX_SIDE` (multiple of 32,
/// 320..=1280) lowers it for compute/accuracy sweeps; default 1280.
fn det_max_side() -> usize {
    static SIDE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *SIDE.get_or_init(|| {
        std::env::var("SIGHT_OCR_DET_MAX_SIDE")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&n| (320..=DET_MAX_SIDE).contains(&n) && n % 32 == 0)
            .unwrap_or(DET_MAX_SIDE)
    })
}
const DET_TILE_OVERLAP: f32 = 160.0;

#[derive(Debug, Clone, PartialEq)]
pub struct TextSpan {
    pub bounds: BoundingBox,
    pub text: String,
    pub confidence: f32,
}

pub(crate) struct OnnxOcrEngine {
    det_session: Option<OrtSession>,
    rec_session: OrtSession,
    charset: Vec<char>,
    /// Recognizer results keyed by the exact pixels (and sub-pixel placement) its input is
    /// sampled from, so a text line that hasn't changed is never recognized twice.
    rec_cache: std::sync::Mutex<std::collections::HashMap<u64, Option<(String, f32)>>>,
}

/// Most recognizer results kept; the cache is emptied when it fills up.
const REC_CACHE_MAX: usize = 16_384;

/// `SIGHT_REC_CACHE=0` turns the recognition cache off (for A/B measurements).
fn rec_cache_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("SIGHT_REC_CACHE").is_ok_and(|v| v == "0"))
}

/// Text lines answered from the recognition cache instead of the recognizer (cumulative).
pub(crate) static REC_CACHE_HITS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

impl OnnxOcrEngine {
    pub fn load(
        det_path: Option<&Path>,
        rec_path: &Path,
        keys_path: Option<&Path>,
    ) -> Result<Self, Tier1Error> {
        let det_session = match det_path {
            Some(p) if p.exists() => Some(OrtSession::load(p, true)?),
            _ => None,
        };
        let rec_session = OrtSession::load(rec_path, true)?;
        let charset = load_charset(keys_path);
        Ok(Self {
            det_session,
            rec_session,
            charset,
            rec_cache: std::sync::Mutex::new(std::collections::HashMap::new()),
        })
    }

    /// Runs the common DirectML input shapes once (the full-frame text detector tile, and the
    /// recognizer's width buckets at each DirectML batch size), so each one's session is
    /// built and compiled before queries need it. Does nothing on CPU or in low-memory mode.
    pub fn warm_up(&self) {
        if crate::ort_backend::low_memory() {
            return;
        }
        if self.rec_session.provider_name() == "directml" {
            for w in REC_WIDTH_BUCKETS {
                for n in [1, REC_DML_BATCH, REC_DML_HALF_BATCH] {
                    let input = vec![0.0_f32; n * 3 * REC_HEIGHT * w];
                    let _ = self.rec_session.run_nchw([n, 3, REC_HEIGHT, w], &input);
                }
            }
        }
        // The text detector is left out on purpose: its large inputs make each extra session
        // cost 50+ MB, and in the benchmark warming its full-frame shapes saved under 5% of
        // query time. Its sessions are built on first use instead.
        if let Some(det) = self
            .det_session
            .as_ref()
            .filter(|d| d.provider_name() == "directml")
        {
            // The main session takes the first shape it sees at full speed: make that the
            // full-frame tile size.
            let (h, w) = (det_max_side(), det_max_side());
            let _ = det.run_nchw([1, 3, h, w], &vec![0.0_f32; 3 * h * w]);
        }
    }

    /// Providers of the text detector (if loaded) and the recognizer.
    pub fn provider_names(&self) -> (Option<&'static str>, Option<&'static str>) {
        (
            self.det_session.as_ref().map(|d| d.provider_name()),
            Some(self.rec_session.provider_name()),
        )
    }

    #[allow(dead_code)]
    pub fn provider_name(&self) -> &'static str {
        if let Some(det) = &self.det_session {
            if det.provider_name() == "directml" || self.rec_session.provider_name() == "directml" {
                return "directml";
            }
        }
        self.rec_session.provider_name()
    }

    pub fn detect_and_recognize(
        &self,
        frame: RawFrameView<'_>,
        roi: BoundingBox,
    ) -> Result<Vec<TextSpan>, Tier1Error> {
        let Some(clamped) = roi.clamp_to_frame(frame.width, frame.height) else {
            return Ok(Vec::new());
        };
        let t_det = std::time::Instant::now();
        let boxes = if crate::classical_text_det() {
            crate::classical_text_lines(frame, clamped)
        } else if let Some(det) = &self.det_session {
            detect_text_boxes_dbnet(det, frame, clamped)?
        } else {
            vec![clamped]
        };
        crate::profile("ocr-det", t_det, format_args!("boxes={}", boxes.len()));

        let t_rec = std::time::Instant::now();
        let spans = self.recognize_crops_batched(frame, &boxes)?;
        crate::profile("ocr-rec", t_rec, format_args!("spans={}", spans.len()));
        Ok(deduplicate_text_spans(spans, frame.width, frame.height))
    }

    /// Recognizes the given boxes as text lines, without running the text detector.
    pub(crate) fn recognize_boxes(
        &self,
        frame: RawFrameView<'_>,
        boxes: &[BoundingBox],
    ) -> Result<Vec<TextSpan>, Tier1Error> {
        if boxes.is_empty() {
            return Ok(Vec::new());
        }
        self.recognize_crops_batched(frame, boxes)
    }

    /// DBNet text-line boxes alone (no recognition), for evaluating other detectors.
    pub fn detect_boxes_dbnet(
        &self,
        frame: RawFrameView<'_>,
        roi: BoundingBox,
    ) -> Result<Option<Vec<BoundingBox>>, Tier1Error> {
        match (
            &self.det_session,
            roi.clamp_to_frame(frame.width, frame.height),
        ) {
            (Some(det), Some(r)) => detect_text_boxes_dbnet(det, frame, r).map(Some),
            _ => Ok(None),
        }
    }

    /// Recognizes text lines in batches. Each line is resized to height `REC_HEIGHT`, padded on
    /// the right (with its edge pixels) to its width bucket, and run alone in its batch row, so
    /// it is read without any other line in view. Lines wider than `REC_MAX_WIDTH` at that
    /// height are split into overlapping chunks and stitched back; +2 px horizontal padding
    /// avoids clipping first/last letters.
    ///
    /// On DirectML each input shape runs fastest in a session of its own (see `OrtSession`) and
    /// each session costs memory, so batches are `REC_DML_BATCH` or `REC_DML_HALF_BATCH` rows
    /// (a remainder of 6 or 7 is padded to a full batch) or single lines. `SIGHT_LOW_MEMORY=1`
    /// turns the extra sessions off, so it runs variable batches instead.
    fn recognize_crops_batched(
        &self,
        frame: RawFrameView<'_>,
        boxes: &[BoundingBox],
    ) -> Result<Vec<TextSpan>, Tier1Error> {
        let t_pre = std::time::Instant::now();
        let mut chunk_results: std::collections::BTreeMap<usize, Vec<(usize, TextSpan)>> =
            std::collections::BTreeMap::new();
        // Recognizer results to remember, by input key.
        let mut fresh: Vec<(u64, Option<(String, f32)>)> = Vec::new();
        // Per width bucket: (orig_idx, chunk_idx, chunk box, content width at height 48, cache key).
        type RecItem = (usize, usize, BoundingBox, usize, u64);
        let mut buckets: [Vec<RecItem>; REC_WIDTH_BUCKETS.len()] = Default::default();
        let mut orig_bounds: Vec<Option<BoundingBox>> = vec![None; boxes.len()];
        for (orig_idx, &b) in boxes.iter().enumerate() {
            let Some(clamped) = b.clamp_to_frame(frame.width, frame.height) else {
                continue;
            };
            if clamped.width < 4.0 || clamped.height < 4.0 {
                continue;
            }
            orig_bounds[orig_idx] = Some(clamped);
            let padded = pad_crop_horizontal(clamped, 2.0, frame.width, frame.height);
            for (chunk_idx, chunk_box) in split_long_ocr_crop(padded, frame.width, frame.height)
                .into_iter()
                .enumerate()
            {
                // A line whose exact input was recognized before is not recognized again.
                let key = rec_input_key(frame, chunk_box);
                let cached = if rec_cache_enabled() {
                    self.rec_cache
                        .lock()
                        .ok()
                        .and_then(|c| c.get(&key).cloned())
                } else {
                    None
                };
                if let Some(hit) = cached {
                    REC_CACHE_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if let Some((text, confidence)) = hit {
                        let span = TextSpan {
                            bounds: chunk_box,
                            text,
                            confidence,
                        };
                        chunk_results
                            .entry(orig_idx)
                            .or_default()
                            .push((chunk_idx, span));
                    }
                    continue;
                }
                let cw = rec_content_width(chunk_box);
                let k = REC_WIDTH_BUCKETS
                    .iter()
                    .position(|&w| cw <= w)
                    .unwrap_or(REC_WIDTH_BUCKETS.len() - 1);
                buckets[k].push((orig_idx, chunk_idx, chunk_box, cw, key));
            }
        }

        let dml =
            self.rec_session.provider_name() == "directml" && !crate::ort_backend::low_memory();
        let mut calls = 0usize;
        let mut batch_buf: Vec<f32> = Vec::new();
        for (k, items) in buckets.iter().enumerate() {
            let bucket_w = REC_WIDTH_BUCKETS[k];
            let item_elems = 3 * REC_HEIGHT * bucket_w;
            let mut start = 0;
            while start < items.len() {
                let left = items.len() - start;
                let run_n = if !dml {
                    left.min(REC_MAX_BATCH)
                } else if left >= REC_DML_BATCH - 2 {
                    REC_DML_BATCH
                } else if left >= REC_DML_HALF_BATCH {
                    REC_DML_HALF_BATCH
                } else {
                    1
                };
                let chunk = &items[start..start + run_n.min(left)];
                start += chunk.len();
                calls += 1;

                batch_buf.clear();
                batch_buf.resize(run_n * item_elems, 0.0);
                for (r, &(_, _, crop, cw, _)) in chunk.iter().enumerate() {
                    let dst = &mut batch_buf[r * item_elems..(r + 1) * item_elems];
                    render_rec_crop(frame, crop, cw, dst, bucket_w);
                }
                let t_batch = std::time::Instant::now();
                let out = self
                    .rec_session
                    .run_nchw([run_n, 3, REC_HEIGHT, bucket_w], &batch_buf);
                crate::profile(
                    "rec-batch",
                    t_batch,
                    format_args!("n={} run={run_n} w={bucket_w}", chunk.len()),
                );
                let mut decode = |shape: &[usize], out: &[f32], row: usize, it: &RecItem| {
                    if shape.len() != 3 {
                        return;
                    }
                    let (steps, classes) = (shape[1], shape[2]);
                    let Some(slice) = out.get(row * steps * classes..(row + 1) * steps * classes)
                    else {
                        return;
                    };
                    let item = &batch_buf[row * item_elems..(row + 1) * item_elems];
                    let line = LinePixels {
                        green: &item[REC_HEIGHT * bucket_w..2 * REC_HEIGHT * bucket_w],
                        row_w: bucket_w,
                        content_w: it.3.min(bucket_w),
                    };
                    let span = self.span_from_steps(slice, steps, classes, it.2, &line);
                    fresh.push((it.4, span.as_ref().map(|s| (s.text.clone(), s.confidence))));
                    if let Some(dir) = rec_dump_dir() {
                        dump_rec_crop(dir, item, bucket_w, it.3, span.as_ref());
                    }
                    if let Some(span) = span {
                        chunk_results.entry(it.0).or_default().push((it.1, span));
                    }
                };
                match out {
                    Ok((shape, out)) if shape.len() == 3 && shape[0] == run_n => {
                        for (r, it) in chunk.iter().enumerate() {
                            decode(&shape, &out, r, it);
                        }
                    }
                    _ if run_n > 1 => {
                        // Fall back to single lines (e.g. a model with a static batch of 1).
                        for (r, it) in chunk.iter().enumerate() {
                            let one = &batch_buf[r * item_elems..(r + 1) * item_elems];
                            if let Ok((shape, out)) =
                                self.rec_session.run_nchw([1, 3, REC_HEIGHT, bucket_w], one)
                            {
                                decode(&shape, &out, 0, it);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if !fresh.is_empty() {
            if let Ok(mut cache) = self.rec_cache.lock() {
                if cache.len() + fresh.len() > REC_CACHE_MAX {
                    cache.clear();
                }
                cache.extend(fresh);
            }
        }
        if crate::profile_enabled() {
            let lines: Vec<String> = buckets
                .iter()
                .zip(REC_WIDTH_BUCKETS)
                .map(|(v, w)| format!("{w}x{}", v.len()))
                .collect();
            crate::profile(
                "rec-pre",
                t_pre,
                format_args!("{} calls={calls}", lines.join(" ")),
            );
        }
        Ok(assemble_chunk_spans(chunk_results, &orig_bounds))
    }

    fn span_from_steps(
        &self,
        slice: &[f32],
        time_steps: usize,
        num_classes: usize,
        bounds: BoundingBox,
        line: &LinePixels<'_>,
    ) -> Option<TextSpan> {
        let (mut text, conf, at) = decode_ctc_greedy(slice, time_steps, num_classes, &self.charset);
        fix_lone_case(&mut text, &at, time_steps, line);
        let cleaned = text.trim();
        if cleaned.is_empty() || conf < 0.45 {
            None
        } else {
            Some(TextSpan {
                bounds,
                text: cleaned.to_string(),
                confidence: conf,
            })
        }
    }
}

static REC_DUMP_TAG: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
static REC_DUMP_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Names the image whose recognizer crops `SIGHT_REC_DUMP` writes next (the bench sets it).
pub fn set_rec_dump_tag(tag: &str) {
    if let Ok(mut t) = REC_DUMP_TAG.lock() {
        *t = tag.to_string();
    }
}

/// `SIGHT_REC_DUMP=DIR`: write every recognizer input line (as fed, `REC_HEIGHT` px high) to
/// DIR as a PPM plus a `labels.tsv` row `file<TAB>image tag<TAB>text<TAB>confidence` (teacher
/// labels for training a replacement recognizer; see tools/rec_train).
fn rec_dump_dir() -> Option<&'static Path> {
    static DIR: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let d = std::env::var_os("SIGHT_REC_DUMP").map(std::path::PathBuf::from)?;
        std::fs::create_dir_all(&d).ok()?;
        Some(d)
    })
    .as_deref()
}

fn dump_rec_crop(dir: &Path, item: &[f32], row_w: usize, w: usize, span: Option<&TextSpan>) {
    use std::io::Write;
    let (x, w) = (0, w.min(row_w));
    let plane = REC_HEIGHT * row_w;
    let mut ppm = format!("P6\n{w} {REC_HEIGHT}\n255\n").into_bytes();
    for y in 0..REC_HEIGHT {
        for dx in 0..w {
            let idx = y * row_w + x + dx;
            // Planes are B, G, R; PPM wants R, G, B.
            for c in [2usize, 1, 0] {
                ppm.push(
                    ((item[c * plane + idx] + 1.0) * 127.5)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                );
            }
        }
    }
    let seq = REC_DUMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("{seq:07}.ppm");
    if std::fs::write(dir.join(&name), ppm).is_err() {
        return;
    }
    let tag = REC_DUMP_TAG.lock().map(|t| t.clone()).unwrap_or_default();
    let (text, conf) = span.map_or((String::new(), 0.0), |s| {
        (s.text.replace(['\t', '\n'], " "), s.confidence)
    });
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("labels.tsv"))
    {
        let _ = writeln!(f, "{name}\t{tag}\t{text}\t{conf:.4}");
    }
}

/// Width of `crop` once scaled to the recognizer's input height.
fn rec_content_width(crop: BoundingBox) -> usize {
    let scale = (REC_HEIGHT as f32) / crop.height.max(1.0);
    ((crop.width * scale).round() as usize).clamp(16, REC_MAX_WIDTH)
}

/// Resizes `crop` to height `REC_HEIGHT` (bilinear, `content_w` columns, glyph aspect ratio
/// kept) into one item of a recognizer batch (`dst`: three BGR planes of `REC_HEIGHT x row_w`,
/// PaddleOCR normalization to [-1, 1]), and pads the rest of each row with its right-edge pixel.
fn render_rec_crop(
    frame: RawFrameView<'_>,
    crop: BoundingBox,
    content_w: usize,
    dst: &mut [f32],
    row_w: usize,
) {
    let plane = REC_HEIGHT * row_w;
    let scale = (REC_HEIGHT as f32) / crop.height.max(1.0);
    let max_fx = (frame.width - 1) as f32;
    let max_fy = (frame.height - 1) as f32;
    let fw = frame.width as usize;
    let content_w = content_w.min(row_w);

    // Horizontal taps are the same for every output row.
    let xs: Vec<(usize, usize, f32)> = (0..content_w)
        .map(|dx| {
            let sx = (crop.x + ((dx as f32) + 0.5) / scale).clamp(0.0, max_fx);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(fw - 1);
            (x0 * 4, x1 * 4, sx - x0 as f32)
        })
        .collect();
    let px = frame.rgba;
    let norm = |v: f32| ((v / 255.0) - 0.5) / 0.5;
    for dy in 0..REC_HEIGHT {
        let sy = (crop.y + ((dy as f32) + 0.5) / scale).clamp(0.0, max_fy);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(frame.height as usize - 1);
        let wy = sy - y0 as f32;
        let r0 = &px[y0 * fw * 4..(y0 + 1) * fw * 4];
        let r1 = &px[y1 * fw * 4..(y1 + 1) * fw * 4];
        let base = dy * row_w;
        let (mut lb, mut lg, mut lr) = (0.0_f32, 0.0_f32, 0.0_f32);
        for (dx, &(i0, i1, wx)) in xs.iter().enumerate() {
            let w00 = (1.0 - wx) * (1.0 - wy);
            let w10 = wx * (1.0 - wy);
            let w01 = (1.0 - wx) * wy;
            let w11 = wx * wy;
            let ch = |c: usize| {
                (r0[i0 + c] as f32) * w00
                    + (r0[i1 + c] as f32) * w10
                    + (r1[i0 + c] as f32) * w01
                    + (r1[i1 + c] as f32) * w11
            };
            lr = norm(ch(0));
            lg = norm(ch(1));
            lb = norm(ch(2));
            let idx = base + dx;
            dst[idx] = lb;
            dst[plane + idx] = lg;
            dst[2 * plane + idx] = lr;
        }
        for idx in base + content_w..base + row_w {
            dst[idx] = lb;
            dst[plane + idx] = lg;
            dst[2 * plane + idx] = lr;
        }
    }
}

fn assemble_chunk_spans(
    chunk_results: std::collections::BTreeMap<usize, Vec<(usize, TextSpan)>>,
    orig_bounds: &[Option<BoundingBox>],
) -> Vec<TextSpan> {
    let mut out_spans: Vec<TextSpan> = Vec::with_capacity(chunk_results.len());
    for (orig_idx, mut parts) in chunk_results {
        parts.sort_by_key(|(c_idx, _)| *c_idx);
        let Some(bounds) = orig_bounds[orig_idx] else {
            continue;
        };
        if parts.len() == 1 {
            let mut span = parts.remove(0).1;
            span.bounds = bounds;
            out_spans.push(span);
        } else {
            let texts: Vec<&str> = parts.iter().map(|(_, s)| s.text.as_str()).collect();
            let stitched = stitch_overlapping_ocr_chunks(&texts);
            let mean_conf =
                parts.iter().map(|(_, s)| s.confidence).sum::<f32>() / (parts.len() as f32);
            if !stitched.is_empty() {
                out_spans.push(TextSpan {
                    bounds,
                    text: stitched,
                    confidence: mean_conf,
                });
            }
        }
    }

    out_spans
}

/// Loads `ppocr_keys.txt` preserving literal space lines (line 95 in `en_dict.txt` is `" "`).
/// Strips ONLY `\r` and `\n`, never `.trim()`.
pub(crate) fn load_charset(keys_path: Option<&Path>) -> Vec<char> {
    if let Some(path) = keys_path {
        if let Ok(contents) = std::fs::read_to_string(path) {
            let mut raw_lines: Vec<&str> = contents.split('\n').collect();
            if raw_lines.last().copied() == Some("") {
                raw_lines.pop();
            }
            let chars: Vec<char> = raw_lines
                .into_iter()
                .filter_map(|line| line.trim_end_matches('\r').chars().next())
                .collect();
            if !chars.is_empty() {
                return chars;
            }
        }
    }
    (32u8..=126u8).map(char::from).collect()
}

fn pad_crop_horizontal(
    crop: BoundingBox,
    pad_px: f32,
    frame_width: u32,
    frame_height: u32,
) -> BoundingBox {
    let fw = frame_width as f32;
    let x0 = (crop.x - pad_px).max(0.0);
    let x1 = (crop.right() + pad_px).min(fw);
    BoundingBox::new(x0, crop.y, (x1 - x0).max(1.0), crop.height)
        .ok()
        .and_then(|b| b.clamp_to_frame(frame_width, frame_height))
        .unwrap_or(crop)
}

pub(crate) fn split_long_ocr_crop(
    crop: BoundingBox,
    frame_width: u32,
    frame_height: u32,
) -> Vec<BoundingBox> {
    let scale = (REC_HEIGHT as f32) / crop.height.max(1.0);
    let scaled_w = crop.width * scale;
    if scaled_w <= REC_MAX_WIDTH as f32 {
        return vec![crop];
    }

    let max_chunk_w = ((REC_MAX_WIDTH as f32) / scale).max(24.0);
    let overlap_w = (max_chunk_w * 0.12).clamp(12.0, 96.0);
    let step_w = (max_chunk_w - overlap_w).max(12.0);
    let mut chunks = Vec::new();
    let mut x = crop.x;
    let end_x = crop.right();

    while x < end_x {
        let w = (end_x - x).min(max_chunk_w);
        if let Ok(b) = BoundingBox::new(x, crop.y, w, crop.height) {
            if let Some(c) = b.clamp_to_frame(frame_width, frame_height) {
                chunks.push(c);
            }
        }
        if x + w >= end_x - 0.5 {
            break;
        }
        x += step_w;
    }

    if chunks.is_empty() {
        vec![crop]
    } else {
        chunks
    }
}

pub(crate) fn stitch_overlapping_ocr_chunks(chunks: &[&str]) -> String {
    let mut out = String::new();
    for &part in chunks {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if out.is_empty() {
            out.push_str(part);
            continue;
        }
        // Deduplicate overlapping suffix/prefix (case-insensitive) of length 2..=24 chars. The cut
        // runs through a letter, which is then misread on both sides ("government regu" + "nent
        // regulations"), so up to two characters at the cut may be left out for a longer overlap.
        let mut out_chars: Vec<char> = out.chars().collect();
        let part_chars: Vec<char> = part.chars().collect();
        let mut best = (0usize, 0usize, 0usize); // (length, left out before the cut, after it)
        for lost in 0..=2usize {
            for extra in 0..=2usize {
                if out_chars.len() < lost || part_chars.len() < extra {
                    continue;
                }
                let end = out_chars.len() - lost;
                let max_k = end.min(part_chars.len() - extra).min(24);
                let least = if lost + extra == 0 { 2 } else { 4 };
                let hit = (least..=max_k).rev().find(|&k| {
                    out_chars[end - k..end]
                        .iter()
                        .zip(&part_chars[extra..extra + k])
                        .all(|(a, b)| a.eq_ignore_ascii_case(b))
                });
                if let Some(k) = hit {
                    if k > best.0 + if lost + extra > best.1 + best.2 { 1 } else { 0 } {
                        best = (k, lost, extra);
                    }
                }
            }
        }
        let overlap = if best.0 > 0 { best.0 + best.2 } else { 0 };
        if best.1 > 0 {
            out_chars.truncate(out_chars.len() - best.1);
            out = out_chars.into_iter().collect();
        }
        if overlap > 0 {
            for &ch in &part_chars[overlap..] {
                out.push(ch);
            }
        } else {
            if !out.ends_with(' ') {
                out.push(' ');
            }
            out.push_str(part);
        }
    }
    out
}

/// Identifies the recognizer input `preprocess_ocr_rec` would build for `crop`: a hash of the
/// pixels its bilinear samples read, the crop's size and its sub-pixel offset. Equal keys mean
/// equal inputs (up to hash collisions), wherever the crop sits in the frame.
pub(crate) fn rec_input_key(frame: RawFrameView<'_>, crop: BoundingBox) -> u64 {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    let mix = |h: u64, v: u64| (h.rotate_left(5) ^ v).wrapping_mul(K);
    let x0 = (crop.x.max(0.0).floor() as u32).min(frame.width - 1);
    let y0 = (crop.y.max(0.0).floor() as u32).min(frame.height - 1);
    let x1 = ((crop.right().ceil() as u32) + 2).min(frame.width);
    let y1 = ((crop.bottom().ceil() as u32) + 2).min(frame.height);
    let mut h = mix(0, crop.width.to_bits() as u64);
    h = mix(h, crop.height.to_bits() as u64);
    h = mix(h, (crop.x - x0 as f32).to_bits() as u64);
    h = mix(h, (crop.y - y0 as f32).to_bits() as u64);
    // Sampling clamps at the frame's right and bottom edges, so where those are matters.
    h = mix(
        h,
        (((frame.width - x0) as u64) << 32) | (frame.height - y0) as u64,
    );
    let row_bytes = frame.width as usize * 4;
    for y in y0..y1 {
        let start = y as usize * row_bytes + x0 as usize * 4;
        let row = &frame.rgba[start..start + (x1 - x0) as usize * 4];
        let (words, rest) = row.as_chunks::<8>();
        for c in words {
            h = mix(h, u64::from_le_bytes(*c));
        }
        for &b in rest {
            h = mix(h, b as u64);
        }
    }
    h
}

fn detect_text_boxes_dbnet(
    session: &OrtSession,
    frame: RawFrameView<'_>,
    roi: BoundingBox,
) -> Result<Vec<BoundingBox>, Tier1Error> {
    if roi.width > DET_MAX_TILE_DIM || roi.height > DET_MAX_TILE_DIM {
        // 2D overlapping grid tiling (both horizontal and vertical, <= 1280x1280 with 160px overlap)
        // keeps ultrawide desktops (2560x1080), tall portrait phone screenshots (1080x2340),
        // and high-res camera photos (1920x2560) at 1:1 native pixel resolution!
        let tiles = generate_ocr_2d_tiles(roi, DET_MAX_TILE_DIM, DET_TILE_OVERLAP);
        let mut boxes = Vec::new();
        for tile in tiles {
            let mut tile_boxes = detect_dbnet_single_tile(session, frame, tile)?;
            boxes.append(&mut tile_boxes);
        }
        return Ok(merge_text_boxes(boxes, frame.width, frame.height));
    }

    detect_dbnet_single_tile(session, frame, roi)
}

pub(crate) fn generate_ocr_2d_tiles(
    roi: BoundingBox,
    max_tile_dim: f32,
    overlap: f32,
) -> Vec<BoundingBox> {
    let tw = max_tile_dim.min(roi.width);
    let th = max_tile_dim.min(roi.height);
    let xs = compute_axis_starts(roi.x, roi.width, tw, overlap);
    let ys = compute_axis_starts(roi.y, roi.height, th, overlap);

    let mut tiles = Vec::with_capacity(xs.len() * ys.len());
    for &y in &ys {
        for &x in &xs {
            if let Ok(tile) = BoundingBox::new(x, y, tw, th) {
                tiles.push(tile);
            }
        }
    }
    tiles
}

fn compute_axis_starts(origin: f32, total: f32, tile: f32, overlap: f32) -> Vec<f32> {
    if total <= tile + 1.0 {
        return vec![origin];
    }
    let stride = (tile - overlap).max(64.0);
    let mut starts = Vec::new();
    let mut pos = 0.0_f32;
    while pos + tile < total {
        starts.push(origin + pos.round());
        pos += stride;
    }
    let last = origin + (total - tile).max(0.0).round();
    if starts
        .last()
        .map(|&prev| (last - prev).abs() >= 16.0)
        .unwrap_or(true)
    {
        starts.push(last);
    }
    starts
}

fn detect_dbnet_single_tile(
    session: &OrtSession,
    frame: RawFrameView<'_>,
    roi: BoundingBox,
) -> Result<Vec<BoundingBox>, Tier1Error> {
    // Upscale tiny button crops (< 96px) by 2x for crisp small-font detection; keep normal tiles 1:1 up to 1280,
    // and pad into fixed DirectML-friendly spatial buckets (640, 960, 1280) so shaders never recompile per size!
    let max_dim = roi.width.max(roi.height);
    let scale = if max_dim < 96.0 {
        2.0
    } else if max_dim > det_max_side() as f32 {
        (det_max_side() as f32) / max_dim
    } else {
        1.0
    };

    let content_w = ((roi.width * scale).round() as usize).clamp(8, det_max_side());
    let content_h = ((roi.height * scale).round() as usize).clamp(8, det_max_side());
    let det_w = snap_det_bucket(content_w);
    let det_h = snap_det_bucket(content_h);

    let t_pre = std::time::Instant::now();
    // The 20 MB full-tile input is reused between tiles and frames (fresh zeroed allocations
    // page-fault on every write), except in low-memory mode.
    let reuse = !crate::ort_backend::low_memory();
    let mut input = if reuse {
        std::mem::take(&mut *DET_INPUT_BUF.lock().unwrap_or_else(|e| e.into_inner()))
    } else {
        Vec::new()
    };
    fill_det_input(&mut input, frame, roi, content_w, content_h, det_w, det_h);
    crate::profile("det-pre", t_pre, format_args!("{det_w}x{det_h}"));

    let t_inf = std::time::Instant::now();
    let run = session.run_nchw([1, 3, det_h, det_w], &input);
    if reuse {
        let mut slot = DET_INPUT_BUF.lock().unwrap_or_else(|e| e.into_inner());
        if slot.capacity() < input.capacity() {
            *slot = input;
        }
    }
    let (shape, prob) = run?;
    crate::profile("det-infer", t_inf, format_args!("{det_w}x{det_h}"));
    let t_post = std::time::Instant::now();
    if shape.len() < 2 {
        return Ok(Vec::new());
    }
    let out_h = shape[shape.len() - 2];
    let out_w = shape[shape.len() - 1];
    if out_h == 0 || out_w == 0 || prob.len() < out_h * out_w {
        return Ok(Vec::new());
    }

    let valid_out_w = ((content_w * out_w) / det_w).clamp(1, out_w);
    let valid_out_h = ((content_h * out_h) / det_h).clamp(1, out_h);
    let map_x = roi.width / (valid_out_w as f32);
    let map_y = roi.height / (valid_out_h as f32);
    let mut boxes = Vec::new();

    for comp in dbnet_components(&prob, out_w, valid_out_w, valid_out_h, DET_BIN_THRESH) {
        let pix_count = comp.count;
        if pix_count < 3 || (comp.score_sum / (pix_count as f32)) < DET_BOX_THRESH {
            continue;
        }
        let (min_x, max_x, min_y, max_y) = (comp.min_x, comp.max_x, comp.min_y, comp.max_y);

        let core_x = roi.x + (min_x as f32) * map_x;
        let core_y = roi.y + (min_y as f32) * map_y;
        let core_w = ((max_x - min_x + 1) as f32) * map_x;
        let core_h = ((max_y - min_y + 1) as f32) * map_y;
        if core_w < 3.0 || core_h < 3.0 {
            continue;
        }

        // DBNet unclip dilation proportional to text core height.
        let pad_y = (core_h * 0.45).clamp(3.0, 24.0);
        let pad_x = (core_h * 0.65).clamp(4.0, 32.0);
        let bx = (core_x - pad_x).max(roi.x);
        let by = (core_y - pad_y).max(roi.y);
        let br = (core_x + core_w + pad_x).min(roi.right());
        let bb = (core_y + core_h + pad_y).min(roi.bottom());

        if br - bx >= 8.0 && bb - by >= 8.0 {
            if let Ok(b) = BoundingBox::new(bx, by, br - bx, bb - by) {
                if let Some(c) = b.clamp_to_frame(frame.width, frame.height) {
                    boxes.push(c);
                }
            }
        }
    }

    // Sort top-to-bottom, left-to-right for deterministic reading order.
    sort_reading_order(&mut boxes, |b| *b);
    crate::profile("det-post", t_post, format_args!("boxes={}", boxes.len()));
    Ok(boxes)
}

/// DBNet probability-map binarization threshold (PaddleOCR `det_db_thresh`).
const DET_BIN_THRESH: f32 = 0.30;
/// Minimum mean probability of a kept text component (PaddleOCR `det_db_box_thresh`).
const DET_BOX_THRESH: f32 = 0.48;

static DET_INPUT_BUF: std::sync::Mutex<Vec<f32>> = std::sync::Mutex::new(Vec::new());

/// Per-channel normalization tables, indexed by the 8-bit sample: the detector takes BGR planes
/// normalized with the ImageNet mean/std in that order.
fn det_norm_luts() -> &'static [[f32; 256]; 3] {
    static LUTS: std::sync::OnceLock<[[f32; 256]; 3]> = std::sync::OnceLock::new();
    LUTS.get_or_init(|| {
        let mut l = [[0.0_f32; 256]; 3];
        for v in 0..256usize {
            let f = v as f32;
            l[0][v] = (f / 255.0 - 0.485) / 0.229;
            l[1][v] = (f / 255.0 - 0.456) / 0.224;
            l[2][v] = (f / 255.0 - 0.406) / 0.225;
        }
        l
    })
}

/// Nearest-neighbour resamples `roi` to `content_w x content_h`, normalizes it into the three
/// planes of a `det_w x det_h` NCHW buffer, and fills the bucket padding by repeating the last
/// column and row.
fn fill_det_input(
    input: &mut Vec<f32>,
    frame: RawFrameView<'_>,
    roi: BoundingBox,
    content_w: usize,
    content_h: usize,
    det_w: usize,
    det_h: usize,
) {
    let plane = det_w * det_h;
    // Every element is written below, so stale contents from an earlier tile don't matter.
    input.resize(3 * plane, 0.0);
    let luts = det_norm_luts();
    let sx_scale = roi.width / (content_w as f32);
    let sy_scale = roi.height / (content_h as f32);
    let max_fx = (frame.width - 1) as f32;
    let max_fy = (frame.height - 1) as f32;
    let stride = frame.width as usize * 4;

    let src_cols: Vec<usize> = (0..content_w)
        .map(|dx| (roi.x + ((dx as f32) + 0.5) * sx_scale).clamp(0.0, max_fx) as u32 as usize * 4)
        .collect();

    let (p0, rest) = input.split_at_mut(plane);
    let (p1, p2) = rest.split_at_mut(plane);
    let mut prev_sy = usize::MAX;
    for dy in 0..det_h {
        let row = dy * det_w;
        let clamped_dy = dy.min(content_h - 1);
        let sy =
            (roi.y + ((clamped_dy as f32) + 0.5) * sy_scale).clamp(0.0, max_fy) as u32 as usize;
        if sy == prev_sy {
            // Same source row as the row above (upscaling, or the bottom padding).
            for p in [&mut *p0, &mut *p1, &mut *p2] {
                p.copy_within(row - det_w..row, row);
            }
            continue;
        }
        prev_sy = sy;
        let src = &frame.rgba[sy * stride..(sy + 1) * stride];
        let r0 = &mut p0[row..row + det_w];
        let r1 = &mut p1[row..row + det_w];
        let r2 = &mut p2[row..row + det_w];
        for (dx, &off) in src_cols.iter().enumerate() {
            let px = &src[off..off + 3];
            r0[dx] = luts[0][px[2] as usize];
            r1[dx] = luts[1][px[1] as usize];
            r2[dx] = luts[2][px[0] as usize];
        }
        let last = content_w - 1;
        let (b, g, r) = (r0[last], r1[last], r2[last]);
        r0[content_w..].fill(b);
        r1[content_w..].fill(g);
        r2[content_w..].fill(r);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct DbComponent {
    min_x: usize,
    max_x: usize,
    min_y: usize,
    max_y: usize,
    score_sum: f32,
    count: usize,
}

/// 8-connected components of `prob >= thresh` inside the top-left `valid_w x valid_h` of a
/// row-major map `out_w` wide. Works on horizontal runs with a union-find over them, so each
/// probability is read once. Components come out in raster order of their first pixel.
fn dbnet_components(
    prob: &[f32],
    out_w: usize,
    valid_w: usize,
    valid_h: usize,
    thresh: f32,
) -> Vec<DbComponent> {
    struct Run {
        x0: usize,
        x1: usize,
        y: usize,
        sum: f32,
    }
    fn find(parent: &mut [u32], mut i: u32) -> u32 {
        while parent[i as usize] != i {
            let p = parent[parent[i as usize] as usize];
            parent[i as usize] = p;
            i = p;
        }
        i
    }

    let mut runs: Vec<Run> = Vec::new();
    let mut parent: Vec<u32> = Vec::new();
    let mut prev_row = 0..0;
    for y in 0..valid_h {
        let line = &prob[y * out_w..y * out_w + valid_w];
        let row_start = runs.len();
        let mut x = 0;
        while x < valid_w {
            if line[x] < thresh {
                x += 1;
                continue;
            }
            let x0 = x;
            let mut sum = 0.0_f32;
            while x < valid_w && line[x] >= thresh {
                sum += line[x];
                x += 1;
            }
            let id = runs.len() as u32;
            runs.push(Run {
                x0,
                x1: x - 1,
                y,
                sum,
            });
            parent.push(id);
            // Join every run of the row above that touches [x0 - 1, x1 + 1].
            for j in prev_row.clone() {
                let pr: &Run = &runs[j];
                if pr.x1 + 1 < x0 {
                    continue;
                }
                if pr.x0 > x {
                    break;
                }
                let (a, b) = (find(&mut parent, j as u32), find(&mut parent, id));
                if a != b {
                    let (lo, hi) = (a.min(b), a.max(b));
                    parent[hi as usize] = lo;
                }
            }
        }
        prev_row = row_start..runs.len();
    }

    let mut slot = vec![u32::MAX; runs.len()];
    let mut comps: Vec<DbComponent> = Vec::new();
    for (i, r) in runs.iter().enumerate() {
        let root = find(&mut parent, i as u32) as usize;
        if slot[root] == u32::MAX {
            slot[root] = comps.len() as u32;
            comps.push(DbComponent {
                min_x: r.x0,
                max_x: r.x1,
                min_y: r.y,
                max_y: r.y,
                score_sum: 0.0,
                count: 0,
            });
        }
        let c = &mut comps[slot[root] as usize];
        c.min_x = c.min_x.min(r.x0);
        c.max_x = c.max_x.max(r.x1);
        c.min_y = c.min_y.min(r.y);
        c.max_y = c.max_y.max(r.y);
        c.score_sum += r.sum;
        c.count += r.x1 - r.x0 + 1;
    }
    comps
}

/// Strictly transitive two-pass reading-order sort:
/// 1. Sort all items by vertical center `cy` (tie-break by `x`, then `y`).
/// 2. Partition consecutive items into horizontal lines while `|item_cy - line_cy| <= line_h * 0.5`.
/// 3. Sort each line slice strictly left-to-right by `x` (tie-break by `y`).
pub(crate) fn sort_reading_order<T>(items: &mut [T], bounds_of: impl Fn(&T) -> BoundingBox) {
    if items.len() <= 1 {
        return;
    }

    items.sort_by(|a, b| {
        let ba = bounds_of(a);
        let bb = bounds_of(b);
        let cy_a = ba.y + ba.height * 0.5;
        let cy_b = bb.y + bb.height * 0.5;
        cy_a.total_cmp(&cy_b)
            .then_with(|| ba.x.total_cmp(&bb.x))
            .then_with(|| ba.y.total_cmp(&bb.y))
    });

    let mut line_start = 0usize;
    while line_start < items.len() {
        let first_b = bounds_of(&items[line_start]);
        let line_cy = first_b.y + first_b.height * 0.5;
        let line_h = first_b.height.max(1.0);
        let mut line_end = line_start + 1;

        while line_end < items.len() {
            let next_b = bounds_of(&items[line_end]);
            let next_cy = next_b.y + next_b.height * 0.5;
            if (next_cy - line_cy).abs() <= line_h * 0.5 {
                line_end += 1;
            } else {
                break;
            }
        }

        items[line_start..line_end].sort_by(|a, b| {
            let ba = bounds_of(a);
            let bb = bounds_of(b);
            ba.x.total_cmp(&bb.x).then_with(|| ba.y.total_cmp(&bb.y))
        });

        line_start = line_end;
    }
}

fn snap_det_bucket(v: usize) -> usize {
    let max_side = det_max_side();
    if max_side < DET_MAX_SIDE && v <= max_side {
        // Reduced-resolution sweep: never pad past the configured side.
        let bucket = if v <= 640 {
            640
        } else if v <= 960 {
            960
        } else {
            1280
        };
        return bucket.min(max_side);
    }
    if v <= 640 {
        640
    } else if v <= 960 {
        960
    } else {
        1280
    }
}

pub(crate) fn deduplicate_text_spans(
    mut spans: Vec<TextSpan>,
    frame_width: u32,
    frame_height: u32,
) -> Vec<TextSpan> {
    spans.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
    let mut kept: Vec<TextSpan> = Vec::with_capacity(spans.len());

    for cand in spans {
        let c_norm = compact_alnum(&cand.text);
        let mut merged = false;
        for existing in &mut kept {
            let iou = existing.bounds.iou(&cand.bounds);
            let max_cont = existing
                .bounds
                .intersection(&cand.bounds)
                .map(|inter| {
                    let min_a = existing.bounds.area().min(cand.bounds.area()).max(1.0);
                    inter.area() / min_a
                })
                .unwrap_or(0.0);

            if iou >= 0.30 || max_cont >= 0.65 {
                let e_norm = compact_alnum(&existing.text);
                let text_same_or_sub = !c_norm.is_empty()
                    && (e_norm == c_norm
                        || (c_norm.len() >= 3 && e_norm.contains(&c_norm))
                        || (e_norm.len() >= 3 && c_norm.contains(&e_norm)));
                if text_same_or_sub || iou >= 0.55 {
                    if c_norm.len() > e_norm.len() && cand.confidence >= existing.confidence * 0.85
                    {
                        existing.text = cand.text.clone();
                    }
                    existing.confidence = existing.confidence.max(cand.confidence);
                    existing.bounds = existing
                        .bounds
                        .union(&cand.bounds)
                        .clamp_to_frame(frame_width, frame_height)
                        .unwrap_or(existing.bounds);
                    merged = true;
                    break;
                }
            }
        }
        if !merged {
            kept.push(cand);
        }
    }

    sort_reading_order(&mut kept, |s| s.bounds);
    kept
}

pub(crate) fn compact_alnum(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub(crate) fn merge_text_boxes(
    mut boxes: Vec<BoundingBox>,
    frame_width: u32,
    frame_height: u32,
) -> Vec<BoundingBox> {
    boxes.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
    let mut merged: Vec<BoundingBox> = Vec::with_capacity(boxes.len());

    for cand in boxes {
        let mut absorbed = false;
        for existing in &mut merged {
            if should_merge_seam_text_boxes(existing, &cand) {
                *existing = existing
                    .union(&cand)
                    .clamp_to_frame(frame_width, frame_height)
                    .unwrap_or(*existing);
                absorbed = true;
                break;
            }
        }
        if !absorbed {
            merged.push(cand);
        }
    }
    merged
}

fn should_merge_seam_text_boxes(a: &BoundingBox, b: &BoundingBox) -> bool {
    let line_h = a.height.min(b.height).max(1.0);
    let h_gap = (a.x.max(b.x) - a.right().min(b.right())).max(0.0);
    // Never merge distinct navbar/toolbar links separated by >= 1.15x line height.
    if h_gap >= line_h * 1.15 {
        return false;
    }
    if a.iou(b) > 0.30 {
        return true;
    }
    if let Some(inter) = a.intersection(b) {
        let min_area = a.area().min(b.area()).max(1.0);
        // Duplicate or seam-clipped fragment inside the 160px tile overlap band.
        if inter.area() / min_area >= 0.70 {
            return true;
        }
        // Long single text line split across a horizontal tile seam (aligned vertically + overlapping horizontally).
        let v_overlap = (a.bottom().min(b.bottom()) - a.y.max(b.y)).max(0.0);
        let max_h = a.height.max(b.height).max(1.0);
        let h_overlap = (a.right().min(b.right()) - a.x.max(b.x)).max(0.0);
        if v_overlap / line_h >= 0.65 && (max_h / line_h) <= 1.6 && h_overlap >= 8.0 {
            return true;
        }
    }
    false
}

/// CTC greedy decoder supporting BOTH post-softmax probability outputs (like `ppocr_rec.onnx`
/// `softmax_2.tmp_0` `[1, T, 97]`) AND raw unnormalized logits:
/// - `0` = CTC blank
/// - `1..=charset.len()` = `charset[idx - 1]`
/// - `> charset.len()` (e.g. PaddleOCR class `96` = `use_space_char`) = `' '`
pub(crate) fn decode_ctc_greedy(
    values: &[f32],
    time_steps: usize,
    num_classes: usize,
    charset: &[char],
) -> (String, f32, Vec<usize>) {
    if time_steps == 0 || num_classes < 2 || values.len() < time_steps * num_classes {
        return (String::new(), 0.0, Vec::new());
    }

    let mut out = String::new();
    let mut at = Vec::new();
    let mut prev_idx = 0usize;
    let mut conf_sum = 0.0_f32;
    let mut conf_count = 0usize;

    for t in 0..time_steps {
        let row = &values[t * num_classes..(t + 1) * num_classes];
        let mut best_idx = 0usize;
        let mut best_val = f32::NEG_INFINITY;
        let mut min_val = f32::INFINITY;
        let mut row_sum = 0.0_f32;

        for (idx, &val) in row.iter().enumerate() {
            if val > best_val {
                best_val = val;
                best_idx = idx;
            }
            if val < min_val {
                min_val = val;
            }
            row_sum += val;
        }

        if best_idx != 0 && best_idx != prev_idx {
            let already_probs =
                min_val >= -1e-3 && best_val <= 1.001 && (row_sum - 1.0).abs() <= 0.08;
            let prob = if already_probs {
                best_val.clamp(0.0, 1.0)
            } else {
                let mut exp_sum = 0.0_f32;
                for &val in row {
                    exp_sum += (val - best_val).clamp(-40.0, 0.0).exp();
                }
                if exp_sum > 0.0 {
                    (1.0 / exp_sum).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            };

            let ch_opt = if best_idx <= charset.len() {
                charset.get(best_idx - 1).copied()
            } else {
                Some(' ')
            };
            if let Some(ch) = ch_opt {
                out.push(ch);
                at.push(t);
                conf_sum += prob;
                conf_count += 1;
            }
        }
        prev_idx = best_idx;
    }

    let mean_conf = if conf_count > 0 {
        (conf_sum / (conf_count as f32)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (out, mean_conf, at)
}

/// One line as the recognizer sees it: `REC_HEIGHT` rows of `row_w` values, text in the first
/// `content_w` columns.
struct LinePixels<'a> {
    green: &'a [f32],
    row_w: usize,
    content_w: usize,
}

/// A letter standing alone whose capital has the same shape gets its case from its height: "has
/// symbol W" was read "has symbol w" now and then. Inside a word the reader has its neighbours to
/// go by; alone it only has the size. Nothing is changed unless the line has both tall and small
/// letters to compare with and the letter stands on their baseline.
fn fix_lone_case(text: &mut String, at: &[usize], time_steps: usize, line: &LinePixels<'_>) {
    const SAME_SHAPE: &str = "cosvwxz";
    let chars: Vec<char> = text.chars().collect();
    if chars.len() != at.len() || time_steps == 0 || line.content_w < 8 {
        return;
    }
    let joined = |i: Option<usize>| {
        i.and_then(|i| chars.get(i))
            .is_some_and(|c| c.is_alphanumeric() || matches!(c, '\'' | '-' | '_' | '.'))
    };
    let lone: Vec<usize> = (0..chars.len())
        .filter(|&i| {
            SAME_SHAPE.contains(chars[i].to_ascii_lowercase())
                && !joined(i.checked_sub(1))
                && !joined(Some(i + 1))
        })
        .collect();
    if lone.is_empty() {
        return;
    }
    let value = |x: usize, y: usize| line.green[y * line.row_w + x];
    let mut all: Vec<f32> = (0..REC_HEIGHT)
        .flat_map(|y| (0..line.content_w).map(move |x| (x, y)))
        .map(|(x, y)| value(x, y))
        .collect();
    all.sort_by(f32::total_cmp);
    let ground = all[all.len() / 2];
    let strongest = (all[all.len() - 1] - ground).max(ground - all[0]);
    if strongest < 0.3 {
        return;
    }
    let ink = |x: usize, y: usize| (value(x, y) - ground).abs() > strongest * 0.45;
    // First and last row with ink in the columns `x0..x1`.
    let extent = |x0: usize, x1: usize| {
        let has = |y: &usize| (x0..x1).any(|x| ink(x, *y));
        Some(((0..REC_HEIGHT).find(has)?, (0..REC_HEIGHT).rev().find(has)?))
    };
    let step = line.row_w as f32 / time_steps as f32;
    let centre = |i: usize| ((at[i] as f32 + 0.5) * step) as usize;
    let around = |i: usize, reach: f32| {
        let (c, r) = (centre(i), (step * reach).round().max(1.0) as usize);
        extent(
            c.saturating_sub(r).min(line.content_w),
            (c + r).min(line.content_w),
        )
    };
    let median = |mut v: Vec<usize>| {
        v.sort_unstable();
        (v.len() >= 2).then(|| v[v.len() / 2] as f32)
    };
    let of = |set: &str, reach: f32| -> Vec<(usize, usize)> {
        (0..chars.len())
            .filter(|i| !lone.contains(i) && set.contains(chars[*i]))
            .filter_map(|i| around(i, reach))
            .collect()
    };
    let small = of("acemnorsuvwxz", 0.5);
    let tall = of("bdfhklABDEFHKLMNPRTU", 1.0);
    let (Some(small_top), Some(base), Some(tall_top)) = (
        median(small.iter().map(|e| e.0).collect()),
        median(small.iter().map(|e| e.1).collect()),
        median(tall.iter().map(|e| e.0).collect()),
    ) else {
        return;
    };
    let rise = small_top - tall_top;
    if rise < 4.0 {
        return;
    }
    let mut fixed = chars.clone();
    for i in lone {
        // The letter's own columns: from the ink next to its place to the gaps on both sides.
        let filled = |x: usize| (0..REC_HEIGHT).any(|y| ink(x, y));
        let c = centre(i);
        let reach = step.ceil() as usize;
        let Some(start) = (0..=reach)
            .flat_map(|d| [c.saturating_sub(d), c + d])
            .find(|&x| x < line.content_w && filled(x))
        else {
            continue;
        };
        let (mut x0, mut x1) = (start, start + 1);
        while x0 > 0 && filled(x0 - 1) {
            x0 -= 1;
        }
        while x1 < line.content_w && filled(x1) {
            x1 += 1;
        }
        let Some((top, bottom)) = extent(x0, x1) else {
            continue;
        };
        if x1 - x0 > REC_HEIGHT || (bottom as f32 - base).abs() > 3.0 {
            continue; // grown together with a neighbour, or raised or lowered
        }
        let share = (small_top - top as f32) / rise;
        if (0.65..=1.25).contains(&share) {
            fixed[i] = chars[i].to_ascii_uppercase();
        } else if (-0.25..=0.25).contains(&share) {
            fixed[i] = chars[i].to_ascii_lowercase();
        }
    }
    if fixed != chars {
        *text = fixed.into_iter().collect();
    }
}

// ============================================================================
// Offline Zero-Download 5x7 Bitmap Font + Segmentation OCR (used ONLY when ONNX OCR is absent)
// ============================================================================

const FONT_5X7: &[(char, [u8; 7])] = &[
    (
        'A',
        [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
    ),
    (
        'B',
        [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
    ),
    (
        'C',
        [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
    ),
    (
        'D',
        [
            0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100,
        ],
    ),
    (
        'E',
        [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
    ),
    (
        'F',
        [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
    ),
    (
        'G',
        [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110,
        ],
    ),
    (
        'H',
        [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
    ),
    (
        'I',
        [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
    ),
    (
        'J',
        [
            0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100,
        ],
    ),
    (
        'K',
        [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
    ),
    (
        'L',
        [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
    ),
    (
        'M',
        [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
    ),
    (
        'N',
        [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
    ),
    (
        'O',
        [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
    ),
    (
        'P',
        [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
    ),
    (
        'Q',
        [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
    ),
    (
        'R',
        [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
    ),
    (
        'S',
        [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
    ),
    (
        'T',
        [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
    ),
    (
        'U',
        [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
    ),
    (
        'V',
        [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
    ),
    (
        'W',
        [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001,
        ],
    ),
    (
        'X',
        [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
    ),
    (
        'Y',
        [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
    ),
    (
        'Z',
        [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
    ),
    (
        '0',
        [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
    ),
    (
        '1',
        [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
    ),
    (
        '2',
        [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
    ),
    (
        '3',
        [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
    ),
    (
        '4',
        [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
    ),
    (
        '5',
        [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
    ),
    (
        '6',
        [
            0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
    ),
    (
        '7',
        [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
    ),
    (
        '8',
        [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
    ),
    (
        '9',
        [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110,
        ],
    ),
    (
        '-',
        [
            0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000,
        ],
    ),
    (
        '+',
        [
            0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000,
        ],
    ),
    (
        '.',
        [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100,
        ],
    ),
    (
        ':',
        [
            0b00000, 0b01100, 0b01100, 0b00000, 0b01100, 0b01100, 0b00000,
        ],
    ),
    (
        '/',
        [
            0b00001, 0b00010, 0b00100, 0b00100, 0b01000, 0b10000, 0b00000,
        ],
    ),
];

pub fn render_text_5x7(
    frame: &mut RawFrame,
    x0: u32,
    y0: u32,
    scale: u32,
    text: &str,
    color: [u8; 4],
) {
    let s = scale.max(1);
    let mut cursor_x = x0;
    for ch in text.chars() {
        let upper = ch.to_ascii_uppercase();
        if upper == ' ' {
            cursor_x = cursor_x.saturating_add(4 * s);
            continue;
        }
        if let Some((_, rows)) = FONT_5X7.iter().find(|&&(c, _)| c == upper) {
            for (ry, &bits) in rows.iter().enumerate() {
                for rx in 0..5u32 {
                    if (bits >> (4 - rx)) & 1 == 1 {
                        for sy in 0..s {
                            for sx in 0..s {
                                let px = cursor_x + rx * s + sx;
                                let py = y0 + (ry as u32) * s + sy;
                                if px < frame.width && py < frame.height {
                                    let idx = ((py as usize) * (frame.width as usize)
                                        + (px as usize))
                                        * 4;
                                    frame.rgba[idx..idx + 4].copy_from_slice(&color);
                                }
                            }
                        }
                    }
                }
            }
            cursor_x = cursor_x.saturating_add(6 * s);
        } else {
            cursor_x = cursor_x.saturating_add(4 * s);
        }
    }
}

pub(crate) struct GlyphOcr;

impl GlyphOcr {
    pub fn recognize_region(frame: RawFrameView<'_>, roi: BoundingBox) -> Vec<TextSpan> {
        let Some(clamped) = roi.clamp_to_frame(frame.width, frame.height) else {
            return Vec::new();
        };
        let x0 = clamped.x as u32;
        let y0 = clamped.y as u32;
        let w = (clamped.width as u32).min(frame.width - x0) as usize;
        let h = (clamped.height as u32).min(frame.height - y0) as usize;
        if w < 5 || h < 5 {
            return Vec::new();
        }

        let inset_x = if w >= 36 && h >= 28 {
            4usize
        } else if w >= 24 && h >= 22 {
            2usize
        } else {
            0usize
        };
        let inset_y = if h >= 28 {
            4usize
        } else if h >= 22 {
            2usize
        } else {
            0usize
        };
        let iw = w - 2 * inset_x;
        let ih = h - 2 * inset_y;
        if iw < 5 || ih < 5 {
            return Vec::new();
        }

        let mut luma = vec![0.0_f32; iw * ih];
        let mut border_sum = 0.0_f32;
        let mut border_cnt = 0u32;
        let mut min_l = 255.0_f32;
        let mut max_l = 0.0_f32;

        for y in 0..ih {
            for x in 0..iw {
                let l = frame.luma_at(x0 + (inset_x + x) as u32, y0 + (inset_y + y) as u32);
                luma[y * iw + x] = l;
                min_l = min_l.min(l);
                max_l = max_l.max(l);
                if x == 0 || x == iw - 1 || y == 0 || y == ih - 1 {
                    border_sum += l;
                    border_cnt += 1;
                }
            }
        }

        if max_l - min_l < 35.0 {
            return Vec::new();
        }
        let bg_luma = border_sum / (border_cnt.max(1) as f32);
        let dark_ink = (bg_luma - min_l) >= (max_l - bg_luma);
        let threshold = if dark_ink {
            bg_luma - (bg_luma - min_l) * 0.45
        } else {
            bg_luma + (max_l - bg_luma) * 0.45
        };

        let mut fg = vec![false; iw * ih];
        let mut row_counts = vec![0usize; ih];
        for (y, row_count) in row_counts.iter_mut().enumerate() {
            let mut cnt = 0usize;
            for x in 0..iw {
                let l = luma[y * iw + x];
                let is_fg = if dark_ink {
                    l < threshold
                } else {
                    l > threshold
                };
                if is_fg {
                    fg[y * iw + x] = true;
                    cnt += 1;
                }
            }
            *row_count = cnt;
        }

        let mut bands: Vec<(usize, usize)> = Vec::new();
        let mut in_band = false;
        let mut band_start = 0usize;
        for (y, &cnt) in row_counts.iter().enumerate() {
            let active = cnt >= 2 && cnt < (iw * 9) / 10;
            if active && !in_band {
                in_band = true;
                band_start = y;
            } else if !active && in_band {
                if y - band_start >= 5 {
                    bands.push((band_start, y));
                }
                in_band = false;
            }
        }
        if in_band && ih - band_start >= 5 {
            bands.push((band_start, ih));
        }

        let mut spans = Vec::new();
        for (by0, by1) in bands {
            if let Some(span) =
                recognize_line_band(&fg, iw, x0 + inset_x as u32, y0 + inset_y as u32, by0, by1)
            {
                spans.push(span);
            }
        }
        spans
    }
}

fn recognize_line_band(
    fg: &[bool],
    iw: usize,
    origin_x: u32,
    origin_y: u32,
    by0: usize,
    by1: usize,
) -> Option<TextSpan> {
    let band_h = by1 - by0;
    let mut col_counts = vec![0usize; iw];
    for (x, col_count) in col_counts.iter_mut().enumerate() {
        let mut cnt = 0usize;
        for y in by0..by1 {
            if fg[y * iw + x] {
                cnt += 1;
            }
        }
        *col_count = cnt;
    }

    let mut char_runs: Vec<(usize, usize)> = Vec::new();
    let mut in_char = false;
    let mut c_start = 0usize;
    for (x, &cnt) in col_counts.iter().enumerate() {
        if cnt > 0 && !in_char {
            in_char = true;
            c_start = x;
        } else if cnt == 0 && in_char {
            if x - c_start >= 1 {
                char_runs.push((c_start, x));
            }
            in_char = false;
        }
    }
    if in_char && iw - c_start >= 1 {
        char_runs.push((c_start, iw));
    }

    let line_h = band_h as f32;
    let mut split_runs: Vec<(usize, usize)> = Vec::with_capacity(char_runs.len());
    for &(a, b) in &char_runs {
        let w = (b - a) as f32;
        if w >= line_h * 1.25 && w <= line_h * 2.6 {
            let parts = ((w / (line_h * 0.72)).round() as usize).clamp(2, 4);
            for p in 0..parts {
                let sa = a + (p * (b - a)) / parts;
                let sb = a + ((p + 1) * (b - a)) / parts;
                if sb > sa {
                    split_runs.push((sa, sb));
                }
            }
        } else {
            split_runs.push((a, b));
        }
    }
    let char_runs = split_runs;

    if char_runs.is_empty() || char_runs.len() > 64 {
        return None;
    }

    let mut widths: Vec<usize> = char_runs.iter().map(|&(a, b)| b - a).collect();
    widths.sort_unstable();
    let median_w = widths[widths.len() / 2].max(2);
    let space_gap = ((median_w as f32) * 0.65).max(3.0);

    let mut text = String::new();
    let mut conf_sum = 0.0_f32;
    let mut char_count = 0usize;
    let mut prev_end: Option<usize> = None;

    for &(cx0, cx1) in &char_runs {
        if (cx1 - cx0) as f32 > (band_h as f32) * 2.6 {
            continue;
        }
        let mut cy0 = by1;
        let mut cy1 = by0;
        for y in by0..by1 {
            for x in cx0..cx1 {
                if fg[y * iw + x] {
                    cy0 = cy0.min(y);
                    cy1 = cy1.max(y + 1);
                }
            }
        }
        if cy1 <= cy0 {
            continue;
        }

        if let Some(pe) = prev_end {
            if (cx0.saturating_sub(pe)) as f32 >= space_gap && !text.is_empty() {
                text.push(' ');
            }
        }

        let (ch, score) = match_glyph_5x7(fg, iw, cx0, cy0, cx1, cy1, band_h);
        if score >= 0.45 {
            text.push(ch);
            conf_sum += score;
            char_count += 1;
            prev_end = Some(cx1);
        }
    }

    if char_count == 0 {
        return None;
    }
    let mean_conf = (conf_sum / (char_count as f32)).clamp(0.0, 1.0);
    if mean_conf < 0.56 {
        return None;
    }

    let first_x = char_runs.first()?.0;
    let last_x = char_runs.last()?.1;
    let bounds = BoundingBox::new(
        (origin_x + first_x as u32) as f32,
        (origin_y + by0 as u32) as f32,
        (last_x - first_x).max(1) as f32,
        band_h.max(1) as f32,
    )
    .ok()?;

    Some(TextSpan {
        bounds,
        text: text.trim().to_string(),
        confidence: mean_conf,
    })
}

fn match_glyph_5x7(
    fg: &[bool],
    iw: usize,
    cx0: usize,
    cy0: usize,
    cx1: usize,
    cy1: usize,
    band_h: usize,
) -> (char, f32) {
    let cw = (cx1 - cx0) as f32;
    let ch_h = (cy1 - cy0) as f32;

    let mut grid = [0.0_f32; 35];
    for gy in 0..7usize {
        let sy0 = cy0 + ((gy * (cy1 - cy0)) / 7);
        let sy1 = (cy0 + (((gy + 1) * (cy1 - cy0)) / 7)).max(sy0 + 1).min(cy1);
        for gx in 0..5usize {
            let sx0 = cx0 + ((gx * (cx1 - cx0)) / 5);
            let sx1 = (cx0 + (((gx + 1) * (cx1 - cx0)) / 5)).max(sx0 + 1).min(cx1);
            let mut on = 0u32;
            let mut tot = 0u32;
            for y in sy0..sy1 {
                for x in sx0..sx1 {
                    if fg[y * iw + x] {
                        on += 1;
                    }
                    tot += 1;
                }
            }
            grid[gy * 5 + gx] = if tot > 0 {
                (on as f32) / (tot as f32)
            } else {
                0.0
            };
        }
    }

    let height_ratio = ch_h / (band_h.max(1) as f32);
    let aspect = cw / ch_h.max(1.0);

    let mut best_char = '?';
    let mut best_score = 0.0_f32;

    for &(candidate, rows) in FONT_5X7 {
        let mut inter = 0.0_f32;
        let mut union = 0.0_f32;
        let mut match_cells = 0.0_f32;
        let mut tmpl_min_x = 5usize;
        let mut tmpl_max_x = 0usize;
        let mut tmpl_min_y = 7usize;
        let mut tmpl_max_y = 0usize;

        for (ry, &bits) in rows.iter().enumerate() {
            for rx in 0..5usize {
                if ((bits >> (4 - rx)) & 1) == 1 {
                    tmpl_min_x = tmpl_min_x.min(rx);
                    tmpl_max_x = tmpl_max_x.max(rx + 1);
                    tmpl_min_y = tmpl_min_y.min(ry);
                    tmpl_max_y = tmpl_max_y.max(ry + 1);
                }
            }
        }
        let tw = (tmpl_max_x.saturating_sub(tmpl_min_x)).max(1);
        let th = (tmpl_max_y.saturating_sub(tmpl_min_y)).max(1);

        for gy in 0..7usize {
            let ty = (tmpl_min_y + (gy * th) / 7).min(6);
            for gx in 0..5usize {
                let tx = (tmpl_min_x + (gx * tw) / 5).min(4);
                let tv = if ((rows[ty] >> (4 - tx)) & 1) == 1 {
                    1.0_f32
                } else {
                    0.0_f32
                };
                let gv = grid[gy * 5 + gx];
                inter += gv.min(tv);
                union += gv.max(tv);
                match_cells += 1.0 - (gv - tv).abs();
            }
        }

        let iou = if union > 0.0 { inter / union } else { 0.0 };
        let acc = match_cells / 35.0;

        let expected_aspect = (tw as f32) / (th as f32);
        let aspect_penalty = ((aspect - expected_aspect).abs() * 0.25).min(0.35);
        let expected_height_ratio = (th as f32) / 7.0;
        let height_penalty = ((height_ratio - expected_height_ratio).abs() * 0.3).min(0.3);

        let score = (0.65 * iou + 0.35 * acc - aspect_penalty - height_penalty).clamp(0.0, 1.0);
        if score > best_score {
            best_score = score;
            best_char = candidate;
        }
    }

    (best_char, best_score)
}

/// Splits horizontally merged single-line OCR [`TextSpan`]s at explicit `|` delimiters or wide
/// background valleys (e.g., `"SIGN UP | LOG IN"`, `"File  Edit  View"`, or adjacent icon captions).
pub fn split_merged_horizontal_spans(
    frame: RawFrameView<'_>,
    spans: Vec<TextSpan>,
    icons: &[BoundingBox],
) -> Vec<TextSpan> {
    let mut out = Vec::with_capacity(spans.len());
    for span in spans {
        if span.bounds.width < span.bounds.height * 2.8 || span.text.trim().len() < 4 {
            out.push(span);
            continue;
        }
        if let Some(parts) = try_split_horizontal_span(frame, &span, icons) {
            out.extend(parts);
        } else {
            out.push(span);
        }
    }
    out
}

fn try_split_horizontal_span(
    frame: RawFrameView<'_>,
    span: &TextSpan,
    icons: &[BoundingBox],
) -> Option<Vec<TextSpan>> {
    let clamped = span.bounds.clamp_to_frame(frame.width, frame.height)?;
    let x0 = (clamped.x as usize).min(frame.width as usize);
    let y0 = (clamped.y as usize).min(frame.height as usize);
    let x1 = (clamped.right().ceil() as usize).min(frame.width as usize);
    let y1 = (clamped.bottom().ceil() as usize).min(frame.height as usize);
    let w = x1.saturating_sub(x0);
    let h = y1.saturating_sub(y0);
    if w < 12 || h < 4 {
        return None;
    }

    // Estimate background luma via 64-bin histogram median over the top & bottom border rows.
    let mut hist = [0u32; 64];
    let mut total_px = 0u32;
    let luma_at = |x: usize, y: usize| -> i32 {
        let p = frame.rgba_at(x as u32, y as u32);
        ((p[0] as i32 * 77 + p[1] as i32 * 150 + p[2] as i32 * 29) >> 8).clamp(0, 255)
    };
    for &y in &[y0, y1 - 1] {
        for x in x0..x1 {
            let l = luma_at(x, y);
            hist[(l >> 2) as usize] += 1;
            total_px += 1;
        }
    }
    let mut acc = 0u32;
    let mut bg_luma = 128i32;
    let half = total_px / 2;
    for (bin, &cnt) in hist.iter().enumerate() {
        acc += cnt;
        if acc >= half {
            bg_luma = (bin as i32) * 4 + 2;
            break;
        }
    }

    // Column ink profile.
    let mut col_ink = vec![false; w];
    for (dx, slot) in col_ink.iter_mut().enumerate() {
        let x = x0 + dx;
        for y in y0..y1 {
            if (luma_at(x, y) - bg_luma).abs() >= 22 {
                *slot = true;
                break;
            }
        }
    }

    let first_ink = col_ink.iter().position(|&b| b).unwrap_or(0);
    let last_ink = col_ink.iter().rposition(|&b| b).unwrap_or(w - 1);
    if last_ink <= first_ink {
        return None;
    }

    // Case A: Explicit '|' delimiters.
    if span.text.contains('|') {
        let segments: Vec<&str> = span
            .text
            .split('|')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if segments.len() >= 2 {
            // Find ink clusters separated by gaps >= (0.35 * h).max(2.0).
            // Also ignore isolated 1-2px thin '|' separator columns when clustering.
            let mut filtered_ink = col_ink.clone();
            let mut i = first_ink;
            while i <= last_ink {
                if filtered_ink[i] {
                    let start = i;
                    while i <= last_ink && filtered_ink[i] {
                        i += 1;
                    }
                    let run_w = i - start;
                    let left_gap = start > first_ink && !filtered_ink[start - 1];
                    let right_gap = i <= last_ink && !filtered_ink[i];
                    if run_w <= 2 && left_gap && right_gap {
                        filtered_ink[start..i].fill(false);
                    }
                } else {
                    i += 1;
                }
            }

            let min_gap = ((span.bounds.height * 0.35) as usize).max(2);
            let clusters = extract_ink_clusters(&filtered_ink, first_ink, last_ink, min_gap);
            if clusters.len() == segments.len() {
                let mut out = Vec::with_capacity(segments.len());
                for (seg, (c0, c1)) in segments.iter().zip(clusters.iter()) {
                    let bx = (x0 + *c0) as f32;
                    let bw = ((*c1 - *c0 + 1) as f32).max(4.0);
                    if let Ok(bounds) = BoundingBox::new(bx, span.bounds.y, bw, span.bounds.height)
                    {
                        out.push(TextSpan {
                            bounds,
                            text: (*seg).to_string(),
                            confidence: span.confidence,
                        });
                    }
                }
                if out.len() >= 2 {
                    return Some(out);
                }
            }

            // Fallback: proportional glyph widths.
            let total_chars: usize = segments.iter().map(|s| s.chars().count().max(1)).sum();
            let mut cursor = (x0 + first_ink) as f32;
            let ink_span = ((last_ink - first_ink + 1) as f32).max(4.0);
            let mut out = Vec::with_capacity(segments.len());
            for seg in segments {
                let frac = (seg.chars().count().max(1) as f32) / (total_chars as f32);
                let seg_w = (ink_span * frac).max(4.0);
                if let Ok(bounds) =
                    BoundingBox::new(cursor, span.bounds.y, seg_w, span.bounds.height)
                {
                    out.push(TextSpan {
                        bounds,
                        text: seg.to_string(),
                        confidence: span.confidence,
                    });
                }
                cursor += seg_w;
            }
            return (out.len() >= 2).then_some(out);
        }
    }

    // Case B: Wide background valleys without '|'.
    let tokens: Vec<(usize, usize, &str)> = collect_word_spans(&span.text);
    if tokens.len() < 2 {
        return None;
    }

    // Collect internal background gaps [g0, g1) inside [first_ink..=last_ink].
    let mut split_gaps: Vec<(usize, usize)> = Vec::new();
    let mut i = first_ink;
    while i <= last_ink {
        if !col_ink[i] {
            let g0 = i;
            while i <= last_ink && !col_ink[i] {
                i += 1;
            }
            let g1 = i;
            let gap_w = (g1 - g0) as f32;
            let gap_x = (x0 + (g0 + g1) / 2) as f32;
            let wide_valley = gap_w > 1.35 * span.bounds.height;
            let icon_split = gap_w >= 0.95 * span.bounds.height
                && has_distinct_icons_around(icons, gap_x, span.bounds);
            if wide_valley || icon_split {
                split_gaps.push((g0, g1));
            }
        } else {
            i += 1;
        }
    }

    if split_gaps.is_empty() {
        return None;
    }

    // Build sub-intervals of ink between split gaps.
    let mut intervals: Vec<(usize, usize)> = Vec::new();
    let mut cur_start = first_ink;
    for &(g0, g1) in &split_gaps {
        if g0 > cur_start {
            intervals.push((cur_start, g0 - 1));
        }
        cur_start = g1;
    }
    if cur_start <= last_ink {
        intervals.push((cur_start, last_ink));
    }
    if intervals.len() < 2 {
        return None;
    }

    // Trim each interval to actual ink bounds.
    let mut trimmed_intervals: Vec<(usize, usize)> = Vec::new();
    for (s, e) in intervals {
        let ts = (s..=e).find(|&k| col_ink[k]);
        let te = (s..=e).rfind(|&k| col_ink[k]);
        if let (Some(a), Some(b)) = (ts, te) {
            trimmed_intervals.push((a, b));
        }
    }
    if trimmed_intervals.len() < 2 {
        return None;
    }

    // Map whitespace-separated tokens to intervals by normalized horizontal midpoint.
    let text_len = span.text.chars().count().max(1) as f32;
    let ink_w = ((last_ink - first_ink + 1) as f32).max(1.0);
    let mut buckets: Vec<Vec<&str>> = vec![Vec::new(); trimmed_intervals.len()];

    for &(char_start, char_end, tok) in &tokens {
        let mid_frac = ((char_start + char_end) as f32 * 0.5) / text_len;
        let tok_x = first_ink as f32 + mid_frac * ink_w;
        let best_idx = trimmed_intervals
            .iter()
            .enumerate()
            .min_by(|(_, (a0, a1)), (_, (b0, b1))| {
                let da = dist_to_interval(tok_x, *a0 as f32, *a1 as f32);
                let db = dist_to_interval(tok_x, *b0 as f32, *b1 as f32);
                da.total_cmp(&db)
            })
            .map(|(idx, _)| idx)
            .unwrap_or(0);
        buckets[best_idx].push(tok);
    }

    if buckets.iter().any(|b| b.is_empty()) {
        return None;
    }

    let mut out = Vec::with_capacity(trimmed_intervals.len());
    for ((a, b), words) in trimmed_intervals.into_iter().zip(buckets) {
        let bx = (x0 + a) as f32;
        let bw = ((b - a + 1) as f32).max(4.0);
        if let Ok(bounds) = BoundingBox::new(bx, span.bounds.y, bw, span.bounds.height) {
            out.push(TextSpan {
                bounds,
                text: words.join(" "),
                confidence: span.confidence,
            });
        }
    }
    (out.len() >= 2).then_some(out)
}

fn extract_ink_clusters(
    col_ink: &[bool],
    first_ink: usize,
    last_ink: usize,
    min_gap: usize,
) -> Vec<(usize, usize)> {
    let mut clusters: Vec<(usize, usize)> = Vec::new();
    let mut i = first_ink;
    while i <= last_ink {
        if col_ink[i] {
            let s = i;
            while i <= last_ink && col_ink[i] {
                i += 1;
            }
            let e = i - 1;
            if let Some(prev) = clusters.last_mut() {
                if s.saturating_sub(prev.1 + 1) < min_gap {
                    prev.1 = e;
                    continue;
                }
            }
            clusters.push((s, e));
        } else {
            i += 1;
        }
    }
    clusters
}

fn has_distinct_icons_around(icons: &[BoundingBox], gap_x: f32, span_box: BoundingBox) -> bool {
    let mut has_left = false;
    let mut has_right = false;
    for icon in icons {
        if icon.bottom() <= span_box.bottom() + 8.0 && icon.y >= span_box.y - 120.0 {
            let icx = icon.center().0;
            if icx < gap_x && icx >= span_box.x - 24.0 {
                has_left = true;
            } else if icx > gap_x && icx <= span_box.right() + 24.0 {
                has_right = true;
            }
        }
    }
    has_left && has_right
}

fn collect_word_spans(text: &str) -> Vec<(usize, usize, &str)> {
    let mut out = Vec::new();
    let mut start: Option<(usize, usize)> = None;
    let mut char_idx = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        if ch.is_whitespace() {
            if let Some((b0, c0)) = start.take() {
                out.push((c0, char_idx, &text[b0..byte_idx]));
            }
        } else if start.is_none() {
            start = Some((byte_idx, char_idx));
        }
        char_idx += 1;
    }
    if let Some((b0, c0)) = start {
        out.push((c0, char_idx, &text[b0..]));
    }
    out
}

fn dist_to_interval(x: f32, a: f32, b: f32) -> f32 {
    if x < a {
        a - x
    } else if x > b {
        x - b
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn pieces_of_a_long_line_join_over_a_letter_cut_in_two() {
        let join = |a: &str, b: &str| stitch_overlapping_ocr_chunks(&[a, b]);
        assert_eq!(
            join("influence government regu", "nent regulations (mutable.cc)"),
            "influence government regulations (mutable.cc)"
        );
        assert_eq!(
            join("local and remote access (bo)", "ccess (bosch.com)"),
            "local and remote access (bosch.com)"
        );
        assert_eq!(join("Code of Co", "le of Conduct"), "Code of Conduct");
        assert_eq!(join("one two", "three four"), "one two three four");
        assert_eq!(join("hello wor", "world"), "hello world");
    }

    #[test]
    fn a_lone_letter_gets_its_case_from_its_height() {
        // Every character is a block of 5 columns in a step of 8: tall ones start at row 8, small
        // ones at row 18, all end at row 38.
        let read = |text: &str, tall: &[usize], bottom: usize| {
            let n = text.chars().count();
            let row_w = n * 8;
            let mut green = vec![1.0_f32; REC_HEIGHT * row_w];
            for (i, c) in text.chars().enumerate().filter(|(_, c)| *c != ' ') {
                let lone = c == 'w' || c == 'W';
                let is_tall = "hbl".contains(c) || lone && tall.contains(&i);
                let last = if lone { bottom } else { 38 };
                for y in (if is_tall { 8 } else { 18 })..=last {
                    for x in i * 8 + 1..i * 8 + 6 {
                        green[y * row_w + x] = -1.0;
                    }
                }
            }
            let line = LinePixels {
                green: &green,
                row_w,
                content_w: row_w,
            };
            let mut out = text.to_string();
            fix_lone_case(&mut out, &(0..n).collect::<Vec<_>>(), n, &line);
            out
        };
        assert_eq!(read("has symbol w (nn", &[11], 38), "has symbol W (nn");
        assert_eq!(read("has symbol W (nn", &[], 38), "has symbol w (nn");
        assert_eq!(read("has symbol W (nn", &[11], 38), "has symbol W (nn");
        // raised above the line: a footnote, not a letter of it
        assert_eq!(read("has symbol w (nn", &[11], 28), "has symbol w (nn");
        // nothing tall to compare with
        assert_eq!(read("nun w nn", &[4], 38), "nun w nn");
    }

    #[test]
    fn ctc_greedy_decoder_handles_both_logits_and_post_softmax_probs_with_space_token() {
        let charset = vec!['A', 'B', 'C', 'S', 'V', 'E'];
        // Raw logits test: [S, S, blank, A, V, E, E] -> "SAVE"
        let seq = [4usize, 4, 0, 1, 5, 6, 6];
        let num_classes = 7usize;
        let mut logits = vec![-5.0_f32; seq.len() * num_classes];
        for (t, &cls) in seq.iter().enumerate() {
            logits[t * num_classes + cls] = 5.0;
        }

        let (text, conf, at) = decode_ctc_greedy(&logits, seq.len(), num_classes, &charset);
        assert_eq!(text, "SAVE");
        assert_eq!(at, [0, 3, 4, 5]);
        assert!(conf > 0.95, "expected >0.95, got {conf}");

        // Post-softmax probabilities test including PaddleOCR trailing space class (charset.len() + 1 = 7):
        // [S(4), A(1), V(5), E(6), space(7), A(1)] -> "SAVE A"
        let prob_seq = [4usize, 1, 5, 6, 7, 1];
        let prob_classes = 8usize;
        let mut probs = vec![0.01_f32 / 7.0; prob_seq.len() * prob_classes];
        for (t, &cls) in prob_seq.iter().enumerate() {
            probs[t * prob_classes + cls] = 0.99;
        }
        let (p_text, p_conf, _) = decode_ctc_greedy(&probs, prob_seq.len(), prob_classes, &charset);
        assert_eq!(p_text, "SAVE A");
        assert!(p_conf > 0.98, "expected >0.98, got {p_conf}");
    }

    #[test]
    fn built_in_glyph_ocr_reads_rendered_ui_labels() {
        let mut frame = RawFrame::solid(240, 80, [30, 110, 230, 255], 100);
        render_text_5x7(&mut frame, 24, 24, 2, "SAVE FILE", [255, 255, 255, 255]);

        let roi = BoundingBox::new(0.0, 0.0, 240.0, 80.0).unwrap();
        let spans = GlyphOcr::recognize_region(frame.as_view(), roi);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].text, "SAVE FILE");
        assert!(spans[0].confidence > 0.85, "got {}", spans[0].confidence);
    }

    #[test]
    fn ocr_2d_tiling_covers_portrait_and_merges_seam_split_lines() {
        // Portrait 1080x2340 phone screenshot -> 1x2 tiles; 1920x2560 camera photo -> 2x3 tiles.
        let portrait = BoundingBox::new(0.0, 0.0, 1080.0, 2340.0).unwrap();
        let p_tiles = generate_ocr_2d_tiles(portrait, DET_MAX_TILE_DIM, DET_TILE_OVERLAP);
        assert_eq!(p_tiles.len(), 2);
        assert!((p_tiles.last().unwrap().bottom() - 2340.0).abs() < 1e-3);

        let camera = BoundingBox::new(0.0, 0.0, 1920.0, 2560.0).unwrap();
        let c_tiles = generate_ocr_2d_tiles(camera, DET_MAX_TILE_DIM, DET_TILE_OVERLAP);
        assert_eq!(c_tiles.len(), 6);
        assert!((c_tiles.last().unwrap().right() - 1920.0).abs() < 1e-3);
        assert!((c_tiles.last().unwrap().bottom() - 2560.0).abs() < 1e-3);

        // Wide BIOS header split across horizontal tile seam [0..1280] and [1120..1920] reunites into 1 box!
        let left_half = BoundingBox::new(180.0, 40.0, 1100.0, 24.0).unwrap();
        let right_half = BoundingBox::new(1120.0, 41.0, 560.0, 24.0).unwrap();
        let separate_btn = BoundingBox::new(200.0, 120.0, 140.0, 28.0).unwrap();
        let merged = merge_text_boxes(vec![left_half, right_half, separate_btn], 1920, 2560);
        assert_eq!(merged.len(), 2);
        assert!((merged[0].x - 180.0).abs() < 1e-3);
        assert!((merged[0].right() - 1680.0).abs() < 1e-3);
    }

    #[test]
    fn reading_order_sort_is_transitive_on_dense_jittered_boxes() {
        // Construct 200 boxes with gradually drifting y-coordinates that previously tripped
        // Rust's intransitive sort_by panic on dense desktops.
        let mut boxes: Vec<BoundingBox> = (0..200)
            .map(|i| {
                let x = ((i * 73) % 1800) as f32;
                let y = (i as f32) * 3.5;
                let h = 16.0 + ((i % 5) as f32) * 4.0;
                BoundingBox::new(x, y, 80.0, h).unwrap()
            })
            .collect();

        sort_reading_order(&mut boxes, |b| *b);
        assert_eq!(boxes.len(), 200);

        // Verify simple 2-line reading order: top line left-to-right, then bottom line left-to-right.
        let mut two_lines = vec![
            BoundingBox::new(200.0, 102.0, 50.0, 20.0).unwrap(),
            BoundingBox::new(10.0, 100.0, 50.0, 20.0).unwrap(),
            BoundingBox::new(220.0, 12.0, 50.0, 20.0).unwrap(),
            BoundingBox::new(20.0, 10.0, 50.0, 20.0).unwrap(),
        ];
        sort_reading_order(&mut two_lines, |b| *b);
        assert!((two_lines[0].x - 20.0).abs() < 1e-3 && (two_lines[0].y - 10.0).abs() < 1e-3);
        assert!((two_lines[1].x - 220.0).abs() < 1e-3 && (two_lines[1].y - 12.0).abs() < 1e-3);
        assert!((two_lines[2].x - 10.0).abs() < 1e-3 && (two_lines[2].y - 100.0).abs() < 1e-3);
        assert!((two_lines[3].x - 200.0).abs() < 1e-3 && (two_lines[3].y - 102.0).abs() < 1e-3);
    }

    /// Small deterministic PRNG so the tests need no extra crate.
    fn lcg(state: &mut u64) -> u32 {
        *state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (*state >> 33) as u32
    }

    #[test]
    fn dbnet_run_components_match_pixel_flood_fill() {
        let mut seed = 7_u64;
        for case in 0..40 {
            let out_w = 37 + case % 13;
            let out_h = 29 + case % 7;
            let valid_w = out_w - case % 5;
            let valid_h = out_h - case % 3;
            // Blobby map: mostly low, with clusters of high values.
            let mut prob = vec![0.0_f32; out_w * out_h];
            for _ in 0..(6 + case % 9) {
                let (cx, cy) = (
                    lcg(&mut seed) as usize % out_w,
                    lcg(&mut seed) as usize % out_h,
                );
                let (rw, rh) = (
                    1 + lcg(&mut seed) as usize % 9,
                    1 + lcg(&mut seed) as usize % 4,
                );
                for y in cy.saturating_sub(rh)..(cy + rh).min(out_h) {
                    for x in cx.saturating_sub(rw)..(cx + rw).min(out_w) {
                        prob[y * out_w + x] = (lcg(&mut seed) % 1000) as f32 / 1000.0;
                    }
                }
            }

            // Reference: the original 8-connected pixel BFS.
            let mut visited = vec![false; out_w * out_h];
            let mut want = Vec::new();
            for sy in 0..valid_h {
                for sx in 0..valid_w {
                    let idx = sy * out_w + sx;
                    if visited[idx] || prob[idx] < 0.30 {
                        continue;
                    }
                    visited[idx] = true;
                    let mut queue = VecDeque::from([(sx, sy)]);
                    let (mut x0, mut x1, mut y0, mut y1) = (sx, sx, sy, sy);
                    let (mut sum, mut n) = (0.0_f64, 0usize);
                    while let Some((cx, cy)) = queue.pop_front() {
                        sum += prob[cy * out_w + cx] as f64;
                        n += 1;
                        x0 = x0.min(cx);
                        x1 = x1.max(cx);
                        y0 = y0.min(cy);
                        y1 = y1.max(cy);
                        for ny in cy.saturating_sub(1)..=(cy + 1).min(valid_h - 1) {
                            for nx in cx.saturating_sub(1)..=(cx + 1).min(valid_w - 1) {
                                let nidx = ny * out_w + nx;
                                if !visited[nidx] && prob[nidx] >= 0.30 {
                                    visited[nidx] = true;
                                    queue.push_back((nx, ny));
                                }
                            }
                        }
                    }
                    want.push((x0, x1, y0, y1, n, sum));
                }
            }

            let got = dbnet_components(&prob, out_w, valid_w, valid_h, 0.30);
            assert_eq!(got.len(), want.len(), "case {case}");
            for (g, w) in got.iter().zip(&want) {
                assert_eq!(
                    (g.min_x, g.max_x, g.min_y, g.max_y, g.count),
                    (w.0, w.1, w.2, w.3, w.4)
                );
                assert!((g.score_sum as f64 - w.5).abs() < 1e-3, "case {case}");
            }
        }
    }

    #[test]
    fn det_input_matches_per_pixel_reference() {
        let (fw, fh) = (300_u32, 220_u32);
        let mut seed = 11_u64;
        let rgba: Vec<u8> = (0..fw * fh * 4).map(|_| lcg(&mut seed) as u8).collect();
        let frame = RawFrameView::new(fw, fh, &rgba).unwrap();
        let mut buf = vec![9.0_f32; 7]; // stale contents must not leak through
        for (roi, scale) in [
            (BoundingBox::new(10.0, 5.0, 250.0, 200.0).unwrap(), 1.0_f32),
            (BoundingBox::new(100.0, 50.0, 60.0, 40.0).unwrap(), 2.0),
            (BoundingBox::new(0.0, 0.0, 300.0, 220.0).unwrap(), 0.5),
        ] {
            let content_w = ((roi.width * scale).round() as usize).clamp(8, DET_MAX_SIDE);
            let content_h = ((roi.height * scale).round() as usize).clamp(8, DET_MAX_SIDE);
            let (det_w, det_h) = (snap_det_bucket(content_w), snap_det_bucket(content_h));
            fill_det_input(&mut buf, frame, roi, content_w, content_h, det_w, det_h);

            let plane = det_w * det_h;
            let mut want = vec![0.0_f32; 3 * plane];
            let sx_scale = roi.width / (content_w as f32);
            let sy_scale = roi.height / (content_h as f32);
            for dy in 0..det_h {
                let sy = (roi.y + ((dy.min(content_h - 1) as f32) + 0.5) * sy_scale)
                    .clamp(0.0, (fh - 1) as f32) as u32;
                for dx in 0..det_w {
                    let sx = (roi.x + ((dx.min(content_w - 1) as f32) + 0.5) * sx_scale)
                        .clamp(0.0, (fw - 1) as f32) as u32;
                    let [r, g, b, _] = frame.rgba_at(sx, sy);
                    let idx = dy * det_w + dx;
                    want[idx] = ((b as f32) / 255.0 - 0.485) / 0.229;
                    want[plane + idx] = ((g as f32) / 255.0 - 0.456) / 0.224;
                    want[2 * plane + idx] = ((r as f32) / 255.0 - 0.406) / 0.225;
                }
            }
            assert_eq!(buf.len(), want.len());
            assert!(buf
                .iter()
                .zip(&want)
                .all(|(a, b)| a.to_bits() == b.to_bits()));
        }
    }

    #[test]
    fn split_merged_horizontal_spans_handles_pipes_valleys_and_prose() {
        let mut frame = RawFrame::solid(400, 100, [255, 255, 255, 255], 1);
        let paint = |f: &mut RawFrame, x0: u32, y0: u32, w: u32, h: u32| {
            for y in y0..(y0 + h).min(f.height) {
                for x in x0..(x0 + w).min(f.width) {
                    let i = (y as usize * f.width as usize + x as usize) * 4;
                    f.rgba[i..i + 4].copy_from_slice(&[20, 20, 20, 255]);
                }
            }
        };

        // Case A: "SIGN UP | LOG IN" with two ink clusters separated by a '|' bar.
        paint(&mut frame, 20, 20, 60, 12);
        paint(&mut frame, 90, 20, 1, 12);
        paint(&mut frame, 102, 20, 50, 12);
        let pipe_span = TextSpan {
            bounds: BoundingBox::new(18.0, 18.0, 140.0, 16.0).unwrap(),
            text: "SIGN UP | LOG IN".to_string(),
            confidence: 0.95,
        };
        let split_a = split_merged_horizontal_spans(frame.as_view(), vec![pipe_span], &[]);
        assert_eq!(split_a.len(), 2);
        assert_eq!(split_a[0].text, "SIGN UP");
        assert_eq!(split_a[1].text, "LOG IN");
        assert!(split_a[0].bounds.right() < split_a[1].bounds.x);

        // Case B: Wide background valley (> 1.35 * 16 = 21.6px) between "File" and "Edit".
        paint(&mut frame, 20, 50, 30, 12);
        paint(&mut frame, 82, 50, 32, 12);
        let valley_span = TextSpan {
            bounds: BoundingBox::new(18.0, 48.0, 100.0, 16.0).unwrap(),
            text: "File Edit".to_string(),
            confidence: 0.92,
        };
        let split_b = split_merged_horizontal_spans(frame.as_view(), vec![valley_span], &[]);
        assert_eq!(split_b.len(), 2);
        assert_eq!(split_b[0].text, "File");
        assert_eq!(split_b[1].text, "Edit");

        // Normal prose with 6px space (< 1.15 * 16) must NOT split.
        paint(&mut frame, 20, 75, 40, 12);
        paint(&mut frame, 66, 75, 45, 12);
        let prose_span = TextSpan {
            bounds: BoundingBox::new(18.0, 73.0, 96.0, 16.0).unwrap(),
            text: "Save changes".to_string(),
            confidence: 0.94,
        };
        let split_c = split_merged_horizontal_spans(frame.as_view(), vec![prose_span], &[]);
        assert_eq!(split_c.len(), 1);
        assert_eq!(split_c[0].text, "Save changes");
    }
}
