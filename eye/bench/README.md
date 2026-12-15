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

## Current results: 10 images, 34 cases (2026-12-15, GPU, `--max-tier 1`, min_confidence 0.70)

`results/gpu_tier1_10img.json`. The test set is now public-website screenshots only (`web_*.png`, captured by `capture_web.py` with a fresh profile and no sign-ins). The five personal captures (two phone screenshots, one desktop screenshot, two phone-camera photos of screens) were removed on 2026-12-15 because they carried personal information and location metadata, which took out 23 cases. Their rows were also stripped from the older result files and from `labels_auto.json`, so the totals printed in those older files no longer match their rows. Earlier still, the five gas-station equipment photos (`real-*`) and the BIOS listing photo were removed, which took out 30 cases. All removed images are kept in `trash/removed-test-images/`, which git ignores.

| Metric (cold) | all 34 | easy (11) | medium (18) | hard (5) |
|---|---|---|---|---|
| found_ok | 73.5% | 81.8% | 77.8% | 40.0% |
| WRONG_found | 2.9% | 0% | 5.6% | 0% |
| abstain | 23.5% | 18.2% | 16.7% | 60.0% |
| top1 | 79.4% | 90.9% | 83.3% | 40.0% |
| p50 cold | 0.19 s | | | |
| p95 cold | 0.69 s | | | |
| p50 warm | 12 ms | | | |

Not comparable with the numbers below: different cases. The previous 57-case set (2026-12-01, `results/gpu_tier1_15img.json`, now trimmed to its 34 web rows) scored found_ok 77.2% and WRONG_found 3.5% overall; on its 34 web cases alone it scored 64.7% and 5.9%, against 73.5% and 2.9% now. All the results below this section were measured on the old 87-case set.

Edge-case set: `bench/labels_edge.json` holds 96 cases on 9 synthetic pages built to break the engine. `bench/edge/NOTES.md` tracks its failure patterns and each fix.

The two wrong answers are `web-hackernews-new` and `web-archive-org-sign-up`, both explained below.

## Earlier results: detector on the GPU (2026-11-30, 87 cases, `--max-tier 1`, min_confidence 0.70)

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

## Removed: equipment photos

The `real-*` cases came from 5 phone photos of gas-station equipment, with physical buttons, switches and photographed LCD screens. They were dropped on 2026-12-01 together with the BIOS listing photo (`bios-*`), because the project targets phone and computer screens. The images and their draft boxes (`real_cases_draft.py`) are in `trash/removed-test-images/`.

## Website cases

`capture_web.py` screenshots public sites in headless Microsoft Edge, using a fresh profile with no cookies, sign-ins or banner clicks. It takes each target's box from the page's own layout and writes `test-set/web_*.png` plus `web_cases.json`. Those cases are merged into `labels.json` with a `web-` id prefix.

**Re-running the script replaces the screenshots.** Live sites change, so the new images may no longer match the reviewed labels. Re-run it only on purpose, then merge `web_cases.json` again and review the result.

## Sequences (incremental, warm-state benchmark)

The cases above are single cold images. An agent sees a stream of screens that mostly change a little, so the engine keeps state across frames (tile diff, element journal, memory) and should only re-analyze what changed. `bench_seq` measures that.

- `seq/*.html`: small deterministic pages (a mail client, a sign-in page, a docs site). Targets carry `data-bench`, as in `edge/`. Clock, caret and spinner are set by the driver, not by timers.
- `capture_sequences.py`: drives the pages through agent sessions with Playwright + Edge (hover, tick a checkbox, flip a toggle, type, open and close a dialog, scroll a list, switch tabs, toasts, caret blink, clock tick, spinner, dark theme, full page navigation and back). Each step becomes `test-set/seq/<name>/NNN.png`. Ground truth is read from the DOM per frame: only targets that are in the viewport and on top at their center (not behind a scrim or sticky header). It also drives `edge/forms.html` and `edge/dark_toolbar.html` when they exist (`--edge-dir`).
- `sequences.json`: `{viewport, sequences: [{name, description, frames: [{image, step, cases: [{id, target, box, difficulty, tags}]}]}]}`.

```powershell
python -E -P bench/capture_sequences.py   # re-capture when pages change; not -I, which hides the user site-packages that hold greenlet
cargo run --release -p sight-server --bin bench_seq -- --reference
```

Options: `--filter <sequence substring>`, `--observe` (also run a full observe after each push, like the HUD/watch loop, timed separately), `--reference`, `--out bench/results/seq_latest.json`, plus `--max-tier`, `--min-confidence`, `--no-warmup` as in `bench`.

- **Incremental pass** (always): one Push session per sequence on one engine. Frames are pushed in order and every case of a frame is queried after its push, as the server would see it. Frame 0 of each sequence is cold.
- **Reference pass** (`--reference`): every frame again on a fresh session, i.e. a full cold re-analysis. All perception state is per session (the engine shares only the model sessions; persistent icon memory is off), so this equals a fresh engine without reloading models. Each case gets `agree`: the incremental answer has the same status and the same element as the full one.

Scoring is `bench`'s (`found_ok`, `WRONG`, `abstain`), reported for all frames, first frames and later frames, per sequence. Latency is per frame: `frame total` = push + optional observe + all of the frame's queries, `1st query` = the query that pays for the frame's analysis. The per-frame log line also shows the tile diff's changed-tile share. A change that makes later frames cheaper must keep `incremental vs full` at 100% and `found_ok` equal to the reference.

### Sequence baseline (2026-12-01, GPU, `--max-tier 1`, `--reference`)

12 sequences, 100 frames, 1224 cases. `results/seq_baseline.json` and `.txt`.

| | incremental | full (reference) |
|---|---|---|
| found_ok / WRONG / abstain, all frames | 76.1% / 7.3% / 16.6% | 77.0% / 5.9% / 17.2% |
| found_ok / WRONG, later frames | 75.6% / 7.6% | 76.5% / 6.0% |
| frame total (all queries), first frames, p50 | 933 ms | 885 ms |
| frame total, later frames, mean / p50 / p95 | 4293 / 1526 / 23716 ms | 1023 / 1040 / 1703 ms |
| first query of a frame, later frames, p50 / p95 | 53 / 839 ms | 604 / 1256 ms |

Incremental vs full: 1162/1224 answers equal (94.9%); 25 cases are right only in the full analysis, 15 only incrementally. Most disagreements are in `edge_toolbar` (23), `compose_modal` (12), `login_flow` (8).

Findings:

- The warm path is usually cheaper (p50 first query 53 ms vs 604 ms), but its tail is far worse. On scrolled or filtered lists (`inbox_scroll`, `search_filter`, `docs_reading`), queries for items that moved since the previous frame take 3 to 11 s each on the `T0:static_cache_hit` / `T0:memory` paths (a scrolled inbox frame totals 20 to 40 s), while the cold analysis of the same frame takes about 1 s.
- Warm state adds wrong answers: WRONG is 7.3% incrementally vs 5.9% cold. For example, in `login_flow` the hover on Sign in already makes "Sign in" WRONG, while the cold analysis abstains.
- Timings are from a desktop GPU shared with other jobs, so compare runs made on the same machine at the same time.
- The `edge_*` frames were captured from the `edge/` pages; re-capturing them needs those pages (`--edge-dir`).

## Reviewing labels

Every label was checked by drawing each box on its image. Every case the engine gets wrong was also audited: the label box and the engine's answer were drawn together, and in each one the label is correct, so each one is a real engine failure.

Use the review page to adjust or add cases. Serve it from the repo root:

```powershell
python tools/serve_review.py
```

Then open http://localhost:8000/bench/review.html. The server shares only `bench/` and `test-set/`, read-only, and other computers on the network can open it at `http://<this-pc-ip>:8000/`. Windows Firewall has to allow inbound TCP 8000 first.

To get a draft of every element the engine finds, run `bench --label-all bench/labels_auto.json`, then open `review.html?labels=labels_auto.json`. Drafts are tagged `auto` and the benchmark skips them until you mark them done. The drafts also carry the engine's folders:

- **Regions:** windows and system bars, stored under the top-level `regions` key. Each label's `region` field points at one.
- **Layout groups:** stored under the top-level `groups` key. Each label's `group` field points at one.
- **Parts:** the icon and text pieces of an element, stored in each label's `parts` list.

Your hand-checked labels join the folders of the engine element they match. The benchmark ignores all of these fields for now.

The side panel is a layers panel, like Photoshop's, and shows only the current image:

- **Nesting:** window and bar folders hold group folders and labels. Groups hold labels, and each label holds its parts.
- **Show and hide:** the eye shows or hides a layer or a whole folder.
- **Moving:** drag a layer, or a Ctrl-picked set, onto a folder to move it there. Drop it on the empty space below the list to take it out of every folder.
- **New folders:** with labels picked, G makes a new group and R makes a new region.
- **Renaming:** double-click a folder to rename it.
- **Selecting a folder** shows only its labels on the image. For a region, it also lets you move and resize the region's box.

How the review page works:

- Mark good (A) ticks a case done and hides its box. Untick the case in the list to undo.
- Click a spot again to step to the box underneath, or hide the selected box with H.
- Ctrl-click boxes, then press G to group them, for sets like a window's minimize, maximize and close.
- The magic wand (W) snaps a box to a same-color region, or grows a clicked glyph into the whole icon or word.
- Ctrl+scroll zooms.
- Nothing saves until you click Download labels.json.

- Green box: the label. Drag it to move it, and drag its corner to resize it.
- Shift-drag on the image draws a new box.
- Dot: where the engine answered in the last run. Blue means inside the box, red means outside.
- **Download labels.json** saves your edits. Replace `bench/labels.json` with the downloaded file.

You can also open the page directly from disk and use the **Open** buttons to load `labels.json`, `results/latest.json` and the images.
