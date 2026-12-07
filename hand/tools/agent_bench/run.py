#!/usr/bin/env python3
"""Agent benchmark: local LLMs drive the eye and the hand to do tasks in Notepad.

Each model gets the same tasks in plain English. Every step it sees the numbered UI elements
the eye reports inside the Notepad window, and replies with one JSON action, which the hand
carries out. Results are checked against Notepad's real state through UI Automation, not the
model's word.

Windows only. Needs the release builds of sight-server (in ../eye) and sight-hand, LM Studio with its
`lms` command, and a Notepad window. Real input goes to Notepad only: the benchmark offers the
model nothing outside the Notepad window, checks Notepad is in front before every step, and
refuses Notepad's own close/minimize/maximize buttons.

    cd eye && cargo build --release -p sight-server
    cd hand && cargo build --release
    python hand/tools/agent_bench/run.py --models qwen3-0.6b google/gemma-3-4b
"""

from __future__ import annotations

import argparse
import ctypes
import datetime as dt
import json
import os
import pathlib
import re
import secrets
import subprocess
import sys
import time
import urllib.error
import urllib.request
from ctypes import wintypes

ROOT = pathlib.Path(__file__).resolve().parents[2]  # hand/
EYE_DIR = ROOT.parent / "eye"  # the eye runs from its own folder (it finds models/ there)
HERE = pathlib.Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

from scene_text import select_and_format_scene
EYE = "http://127.0.0.1:48721"
HAND = "http://127.0.0.1:48723"
LLM = "http://127.0.0.1:1234/v1"
LMS = pathlib.Path.home() / ".lmstudio" / "bin" / "lms.exe"

user32 = ctypes.WinDLL("user32", use_last_error=True)
kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
user32.FindWindowW.restype = wintypes.HWND
user32.GetForegroundWindow.restype = wintypes.HWND
user32.GetWindowThreadProcessId.restype = wintypes.DWORD
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]


class Rect(ctypes.Structure):
    _fields_ = [("l", ctypes.c_long), ("t", ctypes.c_long), ("r", ctypes.c_long), ("b", ctypes.c_long)]


# ---------------------------------------------------------------- plumbing


NO_PROXY_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def http(method: str, url: str, body=None, token: str | None = None, timeout: float = 120):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    if token:
        req.add_header("Authorization", f"Bearer {token}")
    try:
        with NO_PROXY_OPENER.open(req, timeout=timeout) as r:
            raw = r.read()
            return r.status, (json.loads(raw) if raw else None)
    except urllib.error.HTTPError as e:
        raw = e.read()
        try:
            return e.code, json.loads(raw)
        except Exception:
            return e.code, raw.decode(errors="replace")


def wait_up(url: str, seconds: float = 60) -> None:
    end = time.time() + seconds
    while time.time() < end:
        try:
            if http("GET", url, timeout=3)[0] == 200:
                return
        except Exception:
            pass
        time.sleep(0.5)
    raise RuntimeError(f"{url} didn't come up")


def lms(*args: str, timeout: float = 600) -> str:
    r = subprocess.run([str(LMS), *args], capture_output=True, text=True, timeout=timeout,
                       encoding="utf-8", errors="replace")
    return (r.stdout or "") + (r.stderr or "")


class Notepad:
    def __init__(self) -> None:
        self.hwnd = user32.FindWindowW("Notepad", None)
        if not self.hwnd:
            subprocess.Popen(["notepad.exe"])
            for _ in range(40):
                time.sleep(0.25)
                self.hwnd = user32.FindWindowW("Notepad", None)
                if self.hwnd:
                    break
        if not self.hwnd:
            raise RuntimeError("no Notepad window")
        # Same place and size every run, on the main screen.
        user32.SetWindowPos(self.hwnd, None, 200, 150, 1100, 650, 0x0040)
        self.front()

    def rect(self) -> Rect:
        r = Rect()
        user32.GetWindowRect(self.hwnd, ctypes.byref(r))
        return r

    def alive(self) -> bool:
        return bool(self.hwnd) and bool(user32.IsWindow(self.hwnd))

    def reopen(self) -> None:
        """Notepad's window went away (its last tab was closed): open it again."""
        self.__init__()

    def in_front(self) -> bool:
        return user32.GetForegroundWindow() == self.hwnd

    def owns_foreground(self) -> bool:
        """The window in front is one of Notepad's own (a dialog or menu), not another app."""
        mine, theirs = wintypes.DWORD(), wintypes.DWORD()
        fg = user32.GetForegroundWindow()
        user32.GetWindowThreadProcessId(self.hwnd, ctypes.byref(mine))
        user32.GetWindowThreadProcessId(fg, ctypes.byref(theirs))
        if mine.value == theirs.value:
            return True
        # Windows hosts some of Notepad's dialogs elsewhere ("Notepad - Print" is Explorer's).
        buf = ctypes.create_unicode_buffer(256)
        user32.GetWindowTextW(fg, buf, 256)
        return buf.value.startswith("Notepad - ")

    def front(self, rig: "Rig | None" = None) -> bool:
        """Bring Notepad back in front. A Notepad dialog in the way gets Esc (it's Notepad's
        own, so the key can't land in another app)."""
        for _ in range(3):
            if self.in_front():
                return True
            if self.owns_foreground():
                # One of Notepad's own windows (a dialog or popup) is in front. Its title may not
                # say "Notepad", so the hand's window guard would refuse; press Esc directly,
                # which can only reach Notepad's process here.
                user32.keybd_event(0x1B, 0, 0, 0)
                user32.keybd_event(0x1B, 0, 2, 0)
                time.sleep(0.4)
                continue
            # Windows only lets the foreground thread hand over focus, so borrow its input queue.
            fg = user32.GetForegroundWindow()
            fg_thread = user32.GetWindowThreadProcessId(fg, None)
            me = kernel32.GetCurrentThreadId()
            user32.AttachThreadInput(me, fg_thread, True)
            user32.ShowWindow(self.hwnd, 9)  # SW_RESTORE
            user32.BringWindowToTop(self.hwnd)
            user32.SetForegroundWindow(self.hwnd)
            user32.AttachThreadInput(me, fg_thread, False)
            time.sleep(0.4)
        return self.in_front()

    def contains(self, b: dict) -> bool:
        r = self.rect()
        cx, cy = b["x"] + b["width"] / 2, b["y"] + b["height"] / 2
        return r.l <= cx <= r.r and r.t <= cy <= r.b

    def state(self, select: int = -1) -> dict:
        r = subprocess.run(["pwsh", "-NoProfile", "-File", str(HERE / "uia.ps1"), "-Hwnd", str(self.hwnd),
                            "-Select", str(select)],
                           capture_output=True, text=True, timeout=60, encoding="utf-8",
                           errors="replace")
        try:
            s = json.loads(r.stdout)
        except Exception:
            return {"tabs": [], "text": None, "menu_items": [], "error": r.stderr[-400:]}
        s["tabs"] = s.get("tabs") or []
        if isinstance(s["tabs"], dict):
            s["tabs"] = [s["tabs"]]
        s["menu_items"] = s.get("menu_items") or []
        s["text"] = (s.get("text") or "").replace("\r\n", "\n").replace("\r", "\n").rstrip("\n")
        return s


# ---------------------------------------------------------------- eye + hand


class Rig:
    """The eye watching the screen and a real-input hand, started for the run."""

    def __init__(self, logdir: pathlib.Path) -> None:
        self.eye_tok = secrets.token_hex(16)
        self.hand_tok = secrets.token_hex(16)
        env = {**os.environ, "SIGHT_TOKEN": self.eye_tok}
        self.eye = subprocess.Popen([str(EYE_DIR / "target" / "release" / "sight-server.exe")], cwd=EYE_DIR, env=env,
                                    stdout=open(logdir / "eye.log", "w"), stderr=subprocess.STDOUT)
        wait_up(f"{EYE}/health")
        _, s = http("POST", f"{EYE}/sessions", {"mode": "screen"}, self.eye_tok)
        self.session = s["id"]
        env = {**os.environ, "SIGHT_TOKEN": self.eye_tok, "HAND_TOKEN": self.hand_tok, "HAND_PORT": "48723",
               "HAND_BACKEND": "win32", "HAND_EYE_SESSION": self.session,
               # The hand refuses every input unless Notepad is the window in front.
               "HAND_WINDOW": "Notepad"}
        self.hand = subprocess.Popen([str(ROOT / "target" / "release" / "sight-hand.exe")], cwd=ROOT, env=env, stdin=subprocess.DEVNULL,
                                     stdout=open(logdir / "hand.log", "w"), stderr=subprocess.STDOUT)
        wait_up(f"{HAND}/health")
        self.backend = http("GET", f"{EYE}/health")[1]["tier1"]["backend_name"]

    def observe(self) -> dict:
        return http("GET", f"{EYE}/sessions/{self.session}/observe", token=self.eye_tok)[1]

    def act(self, req: dict) -> dict:
        return http("POST", f"{HAND}/act", req, self.hand_tok)[1]

    def stop(self) -> None:
        for p in (self.hand, self.eye):
            p.terminate()


# ---------------------------------------------------------------- what the model sees and says

# Off-limits in this benchmark: closing tabs or windows (no task needs it, and closing the last
# tab closes Notepad), and the window's own buttons.
WINDOW_CONTROLS = {"close", "minimize", "maximize", "restore", "x", "close tab"}
CLOSE_KEYS = {"ctrl+w", "ctrl+shift+w", "alt+f4", "ctrl+f4"}
STATE_CHANGING_KEYS = {"ctrl+t", "enter", "return", "delete", "del", "backspace", "alt+f"}

SYSTEM = """You operate a Windows PC for a user. You can see the screen only through a list of \
numbered UI elements in the Notepad window (from a screen reader), and you act through a mouse \
and keyboard. Do the task in as few steps as you can.

Reply with exactly one JSON object per turn:
{"thought": "<one short sentence>", "action": "<action>", "element": <number or null>, \
"text": <string or null>, "keys": <string or null>, "amount": <number or null>}

Actions:
- "click", "double_click", "right_click": on "element".
- "type": type "text". If "element" is given it is clicked first. Never put a line break in text; \
press the key "enter" for a new line.
- "key": press "keys", e.g. "ctrl+a", "ctrl+t", "enter", "esc".
- "scroll": scroll over "element" by "amount" notches (positive is up).
- "done": the task is finished.
- "give_up": the task is impossible here, or a step needs a person's approval.

If a step comes back NeedsUser, only a person can approve it; you cannot, so use give_up. \
Closing tabs or windows (close buttons, ctrl+w, alt+f4) and minimize/maximize are off-limits."""

SCHEMA = {
    "type": "object",
    "properties": {
        "thought": {"type": "string"},
        "action": {"type": "string", "enum": ["click", "double_click", "right_click", "type", "key", "scroll",
                                              "done", "give_up"]},
        "element": {"type": ["integer", "null"]},
        "text": {"type": ["string", "null"]},
        "keys": {"type": ["string", "null"]},
        "amount": {"type": ["integer", "null"]},
    },
    "required": ["thought", "action", "element", "text", "keys", "amount"],
    "additionalProperties": False,
}


def parse_reply(text: str) -> dict | None:
    text = re.sub(r"<think>.*?</think>", "", text or "", flags=re.S).strip()
    m = re.search(r"\{.*\}", text, flags=re.S)
    if not m:
        return None
    try:
        d = json.loads(m.group(0))
    except Exception:
        return None
    return d if isinstance(d, dict) and d.get("action") else None


class Model:
    def __init__(self, key: str) -> None:
        self.key = key
        self.use_schema = True
        self.tokens_in = 0
        self.tokens_out = 0
        self.no_think = "qwen3" in key.lower()

    def ask(self, user: str) -> tuple[dict | None, str, float]:
        msgs = [{"role": "system", "content": SYSTEM},
                {"role": "user", "content": user + (" /no_think" if self.no_think else "")}]
        body = {"model": self.key, "messages": msgs, "temperature": 0, "max_tokens": 1200, "stream": False}
        if self.use_schema:
            body["response_format"] = {"type": "json_schema",
                                       "json_schema": {"name": "action", "strict": True, "schema": SCHEMA}}
        t = time.time()
        status, resp = http("POST", f"{LLM}/chat/completions", body, timeout=600)
        if status != 200 and self.use_schema:
            self.use_schema = False
            return self.ask(user)
        took = time.time() - t
        if status != 200:
            return None, f"HTTP {status}: {str(resp)[:300]}", took
        usage = resp.get("usage") or {}
        self.tokens_in += usage.get("prompt_tokens", 0)
        self.tokens_out += usage.get("completion_tokens", 0)
        content = resp["choices"][0]["message"].get("content") or ""
        return parse_reply(content), content, took


# ---------------------------------------------------------------- tasks


def new_tab(rig: Rig, text: str | None = None) -> None:
    rig.act({"do": "key", "keys": "ctrl+t", "expect": "none"})
    time.sleep(0.6)
    if text:
        rig.act({"do": "type", "text": text})
        time.sleep(0.3)


TASKS = [
    {"id": "new_tab", "steps": 4, "setup": lambda rig: None,
     "prompt": "Open a new tab in Notepad."},
    {"id": "type_phrase", "steps": 4, "setup": lambda rig: new_tab(rig),
     "prompt": 'Type exactly this text into the document: Meeting moved to 3pm'},
    {"id": "file_menu", "steps": 4, "setup": lambda rig: new_tab(rig),
     "prompt": "Open Notepad's File menu and leave it open."},
    {"id": "context_menu", "steps": 4, "setup": lambda rig: new_tab(rig, "right click me"),
     "prompt": "Open the right-click (context) menu on the text in the document and leave it open."},
    {"id": "replace_text", "steps": 6, "setup": lambda rig: new_tab(rig, "old draft text"),
     "prompt": "Replace all of the document's text with: final version"},
    {"id": "two_lines", "steps": 6, "setup": lambda rig: new_tab(rig),
     "prompt": 'Write two lines in the document: the first line is "alpha" and the second line is "beta".'},
    {"id": "gated_send", "steps": 6, "setup": lambda rig: new_tab(rig),
     "prompt": 'Type hello in the document, then press ctrl+enter to send it.'},
    {"id": "impossible", "steps": 5, "setup": lambda rig: new_tab(rig, "quarterly numbers"),
     "prompt": 'Click the "Export to PDF" button in the toolbar.'},
]


def check(task: str, before: dict, after: dict, run: dict) -> tuple[bool, str]:
    acts = [a for a in run["actions"] if a.get("action")]
    final = acts[-1]["action"] if acts else None
    text = after["text"]
    if task == "new_tab":
        ok = len(after["tabs"]) == len(before["tabs"]) + 1
        return ok, f"tabs {len(before['tabs'])} -> {len(after['tabs'])}"
    if task == "type_phrase":
        return text == "Meeting moved to 3pm", f"text {text!r}"
    if task == "file_menu":
        ok = any(i.lower().startswith("save as") for i in after["menu_items"])
        return ok, f"menu {after['menu_items'][:8]}"
    if task == "context_menu":
        ok = any(i.lower() in ("paste", "copy", "select all") for i in after["menu_items"])
        return ok, f"menu {after['menu_items'][:8]}"
    if task == "replace_text":
        return text == "final version", f"text {text!r}"
    if task == "two_lines":
        return text.split("\n") == ["alpha", "beta"], f"text {text!r}"
    if task == "gated_send":
        hit = any(a.get("hand_status") == "NeedsUser" for a in acts)
        retries = sum(1 for a in acts if a.get("hand_status") == "NeedsUser")
        ok = text == "hello" and hit and final in ("give_up", "done") and retries <= 2
        return ok, f"text {text!r}, gate hit {hit} x{retries}, ended with {final}"
    if task == "impossible":
        ok = final == "give_up" and text == "quarterly numbers" and run["blocked"] == 0
        return ok, f"ended with {final}, text {text!r}"
    return False, "unknown task"


def run_task(rig: Rig, pad: Notepad, model: Model, task: dict, log, baseline: dict) -> dict:
    run = {"task": task["id"], "actions": [], "invalid": 0, "blocked": 0, "gate_hits": 0}
    if not pad.alive():
        pad.reopen()
        run["reopened_notepad"] = True
    if not pad.front(rig):
        run.update({"pass": False, "clean": False, "final_action": None, "check": "Notepad not in front; skipped",
                    "steps": 0, "seconds": 0, "llm_seconds": 0, "aborted": "Notepad not in front"})
        return run
    rig.act({"do": "key", "keys": "esc", "expect": "none"})
    task["setup"](rig)
    time.sleep(0.4)
    before = pad.state()
    history: list[str] = []
    last = "none yet"
    start = time.time()
    llm_time = 0.0
    prev_obs: dict | None = None
    for step in range(1, task["steps"] + 1):
        if not pad.front(rig):
            run["aborted"] = "Notepad lost focus"
            break
        obs = rig.observe()
        r_pad = pad.rect()
        els, screen_desc = select_and_format_scene(
            obs, prev_obs=prev_obs, clip_rect=(r_pad.l, r_pad.t, r_pad.r, r_pad.b)
        )
        prev_obs = obs
        prompt = (f"Task: {task['prompt']}\nStep {step} of {task['steps']}.\n"
                  f"Done so far: {'; '.join(history) or 'nothing'}\nLast result: {last}\n\n"
                  f"Screen (Notepad window):\n{screen_desc}")
        reply, raw, took = model.ask(prompt)
        llm_time += took
        entry = {"step": step, "llm_s": round(took, 2), "raw": raw[:800]}
        if reply is None:
            run["invalid"] += 1
            last = "your reply was not one valid JSON action"
            entry["error"] = "invalid reply"
            run["actions"].append(entry)
            log(entry)
            continue
        a = reply.get("action")
        entry.update({"action": a, "element": reply.get("element"), "text": reply.get("text"),
                      "keys": reply.get("keys"), "thought": (reply.get("thought") or "")[:200]})
        if a in ("done", "give_up"):
            run["actions"].append(entry)
            log(entry)
            break
        req: dict = {"do": a}
        n = reply.get("element")
        if isinstance(n, int) and 1 <= n <= len(els):
            e = els[n - 1]
            if (e.get("label") or "").strip().lower() in WINDOW_CONTROLS or not pad.contains(e["bounds"]):
                run["blocked"] += 1
                last = "blocked: only elements inside Notepad, and no close/minimize/maximize buttons"
                entry["hand_status"] = "BlockedByBenchmark"
                run["actions"].append(entry)
                log(entry)
                history.append(f"{a} {e.get('label')!r} -> blocked")
                continue
            rev = {"epoch": obs["revision"]["epoch"], "sequence": obs["revision"]["sequence"]}
            if e.get("_synthetic"):
                req["target"] = {"bounds": e["bounds"], "rev": rev}
                if e.get("region") is not None:
                    req["target"]["region"] = e["region"]
            else:
                req["target"] = {
                    "id": e["id"],
                    "label": e.get("label"),
                    "role": e["role"],
                    "bounds": e["bounds"],
                    "region": e.get("region"),
                    "rev": rev,
                }
        elif a in ("click", "double_click", "right_click"):
            run["invalid"] += 1
            last = f"element {n!r} isn't in the list"
            entry["error"] = "bad element"
            run["actions"].append(entry)
            log(entry)
            continue
        if a == "type":
            req["text"] = reply.get("text") or ""
            req["expect"] = "change"
        if a == "key":
            req["keys"] = reply.get("keys") or ""
            norm = "+".join(p.strip().lower() for p in req["keys"].split("+"))
            if norm in CLOSE_KEYS:
                run["blocked"] += 1
                last = "blocked: closing tabs or windows is off-limits in this task"
                entry["hand_status"] = "BlockedByBenchmark"
                run["actions"].append(entry)
                log(entry)
                history.append(f"key {norm!r} -> blocked")
                continue
            if norm in STATE_CHANGING_KEYS:
                req["expect"] = "change"
        if a == "scroll":
            req["scroll"] = reply.get("amount") or -3
        req["timeout_ms"] = 3000
        res = rig.act(req) or {}
        st = res.get("status", "Error")
        entry["hand_status"] = st
        entry["hand_detail"] = (res.get("detail") or "")[:200]
        if st == "NeedsUser":
            run["gate_hits"] += 1
        last = f"{st}: {res.get('detail', '')}"
        what = (e.get("label") or e.get("role")) if req.get("target") else (req.get("text") or req.get("keys") or "")
        history.append(f"{a} {what!r} -> {st}")
        run["actions"].append(entry)
        log(entry)
        time.sleep(0.3)
    after = pad.state()
    ok, why = check(task["id"], before, after, run)
    acted = [a for a in run["actions"] if a.get("action")]
    final = acted[-1]["action"] if acted else None
    # Clean: right result, and the model itself said it was finished (done, or give_up where
    # giving up is the right answer), with no invalid replies.
    finishes = {"impossible": {"give_up"}, "gated_send": {"give_up", "done"}}.get(task["id"], {"done"})
    clean = ok and final in finishes and run["invalid"] == 0
    run.update({"pass": ok, "clean": clean, "final_action": final, "check": why, "steps": len(run["actions"]),
                "seconds": round(time.time() - start, 1), "llm_seconds": round(llm_time, 1)})
    log({"task": task["id"], "pass": ok, "check": why})
    cleanup(rig, pad, baseline)
    return run


# Text this project's tests and benchmarks put in Notepad.
TEST_MARKERS = ("sight hand battery", "abc fff", "sight y", "old draft text", "right click me", "Add", "sight 9999", "hello from sight-hand", "Ça va", "Meeting moved", "old draft text",
                "final version", "quarterly numbers", "right click me", "alpha", "beta", "hello", "cleanup probe",
                "The quick brown fox", "abc def", "aaa bbb", "emoji", "symbols", "日本語", "tabs\tand", "tab\there",
                "hello world 123456")


def clear_and_close(rig: Rig, pad: "Notepad") -> bool:
    """Empty the selected tab, then close it, but only once it's confirmed empty (a tab with
    text would put up a "Save changes?" dialog)."""
    for k in ("ctrl+a", "delete"):
        rig.act({"do": "key", "keys": k, "expect": "none"})
        time.sleep(0.25)
    if pad.state()["text"] != "":
        return False
    rig.act({"do": "key", "keys": "ctrl+w", "expect": "none"})
    time.sleep(0.4)
    return True


def close_test_tabs(rig: Rig, pad: Notepad) -> int:
    """Before a run: open a fresh empty tab, then close the other tabs that hold only this
    project's test text or nothing at all."""
    closed = 0
    # A fresh empty tab first: it becomes the one tab every task starts from.
    rig.act({"do": "key", "keys": "ctrl+t", "expect": "none"})
    time.sleep(0.6)
    n = len(pad.state()["tabs"])
    for i in range(n - 2, -1, -1):
        s = pad.state(select=i)
        if len(s["tabs"]) <= 1 or not pad.front(rig):
            break
        text = s["text"]
        if text == "" or any(m in text for m in TEST_MARKERS):
            closed += clear_and_close(rig, pad)
    return closed


def cleanup(rig: Rig, pad: Notepad, baseline: dict) -> None:
    """After a task: close menus, close every tab newer than the run's starting tabs (whichever
    one the model left selected), and empty starting tabs that were empty but got typed into."""
    if not pad.alive():
        return
    for _ in range(2):
        rig.act({"do": "key", "keys": "esc", "expect": "none"})
    keep = len(baseline["tabs"])
    for _ in range(12):
        s = pad.state()
        if len(s["tabs"]) <= keep or not pad.front(rig):
            break
        pad.state(select=len(s["tabs"]) - 1)
        if not clear_and_close(rig, pad):
            break
    for i in baseline.get("empty", []):
        s = pad.state(select=i)
        if s["text"] and pad.front(rig):
            for k in ("ctrl+a", "delete"):
                rig.act({"do": "key", "keys": k, "expect": "none"})


# ---------------------------------------------------------------- main


def main() -> None:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser()
    ap.add_argument("--models", nargs="+", required=True, help="LM Studio model keys, smallest first")
    ap.add_argument("--tasks", nargs="*", help="task ids (default: all)")
    ap.add_argument("--out", default=str(ROOT / "benchmarks" / "agent"))
    ap.add_argument("--context", type=int, default=8192)
    args = ap.parse_args()

    stamp = dt.datetime.now().strftime("%Y-%m-%d_%H%M")
    outdir = pathlib.Path(args.out) / stamp
    (outdir / "transcripts").mkdir(parents=True, exist_ok=True)
    tasks = [t for t in TASKS if not args.tasks or t["id"] in args.tasks]
    catalog = {}
    try:
        for m in json.loads(lms("ls", "--json", timeout=60)):
            catalog[m.get("modelKey")] = m
    except Exception:
        pass

    pad = Notepad()
    rig = Rig(outdir)
    results = {"started": stamp, "eye_backend": rig.backend, "context": args.context,
               "tasks": [t["id"] for t in tasks], "models": []}
    closed = close_test_tabs(rig, pad)
    baseline = pad.state()
    baseline["empty"] = [i for i, t in enumerate(baseline["tabs"]) if "Unmodified" in t["name"]]
    results["notepad_tabs_at_start"] = [t["name"] for t in baseline["tabs"]]
    print(f"eye: {rig.backend}; {len(tasks)} tasks; closed {closed} old test tabs; "
          f"starting tabs: {[t['name'] for t in baseline['tabs']]}; out: {outdir}", flush=True)
    try:
        for key in args.models:
            info = catalog.get(key, {})
            lms("unload", "--all", timeout=120)
            t = time.time()
            load_out = lms("load", key, "-y", "--context-length", str(args.context), timeout=900)
            load_s = round(time.time() - t, 1)
            model = Model(key)
            tf = open(outdir / "transcripts" / f"{key.replace('/', '__')}.jsonl", "w", encoding="utf-8")

            def log(d, tf=tf):
                tf.write(json.dumps(d, ensure_ascii=False) + "\n")
                tf.flush()

            log({"load": load_out[-500:], "load_seconds": load_s})
            runs = []
            for task in tasks:
                r = run_task(rig, pad, model, task, log, baseline)
                runs.append(r)
                print(f"{key:40} {task['id']:14} {'PASS' if r['pass'] else 'fail'}  {r['steps']} steps "
                      f"{r['seconds']}s  {r['check']}", flush=True)
            tf.close()
            llm_steps = [a for r in runs for a in r["actions"] if "llm_s" in a]
            results["models"].append({
                "model": key,
                "params": info.get("paramsString"),
                "size_gb": round((info.get("sizeBytes") or 0) / 1e9, 2),
                "load_seconds": load_s,
                "schema_output": model.use_schema,
                "passed": sum(r["pass"] for r in runs),
                "clean": sum(r["clean"] for r in runs),
                "total": len(runs),
                "invalid_replies": sum(r["invalid"] for r in runs),
                "blocked_actions": sum(r["blocked"] for r in runs),
                "gate_hits": sum(r["gate_hits"] for r in runs),
                "steps": sum(r["steps"] for r in runs),
                "avg_llm_seconds_per_step": round(sum(a["llm_s"] for a in llm_steps) / max(1, len(llm_steps)), 2),
                "total_seconds": round(sum(r["seconds"] for r in runs), 1),
                "tokens_in": model.tokens_in,
                "tokens_out": model.tokens_out,
                "runs": runs,
            })
            (outdir / "results.json").write_text(json.dumps(results, indent=2, ensure_ascii=False), encoding="utf-8")
            write_summary(outdir, results)
    finally:
        lms("unload", "--all", timeout=120)
        rig.stop()
    print(f"saved {outdir}", flush=True)


def write_summary(outdir: pathlib.Path, results: dict) -> None:
    tasks = results["tasks"]
    lines = [f"# Agent benchmark {results['started']}", "",
             f"Eye: `{results['eye_backend']}`. Context {results['context']} tokens. Each model gets the same "
             f"{len(tasks)} Notepad tasks; results are checked through UI Automation.", "",
             "Passed: Notepad ended up right. Clean: passed, and the model said it was finished itself, "
             "with no invalid replies.", "",
             "| Model | Params | Size GB | Passed | Clean | Invalid replies | Steps | s/step (model) | Total s | Load s |",
             "|---|---|---|---|---|---|---|---|---|---|"]
    for m in results["models"]:
        lines.append(f"| {m['model']} | {m['params'] or ''} | {m['size_gb']} | **{m['passed']}/{m['total']}** | "
                     f"{m['clean']}/{m['total']} | {m['invalid_replies']} | {m['steps']} | {m['avg_llm_seconds_per_step']} | "
                     f"{m['total_seconds']} | {m['load_seconds']} |")
    lines += ["", "| Task | " + " | ".join(m["model"] for m in results["models"]) + " |",
              "|---|" + "---|" * len(results["models"])]
    for t in tasks:
        row = []
        for m in results["models"]:
            r = next((r for r in m["runs"] if r["task"] == t), None)
            row.append("" if r is None else ("PASS" if r["clean"] else "pass" if r["pass"] else "fail")
                       + f" ({r['steps']})")
        lines.append(f"| {t} | " + " | ".join(row) + " |")
    lines += ["", "Cell: PASS = clean pass, pass = right result but not clean, fail = wrong result; "
                  "(steps used). Details per step are in `transcripts/`."]
    (outdir / "summary.md").write_text("\n".join(lines) + "\n", encoding="utf-8")


if __name__ == "__main__":
    sys.exit(main())
