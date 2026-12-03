# ESP32 status (2026-12-02)

Goal: at least 1 frame per second on an ESP32 with no loss in benchmark accuracy. Budget, from
the ESP-DL YOLO11n int8 timings (see `esp32_budget.md`): **1.66 GFLOPs per frame on an
ESP32-S3, 4.76 on an ESP32-P4.** Nothing here has been run on ESP32 hardware yet; the times
below are compute estimates.

## Where it stands

| Configuration | GFLOPs per cold frame (main set) | ESP32-S3 / P4 (est.) | Main found_ok / WRONG | Edge found_ok / WRONG |
|---|---|---|---|---|
| Default (YOLO11m tiled, PP-OCR det + rec) | ~620 | ~375 s / ~130 s | 77.2% / 3.5% | 58.3% / 7.3% |
| All three tiny parts (below) | **~1.7** (edge ~1.0) | **~1.0 s / ~0.36 s** | 73.7% / 1.8% | 52.1% / 7.3% |

So the compute budget is reachable, but not yet at equal accuracy: the tiny configuration
loses 3.5 points on the main set and 6.2 on the edge set.

The tiny configuration:

- Detector: distilled student (`tools/distill`, 0.42M params, 0.875 GFLOPs, one pass at 576,
  model in `models_tiny/`).
- Text recognizer: tiny conv+CTC model (`tools/rec_train`, 0.25M params, 0.103 MFLOPs per
  column, 41x cheaper, model in `models_rec/`).
- Text detection: the classical detector in `sight-core/src/textlines.rs` (~30M integer ops per
  frame).

```
SIGHT_MODELS_DIR=models_combo SIGHT_YOLO_SIZE=576 SIGHT_YOLO_TILES=off \
SIGHT_REC_COST=0,103008,0,384 SIGHT_TEXT_DET=classical ./target/release/bench.exe
```

`models_combo/` holds the student detector, the tiny recognizer and copies of the other files.
The bench's cost line reports ~55 GFLOPs for this run because the cost meter still uses the
YOLO11m coefficient for any detector; the student's real cost is 0.875 GFLOPs (measured with
`tools/model_cost.py`).

Each part alone:

| Part | Main | Edge |
|---|---|---|
| Student detector | 82.5% / 3.5% | 56.2% / 12.5% |
| Tiny recognizer | 80.7% / 3.5% | 54.2% / 6.2% |
| Classical text detection | 73.7% / 3.5% | 58.3% / 4.2% |

## Later frames

On the sequence bench (`bench_seq`, 12 interaction sessions), queries on later frames now take
p50 24 ms / p95 176 ms, answered from remembered state. Accuracy there matches a full
re-analysis of every frame. Frames with no change cost nothing. `SIGHT_INCREMENTAL=1`
re-reads only the changed regions (157 GFLOPs per later frame against 380 with the default
models), at -0.6 points found_ok.

## What's left, in order of payoff

1. Train the student detector and the tiny recognizer longer, on screenshots outside the bench
   (both were still improving when stopped; the recognizer's real crops came partly from bench
   images).
2. Fix the classical text detector's known misses: colour-change splits ("Undo" links), small
   button labels, wide word spacing.
3. Quantize the tiny models to int8 and re-check accuracy (the PP-OCR models collapsed under
   post-training int8; the tiny models are built from int8-friendly ops but untested).
4. Teach the cost meter the student's coefficient.
5. Port to ESP-DL and time it on real hardware.
