"""Output SQNR (dB) of quantized models against the fp32/fp16 originals on dumped real inputs.

  python tools/compress/fidelity.py DUMP_DIR REF_MODELS_DIR QUANT_DIR [QUANT_DIR...]
"""
import os
import sys

import numpy as np
import onnxruntime as ort

sys.path.insert(0, os.path.dirname(__file__))
from quantize import INPUT_NAMES, pick_files  # noqa: E402


def sqnr(ref, out):
    return 10 * np.log10((ref ** 2).mean() / max(((ref - out) ** 2).mean(), 1e-20))


def main():
    dump, ref_dir, qdirs = sys.argv[1], sys.argv[2], sys.argv[3:]
    so = ort.SessionOptions()
    for stem in os.environ.get("FID_ONLY", "ui_yolov8n,ppocr_det,ppocr_rec").split(","):
        files = pick_files(dump, stem, 8, seed=123)
        ref = ort.InferenceSession(os.path.join(ref_dir, stem + ".onnx"), so, providers=["CPUExecutionProvider"])
        sess = [ort.InferenceSession(os.path.join(q, stem + ".onnx"), so, providers=["CPUExecutionProvider"])
                for q in qdirs]
        vals = [[] for _ in qdirs]
        for path, shape in files:
            x = np.fromfile(path, dtype=np.float32).reshape(shape)
            if not x.any():
                continue
            r = ref.run(None, {INPUT_NAMES[stem]: x})[0].astype(np.float64)
            for i, s in enumerate(sess):
                vals[i].append(sqnr(r, s.run(None, {INPUT_NAMES[stem]: x})[0].astype(np.float64)))
        print(stem, " ".join(f"{os.path.basename(q.rstrip('/'))}={np.mean(v):.1f}dB(min {np.min(v):.1f})"
                             for q, v in zip(qdirs, vals)))


if __name__ == "__main__":
    main()
