"""Batch generation for train.py, in worker processes that never import torch (on Windows each
torch-importing worker commits ~1.6 GB, which exhausted the page file on a shared machine).

Each line is fed the way ocr.rs feeds it: alone at x=0, height 48, right-edge padded to its
width bucket; the CTC window is all of that bucket's W/8 steps.
"""
import random
import time

import numpy as np

import synth
from teacher import load_teacher

STRIDE = 8
BUCKETS = [160, 320, 640, 960, 1280]
_STATE = {}


def init_worker(teacher_dirs, split, min_conf, teacher_frac, seed):
    teacher = []
    for d in teacher_dirs:
        teacher += [(img, text) for img, text, _ in load_teacher(d, split, min_conf)]
    import os
    _STATE.update(teacher=teacher, frac=teacher_frac,
                  rng=random.Random(seed * 100003 + os.getpid() + int(time.time())))


def encode(text):
    return [synth.CHARSET.index(c) + 1 for c in text if c in synth.CHARSET_SET]


def sample():
    rng, teacher = _STATE["rng"], _STATE["teacher"]
    while True:
        if teacher and rng.random() < _STATE["frac"]:
            return rng.choice(teacher)
        img, text = synth.make_sample(rng)
        if img.shape[1] > 640 and rng.random() < 0.7:
            continue  # keep most batches narrow (cheaper); long lines still seen
        return img, text


def collate(batch):
    """-> (uint8 N x 3 x 48 x W BGR planes, label index lists, CTC windows)."""
    rows, labels, spans = [], [], []
    for img, text in batch:
        w = img.shape[1]
        bw = next((b for b in BUCKETS if w <= b), BUCKETS[-1])
        # Past ~64 px of edge padding the input is constant for the receptive field, so the
        # rest of the bucket only repeats those steps; cut it to save compute.
        bw = min(bw, -(-(w + 64) // 32) * 32)
        rows.append((img[:, :bw], bw))
        spans.append((0, bw // STRIDE))
        labels.append(encode(text))
    # Few distinct input shapes: first calls per shape are very slow (cuDNN/oneDNN plans).
    W = max(bw for _, bw in rows)
    W = next(b for b in (160, 320, 640, 1280) if W <= b)
    out = np.empty((len(rows), 48, W, 3), np.uint8)
    for i, (r, _) in enumerate(rows):
        out[i, :, :r.shape[1]] = r
        out[i, :, r.shape[1]:] = r[:, -1:]
    return np.ascontiguousarray(out.transpose(0, 3, 1, 2)[:, ::-1]), labels, spans


def make_batch(n):
    return collate([sample() for _ in range(n)])
