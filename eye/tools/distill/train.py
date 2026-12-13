"""Train a tiny single-class YOLOv8 student on teacher pseudo-labels and export ONNX.

The student uses the YOLOv8 backbone/neck at a reduced width (see --width) and a slimmed
detection head: ultralytics' Detect sizes its box branch at max(16, ch/4, 4*reg_max) = 64
channels, which would dominate a tiny model's FLOPs, so the head's hidden width is set to
--head-ch instead. The exported ONNX keeps the teacher's layout: input "images"
[1,3,S,S] (RGB, 0..1, letterboxed with 114 gray) and output [1, 5, N].

    python train.py --data DATASET/data.yaml --name w125_640 --width 0.125 --imgsz 640 --epochs 60
"""

import argparse
from pathlib import Path

import torch.nn as nn
from ultralytics import YOLO
from ultralytics.models.yolo.detect import DetectionTrainer
from ultralytics.nn.modules import Conv
from ultralytics.nn.tasks import DetectionModel

YAML = """
nc: 1
scales:
  s: [{depth}, {width}, 1024]
backbone:
  - [-1, 1, Conv, [64, 3, 2]]
  - [-1, 1, Conv, [128, 3, 2]]
  - [-1, 3, C2f, [128, True]]
  - [-1, 1, Conv, [256, 3, 2]]
  - [-1, 6, C2f, [256, True]]
  - [-1, 1, Conv, [512, 3, 2]]
  - [-1, 6, C2f, [512, True]]
  - [-1, 1, Conv, [1024, 3, 2]]
  - [-1, 3, C2f, [1024, True]]
  - [-1, 1, SPPF, [1024, 5]]
head:
  - [-1, 1, nn.Upsample, [None, 2, "nearest"]]
  - [[-1, 6], 1, Concat, [1]]
  - [-1, 3, C2f, [512]]
  - [-1, 1, nn.Upsample, [None, 2, "nearest"]]
  - [[-1, 4], 1, Concat, [1]]
  - [-1, 3, C2f, [256]]
  - [-1, 1, Conv, [256, 3, 2]]
  - [[-1, 12], 1, Concat, [1]]
  - [-1, 3, C2f, [512]]
  - [-1, 1, Conv, [512, 3, 2]]
  - [[-1, 9], 1, Concat, [1]]
  - [-1, 3, C2f, [1024]]
  - [[15, 18, 21], 1, Detect, [nc]]
"""

HEAD_CH = 16


def slim_head(model, head_ch):
    det = model.model[-1]
    chs = [seq[0].conv.in_channels for seq in det.cv2]
    reg = det.reg_max
    det.cv2 = nn.ModuleList(
        nn.Sequential(Conv(c, head_ch, 3), Conv(head_ch, head_ch, 3), nn.Conv2d(head_ch, 4 * reg, 1)) for c in chs
    )
    det.cv3 = nn.ModuleList(
        nn.Sequential(Conv(c, head_ch, 3), Conv(head_ch, head_ch, 3), nn.Conv2d(head_ch, det.nc, 1)) for c in chs
    )
    det.bias_init()
    return model


class SlimTrainer(DetectionTrainer):
    def get_model(self, cfg=None, weights=None, verbose=True):
        model = DetectionModel(cfg, nc=self.data["nc"], ch=3, verbose=verbose)
        slim_head(model, HEAD_CH)
        if weights:
            model.load(weights)
        return model


def main():
    global HEAD_CH
    ap = argparse.ArgumentParser()
    ap.add_argument("--data", required=True)
    ap.add_argument("--name", required=True)
    ap.add_argument("--depth", type=float, default=0.33)
    ap.add_argument("--width", type=float, default=0.125)
    ap.add_argument("--head-ch", type=int, default=16)
    ap.add_argument("--imgsz", type=int, default=640)
    ap.add_argument("--epochs", type=int, default=60)
    ap.add_argument("--batch", type=int, default=32)
    ap.add_argument("--project", default=str(Path.home() / ".cache" / "adsight-data" / "runs"))
    ap.add_argument("--workers", type=int, default=6)
    ap.add_argument("--time", type=float, default=None, help="hours cap")
    ap.add_argument("--cache", default="ram")
    ap.add_argument("--fraction", type=float, default=1.0)
    ap.add_argument("--device", default=None, help="e.g. cpu when the GPU is busy")
    ap.add_argument("--init", default=None, help="start from this student .pt (continue / fine-tune)")
    a = ap.parse_args()
    HEAD_CH = a.head_ch
    yaml_path = Path(a.project) / f"{a.name}.yaml"
    yaml_path.parent.mkdir(parents=True, exist_ok=True)
    yaml_path.write_text(YAML.format(depth=a.depth, width=a.width))
    model = YOLO(a.init) if a.init else YOLO(str(yaml_path))
    kw = dict(
        data=a.data, imgsz=a.imgsz, epochs=a.epochs, batch=a.batch, project=a.project, name=a.name,
        exist_ok=True, workers=a.workers, cache=a.cache, amp=True, patience=100,
        # UI screens: no colour-space jitter beyond mild, no vertical flip, little geometric warp.
        hsv_h=0.0, hsv_s=0.3, hsv_v=0.3, degrees=0, shear=0, perspective=0, flipud=0, fliplr=0.5,
        translate=0.05, scale=0.25, mosaic=0.5, close_mosaic=10, mixup=0.0, plots=False,
        val=False, save_period=5,  # per-epoch val is slow on dense UI frames; eval_agree.py instead
        trainer=SlimTrainer, fraction=a.fraction,
        **({"device": a.device} if a.device else {}),
    )
    if a.time:
        kw["time"] = a.time
    model.train(**kw)
    export(Path(a.project) / a.name / "weights" / "best.pt", a.imgsz)


def export(pt, imgsz):
    """ONNX with the teacher's layout: images [1,3,S,S] fp32 -> output0 [1,5,N]."""
    path = YOLO(str(pt)).export(format="onnx", imgsz=imgsz, opset=17, simplify=True, dynamic=False, half=False)
    print("exported", path)
    return path


if __name__ == "__main__":
    main()
