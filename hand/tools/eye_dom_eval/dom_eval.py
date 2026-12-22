"""Score the eye against the page's own DOM, with no language model and no desktop.

Pages are rendered in a headless browser to a lossless PNG. The DOM says which controls are on
screen, their names and whether they are on; the eye sees only the picture. For every visible
control this reports: found (an element of the eye covers it), named (its label is right) and
state (checked / selected is right).

    python hand/tools/eye_dom_eval/dom_eval.py --seeds 1-5            # the tuning variants
    python hand/tools/eye_dom_eval/dom_eval.py --seeds 101-120        # unseen variants
    python hand/tools/eye_dom_eval/dom_eval.py --urls urls.txt        # public pages
    python hand/tools/eye_dom_eval/dom_eval.py --seeds 1-5 --walk 8   # and 8 states after clicks

`--walk N` uses each page N times (ticks boxes, fills fields, opens messages; the same choices
every run) and scores every state it reaches, because most of a task happens after the first
screen. On public pages it only works controls that stay on the page and send nothing.

Set EYE_EXE to test another build of sight-server.
"""
from __future__ import annotations

import argparse
import collections
import difflib
import hashlib
import json
import os
import pathlib
import random
import re
import subprocess
import sys
import time
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "hand" / "tools" / "assistant_bench"))
PORT = os.environ.get("EVAL_PORT", "48795")
TOKEN = "dom-eval"
VIEW = {"width": 1164, "height": 767}  # the page area of the desktop benchmark's window

# Runs in the page. A control counts when its centre is what a click there would hit.
JS = r"""
() => {
  const out = [];
  const sel = 'button,a[href],input:not([type=hidden]),select,textarea,[role=button],[role=checkbox],[role=radio],[role=switch],[role=tab],[role=option],[role=menuitem],[contenteditable=true]';
  const txt = (s) => (s || '').replace(/\s+/g, ' ').trim();
  for (const el of document.querySelectorAll(sel)) {
    let r = el.getBoundingClientRect();
    const type = (el.getAttribute('type') || '').toLowerCase();
    const lab = el.labels && el.labels[0];
    let box = el;
    if (lab && ['checkbox', 'radio'].includes(type) && (r.width < 6 || getComputedStyle(el).opacity === '0')) {
      box = lab.querySelector('span,i,div') || lab; r = box.getBoundingClientRect();
    }
    if (r.width < 6 || r.height < 6) continue;
    const cx = r.x + r.width / 2, cy = r.y + r.height / 2;
    if (cx < 0 || cy < 0 || cx >= innerWidth || cy >= innerHeight) continue;
    if (r.bottom > innerHeight + 2 || r.right > innerWidth + 2 || r.y < -2) continue;
    const st = getComputedStyle(box);
    if (st.visibility === 'hidden' || +st.opacity < 0.1) continue;
    const hit = document.elementFromPoint(cx, cy);
    if (!hit || !(box.contains(hit) || hit.contains(box) || (lab && lab.contains(hit)))) continue;
    const role = el.getAttribute('role');
    let kind = el.tagName === 'SELECT' ? 'select' : el.tagName === 'TEXTAREA' || el.isContentEditable ? 'text'
      : el.tagName === 'INPUT' ? (['checkbox', 'radio'].includes(type) ? type : ['submit', 'button', 'reset', 'image'].includes(type) ? 'button' : 'text')
      : role === 'switch' ? 'switch' : role === 'checkbox' ? 'checkbox' : role === 'radio' ? 'radio' : el.tagName === 'A' ? 'link' : 'button';
    const byId = txt((el.getAttribute('aria-labelledby') || '').split(' ').map((i) => (document.getElementById(i) || {}).innerText || '').join(' '));
    const shown = kind === 'select' ? txt(el.options[el.selectedIndex] && el.options[el.selectedIndex].text)
      : kind === 'text' ? txt(el.value || el.placeholder || (el.isContentEditable ? el.innerText : ''))
      : el.tagName === 'INPUT' && kind === 'button' ? txt(el.value) : txt(el.innerText);
    const names = [shown, txt(lab && lab.innerText), byId, txt(el.getAttribute('aria-label')), txt(el.title)].filter(Boolean);
    let on = null;
    if (['checkbox', 'radio'].includes(kind) && el.tagName === 'INPUT') on = el.checked;
    for (const a of ['aria-checked', 'aria-pressed', 'aria-selected']) {
      const v = el.getAttribute(a); if (v === 'true' || v === 'false') on = v === 'true';
    }
    // Clicking its <label> works a checkbox or radio, so a click there counts too.
    let area = null;
    if (lab && ['checkbox', 'radio'].includes(type)) {
      const l = lab.getBoundingClientRect(), o = el.getBoundingClientRect();
      const x0 = Math.min(l.x, r.x, o.x), y0 = Math.min(l.y, r.y, o.y);
      area = [x0, y0, Math.max(l.right, r.right, o.right), Math.max(l.bottom, r.bottom, o.bottom)];
    }
    out.push({area, kind, names, shown, on, x: r.x, y: r.y, width: r.width, height: r.height,
              disabled: !!el.disabled});
  }
  return out;
}
"""


# What a walk may use. On the bench pages: anything, list rows included. On public pages: only
# controls that change the page in place, never a link, a submit or a plain button.
WALK_JS = r"""
(open) => {
  const sel = open ? 'input[type=checkbox],input[type=radio],[role=tab],[role=radio],[role=checkbox],[role=switch],button[aria-expanded],summary'
    : 'button,input,textarea,select,[role=button],[role=switch],[role=checkbox],[role=radio],.item,.opt,.chip,tr[onclick]';
  document.querySelectorAll('[data-walk]').forEach((e) => e.removeAttribute('data-walk'));
  let n = 0;
  for (const el of document.querySelectorAll(sel)) {
    const r = el.getBoundingClientRect();
    if (el.disabled || r.width < 6 || r.height < 6 || r.y < 0 || r.bottom > innerHeight || r.x < 0 || r.right > innerWidth) continue;
    const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
    if (!hit || !(el.contains(hit) || hit.contains(el))) continue;
    el.setAttribute('data-walk', n++);
  }
  return n;
}
"""


def walk(page, name: str, steps: int, public: bool):
    """Use the page `steps` times and yield after each change. The choices depend only on `name`."""
    rng = random.Random(name)
    seen = {hashlib.md5(page.screenshot()).hexdigest()}
    for _ in range(steps * 4):
        if len(seen) > steps:
            return
        n = page.evaluate(WALK_JS, public)
        if not n:
            return
        el = page.locator(f'[data-walk="{rng.randrange(n)}"]')
        try:
            tag, typ = el.evaluate("e => [e.tagName, e.type || '']")
            if tag == "SELECT":
                count = el.locator("option").count()
                el.select_option(index=rng.randrange(count))
            elif tag == "TEXTAREA" or (tag == "INPUT" and typ in ("text", "email", "tel", "search", "")):
                # An order number asked for on this page set is one the page itself knows.
                order = page.evaluate("() => { try { return Object.keys(ORDERS)[0] } catch (e) { return null } }")
                el.fill(order or rng.choice(["Jordan Lee", "May 14", "Back on Monday, thanks"]), timeout=1500)
            else:
                el.click(timeout=1500)
        except Exception:  # covered or gone: pick another
            continue
        page.wait_for_timeout(350)
        key = hashlib.md5(page.screenshot()).hexdigest()
        if key not in seen:
            seen.add(key)
            yield len(seen) - 1


def http(method: str, path: str, data: bytes | None = None, ctype: str = "application/json"):
    req = urllib.request.Request(f"http://127.0.0.1:{PORT}{path}", data=data, method=method)
    req.add_header("Authorization", f"Bearer {TOKEN}")
    if data is not None:
        req.add_header("Content-Type", ctype)
    with urllib.request.urlopen(req, timeout=90) as f:
        body = f.read()
    return json.loads(body) if body else None


def start_eye() -> subprocess.Popen:
    exe = os.environ.get("EYE_EXE") or str(ROOT / "eye" / "target" / "release" / "sight-server.exe")
    env = {**os.environ, "SIGHT_PORT": PORT, "SIGHT_TOKEN": TOKEN}
    env.setdefault("SIGHT_MODELS_DIR", str(ROOT / "eye" / "models"))
    proc = subprocess.Popen([exe], cwd=ROOT / "eye", env=env,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for _ in range(120):
        try:
            http("GET", "/health")
            return proc
        except OSError:
            time.sleep(0.5)
    proc.terminate()
    raise RuntimeError("the eye did not start")


_live: dict = {}


def look(png: bytes, live: str | None = None) -> list[dict]:
    """What the eye sees. With `live`, pictures of the same name go through one session one after
    another, as in a real run, where the eye re-reads only what changed."""
    if live is None or _live.get("name") != live:
        if _live:
            http("DELETE", f"/sessions/{_live.pop('sid')}")
            _live.clear()
        sid = http("POST", "/sessions", b'{"mode":"push"}')["id"]
        if live is not None:
            _live.update(name=live, sid=sid)
    else:
        sid = _live["sid"]
    http("POST", f"/sessions/{sid}/frame", png, "image/png")
    time.sleep(0.3)
    obs = http("GET", f"/sessions/{sid}/observe")
    if live is None:
        http("DELETE", f"/sessions/{sid}")
    return obs["elements"]


def walk_order(name: str) -> tuple[str, int]:
    base, _, k = name.partition("_w")
    return (base, int(k)) if k.isdigit() else (name, 0)


def squash(s: str | None) -> str:
    return re.sub(r"[^a-z0-9+\-]", "", (s or "").lower()).strip("-") or (s or "").strip()


def name_ok(label: str | None, names: list[str]) -> bool:
    """Right when it reads as one of the names, small OCR slips allowed but never in a number."""
    got = squash(label)
    for n in names:
        want = squash(n)
        if not want or not got:
            continue
        if got == want:
            return True
        # The whole name inside a longer line ("3. Linux on Apple Silicon (site.org)") is usable:
        # a click there is already known to land on this control.
        if len(want) >= 4 and want in got:
            return True
        if re.sub(r"\D", "", got) != re.sub(r"\D", "", want):
            continue
        if len(want) >= 4 and difflib.SequenceMatcher(None, got, want).ratio() >= 0.8:
            return True
    return False


def score(controls: list[dict], els: list[dict]) -> list[dict]:
    rows = []
    for c in controls:
        cx, cy = c["x"] + c["width"] / 2, c["y"] + c["height"] / 2
        best, best_iou = None, 0.0
        x0, y0, x1, y1 = c.get("area") or (c["x"], c["y"], c["x"] + c["width"], c["y"] + c["height"])
        for e in els:
            b = e["bounds"]
            ix = min(b["x"] + b["width"], c["x"] + c["width"]) - max(b["x"], c["x"])
            iy = min(b["y"] + b["height"], c["y"] + c["height"]) - max(b["y"], c["y"])
            inter = max(ix, 0) * max(iy, 0)
            iou = inter / (b["width"] * b["height"] + c["width"] * c["height"] - inter)
            # The click the hand would make on this element must land on the control.
            sp = e.get("safe_point") or {"x": b["x"] + b["width"] / 2, "y": b["y"] + b["height"] / 2}
            hits = x0 <= sp["x"] <= x1 and y0 <= sp["y"] <= y1
            named = name_ok(e.get("label"), c["names"])
            # The control itself (a Radio) before plain text that shares its name.
            typed = c["kind"] in ("checkbox", "radio", "switch") and e["role"] in ("Checkbox", "Radio", "Toggle")
            rank = iou + (0.5 if hits else 0) + (0.5 if named else 0) + (0.5 if typed else 0)
            if hits and rank > best_iou:
                best, best_iou = e, rank
        got_on = ((best or {}).get("state") or {}).get("checked")
        rows.append({
            "kind": c["kind"], "want": c["names"][:2], "on": c["on"], "at": [round(cx), round(cy)],
            "found": best is not None,
            "named": None if not c["names"] else bool(best and name_ok(best.get("label"), c["names"])),
            "state": None if c["on"] is None or best is None else bool(got_on) == c["on"],
            "got": best and [best["role"], best.get("label"), got_on],
        })
    return rows


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--seeds", default="1-5")
    ap.add_argument("--pages", default="", help="Only pages whose name contains this")
    ap.add_argument("--urls", help="File of public URLs, one per line, instead of the bench pages")
    ap.add_argument("--out", help="Folder for the PNGs and rows.json")
    ap.add_argument("--replay", help="Score saved pages (an earlier --out folder) again, so two builds see the same pixels")
    ap.add_argument("--walk", type=int, default=0, help="Also score this many states per page, reached by using it")
    ap.add_argument("--live", action="store_true",
                    help="Send each page's states through one session, so later ones are read incrementally as in a real run")
    ap.add_argument("--quiet", action="store_true", help="Totals only")
    args = ap.parse_args()
    from playwright.sync_api import sync_playwright

    server = None
    if args.urls:
        lines = [u.strip() for u in pathlib.Path(args.urls).read_text(encoding="utf-8").splitlines()]
        todo = [(re.sub(r"\W+", "_", u.split("//")[-1])[:60], u, u) for u in lines if u and not u.startswith("#")]
    else:
        import bench
        server = bench.PageServer(bench.PAGES_DIR)
        base = getattr(server, "base", None) or getattr(server, "url", None) or f"http://127.0.0.1:{server.port}"
        lo, _, hi = args.seeds.partition("-")
        names = sorted(p.stem for p in bench.PAGES_DIR.glob("*.html") if args.pages in p.stem)
        todo = [(f"{n}_{s}", n, f"{base}/{n}.html?seed={s}")
                for n in names for s in range(int(lo), int(hi or lo) + 1)]
    out = pathlib.Path(args.out) if args.out else None
    if out:
        out.mkdir(parents=True, exist_ok=True)
    eye = start_eye()
    all_rows: list[dict] = []
    if args.replay:
        t0 = time.time()
        for f in sorted(pathlib.Path(args.replay).glob("*.controls.json"),
                        key=lambda f: walk_order(f.name[: -len(".controls.json")])):
            d = json.loads(f.read_text(encoding="utf-8"))
            name = f.name[: -len(".controls.json")]
            rows = score(d["controls"], look((f.parent / f"{name}.png").read_bytes(),
                                                walk_order(name)[0] if args.live else None))
            for r in rows:
                r.update(page=name, group=d["group"])
            all_rows += rows
        print(f"{time.time() - t0:.0f} s")
        todo = []
    try:
        with sync_playwright() as pw:
            browser = pw.firefox.launch() if os.environ.get("EVAL_BROWSER") == "firefox" else pw.chromium.launch()
            page = browser.new_page(viewport=VIEW)
            for name, group, url in todo:
                try:
                    page.goto(url, wait_until="load", timeout=30000)
                    page.wait_for_timeout(2500 if args.urls else 250)
                    controls, png = page.evaluate(JS), page.screenshot()
                except Exception as exc:  # one public page failing must not end the run
                    print(f"skip {name}: {str(exc).splitlines()[0]}")
                    continue
                shots = [(name, controls, png)]
                if args.walk:
                    try:
                        for k in walk(page, name, args.walk, bool(args.urls)):
                            shots.append((f"{name}_w{k}", page.evaluate(JS), page.screenshot()))
                    except Exception as exc:
                        print(f"walk {name} stopped: {str(exc).splitlines()[0]}")
                for shot, controls, png in shots:
                    rows = score(controls, look(png, name if args.live else None))
                    for r in rows:
                        r.update(page=shot, group=group)
                    all_rows += rows
                    if out:
                        (out / f"{shot}.png").write_bytes(png)
                        (out / f"{shot}.controls.json").write_text(json.dumps({"group": group, "controls": controls}), encoding="utf-8")
            browser.close()
    finally:
        eye.terminate()
    if out:
        (out / "rows.json").write_text(json.dumps(all_rows, indent=1), encoding="utf-8")

    def pct(rows: list[dict], key: str) -> str:
        vals = [r[key] for r in rows if r[key] is not None]
        return f"{sum(vals)}/{len(vals)} {100 * sum(vals) / len(vals):.1f}%" if vals else "-"

    if not args.quiet:
        for r in all_rows:
            bad = [k for k in ("found", "named", "state") if r[k] is False]
            if bad:
                print(f"{r['page']:<24}{bad[0]:<6}{r['kind']:<9}{r['want']} on={r['on']} at={r['at']} got={r['got']}")
    for key in ("group", "kind"):
        print(f"\n{key:<34}{'found':<20}{'named':<20}{'state'}")
        by = collections.defaultdict(list)
        for r in all_rows:
            by[r[key]].append(r)
        for k in sorted(by):
            print(f"{k[:32]:<34}{pct(by[k], 'found'):<20}{pct(by[k], 'named'):<20}{pct(by[k], 'state')}")
    print(f"{'ALL':<34}{pct(all_rows, 'found'):<20}{pct(all_rows, 'named'):<20}{pct(all_rows, 'state')}")


if __name__ == "__main__":
    main()
