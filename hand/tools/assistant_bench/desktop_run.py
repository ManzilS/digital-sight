"""Run one assistant-benchmark trial on the real Windows desktop, in a visible Firefox window.

The headless mode (``web_bench.run_task_playwright``) renders the app in an invisible browser
and only simulates input. This mode does what a person would see: a fresh Firefox with an
empty, throwaway profile opens the app on the primary monitor, the eye captures that window,
and the hand moves the real mouse and types on the real keyboard (win32 backend, guarded
gates, and only while the Firefox window is in front).

For every step it saves what the eye captured (``frames/<model>/<task>_t<trial>_s<step>.jpg``)
and the element list the model was shown (``..._s<step>.txt``), so a failure can be traced to
perception, the model's choice, or the input.

Results are not comparable with headless runs: the browser chrome (tabs, address bar) is on
screen, and input timing is real. The leaderboard keeps the two modes apart.
"""

from __future__ import annotations

import ctypes
import os
import pathlib
import re
import shutil
import sqlite3
import subprocess
import tempfile
import time
import urllib.request
from ctypes import wintypes

import pause_key

FIREFOX_CANDIDATES = (
    r"C:\Program Files\Mozilla Firefox\firefox.exe",
    r"C:\Program Files (x86)\Mozilla Firefox\firefox.exe",
    os.path.expandvars(r"%LOCALAPPDATA%\Mozilla Firefox\firefox.exe"),  # installed for one user only
)

# A clean, quiet profile: no welcome pages, default-browser prompts, telemetry, restore
# prompts or side panels that would put extra things on screen.
USER_JS = """
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.aboutwelcome.enabled", false);
user_pref("trailhead.firstrun.didSeeAboutWelcome", true);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("startup.homepage_welcome_url", "");
user_pref("startup.homepage_welcome_url.additional", "");
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("datareporting.policy.dataSubmissionPolicyBypassNotification", true);
user_pref("termsofuse.bypassNotification", true);
user_pref("browser.preonboarding.enabled", false);
user_pref("datareporting.policy.firstRunURL", "");
user_pref("datareporting.healthreport.uploadEnabled", false);
user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);
user_pref("toolkit.telemetry.enabled", false);
user_pref("app.update.auto", false);
user_pref("app.update.enabled", false);
user_pref("browser.sessionstore.resume_from_crash", false);
user_pref("xpinstall.enabled", false);
user_pref("permissions.default.desktop-notification", 2);
user_pref("permissions.default.geo", 2);
user_pref("browser.tabs.warnOnClose", false);
user_pref("browser.warnOnQuit", false);
user_pref("browser.uitour.enabled", false);
user_pref("browser.translations.automaticallyPopup", false);
user_pref("browser.translations.enable", false);
user_pref("browser.ml.chat.enabled", false);
user_pref("browser.newtabpage.enabled", false);
user_pref("browser.download.panel.shown", true);
user_pref("signon.rememberSignons", false);
user_pref("browser.formfill.enable", false);
user_pref("extensions.formautofill.addresses.enabled", false);
user_pref("extensions.formautofill.creditCards.enabled", false);
user_pref("browser.contentblocking.introCount", 99);
user_pref("browser.messaging-system.whatsNewPanel.enabled", false);
user_pref("browser.newtabpage.activity-stream.asrouter.userprefs.cfr.addons", false);
user_pref("browser.newtabpage.activity-stream.asrouter.userprefs.cfr.features", false);
"""

user32 = ctypes.WinDLL("user32", use_last_error=True)
user32.GetWindowThreadProcessId.restype = wintypes.DWORD
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]


def find_firefox() -> str:
    for p in FIREFOX_CANDIDATES:
        if pathlib.Path(p).exists():
            return p
    return shutil.which("firefox") or "firefox"


def _firefox_windows() -> dict[int, str]:
    """Visible top-level windows whose title ends like Firefox's, hwnd -> title."""
    found: dict[int, str] = {}
    proc_t = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)

    def cb(hwnd, _):
        if user32.IsWindowVisible(hwnd):
            n = user32.GetWindowTextLengthW(hwnd)
            if n > 0:
                buf = ctypes.create_unicode_buffer(n + 1)
                user32.GetWindowTextW(hwnd, buf, n + 1)
                if "mozilla firefox" in buf.value.lower():
                    found[int(hwnd)] = buf.value
        return True

    user32.EnumWindows(proc_t(cb), 0)
    return found


def window_title(hwnd: int) -> str:
    n = user32.GetWindowTextLengthW(hwnd)
    buf = ctypes.create_unicode_buffer(n + 1)
    user32.GetWindowTextW(hwnd, buf, n + 1)
    return buf.value


def front_window() -> int:
    user32.GetForegroundWindow.restype = wintypes.HWND
    return user32.GetForegroundWindow() or 0


def window_pid(hwnd: int) -> int:
    pid = wintypes.DWORD(0)
    user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    return int(pid.value)


def open_firefox(url: str) -> tuple[subprocess.Popen, str, int]:
    """Start Firefox on `url`, up to twice more if no page came: 3 of 65 trials of the run of
    2026-12-23 were lost to a Firefox that never opened, which says nothing about the agent."""
    for _ in range(2):
        try:
            return _open_firefox(url)
        except RuntimeError:
            time.sleep(30)  # loc.gov answered "Service Unavailable", four times within two minutes
    return _open_firefox(url)


def _open_firefox(url: str) -> tuple[subprocess.Popen, str, int]:
    """Start a separate Firefox with a new empty profile; return (proc, profile_dir, hwnd).

    Any Firefox the user already has open is left alone: -no-remote makes a separate
    instance, and the window is the one that wasn't there before.
    """
    profile = tempfile.mkdtemp(prefix="sight_assistant_ff_")
    pathlib.Path(profile, "user.js").write_text(USER_JS, encoding="utf-8")
    before = set(_firefox_windows())
    proc = subprocess.Popen(
        [find_firefox(), "-no-remote", "-profile", profile, "-new-window", url],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    hwnd = 0
    deadline = time.time() + 30
    while time.time() < deadline and not hwnd:
        time.sleep(0.4)
        for h, title in _firefox_windows().items():
            if h not in before and not title.lower().startswith("new tab") and (not title.lower().startswith("mozilla firefox")
                                    or time.time() > deadline - 12 and runs_profile(window_pid(h), profile)):
                hwnd = h  # has a page title, so the app finished loading; some pages never get one (httpbin.org)
                break
    if not hwnd:
        # a page without a title (a site that is down): its window belongs to another process than the one
        # started, and four of them stayed open
        ours = [h for h in _firefox_windows() if h not in before and runs_profile(window_pid(h), profile)]
        close_firefox(proc, profile, ours[0] if ours else 0)
        raise RuntimeError("the Firefox benchmark window did not appear within 30 s")
    time.sleep(0.8)
    if not page_opened(hwnd, profile):
        # seven of 90 starts on 2026-12-29 stood on an empty new tab, without the address they were given
        print(f"    [start] no page, the window says {window_title(hwnd)!r}", flush=True)
        close_firefox(proc, profile, hwnd)
        raise RuntimeError("Firefox opened an empty tab and not the page")
    return proc, profile, hwnd


def page_opened(hwnd: int, profile: str, limit: float = 8.0) -> bool:
    """The window shows a page and not an empty tab. A page without a title is known by the browser's history,
    which is written a moment later."""
    end = time.time() + limit
    while True:
        title = window_title(hwnd).lower()
        if not title.startswith(("new tab", "mozilla firefox")):
            return True
        if not title.startswith("new tab") and last_address(profile).startswith("http"):
            return True
        if time.time() >= end:
            return False
        time.sleep(0.5)


def runs_profile(pid: int, profile: str) -> bool:
    """This Firefox was started by this trial: its command line has the trial's own profile folder."""
    out = subprocess.run(["powershell", "-NoProfile", "-Command",
                          f"(Get-CimInstance Win32_Process -Filter 'ProcessId={int(pid)}').CommandLine"],
                         capture_output=True, text=True, timeout=30).stdout
    return pathlib.Path(profile).name in out


def browser_gone(proc: subprocess.Popen, profile: str, hwnd: int) -> dict | None:
    """What is left of a Firefox whose window closed in the middle of a trial; None while it is there."""
    if user32.IsWindow(wintypes.HWND(hwnd)):
        return None
    return {"exit_code": proc.poll(),
            "other_windows": [t for h, t in _firefox_windows().items() if runs_profile(window_pid(h), profile)],
            "crash_reports": [p.name for p in pathlib.Path(profile, "minidumps").glob("*.dmp")]}


def close_firefox(proc: subprocess.Popen, profile: str, hwnd: int) -> None:
    """Close only the Firefox this trial started (its process tree), then remove its profile."""
    pid = window_pid(hwnd) if hwnd else 0
    for p in {pid, proc.pid} - {0}:
        subprocess.run(["taskkill", "/PID", str(p), "/T", "/F"], capture_output=True, timeout=15)
    try:
        proc.wait(timeout=5)
    except Exception:
        pass
    time.sleep(0.8)
    shutil.rmtree(profile, ignore_errors=True)  # only the throwaway profile this trial made


# Firefox's own controls (tab strip, address bar, bookmarks bar) end this far below the top of
# the fresh-profile window. The tasks never need them, and clicking them broke trials: the "+"
# (read as "Add") opened a blank tab that the window gate then refused for the rest of
# calendar t2, and "Refresh" reloaded Mail and lost its state in mail_archive_promo t1/t4
# (run 2026-12-22_0510).
BROWSER_CHROME_H = 108


def drop_browser_chrome(obs: dict, top: float = BROWSER_CHROME_H) -> dict:
    """The observation without elements whose centre sits in the browser's own controls."""
    els = [e for e in obs.get("elements", [])
           if (e.get("bounds") or {}).get("y", 0) + (e.get("bounds") or {}).get("height", 0) / 2 >= top]
    return {**obs, "elements": els}


# Every page of a real site has its own title, so the hand's window guard goes by the browser's
# name there. `require_front` checks before each step that it is this trial's own Firefox.
LIVE_WINDOW = "Mozilla Firefox"
# A real page starts right under the address bar: the menu of Hacker News (new, ask, show) ends
# above BROWSER_CHROME_H and was never shown to the model.
LIVE_CHROME_H = 84


def name_corner_menu(obs: dict) -> dict:
    """A button without a readable name in an upper corner of a site is mostly its menu. Unnamed buttons are left out
    of the list, so "Menu" beside its three lines was never offered (crossref.org)."""
    els = obs.get("elements") or []
    if any(re.match(r"\W*menu\b", e.get("label") or "", re.I) and e["bounds"]["y"] <= 175 for e in els):
        return obs

    def corner(e: dict) -> bool:
        b = e["bounds"]
        x, y = b["x"] + b["width"] / 2, b["y"] + b["height"] / 2
        return (e.get("role") == "Button" and not (e.get("label") or "").strip() and 90 <= y <= 175 and (x <= 110 or x >= 1070)
                and 30 <= b["width"] <= 140 and 20 <= b["height"] <= 75
                and not any((o.get("label") or "").strip() and b["x"] <= o["bounds"]["x"] + o["bounds"]["width"] / 2
                            <= b["x"] + b["width"] and b["y"] <= o["bounds"]["y"] + o["bounds"]["height"] / 2
                            <= b["y"] + b["height"] for o in els))

    hits = [e for e in els if corner(e)]
    if len(hits) != 1:
        return obs
    # by its place, as the name is a guess that the hand must not check
    return {**obs, "elements": [{**e, "label": "Menu", "_synthetic": True} if e is hits[0] else e for e in els]}


def look_at(rig) -> dict:
    obs = rig.observe()
    if getattr(rig, "chrome_h", 0) != LIVE_CHROME_H:
        return drop_browser_chrome(obs)
    return {**name_corner_menu(drop_status_bubble(drop_browser_chrome(obs, LIVE_CHROME_H))), "address": address_of(obs),
            "address_parts": [e for e in obs.get("elements", []) if 40 <= e["bounds"]["y"] + e["bounds"]["height"] / 2 <= 90
                              and 200 <= e["bounds"]["x"] <= 850]}


def address_of(obs: dict) -> str:
    """The address bar as the eye reads it: what a person looks at to know where they are. Many sites
    keep one title for all their pages (git-scm.com, xkcd.com)."""
    parts = [e for e in obs.get("elements", [])
             if 46 <= e["bounds"]["y"] + e["bounds"]["height"] / 2 <= 84 and 225 <= e["bounds"]["x"] <= 800
             and re.search(r"\w", e.get("label") or "")
             # the sign before the address can take the address as its name (fsf.org)
             and (e.get("role") in ("TextLabel", "TextBox", "Button", "Link")
                  or e.get("role") == "Icon" and re.match(r"(https?://)?[\w-]+(\.[\w-]+)+", e["label"].strip()))]
    text, end = "", 0.0
    for e in sorted(parts, key=lambda e: (e["bounds"]["x"], -e["bounds"]["width"])):
        words, b = e["label"].strip(), e["bounds"]
        if text and b["x"] < end - 4 and words.replace(" ", "").lower() in text.replace(" ", "").lower():
            # "Top" was read once more on its own: "Winter Top" was called "WinterTopTop", and Kimi mended the address for ten steps while the
            # right product stood on the page (automationexercise.com, 27 screens)
            continue
        if text or re.match(r"(https?://)?[\w-]+(\.[\w-]+)+", words):
            text, end = text + words, max(end, b["x"] + b["width"])
    if not text:
        # 165 of 4849 steps had no address though the eye had read it: under the name of the switch or list
        # beside it, in a box that began at the edge of the window, or with the sign before it as "O" or "Q"
        whole = [m[1] for e in obs.get("elements", [])
                 for b in [e["bounds"]] if 38 <= b["y"] <= 68 <= b["y"] + b["height"] + 2 and b["height"] <= 70 and b["x"] <= 930
                 for m in [re.match(r"\W*(?:\w\s+)?((?:https?://)?[\w-]+(?:\.[\w-]+)*\.[a-z]{2,}(?::\d+)?(?:[/?#]\S*)?)\s*$",
                                    e.get("label") or "")] if m]
        text = max(whole, key=len, default="")
    head, mark, asked = text.partition("?")
    asked = re.sub(r"(?<=[^\W\d_]) +(?=[^\W\d_])", "+", asked)  # the words of a search: Firefox shows "search=Winter Top"
    return re.sub(r"^https?://", "", (head + mark + asked).replace(" ", "")).rstrip(".#/")  # "go.dev/#" and "go.dev/" are go.dev


def drop_status_bubble(obs: dict) -> dict:
    """Without the address Firefox shows in the lower left corner for the link under the mouse:
    it was clicked as if it were that link (inkscape.org, five times)."""
    def bubble(e: dict) -> bool:
        b = e["bounds"]
        return (b["x"] <= 14 and b["y"] >= 826 and b["height"] <= 26
                and bool(re.match(r"\W*(https?:|[\w-]+(\.[\w-]+)+)", e.get("label") or "")))
    return {**obs, "elements": [e for e in obs["elements"] if not bubble(e)]}


def shown_link(obs: dict) -> str:
    """The address Firefox shows in the lower left corner, of the link under the mouse or in focus."""
    return next((" ".join(e["label"].split()) for e in obs["elements"]
                 if e["bounds"]["x"] <= 14 and e["bounds"]["y"] >= 826 and e["bounds"]["height"] <= 26
                 and re.match(r"\W*(https?:|[\w-]+(\.[\w-]+)+)", e.get("label") or "")), "")


# Names that Firefox's own controls have too. A popup came over loc.gov as "Menu" was clicked; the hand looked for the
# name again and opened Firefox's menu, with "Exit" and "Passwords" in it.
_BROWSER_HAS_IT = re.compile(r"\W*(menu|open (application )?menu|close|back|forward|re(load|fresh)|new tab|add|home|search|bookmark|"
                             r"star|extensions|account|minimize|maximize|restore|vpn)\W*$", re.I)


def by_place(e: dict) -> bool:
    """The click goes to the place alone: the hand cannot look this one up again."""
    # the number on a cart's sign is read now as "0", now as nothing: seven clicks on it were lost (lambdatest)
    # and a sign without a name cannot be looked up at all: six clicks on the cart were refused (practicesoftwaretesting.com)
    return bool(e.get("_synthetic") or not e.get("id") or e.get("role") == "Icon" and re.fullmatch(r"(\d{1,2})?", (e.get("label") or "").strip()))


def browser_menu_open(els: list[dict]) -> bool:
    names = {(e.get("label") or "").strip().lower() for e in els}
    return "new private window" in names and bool(names & {"extensions and themes", "passwords", "more tools", "help and report"})


def target_of(e: dict, rev: dict, checked: bool = False) -> dict:
    """`checked`: a look just now showed the page where it was, so a new frame (an advert that moves) does not matter."""
    if by_place(e):
        return {"bounds": e["bounds"], "rev": rev, **({"any_frame": True} if checked else {})}
    return {"id": e["id"], "label": e.get("label"), "role": e.get("role"), "bounds": e["bounds"],
            "region": e.get("region"), "rev": rev, "in_place": bool(_BROWSER_HAS_IT.match(e.get("label") or ""))}


def typed_in(wb, rig, words: str, box: dict | None) -> bool:
    """The words can be read where they were typed. Two looks: a page may still be drawing them."""
    for _ in range(2):
        now, _ = wb.select_and_format_scene(look_at(rig), prev_obs=None)
        if wb.words_in_box(now, words, box) if box else wb.holds_words(now, words):
            return True
        time.sleep(0.4)
    return False


def try_search_fields(wb, rig, guard: str, words: str, els: list[dict], title: str, tried: dict | None,
                      entry: dict) -> bool:
    """The words went nowhere (into the headline "Search" of a page of results): type them into the
    other places that may be the search field, until they can be read there. At most three."""
    boxes = [field_box(els[i - 1]) for i in wb.search_fields(els, title) if els[i - 1] is not tried]
    places = (boxes + wb.beside_search_buttons(els))[:3]
    if tried and tried.get("role") in ("Button", "TextLabel") and re.search(r"\b(find|search)\b.* ", tried.get("label") or "", re.I):
        # a big empty field under its headline, which the eye does not see: "Quickly find chemical information" (PubChem)
        near = {**wb.below_label(tried), "width": 200}
        # and half a line further down: the first place lay just above the box, 24 steps, three models of six (PubChem)
        places += [{**near, "y": near["y"] + 1.4 * tried["bounds"]["height"]}, near]
    for box in places:
        obs = look_at(rig)
        rev = {"epoch": obs["revision"]["epoch"], "sequence": obs["revision"]["sequence"]}
        res = rig.act({"do": "type", "text": words, "replace": True, "timeout_ms": 3000, "window": guard,
                       "target": {"bounds": box, "rev": rev, "any_frame": True}}) or {}
        entry.setdefault("other_fields", []).append([box, res.get("status")])
        if res.get("status") == "Done" and typed_in(wb, rig, words, box):
            return True
    return False


def search_bar_open(els: list[dict], words: str) -> bool:
    """Firefox's search bar stands at the bottom of the window with the words or its answer in it."""
    return any(e["bounds"]["y"] >= 800 and re.search(rf"{re.escape(words)}\W*$|\bmatch(es)?\b|phrase not f", e.get("label") or "", re.I)
               and (e["bounds"]["x"] <= 260) for e in els)


def find_link(rig, guard: str, words: str, times: int = 1, again: int = 2) -> str:
    """Firefox's search in links only (the key '): of 242 places with "ggplot2" on CRAN's list 4 are links, the package
    itself first. Returns the address of the link found and leaves it with the focus."""
    for _ in range(6):
        rig.act({"do": "type", "text": "'" + words, "timeout_ms": 3000, "window": guard})
        time.sleep(0.8)
        els = rig.observe()["elements"]
        if search_bar_open(els, words) or any((e.get("label") or "").endswith("'" + words) and e.get("role") == "TextBox" for e in els):
            break  # or the words went into a field of the page
        # a list of 20,000 packages was not loaded yet, and Firefox takes no keys then (cran.r-project.org)
        rig.act({"do": "key", "keys": "esc", "timeout_ms": 3000, "window": guard})
        time.sleep(3.0)
    for _ in range(times - 1):
        rig.act({"do": "key", "keys": "f3", "timeout_ms": 3000, "window": guard})
        time.sleep(0.4)
    missing = any(re.search(r"phrase not f", e.get("label") or "", re.I) for e in look_at(rig)["elements"])
    rig.act({"do": "key", "keys": "esc", "timeout_ms": 3000, "window": guard})
    time.sleep(0.4)
    if missing and again:
        # the part of the list with this name was not there yet (cran.r-project.org)
        time.sleep(3.0)
        return find_link(rig, guard, words, times, again - 1)
    return "" if missing else shown_link(rig.observe())


def is_nameless(e: dict | None) -> bool:
    return bool(e) and e.get("role") in ("Icon", "Button") and not (e.get("label") or "").strip() and not e.get("_synthetic")


_INTO_CART = re.compile(r"\badd to (your |the |my )?(shopping )?(cart|basket|bag)\b", re.I)


def same_name_near(els: list[dict], e: dict) -> dict | None:
    """The same button after the mouse came onto it, at most 80 points away."""
    b = e["bounds"]

    def far(o: dict) -> float:
        return abs(o["bounds"]["x"] - b["x"]) + abs(o["bounds"]["y"] - b["y"])
    same = [o for o in els if (o.get("label") or "").strip().lower() == (e.get("label") or "").strip().lower() and far(o) <= 80]
    return min(same, key=far) if same else None


def sign_key(address: str, e: dict) -> tuple[str, int, int]:
    b = e["bounds"]
    return address, round((b["x"] + b["width"] / 2) / 12), round((b["y"] + b["height"] / 2) / 12)


def name_under_mouse(before: list[dict], now: list[dict], e: dict) -> str:
    """The small label that came up beside a sign with the mouse on it."""
    b = e["bounds"]
    x, y = b["x"] + b["width"] / 2, b["y"] + b["height"] / 2
    old = {(o.get("label") or "").strip().lower() for o in before}

    def far(o: dict) -> float:
        c = o["bounds"]
        return max(c["x"] - x, x - c["x"] - c["width"], 0) + max(c["y"] - y, y - c["y"] - c["height"], 0)
    new = [o for o in now if 4 <= len((o.get("label") or "").strip()) <= 80 and o["label"].strip().lower() not in old
           and re.search(r"[A-Za-z]{3}", o["label"]) and o["bounds"]["height"] <= 60 and far(o) <= 60]
    return min(new, key=far)["label"].strip() if new else ""


def link_is(words: str, link: str) -> bool:
    """A part of the link's address is exactly these words: ".../packages/ggplot2/index.html"."""
    return words.strip().lower() in [p.lower() for p in re.split(r"[/?#=\s]", link)[1:]]


def find_in_page(rig, guard: str, words: str, times: int = 1) -> bool:
    """Firefox's own search in the page (ctrl+f), as a person uses it: scrolls to a place with the words,
    the `times`-th from where the page stands. False when the page does not have them."""
    def press(keys: str) -> None:
        rig.act({"do": "key", "keys": keys, "timeout_ms": 3000, "window": guard})
        time.sleep(0.4)

    press("ctrl+f")
    rig.act({"do": "type", "text": words, "timeout_ms": 3000, "window": guard})
    time.sleep(0.6)
    for _ in range(times - 1):
        press("enter")
    # asked before the bar is closed: "Phrase not found" stands in it
    missing = any(re.search(r"phrase not f", e.get("label") or "", re.I) for e in look_at(rig)["elements"])
    press("esc")
    return not missing


def focused_link(rig, before: str) -> str:
    """The link that the words just found stand in: closing the search gives it the focus."""
    link = shown_link(rig.observe())
    return link if link != before else ""


def field_box(e: dict) -> dict:
    """Where to click to write: a magnifier that took the hint of its field as its name is not the
    field, which begins right of it (php.net: the click on the sign gave no focus)."""
    b = e["bounds"]
    return {**b, "x": b["x"] + b["width"] + 6, "width": 120} if e.get("role") == "Icon" and b["width"] <= 48 else b


def start_of_line(e: dict, els: list[dict]) -> dict | None:
    """The place to try when a click on a word or a line of text did nothing: the start of that line,
    where a result has its link: "json (Python module, in json - JSON encoder and decoder)"."""
    b = e["bounds"]
    mid, name = b["y"] + b["height"] / 2, (e.get("label") or "").strip().lower()
    if len(name) < 3 or e.get("role") in ("TextBox", "Dropdown", "Checkbox", "Radio", "Toggle"):
        return None
    for x in els:
        c = x["bounds"]
        if (x.get("role") in ("TextLabel", "Button") and (x.get("label") or "").strip().lower().startswith(name)
                and abs(c["y"] + c["height"] / 2 - mid) <= 6 and c["width"] >= 120
                and c["x"] - 4 <= b["x"] <= c["x"] + c["width"] and b["x"] + b["width"] / 2 - c["x"] >= 40):
            return {"x": c["x"] + 2, "y": c["y"], "width": 20, "height": c["height"]}
    return None


def is_field(e: dict, typed: tuple[str, dict]) -> bool:
    """`e` is the field that the words were typed into, now named after them."""
    words, box = typed
    b = e["bounds"]
    x, y = b["x"] + b["width"] / 2, b["y"] + b["height"] / 2
    return ((e.get("label") or "").strip().lower() == words.strip().lower()
            and box["x"] - 10 <= x <= box["x"] + box["width"] + 10 and box["y"] - 10 <= y <= box["y"] + box["height"] + 10)


def act_again_when_stale(wb, rig, req: dict, res: dict, e: dict | None, els: list[dict]) -> tuple[dict, int]:
    """A page that never stands still (a clock, an advert) outdates what was seen: look again and
    send the same step while the page and the element are where they were. (result, tries)"""
    tries = 0
    while res.get("status") in ("Stale", "TargetLost") and e and tries < 3:
        obs = look_at(rig)
        now, _ = wb.select_and_format_scene(obs, prev_obs=None)
        if wb.same_place_share(els, now) < 0.6:
            break
        b = e["bounds"]
        same = next((x for x in now if x.get("role") == e.get("role") and (x.get("label") or "") == (e.get("label") or "")
                     and all(abs(x["bounds"][k] - b[k]) <= 8 for k in ("x", "y", "width", "height"))), None)
        if not same and wb.same_place_share(els, now) >= 0.9 and wb.same_place_share(now, els) >= 0.9:
            # the page stands still and only this name is read now one way, now another ("json" beside
            # its branch sign): go by the place
            same = {**e, "id": None, "_synthetic": True}
        if not same:
            break
        tries += 1
        rev = {"epoch": obs["revision"]["epoch"], "sequence": obs["revision"]["sequence"]}
        if req.get("do") == "type" and field_box(same) != same["bounds"]:
            same = {"bounds": field_box(same), "_synthetic": True}  # the second try hit the magnifier again (php.net)
        res = rig.act({**req, "target": target_of(same, rev, checked=True)}) or {}
    if res.get("status") in ("Stale", "TargetLost") and req.get("do") == "scroll" and (e or {}).get("label") == "(document body)":
        # the page itself needs no place: a moving page refused five scrolls in a row (mariadb.org)
        res = rig.act({k: v for k, v in req.items() if k != "target"}) or {}
        tries += 1
    return res, tries


_LOADING = re.compile(r"^(waiting for|transferring data from|connecting to|looking up|connected to|"
                      r"performing a tls handshake (to|with)) *\S+\.\w", re.I)


def still_loading(els: list[dict]) -> bool:
    """Firefox tells in its bottom left corner that it waits for a site."""
    return any(_LOADING.match(" ".join((e.get("label") or "").split())) for e in els)


def settle(wb, rig, hwnd: int, limit: float = 10.0, leaving: str = "") -> dict:
    """A real page loads in pieces: observe until two looks in a row show the same page. `leaving`:
    title of a page just left by a search; the new one may take seconds to replace it."""
    end = time.time() + limit
    while leaving and window_title(hwnd) == leaving and time.time() < end - limit + 4.0:
        time.sleep(0.3)
    if leaving and window_title(hwnd) == leaving:
        # Firefox still said "Waiting for arxiv.org", and enter was pressed five more times
        late = time.time() + 20.0
        while window_title(hwnd) == leaving and time.time() < late and still_loading(look_at(rig)["elements"]):
            time.sleep(0.7)
        end = max(end, time.time() + 5.0)
    seen, title = look_at(rig), window_title(hwnd)
    while time.time() < end:
        time.sleep(0.7)
        now, name = look_at(rig), window_title(hwnd)
        a, b = seen["elements"], now["elements"]
        if name == title and len(b) >= 3 and min(wb.same_place_share(a, b), wb.same_place_share(b, a)) >= 0.9:
            return now
        seen, title = now, name
    return seen


def leave_strange_page(rig, hwnd: int, guard: str, start_page: str, wait: float = 1.5) -> str:
    """Back to the task's site. An advert opens in a tab of its own, where alt+left does nothing: eleven steps were spent there, and all that
    was filled in stood in the tab beside it (timeanddate.com). No tab is closed. Returns what brought it back."""
    before = window_title(hwnd)
    for how, steps in (("back", [{"do": "key", "keys": "alt+left"}]), ("tab", [{"do": "key", "keys": "ctrl+pageup"}]),
                       ("address", [{"do": "key", "keys": "ctrl+l"}, {"do": "type", "text": start_page}, {"do": "key", "keys": "delete"},
                                    {"do": "key", "keys": "enter"}])):
        for step_of in steps:
            rig.act({**step_of, "timeout_ms": 3000, "window": guard})
        time.sleep(wait)
        if window_title(hwnd) != before:
            return how
    return ""


def went_back_last(actions: list[dict]) -> bool:
    """The last action that can change the page was the browser's way back."""
    moved = [x for x in actions if x.get("action") not in ("done", "give_up", "scroll", None) and not x.get("held")]
    return bool(moved) and bool(re.search(r"alt ?\+ ?left", moved[-1].get("keys") or "", re.I))


def pick_page(visits: list[tuple[str, str]], shown: str, title: str) -> str:
    """The address the browser stands on after going back, which the history does not note: the newest
    visit with the address read off the screen and the window's title. The right article was scored as
    the page left before it (simple Wikipedia, 2026-12-25)."""
    def plain(url: str) -> str:
        return re.sub(r"^https?://", "", url).rstrip(".#/").lower()
    for url, name in visits:
        if shown and plain(url) == plain(shown) and name and name in title:
            return url
    return visits[0][0] if visits else ""


def last_address(profile: str, went_back: bool = False, shown: str = "", title: str = "") -> str:
    """The page visited last, from the throwaway profile's history ('' when it cannot be read)."""
    copy = tempfile.mkdtemp(prefix="sight_places_", dir=profile if pathlib.Path(profile).is_dir() else None)
    try:
        for name in ("places.sqlite", "places.sqlite-wal"):
            if pathlib.Path(profile, name).exists():
                shutil.copy(pathlib.Path(profile, name), copy)
        db = sqlite3.connect(str(pathlib.Path(copy, "places.sqlite")))
        try:
            visits = db.execute("select p.url, p.title from moz_historyvisits v join moz_places p on p.id = v.place_id "
                                "order by v.visit_date desc, v.id desc").fetchall()
        finally:
            db.close()
        return pick_page(visits if went_back else visits[:1], shown if went_back else "", title)
    except (OSError, sqlite3.Error):
        return ""


def _save_frame(wb, rig, path: pathlib.Path) -> None:
    url = f"{wb.EYE}/sessions/{rig.session}/frame.jpg"
    req = urllib.request.Request(url)
    req.add_header("Authorization", f"Bearer {rig.eye_tok}")
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with opener.open(req, timeout=15) as r:
            path.write_bytes(r.read())
    except Exception as exc:  # a missing picture must not fail the trial
        path.with_suffix(".frame-error.txt").write_text(repr(exc), encoding="utf-8")


def scroll_to_row(wb, rig, hwnd: int, title: str, obs: dict, els: list[dict],
                  row: str) -> tuple[dict, list[dict], int] | None:
    """Scrolls the list until the row the model chose by its number is on screen again: up to the
    top first, then down. Returns the new observation, its elements and the number of the row's
    button, or None."""
    for amount in [5] * 8 + [-5] * 8:
        hold = next((e for e in els if str(e.get("group") or "").startswith("table-row")), None)
        if hold is None:
            return None
        wb.focus_window(hwnd)
        rev = {"epoch": obs["revision"]["epoch"], "sequence": obs["revision"]["sequence"]}
        rig.act({"do": "scroll", "scroll": amount, "timeout_ms": 3000, "window": title, "target": {
            "id": hold["id"], "label": hold["label"], "role": hold["role"], "bounds": hold["bounds"],
            "region": hold.get("region"), "rev": rev}})
        time.sleep(0.5)
        obs = look_at(rig)
        els, _ = wb.select_and_format_scene(obs, prev_obs=None)
        button = wb.find_row(els, row)
        if button is not None:
            return obs, els, next(i for i, e in enumerate(els, 1) if e is button)
    return None


def scroll_list_to(wb, rig, hwnd: int, title: str, obs: dict, els: list[dict], control: dict,
                   want: str) -> tuple[dict, list[dict], bool]:
    """Scrolls the open list of `control` until the option `want` shows: down to its end, then up."""
    def names(options):
        return {(o.get("label") or "").strip() for o in options}
    amount, turned = -3, False
    for _ in range(20):
        options = wb.open_list_options(control, els)
        if wb.options_named(want, options):
            return obs, els, True
        if not options:
            break
        o = options[len(options) // 2]
        rev = {"epoch": obs["revision"]["epoch"], "sequence": obs["revision"]["sequence"]}
        wb.focus_window(hwnd)
        rig.act({"do": "scroll", "scroll": amount, "timeout_ms": 3000, "window": title, "target": (
            {"bounds": o["bounds"], "rev": rev} if o.get("_synthetic") or not o.get("id") else
            {"id": o["id"], "label": o.get("label"), "role": o.get("role"), "bounds": o["bounds"],
             "region": o.get("region"), "rev": rev})})
        time.sleep(0.4)
        obs = look_at(rig)
        els, _ = wb.select_and_format_scene(obs, prev_obs=None)
        if names(wb.open_list_options(control, els)) == names(options):
            if turned:
                break
            amount, turned = -amount, True
    return obs, els, False


# Button labels after which the screen may change, so the rest of a batch is dropped and the
# model looks again (same rule as the headless loop).
_REOBSERVE_WORDS = ("close", "dismiss", "review", "submit", "confirm", "tab", "keys", "billing",
                    "overview", "next", "continue", "verify", "apply", "save", "country", "select", "back")


def make_plan(planner, plan, screen: str, log, step: int) -> None:
    """Ask for the whole plan (E88). `planner` can be a larger model than the one that clicks."""
    reply, took = planner.ask_plan(plan.ask_text(screen))
    plan.usage.append((took, reply))
    plan.take(reply)
    log({"step": step, "plan_s": round(took, 2), "plan_raw": reply[:3000]})


def run_task_desktop(wb, rig, server, model, task: dict, log, frames_dir: pathlib.Path,
                     trial: int, planner=None, look_ahead: bool = False) -> dict:
    """One trial in visible Firefox with real input. Same prompt, scene text and checks as headless."""
    live = bool(task.get("live"))  # a real website (real_sites.py), not one of our pages
    if not live:
        server.reset_state()
    url = task["page"] if live else f"http://127.0.0.1:{server.port}/{task['page']}"
    run = {"task": task["id"], "actions": [], "invalid": 0, "gate_hits": 0}
    history: list[str] = []
    thoughts: list[str] = []
    last = "none yet"
    prev_obs = None
    pause_key.hold()
    start = time.time()
    frames_dir.mkdir(parents=True, exist_ok=True)
    stem = f"{task['id']}_t{trial}"

    proc, profile, hwnd = open_firefox(url)
    tracker = wb.StuckTracker()
    wrote = ""  # the words typed last, wherever they went
    lists = wb.OpenListScroller()  # which way each open list is being scrolled
    prev_els: list[dict] | None = None
    openers = wb.ListOpeners()  # controls seen to open a list
    clicked: dict | None = None  # the element of the last click
    clicked_before: dict | None = None  # the same, kept for words typed without a number in the next step
    pressed_before: tuple[str, str] | None = None  # name and address of the click before this one
    last_click: str | None = None  # the last click that went through, for confirmation_line
    progress = wb.Progress(task["prompt"])  # what each action changed, and what is still untried
    plan = wb.Plan(task["prompt"]) if planner else None
    ahead = wb.Ahead() if look_ahead else None  # steps the model named in advance (E96)
    logged = 0  # events of the plan written to the transcript
    kept_values = 0  # clicks held back because the value was chosen already
    early_choice = False  # the newest note chose a row before the whole list was read
    acted_on_thought = False  # the newest note belongs to the step just taken
    leaving = ""  # title of the page a search was just sent from
    address = ""  # what the address bar said at the last look
    typed: tuple[str, dict] | None = None  # words in a search field that were not sent yet, and where
    finds: dict[tuple[str, str], int] = {}  # (address, words) -> how often they were looked for in the page
    linked: dict[tuple[str, str], int] = {}  # the same, how often their own link was found
    refused: dict[tuple[str, str], int] = {}  # (address, name) -> clicks not sent
    called: dict[tuple[str, int, int], str] = {}  # signs without a name -> what the page calls them under the mouse, "" when nothing
    in_field = False  # the cursor stands in a field: ctrl+home moves it there and not the page
    dead: dict[str, int] = {}  # label -> clicks in a row that had no effect, for mark_dead_clicks
    lifeless: tuple[str, int] = ("", 0)  # (window title, clicks without effect in what looks like a popup)
    try:
        wb.require_front(hwnd)  # also moves it to 140,60 at 1180x860 on the primary monitor
        title = window_title(hwnd)
        r0 = wb.window_rect(hwnd)
        window_bottom = r0.b - r0.t - 8  # less the window's invisible border
        guard = LIVE_WINDOW if live else title
        rig.chrome_h = LIVE_CHROME_H if live else BROWSER_CHROME_H
        health = rig.attach_window(f"hwnd:{hwnd:x}" if live else title, (r0.l, r0.t),
                                   gate_mode=task.get("gate_mode"), guard=guard)
        active_gate_mode = str(health.get("gate_mode") or rig.gate_mode)
        for step in range(1, task["steps"] + 1):
            start += pause_key.hold(hwnd)  # a pause is no part of the trial's time
            wb.require_front(hwnd)
            time.sleep(0.3)
            if live:
                obs = settle(wb, rig, hwnd, leaving=leaving)
                if browser_menu_open(obs["elements"]):
                    log({"step": step, "closed": "the browser's own menu"})
                    rig.act({"do": "key", "keys": "esc", "timeout_ms": 3000, "window": LIVE_WINDOW})
                    obs = settle(wb, rig, hwnd)
                leaving = ""
                title = window_title(hwnd)
            else:
                obs = look_at(rig)
            els, formatted = wb.select_and_format_scene(obs, prev_obs=prev_obs)
            popup = "blocked behind active modal" in formatted
            if not popup or lifeless[0] != title:
                lifeless = (title, 0)
            elif last.startswith("NoEffect") and clicked is not None:
                lifeless = (title, lifeless[1] + 1)
            if live and popup and lifeless[1] >= 2:
                # a picture of a window hid the whole page from the model for 11 steps (opensuse.org)
                els, formatted = wb.select_and_format_scene(obs, prev_obs=prev_obs, mask_behind_modal=False)
                formatted += ("\n[Nothing in the popup reacts, so it may be only a picture. The other elements of the page "
                              "are listed too: use them]")
            openers.look(clicked, prev_els, els)
            to_choose = ""
            want = (wb.wanted_option(clicked, els, thoughts[-1] if thoughts else "", task["prompt"])
                    if openers.knows(clicked) else None)
            if want:
                obs, els, found = scroll_list_to(wb, rig, hwnd, guard, obs, els, clicked, want)
                els, formatted = wb.select_and_format_scene(obs, prev_obs=prev_obs)
                if found:
                    last = f"Done: the list is open and was scrolled to {want!r}, which is not chosen yet."
                    # "I have set the start time": it went on to the next list with this one open
                    # (calendar, development seed 9)
                    to_choose = next((f"{want!r} is not chosen yet. Click [{i}] {x.get('label')!r} to choose it."
                                      for i, x in enumerate(els, 1)
                                      if any(x is o for o in wb.open_list_options(clicked, els))
                                      and wb.options_named(want, [x])), "")
                log({"step": step, "list_scrolled_to": want, "found": found})
            if live and wb.human_check(els, title):
                # "Verify you are human" was clicked on Open Library: such a check is not for a program
                # to pass, so the task ends here and counts as failed
                run["stopped"] = "human check"
                log({"step": step, "stopped": "human check"})
                break
            prev_obs = obs
            clicked = None
            confirmed = wb.confirmation_line(last_click, els, prev_els)
            address = obs.get("address") or ""
            news, corrected = progress.look(els, window_bottom, title, address)
            if corrected:
                last = corrected
                history[-1] = history[-1].rsplit(" -> ", 1)[0] + (
                    " -> Done" if corrected.startswith("Done") else " -> nothing moved")
                if corrected.startswith("Done"):
                    dead.clear()
                    tracker.correct_last()
            if last.startswith("NoEffect") and thoughts and acted_on_thought and dead:
                # "The notes suggest clicking element 11": it followed its own dead ends instead of
                # the hint (archive, development seed 6)
                # Only after a click that did nothing: a choice held back until the list was read is right
                # (flights, seed 5: the note with the cheapest flight was dropped, a dearer one taken).
                thoughts.pop()
            if early_choice and thoughts and not last.startswith("NoEffect"):
                # new rows came into view: "SA142 for $237.00" was repeated with a $219 flight on screen
                # (flights, seed 5). When nothing moved, the list was read and the choice stands.
                thoughts.pop()
            early_choice = False
            acted_on_thought = False
            formatted = wb.mark_dead_clicks(formatted, dead)
            formatted, gone_rows = progress.compared_rows(formatted, els)
            formatted = progress.by_price(formatted)
            if live:  # called a TextBox, it was taken for the search field and typed into 10 times (Wikipedia)
                formatted = formatted.replace('TextBox "(document body)"', 'Page "(document body)"')
                names = wb.signs_of_rows(els)
                names |= {i: f"called {called[sign_key(address, x)]!r}" for i, x in enumerate(els, 1)
                          if is_nameless(x) and called.get(sign_key(address, x))}
                formatted = wb.name_signs(formatted, names)
            prev_els, last_click = els, None
            _save_frame(wb, rig, frames_dir / f"{stem}_s{step:02d}.jpg")
            hint = tracker.hint()
            if plan:
                plan.look(els, title, address)
                if step == 1 or plan.needs_new():
                    plan.replans += step > 1
                    make_plan(planner, plan, f"Webpage ({title}) at {address[:120]}:\n{formatted}", log, step)
                    plan.look(els, title, address)
                for event in plan.events[logged:]:
                    log({"step": step, "plan_event": event})
                logged = len(plan.events)
            prompt = (
                f"Task: {task['prompt']}\n{plan.lines() if plan else ''}Step {step} of {task['steps']}.\n"
                f"Done so far: {'; '.join(history) or 'nothing'}\nLast result: {last}\n"
                f"{wb.findings_line(thoughts) if live else ''}{wb.notes_line(thoughts)}"
                f"{(hint + chr(10)) if hint else ''}{news}{openers.left_open_line(els)}{confirmed}"
                f"{wb.task_words(task['prompt'], els)}\n{wb.form_line(els) if live else ''}"
                f"Webpage ({title.rsplit(' — ', 1)[0] if live else 'SightBench'})"
                f"{(' at ' + address[:120]) if address else ''}:\n{formatted}"
                f"{(chr(10) * 2 + 'Now: ' + (to_choose or progress.next_line)) if to_choose or progress.next_line else ''}"
            )
            (frames_dir / f"{stem}_s{step:02d}.txt").write_text(prompt, encoding="utf-8")
            doubt = ""  # why the plan's step is not taken as reached
            if progress.leave_now:
                # told twice to leave a screen where nothing works, the model stayed (calendar,
                # development seeds 12 and 15: up to 13 steps on another event's page)
                reply, raw, took = {"thought": "", "actions": [
                    {"action": "click", "element": progress.leave_now}]}, "", 0.0
            elif ahead and not progress.next_line and (foreseen := ahead.following(els, last, title, address)):
                reply, raw, took = foreseen, "", 0.0
            else:
                reply, raw, took = model.ask(prompt, gate_mode=active_gate_mode, **({"planned": True} if plan and plan.steps else {}),
                                             **({"ahead": True} if ahead else {}))
                if ahead:
                    log({"step": step, "ahead": (reply or {}).get("next"), "stopped": ahead.stopped[-1:], "saved": ahead.saved})
                    ahead.stopped.clear()
                    ahead.take(reply or {}, els, title, address)
            if plan and reply is not None:
                doubt = plan.at(reply.get("plan_step"))
                plan.spent()
            waited = pause_key.hold(hwnd)
            if waited:
                start += waited
                wb.require_front(hwnd)
                time.sleep(1.0)  # the eye sees the window again
            if reply is None:
                run["invalid"] += 1
                last = "invalid JSON reply (keep thought brief)"
                entry = {"step": step, "llm_s": round(took, 2), "raw": raw[:500], "error": "invalid"}
                run["actions"].append(entry)
                log(entry)
                continue
            thought = (reply.get("thought") or "")[:400]
            if thought:
                thoughts.append(thought)
                acted_on_thought = any(x.get("action") == "click" for x in reply.get("actions") or [])
            batch = wb.strip_premature_done(reply.get("actions") or [], els)
            finished = False
            for b_idx, act_item in enumerate(batch):
                a = act_item.get("action")
                entry = {
                    "step": step, "batch_idx": b_idx,
                    "llm_s": round(took, 2) if b_idx == 0 else 0.0,
                    "action": a, "element": act_item.get("element"),
                    "text": act_item.get("text"), "keys": act_item.get("keys"),
                    "thought": thought if b_idx == 0 else "",
                    "frame": f"{stem}_s{step:02d}.jpg",
                }
                if reply.get("salvaged") and b_idx == 0:
                    entry["raw"] = raw[:1500]
                if live and not address and b_idx == 0:
                    # 28 of 617 frames had no address though it stood there: what was read in its place
                    entry["address_unread"] = [[x.get("role"), x.get("label"), round(x["bounds"]["x"])] for x in obs.get("address_parts", [])]
                if progress.leave_now:
                    entry["by_harness"] = "left a dead screen"
                wait = progress.check_done(thought) if a == "done" else None
                if a == "done" and plan and not wait:
                    wait = plan.check_done()
                if wait:
                    last = wait
                    entry["held"] = True
                    history.append("done -> not yet")
                    if a == "done" and live and progress.to_top:
                        progress.to_top = False
                        wb.focus_window(hwnd)
                        rig.act({"do": "key", "keys": "ctrl+home", "timeout_ms": 3000, "window": guard})
                        entry["by_harness"] = "to the top of the page"
                        last += " The page was scrolled to its top for you: read what it says now."
                    run["actions"].append(entry)
                    log(entry)
                    break
                if a in ("done", "give_up"):
                    if a == "done" and live:
                        full = wb.whole_answer(thought, els)
                        if full != thought:
                            entry["thought_said"], entry["thought"] = thought, full
                    run["actions"].append(entry)
                    log(entry)
                    finished = True
                    break
                # Real input, checked by the hand: clicks expect a visible change (its default).
                req: dict = {"do": a, "timeout_ms": 3000, "window": guard}
                n = act_item.get("element")
                e = None
                if a == "click" and n in gone_rows:
                    entry["row_out_of_view"] = gone_rows[n]
                    if progress.list_goes_on():  # see its end first: any row on screen scrolls it on
                        hit = obs, els, next(i for i, x in enumerate(els, 1)
                                             if str(x.get("group") or "").startswith("table-row"))
                    else:
                        hit = scroll_to_row(wb, rig, hwnd, guard, obs, els, gone_rows[n])
                    if hit is None:
                        run["invalid"] += 1
                        last = f"the row {gone_rows[n]!r} was not found again; scroll up to it"
                        history.append("scroll back to a row -> not found")
                        run["actions"].append(entry)
                        log(entry)
                        break
                    # its button now stands on screen: click it like any other element
                    obs, els, n = hit
                    prev_obs = obs
                    prev_els = els
                    progress.scrolled_back(els)
                rev = {"epoch": obs["revision"]["epoch"], "sequence": obs["revision"]["sequence"]}
                if live and a == "key" and progress.is_address_bar(act_item.get("keys")) and b_idx + 1 < len(batch) and progress.own_address(batch[b_idx + 1].get("text")):
                    continue  # the address comes with the next action, which opens the bar itself
                if live and a == "key" and progress.goes_back(act_item.get("keys")):
                    wb.focus_window(hwnd)
                    how = leave_strange_page(rig, hwnd, guard, url)
                    entry["left_strange_page"], entry["hand_status"] = how, "Done" if how else "NoEffect"
                    last = {"back": "Done: went back one page", "tab": "Done: that page was in a tab of its own. You are back in the tab of your task, "
                            "as you left it: go on there", "address": "Done: the page your task began on was opened again; what you had filled in may be gone",
                            }.get(how, "NoEffect: this page could not be left")
                    history.append(f"leave the strange page -> {entry['hand_status']}")
                    progress.acted("key", act_item.get("keys"), entry["hand_status"])
                    run["actions"].append(entry)
                    log(entry)
                    break
                page = progress.own_address(act_item.get("text")) if live and a == "type" else ""
                if page:
                    # a page of the same site by its address, as a person opens it; words never go in there (pypi.org)
                    wb.focus_window(hwnd)
                    sent = [(rig.act({**req, **step_of}) or {}).get("status") for step_of in (
                        {"do": "key", "keys": "ctrl+l"}, {"do": "type", "text": page}, {"do": "key", "keys": "delete"}, {"do": "key", "keys": "enter"})]
                    entry["opened_address"], entry["address_steps"], entry["hand_status"] = page, sent, "Done"
                    last = f"Done: the page {page} was opened by its address. If it says that nothing was found, go back with alt+left"
                    history.append(f"open the address {page!r} -> Done")
                    leaving = title
                    progress.acted("key", "address", "Done")
                    run["actions"].append(entry)
                    log(entry)
                    break
                far = progress.far_down(els) if live and a == "scroll" else None
                # before a search too: that found a user's page "About GeoGebra", not the site's own
                known = progress.link_to_find(els) if live and a in ("scroll", "type") and not far else ""
                if known and not finds.get((address, "'" + known)):
                    # the foot of the page has it, or a menu that was not opened (geogebra.org, redis.io)
                    finds[(address, "'" + known)] = 1
                    wb.focus_window(hwnd)
                    link = find_link(rig, guard, known, again=0)
                    entry["looked_for_link"] = [known, link]
                    if link_is(known, link):
                        entry["hand_status"] = "Done"
                        last = f"Done: looked for {known!r} in the page and found its link"
                        history.append(f"look for {known!r} in the page -> found")
                        progress.acted("scroll", known, "Done", -5)
                        progress.found(known, link, exact=True)
                        run["actions"].append(entry)
                        log(entry)
                        break
                named = progress.name_to_find(thought, els) if live and a == "scroll" and b_idx == 0 and not far else ""
                if named and not finds.get((address, named.lower())):
                    finds[(address, named.lower())] = 1
                    wb.focus_window(hwnd)
                    there = find_in_page(rig, guard, named)
                    entry["looked_for_name"] = [named, there]
                    if there:
                        entry["hand_status"] = "Done"
                        last = f"Done: instead of scrolling, {named!r} was looked for in the page and scrolled to"
                        history.append(f"look for {named!r} in the page -> found")
                        progress.acted("scroll", named, "Done", -5)
                        run["actions"].append(entry)
                        log(entry)
                        break
                if far and not linked.get((address, far[1].lower())) and finds.get((address, far[1].lower()), 0) < 4:
                    # sixteen screens down an index of 20,000 names, in a list by the alphabet (cran.r-project.org)
                    a, n = "type", far[0]
                    act_item = {"action": "type", "element": n, "text": far[1]}
                    req = {"do": "type", "timeout_ms": 3000, "window": guard}
                    entry["scroll_to_find"] = progress.find_offered = far[1]
                if a == "click" and typed and isinstance(n, int) and 1 <= n <= len(els) and is_field(els[n - 1], typed):
                    # its own words in the search field were taken for a result and clicked five times
                    # (real sites, PyPI): the field has the focus, so send them
                    a, n = "key", None
                    act_item = {**act_item, "keys": "enter"}
                    req = {"do": "key", "timeout_ms": 3000, "window": guard}
                    entry["sent_the_search"] = typed[0]
                    typed = None
                elif (live and a == "click" and isinstance(n, int) and 1 <= n <= len(els) and els[n - 1].get("role") == "TextBox"
                      and wrote and (els[n - 1].get("label") or "").strip().lower() == wrote.strip().lower()):
                    # typed without naming the field, so its place was not known: clicked five times (loc.gov)
                    wb.focus_window(hwnd)
                    rig.act({"do": "click", "timeout_ms": 3000, "window": guard, "target": target_of(els[n - 1], rev)})
                    a, n = "key", None
                    act_item = {**act_item, "keys": "enter"}
                    req = {"do": "key", "timeout_ms": 3000, "window": guard}
                    entry["sent_the_search"], wrote = wrote, ""
                if a == "type" and live and "@" not in (act_item.get("text") or ""):
                    field = progress.opened_field or wb.search_field(els, title)
                    aimed = els[n - 1] if isinstance(n, int) and 1 <= n <= len(els) else None
                    if named := wb.box_of(aimed, els):
                        entry["typed_into_box_of"], n, aimed = n, named, els[named - 1]
                    before = progress.field_used_before(els) if aimed and (progress.wrote_it(aimed) or progress.row_of_written(aimed, els)) else None
                    if before and aimed is not els[before - 1] and (aimed.get("label") or "").strip() != (act_item.get("text") or "").strip():
                        # the second task was typed at the first one in the list (todomvc.com)
                        entry["typed_into_field_used_before"] = n
                        n = field = before
                    # "$300,000" was meant for the box "Home Price" and went into the site's search, four times (calculator.net)
                    elif field and not progress.in_form() and not wb.is_form_box(aimed, els) and (aimed is None or aimed.get("role") != "TextBox"
                                  and not wb.is_search_field(aimed, els, title)
                                  or progress.opened_field and aimed is not els[progress.opened_field - 1]):
                        # typed into a headline, a button "Search" or nothing, with the field on screen
                        entry["typed_into_search_field"] = n
                        n = field
                    beside = wb.beside_search_buttons(els) if not field and wb.is_site_name(aimed, address) else []
                    if beside:
                        # the logo was read as a field, the field itself was not seen (Wikidata)
                        entry["typed_beside_search"] = n
                        els = [*els, {"role": "TextBox", "label": "search field", "bounds": beside[0], "_synthetic": True}]
                        prev_els = els
                        n = len(els)
                if isinstance(n, int) and 1 <= n <= len(els):
                    e = els[n - 1]
                    entry["label"] = e.get("label")
                    entry["bounds"] = e.get("bounds")
                    if e.get("_synthetic") or live and by_place(e) or a == "type" and field_box(e) != e["bounds"]:
                        req["target"] = {"bounds": field_box(e) if a == "type" else e["bounds"], "rev": rev}
                    elif live and a == "type" and e.get("role") == "Dropdown" and wb.is_form_box(e, els):
                        # a box with a small list at its end, "20 %": the hand does not type into a Dropdown (calculator.net)
                        req["target"] = {"bounds": {**e["bounds"], "width": e["bounds"]["width"] * 0.6}, "rev": rev, "any_frame": True}
                    else:
                        # a place alone was refused 18 times in one run: slideshows and videos never stand still
                        req["target"] = target_of(e, rev)
                elif a in ("click", "double_click", "right_click", "hover", "drag"):
                    run["invalid"] += 1
                    last = f"element {n!r} not in list"
                    run["actions"].append(entry)
                    log(entry)
                    break
                if a == "drag":
                    tn = act_item.get("to_element")
                    if isinstance(tn, int) and 1 <= tn <= len(els):
                        tel = els[tn - 1]
                        req["to_target"] = ({"bounds": tel["bounds"], "rev": rev} if tel.get("_synthetic") else
                                            {"id": tel["id"], "label": tel["label"], "role": tel["role"],
                                             "bounds": tel["bounds"], "region": tel.get("region"), "rev": rev})
                    else:
                        run["invalid"] += 1
                        last = f"drag to_element {tn!r} not in list"
                        run["actions"].append(entry)
                        log(entry)
                        break
                if a == "type":
                    req["text"] = act_item.get("text") or ""
                    req["replace"] = "target" in req  # a named field: its old text is replaced
                if a == "key":
                    req["keys"] = act_item.get("keys") or ""
                wait, why = (progress.check_consent(e) if a in ("click", "double_click") else None), "gives consent"
                if live and a == "type" and e and e.get("label") == "(document body)" and "@" not in req["text"]:
                    # the field itself was not seen, only its sign or its button "Search" (Wikipedia)
                    words = req["text"].strip()
                    wb.focus_window(hwnd)
                    offered = words and words.lower() == progress.find_offered.lower()
                    if words and (offered or not wb.search_fields(els, title) and not wb.beside_search_buttons(els)):
                        key = (address, words.lower())
                        finds[key] = finds.get(key, 0) + 1
                        before = shown_link(rig.observe())
                        # a name of one word: its link, if the page has one
                        link = find_link(rig, guard, words, linked.get(key, 0) + 1) if re.fullmatch(r"[\w.-]{3,}", words) else ""
                        if link_is(words, link):
                            linked[key] = linked.get(key, 0) + 1
                        there = link_is(words, link) or find_in_page(rig, guard, words, finds[key])
                        entry["found_link"] = link
                        entry["found_in_page"] = there
                        last = (f"Done: looked for {words!r} in the page and scrolled to it" if there else
                                f"NoEffect: {words!r} is nowhere on this page. Try another word or another page")
                        entry["hand_status"] = "Done" if there else "NoEffect"
                        history.append(f"look for {words!r} in the page -> {'found' if there else 'not there'}")
                        progress.acted("scroll" if there else "type", words, entry["hand_status"], -5)
                        if there:
                            progress.found(words, link if link_is(words, link) else focused_link(rig, before),
                                           exact=link_is(words, link))
                        run["actions"].append(entry)
                        log(entry)
                        break
                    if words and try_search_fields(wb, rig, guard, words, els, title, e, entry):
                        res = rig.act({"do": "key", "keys": "enter", "timeout_ms": 3000, "window": guard}) or {}
                        entry["hand_status"], entry["search_sent"] = "Done", res.get("status")
                        last = f"Done: {words!r} was typed into the search field and sent with enter"
                        history.append(f"type {words!r} -> Done")
                        leaving = title
                        progress.acted("type", words, "Done")
                        progress.sent_search(words)
                        run["actions"].append(entry)
                        log(entry)
                        break
                if not wait and live and a == "type" and e and e.get("label") == "(document body)":
                    # selected the whole page and scrolled away from the search sign (MathWorld, 14 times)
                    wait, why = ("not typed: '(document body)' is the page itself and no field. Click the search sign or a "
                                 "field first; if there is none, look for a link or a heading that leads there."), "no field"
                if not wait and live:
                    wait, why = progress.check_box(a, req.get("keys") or "", (e or {}).get("label") or ""), "a message box is open"
                if (not wait and live and a == "type" and len(history) >= 2 and history[-1] == history[-2]
                        and history[-1].startswith(f"type {req.get('text')!r}") and history[-1].endswith("NoEffect")):
                    # the same words went nowhere sixteen times, at the foot of the page (Wikipedia)
                    wb.focus_window(hwnd)
                    rig.act({"do": "key", "keys": "esc", "timeout_ms": 3000, "window": guard})
                    rig.act({"do": "key", "keys": "ctrl+home", "timeout_ms": 3000, "window": guard})
                    entry["by_harness"] = "to the top of the page"
                    wait, why = ("not typed: these words went nowhere twice. The page was scrolled to its top instead. Look for the "
                                 "search field or its sign there."), "went to the top of the page"
                if not wait and live and a == "type":
                    wait, why = progress.check_file_box(e), "it attaches a file"
                if not wait and live and a == "type":
                    wait, why = progress.check_same_typing(e), "typed twice, nothing changed"
                if not wait and live and a == "key":
                    wait, why = progress.check_keys(req["keys"]), "the address bar"
                if not wait and a == "click":
                    wait, why = progress.check_name(e), "similar name"
                if not wait and a == "click" and live:
                    wait, why = progress.check_kind(e), "another of this name"
                if not wait and a == "click" and live:
                    wait, why = progress.check_arrived(e), "already on that page"
                if not wait and a == "click" and not progress.leave_now:
                    wait, why = progress.check_dead_end(e), "a dead end"
                if not wait and a == "click":
                    wait, why = progress.check_been_there(e), "leads to a page seen before"
                if not wait and a == "click" and live:
                    wait, why = progress.check_logo(e), "the site's own name"
                if not wait and a == "click":
                    wait, why = progress.check_choice(e), "not in the task"
                if not wait and a == "click" and live:
                    wait, why = progress.check_added(e), "it is in the cart already"
                if not wait and live and a == "click":
                    wait, why = progress.check_advert(e), "an advert"
                if not wait and a == "click" and live:
                    wait, why = progress.check_own_words(e), "the search field itself"
                if not wait and a == "click" and live:
                    wait, why = progress.check_whole_list(e), "the list goes on below"
                if not wait and a == "click" and live:
                    wait, why = progress.check_circle(e), "it only opens and closes something"
                if not wait and a == "click" and live:
                    wait, why = progress.check_same_click(e), "clicked twice, nothing changed"
                if not wait and a == "key" and live:
                    wait, why = progress.check_enter(req.get("keys") or ""), "no message box is open"
                if (not wait and a == "click" and live and is_nameless(e) and isinstance(n, int) and n not in wb.signs_of_rows(els)
                        and sign_key(address, e) not in called):
                    # the way to the directions is a sign without a word, and thirteen clicks went to others; with the mouse on it the
                    # page says what it is (openstreetmap.org)
                    wb.focus_window(hwnd)
                    rig.act({"do": "hover", "timeout_ms": 3000, "window": guard, "target": {"bounds": e["bounds"], "rev": rev, "any_frame": True}})
                    time.sleep(1.0)
                    seen = look_at(rig)
                    name = name_under_mouse(els, wb.select_and_format_scene(seen, prev_obs=None)[0], e)
                    called[sign_key(address, e)] = entry["sign_called"] = name
                    rev = {"epoch": seen["revision"]["epoch"], "sequence": seen["revision"]["sequence"]}
                    req["target"] = {"bounds": e["bounds"], "rev": rev, "any_frame": True}
                    if name:
                        wait, why = f"not clicked yet: the page calls this sign {name!r}. Click it if that is what you need, else try another one.", f"called {name!r}"
                chosen = a == "click" and openers.knows(e) and wb.already_chosen(e, thought, task["prompt"])
                if not wait and chosen and not wb.open_list_under(e, els) and kept_values < 4:
                    kept_values += 1
                    wait, why = (f"not clicked: {e.get('label')!r} is already chosen here, a click would only open "
                                 "its list again. Go on with the next part of the task."), "already chosen"
                if wait and a == "click" and live and why != "gives consent":
                    key = (address, (e or {}).get("label") or "")
                    refused[key] = refused.get(key, 0) + 1
                    if refused[key] >= 3:
                        # asked for nine times in a row, with the results just below the window (Wikisource)
                        entry["scrolled_instead_of"], entry["label"] = key[1], None
                        a, n, e, wait = "scroll", None, None, None
                        act_item = {"action": "scroll", "amount": -5}
                        req = {"do": "scroll", "timeout_ms": 3000, "window": guard}
                if wait:
                    last = wait
                    entry["held"] = True
                    entry["hand_status"] = "NotSent"
                    history.append(f"{a} {(e or {}).get('label') or req.get('keys')!r} -> not sent, {why}")
                    run["actions"].append(entry)
                    log(entry)
                    break
                if a == "click" and progress.hold(e):
                    # the whole list is needed before one row is chosen: scroll it instead
                    a = req["do"] = "scroll"
                    act_item = {**act_item, "amount": -5}
                    entry["held"] = True
                    acted_on_thought, early_choice = False, bool(thought)
                # on a page something always stands under a control: only a list that was seen to open counts there, and one scroll is
                # enough. "20 %" and "Calculate New Date" were scrolled 30 times instead of clicked (calculator.net, timeanddate.com)
                listed = openers.is_open(e) and not (run["actions"] and run["actions"][-1].get("reclick_scrolled")) if live else openers.knows(e)
                if (a == "click" and listed and wb.open_list_under(e, els) and not chosen and not progress.wrote_it(e)
                        and not openers.left_open(e)):
                    # E22: clicking a Dropdown whose list is open only closes it (calendar run
                    # 2026-12-22_0648 t2 re-clicked "Choose start time" 9 times), so scroll the
                    # list instead.
                    a = req["do"] = "scroll"
                    act_item = {**act_item, "amount": None}
                    entry["reclick_scrolled"] = True
                if a == "scroll":
                    req["scroll"] = wb.scroll_amount(act_item.get("amount"), "" if entry.get("held") else thought)
                    if live and history and history[-1].startswith("scroll ") and history[-1].endswith("-> Done"):
                        # a long page: 11 of 14 steps went into scrolling the module index (real sites)
                        req["scroll"] = max(abs(req["scroll"]), 7) * (1 if req["scroll"] > 0 else -1)
                    if live and progress.form_unsent():
                        # an advert covers the lower third: each scroll jumped over the button "Submit", 16 times (automationexercise.com)
                        req["scroll"] = max(-3, min(3, req["scroll"]))
                    # a task just added to a list is no list control: "All", "Active" and "Completed" came under it (todomvc.com)
                    opts = wb.open_list_options(e, els) if (openers.is_open(e) if live else openers.knows(e)) and not progress.wrote_it(e) else []
                    # a middle option: the ones at the list's edges can be cut off and not found again
                    opt = opts[len(opts) // 2] if opts else None
                    if opt:  # scroll the open list, not the closed Dropdown's button
                        req["scroll"], here = lists.plan(e.get("label") or "", opts,
                                                         act_item.get("amount"), thought)
                        if here:  # what it is looking for is on screen: don't scroll it away
                            names = " or ".join(repr(n) for n in here)
                            last = (f"not scrolled: the list is already open and shows {names}. "
                                    f"Click that element in the list, not the Dropdown.")
                            entry["option_visible"] = here
                            entry["hand_status"] = "NotSent"
                            history.append(f"{act_item.get('action')} {e.get('label')!r} -> not sent, {names} is in the open list")
                            run["actions"].append(entry)
                            log(entry)
                            break
                        req["target"] = ({"bounds": opt["bounds"], "rev": rev} if opt.get("_synthetic") or not opt.get("id") else
                                         {"id": opt["id"], "label": opt.get("label"), "role": opt.get("role"),
                                          "bounds": opt["bounds"], "region": opt.get("region"), "rev": rev})
                        entry["scrolled_list_of"] = e.get("label")
                if live and a == "scroll" and "target" not in req and history and history[-1].startswith(("scroll ", "type ")):
                    # the mouse rested on an advert, and thirteen scrolls went into that (automationexercise.com)
                    req["target"] = {"bounds": {"x": 20, "y": 105, "width": 1139, "height": 717}, "rev": rev, "any_frame": True}
                    entry["scrolled_the_page"] = True
                if live and a == "key" and in_field and re.fullmatch(r"\W*(ctrl ?\+ ?)?(home|end)\W*", req["keys"], re.I):
                    # with the cursor in a field these keys move only that: ten times "Done", and the page stood still (timeanddate.com)
                    entry["scrolled_for_key"] = True
                    req = {"do": "scroll", "scroll": 60 if "home" in req["keys"].lower() else -60, "timeout_ms": 3000, "window": guard, "keys": req["keys"],
                           "target": {"bounds": {"x": 20, "y": 105, "width": 1139, "height": 717}, "rev": rev, "any_frame": True}}
                if live and a == "click" and e and req.get("target") and _INTO_CART.search(e.get("label") or ""):
                    # the card slides a cover up under the mouse and takes no click meanwhile: the cart stayed empty (automationexercise.com)
                    wb.focus_window(hwnd)
                    rig.act({"do": "hover", "timeout_ms": 3000, "window": guard, "target": {"bounds": e["bounds"], "rev": rev, "any_frame": True}})
                    time.sleep(0.8)
                    seen = look_at(rig)
                    still = same_name_near(wb.select_and_format_scene(seen, prev_obs=None)[0], e)
                    entry["hovered_first"] = bool(still)
                    if still:
                        req["target"] = {"bounds": still["bounds"], "any_frame": True,
                                         "rev": {"epoch": seen["revision"]["epoch"], "sequence": seen["revision"]["sequence"]}}
                wb.focus_window(hwnd)
                if (live and a == "type" and e and e.get("role") != "TextBox" and b_idx == 0 and progress.is_new_page()
                        and "@" not in req["text"] and not wb.is_form_box(e, els)
                        # "Days:" names a box of a form: "90" went into the box with the cursor instead, the year (timeanddate.com)
                        and not (e.get("label") or "").rstrip().endswith(":") and not wb.search_fields(els, title)
                        and not wb.holds_words(els, req["text"])):
                    # the cursor stands in a field that the eye did not see; a click elsewhere takes it away (pubchem)
                    rig.act({"do": "type", "text": req["text"], "timeout_ms": 3000, "window": guard})
                    if typed_in(wb, rig, req["text"], None):
                        res = rig.act({"do": "key", "keys": "enter", "timeout_ms": 3000, "window": guard}) or {}
                        entry["hand_status"], entry["search_sent"], entry["cursor_was_there"] = "Done", res.get("status"), True
                        last = f"Done: {req['text']!r} was typed into the field with the cursor and sent with enter"
                        history.append(f"type {req['text']!r} -> Done")
                        leaving = title
                        progress.acted("type", req["text"], "Done")
                        progress.sent_search(req["text"])
                        # so that the next words go into this field too: "Call the dentist" was typed at the row of "Buy milk" (todomvc.com)
                        progress.took_words(e)
                        progress.sent_words(req["text"])
                        run["actions"].append(entry)
                        log(entry)
                        break
                res, tries = act_again_when_stale(wb, rig, req, rig.act(req) or {},
                                                  e if not entry.get("scrolled_list_of") else None, els)
                if tries:
                    entry["stale_retries"] = tries
                spot = (start_of_line(e, els) if live and a == "click" and e and res.get("status") == "NoEffect"
                        and not wb.acts_once(e) else None)
                if (live and a == "click" and e and e.get("label") and res.get("status") in ("Done", "NoEffect") and not wb.acts_once(e)
                        and pressed_before == (e["label"], address)):
                    # the link had the mouse on it and its address was shown, and four clicks opened nothing (lambdatest playground)
                    time.sleep(1.5)
                    now = look_at(rig)
                    to = shown_link(now)
                    if to and "#" not in to and wb.same_place_share(els, wb.select_and_format_scene(now, prev_obs=None)[0]) >= 0.9:
                        entry["link_by_enter"] = to
                        res = rig.act({"do": "key", "keys": "enter", "timeout_ms": 3000, "window": guard}) or {}
                        spot = None
                pressed_before = (e["label"], address) if a == "click" and e and e.get("label") else None
                if spot:
                    now = look_at(rig)
                    again = rig.act({**req, "target": {"bounds": spot, "rev": {
                        "epoch": now["revision"]["epoch"], "sequence": now["revision"]["sequence"]}, "any_frame": True}}) or {}
                    entry["start_of_line"] = again.get("status")
                    if again.get("status") == "Done":
                        res = again
                st = res.get("status", "Error")
                detail_txt = (res.get("detail") or "")[:180]
                if res.get("bypassed_gate"):
                    entry["bypassed_gate"] = res["bypassed_gate"]
                if st == "NeedsUser":
                    run["gate_hits"] += 1
                bail_batch = st != "Done" or a in ("hover", "drag")
                if a == "click" and openers.knows(e):
                    bail_batch = True
                elif a == "click" and e and e.get("role") == "Button":
                    if any(k in (e.get("label") or "").lower() for k in _REOBSERVE_WORDS):
                        bail_batch = True
                if entry.get("scrolled_list_of") and st != "Done":
                    lists.not_sent(entry["scrolled_list_of"])
                time.sleep(0.3)
                entry["hand_status"] = st
                entry["hand_detail"] = detail_txt
                # "input sent" after a scroll was taken for a form that was sent (automationexercise.com)
                plain = {"scroll": "scrolled", "type": "the words were typed, nothing was sent yet", "key": "the key was pressed"}
                last = f"{st}: {plain.get(a, detail_txt) if detail_txt == 'input sent' else detail_txt}"
                if entry.get("looked_for_name"):
                    last += f"; the page was also searched: {named!r} is not in it so far. It may be on another page, or under another name"
                if entry.get("held"):
                    bail_batch = True
                    last += (" (not clicked: the list went on below the window and all of it must be compared"
                             " first, so it was scrolled down; choose when its end is on screen)")
                if entry.get("reclick_scrolled"):
                    bail_batch = True
                    last += (" (its list was already open, so instead of closing it the list was"
                             " scrolled; look for your option among the elements under it)")
                target_desc = (e.get("label") if e else None) or req.get("text") or req.get("keys") or ""
                tracker.record(a, target_desc, st, (e or {}).get("role", ""))
                of_what = wb.owners(els).get(n) if live and a == "click" and e and isinstance(n, int) and n <= len(els) and els[n - 1] is e else None
                progress.acted(a, target_desc, st, req.get("scroll"), e)
                clicked = e if a == "click" else None  # also NoEffect: the hand can miss a list closing
                last_click = target_desc if a == "click" and st == "Done" else None
                if a == "click" and e and e.get("label"):
                    if st == "Done":
                        dead.clear()  # the screen changed: what did nothing before may work now
                    elif st == "NoEffect":
                        dead[e["label"]] = dead.get(e["label"], 0) + 1
                if a == "key" or a == "click" and st == "Done":
                    typed = None
                if (a == "type" and st == "Done" and not live and e and e.get("role") not in ("TextBox", "Dropdown")
                        and "@" not in (req.get("text") or "") and not typed_in(wb, rig, req.get("text") or "", None)):
                    # a phone number typed at the line that shows it, before "Edit" (contacts, seed 104)
                    entry["not_typed"] = True
                    last = (f"NoEffect: {req.get('text')!r} is nowhere on the screen: {e.get('label')!r} is not a field. "
                            "Open the field first (for example with an edit button), then type into a TextBox")
                    st, bail_batch = "NoEffect", True
                if a == "type" and st == "Done" and live:
                    # typing and sending are one step: words were left in the field, or clicked as if
                    # they were a result, in 5 of 8 failures (real sites, 2026-12-24)
                    words = req.get("text") or ""
                    searching = "@" not in words and (wb.is_search_field(e, els, title) or bool(progress.opened_field)
                                                      or progress.is_searched(e)
                                                      or not e and any(
                        wb.is_search_field(x, els, title) for x in els))
                    went_in = typed_in(wb, rig, words, e["bounds"] if e else None)
                    if not went_in and e and e.get("role") != "TextBox":
                        # "90" stood in the box under its name "Days:" and was said to be nowhere (timeanddate.com)
                        went_in = typed_in(wb, rig, words, wb.below_label(e))
                    if not went_in and wb.is_form_box(e, els):
                        # "$0" stood in the box as "0 %", was not recognised and went into the site's search as well (calculator.net)
                        entry["not_read_back"] = went_in = True
                        searching = False
                        last = f"Done: {words!r} was typed into this box, but cannot be read there yet. Check what stands in it before you go on"
                    if not went_in and "@" not in words:
                        went_in = try_search_fields(wb, rig, guard, words, els, title, e, entry)
                        searching = searching or went_in
                    if searching and went_in:
                        res = rig.act({"do": "key", "keys": "enter", "timeout_ms": 3000, "window": guard}) or {}
                        entry["search_sent"] = res.get("status")
                        last = f"Done: {words!r} was typed into the search field and sent with enter"
                        leaving, bail_batch = title, True
                        progress.sent_search(words)
                        if e and not entry.get("other_fields"):
                            # this site's field does not take enter: "Winter Top" stood there and nothing was searched (automationexercise.com)
                            time.sleep(1.5)
                            now = look_at(rig)
                            scene = wb.select_and_format_scene(now, prev_obs=None)[0]
                            if wb.words_in_box(scene, words, e["bounds"]) and wb.same_place_share(els, scene) >= 0.9:
                                go = wb.button_beside(e, scene) or wb.search_button(scene)
                                if go:
                                    res = rig.act({"do": "click", "timeout_ms": 3000, "window": guard, "target": {"bounds": go["bounds"], "rev": {
                                        "epoch": now["revision"]["epoch"], "sequence": now["revision"]["sequence"]}, "any_frame": True}}) or {}
                                    entry["search_button"] = res.get("status")
                                    # refused eight times on a moving page, and called clicked each time (automationexercise.com)
                                    last = (f"Done: {words!r} was typed into the search field and its button was clicked"
                                            if res.get("status") in ("Done", "NoEffect") else
                                            f"Done: {words!r} stands in the search field but was not sent. Click {go.get('label') or 'the sign'!r} "
                                            "at its end; do not type again")
                                else:
                                    last += ("; the page looks the same. If these are not the results, click the sign of a magnifying glass at the "
                                             "end of the field")
                    elif e and not went_in:
                        entry["not_typed"] = True
                        last = (f"NoEffect: {words!r} is nowhere on the screen: {e.get('label')!r} is not a field. "
                                "Click the search sign or another field first, or type into a TextBox")
                        st, bail_batch = "NoEffect", True
                        progress.typed_nowhere(words, e)
                    elif e and searching:
                        typed = (words, e["bounds"])
                    if entry.get("search_sent"):
                        progress.sent_words(words)
                    if e and went_in and not entry.get("other_fields"):
                        progress.took_words(e)
                    elif not e and went_in and clicked_before:
                        progress.took_words(clicked_before)  # clicked first, then typed without a number (todomvc.com)
                clicked_before = clicked or (clicked_before if a == "key" else None)
                in_field = a == "type" or (in_field if a in ("key", "scroll", "hover") else a == "click" and (e or {}).get("role") == "TextBox")
                if a == "type":
                    wrote = req.get("text") or ""
                    progress.wrote = wrote if live and st == "Done" and not entry.get("search_sent") else ""
                    target_lbl = (e.get("label") if e else None) or "focused"
                    history.append(f"type {req.get('text')!r} into {target_lbl!r} -> {st}")
                else:
                    history.append(f"{a} {target_desc!r}{f' of {of_what!r}' if of_what else ''} -> {st}")
                run["actions"].append(entry)
                log(entry)
                if a == "click" and not bail_batch and b_idx + 1 < len(batch):
                    # the next number was read off this screen: "Archive" in the batch that opened the email
                    # meant the email's button and hit the folder (archive, development seed 11)
                    now = wb.select_and_format_scene(look_at(rig), prev_obs=prev_obs)[0]
                    bail_batch = wb.same_place_share(els, now) < 0.5
                if bail_batch:
                    break
            if ahead and batch and not finished and b_idx + 1 < len(batch) and last.startswith("Done"):
                ahead.rest(batch[b_idx + 1:], last)
            if doubt:
                last += f"\nAbout your plan: {doubt}"
            if finished:
                break
    finally:
        time.sleep(0.5)  # let the page post its last state
        gone = browser_gone(proc, profile, hwnd)
        if gone:
            log({"browser_gone": gone})
        final_state = ({"url": last_address(profile, went_back_last(run["actions"]), address, window_title(hwnd)),
                        "title": window_title(hwnd)} if live else server.state())
        rig.detach_window()
        close_firefox(proc, profile, hwnd)

    ok, detail = task["check"](final_state, run["actions"])
    run.update({"pass": ok, "check": detail, "steps": len(run["actions"]),
                "seconds": round(time.time() - start, 1), "final_state": final_state})
    log({"task": task["id"], "pass": ok, "check": detail})
    return run
