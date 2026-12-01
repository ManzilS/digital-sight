"""Pseudo-label screenshots with the teacher detector and write a YOLO dataset.

Targets are the teacher's FINAL per-frame output as the engine computes it in
detector.rs::detect_roi(): one global 640 letterboxed pass plus, for frames > 960 px,
overlapping 800x640 SAHI tiles, merged with merge_sahi_detections(), at the engine's
thresholds (conf 0.22, IoU 0.45, boxes < 10 px dropped). The student is trained to
reproduce that whole multi-pass result in ONE pass.

Each raw screenshot yields the full frame plus two random crops / rescales (each crop is
labelled by running the full teacher pipeline on the crop itself). Split is by source page
(tag before the first '_p'), ~8 % val; val keeps full frames only.

    python pseudo_label.py --teacher models/ui_yolov8n.onnx --raw DIR [DIR...] --out DATASET
"""

import argparse
import hashlib
import random
from pathlib import Path

import cv2
import numpy as np

from teacher import Detector, pipeline


def samples(img, rng, n_crops):
    h, w = img.shape[:2]
    yield "full", img
    for _ in range(n_crops):
        cw = int(w * rng.uniform(0.35, 0.9))
        ch = int(h * rng.uniform(0.35, 0.9))
        x, y = rng.randint(0, w - cw), rng.randint(0, h - ch)
        crop = img[y:y + ch, x:x + cw]
        if rng.random() < 0.3:  # other screen densities
            f = rng.uniform(0.6, 1.5)
            crop = cv2.resize(crop, (max(32, int(cw * f)), max(32, int(ch * f))),
                              interpolation=cv2.INTER_AREA if f < 1 else cv2.INTER_LINEAR)
        yield "crop", crop


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--teacher", required=True)
    ap.add_argument("--raw", nargs="+", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--val-frac", type=float, default=0.08)
    ap.add_argument("--crops", type=int, default=2)
    ap.add_argument("--shard", type=int, default=0)
    ap.add_argument("--nshards", type=int, default=1)
    a = ap.parse_args()
    det = Detector(a.teacher, 640)
    out = Path(a.out)
    for sp in ("train", "val"):
        (out / "images" / sp).mkdir(parents=True, exist_ok=True)
        (out / "labels" / sp).mkdir(parents=True, exist_ok=True)
    files = sorted(p for d in a.raw for p in Path(d).glob("*") if p.suffix.lower() in (".png", ".jpg", ".jpeg"))
    files = files[a.shard :: a.nshards]
    rng = random.Random(a.shard)
    nbox = nimg = 0
    for fi, p in enumerate(files):
        group = p.stem.split("_p")[0]
        hv = int(hashlib.md5(group.encode()).hexdigest()[:8], 16) / 0xFFFFFFFF
        split = "val" if hv < a.val_frac else "train"
        if (out / "labels" / split / f"{p.stem}_0f.txt").exists():
            continue  # already labelled (incremental runs)
        img =cv2.imread(str(p), cv2.IMREAD_COLOR)
        if img is None or img.shape[0] < 64 or img.shape[1] < 64 or img.std() < 3:
            continue  # unreadable or blank page
        img = cv2.cvtColor(img, cv2.COLOR_BGR2RGB)
        for si, (kind, s) in enumerate(samples(img, rng, 0 if split == "val" else a.crops)):
            s = np.ascontiguousarray(s)
            h, w = s.shape[:2]
            if h < 64 or w < 64:
                continue
            dets = pipeline(det, s)
            name = f"{p.stem}_{si}{kind[0]}"
            cv2.imwrite(str(out / "images" / split / f"{name}.png"), cv2.cvtColor(s, cv2.COLOR_RGB2BGR))
            lines = [f"0 {(x + bw / 2) / w:.6f} {(y + bh / 2) / h:.6f} {bw / w:.6f} {bh / h:.6f}" for x, y, bw, bh, _ in dets]
            (out / "labels" / split / f"{name}.txt").write_text("\n".join(lines))
            nbox += len(lines)
            nimg += 1
        if fi % 100 == 0:
            print(f"{fi}/{len(files)} samples={nimg} boxes={nbox}", flush=True)
    (out / "data.yaml").write_text(f"path: {out.as_posix()}\ntrain: images/train\nval: images/val\nnames:\n  0: interactable element\n")
    print("done", nimg, nbox)


if __name__ == "__main__":
    main()
