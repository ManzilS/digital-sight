# Detector distillation (tiny UI detector for ESP32-class targets)

Distils the teacher `models/ui_yolov8n.onnx` (really YOLO11m: 20 M params, ~68 GFLOPs per
640 pass, and ~8 passes per large frame because of SAHI tiling) into a tiny single-class
YOLOv8-style student that reproduces the teacher's *final tiled output* in **one pass**.

Scripts only: data, runs and weights live outside the repo (`C:/Users/user/.cache/adsight-data`).

| script | what it does |
| --- | --- |
| `synth_ui.py` | writes random synthetic UI pages (forms, toolbars, dialogs, settings, mobile, window chrome, light/dark) |
| `capture.py` | renders ~270 public websites and the synthetic pages through Edge (Playwright, fresh profile) at 10 viewport/DPR profiles, light/dark, with scrolls |
| `teacher.py` | Python port of `detector.rs`: letterbox, decode, NMS, SAHI tiles + `merge_sahi_detections` |
| `pseudo_label.py` | labels every screenshot (and random crops/rescales) with the full teacher pipeline at the engine thresholds (conf 0.22, IoU 0.45, < 10 px dropped); split by page, ~8 % val |
| `train.py` | trains the student (YOLOv8 layout, width `--width`, slim head `--head-ch`) with ultralytics and exports ONNX `images[1,3,S,S] -> output0[1,5,N]` (same layout as the teacher) |
| `flops.py` | params / GFLOPs for configs or a trained `.pt` |
| `eval_agree.py` | student vs teacher box agreement (P/R at IoU 0.5) on the val split |

Held-out honesty: the benchmark sites (`bench/labels.json`: wikipedia, hackernews,
python.org, github, mdn, duckduckgo, weather.gov, archive.org, youtube) and
`bench/edge/*.html` are **not** in the training data, and `test-set/` is never used.

## Running a student in the engine

```
SIGHT_YOLO_SIZE=576         # student input side (detector.rs, default 640)
SIGHT_YOLO_TILES=off        # one pass per ROI instead of global + SAHI tiles
SIGHT_MODELS_DIR=<dir with the student saved as ui_yolov8n.onnx + the OCR models>
```

## Environments (Windows)

* ML: venv `C:/Users/user/.cache/adsight-ml` (torch cu128, ultralytics, onnx, onnxslim, pyyaml).
* The `onnxruntime-gpu` wheel there wants CUDA 13, so teacher inference runs in a separate venv
  with `onnxruntime-directml` (+ numpy, opencv-python-headless); `teacher.py` picks DirectML first.
* Capture: any venv with `playwright` (uses the installed Edge, `channel="msedge"`).

```
python synth_ui.py --out $D/synth_html --n 700
python capture.py --out $D/raw_web --shard 0 --nshards 6          # x6 shards
python capture.py --out $D/raw_synth --synth-dir $D/synth_html     # synthetic pages
python pseudo_label.py --teacher models/ui_yolov8n.onnx --raw $D/raw_web $D/raw_synth --out $D/ds2 --crops 1
python train.py --data $D/ds2/data.yaml --name w094_576 --width 0.09375 --imgsz 576 --time 0.6
python eval_agree.py --model $D/runs/w094_576/weights/best.onnx --imgsz 576 --data $D/ds2
```

Data built so far: 1404 web + 1397 synthetic screenshots -> 5181 train / 233 val samples
(full frames + 1 crop each; val is full frames of held-out pages), ~117 k teacher boxes.
`shrink.py` pre-downscales them to 576 so data loading is cheap.

## Results (bench on this branch, student run with `SIGHT_YOLO_SIZE=576 SIGHT_YOLO_TILES=off`)

Teacher: 20.06 M params, 67.8 GFLOPs per pass, ~8 passes per large frame (~339 GFLOPs/frame).
Student `w094_576` (width 0.09375, head 16, 576 input, one pass): 0.42 M params,
0.875 GFLOPs per frame (tools/model_cost.py), 1.7 MB fp32 / 0.42 MB int8.

| detector | GFLOPs/frame | teacher agreement (val, IoU 0.5) | main found_ok cold / warm (WRONG) | edge found_ok cold / warm (WRONG) |
| --- | --- | --- | --- | --- |
| teacher, tiled (baseline) | ~339 | - | 77.2 / 78.9 (3.5) | 58.3 / 58.3 (7.3 / 10.4) |
| student, 3 epochs | 0.875 | P 0.578 R 0.092 | 77.2 / 77.2 (1.8) | 57.3 / 57.3 (10.4 / 11.5) |
| student, ~85 epochs (`G_w094_576`) | 0.875 | P 0.723 R 0.501 | **82.5 / 82.5 (3.5)** | 56.2 / 56.2 (**12.5** / 12.5) |

The 3-epoch student is badly undertrained (the shared GPU kept stalling, so those epochs
ran on CPU). The ~85-epoch student was trained on the GPU, starting from that checkpoint.
It beats the baseline on the main set at the same WRONG rate. On the edge set it is 2 points
lower and WRONG goes from 7.3 to 12.5, so it is not yet "no accuracy loss". Measured
against the full tiled teacher it recovers half of the boxes at IoU 0.5 (R 0.50). Most of the
misses are probably the small elements that SAHI tiles found on tall mobile and HiDPI frames.

Next steps: train longer and on more data (the loss was still falling), lower the score
threshold for the student or calibrate its confidence, try width 0.125 at 512, and look at
which edge cases now go WRONG.
