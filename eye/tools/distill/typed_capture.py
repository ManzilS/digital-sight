"""Capture UI screenshots with typed boxes read from the page itself, for a multi-class detector.

The current detector (OmniParser icon_detect, AGPL-3.0) finds one class, "interactable", and
the eye guesses the type afterwards: text boxes came out as buttons, switches and steppers as
unnamed icons. This script labels every visible control with its type straight from the DOM,
so a detector trained on it learns the types from pixels, and no AGPL teacher is involved.

Classes (the eye's ElementRole names, see eye/crates/sight-core/src/contracts.rs):

    0 Button  1 Icon  2 TextBox  3 Toggle  4 Checkbox  5 Radio  6 Dropdown  7 Slider

Output, YOLO layout (one .txt per .png: "class cx cy w h", normalised to the image):

    OUT/images/<tag>.png  OUT/labels/<tag>.txt  OUT/classes.txt

Sources: the public sites in capture.py and synthetic pages from synth_ui.py. Benchmark sites
(bench/labels.json, bench/edge/*.html) and the assistant bench's seeded apps
(hand/tools/assistant_bench/pages) are never rendered, so both benches stay held out.
Fresh browser profile, no cookies, consent banners are never clicked.

    python synth_ui.py --out ~/.cache/adsight-data/synth_html --n 600
    python typed_capture.py --out ~/.cache/adsight-data/typed --synth-dir ~/.cache/adsight-data/synth_html
    python typed_capture.py --out ~/.cache/adsight-data/typed --sites --shard 0 --nshards 4
"""

from __future__ import annotations

import argparse
import random
import sys
from pathlib import Path

from playwright.sync_api import sync_playwright

from capture import PROFILES, SITES

CLASSES = ["Button", "Icon", "TextBox", "Toggle", "Checkbox", "Radio", "Dropdown", "Slider"]

# Runs in the page. Returns the viewport size and [[class, x, y, w, h], ...] in CSS pixels for
# every control that is visible and on top at its centre (not covered by a dialog or banner).
# Mobile pages can lay out wider than the configured viewport, so the page's own innerWidth and
# innerHeight are the frame the boxes are normalised to.
LABEL_JS = r"""
() => {
  const CLS = {Button:0, Icon:1, TextBox:2, Toggle:3, Checkbox:4, Radio:5, Dropdown:6, Slider:7};
  const vw = innerWidth, vh = innerHeight;
  const textOf = el => (el.innerText || el.value || '').replace(/\s+/g, '').trim();
  const hasPicture = el => el.querySelector('svg,img,i,[class*=icon],[class*=Icon]') !== null;
  const role = el => (el.getAttribute('role') || '').toLowerCase();
  const cls = el => (typeof el.className === 'string' ? el.className : '').toLowerCase();

  function typeOf(el) {
    const tag = el.tagName.toLowerCase(), r = role(el), c = cls(el);
    const t = (el.getAttribute('type') || '').toLowerCase();
    // "toggle" alone is a menu button in Bootstrap (dropdown-toggle, navbar-toggler): a switch
    // needs role=switch, a switch class, or "toggle" on something that is checked on and off.
    if (/dropdown/.test(c) || ['listbox', 'true'].includes((el.getAttribute('aria-haspopup') || '').toLowerCase()) && tag !== 'input') return 'Dropdown';
    const t0 = (el.getAttribute('type') || '').toLowerCase();
    if (r === 'switch' || /(^|[\s_-])(switch|tog)([\s_-]|$)/.test(c)
        || (/toggle/.test(c) && (el.hasAttribute('aria-checked') || t0 === 'checkbox'))) return 'Toggle';
    if (tag === 'input') {
      if (t === 'checkbox') return 'Checkbox';
      if (t === 'radio') return 'Radio';
      if (t === 'range') return 'Slider';
      if (['button', 'submit', 'reset', 'image'].includes(t)) return 'Button';
      if (['hidden', 'file', 'color'].includes(t)) return null;
      return 'TextBox';
    }
    if (tag === 'textarea' || el.isContentEditable && el.parentElement && !el.parentElement.isContentEditable) return 'TextBox';
    if (tag === 'select' || r === 'combobox' || r === 'listbox') return 'Dropdown';
    if (r === 'checkbox') return 'Checkbox';
    if (r === 'radio') return 'Radio';
    if (r === 'slider') return 'Slider';
    if (r === 'searchbox' || r === 'textbox') return 'TextBox';
    if (tag === 'button' || tag === 'a' || tag === 'summary' || ['button', 'tab', 'menuitem', 'link', 'option'].includes(r)) {
      if ((el.getAttribute('aria-haspopup') || '') === 'listbox') return 'Dropdown';
      const txt = textOf(el);
      if (!txt || (txt.length <= 2 && hasPicture(el)) || (txt.length <= 2 && !/[a-z0-9]/i.test(txt))) return 'Icon';
      return 'Button';
    }
    return null;
  }

  function visible(el, b) {
    if (b.width < 6 || b.height < 6 || b.right <= 0 || b.bottom <= 0 || b.left >= vw || b.top >= vh) return false;
    const s = getComputedStyle(el);
    if (s.visibility === 'hidden' || s.display === 'none' || parseFloat(s.opacity) < 0.15) return false;
    // On top at the centre of its visible part: not hidden under a dialog, banner or menu.
    const x = (Math.max(0, b.left) + Math.min(vw, b.right)) / 2;
    const y = (Math.max(0, b.top) + Math.min(vh, b.bottom)) / 2;
    const hit = document.elementFromPoint(x, y);
    if (!hit) return false;
    if (hit === el || el.contains(hit)) return true;
    // Dimmed behind a see-through backdrop (a modal's scrim): still visible in the pixels.
    for (let o = hit; o && o !== document.body; o = o.parentElement) {
      const ob = o.getBoundingClientRect();
      if (ob.width >= vw * 0.9 && ob.height >= vh * 0.9 && !o.contains(el)) {
        const m = getComputedStyle(o).backgroundColor.match(/rgba?\(([^)]+)\)/);
        const alpha = m ? (m[1].split(',')[3] === undefined ? 1 : parseFloat(m[1].split(',')[3])) : 1;
        if (alpha < 0.85 && hit === o) return true;
        break;
      }
    }
    // A label wrapping a checkbox, or a styled sibling drawn over a hidden native input.
    const lab = hit.closest('label');
    return !!lab && (lab.control === el || lab.contains(el));
  }

  const out = [], seen = new Set();
  const sel = 'input,textarea,select,button,a[href],summary,[role],[contenteditable=true],[class*=switch],.tog';
  for (const el of document.querySelectorAll(sel)) {
    const ty = typeOf(el);
    if (!ty) continue;
    // A native checkbox or radio hidden behind a styled box: label the box the user sees.
    let target = el;
    let b = el.getBoundingClientRect();
    if ((ty === 'Checkbox' || ty === 'Radio' || ty === 'Toggle') && (b.width < 6 || b.height < 6)) {
      const sib = el.nextElementSibling;
      if (sib) { target = sib; b = sib.getBoundingClientRect(); }
    }
    if (!visible(target, b)) continue;
    // Page-wide links and buttons (a card or a whole row) are not controls to box; a wide text
    // box (a search bar) is.
    if ((ty === 'Button' || ty === 'Icon') && (b.width > vw * 0.6 || b.height > vh * 0.4)) continue;
    const x0 = Math.max(0, b.left), y0 = Math.max(0, b.top);
    const x1 = Math.min(vw, b.right), y1 = Math.min(vh, b.bottom);
    if (x1 - x0 < 6 || y1 - y0 < 6) continue;
    const key = [Math.round(x0), Math.round(y0), Math.round(x1), Math.round(y1)].join(',');
    if (seen.has(key)) continue;
    seen.add(key);
    out.push([CLS[ty], x0, y0, x1 - x0, y1 - y0]);
  }
  return {vw, vh, boxes: out};
}
"""


def write_labels(path: Path, boxes, vw: float, vh: float) -> int:
    lines = []
    for c, x, y, w, h in boxes:
        lines.append(f"{int(c)} {(x + w / 2) / vw:.6f} {(y + h / 2) / vh:.6f} {w / vw:.6f} {h / vh:.6f}")
    path.write_text("\n".join(lines) + ("\n" if lines else ""), encoding="utf-8")
    return len(lines)


def shoot(browser, url, out: Path, tag, rng, n_profiles, scrolls, counts) -> None:
    for pi, prof in enumerate(rng.sample(PROFILES, n_profiles)):
        scheme = rng.choice(["light", "light", "dark"])
        ctx = browser.new_context(color_scheme=scheme, **prof)
        page = ctx.new_page()
        try:
            page.goto(url, wait_until="domcontentloaded", timeout=20000)
            page.wait_for_timeout(2000)
            vh = prof["viewport"]["height"]
            for s in range(scrolls):
                if s:
                    page.mouse.wheel(0, vh * rng.uniform(0.6, 1.2))
                    page.wait_for_timeout(700)
                got = page.evaluate(LABEL_JS)
                boxes = got["boxes"]
                name = f"{tag}_p{pi}_s{s}"
                # The screenshot is at device pixels; labels are normalised, so DPR cancels out.
                page.screenshot(path=str(out / "images" / f"{name}.png"))
                write_labels(out / "labels" / f"{name}.txt", boxes, got["vw"], got["vh"])
                for b in boxes:
                    counts[int(b[0])] += 1
        except Exception as e:  # network errors, timeouts: skip the page
            print("fail", url, type(e).__name__, flush=True)
        finally:
            ctx.close()


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--synth-dir", default=None, help="folder of synth_ui.py pages to render")
    ap.add_argument("--sites", action="store_true", help="render the public sites in capture.py")
    ap.add_argument("--limit", type=int, default=0, help="render at most this many pages")
    ap.add_argument("--shard", type=int, default=0)
    ap.add_argument("--nshards", type=int, default=1)
    ap.add_argument("--profiles", type=int, default=3)
    ap.add_argument("--scrolls", type=int, default=2)
    ap.add_argument("--channel", default="msedge", help="installed browser to drive (msedge, chrome)")
    args = ap.parse_args()

    out = Path(args.out).expanduser()
    (out / "images").mkdir(parents=True, exist_ok=True)
    (out / "labels").mkdir(parents=True, exist_ok=True)
    (out / "classes.txt").write_text("\n".join(CLASSES) + "\n", encoding="utf-8")
    rng = random.Random(4321 + args.shard)

    jobs = []
    if args.synth_dir:
        for p in sorted(Path(args.synth_dir).expanduser().glob("*.html")):
            jobs.append((p.resolve().as_uri(), "synth_" + p.stem, 2, 1))
    if args.sites:
        for i, u in enumerate(SITES):
            jobs.append((u, f"web{i:03d}", args.profiles, args.scrolls))
    jobs = jobs[args.shard :: args.nshards]
    if args.limit:
        jobs = jobs[: args.limit]

    counts = [0] * len(CLASSES)
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel=args.channel, headless=True)
        for url, tag, npf, scr in jobs:
            if (out / "labels" / f"{tag}_p0_s0.txt").exists():
                continue
            shoot(browser, url, out, tag, rng, npf, scr, counts)
            print("ok", tag, url, flush=True)
        browser.close()
    print("boxes per class:", ", ".join(f"{c}={n}" for c, n in zip(CLASSES, counts)), flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
