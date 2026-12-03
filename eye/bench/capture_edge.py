"""Screenshot the edge-case pages in bench/edge/ and write their ground-truth labels.

Each page marks its targets with `data-bench="<query an agent would ask>"`, plus optional
`data-diff` (easy / medium / hard) and `data-tags` (comma-separated). The boxes come from
the elements' on-screen rectangles, so they are exact by construction.

    python bench/capture_edge.py      # writes test-set/edge_*.png and bench/labels_edge.json

Uses the locally installed Microsoft Edge through Playwright; the pages are local files,
so nothing goes over the network.
"""

import json
from pathlib import Path

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parent.parent
PAGES = ROOT / "bench" / "edge"
OUT_DIR = ROOT / "test-set"
LABELS = ROOT / "bench" / "labels_edge.json"

DESKTOP = {"viewport": {"width": 1440, "height": 900}, "device_scale_factor": 1}
HIDPI = {"viewport": {"width": 1280, "height": 800}, "device_scale_factor": 2}
MOBILE = {"viewport": {"width": 390, "height": 844}, "device_scale_factor": 3, "is_mobile": True, "has_touch": True}

# page file -> list of (capture name, profile, color scheme)
CAPTURES = {
    "buttons.html": [("edge_buttons", DESKTOP), ("edge_buttons_hidpi", HIDPI)],
    "dark_toolbar.html": [("edge_dark_toolbar", DESKTOP)],
    "forms.html": [("edge_forms", DESKTOP)],
    "text.html": [("edge_text", DESKTOP)],
    "modal.html": [("edge_modal", DESKTOP)],
    "i18n.html": [("edge_i18n", DESKTOP)],
    "windows.html": [("edge_windows", DESKTOP)],
    "mobile.html": [("edge_mobile", MOBILE)],
}

TARGETS_JS = r"""
() => {
  const out = [];
  for (const el of document.querySelectorAll('[data-bench]')) {
    const r = el.getBoundingClientRect();
    if (r.width < 1 || r.height < 1) continue;
    out.push({
      query: el.dataset.bench,
      diff: el.dataset.diff || 'medium',
      tags: (el.dataset.tags || '').split(',').map((t) => t.trim()).filter(Boolean),
      x: r.left, y: r.top, width: r.width, height: r.height,
    });
  }
  return out;
}
"""


def slug(s):
    out = "".join(ch.lower() if ch.isascii() and ch.isalnum() else "-" for ch in s)
    while "--" in out:
        out = out.replace("--", "-")
    return out.strip("-") or "u" + "".join(f"{ord(c):x}" for c in s)[:12]


def main():
    cases, images = [], {}
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True)
        for page_file, captures in CAPTURES.items():
            for name, prof in captures:
                ctx = browser.new_context(**prof, locale="en-US")
                page = ctx.new_page()
                page.goto((PAGES / page_file).as_uri())
                page.wait_for_timeout(300)
                vw, vh = prof["viewport"]["width"], prof["viewport"]["height"]
                dpr = prof["device_scale_factor"]
                path = OUT_DIR / f"{name}.png"
                page.screenshot(path=str(path), full_page=False)
                images[path.name] = [vw * dpr, vh * dpr]
                seen = {}
                for t in page.evaluate(TARGETS_JS):
                    x0, y0 = max(0.0, t["x"]), max(0.0, t["y"])
                    x1, y1 = min(vw, t["x"] + t["width"]), min(vh, t["y"] + t["height"])
                    if x1 - x0 < 1 or y1 - y0 < 1:
                        continue
                    base = f"{name.removeprefix('edge_').replace('_', '-')}-{slug(t['query'])}"
                    seen[base] = seen.get(base, 0) + 1
                    cid = base if seen[base] == 1 else f"{base}-{seen[base]}"
                    cases.append({
                        "id": "edge-" + cid,
                        "image": path.name,
                        "target": t["query"],
                        "role_hint": None,
                        "box": [round(x0 * dpr), round(y0 * dpr), round((x1 - x0) * dpr), round((y1 - y0) * dpr)],
                        "difficulty": t["diff"],
                        "tags": ["edge"] + t["tags"],
                    })
                print(f"captured {path.name} ({vw * dpr}x{vh * dpr}), {sum(1 for c in cases if c['image'] == path.name)} targets")
                ctx.close()
        browser.close()
    LABELS.write_text(json.dumps({"version": 1, "images": images, "cases": cases}, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"wrote {LABELS} ({len(cases)} cases)")


if __name__ == "__main__":
    main()
