"""Print params / GFLOPs of student configs (or of a trained .pt) at given input sizes.

    python flops.py --width 0.125 --head-ch 16 --imgsz 640 512
    python flops.py --pt runs/x/weights/best.pt --imgsz 640
"""

import argparse
from pathlib import Path

import torch
from ultralytics.nn.tasks import DetectionModel
from ultralytics.utils.torch_utils import get_flops

import train


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--depth", type=float, default=0.33)
    ap.add_argument("--width", type=float, nargs="+", default=[0.125])
    ap.add_argument("--head-ch", type=int, default=16)
    ap.add_argument("--imgsz", type=int, nargs="+", default=[640])
    ap.add_argument("--pt", default=None)
    a = ap.parse_args()
    import yaml

    for w in a.width:
        if a.pt:
            model = torch.load(a.pt, weights_only=False)["model"].float()
        else:
            cfg = yaml.safe_load(train.YAML.format(depth=a.depth, width=w))
            model = train.slim_head(DetectionModel(cfg, nc=1, verbose=False), a.head_ch)
        n = sum(p.numel() for p in model.parameters())
        for s in a.imgsz:
            print(f"width={w} head={a.head_ch} imgsz={s} params={n/1e6:.3f}M GFLOPs={get_flops(model, s):.3f}")


if __name__ == "__main__":
    main()
