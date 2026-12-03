"""Copy a YOLO dataset with every image downscaled so its long side is <= --size.

Labels are normalised so they carry over unchanged. Uses bilinear resampling without
antialiasing, like detector.rs's letterbox, so the student sees deployment-like pixels;
it also makes data loading cheap (screenshots are up to 2560x1600 / 1170x2532).

    python shrink.py --src DATASET --dst DATASET_576 --size 576
"""

import argparse
import shutil
from multiprocessing import Pool
from pathlib import Path

import cv2


def work(job):
    src, dst, size = job
    img = cv2.imread(str(src))
    h, w = img.shape[:2]
    f = size / max(h, w)
    if f < 1:
        img = cv2.resize(img, (max(1, round(w * f)), max(1, round(h * f))), interpolation=cv2.INTER_LINEAR)
    cv2.imwrite(str(dst), img)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", required=True)
    ap.add_argument("--dst", required=True)
    ap.add_argument("--size", type=int, default=576)
    a = ap.parse_args()
    s, d = Path(a.src), Path(a.dst)
    jobs = []
    for sp in ("train", "val"):
        (d / "images" / sp).mkdir(parents=True, exist_ok=True)
        shutil.copytree(s / "labels" / sp, d / "labels" / sp, dirs_exist_ok=True,
                        ignore=shutil.ignore_patterns("*.cache"))
        for p in (s / "images" / sp).glob("*.png"):
            jobs.append((p, d / "images" / sp / p.name, a.size))
    with Pool(12) as pool:
        pool.map(work, jobs, chunksize=32)
    (d / "data.yaml").write_text(f"path: {d.as_posix()}\ntrain: images/train\nval: images/val\nnames:\n  0: interactable element\n")
    print("done", len(jobs))


if __name__ == "__main__":
    main()
