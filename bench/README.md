# Benchmark

A labeled set of "find this element" queries over the images in `test-set/`, with a runner that scores the engine's answers and timings. Use it to measure every speed or accuracy change before and after.

## Files

- `labels.json`: the cases. Each case has an image, the `target` text an agent would ask for, an optional `role_hint` (`Button`, `Icon`, ...), and the correct `box` as `[x, y, width, height]` in pixels of the image as a viewer shows it (EXIF rotation applied, full resolution). `images` lists each image's display size; the bench rescales boxes to the engine's downscaled working frame.
- `review.html`: a page for checking and fixing labels, described below.
- `capture_web.py` and `web_cases.json`: the website screenshot capture, described below.
- `results/`: run outputs. `latest.json` is overwritten on every run.

## Running

```powershell
cargo run --release -p sight-server --bin bench
```

Options:

- `--max-tier 0|1|2`: highest tier allowed (default 1). Tier 2 needs `SIGHT_VLM_ENDPOINT` set.
- `--min-confidence 0.70`
- `--filter win-`: run only cases whose id contains this text.
- `--out bench/results/latest.json`
- `--no-warmup`: skip the Tier 1 warm-up. By default it finishes before timing starts, as it does at server startup, so the numbers are a running server's.

Each case runs twice on a fresh session:

- **cold**: first query, with no memory.
- **warm**: the same query repeated, which exercises the Tier 0 memory/cache path.

Persistent icon memory (`models/icon_memory.json`) is turned off, so runs can be repeated and nothing gets written to disk.

## Metrics

A query is a **hit** when the top candidate's safe point (or box center) falls inside the labeled box. That's what a click would hit.

| Column | Meaning |
|---|---|
| `top1` | The top candidate is the right element, whatever the status. |
| `any` | Some candidate in the list is the right element. |
| `found_ok` | The status is `Found` and the answer is right. This is the number to push up. |
| `WRONG_found` | The status is `Found` and the answer is wrong. This is the dangerous failure, because an agent would click the wrong thing. Push it toward 0. |
| `abstain` | The status is `Ambiguous`, `NotObserved` or `FrameUnstable`. |
| `p50/p95` | Wall-clock time per query. |

## Current results: detector on the GPU (2026-11-30, `--max-tier 1`, min_confidence 0.70)

`results/gpu_tier1.*`. Same accuracy as the table below, case for case; only the speed and memory changed.

| Metric (cold, all 87) | Original | CPU detector | GPU detector (now) | GPU, `SIGHT_LOW_MEMORY=1` |
|---|---|---|---|---|
| found_ok | 71.3% | 75.9% | 75.9% | 75.9% |
| WRONG_found | 8.0% | 3.4% | 3.4% | 3.4% |
| p50 cold | 4.43 s | 2.09 s | **0.55 s** | 0.67 s |
| p95 cold | 6.76 s | 3.24 s | **0.95 s** | 1.12 s |
| peak memory, `real-*` photos | 959 MB | 953 MB | 920-980 MB | **695 MB** |
| detector file | 80 MB | 80 MB | 40 MB | 40 MB |

What changed:

- **Detector on DirectML.** The OmniParser export has `Reshape` nodes with `allowzero=1`, which DirectML rejects. Every target shape there is a constant with no zeros, so the flag does nothing and can be cleared. `tools/convert_detector.py` does that and stores the weights as fp16. One detector run: 200 ms on CPU, 15 ms on the GPU (fp32) or 7 ms (fp16). Outputs matched the original exactly in fp32, and fp16 gave the same benchmark answer for every case.
- **One DirectML session per input shape.** A DirectML session runs at full speed only for the first input shape it sees. Other shapes run 2-5x slower: an 8x640 OCR batch took 60 ms in a session that had seen another shape first, and 26 ms in a fresh one. So each OCR shape gets its own session, and the recognizer uses only batch sizes 1 and 8 to keep the number of shapes small (10). The recognizer shapes and the full-frame text detector tile are compiled at startup (about 3.5 s, in the background). Extra text detector shapes are built on first use, because each one costs tens of MB.
- **Measured on:** Ryzen 9 3900X and RTX 3060. Timings drift between sessions on this machine, so compare runs made back to back.

## Earlier results: CPU detector (2026-11-30)

`results/final_tier1.*` is that code. `results/original_rerun.*` is the original code (commit `91c43dc`) run again on the same machine in the same session, so the timings compare directly. Timings drift between sessions on this laptop (the first baseline below measured 3.06 s for the same original code), so compare runs made back to back.

| Metric (cold, all 87) | Original | Current |
|---|---|---|
| found_ok | 71.3% | **75.9%** |
| WRONG_found | 8.0% | **3.4%** |
| abstain | 20.7% | 20.7% |
| top1 | 79.3% | 80.5% |
| p50 cold | 4.43 s | **2.09 s** |
| p95 cold | 6.76 s | **3.24 s** |
| p50 warm | 59 ms | 62 ms |
| peak memory, `real-*` photos | 959 MB | 953 MB (664 MB with `SIGHT_LOW_MEMORY=1`, about 9% slower) |

What changed:

- **Speed:** the UI detector and OCR now run at the same time (detector on CPU, OCR on the GPU), and CPU inference uses half the logical cores (12 here) instead of 4. `SIGHT_PROFILE=1` prints per-stage Tier 1 timings.
- **Fixed wrong answers:** `web-hackernews-submit`, `web-archive-org-log-in`, both "Search Wikipedia" cases and `real-pump-insert-card` no longer return a wrong `Found`. A label that covers only part of the query ("WIKIPEDIA" for "Search Wikipedia") no longer scores as a strong match. When OCR merges a row of links into one line, the answer now points at the matched words: it aligns the OCR words with the ink runs in the pixels, falling back to glyph-width estimates. A text line attaches to a detected control only if it actually fits inside it.
- **Still wrong (3):** `web-hackernews-new` (the word-to-ink alignment is off by one word at the start of that header line), `web-archive-org-sign-up` (the label is on a detector box that spans both links) and `real-pump-87`.

At that point the detector still ran on CPU, because DirectML rejected `ui_yolov8n.onnx` ("The parameter is incorrect"). That is fixed above. The file is a 20 M-parameter opset-18 YOLOv8, larger than its name suggests. `/health` reports each model's provider (`detector_provider`, `ocr_det_provider`, `ocr_rec_provider`).

## First baseline (2026-11-30, original code)

The full output is in `results/baseline_tier1.txt` and `results/baseline_tier1.json`. The failure notes below describe the original code. See above for what is fixed now.

| Slice | n | top1 | found_ok | WRONG_found | abstain | p50 cold | p50 warm |
|---|---|---|---|---|---|---|---|
| all | 87 | 79.3% | 71.3% | 8.0% | 20.7% | 3.06 s | 52 ms |
| original photos/screenshots | 26 | 88.5% | 84.6% | 0% | 15.4% | 3.08 s | 54 ms |
| websites (`web-*`) | 34 | 73.5% | 58.8% | 14.7% | 26.5% | 1.64 s | 35 ms |
| real-world equipment photos (`real-*`) | 27 | 77.8% | 74.1% | 7.4% | 18.5% | 4.33 s | 83 ms |
| easy | 19 | 89.5% | 73.7% | 10.5% | 15.8% | 1.81 s | |
| medium | 38 | 89.5% | 81.6% | 5.3% | 13.2% | 2.93 s | |
| hard | 30 | 60.0% | 56.7% | 10.0% | 33.3% | 4.21 s | |

### Wrong answers returned as `Found` (7)

- `web-hackernews-new`, `web-hackernews-submit`, `web-archive-org-log-in`: OCR merges a whole nav row (`new | past | comments | ... | submit`, `SIGN UP | LOG IN`) into a single element. The match succeeds, but the point sits in the middle of the row, not on the link.
- `web-wikipedia-portal-search`, `web-wikipedia-mobile-search`: the query "Search Wikipedia" matches the `WIKIPEDIA` wordmark instead of the search field or icon.
- `real-pump-87`: OCR merges the price, the "regular gasoline" text and the octane sticker into one element, so the point misses the 87 button.
- `real-pump-insert-card`: the query matches the word "membership" in "SCAN digital membership" instead of the INSERT option.

### Abstained or missed

- **Right answer first, but `Ambiguous`:** `win-search-downloads`, `web-python-org-go`, `web-mdn-home-blog`, `web-weather-gov-forecast`, `web-duckduckgo-mobile-search-field`, `web-duckduckgo-mobile-get-browser`.
- **Wrong twin wins:**
  - `bios-save-exit`: the `F4: Save & Exit` help text beats the tab.
  - `web-github-home-sign-up`: `Sign up for GitHub` beats `Sign up`.
  - `web-duckduckgo-mobile-duck-ai`: the `Duck.ai` tab beats the link.
  - `real-ais-stop`: the big `STOP` warning sign competes with the STOP button.
  - `real-phone-delete`: the handset's `MUTE DELETE` key competes with the base's DELETE button.
- **Icon-only or unread text, `NotObserved`:** `phone-share`, `yt-search-icon`, `web-wikipedia-portal-search-button`, `web-wikipedia-mobile-menu`, `real-pump-scan`, `real-pump-key-5` (a tiny metal keypad key).

### Other observations

- Cold queries take 1.6–3 s on ordinary screenshots and about 4.3 s on 12 MP photos, because full Tier 1 runs on every new frame.
- At startup, ONNX Runtime logs a DirectML initialization error for one model (the detector). That model then runs on CPU. The original health check still reported `ort-directml`; it now reports `ort-directml+cpu` and names each model's provider.

## Real-world equipment photos

`real-*` cases come from 5 phone photos (3060×4080 WebP) of gas-station equipment: a fuel pump, a vapor-recovery control panel, an additive-injection panel, a cordless phone and a tank monitor. They cover physical buttons and switches whose label sits under the control, photos of LCD screens, glare, tiny keypad keys, and look-alike distractors. Their boxes were drawn by hand (`real_cases_draft.py` holds the drafts). From now on, `labels.json` is the copy to edit.

## Website cases

`capture_web.py` screenshots public sites in headless Microsoft Edge, using a fresh profile with no cookies, sign-ins or banner clicks. It takes each target's box from the page's own layout and writes `test-set/web_*.png` plus `web_cases.json`. Those cases are merged into `labels.json` with a `web-` id prefix.

**Re-running the script replaces the screenshots.** Live sites change, so the new images may no longer match the reviewed labels. Re-run it only on purpose, then merge `web_cases.json` again and review the result.

## Reviewing labels

All 87 labels were checked by drawing each box on its image. Every case the engine gets wrong was also audited: the label box and the engine's answer were drawn together, and in all 25 the label is correct, so each one is a real engine failure. Use the review page to adjust or add cases. Serve the repo root and open the page:

```powershell
python -m http.server 8000
```

Then open http://localhost:8000/bench/review.html.

- Green box: the label. Drag it to move it, and drag its corner to resize it.
- Shift-drag on the image draws a new box.
- Dot: where the engine answered in the last run. Blue means inside the box, red means outside.
- **Download labels.json** saves your edits. Replace `bench/labels.json` with the downloaded file.

You can also open the page directly from disk and use the **Open** buttons to load `labels.json`, `results/latest.json` and the images.
