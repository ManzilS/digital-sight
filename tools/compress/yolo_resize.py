"""Re-target the fixed-size YOLOv8 UI detector ONNX graph to another square input size.

YOLOv8 is fully convolutional; only the input shape, the two Reshape targets that hard-code
the anchor count (8400 at 640) and the anchor-point / stride constants of the decode head
depend on the input size. This rewrites those, keeping every weight, so no .pt is needed.

Usage: python tools/compress/yolo_resize.py models/ui_yolov8n.onnx out.onnx 416
Then run the engine with SIGHT_YOLO_SIZE=416 and SIGHT_MODELS_DIR pointing at a folder that
holds out.onnx as ui_yolov8n.onnx.
"""
import sys

import numpy as np
import onnx
from onnx import numpy_helper

STRIDES = (8, 16, 32)


def anchors(size):
    pts, strides = [], []
    for s in STRIDES:
        n = size // s
        ys, xs = np.meshgrid(np.arange(n) + 0.5, np.arange(n) + 0.5, indexing="ij")
        pts.append(np.stack([xs.ravel(), ys.ravel()]))
        strides.append(np.full(n * n, s))
    return np.concatenate(pts, 1)[None], np.concatenate(strides)[None]


def resize(src, dst, size):
    assert size % 32 == 0
    m = onnx.load(src)
    old_n = sum((640 // s) ** 2 for s in STRIDES)
    pts, strides = anchors(size)
    new_n = pts.shape[-1]
    inp = m.graph.input[0].type.tensor_type.shape.dim
    inp[2].dim_value = size
    inp[3].dim_value = size
    m.graph.output[0].type.tensor_type.shape.dim[2].dim_value = new_n
    del m.graph.value_info[:]
    for t in m.graph.initializer:
        a = numpy_helper.to_array(t)
        if t.name == "unsqueeze" or (a.ndim == 3 and a.shape[:2] == (1, 2) and a.shape[2] == old_n):
            t.CopyFrom(numpy_helper.from_array(pts.astype(a.dtype), t.name))
        elif "strides" in t.name and a.shape == (1, old_n):
            t.CopyFrom(numpy_helper.from_array(strides.astype(a.dtype), t.name))
        elif a.dtype == np.int64 and a.ndim == 1 and old_n in a.tolist():
            t.CopyFrom(numpy_helper.from_array(np.where(a == old_n, new_n, a), t.name))
        elif a.dtype == np.int64 and a.ndim == 1 and a.size == 4 and a[3] == 400 and a[0] == 1:
            # C2PSA attention (YOLO11): [1, heads, ch, H*W] at stride 32
            t.CopyFrom(numpy_helper.from_array(np.array([*a[:3], (size // 32) ** 2]), t.name))
        elif a.dtype == np.int64 and a.ndim == 1 and a.size == 4 and a[2] == a[3] == 20:
            # C2PSA attention output back to [1, C, H, W] at stride 32
            t.CopyFrom(numpy_helper.from_array(np.array([a[0], a[1], size // 32, size // 32]), t.name))
    onnx.checker.check_model(m)
    onnx.save(m, dst)
    print(f"{dst}: {size}x{size}, {new_n} anchors")


if __name__ == "__main__":
    resize(sys.argv[1], sys.argv[2], int(sys.argv[3]))
