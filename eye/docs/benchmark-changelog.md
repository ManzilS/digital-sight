# Eye (`sight-server`) Perception & Compute Changelog

Tracks every perception, OCR, region-detection, and compute optimization applied to `eye/` and its measured impact on the offline and sequential benchmarks.

---

## Summary of Measured Gains

> **2026-12-15:** the main set (`bench/labels.json`) is now 34 cases on 10 public-website screenshots. The five personal captures were removed, so the n=57 rows below are not comparable with runs after that date. See `bench/README.md`.

| Benchmark | Metric | Before | After | Delta | Primary Drivers |
|---|---|---:|---:|---:|---|
| `bench` (`bench/labels.json`, n=57) | Cold `found_ok` | 77.2% | **82.5%** | **+5.3 pp** | Split merged horizontal OCR spans, wide `<input>` preservation, label-to-control pairing, exact-match + Dialog query boost |
| `bench` (`bench/labels.json`, n=57) | Cold `WRONG_found` | 3.5% | **1.8%** | **-1.7 pp** | Ghost-box filter (`interior_channel_spread < 12`), `"C++"` glyph protection, radio vs checkbox separation |
| `bench` (`bench/labels.json`, n=57) | Warm `found_ok` / `p50` | — | **84.2% / 18.3 ms** | — | Incremental caching + Tier-0 fast path |
| `bench --labels bench/labels_edge.json` (n=96) | Cold / Warm `found_ok` | 58.3% / 59.4% | **59.4% / 60.4%** | **+1.1 pp** | Border-inset glyph extraction in `classify_icon_crop` (`cold/hard`: `37.8% -> 40.0%`, `0` extra GFLOPs) |
| `bench --labels bench/labels_edge.json` (n=96) | Mean GFLOPs | 507.5 | **446.1** | **-12.1%** | `tile_has_contrast` & `detect_dark_scrim_card` SAHI sub-tile pruning |
| `bench_seq -- --reference` (12 seqs, n=1224) | Incremental `found_ok` | 78.0% | **80.4%** | **+2.4 pp** | `SIGHT_INCREMENTAL` enabled by default + modal scrim health fix |
| `bench_seq -- --reference` (12 seqs, n=1224) | Later-frame mean GFLOPs | 345.3 | **153.2** | **-55.6%** | Incremental dirty-tile recompute + SAHI blank-tile pruning |
| `bench_seq -- --reference` (12 seqs, n=1224) | Later-frame median GFLOPs | 370.5 | **83.0** | **-77.6%** | Same as above |

---

## Detailed Change-to-Impact Mapping

### 1. Tier-0 Health & Digital Source Normalization
- [`eye/crates/sight-core/src/tier0.rs`](../crates/sight-core/src/tier0.rs): Tightened `texture_lost` occlusion ratio (`0.55 -> 0.30`) and cleared occlusion when `>= 4` sharp interior dirty tiles are present.
  - **Effect:** Eliminated false `FrameHealth::Occluded` stalls on dimmed web modal scrims.
- [`eye/crates/sight-server/src/engine.rs`](../crates/sight-server/src/engine.rs): Added `normalize_health_for_source` so digital `Screen`/`Window` sources clear camera-only `MotionBlur`/`Occluded` states.
  - **Effect:** Prevented `PrintWindow` / digital frame pushes from falsely failing health checks.

### 2. Modal / Dialog Regions & Ranking
- [`eye/crates/sight-core/src/contracts.rs`](../crates/sight-core/src/contracts.rs) & [`regions.rs`](../crates/sight-core/src/regions.rs): Added `RegionKind::Dialog` (`"dialog"`), `detect_scrim_dialog` (`ring_luma >= 115.0` guard so light page margins are not treated as dark scrims; `Container` dialogs capped at `72%` W/H; `dialog_title` prefers `TextLabel`), and `detect_dark_scrim_card(frame)` (`< 0.2 ms`).
- [`eye/crates/sight-server/src/engine.rs`](../crates/sight-server/src/engine.rs): Added exact-match (`+0.06`) and `Dialog`-region (`+0.08` inside active dialog, `*0.82` behind it) ranking boosts.
  - **Effect:** Directly unlocked modal dismissal and decoy avoidance (`web_traps_popup_and_keys`: `FAIL -> PASS`).

### 3. Form Controls, Radios, Checkboxes & OCR Spans
- [`eye/crates/sight-core/src/icons.rs`](../crates/sight-core/src/icons.rs): Added `detect_radio` (`○`/`◉` circular symmetry + empty 3x3 corners), prevented circular radios from matching `detect_checkbox`, added `detect_dropdown_chevron` (right-edge downward chevron `▾`/`⌄` geometry for closed `<select>` controls), and added border-inset glyph extraction in `classify_icon_crop` so icons inside bordered buttons (`edge-buttons-menu`, `icons_and_slider.html`) are classified cleanly without VLM calls.
- [`eye/crates/sight-capture/src/dxgi.rs`](../crates/sight-capture/src/dxgi.rs) & [`win32.rs`](../crates/sight-capture/src/win32.rs): Added DXGI Desktop Duplication (`IDXGIOutputDuplication`) as primary Windows screen capture with `BitBlt(SRCCOPY)` fallback.
- [`eye/crates/sight-tier2/src/lib.rs`](../crates/sight-tier2/src/lib.rs), [`parser.rs`](../crates/sight-tier2/src/parser.rs), & [`engine.rs`](../crates/sight-server/src/engine.rs): Added HTTP-400 retry without `"response_format": {"type": "json_object"}`, raised `max_tokens` `512 -> 1024`, stripped `<think>...</think>` reasoning blocks before JSON parsing, and passed compact detected `Icon`/`Button` boxes as Set-of-Marks `[1..12]` candidates instead of `[full_frame_box]`. Verified live on `edge-buttons-`: `Found/T2Vlm` (`6723.7 ms` cold) cached cleanly into `VisualMemory` (`11.6 ms` warm, `0` VLM calls).
- [`eye/crates/sight-tier1/src/ocr.rs`](../crates/sight-tier1/src/ocr.rs): Added `split_merged_horizontal_spans` (pipe `|` delimiters + wide background valleys).
- [`eye/crates/sight-tier1/src/fallback.rs`](../crates/sight-tier1/src/fallback.rs):
  - Leftmost-square `Checkbox` & `Radio` sub-box detection + `strip_leading_widget_glyph_noise` (`"O "`, `"0 "`).
  - Protected multi-char symbols (`"C++"`) from `glyph_read_as_text` (`More` overwrite).
  - Blocked `Maximize`/`Minimize` on form-adjacent checkboxes.
  - Preserved wide white `<input>` fields (`>= 200px`) as enabled `TextBox` instead of `[disabled]` `Button`.
  - Expanded label-to-control pairing (above + same-row left-to-right, `max_h_gap = 90px` for `Button`, `340px` for form inputs, plus checkbox-left-to-label).
  - Added `interior_channel_spread < 12` ghost-box filter.
  - **Effect:** Drove `web_complex_job_application` from `1/9 -> 9/9` checks and cut `WRONG_found` in half (`3.5% -> 1.8%`).

### 4. Compute Reduction & Fast-Path APIs
- [`eye/crates/sight-tier1/src/detector.rs`](../crates/sight-tier1/src/detector.rs) & [`lib.rs`](../crates/sight-tier1/src/lib.rs): Added `tile_has_contrast` and `detect_dark_scrim_card` SAHI sub-tile pruning; enabled `SIGHT_INCREMENTAL` by default.
- [`eye/crates/sight-core/src/text_format.rs`](../crates/sight-core/src/text_format.rs): Added `#![no_std]` canonical hierarchical text + diff serializer `format_observation_text(obs, prev)`.
- [`eye/crates/sight-core/src/decision.rs`](../crates/sight-core/src/decision.rs): Calibrated `DecisionRouter::evaluate` (`exact_clear` at `tier1_ocr_match_score >= 0.99`, `top1_top2_margin >= 0.085`, `competing_above_threshold <= 2`).
- [`eye/crates/sight-server/src/api.rs`](../crates/sight-server/src/api.rs): Added `?tier=0` fast observe mode (`observe_session_with_tier`) and `?format=text`.
  - **Effect:** Reduced sequential later-frame compute by **55.6% mean / 77.6% median GFLOPs**, and cut `sight-hand` post-action polling overhead via `?tier=0`.

### 5. Validation Dataset Tooling
- [`eye/docs/validation-datasets.md`](validation-datasets.md) & [`eye/tools/import_dataset.py`](../tools/import_dataset.py): Catalog and importer (11/11 unit tests passing) for external UI grounding benchmarks (ScreenSpot/v2/Pro, WaveUI-25k, OSWorld, etc.).
