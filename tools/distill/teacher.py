"""Python port of crates/sight-tier1/src/detector.rs single-tile inference
(letterbox -> ONNX -> decode -> NMS), used for pseudo-labelling and agreement eval."""

import cv2
import numpy as np
import onnxruntime as ort

try:  # CUDA EP needs cuDNN 9; reuse the DLLs bundled with the torch wheel
    import torch  # noqa: F401

    ort.preload_dlls(directory="")
except Exception:
    pass

CONF = 0.22  # Tier1Config::default().confidence_threshold
IOU = 0.45   # Tier1Config::default().iou_threshold
SAHI_TRIGGER = 960.0
SAHI_TW, SAHI_TH, SAHI_OV = 800.0, 640.0, 0.20


def letterbox(img_rgb, size):
    """img_rgb: HxWx3 uint8 crop. Returns (float32 NCHW tensor, uint8 HWC letterboxed, (scale, pad_x, pad_y))."""
    h, w = img_rgb.shape[:2]
    dst = float(size)
    scale = min(dst / w, dst / h)
    rw = int(min(max(round(w * scale), 1), size))
    rh = int(min(max(round(h * scale), 1), size))
    pad_x = (dst - rw) * 0.5
    pad_y = (dst - rh) * 0.5
    out = np.full((size, size, 3), 114, np.uint8)
    interp = cv2.INTER_LINEAR if scale >= 1 else cv2.INTER_LINEAR
    rs = cv2.resize(img_rgb, (rw, rh), interpolation=interp)
    x0, y0 = int(np.floor(pad_x)), int(np.floor(pad_y))
    out[y0:y0 + rh, x0:x0 + rw] = rs
    t = out.astype(np.float32).transpose(2, 0, 1)[None] / 255.0
    return t, out, (scale, pad_x, pad_y)


def role(w, h):
    a = w / max(h, 1.0)
    if w >= 340 and h >= 160:
        return "container"
    if 0.62 <= a <= 1.58 and w <= 120 and h <= 120:
        return "icon"
    if a >= 4.2 and h <= 64 and w >= 180:
        return "textbox"
    return "button"


def iou(a, b):
    ix = max(0.0, min(a[0] + a[2], b[0] + b[2]) - max(a[0], b[0]))
    iy = max(0.0, min(a[1] + a[3], b[1] + b[3]) - max(a[1], b[1]))
    inter = ix * iy
    u = a[2] * a[3] + b[2] * b[3] - inter
    return inter / u if u > 0 else 0.0


def contain(inner, outer):
    ar = inner[2] * inner[3]
    if ar <= 0:
        return 0.0
    ix = max(0.0, min(inner[0] + inner[2], outer[0] + outer[2]) - max(inner[0], outer[0]))
    iy = max(0.0, min(inner[1] + inner[3], outer[1] + outer[3]) - max(inner[1], outer[1]))
    return ix * iy / ar


def nms(dets, thr=IOU):
    """dets: list of [x,y,w,h,conf]; mirrors class_aware_nms for single-class models."""
    dets = sorted(dets, key=lambda d: (-d[4], -d[2] * d[3]))
    kept = []
    for d in dets:
        drop = False
        i = 0
        dr = role(d[2], d[3])
        while i < len(kept):
            k = kept[i]
            if iou(k, d) > thr:
                drop = True
                break
            kr = role(k[2], k[3])
            if kr == "icon" and dr == "icon":
                if k[2] * k[3] >= d[2] * d[3] * 2 and contain(d, k) >= 0.8:
                    drop = True
                    break
                if d[2] * d[3] >= k[2] * k[3] * 2 and contain(k, d) >= 0.8:
                    d = [*d[:4], max(d[4], k[4])]
                    kept.pop(i)
                    continue
            i += 1
        if not drop:
            kept.append(d)
    return kept


def decode(out, lb, crop_w, crop_h, conf=CONF, min_px=10.0):
    """out: [1, 5, N] (or [1, N, 5]); returns frame(crop)-space [x,y,w,h,conf] after NMS."""
    o = out[0]
    if o.shape[0] > 128 and 5 <= o.shape[1] <= 128:
        o = o.T
    scale, px, py = lb
    s = o[4:].max(0)
    m = s >= conf
    cx, cy, w, h = o[0][m], o[1][m], o[2][m], o[3][m]
    s = s[m]
    dets = []
    for i in range(len(s)):
        if w[i] <= 0 or h[i] <= 0:
            continue
        x = (cx[i] - w[i] / 2 - px) / scale
        y = (cy[i] - h[i] / 2 - py) / scale
        fw, fh = w[i] / scale, h[i] / scale
        if fw < min_px or fh < min_px:
            continue
        x1, y1 = max(0.0, x), max(0.0, y)
        x2, y2 = min(float(crop_w), x + fw), min(float(crop_h), y + fh)
        if x2 - x1 < 1 or y2 - y1 < 1:
            continue
        dets.append([x1, y1, x2 - x1, y2 - y1, float(s[i])])
    return nms(dets)


class Detector:
    def __init__(self, path, size=640, providers=None):
        avail = ort.get_available_providers()
        providers = providers or [p for p in ("DmlExecutionProvider", "CUDAExecutionProvider", "CPUExecutionProvider") if p in avail]
        self.sess = ort.InferenceSession(path, providers=providers)
        self.name = self.sess.get_inputs()[0].name
        self.size = size

    def raw(self, tensor):
        return self.sess.run(None, {self.name: tensor})[0]

    def detect(self, img_rgb, conf=CONF, min_px=10.0):
        t, lbimg, lb = letterbox(img_rgb, self.size)
        out = self.raw(t)
        return decode(out, lb, img_rgb.shape[1], img_rgb.shape[0], conf, min_px), lbimg, lb


def tile_starts(origin, total, tile, ov):
    if total <= tile + 1:
        return [origin]
    stride = max(tile * (1 - min(max(ov, 0.05), 0.5)), 64.0)
    s, pos = [], 0.0
    while pos + tile < total:
        s.append(origin + round(pos))
        pos += stride
    last = origin + round(max(total - tile, 0))
    if not s or abs(last - s[-1]) >= 16:
        s.append(last)
    return s


def merge_sahi(dets, thr=IOU):
    """Mirror of merge_sahi_detections() for single-class models."""
    dets = sorted(dets, key=lambda d: (-d[4], -d[2] * d[3]))
    kept = []
    for d in dets:
        drop = False
        i = 0
        while i < len(kept):
            e = kept[i]
            if iou(e, d) > thr:
                drop = True
                break
            ea, ca = e[2] * e[3], d[2] * d[3]
            er, cr = role(e[2], e[3]), role(d[2], d[3])
            if er == "icon" and cr == "icon" and ea >= ca * 2 and contain(d, e) >= 0.8:
                drop = True
                break
            if cr == "icon" and er == "icon" and ca >= ea * 2 and contain(e, d) >= 0.8:
                d = [*d[:4], max(d[4], e[4])]
                kept.pop(i)
                continue
            if ea >= ca and ea <= ca * 2.2 and contain(d, e) >= 0.78:
                drop = True
                break
            if ca > ea and ca <= ea * 2.2 and contain(e, d) >= 0.78:
                d = [*d[:4], max(d[4], e[4])]
                kept.pop(i)
                continue
            i += 1
        if not drop:
            kept.append(d)
    return kept


def pipeline(det, img_rgb, sahi=True):
    """Full detect_roi() on the whole frame: global pass + SAHI tiles when > 960 px, merged."""
    h, w = img_rgb.shape[:2]
    dets, _, _ = det.detect(img_rgb)
    if sahi and (w > SAHI_TRIGGER or h > SAHI_TRIGGER):
        tw, th = min(SAHI_TW, w), min(SAHI_TH, h)
        for y in tile_starts(0, h, th, SAHI_OV):
            for x in tile_starts(0, w, tw, SAHI_OV):
                x, y = int(x), int(y)
                sub, _, _ = det.detect(img_rgb[y:y + int(th), x:x + int(tw)])
                dets += [[a + x, b + y, c, d_, s] for a, b, c, d_, s in sub]
        dets = merge_sahi(dets)
    return dets
