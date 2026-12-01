"""Train TinyRec with CTC on synthetic screen text (+ optional teacher-labeled real crops).

  python train.py --out RUN_DIR --minutes 40 [--teacher DUMP_DIR ... --teacher-split train]

Each sample is fed the way ocr.rs feeds a line: alone, height 48, right-edge padded to its
width bucket (160/320/640/960/1280), CTC over all of the bucket's W/8 steps.
"""
import argparse
import math
import os
import random
import time

import numpy as np
import torch
import torch.nn.functional as F
from torch.utils.data import DataLoader, IterableDataset

import synth
from model import TinyRec
from teacher import load_teacher

STRIDE = 8


def encode(text):
    return [synth.CHARSET.index(c) + 1 for c in text if c in synth.CHARSET_SET]


class Stream(IterableDataset):
    def __init__(self, teacher, teacher_frac, seed):
        self.teacher, self.teacher_frac, self.seed = teacher, teacher_frac, seed

    def __iter__(self):
        wi = torch.utils.data.get_worker_info()
        rng = random.Random(self.seed * 1000 + (wi.id if wi else 0) + int(time.time()))
        while True:
            if self.teacher and rng.random() < self.teacher_frac:
                img, text = rng.choice(self.teacher)
            else:
                img, text = synth.make_sample(rng)
                if img.shape[1] > 640 and rng.random() < 0.7:
                    continue  # keep most batches narrow (cheaper); long lines still seen
            yield img, text


BUCKETS = [160, 320, 640, 960, 1280]


def collate(batch):
    """Each line alone at x=0, right-edge padded to its ocr.rs width bucket; the CTC window is
    all of that bucket's steps (what ocr.rs decodes)."""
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
    t = torch.from_numpy(out).permute(0, 3, 1, 2)[:, [2, 1, 0]]  # RGB -> BGR planes
    return t, labels, spans


def ctc_loss(logits, labels, spans):
    # logits N x T x C. Gather each sample's decoded window into T' x N x C.
    T = logits.shape[1]
    spans = [(s0, min(s1, T)) for s0, s1 in spans]
    Tm = max(s1 - s0 for s0, s1 in spans)
    lp = logits.float().log_softmax(-1)
    win = lp.new_zeros((Tm, len(spans), lp.shape[2]))
    for i, (s0, s1) in enumerate(spans):
        win[: s1 - s0, i] = lp[i, s0:s1]
    in_len = torch.tensor([s1 - s0 for s0, s1 in spans])
    tg = torch.tensor([c for l in labels for c in l], dtype=torch.long)
    tl = torch.tensor([len(l) for l in labels])
    return F.ctc_loss(win, tg, in_len, tl, blank=0, zero_infinity=True)


def greedy(logits, spans):
    out = []
    best = logits.argmax(-1).cpu().numpy()
    for i, (s0, s1) in enumerate(spans):
        prev, s = 0, []
        for k in best[i, s0:s1]:
            if k != 0 and k != prev:
                s.append(" " if k > len(synth.CHARSET) else synth.CHARSET[k - 1])
            prev = k
        out.append("".join(s).strip())
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--minutes", type=float, default=40)
    ap.add_argument("--batch", type=int, default=64)
    ap.add_argument("--lr", type=float, default=3e-3)
    ap.add_argument("--workers", type=int, default=10)
    ap.add_argument("--teacher", nargs="*", default=[])
    ap.add_argument("--teacher-split", default="train")
    ap.add_argument("--teacher-frac", type=float, default=0.3)
    ap.add_argument("--min-conf", type=float, default=0.85)
    ap.add_argument("--seed", type=int, default=0)
    ap.add_argument("--device", default="cuda")
    ap.add_argument("--threads", type=int, default=8)
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)
    teacher = []
    for d in args.teacher:
        teacher += [(img, text) for img, text, _ in load_teacher(d, args.teacher_split, args.min_conf)]
    print("teacher samples", len(teacher), flush=True)

    dev = args.device
    torch.set_num_threads(args.threads)
    model = TinyRec().to(dev)
    opt = torch.optim.AdamW(model.parameters(), lr=args.lr, weight_decay=1e-4)
    dl = DataLoader(Stream(teacher, args.teacher_frac, args.seed), batch_size=args.batch,
                    num_workers=args.workers, collate_fn=collate, persistent_workers=True,
                    prefetch_factor=4)
    budget = args.minutes * 60
    t0 = time.time()
    step, ema, ema_acc = 0, None, None
    last_save = t0
    for x, labels, spans in dl:
        frac = (time.time() - t0) / budget
        if frac >= 1:
            break
        warm = min(1.0, (step + 1) / 100)
        for g in opt.param_groups:
            g["lr"] = args.lr * warm * 0.5 * (1 + math.cos(math.pi * frac))
        x = x.to(dev, non_blocking=True).float().div_(127.5).sub_(1.0)
        model.train()
        with torch.autocast("cuda", dtype=torch.bfloat16, enabled=dev == "cuda"):
            logits = model(x)
        loss = ctc_loss(logits, labels, spans)
        opt.zero_grad(set_to_none=True)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(model.parameters(), 5.0)
        opt.step()
        step += 1
        ema = loss.item() if ema is None else 0.98 * ema + 0.02 * loss.item()
        if step % 25 == 0:
            pred = greedy(logits.detach(), spans)
            gt = ["".join(" " if c > len(synth.CHARSET) else synth.CHARSET[c - 1] for c in l).strip() for l in labels]
            acc = sum(p == g for p, g in zip(pred, gt)) / len(gt)
            ema_acc = acc if ema_acc is None else 0.9 * ema_acc + 0.1 * acc
            print(f"step {step} t={time.time()-t0:.0f}s lr={opt.param_groups[0]['lr']:.2e} loss={ema:.3f} "
                  f"train_line_acc={ema_acc:.3f}", flush=True)
        if time.time() - last_save > 120:
            torch.save(model.state_dict(), os.path.join(args.out, "last.pt"))
            last_save = time.time()
    torch.save(model.state_dict(), os.path.join(args.out, "last.pt"))
    print("done", step, flush=True)
    os._exit(0)


if __name__ == "__main__":
    main()
