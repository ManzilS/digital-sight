# Model files

The eye's neural tier loads ONNX models from `eye/models/` (or the directory in `SIGHT_MODELS_DIR`).
**They are not in git and are not distributed with this repository.** Without them the eye still
works: it falls back to its built-in structural detector, glyph OCR and icon heuristics, which is
what CI and the test suite run against. Accuracy on real screens is much better with the models.

| File | What it is | Upstream | License |
|---|---|---|---|
| `ui_yolov8n.onnx` | Icon/control detector: OmniParser v2.0 `icon_detect` (a single-class YOLO; the ONNX metadata says Ultralytics YOLO11m, 20 M params) converted for DirectML with `tools/convert_detector.py` | [microsoft/OmniParser-v2.0](https://huggingface.co/microsoft/OmniParser-v2.0) | **AGPL-3.0** |
| `ppocr_det.onnx` | PP-OCRv4 text detector (DBNet, mobile) | [PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR) | Apache-2.0 |
| `ppocr_rec.onnx` + `ppocr_keys.txt` | English text recognizer (CTC) and its character list | PaddleOCR PP-OCRv4, or your own from `tools/rec_train/` | Apache-2.0 (upstream) |
| `icon_memory.json` | Icons taught at runtime (`POST /memory/teach`); created automatically | — | your data |

## License warning: the detector is AGPL-3.0

This repository is MIT. OmniParser's model card states that the `icon_detect` weights are
distributed under AGPL-3.0 (they derive from Ultralytics YOLO). Do not commit, bundle or
redistribute `ui_yolov8n.onnx` (or anything converted or distilled from it) with this project
unless you are prepared to meet AGPL-3.0's terms. Users who download it themselves accept those
terms for their own copy. A detector trained only on permissively licensed weights and data would
remove this constraint; `tools/distill/` distils from this teacher, so its students inherit the
same question.

## Getting the files

1. Detector: download `icon_detect/model.pt` from the OmniParser v2.0 model card above, export it
   to ONNX (Ultralytics `YOLO("model.pt").export(format="onnx")`), save it as
   `eye/models/ui_yolov8n.original.onnx`, then convert it for DirectML:

   ```sh
   python tools/convert_detector.py models/ui_yolov8n.original.onnx models/ui_yolov8n.onnx
   ```

2. OCR: take the PP-OCRv4 English mobile detection and recognition models from PaddleOCR in ONNX
   form, and the matching English character list, and save them as `ppocr_det.onnx`,
   `ppocr_rec.onnx` and `ppocr_keys.txt`.

`GET /health` on the running eye reports which models loaded and on which provider
(`detector_provider`, `ocr_det_provider`, `ocr_rec_provider`).

## Files the benchmarks were run with

Benchmark numbers in this repo were measured with these exact files:

| File | Size (bytes) | SHA-256 |
|---|---:|---|
| `ui_yolov8n.onnx` | 40,179,265 | `1d17cff23454d40e00e9de0aa4008e98b4780e12ddf6c9b2057ba616681c4f02` |
| `ui_yolov8n.original.onnx` | 80,305,670 | `c0d3d261e3368a5e51fe0d632c5d62e4bd4da489ac4b95fbbee450eb640e36fe` |
| `ppocr_det.onnx` | 4,745,517 | `d2a7720d45a54257208b1e13e36a8479894cb74155a5efe29462512d42f49da9` |
| `ppocr_rec.onnx` | 7,652,836 | `02672d591fee561a95a2491bd5504d66c812b145d1043026c5658ecc165c7e85` |
| `ppocr_keys.txt` | 285 | `f27a6aa993c9cb67a588e7ea9aea90bb96b8e51dec6ce98bd7e76c104c1829fe` |

Files you export yourself will likely hash differently (exporter versions differ); that is
expected, but results may then differ from the published numbers.
