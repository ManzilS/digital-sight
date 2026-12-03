"""Tiny screen-text CRNN: depthwise-separable conv backbone + temporal conv context + CTC.

Input  N x 3 x 48 x W, BGR, x / 127.5 - 1 (exactly what ocr.rs `render_rec_crop` feeds).
Output N x W/8 x 97 softmax (class 0 = CTC blank, 1..95 = ppocr_keys.txt, 96 = space), the
same layout and time stride as ppocr_rec.onnx, so ocr.rs decodes it unchanged.
Only Conv / BatchNorm (folded at export) / ReLU / Add / Softmax: int8-friendly for ESP-DL.
"""
import torch
import torch.nn as nn

NUM_CLASSES = 97


def cbr(cin, cout, k, s=1, p=0, groups=1):
    return nn.Sequential(nn.Conv2d(cin, cout, k, s, p, groups=groups, bias=False),
                         nn.BatchNorm2d(cout), nn.ReLU(inplace=True))


class DSBlock(nn.Module):
    def __init__(self, cin, cout, stride=1):
        super().__init__()
        self.dw = cbr(cin, cin, 3, stride, 1, groups=cin)
        self.pw = cbr(cin, cout, 1)
        self.res = stride == 1 and cin == cout

    def forward(self, x):
        y = self.pw(self.dw(x))
        return x + y if self.res else y


class TemporalBlock(nn.Module):
    def __init__(self, c, k=5):
        super().__init__()
        self.dw = cbr(c, c, (1, k), 1, (0, k // 2), groups=c)
        self.pw = nn.Sequential(nn.Conv2d(c, c, 1, bias=False), nn.BatchNorm2d(c))
        self.act = nn.ReLU(inplace=True)

    def forward(self, x):
        return self.act(x + self.pw(self.dw(x)))


class TinyRec(nn.Module):
    def __init__(self, width=1.0, ctx=192, n_temporal=3, softmax_out=False):
        super().__init__()
        c = lambda v: int(round(v * width))
        self.features = nn.Sequential(
            cbr(3, c(16), 3, 2, 1),               # 24 x W/2
            DSBlock(c(16), c(32), 2),             # 12 x W/4
            DSBlock(c(32), c(64), 2),             # 6 x W/8
            DSBlock(c(64), c(64)),
            DSBlock(c(64), c(64)),
            DSBlock(c(64), c(128), (2, 1)),       # 3 x W/8
            DSBlock(c(128), c(128)),
            cbr(c(128), ctx, (3, 1)),             # 1 x W/8
            *[TemporalBlock(ctx) for _ in range(n_temporal)],
        )
        self.head = nn.Conv2d(ctx, NUM_CLASSES, 1)
        self.softmax_out = softmax_out

    def forward(self, x):
        y = self.head(self.features(x))          # N x C x 1 x T
        y = y.squeeze(2).permute(0, 2, 1)        # N x T x C
        return y.softmax(-1) if self.softmax_out else y


def macs_per_column(model, w=1280):
    """Conv MACs for one 48 x w line, divided by w (the per-column cost)."""
    total = 0
    hooks = []

    def hook(m, i, o):
        nonlocal total
        k = m.kernel_size[0] * m.kernel_size[1] * (m.in_channels // m.groups)
        total += o.numel() * k

    for m in model.modules():
        if isinstance(m, nn.Conv2d):
            hooks.append(m.register_forward_hook(hook))
    with torch.no_grad():
        model.eval()(torch.zeros(1, 3, 48, w))
    for h in hooks:
        h.remove()
    return total / w


if __name__ == "__main__":
    m = TinyRec()
    print("params", sum(p.numel() for p in m.parameters()))
    print("MFLOPs/column", 2 * macs_per_column(m) / 1e6)
