"""Synthetic screen-text line generator for the tiny recognizer.

Renders UI-like strings with Windows system fonts at 9-24 px (grayscale or ClearType-like
subpixel antialiasing), on light/dark/colored/gradient backgrounds, crops them the way the
DBNet box + ocr.rs crop does (loose vertical margin, +2 px horizontal pad, jitter), and
resizes to the recognizer height exactly like `render_rec_crop` (bilinear, width rounded).

`make_sample(rng)` returns (uint8 HxWx3 RGB array at height REC_H, text).
"""
import glob
import os
import random
import re
import string

import numpy as np
from PIL import Image, ImageDraw, ImageFont

REC_H = 48
FONT_DIR = "C:/Windows/Fonts"
FONT_NAMES = [
    "segoeui", "segoeuib", "segoeuil", "segoeuisl", "seguisb", "segoeuii", "arial", "arialbd",
    "ariali", "ARIALN", "calibri", "calibrib", "calibril", "consola", "consolab", "tahoma",
    "tahomabd", "verdana", "verdanab", "times", "timesbd", "timesi", "cour", "courbd", "georgia",
    "georgiab", "trebuc", "trebucbd", "cambria.ttc", "candara", "corbel", "constan", "lucon",
    "micross", "bahnschrift", "LSANS", "pala", "BOOKOS", "CENTURY", "GIL_____", "comic",
    "LeelawUI", "ebrima", "gadugi", "malgun", "sylfaen", "YuGothR.ttc", "YuGothM.ttc",
]
# Fonts the screens mostly use get a higher weight.
FONT_WEIGHT = {"segoeui": 6, "segoeuib": 2, "seguisb": 3, "arial": 5, "arialbd": 2, "calibri": 2,
               "tahoma": 2, "verdana": 2, "consola": 2, "times": 1.5}

with open(os.path.join(os.path.dirname(__file__), "charset.txt"), encoding="utf-8") as f:
    CHARSET = [l.rstrip("\r\n")[:1] for l in f.read().split("\n") if l.rstrip("\r\n")]
CHARSET_SET = set(CHARSET)


def _font_files():
    out = []
    for n in FONT_NAMES:
        p = os.path.join(FONT_DIR, n if "." in n else n + ".ttf")
        if not os.path.exists(p):
            cands = glob.glob(os.path.join(FONT_DIR, n + ".*"))
            if not cands:
                continue
            p = cands[0]
        if os.path.getsize(p) > 3_000_000:
            continue  # big CJK collections: every cached size would hold a copy of the file
        out.append((p, FONT_WEIGHT.get(n, 1.0)))
    return out


FONTS = _font_files()
_FONT_CACHE = {}


def get_font(path, size):
    k = (path, size)
    f = _FONT_CACHE.get(k)
    if f is None:
        f = ImageFont.truetype(path, size)
        _FONT_CACHE[k] = f
    return f


# ---------------------------------------------------------------- text corpus
_WORDS = None


def words():
    global _WORDS
    if _WORDS is None:
        here = os.path.dirname(__file__)
        p = os.path.join(here, "words.txt")
        if os.path.exists(p):
            with open(p, encoding="utf-8") as f:
                _WORDS = [w for w in f.read().split() if w]
        else:
            _WORDS = ["File", "Edit", "View", "Help", "Settings", "Open", "Save", "Cancel", "OK"]
    return _WORDS


UI_WORDS = ("File Edit View Insert Format Tools Window Help Settings Options Preferences Open Save "
            "Save As Close Exit Cancel OK Apply Yes No Back Next Finish Submit Search Sign in Sign up "
            "Log in Log out Home About Contact Download Upload Share Copy Paste Cut Undo Redo Delete "
            "Rename New Folder Refresh Print Export Import Account Profile Privacy Security Network "
            "Display Sound Notifications Battery Storage Bluetooth Wi-Fi Update Install Uninstall "
            "Restart Shut down Sleep Lock Search Google Wikipedia YouTube GitHub Subscribe Like Comment "
            "Reply Send Inbox Drafts Sent Trash Archive Spam Calendar Contacts Photos Music Videos "
            "Documents Desktop Downloads Pictures Recent Favorites Bookmarks History Tabs Extensions "
            "Zoom Full screen Minimize Maximize Restore Properties Details Status Name Date modified "
            "Type Size Free Total Used Available Loading... Learn more Read more Show all Hide See all "
            "Continue Accept Decline Allow Block Enable Disable On Off Advanced General Language Theme "
            "Dark Light Auto Terms of Service Privacy Policy Cookies Pricing Docs Blog Careers Support").split()

TLDS = ["com", "org", "net", "io", "gov", "edu", "dev", "co.uk", "de", "app"]


def rand_word(rng):
    r = rng.random()
    if r < 0.35:
        return rng.choice(UI_WORDS)
    return rng.choice(words())


def case_variant(rng, s):
    r = rng.random()
    if r < 0.12:
        return s.upper()
    if r < 0.25:
        return s.lower()
    if r < 0.45:
        return s[:1].upper() + s[1:]
    return s


def rand_number(rng):
    k = rng.random()
    if k < 0.2:
        return str(rng.randint(0, 999))
    if k < 0.35:
        return f"{rng.randint(0, 99999):,}"
    if k < 0.5:
        return f"{rng.uniform(0, 1000):.{rng.randint(1, 2)}f}"
    if k < 0.6:
        return f"{rng.randint(0, 100)}%"
    if k < 0.7:
        return f"${rng.uniform(0, 5000):,.2f}"
    if k < 0.8:
        return f"{rng.randint(0, 23)}:{rng.randint(0, 59):02d}" + rng.choice(["", " AM", " PM", f":{rng.randint(0, 59):02d}"])
    if k < 0.9:
        return f"{rng.randint(1, 12)}/{rng.randint(1, 31)}/{rng.randint(1990, 2030)}"
    return f"{rng.randint(1, 20)}.{rng.randint(0, 20)}.{rng.randint(0, 99)}"


def rand_url(rng):
    host = ".".join(rand_word(rng).lower() for _ in range(rng.randint(1, 2)))
    host = re.sub(r"[^a-z0-9.-]", "", host) or "example"
    u = host + "." + rng.choice(TLDS)
    if rng.random() < 0.4:
        u = "www." + u
    if rng.random() < 0.6:
        u += "/" + "/".join(re.sub(r"[^A-Za-z0-9_-]", "", rand_word(rng)) for _ in range(rng.randint(1, 3)))
    if rng.random() < 0.2:
        u += f"?id={rng.randint(1, 99999)}"
    if rng.random() < 0.5:
        u = rng.choice(["https://", "http://"]) + u
    return u


def rand_filename(rng):
    base = rng.choice(["_", "-", " ", ""]).join(rand_word(rng) for _ in range(rng.randint(1, 3)))
    if rng.random() < 0.3:
        base += f"_{rng.randint(1, 2024)}"
    ext = rng.choice(["txt", "pdf", "docx", "xlsx", "png", "jpg", "exe", "py", "rs", "json", "md", "zip", "mp4", "html", "csv"])
    return f"{base}.{ext}"


def rand_symbols(rng):
    n = rng.randint(1, 12)
    return "".join(rng.choice(CHARSET) for _ in range(n))


def rand_phrase(rng):
    n = rng.choice([1, 1, 1, 2, 2, 2, 3, 3, 4, 5, 6, 8, 10])
    parts = []
    for _ in range(n):
        r = rng.random()
        if r < 0.78:
            parts.append(case_variant(rng, rand_word(rng)))
        elif r < 0.9:
            parts.append(rand_number(rng))
        else:
            parts.append(rng.choice(["-", "|", "&", "/", "·", ":", "(", ")", "...", "+", ">"]))
    s = " ".join(parts)
    if rng.random() < 0.15:
        s += rng.choice([".", ":", "?", "!", ",", "...", " >", " (1)", ")"])
    if rng.random() < 0.05:
        s = "(" + s + ")"
    if rng.random() < 0.04:
        s = '"' + s + '"'
    return s


def rand_text(rng):
    r = rng.random()
    if r < 0.62:
        s = rand_phrase(rng)
    elif r < 0.72:
        s = rand_number(rng)
    elif r < 0.80:
        s = rand_url(rng)
    elif r < 0.87:
        s = rand_filename(rng)
    elif r < 0.93:
        s = rand_symbols(rng)
    else:
        s = rand_word(rng) + rng.choice(["@", "_", "#", "."]) + rand_word(rng)
    s = "".join(c for c in s if c in CHARSET_SET)
    s = re.sub(" +", " ", s).strip()
    if not s:
        s = "OK"
    return s[:100]


# ---------------------------------------------------------------- rendering
def _rand_color(rng, lo=0, hi=255):
    return tuple(rng.randint(lo, hi) for _ in range(3))


def _lum(c):
    return 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]


def pick_colors(rng):
    r = rng.random()
    if r < 0.45:  # light theme
        bg = tuple(min(255, v) for v in _rand_color(rng, 225, 255))
        fg = _rand_color(rng, 0, 90)
    elif r < 0.75:  # dark theme
        bg = _rand_color(rng, 0, 60)
        fg = _rand_color(rng, 170, 255)
    else:  # colored button / anything with contrast
        while True:
            bg, fg = _rand_color(rng), _rand_color(rng)
            if abs(_lum(bg) - _lum(fg)) > rng.choice([35, 60, 90]):
                break
    if rng.random() < 0.08:  # low contrast (disabled / placeholder text)
        fg = tuple(int(b + (f - b) * rng.uniform(0.3, 0.55)) for f, b in zip(fg, bg))
    return bg, fg


def render_line(rng, text):
    """Returns (RGB uint8 array cropped like a DBNet box, text)."""
    path, _ = rng.choices(FONTS, weights=[w for _, w in FONTS])[0]
    size = rng.choice([9, 10, 11, 11, 12, 12, 13, 13, 14, 14, 15, 16, 16, 18, 20, 22, 24, 28, 32])
    font = get_font(path, size)
    cleartype = rng.random() < 0.45
    sx = 3 if cleartype else 1
    bg, fg = pick_colors(rng)
    # Measure.
    l, t, r, b = font.getbbox(text)
    asc, desc = font.getmetrics()
    tw = max(1, r - l)
    pad_x = 6
    W = tw + 2 * pad_x
    H = asc + desc + 8
    # Render mask (grayscale coverage) at Wx or 3Wx.
    if cleartype:
        # PIL cannot stretch fonts: render at 3x size, then box-filter 3x vertically.
        big3 = Image.new("L", (W * 3, H * 3), 0)
        d3 = ImageDraw.Draw(big3)
        d3.text((pad_x * 3 - l * 3, 4 * 3), text, font=get_font(path, size * 3), fill=255)
        big = big3.resize((W * 3, H), Image.BOX)
        m = np.asarray(big, dtype=np.float32) / 255.0
        # FIR filter across subpixels (ClearType-like), then take R,G,B subpixels.
        k = np.array([1, 2, 3, 2, 1], np.float32) / 9.0
        mp = np.pad(m, ((0, 0), (2, 2)))
        mf = sum(k[i] * mp[:, i:i + m.shape[1]] for i in range(5))
        cov = np.stack([mf[:, 0::3], mf[:, 1::3], mf[:, 2::3]], -1)[:, :W]
        if rng.random() < 0.3:
            cov = cov[:, :, ::-1]  # BGR panel order
    else:
        img = Image.new("L", (W, H), 0)
        d = ImageDraw.Draw(img)
        d.text((pad_x - l, 4), text, font=font, fill=255)
        cov = np.asarray(img, dtype=np.float32)[:, :, None].repeat(3, -1) / 255.0
    if rng.random() < 0.3:  # gamma of coverage differs between renderers
        cov = cov ** rng.uniform(0.7, 1.4)
    # Background.
    bgarr = np.empty((H, W, 3), np.float32)
    bgarr[:] = bg
    rb = rng.random()
    if rb < 0.15:
        c2 = np.array(_rand_color(rng), np.float32)
        a = np.linspace(0, 1, H if rng.random() < 0.6 else W, dtype=np.float32)
        a = a[:, None, None] if a.shape[0] == H else a[None, :, None]
        bgarr = bgarr * (1 - a * 0.5) + c2 * a * 0.5
    elif rb < 0.22:
        bgarr += np.random.default_rng(rng.randint(0, 1 << 30)).normal(0, rng.uniform(2, 8), bgarr.shape)
    out = bgarr * (1 - cov) + np.array(fg, np.float32) * cov
    # Underline / border lines / stray UI pixels sometimes.
    if rng.random() < 0.06:
        y = min(H - 1, 4 + asc + rng.randint(0, 2))
        out[y, pad_x:pad_x + tw] = fg
    # Crop like DBNet: tight ink box, expanded vertically, +2 px horizontally, with jitter.
    ink = np.asarray(cov.max(-1) > 0.15)
    ys, xs = np.nonzero(ink)
    if len(ys) == 0:
        return None
    y0, y1 = ys.min(), ys.max() + 1
    x0, x1 = xs.min(), xs.max() + 1
    # DBNet boxes cover roughly the font line (ascender..descender), not just the ink.
    top = 4 + (asc - size * rng.uniform(0.72, 0.95))
    bot = 4 + asc + desc * rng.uniform(0.6, 1.1)
    top = min(top, y0)
    bot = max(bot, y1)
    hh = bot - top
    top -= hh * rng.uniform(-0.05, 0.3)
    bot += hh * rng.uniform(-0.05, 0.3)
    left = x0 - rng.uniform(-0.5, 4.0) - 2
    right = x1 + rng.uniform(-0.5, 4.0) + 2
    # Extend the canvas with background where the crop exceeds it.
    pad = 40
    big = np.empty((H + 2 * pad, W + 2 * pad, 3), np.float32)
    big[:] = bg
    big[pad:pad + H, pad:pad + W] = out
    if rng.random() < 0.08:  # neighbor UI content above/below (box borders, other lines)
        yy = int(pad + top - rng.uniform(0, 3))
        if 0 <= yy < big.shape[0]:
            big[yy, :] = _rand_color(rng)
    top, bot, left, right = top + pad, bot + pad, left + pad, right + pad
    top, left = max(0.0, top), max(0.0, left)
    bot, right = min(big.shape[0], bot), min(big.shape[1], right)
    return np.clip(big, 0, 255), (left, top, right - left, bot - top)


def resize_like_ocr_rs(img, box):
    """Bilinear sample of `box` (x, y, w, h in float px) to height REC_H, like render_rec_crop
    (PIL's bilinear with a source box uses the same half-pixel mapping when upscaling)."""
    x, y, w, h = box
    scale = REC_H / max(h, 1.0)
    cw = int(min(max(round(w * scale), 16), 1280))
    pil = Image.fromarray(img.astype(np.uint8))
    out = pil.resize((cw, REC_H), Image.BILINEAR, box=(x, y, x + cw / scale, y + h))
    return np.asarray(out)


def make_sample(rng):
    while True:
        text = rand_text(rng)
        r = render_line(rng, text)
        if r is None:
            continue
        img, box = r
        out = resize_like_ocr_rs(img, box)
        if rng.random() < 0.1:  # JPEG-ish / blur degradation for screenshots
            pil = Image.fromarray(out)
            from PIL import ImageFilter
            out = np.asarray(pil.filter(ImageFilter.GaussianBlur(rng.uniform(0.3, 1.0))))
        return out, text


if __name__ == "__main__":
    import sys
    rng = random.Random(int(sys.argv[2]) if len(sys.argv) > 2 else 0)
    outdir = sys.argv[1]
    os.makedirs(outdir, exist_ok=True)
    with open(os.path.join(outdir, "labels.tsv"), "w", encoding="utf-8") as f:
        for i in range(40):
            img, text = make_sample(rng)
            Image.fromarray(img).save(os.path.join(outdir, f"{i:03d}.png"))
            f.write(f"{i:03d}.png\t{text}\n")
