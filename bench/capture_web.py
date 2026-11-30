"""Capture website screenshots for the benchmark and propose labels from the live DOM.

Uses the locally installed Microsoft Edge through Playwright (no browser download), in a
fresh profile: no cookies or sign-ins, and consent banners are never clicked.

    python bench/capture_web.py            # writes test-set/web_*.png and bench/web_cases.json

Boxes come from each element's on-screen bounding rectangle, so they are exact at capture
time. They still need a visual check: pages change, and a matched element can be hidden
behind an overlay. Merge reviewed cases into bench/labels.json.
"""

import json
import sys
from pathlib import Path

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parent.parent
OUT_DIR = ROOT / "test-set"
CASES_OUT = ROOT / "bench" / "web_cases.json"

DESKTOP = {"viewport": {"width": 1440, "height": 900}, "device_scale_factor": 1}
MOBILE = {
    "viewport": {"width": 390, "height": 844},
    "device_scale_factor": 3,
    "is_mobile": True,
    "has_touch": True,
    "user_agent": (
        "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 "
        "(KHTML, like Gecko) Chrome/130.0 Mobile Safari/537.36"
    ),
}

# Each target: (case id suffix, query text an agent would ask for, locator spec, difficulty, tags)
# Locator spec: ("name", accessible text) | ("role", role, name) | ("text", text) | ("css", selector)
# "name" matches visible, unobscured interactive elements by aria-label / text / placeholder / title.
SITES = [
    {
        "name": "web_wikipedia_portal",
        "url": "https://www.wikipedia.org/",
        "profile": DESKTOP,
        "targets": [
            ("search", "Search Wikipedia", ("css", "#searchInput"), "easy", ["text-field"]),
            ("english", "English", ("css", "#js-link-box-en"), "easy", ["link", "distractor:language list"]),
            ("search-button", "Search", ("css", "button.pure-button-primary-progressive"), "medium", ["icon-only", "button"]),
            ("download-app", "Download Wikipedia for Android or iOS", ("text", "Download Wikipedia for Android or iOS"), "medium", ["link", "small-text"]),
        ],
    },
    {
        "name": "web_hackernews",
        "url": "https://news.ycombinator.com/",
        "profile": DESKTOP,
        "targets": [
            ("login", "login", ("role", "link", "login"), "easy", ["link", "small-text"]),
            ("new", "new", ("role", "link", "new"), "medium", ["link", "small-text", "distractor:many short links"]),
            ("submit", "submit", ("role", "link", "submit"), "easy", ["link", "small-text"]),
            ("hide", "hide", ("name", "hide"), "hard", ["link", "small-text", "distractor:one per story"]),
        ],
    },
    {
        "name": "web_python_org",
        "url": "https://www.python.org/",
        "profile": DESKTOP,
        "targets": [
            ("donate", "Donate", ("css", "a.donate-button"), "easy", ["button"]),
            ("go", "GO", ("css", "#submit"), "easy", ["button"]),
            ("downloads", "Downloads", ("css", "#downloads > a"), "medium", ["nav", "distractor:Downloads sections"]),
            ("search-field", "Search", ("css", "#id-search-field"), "medium", ["text-field"]),
        ],
    },
    {
        "name": "web_github_home",
        "url": "https://github.com/",
        "profile": DESKTOP,
        "targets": [
            ("sign-in", "Sign in", ("css", "header a[href^='/login']"), "easy", ["link"]),
            ("sign-up", "Sign up", ("css", "header a[href^='/signup']"), "medium", ["button", "distractor:Sign up for GitHub"]),
        ],
    },
    {
        "name": "web_mdn_home",
        "url": "https://developer.mozilla.org/en-US/",
        "profile": DESKTOP,
        "targets": [
            ("learn", "Learn", ("name", "Learn"), "medium", ["nav", "menu", "dark-theme"]),
            ("tools", "Tools", ("name", "Tools"), "medium", ["nav", "menu", "dark-theme"]),
            ("theme", "Theme", ("name", "Theme"), "medium", ["button", "dark-theme"]),
            ("search", "Search", ("name", "Search"), "hard", ["button", "dark-theme", "distractor:header search icon"]),
            ("blog", "Blog", ("name", "Blog"), "medium", ["nav", "dark-theme", "distractor:Blog card label"]),
        ],
    },
    {
        "name": "web_duckduckgo",
        "url": "https://duckduckgo.com/",
        "profile": DESKTOP,
        "targets": [
            ("search-field", "Search privately", ("name", "Search privately"), "easy", ["text-field", "placeholder"]),
            ("default-search", "Set As Default Search", ("name", "Set As Default Search"), "easy", ["button"]),
            ("download-browser", "Download Browser", ("name", "Download Browser"), "easy", ["button"]),
            ("ask-ai", "Ask AI", ("name", "Ask AI"), "medium", ["toggle", "small-text"]),
            ("ai-settings", "AI Settings", ("name", "AI Settings"), "medium", ["button", "small-text"]),
        ],
    },
    {
        "name": "web_weather_gov",
        "url": "https://www.weather.gov/",
        "profile": DESKTOP,
        "targets": [
            ("go", "Go", ("name", "Go"), "medium", ["button", "small-text"]),
            ("forecast", "FORECAST", ("name", "FORECAST"), "medium", ["nav", "all-caps"]),
            ("safety", "SAFETY", ("name", "SAFETY"), "medium", ["nav", "all-caps"]),
            ("location", "Enter location", ("css", "#inputstring"), "hard", ["text-field", "placeholder"]),
        ],
    },
    {
        "name": "web_archive_org",
        "url": "https://archive.org/",
        "profile": DESKTOP,
        "targets": [
            ("donate", "Donate", ("name", "Donate"), "medium", ["button", "distractor:donate banner"]),
            ("sign-up", "Sign up", ("name", "Sign up"), "medium", ["link", "small-text"]),
            ("log-in", "Log in", ("name", "Log in"), "medium", ["link", "small-text"]),
            ("upload", "Upload", ("name", "Upload files"), "hard", ["icon-only"]),
        ],
    },
    {
        "name": "web_duckduckgo_mobile",
        "url": "https://duckduckgo.com/",
        "profile": MOBILE,
        "targets": [
            ("search-field", "Search privately", ("name", "Search privately"), "medium", ["text-field", "mobile"]),
            ("get-browser", "Get DuckDuckGo Browser", ("name", "Get DuckDuckGo Browser"), "easy", ["button", "mobile", "popup"]),
            ("duck-ai", "Duck.ai", ("name", "Duck.ai"), "hard", ["link", "mobile", "distractor:Duck.ai tab"]),
        ],
    },
    {
        "name": "web_wikipedia_mobile",
        "url": "https://en.m.wikipedia.org/wiki/Main_Page",
        "profile": MOBILE,
        "targets": [
            ("search", "Search Wikipedia", ("css", "#searchIcon, .search-toggle, a[href*='Special:Search']"), "hard", ["icon-only", "mobile"]),
            ("menu", "Open main menu", ("css", "#mw-mf-main-menu-button, .main-menu-button"), "hard", ["icon-only", "mobile", "hamburger"]),
            ("install", "Install", ("name", "Install"), "easy", ["button", "mobile", "banner"]),
        ],
    },
]


def locate(page, spec):
    kind = spec[0]
    if kind == "role":
        return page.get_by_role(spec[1], name=spec[2], exact=True)
    if kind == "text":
        return page.get_by_text(spec[1], exact=True)
    if kind == "placeholder":
        return page.get_by_placeholder(spec[1])
    return page.locator(spec[1])


FIND_BY_NAME_JS = r"""
(name) => {
  const norm = (s) => (s || '').replace(/\s+/g, ' ').trim().toLowerCase();
  const want = norm(name);
  const sel = 'a,button,input,textarea,select,summary,label,[role=button],[role=link],[role=tab],[role=menuitem],[role=switch],[role=searchbox],[role=combobox]';
  const out = [];
  for (const el of document.querySelectorAll(sel)) {
    const cands = [el.getAttribute('aria-label'), el.innerText, el.getAttribute('placeholder'), el.getAttribute('title'), el.value];
    if (!cands.some((c) => norm(c) === want)) continue;
    const r = el.getBoundingClientRect();
    if (r.width < 2 || r.height < 2) continue;
    if (r.right <= 0 || r.bottom <= 0 || r.left >= innerWidth || r.top >= innerHeight) continue;
    const cx = Math.min(innerWidth - 1, Math.max(0, r.left + r.width / 2));
    const cy = Math.min(innerHeight - 1, Math.max(0, r.top + r.height / 2));
    const hit = document.elementFromPoint(cx, cy);
    if (!hit || !(el === hit || el.contains(hit) || hit.contains(el))) continue;
    out.push({ x: r.left, y: r.top, width: r.width, height: r.height });
  }
  return out;
}
"""


def visible_box(locator, vw, vh):
    """First match whose box is on screen; also count on-screen matches."""
    boxes = []
    for i in range(min(locator.count(), 20)):
        el = locator.nth(i)
        try:
            if not el.is_visible():
                continue
            b = el.bounding_box()
        except Exception:
            continue
        if not b or b["width"] < 2 or b["height"] < 2:
            continue
        if b["x"] + b["width"] <= 0 or b["y"] + b["height"] <= 0 or b["x"] >= vw or b["y"] >= vh:
            continue
        boxes.append(b)
    return (boxes[0] if boxes else None), len(boxes)


def main():
    only = set(sys.argv[1:])
    cases, images = [], {}
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True)
        for site in SITES:
            if only and site["name"] not in only:
                continue
            prof = site["profile"]
            ctx = browser.new_context(**prof, locale="en-US", color_scheme="light")
            page = ctx.new_page()
            try:
                page.goto(site["url"], wait_until="networkidle", timeout=45_000)
            except Exception as exc:  # keep going with whatever loaded
                print(f"[warn] {site['name']}: {exc.__class__.__name__}: {exc}".splitlines()[0])
            page.wait_for_timeout(1500)
            vw, vh = prof["viewport"]["width"], prof["viewport"]["height"]
            dpr = prof["device_scale_factor"]
            path = OUT_DIR / f"{site['name']}.png"
            page.screenshot(path=str(path), full_page=False)
            images[path.name] = [vw * dpr, vh * dpr]
            print(f"captured {path.name} ({vw * dpr}x{vh * dpr})")
            for suffix, query, spec, diff, tags in site["targets"]:
                if spec[0] == "name":
                    found = page.evaluate(FIND_BY_NAME_JS, spec[1])
                    box, n = (found[0] if found else None), len(found)
                    # Light-DOM search misses web components; Playwright role locators pierce shadow roots.
                    for role in ("link", "button", "textbox", "searchbox", "tab", "menuitem"):
                        if box is not None:
                            break
                        box, n = visible_box(page.get_by_role(role, name=spec[1], exact=True), vw, vh)
                else:
                    box, n = visible_box(locate(page, spec), vw, vh)
                if box is None:
                    print(f"  [skip] {suffix}: no visible match for {spec}")
                    continue
                x0, y0 = max(0.0, box["x"]), max(0.0, box["y"])
                x1, y1 = min(vw, box["x"] + box["width"]), min(vh, box["y"] + box["height"])
                bbox = [round(x0 * dpr), round(y0 * dpr), round((x1 - x0) * dpr), round((y1 - y0) * dpr)]
                case_tags = ["web"] + list(tags)
                if n > 1:
                    case_tags.append(f"dom-matches:{n}")
                cases.append({
                    "id": f"{site['name'].removeprefix('web_').replace('_', '-')}-{suffix}",
                    "image": path.name,
                    "target": query,
                    "role_hint": None,
                    "box": bbox,
                    "difficulty": diff,
                    "tags": case_tags,
                })
                print(f"  {suffix:<14} {bbox}  matches={n}")
            ctx.close()
        browser.close()
    CASES_OUT.write_text(json.dumps({"images": images, "cases": cases}, indent=2) + "\n")
    print(f"wrote {CASES_OUT} ({len(cases)} cases)")


if __name__ == "__main__":
    main()
