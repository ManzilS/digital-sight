"""Teacher-labeled real line crops dumped by the Rust pipeline (`SIGHT_REC_DUMP=DIR` while
running bench.exe with the current PP-OCR recognizer).

Crops are split by source image (a hash of the image name) so the eval lines come from
images whose lines were never trained on: split "train" / "eval" / "all".
"""
import hashlib
import os

import numpy as np


def image_split(tag):
    return "eval" if int(hashlib.md5(tag.encode()).hexdigest(), 16) % 2 == 0 else "train"


def read_ppm(path):
    with open(path, "rb") as f:
        data = f.read()
    parts = data.split(b"\n", 3)
    w, h = map(int, parts[1].split())
    return np.frombuffer(parts[3], np.uint8)[: w * h * 3].reshape(h, w, 3)


def load_teacher(d, split="all", min_conf=0.0):
    """Returns [(RGB uint8 48xW, text, tag)], deduplicated by (pixels, text)."""
    out, seen = [], set()
    with open(os.path.join(d, "labels.tsv"), encoding="utf-8") as f:
        for line in f:
            p = line.rstrip("\n").split("\t")
            if len(p) < 4:
                continue
            name, tag, text, conf = p[0], p[1], p[2], float(p[3])
            if not text or conf < min_conf:
                continue
            if split != "all" and image_split(tag) != split:
                continue
            img = read_ppm(os.path.join(d, name))
            key = (hashlib.md5(img.tobytes()).hexdigest(), text)
            if key in seen:
                continue
            seen.add(key)
            out.append((img, text, tag))
    return out
