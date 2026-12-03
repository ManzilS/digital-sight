"""Compute the compute and memory cost of the pipeline's ONNX models.

For each model and input shape this prints:
  * MACs / FLOPs (FLOPs = 2 * MACs) of the multiply-accumulate ops (Conv, ConvTranspose,
    MatMul, Gemm, LSTM/GRU), plus a rough count of the other ops (1 FLOP per output element
    of every remaining node: activations, adds, resizes, softmax, ...),
  * parameter count and its size at fp32 and int8,
  * activation memory: the largest single tensor and the peak live set when nodes run in
    graph order (a tensor lives from the node that makes it to its last consumer), at
    fp32 and int8 (1 byte per element, what ESP-DL uses).

Shapes come from running the model once on zeros with ONNX Runtime, every intermediate
tensor exposed as an output, so dynamic-shape graphs (PP-OCR rec) are measured exactly.

It then fits per-pixel scaling laws so the Rust pipeline can price any input:
  * ui_yolov8n  (fixed 1x3x640x640):  one constant,
  * ppocr_det   (1x3xHxW, H and W multiples of 32):  FLOPs ~= a * H * W + b,
  * ppocr_rec   (Nx3x48xW per text line):  FLOPs/line ~= c0 + c1 * W + c2 * W^2.
The fitted constants are hardcoded in crates/sight-tier1/src/cost.rs.

Usage (needs `onnx`, `onnxruntime`, `numpy`):
  python -I tools/model_cost.py [--models DIR] [--model FILE --shape 1x3x640x640 ...] [--json OUT]
"""

from __future__ import annotations

import argparse
import json
import os
import sys
from pathlib import Path

import numpy as np
import onnx
import onnxruntime as ort
from onnx import numpy_helper

MAC_OPS = {"Conv", "ConvTranspose", "MatMul", "Gemm", "LSTM", "GRU", "RNN", "Einsum"}
# Ops that move or reinterpret data without arithmetic; they cost no FLOPs.
FREE_OPS = {
    "Reshape", "Flatten", "Squeeze", "Unsqueeze", "Transpose", "Shape", "Gather", "Slice",
    "Concat", "Split", "Constant", "ConstantOfShape", "Identity", "Cast", "Expand", "Range",
    "Tile", "Pad", "Dropout",
}


def run_shapes(model: onnx.ModelProto, input_shape: list[int]) -> tuple[dict, dict]:
    """Return ({tensor name: shape}, {tensor name: itemsize}) for every tensor in the graph."""
    m = onnx.ModelProto()
    m.CopyFrom(model)
    g = m.graph
    init_names = {i.name for i in g.initializer}
    inp = [i for i in g.input if i.name not in init_names][0]
    try:
        m = onnx.shape_inference.infer_shapes(m)
        g = m.graph
    except Exception:  # noqa: BLE001 - inference is only used for element types
        pass
    elem = {vi.name: vi.type.tensor_type.elem_type for vi in list(g.value_info) + list(g.output)}
    existing = {o.name for o in g.output}
    for node in g.node:
        for out in node.output:
            if out and out not in existing:
                vi = onnx.helper.make_tensor_value_info(out, elem.get(out, 0) or onnx.TensorProto.FLOAT, None)
                g.output.append(vi)
                existing.add(out)
    so = ort.SessionOptions()
    so.graph_optimization_level = ort.GraphOptimizationLevel.ORT_DISABLE_ALL
    so.log_severity_level = 3
    sess = ort.InferenceSession(m.SerializeToString(), so, providers=["CPUExecutionProvider"])
    in_type = sess.get_inputs()[0].type
    dtype = np.float16 if "float16" in in_type else np.float32
    names = [o.name for o in sess.get_outputs()]
    outs = sess.run(names, {inp.name: np.zeros(input_shape, dtype=dtype)})
    shapes = {inp.name: list(input_shape)}
    sizes = {inp.name: np.dtype(dtype).itemsize}
    for n, v in zip(names, outs):
        v = np.asarray(v)
        shapes[n] = list(v.shape)
        sizes[n] = v.dtype.itemsize
    for init in model.graph.initializer:
        shapes[init.name] = list(init.dims)
    return shapes, sizes


def attr(node, name, default=None):
    for a in node.attribute:
        if a.name == name:
            return onnx.helper.get_attribute_value(a)
    return default


def node_macs(node, shapes) -> int:
    op = node.op_type
    s = lambda name: shapes.get(name)  # noqa: E731
    if op == "Conv":
        w = s(node.input[1])
        y = s(node.output[0])
        group = attr(node, "group", 1)
        # w: [Cout, Cin/group, kh, kw]; y: [N, Cout, Ho, Wo]
        return int(np.prod(y)) * int(w[1]) * int(np.prod(w[2:])) if w and y else 0
    if op == "ConvTranspose":
        w = s(node.input[1])
        x = s(node.input[0])
        group = attr(node, "group", 1)
        # w: [Cin, Cout/group, kh, kw]
        return int(np.prod(x)) * int(w[1]) * int(np.prod(w[2:])) if w and x else 0
    if op == "MatMul":
        a = s(node.input[0])
        y = s(node.output[0])
        return int(np.prod(y)) * int(a[-1]) if a and y else 0
    if op == "Gemm":
        a = s(node.input[0])
        y = s(node.output[0])
        k = a[0] if attr(node, "transA", 0) else a[-1]
        return int(np.prod(y)) * int(k)
    if op in ("LSTM", "GRU", "RNN"):
        x = s(node.input[0])  # [seq, batch, input]
        hidden = attr(node, "hidden_size")
        dirs = 2 if attr(node, "direction", b"forward") in (b"bidirectional", "bidirectional") else 1
        gates = {"LSTM": 4, "GRU": 3, "RNN": 1}[op]
        return x[0] * x[1] * dirs * gates * hidden * (x[2] + hidden)
    return 0


def analyze(path: Path, input_shape: list[int]) -> dict:
    model = onnx.load(str(path))
    shapes, sizes = run_shapes(model, input_shape)
    g = model.graph
    init_names = {i.name for i in g.initializer}

    macs = 0
    other = 0
    by_op: dict[str, int] = {}
    for node in g.node:
        m = node_macs(node, shapes)
        if m:
            macs += m
            by_op[node.op_type] = by_op.get(node.op_type, 0) + m
        elif node.op_type not in FREE_OPS:
            for out in node.output:
                if out in shapes:
                    other += int(np.prod(shapes[out]))

    params = 0
    param_bytes = 0
    for init in g.initializer:
        n = int(np.prod(init.dims)) if init.dims else 1
        if init.data_type in (onnx.TensorProto.FLOAT, onnx.TensorProto.FLOAT16, onnx.TensorProto.DOUBLE):
            params += n
            param_bytes += n * numpy_helper.to_array(init).dtype.itemsize
    for node in g.node:  # weights stored as Constant nodes
        if node.op_type == "Constant":
            t = attr(node, "value")
            if t is not None and t.data_type in (onnx.TensorProto.FLOAT, onnx.TensorProto.FLOAT16):
                params += int(np.prod(t.dims)) if t.dims else 1

    # Activation liveness in graph order (element counts; bytes = elements * width).
    last_use: dict[str, int] = {}
    for i, node in enumerate(g.node):
        for name in node.input:
            if name and name not in init_names:
                last_use[name] = i
    graph_outs = {o.name for o in g.output}
    inp_name = [i.name for i in g.input if i.name not in init_names][0]
    live = {inp_name: int(np.prod(shapes[inp_name]))}
    peak = sum(live.values())
    largest = max(live.values())
    for i, node in enumerate(g.node):
        if node.op_type in ("Constant",):
            continue
        for out in node.output:
            if out in shapes:
                n = int(np.prod(shapes[out]))
                live[out] = n
                largest = max(largest, n)
        peak = max(peak, sum(live.values()))
        for name in list(live):
            if last_use.get(name, -1) <= i and name not in graph_outs:
                del live[name]

    return {
        "model": path.name,
        "input_shape": input_shape,
        "macs": macs,
        "flops": 2 * macs,
        "other_flops": other,
        "macs_by_op": by_op,
        "params": params,
        "param_bytes_stored": param_bytes,
        "param_mb_fp32": params * 4 / 1e6,
        "param_mb_int8": params / 1e6,
        "largest_activation_elems": largest,
        "peak_live_activation_elems": peak,
    }


def fit(xs: list[list[float]], ys: list[float]) -> tuple[list[float], float]:
    """Least squares; returns (coefficients, max relative residual)."""
    a = np.array(xs, dtype=np.float64)
    y = np.array(ys, dtype=np.float64)
    coef, *_ = np.linalg.lstsq(a, y, rcond=None)
    rel = np.abs(a @ coef - y) / y
    return coef.tolist(), float(rel.max())


def fmt(r: dict) -> str:
    return (
        f"{r['model']:<18} {'x'.join(map(str, r['input_shape'])):<14} "
        f"GFLOPs={r['flops'] / 1e9:8.3f} (MAC ops; +{r['other_flops'] / 1e9:.3f} other) "
        f"params={r['params'] / 1e6:6.2f}M fp32={r['param_mb_fp32']:6.2f}MB int8={r['param_mb_int8']:5.2f}MB "
        f"largest_act={r['largest_activation_elems'] / 1e6:6.2f}M elems "
        f"peak_live={r['peak_live_activation_elems'] / 1e6:6.2f}M elems"
    )


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--models", default=os.environ.get("SIGHT_MODELS_DIR", "models"))
    ap.add_argument("--model", help="analyze one model file instead of the default set")
    ap.add_argument("--shape", action="append", help="input shape like 1x3x640x640 (repeatable)")
    ap.add_argument("--json", help="write all results as JSON")
    args = ap.parse_args()

    results = []
    if args.model:
        for sh in args.shape or ["1x3x640x640"]:
            r = analyze(Path(args.model), [int(v) for v in sh.split("x")])
            print(fmt(r))
            results.append(r)
    else:
        d = Path(args.models)
        # Detector: the exported graph is fixed at 640x640.
        det = [analyze(d / "ui_yolov8n.onnx", [1, 3, 640, 640])]
        # OCR det: dynamic HxW (multiples of 32).
        od = [analyze(d / "ppocr_det.onnx", [1, 3, h, w]) for h, w in
              ((320, 320), (640, 640), (544, 960), (960, 1280), (736, 1312))]
        # OCR rec: 48 x W per text line.
        rec_w = (80, 160, 320, 640, 960, 1280)
        rc = [analyze(d / "ppocr_rec.onnx", [1, 3, 48, w]) for w in rec_w]
        rc_b = analyze(d / "ppocr_rec.onnx", [4, 3, 48, 320])
        for r in det + od + rc + [rc_b]:
            print(fmt(r))
            results.append(r)

        print("\n== Scaling laws (FLOPs = 2 x MACs of Conv/ConvTranspose/MatMul/Gemm/RNN) ==")
        print(f"ui_yolov8n : FLOPs(640x640) = {det[-1]['flops']:.0f}  "
              f"(a fully convolutional net: a square S input costs ~ this * (S/640)^2)")
        (a, b), err = fit([[r["input_shape"][2] * r["input_shape"][3], 1.0] for r in od], [r["flops"] for r in od])
        print(f"ppocr_det  : FLOPs(HxW) = {a:.4f} * H*W + {b:.0f}   (max rel err {err:.2%})")
        (c0, c1, c2), err = fit([[1.0, w, w * w] for w in rec_w], [r["flops"] for r in rc])
        print(f"ppocr_rec  : FLOPs(48xW) per line = {c0:.0f} + {c1:.2f} * W + {c2:.4f} * W^2   (max rel err {err:.2%})")
        print(f"             batch check 4x48x320: measured {rc_b['flops']:.0f}, 4x single {4 * rc[2]['flops']:.0f}")
        # Activation peaks scale ~linearly with pixels too.
        (pa, pb), _ = fit([[r["input_shape"][2] * r["input_shape"][3], 1.0] for r in od],
                          [r["peak_live_activation_elems"] for r in od])
        print(f"ppocr_det  : peak live activation elems ~= {pa:.3f} * H*W + {pb:.0f}")
        results.append({"fits": {
            "det_flops_640": det[-1]["flops"],
            "ocr_det_flops_per_px": a, "ocr_det_flops_const": b,
            "ocr_rec_flops_c0": c0, "ocr_rec_flops_c1": c1, "ocr_rec_flops_c2": c2,
            "ocr_det_peak_act_per_px": pa, "ocr_det_peak_act_const": pb,
        }})

    if args.json:
        Path(args.json).write_text(json.dumps(results, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
