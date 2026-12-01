# Model compression: how much compute can the existing models lose?

Goal: at least 1 frame/s on an ESP32 with no accuracy loss. The budget (docs/esp32_budget.md) is
**1.66 GFLOPs per frame on an ESP32-S3** and 4.76 on an ESP32-P4, with int8 (s8) models.
This note measures what int8 quantization, lower input resolutions and less detector tiling do
to the three Tier 1 models we already ship, on both benches.

**Short answer:**

- **Best setting that holds both benches at or above baseline:** detector input 416 and OCR
  det max side 800 (`SIGHT_YOLO_SIZE=416 SIGHT_OCR_DET_MAX_SIDE=800`, with the re-targeted
  416 detector graph). Mean GFLOPs per case **743 -> 377 on main (-49%)** and **531 -> 240 on
  edge (-55%)**. Accuracy: main 75.4/3.5 -> 82.5/1.8, edge 53.1/7.3 -> 54.2/5.2
  (found_ok / WRONG). Part of that gain is noise (one case = 1.75 / 1.04 points). Re-checked
  on current main: main 78.9/3.5 -> 80.7/3.5 at 718 -> 351 GFLOPs, but edge WRONG
  5.2 -> 8.3 (+3 cases, found_ok equal), so there it is close to, not strictly, no-loss.
- **int8 works for the UI detector** (no loss: main 80.7/3.5, edge 55.2/8.3, i.e. +1 WRONG
  case on edge; output SQNR 28 dB). **It does not work for PP-OCRv4** with plain post-training
  quantization: the recognizer collapses (main 15.8% found_ok), the text detector loses a case.
- **ESP-DL constraints hurt:** symmetric power-of-two scales cost the detector 13 dB SQNR.
- Dropping the SAHI tiles is the single biggest lever (743 -> 266 main, 531 -> 144 edge) but
  costs about one case of accuracy on each set.
- Even the best setting is **~230x over the ESP32-S3 budget (1.66 GFLOPs)** and ~80x over the
  P4's. Compressing the existing models cannot reach 1 fps on an ESP32; it needs much smaller
  models (see the end).

## Method

- Benches: `bench` on `bench/labels.json` (main, 57 cases) and `bench/labels_edge.json`
  (edge, 96 cases), cold numbers (`found_ok` / `WRONG_found`). Each case is 1.75 points on main
  and 1.04 points on edge, so a one-case change is the noise floor.
- All sweep runs use the same code: this branch before the merge of main (2117c86 plus the knobs).
  Baseline on that code: main 75.4% / 3.5%, edge 53.1% / 7.3%. It is deterministic (two baseline
  runs gave the same numbers, CPU EP gives the same numbers as DirectML on main).
- GFLOPs: `tools/compress/flops.py` counts 2 x MACs of Conv/MatMul for every model run recorded
  with `SIGHT_DUMP_INPUTS=<file>.txt` (warm-up runs excluded), divided by the number of cases
  (each case = one cold query on a fresh session + one warm repeat). The baseline mean (743 main,
  ~532 edge) matches the cost meter in docs/esp32_budget.md (747 / 538 mean).
- int8: static QDQ, int8 activations and weights, per-channel symmetric weights, MinMax
  calibration on real inputs dumped from a bench run (`SIGHT_DUMP_INPUTS=<dir>`: the exact
  letterboxed detector tiles, text-detector tiles and recognizer batches the pipeline feeds).
  int8 runs use `SIGHT_FORCE_CPU=1` so ORT's CPU EP runs real int8 kernels (QLinearConv etc.).
  `tools/compress/fidelity.py` reports output SQNR against the float model on held-out dumps.

New env knobs (defaults unchanged):

| knob | effect |
|---|---|
| `SIGHT_YOLO_SIZE=512\|416\|320` | detector input side; the graph must match (`tools/compress/yolo_resize.py`) |
| `SIGHT_YOLO_TILES=off\|WxH` | no SAHI tiles (full-ROI pass only) or another tile size (default 800x640) |
| `SIGHT_OCR_DET_MAX_SIDE=960\|800\|640` | text-detector max input side (default 1280) |
| `SIGHT_FORCE_CPU=1` | never use DirectML (int8 QDQ models) |
| `SIGHT_DUMP_INPUTS=dir` or `file.txt` | dump model inputs (calibration) or input shapes (FLOPs) |

The detector ONNX is fixed at 640x640, but it is fully convolutional: `yolo_resize.py` rewrites
the input shape, the anchor-count Reshapes, the C2PSA attention Reshapes (it is a YOLO11-style
graph with a stride-32 attention block) and the anchor/stride constants. At 640 the rewritten
graph is bit-identical to the original.

## Where the compute goes (baseline, mean per case)

| | detector (ui_yolov8n) | OCR det | OCR rec | total |
|---|---|---|---|---|
| main | 546 (8.1 runs x 67.8) | 39 | 158 | **743** |
| edge | ~460 | ~43 | ~28 | **~532** |

GFLOPs per single run: detector 67.8 at 640, 43.3 at 512, 28.6 at 416, 16.9 at 320.
OCR det 18.4 at 1280x1280, 4.6 at 640x640. OCR rec 1.34 per 48x320 line.

## 1. int8 quantization

| models in int8 (rest float) | main found_ok / WRONG | edge found_ok / WRONG | output SQNR |
|---|---|---|---|
| none (baseline) | 75.4 / 3.5 | 53.1 / 7.3 | - |
| detector | **80.7 / 3.5** | 55.2 / 8.3 | 28.0 dB |
| OCR det | 73.7 / 5.3 | 52.1 / 7.3 | 5.9 dB |
| OCR rec | 15.8 / 0.0 | 10.4 / 0.0 | 4.2 dB |
| all three | (run killed by OOM) | 12.5 / 1.0 | - |
| detector, power-of-two scales (ESP-DL style) | not benched | not benched | 14.9 dB |

- **Detector: int8 is free.** found_ok goes up on both sets (likely noise-level luck), WRONG
  is unchanged on main and +1 case on edge. Weights 80 MB fp32 -> 20.7 MB int8.
- **PP-OCRv4 does not survive plain PTQ.** The recognizer collapses (almost every query becomes
  a miss: text no longer matches), and the text detector loses one case on main. Tried for the
  recognizer: MinMax (5.4 dB), Conv+MatMul only (8.1 dB), see SQNR table below. Percentile
  calibration ran out of memory. PP-OCR's own int8 releases use quantization-aware training;
  that, or mixed precision (keep the SVTR neck/head in float), is what it would take.
- **ESP-DL constraints hurt.** Symmetric activations with power-of-two scales (what ESP-DL's s8
  kernels use) cost the detector 13 dB of output SQNR (28.0 -> 14.9 dB) and the text detector
  goes negative (-1.3 dB). Per-channel weights are kept. Expect to need ESP-PPQ's
  pow2-aware calibration / QAT on the device path, not ORT's float scales rounded up.

OCR quantization recipes (output SQNR on held-out dumps, higher is better):

| model | recipe | SQNR |
|---|---|---|
| ppocr_rec | all ops, MinMax | 4.2-5.4 dB |
| ppocr_rec | Conv + MatMul only | 8.1 dB |
| ppocr_det | all ops, MinMax (Constant weights left as activations) | 5.9 dB |
| ppocr_det | weights promoted to initializers, per-channel | fails to load: the graph is opset 12, per-channel DequantizeLinear needs opset 13 |
| ui_yolov8n | all ops, MinMax | 28.0 dB |
| ui_yolov8n | + symmetric activations, power-of-two scales | 14.9 dB |

## 2. Resolution and tiling sweep (DirectML, float)

| setting | GFLOPs main | main found_ok / WRONG | GFLOPs edge | edge found_ok / WRONG |
|---|---|---|---|---|
| **baseline** (640, tiles 800x640, OCR 1280) | 743 | 75.4 / 3.5 | 531 | 53.1 / 7.3 |
| OCR det 960 | 721 | 75.4 / 3.5 | 514 | 56.2 / 6.2 |
| **OCR det 800** | 690 | 75.4 / 3.5 | 500 | 55.2 / 6.2 |
| OCR det 640 | 637 | 68.4 / 3.5 | 490 | 53.1 / 5.2 |
| detector 512 | 546 | 75.4 / 5.3 | 370 | 52.1 / 8.3 |
| detector 416 | 427 | 82.5 / 1.8 | 270 | 51.0 / 9.4 |
| detector 320 | 333 | 75.4 / 7.0 | 189 | 52.1 / 8.3 |
| no SAHI tiles (full pass only) | 266 | 77.2 / 5.3 | 144 | 52.1 / 8.3 |
| OCR 800 + tiles 1280x960 | 447 | 77.2 / 5.3 | 303 | 54.2 / 6.2 |
| OCR 800 + no tiles | 210 | 73.7 / 7.0 | 110 | 54.2 / 6.2 |
| OCR 800 + detector 512 | 497 | 75.4 / 5.3 | 337 | 54.2 / 7.3 |
| **OCR 800 + detector 416** | **377** | **82.5 / 1.8** | **240** | **54.2 / 5.2** |
| OCR 800 + detector 320 | 278 | 75.4 / 7.0 | 160 | 54.2 / 6.2 |
| OCR 800 + detector 416 + tiles 1280x960 | 273 | 77.2 / 7.0 | 154 | 55.2 / 5.2 |
| OCR 800 + int8 detector (CPU EP) | 670 | 77.2 / 5.3 | 483 | 56.2 / 5.2 |

GFLOPs of an int8 run are the same MACs as float; int8 makes each one cheaper on the device,
it does not remove any.

Reading the table:

- **OCR det max side 800** keeps main exactly (75.4 / 3.5) and improves edge (55.2 / 6.2); 960
  also passes with less saving; 640 loses 4 cases on main. Fewer, cleaner text boxes at 800 also
  cut recognizer work (158 -> 130 GFLOPs on main).
- **Detector resolution alone:** 416 gives the best main score of the sweep (82.5 / 1.8) but
  loses 2 cases on edge; 512 and 320 add WRONG cases. Combined with OCR 800, 416 passes both
  sets (the OCR change recovers the edge cases), and 512 does not (+1 WRONG on main).
- **Tiling is the biggest lever:** the detector runs ~8 times per frame (full pass + 7 SAHI
  tiles on large screens). Full pass only cuts the detector 8x (546 -> 68 GFLOPs, total
  743 -> 266) and loses exactly one case per set: web-archive-org-log-in (OCR reads the merged
  "SIGN UP | LOG IN" line; only the tiled detector separates the two buttons) and
  edge-forms-i-agree-to-the-terms (checkbox + label). It gains two other main cases. Larger tiles
  (1280x960, about half the tile runs) sit in between.
- **Can the detector be skipped where OCR already explains a region?** Mostly: with no tiles
  only those two cases break, and both are text that OCR found but could not split into the
  right control. So the tiles are needed only where an OCR line spans several controls or a
  label sits next to a small widget. A text-first pipeline that runs the detector (at full
  resolution) only on those regions and on areas without text, instead of 8 full-screen
  passes, should keep tiling accuracy at close to the no-tiles cost. Not implemented here.

## 3. Best settings found

| setting | GFLOPs main (edge) | saved | main | edge | verdict |
|---|---|---|---|---|---|
| baseline | 743 (531) | - | 75.4 / 3.5 | 53.1 / 7.3 | |
| OCR det 800 | 690 (500) | 7% (6%) | 75.4 / 3.5 | 55.2 / 6.2 | passes, small saving |
| **detector 416 + OCR det 800** | **377 (240)** | **49% (55%)** | **82.5 / 1.8** | **54.2 / 5.2** | **best that passes both** |
| detector 416 + OCR 800 + tiles 1280x960 | 273 (154) | 63% (71%) | 77.2 / 7.0 | 55.2 / 5.2 | edge passes, main +2 WRONG |
| no tiles | 266 (144) | 64% (73%) | 77.2 / 5.3 | 52.1 / 8.3 | -1 case each set |
| no tiles + OCR det 800 | 210 (110) | 72% (79%) | 73.7 / 7.0 | 54.2 / 6.2 | -1 found, +2 WRONG on main |
| + int8 detector | same MACs | 4x smaller weights | 80.7 / 3.5 (alone) | 55.2 / 8.3 (alone) | usable; OCR int8 is not |

Check on current main (after merging main into this branch; GFLOPs from the bench cost meter,
per cold frame):

| merged code | GFLOPs mean / median | det / OCR det / OCR rec | found_ok / WRONG |
|---|---|---|---|
| baseline, main set | 717.6 / 651.9 | 549 / 40 / 128 | 78.9 / 3.5 |
| OCR det 800, main set | 668.1 / 571.2 | 549 / 16 / 103 | 77.2 / 5.3 |
| **detector 416 + OCR det 800, main set** | **351.0 / 358.1** | 232 / 16 / 103 | **80.7 / 3.5** |
| baseline, edge set | 531.7 / 393.4 | 462 / 43 / 27 | 57.3 / 5.2 |
| **detector 416 + OCR det 800, edge set** | **237.2 / 176.2** | 195 / 17 / 25 | 57.3 / **8.3** |
On merged code OCR 800 alone no longer passes main (-1 found, +1 WRONG). The 416 + 800
combination passes main (+1 found, same WRONG) and keeps edge found_ok, but **edge WRONG rises
by 3 cases (5.2% -> 8.3%)**, at -51% / -55% compute. So on current main it is not a strict
"no loss" setting; the extra WRONGs need a look (likely small edge-page controls at 416)
before adopting it. On the pre-merge code it passed both sets cleanly.

Recommended to try next on the device path: detector 416 + OCR det 800 + int8 detector.
The int8 detector was benched at 640 (with and without OCR 800), not at 416: calibrating a
416 int8 detector needs a 416 input dump (one bench run with `SIGHT_DUMP_INPUTS`).

## What it would take to reach 1 fps on an ESP32-S3

The best no-loss setting is 377 / 240 GFLOPs (main / edge mean), the most aggressive one
tried 210 / 110; the budget is 1.66. Compressing these models gives 2-5x; the gap is 70-230x. The detector is a ~20M
parameter YOLO11m-class model (67.8 GFLOPs per run, 10x YOLO11n), and the recognizer is
PP-OCRv4 server-size SVTR. The realistic path is model replacement: a YOLO11n-class detector at
320 (1.6 GFLOPs) run once per frame on changed regions only, the PP-OCR mobile det at ~380 px
tiles, and recognizing only the text lines a query needs (1.34 GFLOPs per line), all int8 with
pow2-aware calibration or QAT.

## Reproduce

```sh
# calibration + shape dumps come from a normal bench run
SIGHT_DUMP_INPUTS=dump ./target/release/bench.exe ...
python tools/compress/quantize.py --dump dump --models models --out models_int8 [--pow2]
python tools/compress/fidelity.py dump models models_int8
python tools/compress/yolo_resize.py models/ui_yolov8n.onnx m416/ui_yolov8n.onnx 416
SIGHT_DUMP_INPUTS=shapes.txt SIGHT_OCR_DET_MAX_SIDE=800 ./target/release/bench.exe ...
SIGHT_MODELS_DIR=models python tools/compress/flops.py --dump shapes.txt --frames 57
```

int8 models (all three, MinMax, float scales): `models_int8/` next to `models/`
(untracked; same file names, plus icon_memory.json and ppocr_keys.txt). Use only
`models_int8/ui_yolov8n.onnx`; the OCR int8 files are kept for reference and are not usable.
