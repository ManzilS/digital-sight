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

import collections
import multiprocessing as mp

import datagen
import synth

# torch is imported in main() only: spawned data workers re-import this module, and on Windows
# every torch import commits ~1.6 GB.
torch = F = None


def batches(pool, n, depth):
    """Bounded prefetch of `depth` batches from the worker pool."""
    q = collections.deque(pool.apply_async(datagen.make_batch, (n,)) for _ in range(depth))
    while True:
        r = q.popleft()
        q.append(pool.apply_async(datagen.make_batch, (n,)))
        try:
            yield r.get(timeout=120)
        except Exception as e:  # a worker died (e.g. out of memory): its task is lost
            print("batch lost:", type(e).__name__, flush=True)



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
    global torch, F
    import torch
    import torch.nn.functional as F
    from model import TinyRec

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
    ap.add_argument("--init", help="checkpoint to continue from")
    ap.add_argument("--threads", type=int, default=8)
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)
    dev = args.device
    torch.set_num_threads(args.threads)
    model = TinyRec()
    if args.init:
        model.load_state_dict(torch.load(args.init, map_location="cpu"))
    model = model.to(dev)
    opt = torch.optim.AdamW(model.parameters(), lr=args.lr, weight_decay=1e-4)
    pool = mp.get_context("spawn").Pool(
        args.workers, datagen.init_worker,
        (args.teacher, args.teacher_split, args.min_conf, args.teacher_frac, args.seed))
    dl = batches(pool, args.batch, 2 * args.workers)
    budget = args.minutes * 60
    t0 = time.time()
    step, ema, ema_acc = 0, None, None
    last_save = t0
    for x, labels, spans in dl:
        x = torch.from_numpy(x)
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
