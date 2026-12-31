"""The same tasks for another assistant (Skydive) or a person, recorded and judged like our own runs.

    python hand/tools/assistant_bench/side_by_side.py run --who skydive --round basic
    python hand/tools/assistant_bench/side_by_side.py run --who person --round basic
    python hand/tools/assistant_bench/side_by_side.py answers <folder>

`run` opens each task in the same clean Firefox as our tests, puts its words on the clipboard and records the main screen.
Ctrl+Alt+N marks the moment the task is sent, and again the moment it is finished. Nothing here clicks, types or reads the other
assistant: a person gives it the task. What it answered is filled in afterwards (`answers`), read off the video, so that no
minute of a limited allowance is spent on it.
"""
from __future__ import annotations

import argparse
import ctypes
import datetime as dt
import json
import pathlib
import subprocess
import time
import winsound
from ctypes import wintypes

import bench
import desktop_run as dr
import pause_key
import real_sites
from assistant_tasks import ANSWER_HINT
from recorder import Recorder

OUT = bench.ROOT / "benchmarks" / "side_by_side"
ROUNDS = {
    "basic": [r[0] for r in real_sites._ACTS3],
    # longer, or with more in the way; all from the open sets, whose checks have been used for weeks
    "stress": ["act2_sample_page", "job_books_compare", "act2_cart_breadboard", "job_hockey_best_year", "act2_formy", "job_two_packages"],
}


def words_for(prompt: str) -> str:
    """The task without the words that only our own agent's reply format needs."""
    return "Use only the Firefox window that is open. " + prompt.replace(ANSWER_HINT, " Show the answer in your reply.")


def rows_of(names: list[str]) -> list[tuple]:
    known = {r[0]: r for s in ("jobs", "acts", "acts2", "acts3") for r in real_sites.SETS[s]}  # never a hidden set
    return [known[n] for n in names]


def may_start(used: float, budget: float, cap: float) -> bool:
    """Whether a task that takes as long as it may still fits. All time counts: listening may use up the allowance too."""
    return used + cap <= budget


def judge(run: dict, answer: str) -> dict:
    task = real_sites.build(rows_of([run["task"]])[0])
    actions = [{"action": "done", "thought": answer}] if answer else []
    ok, detail = task["check"](run["final_state"], actions)
    return {**run, "answer": answer, "pass": ok and not run["over"], "check": detail + (", over the time limit" if run["over"] else "")}


class Key:
    """Ctrl+Alt+N, wherever the focus is."""

    def __init__(self):
        self.user32 = ctypes.WinDLL("user32")
        if not self.user32.RegisterHotKey(None, 7, 0x4000 | 0x0002 | 0x0001, 0x4E):
            raise SystemExit("Ctrl+Alt+N is used by another program")

    def pressed(self) -> bool:
        msg = wintypes.MSG()
        hit = False
        while self.user32.PeekMessageW(ctypes.byref(msg), None, 0x0312, 0x0312, 1):
            hit = True
        return hit

    def wait(self, limit: float | None = None) -> bool:
        """False when the limit passes first."""
        until = time.time() + limit if limit else None
        while not self.pressed():
            if until and time.time() > until:
                return False
            time.sleep(0.02)
        return True


def one(row: tuple, key: Key, out: pathlib.Path, cap: float, n: int) -> dict:
    task = real_sites.build(row)
    proc, profile, hwnd = dr.open_firefox(task["page"])
    rec = None
    try:
        subprocess.run(["clip"], input=words_for(task["prompt"]).encode("ascii"), check=True)
        video = out / f"{n:02d}_{task['id']}.mkv"
        rec = Recorder(video)
        key.pressed()  # a press left over
        winsound.Beep(900, 120)
        print(f"{n}. {task['id']}: the task is on the clipboard. Paste it, press Ctrl+Alt+N and send it.", flush=True)
        key.wait()
        sent = time.time()
        over = not key.wait(cap)
        if over:
            winsound.Beep(500, 900)
            print("   Time is up: stop it, then press Ctrl+Alt+N.", flush=True)
            key.wait()
        ended = time.time()
        time.sleep(1.5)
        title = dr.window_title(hwnd)
        state = {"url": dr.last_address(profile, title=title), "title": title}
        return {"task": task["id"], "seconds": round(ended - sent, 1), "over": over, "sent_at": sent, "ended_at": ended,
                "video": video.name, "video_began": rec.started(), "final_state": state}
    finally:
        if rec:
            rec.stop()
        dr.close_firefox(proc, profile, hwnd)


def run(args) -> None:
    if pause_key.test_runs() and not pause_key.paused():
        raise SystemExit("our own tests are running on this screen: wait for them, or pause them with Ctrl+Alt+P")
    rows = [r for r in rows_of(ROUNDS[args.round]) if args.filter in r[0]]
    missing = [r[0] for r in rows if not real_sites.reachable(r[1], tries=1)]
    if missing:
        print("not reachable, left out:", ", ".join(missing))
    out = pathlib.Path(args.out) / f"{dt.datetime.now():%Y-%m-%d_%H%M}_{args.who}_{args.round}"
    out.mkdir(parents=True)
    key, done, began = Key(), [], None
    try:
        for n, row in enumerate((r for r in rows if r[0] not in missing), 1):
            used = args.used * 60 + (time.time() - began if began else 0)
            if not may_start(used, args.budget * 60, args.cap):
                print(f"stopped before {row[0]}: {used / 60:.1f} of {args.budget:g} minutes are used")
                break
            began = began or time.time()
            done.append(one(row, key, out, args.cap, n))
            (out / "runs.json").write_text(json.dumps({"who": args.who, "round": args.round, "cap": args.cap, "runs": done}, indent=1), encoding="utf-8")
            print(f"   {done[-1]['seconds']} s. Used so far: {args.used + (time.time() - began) / 60:.1f} minutes", flush=True)
    finally:
        print(f"Saved in {out}. Close or mute the other assistant now.")


def answers(args) -> None:
    path = pathlib.Path(args.folder) / "runs.json"
    data = json.loads(path.read_text(encoding="utf-8"))
    for i, r in enumerate(data["runs"]):
        if "answer" not in r:
            data["runs"][i] = judge(r, input(f"{r['task']} ({r['video']}), its answer as shown, empty for none: ").strip())
            path.write_text(json.dumps(data, indent=1), encoding="utf-8")
    for r in data["runs"]:
        print(f"{'PASS' if r['pass'] else 'FAIL'} {r['seconds']:6.1f} s  {r['task']}: {r['check']}")
        if r["pass"] and r["task"] in real_sites._LAST_LOOK:
            print("       look at the end of the video too: the answer is the same with the wrong thing in the cart (E129)")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(required=True)
    r = sub.add_parser("run")
    r.add_argument("--who", required=True, choices=["skydive", "person", "rehearsal"])
    r.add_argument("--round", choices=sorted(ROUNDS), default="basic")
    r.add_argument("--filter", default="")
    r.add_argument("--cap", type=float, default=150, help="seconds one task may take")
    r.add_argument("--budget", type=float, default=55, help="minutes of the allowance to use in all")
    r.add_argument("--used", type=float, default=0, help="minutes used by earlier rounds")
    r.add_argument("--out", default=str(OUT), help="folder for the videos and times")
    r.set_defaults(do=run)
    a = sub.add_parser("answers")
    a.add_argument("folder")
    a.set_defaults(do=answers)
    args = ap.parse_args()
    args.do(args)


if __name__ == "__main__":
    main()
