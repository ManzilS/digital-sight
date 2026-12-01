"""Count model compute (GFLOPs = 2 x multiply-accumulates of Conv/ConvTranspose/MatMul/Gemm).

  python tools/compress/flops.py MODEL.onnx N C H W      # one input shape
  python tools/compress/flops.py --dump DIR [--frames K]  # sum over a SIGHT_DUMP_INPUTS dump

With --dump, every <model>_<n>_<NxCxHxW>.f32 file (or line of a shapes.txt written with
SIGHT_DUMP_INPUTS=<file>.txt) is one model run; all-zero warm-up inputs are skipped when the
tensors are present. Model files are looked up in SIGHT_MODELS_DIR (default models/).
"""
import collections
import functools
import os
import re
import sys

import numpy as np
import onnx
from onnx import shape_inference


def _const_values(m):
    return {t.name: t for t in m.graph.initializer}


@functools.lru_cache(maxsize=None)
def _load(path):
    m = onnx.load(path)
    # Promote Constant nodes holding weights to initializers so their shapes are known.
    for n in list(m.graph.node):
        if n.op_type == "Constant" and n.attribute and n.attribute[0].name == "value":
            t = onnx.TensorProto()
            t.CopyFrom(n.attribute[0].t)
            t.name = n.output[0]
            m.graph.initializer.append(t)
            m.graph.node.remove(n)
    return m


@functools.lru_cache(maxsize=None)
def gflops(path, shape):
    m = onnx.ModelProto()
    m.CopyFrom(_load(path))
    dims = m.graph.input[0].type.tensor_type.shape.dim
    for d, v in zip(dims, shape):
        d.Clear()
        d.dim_value = v
    del m.graph.value_info[:]
    m = shape_inference.infer_shapes(m, data_prop=True)
    shapes = {}
    for vi in list(m.graph.value_info) + list(m.graph.input) + list(m.graph.output):
        shapes[vi.name] = [d.dim_value for d in vi.type.tensor_type.shape.dim]
    for t in m.graph.initializer:
        shapes[t.name] = list(t.dims)
    macs = 0
    for n in m.graph.node:
        if n.op_type in ("Conv", "ConvTranspose"):
            w = shapes.get(n.input[1])
            out = shapes.get(n.output[0])
            if not w or not out or 0 in out:
                raise RuntimeError(f"unknown shape at {n.name}")
            per_out = int(np.prod(w[1:]))
            if n.op_type == "ConvTranspose":
                inp = shapes[n.input[0]]
                macs += int(np.prod(inp)) * w[1] * w[2] * w[3]
            else:
                macs += int(np.prod(out)) * per_out
        elif n.op_type in ("MatMul", "Gemm"):
            a = shapes.get(n.input[0])
            out = shapes.get(n.output[0])
            if not a or not out or 0 in out:
                raise RuntimeError(f"unknown shape at {n.name}")
            k = a[-1] if not (n.op_type == "Gemm" and any(x.name == "transA" and x.i for x in n.attribute)) else a[0]
            macs += int(np.prod(out)) * k
    return 2 * macs / 1e9


FILE_RE = re.compile(r"(.+)_(\d+)_(\d+)x(\d+)x(\d+)x(\d+)\.f32$")


def dump_runs(dump):
    """(model stem, shape) for every non-warm-up run in a dump dir or shapes.txt."""
    if os.path.isfile(dump):
        for stem, *dims in re.findall(r"(ui_yolov8n|ppocr_det|ppocr_rec) (\d+)x(\d+)x(\d+)x(\d+)", open(dump).read()):
            yield stem, tuple(int(x) for x in dims)
        return
    for f in sorted(os.listdir(dump)):
        mt = FILE_RE.match(f)
        if not mt:
            continue
        a = np.fromfile(os.path.join(dump, f), dtype=np.float32)
        if not a.any():
            continue
        yield mt.group(1), tuple(int(mt.group(i)) for i in range(3, 7))


def main():
    if sys.argv[1] == "--dump":
        dump = sys.argv[2]
        frames = int(sys.argv[4]) if len(sys.argv) > 4 else 1
        mdir = os.environ.get("SIGHT_MODELS_DIR", "models")
        tot = collections.Counter()
        runs = collections.Counter()
        for stem, shape in dump_runs(dump):
            tot[stem] += gflops(os.path.join(mdir, stem + ".onnx"), shape)
            runs[stem] += 1
        for stem in sorted(tot):
            print(f"{stem:14s} runs/frame {runs[stem] / frames:6.1f}  GFLOPs/frame {tot[stem] / frames:7.2f}")
        print(f"{'total':14s} {'':17s} GFLOPs/frame {sum(tot.values()) / frames:7.2f}")
    else:
        print(f"{gflops(sys.argv[1], tuple(int(x) for x in sys.argv[2:6])):.3f} GFLOPs")


if __name__ == "__main__":
    main()
