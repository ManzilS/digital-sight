"""Capture multi-frame agent sessions for the incremental (warm-state) benchmark.

Each sequence drives a local page through what an agent session looks like: hovering, ticking a
checkbox, flipping a toggle, typing, opening and closing a dialog, scrolling a list, switching tabs,
toasts, a blinking caret, a clock tick, a spinner, and full page navigations. Every step is
screenshotted to test-set/seq/<name>/NNN.png, and the ground truth for that frame is read from the
DOM: elements marked `data-bench="<query>"` (with optional `data-diff` and `data-tags`, the same
convention as bench/edge/) that are visible in that frame, with boxes from getBoundingClientRect.
An element counts as visible when it is inside the viewport, not hidden by CSS, and actually on top
at its center (so buttons behind a modal's scrim or a sticky header are left out).

    python -E -P bench/capture_sequences.py [--edge-dir bench/edge]   # writes bench/sequences.json

The pages are bench/seq/*.html (self-contained, deterministic: clock, caret and spinner are set by
the driver, not by timers). If bench/edge/forms.html and dark_toolbar.html exist they are driven
too. Uses the locally installed Microsoft Edge through Playwright; nothing goes over the network.
Run the frames with `bench_seq` (see bench/README.md).
"""

import argparse
import json
import shutil
from pathlib import Path

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parent.parent
PAGES = ROOT / "bench" / "seq"
OUT_DIR = ROOT / "test-set" / "seq"
OUT_JSON = ROOT / "bench" / "sequences.json"
DESKTOP = {"viewport": {"width": 1440, "height": 900}, "device_scale_factor": 1}

TARGETS_JS = r"""
() => {
  const vw = innerWidth, vh = innerHeight, out = [];
  for (const el of document.querySelectorAll('[data-bench]')) {
    const r = el.getBoundingClientRect();
    if (r.width < 1 || r.height < 1) continue;
    const cs = getComputedStyle(el);
    if (cs.visibility === 'hidden' || +cs.opacity === 0) continue;
    const x0 = Math.max(0, r.left), y0 = Math.max(0, r.top);
    const x1 = Math.min(vw, r.right), y1 = Math.min(vh, r.bottom);
    if (x1 - x0 < 4 || y1 - y0 < 4) continue;
    // Mostly inside the viewport (a half-scrolled-out row is not a fair target).
    if ((x1 - x0) * (y1 - y0) < 0.6 * r.width * r.height) continue;
    const hit = document.elementFromPoint((x0 + x1) / 2, (y0 + y1) / 2);
    if (!hit || !(hit === el || el.contains(hit) || hit.contains(el))) continue;
    out.push({
      query: el.dataset.bench,
      diff: el.dataset.diff || 'medium',
      tags: (el.dataset.tags || '').split(',').map((t) => t.trim()).filter(Boolean),
      box: [x0, y0, x1 - x0, y1 - y0],
    });
  }
  return out;
}
"""


def slug(s):
    out = "".join(ch.lower() if ch.isascii() and ch.isalnum() else "-" for ch in s)
    while "--" in out:
        out = out.replace("--", "-")
    return out.strip("-") or "x"


class Recorder:
    """Captures frames of one sequence and their ground truth."""

    def __init__(self, page, name, description):
        self.page, self.name, self.description = page, name, description
        self.frames = []
        self.dir = OUT_DIR / name
        if self.dir.exists():
            shutil.rmtree(self.dir)
        self.dir.mkdir(parents=True)

    def snap(self, step):
        page = self.page
        page.wait_for_timeout(60)
        idx = len(self.frames)
        path = self.dir / f"{idx:03d}.png"
        # caret="initial" keeps the text caret (the caret blink is part of what we test).
        page.screenshot(path=str(path), full_page=False, caret="initial", animations="disabled")
        cases, seen = [], {}
        for t in page.evaluate(TARGETS_JS):
            base = f"{self.name}-{slug(t['query'])}"
            seen[base] = seen.get(base, 0) + 1
            cid = base if seen[base] == 1 else f"{base}-{seen[base]}"
            cases.append({
                "id": cid,
                "target": t["query"],
                "box": [round(v) for v in t["box"]],
                "difficulty": t["diff"],
                "tags": ["seq"] + t["tags"],
            })
        self.frames.append({
            "image": f"seq/{self.name}/{path.name}",
            "step": step,
            "cases": cases,
        })

    def result(self):
        return {"name": self.name, "description": self.description, "frames": self.frames}


def goto(page, file, query=""):
    page.goto(file.as_uri() + query)
    page.wait_for_load_state("load")
    page.wait_for_timeout(150)


# ---- sequences -------------------------------------------------------------------------------
# Each takes (page, rec) and calls rec.snap(step) after every action.


def seq_login_flow(page, rec):
    goto(page, PAGES / "login.html")
    rec.snap("open sign-in page")
    page.hover("#signin")
    rec.snap("hover Sign in")
    page.click("#user")
    rec.snap("focus Username (caret)")
    page.keyboard.type("alex")
    rec.snap("type 'alex'")
    page.keyboard.type(".morgan")
    rec.snap("type '.morgan'")
    page.click("#signin")
    page.evaluate("seq.error(true)")
    rec.snap("submit without password: error line")
    page.click("#pass")
    page.keyboard.type("hunter22")
    page.evaluate("seq.error(false)")
    rec.snap("type password (dots), error gone")
    page.click("#keep")
    rec.snap("tick Keep me signed in")
    for deg in (0, 120, 240):
        page.evaluate(f"seq.spinner(true, {deg})")
        rec.snap(f"signing in, spinner {deg} deg")
    goto(page, PAGES / "app.html")
    rec.snap("navigate to inbox (full page change)")


def seq_inbox_idle(page, rec):
    goto(page, PAGES / "app.html")
    page.click("#search")
    rec.snap("inbox, search focused")
    for i in range(1, 9):
        page.evaluate(f"seq.clock('10:41:{7 + i:02d}')")
        page.evaluate(f"seq.caret({'true' if i % 2 == 0 else 'false'})")
        if i >= 4:
            page.evaluate(f"seq.spinner(true, {(i - 4) * 90})")
        rec.snap(f"idle tick {i}: clock, caret {'on' if i % 2 == 0 else 'off'}" + (", spinner" if i >= 4 else ""))


def seq_inbox_select(page, rec):
    goto(page, PAGES / "app.html")
    rec.snap("inbox")
    for i in (0, 3, 6):
        page.hover(f"#row{i}")
        rec.snap(f"hover row {i}")
    page.click("#row3 input")
    rec.snap("tick row 3")
    page.click("#row6 input")
    rec.snap("tick row 6")
    page.hover("text=Archive")
    rec.snap("hover Archive")
    page.click("#selall")
    rec.snap("Select all (every row highlighted)")
    page.evaluate("seq.badge(3)")
    rec.snap("notification badge 2 -> 3")


def seq_inbox_scroll(page, rec):
    goto(page, PAGES / "app.html")
    page.mouse.move(800, 300)
    rec.snap("inbox top")
    for i in range(1, 8):
        page.evaluate("document.getElementById('list').scrollBy(0, 90)")
        rec.snap(f"scroll list +90px ({i})")
    page.evaluate("document.getElementById('list').scrollTo(0, 10000)")
    rec.snap("jump to bottom")
    page.evaluate("document.getElementById('list').scrollTo(0, 0)")
    rec.snap("back to top")


def seq_tab_switch(page, rec):
    goto(page, PAGES / "app.html")
    rec.snap("inbox")
    for t in ("drafts", "sent", "settings", "inbox", "sent"):
        page.click(f"nav button[data-tab={t}]")
        page.mouse.move(700, 880)
        rec.snap(f"switch to {t}")


def seq_compose_modal(page, rec):
    goto(page, PAGES / "app.html")
    rec.snap("inbox")
    page.hover("#compose")
    rec.snap("hover Compose")
    page.click("#compose")
    rec.snap("compose dialog opens over a scrim")
    page.click("#to")
    page.keyboard.type("priya@acme.test")
    rec.snap("type To")
    page.click("#subj")
    page.keyboard.type("Lunch")
    rec.snap("type Subject")
    page.keyboard.type(" on Thursday")
    rec.snap("type more Subject")
    page.click("#body")
    page.keyboard.type("Sounds good, see you at noon.")
    rec.snap("type body")
    page.evaluate("seq.closeModal()")
    page.evaluate("seq.toast('Message sent', 'Undo')")
    page.mouse.move(700, 600)
    rec.snap("send: dialog closes, toast appears")
    page.evaluate("seq.clearToasts()")
    rec.snap("toast gone")
    page.click("#compose")
    rec.snap("reopen dialog (draft kept)")
    page.click(".modal .x")
    rec.snap("close with X")


def seq_settings(page, rec):
    goto(page, PAGES / "app.html")
    page.click("nav button[data-tab=settings]")
    rec.snap("settings")
    page.click("#dname")
    page.keyboard.type("Alex M")
    rec.snap("type display name")
    page.click("#sw-notif")
    rec.snap("notifications toggle off")
    page.click("#previews")
    rec.snap("tick Show message previews")
    page.click("#sw-dark")
    page.mouse.move(700, 880)
    rec.snap("dark mode on (whole theme changes)")
    page.click("text=Save changes")
    page.evaluate("seq.toast('Settings saved', null)")
    rec.snap("save: toast")
    page.evaluate("seq.clearToasts()")
    page.click("#sw-dark")
    page.mouse.move(700, 880)
    rec.snap("dark mode off again")


def seq_search_filter(page, rec):
    goto(page, PAGES / "app.html")
    page.click("#search")
    rec.snap("search focused")
    for ch in "rep":
        page.keyboard.type(ch)
        rec.snap(f"type '{ch}', list filters")
    page.keyboard.type("ort")
    rec.snap("type 'ort'")
    for _ in range(6):
        page.keyboard.press("Backspace")
    rec.snap("delete back to 'r'")
    page.keyboard.press("Backspace")
    rec.snap("clear search")


def seq_docs_reading(page, rec):
    goto(page, PAGES / "docs.html")
    page.mouse.move(1300, 500)
    rec.snap("docs page 1")
    for i in range(1, 6):
        page.mouse.wheel(0, 300)
        page.wait_for_timeout(120)
        rec.snap(f"scroll +300px ({i})")
    page.click("#next")
    page.wait_for_load_state("load")
    page.wait_for_timeout(150)
    page.mouse.move(1300, 500)
    rec.snap("follow Next: page 2 (navigation)")
    page.mouse.wheel(0, 600)
    page.wait_for_timeout(120)
    rec.snap("scroll page 2")
    page.go_back()
    page.wait_for_load_state("load")
    page.wait_for_timeout(150)
    rec.snap("browser back")


def seq_notifications(page, rec):
    goto(page, PAGES / "app.html")
    page.mouse.move(700, 400)
    rec.snap("inbox")
    for i, (text, link) in enumerate([("New mail from Ana Lima", "Open"), ("Build #412 failed", "View log"),
                                      ("Meeting in 5 minutes", "Join")]):
        page.evaluate(f"seq.toast({json.dumps(text)}, {json.dumps(link)})")
        page.evaluate(f"seq.badge({3 + i})")
        rec.snap(f"toast {i + 1} stacks, badge {3 + i}")
    page.evaluate("seq.clearToasts()")
    rec.snap("toasts dismissed")
    page.evaluate("seq.clock('10:42:00')")
    rec.snap("clock minute tick")


def seq_edge_forms(page, rec, edge):
    goto(page, edge / "forms.html")
    rec.snap("forms page")
    page.click("input[data-bench='First name']")
    page.keyboard.type("Alex")
    rec.snap("type first name")
    page.click("input[type=email]")
    page.keyboard.type("alex@acme.test")
    rec.snap("type email")
    page.click("input[type=password]")
    page.keyboard.type("secret")
    rec.snap("type password")
    page.evaluate("document.querySelectorAll('.check input')[1].checked = true")
    rec.snap("tick I agree")
    page.evaluate("document.querySelector('[data-bench=\"Notifications toggle\"]').classList.remove('off')")
    rec.snap("notifications toggle on")
    page.evaluate("document.querySelector('input[type=range]').value = 20")
    rec.snap("volume slider to 20")
    page.hover("text=Create account")
    rec.snap("hover Create account")


def seq_edge_toolbar(page, rec, edge):
    goto(page, edge / "dark_toolbar.html")
    rec.snap("IDE window")
    for q in ("File", "Edit", "Help"):
        page.evaluate(f"document.querySelectorAll('.menubar span').forEach(s => s.style.background = s.textContent === {json.dumps(q)} ? '#3d4045' : '')")
        rec.snap(f"menu hover {q}")
    page.hover("button[data-bench='Save']")
    page.evaluate("document.querySelector('button[data-bench=\"Save\"]').style.background = '#3d4045'")
    rec.snap("hover Save")
    page.evaluate("document.querySelector('button[data-bench=\"Save\"]').style.background = ''")
    page.evaluate("document.querySelector('.status') && (document.querySelector('.status').firstElementChild.textContent = 'Saved 1 file')")
    rec.snap("status bar text changes")


SEQUENCES = [
    ("login_flow", "Sign-in form: hover, type, error line, password, checkbox, spinner, navigate to the app", seq_login_flow),
    ("inbox_idle", "Nothing happens but a clock tick, a blinking caret and a spinner", seq_inbox_idle),
    ("inbox_select", "Hover rows, tick checkboxes, hover a button, select all, badge count", seq_inbox_select),
    ("inbox_scroll", "Scroll a message list in 90 px steps, jump to the bottom and back", seq_inbox_scroll),
    ("tab_switch", "Switch sidebar tabs: the main pane changes completely each frame", seq_tab_switch),
    ("compose_modal", "Open a compose dialog, type into it, send, toast, reopen, close", seq_compose_modal),
    ("settings", "Type a name, flip toggles, tick a checkbox, dark theme on and off", seq_settings),
    ("search_filter", "Type into search; the list filters live; clear", seq_search_filter),
    ("docs_reading", "Scroll a docs page, follow Next (navigation), go back", seq_docs_reading),
    ("notifications", "Toasts stack up, badge increments, dismiss, clock tick", seq_notifications),
]
EDGE_SEQUENCES = [
    ("edge_forms", "bench/edge forms page: type into fields, tick, toggle, slider, hover", seq_edge_forms, "forms.html"),
    ("edge_toolbar", "bench/edge dark IDE: menu hover highlights, toolbar hover, status bar", seq_edge_toolbar, "dark_toolbar.html"),
]


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--edge-dir", default=str(ROOT / "bench" / "edge"), help="where the bench/edge pages are")
    ap.add_argument("--only", help="capture only sequences whose name contains this")
    args = ap.parse_args()
    edge = Path(args.edge_dir)

    out = []
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True)

        def run(name, desc, fn, *extra):
            ctx = browser.new_context(**DESKTOP, locale="en-US")
            page = ctx.new_page()
            rec = Recorder(page, name, desc)
            fn(page, rec, *extra)
            ctx.close()
            n = sum(len(f["cases"]) for f in rec.frames)
            print(f"{name:16} {len(rec.frames):3} frames {n:4} cases")
            out.append(rec.result())

        for name, desc, fn in SEQUENCES:
            if not args.only or args.only in name:
                run(name, desc, fn)
        for name, desc, fn, page_file in EDGE_SEQUENCES:
            if args.only and args.only not in name:
                continue
            if (edge / page_file).exists():
                run(name, desc, fn, edge)
            else:
                print(f"{name:16} skipped ({edge / page_file} not found)")
        browser.close()

    doc = {
        "version": 1,
        "viewport": [DESKTOP["viewport"]["width"], DESKTOP["viewport"]["height"]],
        "sequences": out,
    }
    OUT_JSON.write_text(json.dumps(doc, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    frames = sum(len(s["frames"]) for s in out)
    cases = sum(len(f["cases"]) for s in out for f in s["frames"])
    print(f"wrote {OUT_JSON} ({len(out)} sequences, {frames} frames, {cases} cases)")


if __name__ == "__main__":
    main()
