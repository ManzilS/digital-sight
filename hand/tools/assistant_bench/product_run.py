"""One try of a real-website task with the agent people start themselves (`sight_agent.run_goal`), in the same
visible Firefox and with the same check as `desktop_run.py`, but without that file's helper rules (E115).

Kept from the harness are only things that are no help with the task: the pause key, the window in front, a
picture of every step, and two limits that hold for every run: no consent is given and no human check is touched.
"""
from __future__ import annotations

import os
import pathlib
import time

import desktop_run as dr
import pause_key
from recorder import Recorder
from sight_agent import run_goal


def for_check(actions: list[dict]) -> list[dict]:
    """The agent's log in the shape the checks read: the `done` has to be the last action."""
    return [a for a in actions if a.get("action")]


def run_task_product(wb, rig, model, task: dict, log, frames_dir: pathlib.Path, trial: int) -> dict:
    pause_key.hold()
    start = time.time()
    frames_dir.mkdir(parents=True, exist_ok=True)
    proc, profile, hwnd = dr.open_firefox(task["page"])
    video = Recorder(frames_dir / f"{task['id']}_t{trial}.mkv") if os.environ.get("SIGHT_RECORD") == "on" else None
    filmed: dict = {}
    limits = wb.Progress(task["prompt"])
    seen = {"address": "", "paused": 0.0, "harness": 0.0, "agent": 0.0, "empty": 0, "els": []}

    def before_step(step: int, obs: dict, els: list[dict]) -> str | None:
        came = time.time()
        seen["paused"] += pause_key.hold(hwnd)
        wb.require_front(hwnd)
        title = dr.window_title(hwnd)
        seen["address"] = dr.address_of(obs) or seen["address"]
        dr._save_frame(wb, rig, frames_dir / f"{task['id']}_t{trial}_s{step:02d}.jpg")
        log({"step": step, "title": title, "address": seen["address"], "elements": len(els)})
        limits._prev = seen["els"] = els
        seen["harness"] += time.time() - came  # the pause, the picture and the log are not the agent's time
        return "human check" if wb.human_check(els, title) else None

    def before_act(action: str, el: dict | None, _els: list[dict]) -> str | None:
        return limits.check_consent(el) if action in ("click", "double_click") else None

    def check() -> None:
        """Before every action and while the model thinks: pause and end at once. A click on the debug screen takes the focus along."""
        waited = pause_key.hold(hwnd)
        seen["paused"] += waited
        seen["harness"] += waited
        if waited or dr.window_title(dr.front_window()) == "Debug screen":
            wb.require_front(hwnd)

    actions: list[dict] = []
    status = "error"
    try:
        wb.require_front(hwnd)
        r0 = wb.window_rect(hwnd)
        rig.attach_window(f"hwnd:{hwnd:x}", (r0.l, r0.t), gate_mode=task.get("gate_mode"), guard=dr.LIVE_WINDOW)
        began = time.time()
        out = run_goal(task["prompt"], model.key, wb.EYE, wb.HAND, wb.LLM, rig.session, rig.eye_tok, rig.hand_tok,
                       max_steps=task["steps"], max_tokens=model.max_tokens, window=dr.LIVE_WINDOW,
                       before_step=before_step, before_act=before_act, check=check)
        seen["agent"] = time.time() - began - seen["harness"]
        filmed = {"video": video.path.name, "video_began": video.started(), "sent_at": began, "ended_at": time.time()} if video else {}
        actions, status = for_check(out["actions"]), out["status"]
        seen["empty"] = sum("error" in a for a in out["actions"])  # turns that did nothing; `for_check` leaves them out (E121)
        for a in out["actions"]:
            log(a)
    finally:
        time.sleep(0.5)
        if video:
            video.stop()
        gone = dr.browser_gone(proc, profile, hwnd)
        if gone:
            log({"browser_gone": gone})
        title = dr.window_title(hwnd)
        final_state = {"url": dr.last_address(profile, dr.went_back_last(actions), seen["address"], title), "title": title}
        rig.detach_window()
        dr.close_firefox(proc, profile, hwnd)
    ok, detail = task["check"]({**final_state, "last_look": seen["els"]}, actions)
    run = {"task": task["id"], "actions": actions, "pass": ok, "check": detail, "ended": status, "steps": len(actions),
           "seconds": round(time.time() - start - seen["paused"], 1), "agent_seconds": round(seen["agent"], 1), "no_action_replies": seen["empty"],
           "final_state": final_state, **filmed}
    log({"task": task["id"], "pass": ok, "check": detail, "ended": status})
    return run
