"""Pack typed_capture.py output into a small COCO dataset (JPEG, train/val) for upload.

Screens are scaled so the long side is at most --max-side and saved as JPEG, which shrinks a
capture of a few GB to a few hundred MB for uploading to a cloud trainer. The split is by page
(every screenshot of one page or site lands on the same side), about --val of pages in val.

    python pack_coco.py --src ~/.cache/adsight-data/typed --out ~/.cache/adsight-data/typed_coco
    # then zip OUT and upload it

COCO category ids are 1..8 in the order of typed_capture.CLASSES.

--letterbox pads each screen to a square (centred, gray 114) the way the eye feeds its detector
(`letterbox_into` in sight-tier1), so a trainer that resizes to 640x640 sees screens at the same
aspect and scale as the eye will show them. Without it, a 16:9 screen is squashed into the
square and controls come out narrower than they will look at inference.
"""

from __future__ import annotations

import argparse
import json
import random
import re
import sys
from pathlib import Path

from PIL import Image

from typed_capture import CLASSES


def page_of(stem: str) -> str:
    # synth_s0123_p1_s0 -> synth_s0123 ; web045_p2_s1 -> web045
    return re.sub(r"_p\d+_s\d+$", "", stem)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--max-side", type=int, default=1280)
    ap.add_argument("--quality", type=int, default=88)
    ap.add_argument("--val", type=float, default=0.08)
    ap.add_argument("--seed", type=int, default=5)
    ap.add_argument("--letterbox", action="store_true")
    args = ap.parse_args()

    src, out = Path(args.src).expanduser(), Path(args.out).expanduser()
    stems = sorted(p.stem for p in (src / "labels").glob("*.txt") if (src / "images" / f"{p.stem}.png").exists())
    pages = sorted({page_of(s) for s in stems})
    rng = random.Random(args.seed)
    val_pages = set(rng.sample(pages, max(1, int(len(pages) * args.val))))

    cats = [{"id": i + 1, "name": n} for i, n in enumerate(CLASSES)]
    sets = {"train": {"images": [], "annotations": [], "categories": cats},
            "val": {"images": [], "annotations": [], "categories": cats}}
    ann_id = 1
    for n, stem in enumerate(stems):
        split = "val" if page_of(stem) in val_pages else "train"
        (out / split).mkdir(parents=True, exist_ok=True)
        im = Image.open(src / "images" / f"{stem}.png").convert("RGB")
        scale = min(1.0, args.max_side / max(im.size))
        if scale < 1.0:
            im = im.resize((round(im.width * scale), round(im.height * scale)), Image.LANCZOS)
        W, H = im.size
        ox = oy = 0
        if args.letterbox and W != H:
            side = max(W, H)
            ox, oy = (side - W) // 2, (side - H) // 2
            sq = Image.new("RGB", (side, side), (114, 114, 114))
            sq.paste(im, (ox, oy))
            im = sq
        fname = f"{stem}.jpg"
        im.save(out / split / fname, quality=args.quality)
        img_id = n + 1
        sets[split]["images"].append({"id": img_id, "file_name": fname, "width": im.width, "height": im.height})
        for line in (src / "labels" / f"{stem}.txt").read_text(encoding="utf-8").splitlines():
            if not line.strip():
                continue
            c, cx, cy, w, h = line.split()
            bw, bh = float(w) * W, float(h) * H
            x, y = float(cx) * W - bw / 2 + ox, float(cy) * H - bh / 2 + oy
            if bw < 2 or bh < 2:
                continue  # too small to see after scaling
            sets[split]["annotations"].append({
                "id": ann_id, "image_id": img_id, "category_id": int(c) + 1,
                "bbox": [round(x, 2), round(y, 2), round(bw, 2), round(bh, 2)],
                "area": round(bw * bh, 2), "iscrowd": 0,
            })
            ann_id += 1
    for split, d in sets.items():
        (out / f"{split}.json").write_text(json.dumps(d), encoding="utf-8")
        per = [0] * len(CLASSES)
        for a in d["annotations"]:
            per[a["category_id"] - 1] += 1
        print(split, len(d["images"]), "images,", ", ".join(f"{c}={k}" for c, k in zip(CLASSES, per)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
