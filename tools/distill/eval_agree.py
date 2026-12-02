"""Box-level agreement of a student ONNX with the teacher's labels on the held-out val split.

The student runs exactly like the engine with SIGHT_YOLO_TILES=off (one letterboxed pass per
frame at --imgsz, conf 0.22, NMS 0.45, boxes < 10 px dropped). Labels are the teacher's
full tiled pipeline output (pseudo_label.py). Reports precision / recall at IoU >= 0.5.

    python eval_agree.py --model student.onnx --imgsz 640 --data DATASET [--sahi]
"""

import argparse
from pathlib import Path

import cv2

from teacher import Detector, iou, pipeline


def match(pred, gt, thr=0.5):
    pairs = sorted(((iou(p, g), i, j) for i, p in enumerate(pred) for j, g in enumerate(gt)), reverse=True)
    up, ug, tp = set(), set(), 0
    for v, i, j in pairs:
        if v < thr:
            break
        if i in up or j in ug:
            continue
        up.add(i), ug.add(j)
        tp += 1
    return tp


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--model", required=True)
    ap.add_argument("--imgsz", type=int, default=640)
    ap.add_argument("--data", required=True)
    ap.add_argument("--sahi", action="store_true", help="also tile like the teacher")
    a = ap.parse_args()
    det = Detector(a.model, a.imgsz)
    d = Path(a.data)
    TP = NP = NG = 0
    for ip in sorted((d / "images" / "val").glob("*.png")):
        img = cv2.cvtColor(cv2.imread(str(ip)), cv2.COLOR_BGR2RGB)
        h, w = img.shape[:2]
        gt = []
        for line in (d / "labels" / "val" / (ip.stem + ".txt")).read_text().split("\n"):
            if line.strip():
                _, cx, cy, bw, bh = map(float, line.split())
                gt.append([(cx - bw / 2) * w, (cy - bh / 2) * h, bw * w, bh * h])
        pred = pipeline(det, img, sahi=a.sahi)
        TP += match(pred, gt)
        NP += len(pred)
        NG += len(gt)
    print(f"images={len(list((d / 'images' / 'val').glob('*.png')))} teacher_boxes={NG} student_boxes={NP} "
          f"P={TP / max(NP, 1):.3f} R={TP / max(NG, 1):.3f} @IoU0.5")


if __name__ == "__main__":
    main()
