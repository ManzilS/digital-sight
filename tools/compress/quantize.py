"""Static int8 (QDQ, per-channel symmetric weights) quantization of the three Tier 1 models.

Calibration data is what the pipeline really feeds the models: run a bench with
SIGHT_DUMP_INPUTS=<dir> (see ort_backend.rs) and pass that dir here.

  python tools/compress/quantize.py --dump DIR --models models --out models_int8 [--pow2]
      [--only ui_yolov8n,ppocr_det,ppocr_rec] [--samples 32]

--pow2 rounds every scale up to a power of two and makes activations symmetric (zero point 0),
which is what ESP-DL's s8 kernels use; weights are re-rounded to the new scale.

The detector is quantized from ui_yolov8n.original.onnx (fp32) when present, since the deployed
ui_yolov8n.onnx stores fp16 weights.
"""
import argparse
import collections
import os
import random
import re
import shutil
import tempfile

import numpy as np
import onnx
from onnx import numpy_helper
from onnxruntime.quantization import (CalibrationDataReader, CalibrationMethod, QuantFormat,
                                      QuantType, quantize_static)
from onnxruntime.quantization.shape_inference import quant_pre_process

FILE_RE = re.compile(r"(.+)_(\d+)_(\d+)x(\d+)x(\d+)x(\d+)\.f32$")
INPUT_NAMES = {"ui_yolov8n": "images", "ppocr_det": "x", "ppocr_rec": "x"}


class DumpReader(CalibrationDataReader):
    def __init__(self, files, name):
        self.files = list(files)
        self.name = name

    def get_next(self):
        while self.files:
            path, shape = self.files.pop()
            a = np.fromfile(path, dtype=np.float32)
            if a.any():
                return {self.name: a.reshape(shape)}
        return None


def pick_files(dump, stem, samples, seed=0):
    by_shape = collections.defaultdict(list)
    for f in os.listdir(dump):
        mt = FILE_RE.match(f)
        if mt and mt.group(1) == stem:
            shape = tuple(int(mt.group(i)) for i in range(3, 7))
            by_shape[shape].append(os.path.join(dump, f))
    rng = random.Random(seed)
    # Spread samples over input shapes (OCR width buckets, tile shapes).
    out = []
    shapes = sorted(by_shape)
    per = max(1, samples // max(1, len(shapes)))
    for s in shapes:
        files = by_shape[s]
        rng.shuffle(files)
        out += [(f, s) for f in files[:per]]
    rng.shuffle(out)
    return out[:samples] if len(out) > samples else out


def clear_reshape_allowzero(model):
    for node in model.graph.node:
        if node.op_type == "Reshape":
            for attr in node.attribute:
                if attr.name == "allowzero":
                    attr.i = 0


def pow2_scales(model):
    """Round QDQ scales up to powers of two; re-round int8 weights to their new scale."""
    inits = {t.name: t for t in model.graph.initializer}
    consumers = collections.defaultdict(list)
    for n in model.graph.node:
        for i in n.input:
            consumers[i].append(n)
    done = set()
    for n in model.graph.node:
        if n.op_type not in ("QuantizeLinear", "DequantizeLinear"):
            continue
        scale_name = n.input[1]
        if scale_name in done or scale_name not in inits:
            continue
        done.add(scale_name)
        s = numpy_helper.to_array(inits[scale_name]).astype(np.float64)
        s2 = np.power(2.0, np.ceil(np.log2(np.maximum(s, 1e-30))))
        # Weights: int8 initializer feeding a DequantizeLinear.
        if n.op_type == "DequantizeLinear" and n.input[0] in inits:
            q = numpy_helper.to_array(inits[n.input[0]]).astype(np.float64)
            axis = next((a.i for a in n.attribute if a.name == "axis"), 1)
            shape = [1] * q.ndim
            if s.ndim == 1 and s.size > 1:
                shape[axis] = -1
            w = q * s.reshape(shape)
            q2 = np.clip(np.round(w / s2.reshape(shape)), -127, 127)
            dt = numpy_helper.to_array(inits[n.input[0]]).dtype
            inits[n.input[0]].CopyFrom(numpy_helper.from_array(q2.astype(dt), n.input[0]))
        inits[scale_name].CopyFrom(
            numpy_helper.from_array(s2.astype(numpy_helper.to_array(inits[scale_name]).dtype), scale_name))
    return len(done)


def promote_constants(model):
    """Constant nodes -> initializers, so the quantizer sees PP-OCR weights as weights."""
    for n in list(model.graph.node):
        if n.op_type == "Constant" and n.attribute and n.attribute[0].name == "value":
            t = onnx.TensorProto()
            t.CopyFrom(n.attribute[0].t)
            t.name = n.output[0]
            model.graph.initializer.append(t)
            model.graph.node.remove(n)


METHODS = {"minmax": CalibrationMethod.MinMax, "percentile": CalibrationMethod.Percentile,
           "entropy": CalibrationMethod.Entropy}


def quantize_one(stem, src, dst, dump, samples, pow2, method="minmax", op_types=None):
    tmp = tempfile.mkdtemp()
    m = onnx.load(src)
    clear_reshape_allowzero(m)
    promote_constants(m)
    fp32 = os.path.join(tmp, "fp32.onnx")
    onnx.save(m, fp32)
    pre = os.path.join(tmp, "pre.onnx")
    try:
        quant_pre_process(fp32, pre, skip_symbolic_shape=(stem == "ui_yolov8n"))
    except Exception as e:  # noqa: BLE001 - fall back to the raw graph
        print(f"  pre-process failed ({e}); quantizing raw graph")
        pre = fp32
    files = pick_files(dump, stem, samples)
    print(f"  {stem}: {len(files)} calibration inputs, shapes {sorted(set(s for _, s in files))}")
    extra = {"WeightSymmetric": True, "ActivationSymmetric": pow2,
             "CalibMovingAverage": False}
    quantize_static(pre, dst, DumpReader(files, INPUT_NAMES[stem]),
                    quant_format=QuantFormat.QDQ, per_channel=True,
                    activation_type=QuantType.QInt8, weight_type=QuantType.QInt8,
                    calibrate_method=METHODS[method], extra_options=extra,
                    op_types_to_quantize=op_types)
    if pow2:
        q = onnx.load(dst)
        n = pow2_scales(q)
        onnx.save(q, dst)
        print(f"  pow2: rounded {n} scales")
    shutil.rmtree(tmp, ignore_errors=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--dump", required=True)
    ap.add_argument("--models", default="models")
    ap.add_argument("--out", required=True)
    ap.add_argument("--only", default="ui_yolov8n,ppocr_det,ppocr_rec")
    ap.add_argument("--samples", type=int, default=32)
    ap.add_argument("--pow2", action="store_true")
    ap.add_argument("--method", default="minmax", choices=sorted(METHODS))
    ap.add_argument("--ops", default=None,
                    help="comma list of op types to quantize (default: all ORT supports), e.g. Conv,MatMul")
    a = ap.parse_args()
    ops = a.ops.split(",") if a.ops else None
    os.makedirs(a.out, exist_ok=True)
    for f in ("ui_yolov8n.onnx", "ppocr_det.onnx", "ppocr_rec.onnx", "ppocr_keys.txt", "icon_memory.json"):
        if not os.path.exists(os.path.join(a.out, f)):
            shutil.copy(os.path.join(a.models, f), os.path.join(a.out, f))
    for stem in a.only.split(","):
        src = os.path.join(a.models, stem + ".onnx")
        if stem == "ui_yolov8n" and os.path.exists(os.path.join(a.models, "ui_yolov8n.original.onnx")):
            src = os.path.join(a.models, "ui_yolov8n.original.onnx")
        quantize_one(stem, src, os.path.join(a.out, stem + ".onnx"), a.dump, a.samples, a.pow2, a.method, ops)


if __name__ == "__main__":
    main()
