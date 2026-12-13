# Tiny screen-text recognizer (ppocr_rec.onnx drop-in)

A ~0.25M-parameter CRNN for crisp screen-rendered UI text that replaces PP-OCRv4 rec
(1.90M params, ~4.19 MFLOPs per input column) at ~0.10 MFLOPs per column, for the ESP32
budget. Same input/output convention, so `ocr.rs` decodes it unchanged:

* input `N x 3 x 48 x W`, BGR planes, `x / 127.5 - 1` (what `render_rec_crop` feeds: each
  line alone, right-edge padded to its width bucket 160/320/640/960/1280);
* output `N x W/8 x 97` softmax, class 0 = CTC blank, 1..95 = `ppocr_keys.txt` (copied here
  as `charset.txt`), 96 = space;
* ops: Conv (BN folded), ReLU, Add, Softmax only (int8-friendly for ESP-DL).

Architecture (`model.py`): 3x3 s2 stem, depthwise-separable blocks down to 3 x W/8, a (3,1)
conv collapsing the height, three residual depthwise (1x5) temporal blocks for context, 1x1
classifier. No LSTM.

## Files

| file | what |
| --- | --- |
| `synth.py` | synthetic UI text lines: ~50 Windows fonts, 9-32 px, grayscale or ClearType-like subpixel AA, light/dark/colored/gradient/noisy backgrounds, low contrast, DBNet-like crop jitter, resized like `render_rec_crop` |
| `build_words.py` | builds `words.txt` (vocabulary from the Python stdlib sources; no bench text) |
| `teacher.py` | loads real line crops + teacher text dumped by the Rust pipeline, split by image hash |
| `datagen.py` | torch-free worker side: sampling + ocr.rs-style bucket padding |
| `train.py` | CTC training (AdamW, cosine over a time budget, bf16 autocast on CUDA; `--device cpu`, `--init CKPT` to continue) |
| `export_eval.py` | ONNX export, FLOPs/column, line accuracy vs the teacher on held-out crops |

## Run

```sh
PY=~/.cache/adsight-ml/Scripts/python.exe   # torch CUDA venv (any venv with torch works)
cd tools/rec_train
$PY build_words.py
# Teacher crops: every recognizer input line + PP-OCR's text, per bench image.
SIGHT_REC_DUMP=$DUMP/main SIGHT_MODELS_DIR=models ./target/release/bench.exe --out x.json
SIGHT_REC_DUMP=$DUMP/edge SIGHT_MODELS_DIR=models ./target/release/bench.exe --labels bench/labels_edge.json --out y.json
$PY train.py --out runs/a --minutes 45                                   # synthetic only
$PY train.py --out runs/b --minutes 45 --teacher $DUMP/main $DUMP/edge --teacher-frac 0.05  # + teacher "train" split
$PY train.py --device cpu --threads 14 --batch 64 --init runs/b/last.pt --out runs/c --minutes 35  # when the GPU is busy
$PY export_eval.py --ckpt runs/b/last.pt --onnx ppocr_rec.onnx --teacher $DUMP/main $DUMP/edge
```

Then put the ONNX as `ppocr_rec.onnx` next to copies of the other models and keys, and bench
with the cost knob so the per-frame FLOPs use this model's cost instead of PP-OCR's fit:

```sh
SIGHT_REC_COST=0,<FLOPs per column>,0 SIGHT_MODELS_DIR=models_rec ./target/release/bench.exe --out z.json
```

`SIGHT_REC_COST="c0,c1,c2[,act]"` (cost.rs) sets the recognizer cost per line of width W to
`c0 + c1*W + c2*W^2` FLOPs (export_eval.py prints c1). `SIGHT_REC_DUMP=DIR` (ocr.rs) writes
each recognizer input line as a PPM plus `labels.tsv` (`file, image, text, confidence`).

Honesty note: all real crops come from the bench images (test-set/ is the bench). The
teacher split puts half the images (md5 of the name, even) in "eval" and never trains on
them; a model trained with `--teacher` has seen lines from the other half of the bench images.

Practical notes (shared machine): data workers must not import torch (each import commits
~1.6 GB on Windows; it exhausted the page file); when another job saturates the 3060
(100 % util, <2 GB free) a training step can take minutes, while CPU training runs at
~1 s per 64-line batch. Only 4 input widths are used per batch (160/320/640/1280) because
the first call per shape is slow. `last.pt` is saved every 2 minutes.
