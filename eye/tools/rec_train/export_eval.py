"""Export a trained TinyRec to ONNX (softmax output, dynamic batch and width, BN folded by the
exporter) and measure line accuracy against the teacher on held-out real crops.

  python export_eval.py --ckpt RUN/last.pt --onnx OUT.onnx --teacher DUMP_DIR ... [--split eval]

Real crops are evaluated exactly as ocr.rs feeds them now: alone, right-edge padded to the
width bucket, decoded over all steps. Also prints the SIGHT_REC_COST coefficients.
"""
import argparse
import collections

import numpy as np
import onnxruntime as ort
import torch

import synth
from model import TinyRec, macs_per_column
from teacher import load_teacher

BUCKETS = [160, 320, 640, 960, 1280]


def decode(probs):
    best = probs.argmax(-1)
    conf = probs.max(-1)
    prev, s, cs = 0, [], []
    for k, c in zip(best, conf):
        if k != 0 and k != prev:
            s.append(" " if k > len(synth.CHARSET) else synth.CHARSET[k - 1])
            cs.append(c)
        prev = k
    return "".join(s).strip(), float(np.mean(cs)) if cs else 0.0


def run(sess, img):
    w = img.shape[1]
    bw = next((b for b in BUCKETS if w <= b), BUCKETS[-1])
    row = np.empty((48, bw, 3), np.uint8)
    row[:, :w] = img[:, :bw]
    row[:, w:] = img[:, -1:]
    x = row[:, :, ::-1].transpose(2, 0, 1)[None].astype(np.float32) / 127.5 - 1.0
    name = sess.get_inputs()[0].name
    return decode(sess.run(None, {name: x})[0][0])


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--ckpt")
    ap.add_argument("--onnx", required=True)
    ap.add_argument("--teacher", nargs="*", default=[])
    ap.add_argument("--split", default="eval")
    ap.add_argument("--min-conf", type=float, default=0.0)
    args = ap.parse_args()
    if args.ckpt:
        m = TinyRec(softmax_out=True)
        m.load_state_dict(torch.load(args.ckpt, map_location="cpu"))
        m.eval()
        torch.onnx.export(m, torch.zeros(1, 3, 48, 320), args.onnx, input_names=["x"],
                          output_names=["softmax"], opset_version=13, dynamo=False,
                          dynamic_axes={"x": {0: "n", 3: "w"}, "softmax": {0: "n", 1: "t"}})
        per_col = 2 * macs_per_column(m)
        print(f"params {sum(p.numel() for p in m.parameters())}  FLOPs/column {per_col:.0f} "
              f"({per_col / 1e6:.4f} MFLOPs)  SIGHT_REC_COST=0,{per_col:.0f},0")
    sess = ort.InferenceSession(args.onnx, providers=["CPUExecutionProvider"])
    for d in args.teacher:
        data = load_teacher(d, args.split, args.min_conf)
        ok = cer_num = cer_den = 0
        per_img = collections.defaultdict(lambda: [0, 0])
        bad = []
        for img, text, tag in data:
            pred, _ = run(sess, img)
            hit = pred == text
            ok += hit
            per_img[tag][0] += hit
            per_img[tag][1] += 1
            # Character edit distance for CER.
            a, b = pred, text
            dp = list(range(len(b) + 1))
            for i in range(1, len(a) + 1):
                prev, dp[0] = dp[0], i
                for j in range(1, len(b) + 1):
                    cur = dp[j]
                    dp[j] = min(dp[j] + 1, dp[j - 1] + 1, prev + (a[i - 1] != b[j - 1]))
                    prev = cur
            cer_num += dp[len(b)]
            cer_den += max(1, len(b))
            if not hit:
                bad.append((text, pred))
        n = max(1, len(data))
        print(f"{d} [{args.split}]: {len(data)} lines, line acc vs teacher {ok / n:.3f}, CER {cer_num / max(1, cer_den):.3f}")
        for tag, (h, t) in sorted(per_img.items()):
            print(f"   {tag:<32} {h}/{t}")
        for t, p in bad[:25]:
            print(f"   teacher={t!r:<40} ours={p!r}")


if __name__ == "__main__":
    main()
