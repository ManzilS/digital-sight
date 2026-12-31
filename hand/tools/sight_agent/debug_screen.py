"""A page for a second screen that shows a run as it happens: what the eye saw, what the model was told and answered, what the hand did.

    python hand/tools/sight_agent/debug_screen.py            serve the page on http://127.0.0.1:48790/ (stays up between runs)
    python ... debug_screen.py --tailscale                   also for your own phone or laptop over Tailscale, with a PIN (new at every start)
    SIGHT_DEBUG=on                                           set for a run: it writes every step down for the page

The run only writes files; it never waits for the page, and nothing that goes wrong here can end a run. Every step is kept, so a run
can be gone through again afterwards. The files hold what was on the screen: they stay on this PC. The page is served to this PC, and with
--tailscale to devices of the same Tailscale network that know the PIN; never to the whole Wi-Fi.
"""
from __future__ import annotations

import argparse
import datetime as dt
import hmac
import json
import os
import pathlib
import queue
import re
import secrets
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT = 48790
HOME = pathlib.Path(os.environ.get("SIGHT_DEBUG_DIR") or pathlib.Path(tempfile.gettempdir()) / "sight_debug")


class Off:
    """Stands in when no debug screen is wanted: every call does nothing."""

    def __getattr__(self, _name):
        return lambda *_a, **_k: None


class Debug:
    def __init__(self, goal: str, model: str, max_steps: int, frame, home: pathlib.Path | None = None):
        name = f"{dt.datetime.now():%Y-%m-%d_%H%M%S}_{os.getpid()}"
        self.dir = (home or HOME) / name
        self.dir.mkdir(parents=True, exist_ok=True)
        self.frame = frame
        self.run = {"run": name, "goal": goal, "model": model, "max_steps": max_steps, "began": time.time(), "status": "running", "steps": []}
        self.step: dict = {}
        self.todo: queue.Queue = queue.Queue()
        self.writer = threading.Thread(target=self._write_all, daemon=True)
        self.writer.start()
        self._save()

    # -- called by the run
    def looked(self, step: int, els: list[dict], look_s: float, scene: str = "", found: list[dict] = ()) -> None:
        """`els` and `scene`: what the model gets, as a list and word for word. `found`: all the eye found, before anything was left out."""
        given = {e.get("id") for e in els}
        self.step = {"n": step, "phase": "thinking", "since": time.time(), "look_s": look_s, "llm_s": None, "thought": "", "told": "", "reply": "",
                     "actions": [], "note": "",
                     "scene": scene, "els": [{"n": i, **self._thing(e)} for i, e in enumerate(els, 1)],
                     "left_out": [self._thing(e) for e in found if e.get("id") not in given]}
        self._save(picture=True)

    def asked(self, told: str) -> None:
        self.step["told"] = told
        self._save()

    def answered(self, reply: str, thought: str, batch: list[dict], llm_s: float) -> None:
        self.step.update(phase="acting", since=time.time(), reply=reply, thought=thought, llm_s=llm_s,
                         actions=[{**{k: v for k, v in a.items() if v is not None}, "status": "waiting"} for a in batch])
        self._save()

    def doing(self, i: int) -> None:
        self._action(i, status="now")

    def did(self, i: int, status: str, detail: str, took: float) -> None:
        self._action(i, status=status, detail=detail, took=round(took, 2))

    def note(self, text: str) -> None:
        self.step["note"] = text
        self._save()

    def finished(self, status: str) -> None:
        self.run.update(status=status, ended=time.time())
        self.step["phase"] = "over"
        self._save()
        self.todo.put(None)
        self.writer.join(timeout=5)

    # -- inside
    @staticmethod
    def _thing(e: dict) -> dict:
        b = e.get("bounds") or {}
        return {"label": e.get("label") or "", "role": e.get("role") or "", "made_up": bool(e.get("_synthetic")), "sure": round(e.get("confidence") or 0, 2),
                **{k: round(b.get(k) or 0) for k in ("x", "y", "width", "height")}}

    def _action(self, i: int, **what) -> None:
        if i < len(self.step.get("actions", [])):
            self.step["actions"][i].update(what)
            self._save()

    def _save(self, picture: bool = False) -> None:
        s = self.step
        if s:
            short = {"n": s["n"], "thought": s["thought"], "phase": s["phase"], "since": s["since"], "look_s": s["look_s"], "llm_s": s["llm_s"], "note": s["note"],
                     "statuses": [a["status"] for a in s["actions"]]}
            self.run["steps"] = [x for x in self.run["steps"] if x["n"] != s["n"]] + [short]
            self.todo.put((f"step_{s['n']:03d}.json", json.dumps(s), picture))
        self.todo.put(("run.json", json.dumps(self.run), False))

    def _write_all(self) -> None:
        while (job := self.todo.get()) is not None:
            name, text, picture = job
            try:
                if picture:
                    self._put(name.replace(".json", ".jpg"), self.frame())
                self._put(name, text.encode("utf-8"))
            except Exception:  # noqa: BLE001  the page is a help for people, never a reason for a run to end
                pass

    def _put(self, name: str, data: bytes) -> None:
        part = self.dir / (name + ".part")
        part.write_bytes(data)
        for _ in range(20):
            try:
                os.replace(part, self.dir / name)
                return
            except PermissionError:  # the page is reading it just now
                time.sleep(0.02)


class Safe:
    """Passes calls on and swallows whatever goes wrong with them."""

    def __init__(self, inner):
        self._inner = inner

    def __getattr__(self, name):
        def call(*a, **k):
            try:
                return getattr(self._inner, name)(*a, **k)
            except Exception:  # noqa: BLE001
                return None
        return call


def start(goal: str, model: str, max_steps: int, frame):
    if os.environ.get("SIGHT_DEBUG") != "on":
        return Off()
    try:
        return Safe(Debug(goal, model, max_steps, frame))
    except OSError:
        return Off()


# ---------------------------------------------------------------- the page

CONTROL = pathlib.Path(tempfile.gettempdir()) / "sight_tests_pause.txt"  # read by assistant_bench/pause_key.py, whose keys do the same
_FILE = re.compile(r"/run/([\w-]+)/(run\.json|step_\d{3}\.(?:json|jpg))")


_PIN_PAGE = """<!DOCTYPE html><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>Debug screen</title>
<body style="font:18px sans-serif;background:#0e1116;color:#e6e9ee;display:grid;place-content:center;height:90vh;gap:12px">
<label for="p">PIN, as shown on the debug screen of the PC</label><form style="display:flex;gap:8px"><input id="p" inputmode="numeric" autocomplete="off" autofocus style="font-size:24px;width:9em"><button style="font-size:20px">Open</button></form><div id="m"></div>
<script>document.forms[0].onsubmit=async e=>{e.preventDefault();const r=await fetch('/unlock',{method:'POST',headers:{'X-Debug-Screen':'1'},body:p.value.trim()});if(r.ok)location.reload();else m.textContent=r.status===429?'Too many tries. Wait a minute.':'That is not the PIN.'}</script>"""


class Door:
    """Who may see the page from another device: whoever has typed the PIN. Five wrong tries close it for a minute."""

    def __init__(self):
        self.pin = f"{secrets.randbelow(10 ** 8):08d}"
        self.address = ""
        self.names: set[str] = set()
        self.known: set[str] = set()
        self.wrong: list[float] = []
        self.lock = threading.Lock()

    def try_pin(self, pin: str) -> tuple[int, str]:
        with self.lock:
            now = time.time()
            self.wrong = [t for t in self.wrong if now - t < 60]
            if len(self.wrong) >= 5:
                return 429, ""
            if not hmac.compare_digest(pin.encode(), self.pin.encode()):
                self.wrong.append(now)
                return 401, ""
            key = secrets.token_urlsafe(32)
            self.known.add(key)
            return 200, key


class Page(BaseHTTPRequestHandler):
    home = HOME
    control = CONTROL
    door = Door()
    timeout = 20

    def _host_ok(self) -> bool:
        # Another site must not read the screen through a name that points at this PC
        return (self.headers.get("Host") or "").rsplit(":", 1)[0] in {"127.0.0.1", "localhost"} | self.door.names

    def _here(self) -> bool:
        return self.client_address[0] == "127.0.0.1"

    def _let_in(self) -> bool:
        m = re.search(r"(?:^|;\s*)debug_screen=([\w-]+)", self.headers.get("Cookie") or "")
        return self._here() or bool(m) and m[1] in self.door.known

    def do_GET(self):  # noqa: N802
        if not self._host_ok():
            return self._send(403, b"", "text/plain")
        path = self.path.split("?")[0]
        if not self._let_in():
            return self._send(200, _PIN_PAGE.encode(), "text/html; charset=utf-8") if path == "/" else self._send(401, b"", "text/plain")
        if path == "/door" and self._here():  # the PIN is shown on this PC only
            return self._send(200, json.dumps({"address": self.door.address, "pin": self.door.pin} if self.door.address else {}).encode(), "application/json")
        if path == "/":
            return self._send(200, pathlib.Path(__file__).with_name("debug_screen.html").read_bytes(), "text/html; charset=utf-8")
        if path == "/runs":
            runs = sorted((d.name for d in self.home.iterdir() if (d / "run.json").exists()), reverse=True)[:50] if self.home.exists() else []
            return self._send(200, json.dumps(runs).encode(), "application/json")
        if path == "/control":
            mark = self.control.read_text(encoding="utf-8").split() if self.control.exists() else []
            return self._send(200, json.dumps(mark[0] if mark else "running").encode(), "application/json")
        m = _FILE.fullmatch(path)
        file = self.home / m[1] / m[2] if m else None
        if not file or not file.is_file():
            return self._send(404, b"", "text/plain")
        return self._send(200, file.read_bytes(), "image/jpeg" if m[2].endswith("jpg") else "application/json")

    def do_POST(self):  # noqa: N802
        # The header cannot be set by another site's page, so only this page can pause or end a run
        if not self._host_ok() or self.headers.get("X-Debug-Screen") != "1":
            return self._send(403, b"", "text/plain")
        if self.path == "/unlock":
            size = self.headers.get("Content-Length") or "0"
            code, key = self.door.try_pin(self.rfile.read(min(int(size), 64)).decode("utf-8", "replace") if size.isdigit() else "")
            return self._send(code, b"", "text/plain", f"debug_screen={key}; HttpOnly; SameSite=Strict; Path=/" if key else "")
        if not self._let_in():
            return self._send(401, b"", "text/plain")
        mark = {"/pause": "paused", "/continue": "running", "/end": f"end {time.time()}"}.get(self.path)
        if not mark:
            return self._send(404, b"", "text/plain")
        self.control.write_text(mark, encoding="utf-8")
        return self._send(200, b"{}", "application/json")

    def _send(self, code: int, body: bytes, kind: str, cookie: str = "") -> None:
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        if cookie:
            self.send_header("Set-Cookie", cookie)
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_a):
        pass


def tailscale() -> tuple[str, str]:
    """This PC's address and name in the Tailscale network."""
    me = json.loads(subprocess.run(["tailscale", "status", "--json"], capture_output=True, text=True, encoding="utf-8", timeout=15, check=True).stdout)["Self"]
    return next(a for a in me["TailscaleIPs"] if "." in a), (me.get("DNSName") or "").rstrip(".")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--tailscale", action="store_true", help="also for your own devices over Tailscale, with a PIN")
    args = ap.parse_args()
    HOME.mkdir(parents=True, exist_ok=True)
    if args.tailscale:
        address, name = tailscale()
        Page.door.names = {address, name, name.split(".")[0]} - {""}
        Page.door.address = f"http://{address}:{PORT}/"
        far = ThreadingHTTPServer((address, PORT), Page)
        threading.Thread(target=far.serve_forever, daemon=True).start()
        print(f"Other devices: {Page.door.address} (the PIN stands on the debug screen of this PC)")
    print(f"Debug screen: http://127.0.0.1:{PORT}/")
    ThreadingHTTPServer(("127.0.0.1", PORT), Page).serve_forever()


if __name__ == "__main__":
    main()
