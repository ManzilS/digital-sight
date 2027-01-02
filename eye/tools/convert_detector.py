"""Make the UI detector model run on DirectML, and optionally convert it to fp16.

The OmniParser export (models/ui_yolov8n.original.onnx, opset 18) has Reshape nodes with
allowzero=1, which DirectML rejects ("The parameter is incorrect"), so the detector
fell back to CPU (about 200 ms per run on a Ryzen 9 3900X, against 15 ms on an
RTX 3060 once fixed). Every Reshape target shape here is a constant without zeros,
where allowzero has no effect, so setting it to 0 doesn't change the output.

fp16 halves the file (80 -> 40 MB) and GPU memory. On the benchmark it gave the
same answer for every case.

Usage (needs `pip install onnx onnxconverter-common`):
    python tools/convert_detector.py models/ui_yolov8n.original.onnx models/ui_yolov8n.onnx [--fp32]
The first file is the export as it came; the eye loads the second.
"""
import argparse

import onnx
from onnx import numpy_helper


def constant_values(model):
    values = {t.name: numpy_helper.to_array(t) for t in model.graph.initializer}
    for node in model.graph.node:
        if node.op_type == "Constant":
            for attr in node.attribute:
                if attr.name == "value":
                    values[node.output[0]] = numpy_helper.to_array(attr.t)
    return values


def clear_reshape_allowzero(model):
    values = constant_values(model)
    patched = 0
    for node in model.graph.node:
        if node.op_type != "Reshape":
            continue
        for attr in node.attribute:
            if attr.name == "allowzero" and attr.i == 1:
                shape = values.get(node.input[1])
                if shape is None or 0 in shape.tolist():
                    raise SystemExit(
                        f"{node.name}: target shape is not a zero-free constant; "
                        "allowzero can't be cleared safely"
                    )
                attr.i = 0
                patched += 1
    return patched


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("src")
    ap.add_argument("dst")
    ap.add_argument("--fp32", action="store_true", help="skip the fp16 conversion")
    args = ap.parse_args()

    model = onnx.load(args.src)
    print(f"Reshape allowzero cleared on {clear_reshape_allowzero(model)} nodes")
    if not args.fp32:
        from onnxconverter_common import float16

        # Stale value_info types make the converter insert mismatched casts.
        del model.graph.value_info[:]
        model = float16.convert_float_to_float16(model, keep_io_types=True)
        print("converted weights to fp16 (inputs and outputs stay fp32)")
    onnx.checker.check_model(model)
    onnx.save(model, args.dst)
    print(f"wrote {args.dst}")


if __name__ == "__main__":
    main()
