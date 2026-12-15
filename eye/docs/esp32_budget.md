# ESP32 compute and memory budget

What one frame costs today, what an ESP32-S3 or ESP32-P4 can run, and the budget for
1 frame per second. All numbers are reproducible:

- `python -I tools/model_cost.py --models <models dir>`: per-model FLOPs, parameters,
  activation memory, and the scaling laws below.
- `bench` now records the work of every model run (`sight_tier1::cost`, counted in
  `OrtSession::run_nchw`) and writes it per case as `cost` / `warm_cost` in the JSON, plus a
  `== Work per cold frame ==` summary with implied ESP32 seconds per frame.

FLOPs here are 2 x MACs of Conv / ConvTranspose / MatMul / Gemm, the same convention as
Ultralytics' "GFLOPs" (YOLO11n = 6.5). Element-wise ops add about 2% and are not counted.

## Models

| model file | what it really is | input | GFLOPs per run | params | int8 weights | peak int8 activations |
|---|---|---|---|---|---|---|
| `ui_yolov8n.onnx` | **YOLO11m** (OmniParser icon detector, 1 class; ONNX metadata says "Ultralytics YOLO11m") | 1x3x640x640, fixed | 67.76 | 20.06 M | 20.1 MB | 19.7 MB |
| `ppocr_det.onnx` | PP-OCRv4 text det (DBNet, mobile) | 1x3xHxW | 11,239.375 x H x W + 223,488 FLOPs (4.60 at 640x640, 18.4 at 1280x1280) | 1.17 M | 1.2 MB | 24 B/px (39.3 MB at 1280x1280) |
| `ppocr_rec.onnx` | PP-OCRv4 text rec (SVTR, mobile) | Nx3x48xW | per line 288,000 + 4,188,894 x W + 15 x W^2 FLOPs (1.34 at W=320) | 1.90 M | 1.9 MB | 1,536 B per column per line |

The detector is named `yolov8n` but is a YOLO11m: 10.4x the FLOPs of YOLO11n at the same
input size. The fits are exact (0.00% residual) over the sizes measured (OCR det 320x320 to
960x1280; OCR rec W = 80 to 1280; a batch of N lines costs N single lines). Peak
activations are a graph-order liveness estimate at 1 byte per element (ESP-DL runs int8);
a better memory planner can lower them, not by orders of magnitude.

The constants used by the Rust counter are in `crates/sight-tier1/src/cost.rs`.

## Work per cold frame (bench, 2026-12-01, branch head before any speed-ups)

A cold frame is a new session: frame push plus the first query. Warm repeat queries did no
model work at all (0.0 GFLOPs on both sets: they are answered from memory).

Main set (`bench/labels.json`, 57 cases on 15 images; found_ok 75.4% cold / 77.2% warm,
WRONG 3.5%, unchanged by the instrumentation):

| per cold frame | mean | median |
|---|---|---|
| **total GFLOPs** | **747.4** | **644.3** |
| detector (YOLO11m 640 tiles) | 549.3 (73%) | 338.8 |
| OCR det | 40.2 (5%) | 27.6 |
| OCR rec | 157.9 (21%) | 122.3 |
| detector runs / frame | 8.1 (5 to 16) | |
| OCR det runs / frame | 2.4 (tiles up to 1280x1280) | |
| rec batches / lines | 14.3 / 86.7 (up to 324 lines) | |
| implied ESP32-S3 s/frame | 449 | 387 |
| implied ESP32-P4 s/frame | 157 | 135 |

Edge set (`bench/labels_edge.json`, 96 cases on 9 images; found_ok 53.1%, WRONG 7.3%,
unchanged):

| per cold frame | mean | median |
|---|---|---|
| **total GFLOPs** | **537.6** | **404.1** |
| detector | 461.6 (86%) | 338.8 |
| OCR det | 43.2 (8%) | 27.6 |
| OCR rec | 32.8 (6%) | 30.9 |
| detector runs / frame | 6.8 | |
| OCR det runs / frame | 2.7 | |
| rec batches / lines | 6.3 / 22.4 | |
| implied ESP32-S3 s/frame | 323 | 243 |
| implied ESP32-P4 s/frame | 113 | 85 |

Typical shapes: a 1440x900 desktop screenshot costs 5 detector tiles (338.8 GFLOPs) + two
OCR det tiles (27.6) + 20-80 text lines (25-280); a phone screenshot 11 tiles (745.4); a
2560x1600 or camera image 13-16 tiles (881-1084).

## ESP32 throughput (sourced)

Espressif's ESP-DL `coco_detect` benchmark (YOLO11n, int8, model time only, perf-optimized
build), current README:

| chip | clock | YOLO11n 640x640 (6.5 GFLOPs) | YOLO11n 320x320 (1.63 GFLOPs) | effective int8 throughput |
|---|---|---|---|---|
| ESP32-S3 | 240 MHz | 3,906.3 ms | 961.5 ms | **1.66 GFLOP/s** |
| ESP32-P4 | 400 MHz | 1,366.0 ms | 312.5 ms | **4.76 GFLOP/s** |
| (ESP32-S31) | 320 MHz | 2,199.4 ms | 529.9 ms | 2.96 GFLOP/s |

Older `coco_detect` releases (0.1.0 to 0.3.2) and the ESP-DL workshop measured about
26,000 ms for the same 640 model on the S3 (0.25 GFLOP/s); version 0.4.1 measured 5,556 ms.
The kernels have improved about 6.7x since, so use the current numbers, and treat 0.25
GFLOP/s as the pessimistic floor. Both are in `cost.rs` (`ESP32_S3_FLOPS`,
`ESP32_P4_FLOPS`, `ESP32_S3_FLOPS_OLD`). Note the P4's 400 MHz needs chip revision v3.x;
v1.x parts default to 360 MHz (10% slower).

## Budget for 1 frame per second

| | ESP32-S3 | ESP32-P4 |
|---|---|---|
| compute budget per frame (model time only) | **<= 1.66 GFLOPs** (0.25 on old kernels) | **<= 4.76 GFLOPs** |
| today, main median / mean | 644 / 747 GFLOPs: **388x / 450x over** | **135x / 157x over** |
| today, edge median / mean | 404 / 538 GFLOPs: **243x / 324x over** | **85x / 113x over** |
| single detector run that fits | YOLO11n at 320 (1.63) - and nothing else | YOLO11n at 640 (6.5) does not fit; YOLO11n at ~544 (4.7) or 320 + OCR |
| one PP-OCRv4 det tile that fits | ~380x380 px (1.66 GFLOPs) | ~650x650 px |
| text lines that fit (rec at W=320, 1.34 GFLOPs each) | ~1 | ~3 |

Pre/post-processing is extra (ESP-DL: about 100 ms on the S3, 30 ms on the P4 for YOLO11n at
640), so the real model budget is a bit lower than the table.

What the numbers say:

- The detector is 73-86% of the work. Swapping YOLO11m for a YOLO11n-sized model is 10.4x;
  running one tile per frame instead of 5-16 is another 5-16x. Together that is the
  difference between ~550 and ~6.5 GFLOPs.
- OCR recognition is the second cost on text-heavy pages (up to 399 GFLOPs for 324 lines on
  a desktop screenshot since removed from the test set) and grows with every line: width-bucket padding (lines are
  padded to 160/320/640/960/1280) is part of it. Recognizing only lines relevant to the
  query, or caching recognized lines across frames, scales with the query instead of the
  page.
- OCR detection is small today (28-110 GFLOPs) but runs at up to 1280x1280 per tile.

## Memory

| | ESP32-S3 | ESP32-P4 |
|---|---|---|
| on-chip SRAM | 512 KB (+ 384 KB ROM) | 768 KB HP L2MEM (+ 32 KB LP SRAM, 128 KB ROM) |
| PSRAM | octal SPI, modules with 2 / 8 / 16 MB (WROOM-1 N16R16VA: 16 MB) | in-package 16 MB (P4NRW16X) or 32 MB (P4NRW32X) |
| flash | up to 16 MB on WROOM-1 (WROOM-2: 32 MB) | external; dev kits ship 16 MB |

Against today's pipeline:

- **Weights** (int8): detector 20.1 MB + OCR 3.1 MB = 23.2 MB. Does not fit in 16 MB of S3
  flash; fits the P4's flash only with a 32 MB part. A YOLO11n-sized detector (2.6 M params)
  brings the total to ~5.7 MB.
- **Activations** (int8 peak live set): 19.7 MB for one 640x640 detector run, 39.3 MB for a
  1280x1280 OCR det tile. Neither fits the S3's 8/16 MB PSRAM; the OCR tile does not fit the
  P4's 32 MB either. At 320x320 the detector needs ~4.9 MB (S3 with 8 MB PSRAM: tight but
  possible). OCR det tiles must stay under ~600x600 (8.6 MB) on the S3.
- **The frame itself**: a 1920x1080 RGB888 frame is 6.2 MB, 1440x900 is 3.9 MB. On the S3
  it has to be streamed or downscaled before inference, not kept whole next to a model's
  activations.
- Internal SRAM (512 / 768 KB) holds only the working tiles of each layer; ESP-DL keeps
  weights in flash/PSRAM and activations in PSRAM for models this size, which is already
  what the throughput numbers above measure.

## Sources

- ESP-DL `coco_detect` model README (current: S3 3,906.3 ms, P4 1,366.0 ms, S31 2,199.4 ms
  at 640; 961.5 / 312.5 / 529.9 ms at 320; clocks 240 / 400 / 320 MHz):
  https://github.com/espressif/esp-dl/blob/master/models/coco_detect/README.md
- Older measurements of the same model: `coco_detect` 0.1.0 (26,919 ms) and 0.3.2
  (26,163 ms), 0.4.1 (5,556 ms):
  https://components.espressif.com/components/espressif/coco_detect/versions/0.3.2/readme ,
  https://components.espressif.com/components/espressif/coco_detect/versions/0.4.1/readme ;
  ESP-DL workshop (~26 s at 640 on S3):
  https://developer.espressif.com/workshops/edge-ai-with-esp32-s3/assignment-6/
- ESP32-P4 datasheet (768 KB HP L2MEM, 32 KB LP SRAM, 128 KB ROM, 400 MHz HP cores,
  16/32 MB in-package PSRAM variants):
  https://documentation.espressif.com/esp32-p4_datasheet_en.html ; 360 MHz default on
  revision v1.3 and 400 MHz on v3.x:
  https://documentation.espressif.com/esp32-p4-chip-revision-v3.x_user_guide_en.html
- ESP32-S3 datasheet (512 KB SRAM, 384 KB ROM, 240 MHz):
  https://documentation.espressif.com/ESP32-S3_Datasheet_En.html ; module flash/PSRAM
  options (up to 16 MB flash + 16 MB octal PSRAM, N16R16VA):
  https://documentation.espressif.com/esp32-s3-wroom-1_wroom-1u_datasheet_en.html ;
  WROOM-2 (32 MB flash): https://documentation.espressif.com/esp32_s3_wroom_2_datasheet_en.html
- YOLO11n 6.5 GFLOPs / YOLO11m 68.0 GFLOPs at 640: Ultralytics YOLO11 model table,
  https://docs.ultralytics.com/models/yolo11/
