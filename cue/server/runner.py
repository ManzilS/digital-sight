"""Background autonomous goal runner with SSE event broadcast and JSONL persistence.

Reuses `scene_text.py` (`select_and_format_scene`) and `sight_agent.py`
(`build_system_prompt`, `parse_reply`, `strip_premature_done`, `StuckTracker`,
`SCHEMA`) so Cue runs the exact same perception + action loop as the CLI agent.
"""

from __future__ import annotations

import asyncio
import copy
import json
import sys
import threading
import time
import uuid
from pathlib import Path
from typing import Any, Callable

REPO_ROOT = Path(__file__).resolve().parents[2]
_BENCH_DIR = str(REPO_ROOT / "hand" / "tools" / "agent_bench")
_AGENT_DIR = str(REPO_ROOT / "hand" / "tools" / "sight_agent")
for _p in (_BENCH_DIR, _AGENT_DIR):
    if _p not in sys.path:
        sys.path.insert(0, _p)

import second_look  # noqa: E402
import shortcuts  # noqa: E402
from llm_providers import parse_model_ref, told_not_to_think  # noqa: E402
from scene_text import select_and_format_scene  # noqa: E402
from sight_agent import (  # noqa: E402
    NOTES_KEPT,
    SCHEMA,
    StuckTracker,
    bad_reply,
    batch_signature,
    build_system_prompt,
    notes_line,
    own_window_x,
    page_buttons_only,
    parse_reply,
    screen_fingerprint,
    strip_premature_done,
)

from cue.server.clients import EyeClient, HandClient, LlmClient, UpstreamError
from cue.server.mock_backend import MockBackend


def _now_ms() -> int:
    return int(time.time() * 1000)


def estimate_tokens(text: str) -> int:
    """Rough token estimate (~4 chars per token) for the Scene Text Inspector."""
    if not text:
        return 0
    return max(1, (len(text) + 3) // 4)


class EventBus:
    """Thread-safe pub/sub bus bridging the synchronous runner thread to async SSE clients."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._subscribers: list[tuple[asyncio.AbstractEventLoop, asyncio.Queue[dict[str, Any]]]] = []

    def subscribe(self, loop: asyncio.AbstractEventLoop) -> asyncio.Queue[dict[str, Any]]:
        q: asyncio.Queue[dict[str, Any]] = asyncio.Queue(maxsize=256)
        with self._lock:
            self._subscribers.append((loop, q))
        return q

    def unsubscribe(self, q: asyncio.Queue[dict[str, Any]]) -> None:
        with self._lock:
            self._subscribers = [(lp, sq) for lp, sq in self._subscribers if sq is not q]

    def publish(self, event: str, data: dict[str, Any]) -> None:
        payload = {"event": event, "data": data, "timestamp_ms": _now_ms()}
        with self._lock:
            subs = list(self._subscribers)
        for loop, q in subs:
            if loop.is_closed():
                continue

            def _put(queue: asyncio.Queue[dict[str, Any]] = q, item: dict[str, Any] = payload) -> None:
                try:
                    queue.put_nowait(item)
                except asyncio.QueueFull:
                    try:
                        queue.get_nowait()
                        queue.put_nowait(item)
                    except Exception:
                        pass

            try:
                loop.call_soon_threadsafe(_put)
            except RuntimeError:
                pass


class GoalRunner:
    """Coordinates autonomous multi-step runs with pause/resume/stop and JSONL persistence."""

    def __init__(
        self,
        *,
        mock_mode: bool,
        mock_backend: MockBackend | None,
        eye_client: EyeClient,
        hand_client: HandClient,
        llm_client: LlmClient,
        event_bus: EventBus,
        get_active_session: Callable[[], str | None],
        set_active_session: Callable[[str | None], None],
        runs_path: Path | None = None,
    ) -> None:
        self.mock_mode = mock_mode
        self.mock_backend = mock_backend
        self.eye = eye_client
        self.hand = hand_client
        self.llm = llm_client
        self.events = event_bus
        self._get_active_session = get_active_session
        self._set_active_session = set_active_session
        self.runs_path = runs_path or (REPO_ROOT / "cue" / "data" / "runs.jsonl")

        self._lock = threading.RLock()
        self._state = "idle"
        self._current_run: dict[str, Any] | None = None
        self._thread: threading.Thread | None = None
        self._stop_event = threading.Event()
        self._pause_event = threading.Event()
        self._pause_event.set()  # set = not paused
        self._runs_by_id: dict[str, dict[str, Any]] = {}
        self._run_order: list[str] = []  # oldest -> newest

        self._load_persisted_runs()

    # ------------------------------------------------------------------
    # Persistence
    # ------------------------------------------------------------------

    def _load_persisted_runs(self) -> None:
        if not self.runs_path.exists():
            return
        try:
            with self.runs_path.open("r", encoding="utf-8") as fh:
                for line in fh:
                    line = line.strip()
                    if not line:
                        continue
                    try:
                        rec = json.loads(line)
                    except json.JSONDecodeError:
                        continue
                    rid = rec.get("run_id")
                    if rid:
                        if rid not in self._runs_by_id:
                            self._run_order.append(rid)
                        self._runs_by_id[rid] = rec
        except OSError:
            pass

    def _persist_run(self, rec: dict[str, Any]) -> None:
        try:
            self.runs_path.parent.mkdir(parents=True, exist_ok=True)
            with self.runs_path.open("a", encoding="utf-8") as fh:
                fh.write(json.dumps(rec, ensure_ascii=False) + "\n")
        except OSError:
            pass

    # ------------------------------------------------------------------
    # Public control surface
    # ------------------------------------------------------------------

    def status_snapshot(self) -> dict[str, Any]:
        with self._lock:
            cur = self._current_run
            return {
                "state": self._state,
                "run_id": cur["run_id"] if cur else None,
                "goal": cur["goal"] if cur else None,
                "step": cur["step"] if cur else 0,
                "max_steps": cur["max_steps"] if cur else 0,
            }

    def list_runs(self, limit: int = 50) -> list[dict[str, Any]]:
        with self._lock:
            ids = list(reversed(self._run_order))[:limit]
            out: list[dict[str, Any]] = []
            for rid in ids:
                rec = self._runs_by_id.get(rid)
                if not rec:
                    continue
                out.append(
                    {
                        "run_id": rec["run_id"],
                        "goal": rec["goal"],
                        "model": rec["model"],
                        "status": rec["status"],
                        "gate_mode": rec.get("gate_mode"),
                        "step_count": len(rec.get("steps", [])),
                        "max_steps": rec.get("max_steps", 25),
                        "started_at_ms": rec.get("started_at_ms"),
                        "finished_at_ms": rec.get("finished_at_ms"),
                        "duration_ms": rec.get("duration_ms"),
                        "summary": rec.get("summary", ""),
                    }
                )
            return out

    def get_run(self, run_id: str) -> dict[str, Any] | None:
        with self._lock:
            rec = self._runs_by_id.get(run_id)
            return copy.deepcopy(rec) if rec else None

    def start_run(
        self,
        *,
        goal: str,
        model: str,
        max_steps: int = 25,
        max_tokens: int = 1500,
        window: str | None = None,
    ) -> dict[str, Any]:
        goal = goal.strip()
        if not goal:
            raise ValueError("goal must not be empty")
        max_steps = max(1, min(int(max_steps or 25), 100))
        max_tokens = max(128, min(int(max_tokens or 1500), 8192))

        with self._lock:
            if self._thread and self._thread.is_alive():
                raise RuntimeError("A run is already in progress. Stop it before starting a new one.")

            run_id = f"run_{uuid.uuid4().hex[:10]}"
            rec: dict[str, Any] = {
                "run_id": run_id,
                "goal": goal,
                "model": model or "google/gemma-4-e4b",
                "status": "running",
                "gate_mode": None,
                "step": 0,
                "max_steps": max_steps,
                "max_tokens": max_tokens,
                "window": window,
                "started_at_ms": _now_ms(),
                "finished_at_ms": None,
                "duration_ms": 0,
                "summary": "Starting run...",
                "steps": [],
            }
            self._current_run = rec
            self._runs_by_id[run_id] = rec
            self._run_order.append(run_id)
            self._state = "running"
            self._stop_event.clear()
            self._pause_event.set()

            self._thread = threading.Thread(
                target=self._run_loop,
                args=(rec,),
                name=f"cue-runner-{run_id}",
                daemon=True,
            )
            self._thread.start()

        self.events.publish("status", self.status_snapshot())
        self.events.publish("log", {"run_id": run_id, "level": "info", "message": f"Started run: {goal}"})
        return {"run_id": run_id, "status": "running"}

    def pause(self) -> dict[str, Any]:
        with self._lock:
            if self._state != "running":
                return {"ok": False, "state": self._state, "detail": "No active running job to pause."}
            self._pause_event.clear()
            self._state = "paused"
            if self._current_run:
                self._current_run["status"] = "paused"
        snap = self.status_snapshot()
        self.events.publish("status", snap)
        self.events.publish("log", {"run_id": snap["run_id"], "level": "info", "message": "Run paused."})
        return {"ok": True, "state": "paused"}

    def resume(self) -> dict[str, Any]:
        with self._lock:
            if self._state != "paused":
                return {"ok": False, "state": self._state, "detail": "Run is not paused."}
            self._state = "running"
            if self._current_run:
                self._current_run["status"] = "running"
            self._pause_event.set()
        snap = self.status_snapshot()
        self.events.publish("status", snap)
        self.events.publish("log", {"run_id": snap["run_id"], "level": "info", "message": "Run resumed."})
        return {"ok": True, "state": "running"}

    def stop(self) -> dict[str, Any]:
        with self._lock:
            was_active = self._state in ("running", "paused", "needs_approval")
            self._stop_event.set()
            self._pause_event.set()
            if was_active:
                self._state = "stopped"
                if self._current_run:
                    self._current_run["status"] = "stopped"
                    self._current_run["summary"] = "Stopped by operator."
        snap = self.status_snapshot()
        self.events.publish("status", snap)
        if was_active:
            self.events.publish(
                "log", {"run_id": snap["run_id"], "level": "warn", "message": "Emergency stop triggered."}
            )
        return {"ok": True, "state": snap["state"]}

    # ------------------------------------------------------------------
    # Internal service calls (live or mock)
    # ------------------------------------------------------------------

    def _hand_health(self) -> dict[str, Any]:
        if self.mock_mode and self.mock_backend:
            return self.mock_backend.hand_health()
        ok, body = self.hand.health()
        if not ok or not isinstance(body, dict):
            raise RuntimeError(f"sight-hand /health failed: {body}")
        return body

    def _ensure_session(self, window: str | None) -> tuple[str, bool]:
        if self.mock_mode and self.mock_backend:
            self.mock_backend.reset_for_run()
            sid = self._get_active_session() or "mock-session-1"
            self._set_active_session(sid)
            return sid, False

        existing = self._get_active_session()
        if existing:
            return existing, False
        if not window:
            s_code, sessions = self.eye.list_sessions()
            if s_code == 200 and isinstance(sessions, list):
                for s in sessions:
                    if isinstance(s, dict) and s.get("id"):
                        sid = str(s["id"])
                        self._set_active_session(sid)
                        return sid, False
        payload = {"mode": "window", "target": window} if window else {"mode": "screen"}
        code, body = self.eye.create_session(payload)
        if code not in (200, 201) or not isinstance(body, dict) or "id" not in body:
            raise RuntimeError(f"Failed to open Eye session: HTTP {code} {body}")
        sid = str(body["id"])
        self._set_active_session(sid)
        return sid, True

    def _observe(self, session_id: str, window: str | None = None) -> tuple[str, dict[str, Any]]:
        if self.mock_mode and self.mock_backend:
            return session_id, self.mock_backend.eye_observe(session_id)
        code, body = self.eye.observe(session_id)
        if code == 404:
            # Stale session (e.g. sight-server restarted); recreate automatically once.
            self._set_active_session(None)
            fresh_sid, _ = self._ensure_session(window)
            code, body = self.eye.observe(fresh_sid)
            session_id = fresh_sid
        if code != 200 or not isinstance(body, dict) or "revision" not in body:
            raise RuntimeError(f"Eye observe failed: HTTP {code} {str(body)[:200]}")
        return session_id, body

    def _wait_until_still(self, session_id: str) -> None:
        if not self.mock_mode and shortcuts.on():
            shortcuts.wait_until_still(lambda rev: self.eye.peek(shortcuts.still_path(session_id, rev)))

    def _chat(self, body: dict[str, Any]) -> tuple[int, Any]:
        if self.mock_mode and self.mock_backend:
            return 200, self.mock_backend.llm_chat_completions(body)
        return self.llm.chat_completions(body, timeout=300.0)

    def _act(self, req: dict[str, Any]) -> dict[str, Any]:
        if self.mock_mode and self.mock_backend:
            return self.mock_backend.hand_act(req)
        _, res = self.hand.act(req)
        return res if isinstance(res, dict) else {"status": "Error", "detail": str(res)}

    def _await_approval(
        self, rec: dict[str, Any], req: dict[str, Any], result: dict[str, Any]
    ) -> dict[str, Any]:
        """Read-only polling; only the hand's console can authorize a retry."""
        aid = result.get("approval_id")
        if not aid:
            raise RuntimeError("Hand requested approval without an approval_id.")
        with self._lock:
            if self._stop_event.is_set():
                return {"status": "Stopped", "detail": "Stopped by operator."}
            self._state = rec["status"] = "needs_approval"
            rec["summary"] = result.get("detail") or "Approve this step at the hand console."
        self.events.publish("status", self.status_snapshot())
        self.events.publish("log", {"run_id": rec["run_id"], "level": "warn",
                                    "message": rec["summary"], "approval_id": aid})
        while not self._stop_event.is_set():
            if self.mock_mode and self.mock_backend:
                code, pending = 200, self.mock_backend.hand_approvals()
            else:
                code, pending = self.hand.approvals()
            if self._stop_event.is_set():
                break
            if code != 200 or not isinstance(pending, list):
                raise RuntimeError("Unable to read hand approvals; step was not retried.")
            approval = next((p for p in pending if p.get("id", p.get("approval_id")) == aid), None)
            if approval is None:
                raise RuntimeError("Approval was refused, expired, or removed at the hand; step was not retried.")
            if approval.get("approved") is True:
                # The hand checks that the control and its screen are still those the person was asked about.
                if self._stop_event.is_set():
                    break
                again = {**req, "approval_id": aid}
                if isinstance(req.get("target"), dict) and "id" not in req["target"]:
                    raise RuntimeError("The approved step had no named control to find again; step was not retried.")
                retried = self._act(again)
                if self._stop_event.is_set():
                    break
                if retried.get("status") != "Done":
                    raise RuntimeError(f"Approved step did not complete: {retried.get('status')}: {retried.get('detail', '')}")
                with self._lock:
                    if self._stop_event.is_set():
                        break
                    self._state = rec["status"] = "running"
                self.events.publish("status", self.status_snapshot())
                return {**retried, "approval_id": aid}
            self._stop_event.wait(0.2)
        return {"status": "Stopped", "detail": "Stopped by operator."}

    # ------------------------------------------------------------------
    # Background worker loop
    # ------------------------------------------------------------------

    def _run_loop(self, rec: dict[str, Any]) -> None:
        run_id = rec["run_id"]
        goal = rec["goal"]
        model_key = rec["model"]
        max_steps = rec["max_steps"]
        max_tokens = rec["max_tokens"]
        window = rec.get("window")

        created_session = False
        session_id: str | None = None
        final_status = "done"
        final_summary = ""

        try:
            h_body = self._hand_health()
            if h_body.get("killed"):
                raise RuntimeError("sight-hand kill-switch is active; restart sight-hand first.")
            gate_mode = str(h_body.get("gate_mode") or "strict")
            with self._lock:
                rec["gate_mode"] = gate_mode
            short = shortcuts.on()
            system_prompt = build_system_prompt(gate_mode) + (shortcuts.PROMPT if short else "")
            schema = shortcuts.with_select(SCHEMA) if short else SCHEMA

            session_id, created_session = self._ensure_session(window)

            history: list[str] = []
            thoughts: list[str] = []
            tracker = StuckTracker(gate_mode=gate_mode)
            last = "none yet"
            prev_obs = None
            seen_last: list[dict[str, Any]] = []
            box_said = ""
            use_schema = True
            no_think = "qwen3" in model_key.lower()

            def ask_again(messages: list[dict[str, Any]]) -> str:
                if no_think:
                    messages[-1]["content"] += " /no_think"
                status, resp = self._chat({"model": model_key, "messages": messages, "temperature": 0,
                                           "max_tokens": second_look.REPLY_TOKENS, "stream": False})
                return (resp["choices"][0]["message"].get("content") or "") if status == 200 else ""

            second = second_look.SecondLook(ask_again, only_the_answer=told_not_to_think(*parse_model_ref(model_key)))
            final_status = "max_steps"

            for step in range(1, max_steps + 1):
                # Honour pause before starting step
                while not self._pause_event.is_set():
                    if self._stop_event.is_set():
                        break
                    time.sleep(0.1)
                if self._stop_event.is_set():
                    final_status = "stopped"
                    final_summary = "Stopped by operator."
                    break

                with self._lock:
                    rec["step"] = step
                self.events.publish("status", self.status_snapshot())

                # 1. Observe Eye
                t_eye0 = time.perf_counter()
                if shortcuts.may_slide(history):
                    self._wait_until_still(session_id)
                session_id, obs = self._observe(session_id, window)
                if window:
                    obs = page_buttons_only(obs, goal)
                els, formatted = select_and_format_scene(obs, prev_obs=prev_obs)
                prev_obs = obs
                eye_ms = int((time.perf_counter() - t_eye0) * 1000)

                curr_fp = screen_fingerprint(formatted)
                if short and last.startswith("NoEffect"):
                    last += shortcuts.came_later(seen_last, els)
                seen_last = els
                tracker.observe_after_step(curr_fp)
                said = shortcuts.box_in_front(obs, els) if short else ""
                if said and said != box_said:
                    history.append(f"a box came up in front: {said!r}")
                box_said = said
                abort_msg = tracker.should_abort()
                if abort_msg:
                    final_status = "error"
                    final_summary = abort_msg
                    self.events.publish("error", {"run_id": run_id, "detail": abort_msg})
                    break

                hint = tracker.hint()
                failures_block = tracker.format_failures()
                user_prompt = (
                    f"Goal: {goal}\nStep {step} of {max_steps}.\n"
                    f"Done so far: {'; '.join(history[-12:]) or 'nothing'}\n"
                    f"Last result: {last}\n"
                    f"{notes_line(thoughts, NOTES_KEPT if short else 3)}"
                    f"{(failures_block + chr(10)) if failures_block else ''}"
                    f"{(hint + chr(10)) if hint else ''}\n"
                    f"Screen:\n{formatted}"
                )

                llm_body: dict[str, Any] = {
                    "model": model_key,
                    "messages": [
                        {"role": "system", "content": system_prompt},
                        {"role": "user", "content": user_prompt + (" /no_think" if no_think else "")},
                    ],
                    "temperature": 0,
                    "max_tokens": max_tokens,
                    "stream": False,
                }
                if use_schema:
                    llm_body["response_format"] = {
                        "type": "json_schema",
                        "json_schema": {"name": "action", "strict": True, "schema": schema},
                    }

                # 2. Query LLM
                t_llm0 = time.perf_counter()
                l_status, l_resp = self._chat(llm_body)
                if l_status != 200 and use_schema:
                    use_schema = False
                    llm_body.pop("response_format", None)
                    l_status, l_resp = self._chat(llm_body)
                llm_ms = int((time.perf_counter() - t_llm0) * 1000)

                if self._stop_event.is_set():
                    final_status = "stopped"
                    final_summary = "Stopped by operator."
                    break

                if l_status != 200 or not isinstance(l_resp, dict):
                    last = f"LLM error HTTP {l_status}"
                    step_rec = {
                        "step": step,
                        "prompt": user_prompt,
                        "scene_text": formatted,
                        "raw_llm": str(l_resp)[:400],
                        "thought": "",
                        "actions": [],
                        "results": [{"status": "Error", "detail": last}],
                        "summary": last,
                        "timings": {"eye_ms": eye_ms, "llm_ms": llm_ms, "hand_ms": 0},
                    }
                    self._append_step(rec, step_rec)
                    continue

                raw_content = l_resp["choices"][0]["message"].get("content") or ""
                reply = parse_reply(raw_content)
                if reply is None:
                    last = bad_reply(raw_content)
                    step_rec = {
                        "step": step,
                        "prompt": user_prompt,
                        "scene_text": formatted,
                        "raw_llm": raw_content,
                        "thought": "",
                        "actions": [],
                        "results": [{"status": "Error", "detail": last}],
                        "summary": "Invalid JSON from LLM; retrying...",
                        "timings": {"eye_ms": eye_ms, "llm_ms": llm_ms, "hand_ms": 0},
                    }
                    self._append_step(rec, step_rec)
                    continue

                batch = strip_premature_done(shortcuts.as_meant(reply.get("actions") or []), els)
                if short:
                    batch = shortcuts.into_the_box(batch, els)
                answer = (reply.get("thought") or "")[:4000]  # whole: with "done" it is what the user gets
                thought = answer[:240]
                thoughts.append(thought)
                step_results: list[dict[str, Any]] = []
                els_now = els

                def look() -> tuple[dict[str, Any], list[dict[str, Any]]]:
                    nonlocal session_id, els_now
                    self._wait_until_still(session_id)
                    session_id, now = self._observe(session_id, window)
                    if window:
                        now = page_buttons_only(now, goal)
                    els_now = select_and_format_scene(now, prev_obs=None)[0]
                    return now, els_now

                def act(r: dict[str, Any]) -> dict[str, Any]:
                    if self._stop_event.is_set():
                        return {"status": "Stopped", "detail": "Stopped by operator."}
                    r = shortcuts.only_in_its_place(r)
                    if shortcuts.asks_for_checkout(goal):
                        r = {**r, "task_asks_checkout": True}
                    got = self._act(r)
                    return self._await_approval(rec, r, got) if got.get("status") == "NeedsUser" else got

                finished = False
                t_hand0 = time.perf_counter()

                is_terminal_only = all(item.get("action") in ("done", "give_up") for item in batch)
                sig = "" if is_terminal_only else batch_signature(batch, els)
                exhausted, ex_reason = tracker.is_exhausted(sig)
                if exhausted:
                    tracker.record_blocked(sig, ex_reason)
                    block_detail = (
                        f"Blocked repeated failed approach ({sig}): {ex_reason}. "
                        "Try a different method or reply 'give_up' to tell the user."
                    )
                    last = f"Blocked: {block_detail}"
                    history.append(f"BLOCKED {sig}")
                    step_results.append(
                        {"action": "blocked", "target": sig, "status": "Blocked", "detail": block_detail}
                    )
                    abort_msg = tracker.should_abort()
                    if abort_msg:
                        final_status = "error"
                        final_summary = abort_msg
                        finished = True
                        self.events.publish("error", {"run_id": run_id, "detail": abort_msg})
                    batch = []

                for item in batch:
                    if self._stop_event.is_set():
                        final_status = "stopped"
                        final_summary = "Stopped by operator."
                        finished = True
                        break

                    act_kind = item.get("action")
                    if act_kind == "done" and short and step < max_steps:
                        fault = second.fault(goal, history, answer, formatted)
                        if fault:
                            last = second_look.told(fault)
                            step_results.append({"action": "second_look", "status": "NotYet", "detail": fault})
                            break
                    if act_kind in ("done", "give_up"):
                        final_status = "done" if act_kind == "done" else "error"
                        final_summary = answer or f"Agent finished with {act_kind}"
                        step_results.append({"action": act_kind, "status": act_kind, "detail": answer})
                        finished = True
                        break

                    req: dict[str, Any] = {"do": act_kind, "timeout_ms": 3000}
                    if window:
                        req["window"] = window
                    n = item.get("element")
                    el = None
                    if isinstance(n, int) and 1 <= n <= len(els):
                        el = els[n - 1]
                        if act_kind == "select":
                            el = shortcuts.dropdown_for(el, els)
                        rev = {
                            "epoch": obs["revision"]["epoch"],
                            "sequence": obs["revision"]["sequence"],
                        }
                        if el.get("_synthetic"):
                            req["target"] = {"bounds": el["bounds"], "rev": rev}
                        else:
                            req["target"] = {
                                "id": el["id"],
                                "label": el["label"],
                                "role": el["role"],
                                "bounds": el["bounds"],
                                "region": el.get("region"),
                                "rev": rev,
                            }
                    elif act_kind in ("click", "double_click", "right_click", "hover", "drag", "select"):
                        last = f"element {n!r} not in list"
                        step_results.append({"action": act_kind, "status": "Error", "detail": last})
                        break

                    if act_kind == "drag":
                        tn = item.get("to_element")
                        if isinstance(tn, int) and 1 <= tn <= len(els):
                            tel = els[tn - 1]
                            rev = {
                                "epoch": obs["revision"]["epoch"],
                                "sequence": obs["revision"]["sequence"],
                            }
                            req["to_target"] = (
                                {"bounds": tel["bounds"], "rev": rev}
                                if tel.get("_synthetic")
                                else {
                                    "id": tel["id"],
                                    "label": tel["label"],
                                    "role": tel["role"],
                                    "bounds": tel["bounds"],
                                    "region": tel.get("region"),
                                    "rev": rev,
                                }
                            )
                        else:
                            last = f"drag destination to_element {tn!r} not in list"
                            step_results.append({"action": act_kind, "status": "Error", "detail": last})
                            break

                    if act_kind == "type":
                        req["text"] = item.get("text") or ""
                        req["replace"] = "target" in req
                        req["expect"] = "change"
                    elif act_kind == "key":
                        req["keys"] = item.get("keys") or ""
                    elif act_kind == "scroll":
                        req["scroll"] = item.get("amount") or -5
                    elif act_kind == "select":
                        req["do"] = "click"
                    if short and req["do"] == "click":
                        req["timeout_ms"] = shortcuts.CLICK_WAIT_MS

                    refused = own_window_x(el, obs, goal) if window and act_kind in ("click", "double_click") else None
                    if refused:
                        res = {"status": "Rejected", "detail": refused}
                    else:
                        res = shortcuts.perform(act_kind, item, el, req, look, act, els, els_now) if short else act(req)
                    st = res.get("status", "Error")
                    detail = (res.get("detail") or "")[:200] + shortcuts.advice(act_kind, el, res, short)
                    target_lbl = (
                        (el.get("label") if el else None)
                        or req.get("keys")
                        or req.get("text")
                        or ""
                    )
                    tracker.record(act_kind, target_lbl, st)
                    last = f"{st}: {detail}"
                    if res.get("bypassed_gate"):
                        last += f" [auto-approved: {res['bypassed_gate']}]"
                    history.append(shortcuts.told(act_kind, target_lbl, item, st, detail) if short else f"{act_kind} {target_lbl!r} -> {st}")
                    step_results.append(
                        {
                            "action": act_kind,
                            "target": target_lbl,
                            "status": st,
                            "detail": detail,
                            "point": res.get("point"),
                            "bypassed_gate": res.get("bypassed_gate"),
                            "approval_id": res.get("approval_id"),
                        }
                    )

                    if st == "Stopped":
                        final_status = "stopped"
                        final_summary = "Stopped by operator."
                        finished = True
                        break
                    if st != "Done":
                        break

                hand_ms = int((time.perf_counter() - t_hand0) * 1000)
                if sig and not finished and not exhausted:
                    tracker.begin_step_result(sig, step_results, curr_fp)
                    abort_msg = tracker.should_abort()
                    if abort_msg:
                        final_status = "error"
                        final_summary = abort_msg
                        finished = True
                        self.events.publish("error", {"run_id": run_id, "detail": abort_msg})

                step_summary = thought or (
                    ", ".join(f"{r.get('action')} {r.get('target', '')}".strip() for r in step_results)
                )
                step_rec = {
                    "step": step,
                    "prompt": user_prompt,
                    "scene_text": formatted,
                    "raw_llm": raw_content,
                    "thought": thought,
                    "actions": batch,
                    "results": step_results,
                    "summary": step_summary,
                    "timings": {"eye_ms": eye_ms, "llm_ms": llm_ms, "hand_ms": hand_ms},
                }
                self._append_step(rec, step_rec)

                if finished:
                    break

            if final_status == "max_steps":
                final_summary = f"Reached max_steps ({max_steps})."

        except (RuntimeError, UpstreamError, Exception) as exc:
            final_status = "stopped" if self._stop_event.is_set() else "error"
            final_summary = "Stopped by operator." if self._stop_event.is_set() else str(exc)
            self.events.publish("error", {"run_id": run_id, "detail": final_summary})
        finally:
            if created_session and session_id and not self.mock_mode:
                try:
                    self.eye.delete_session(session_id)
                except Exception:
                    pass

            finished_ms = _now_ms()
            with self._lock:
                rec["status"] = final_status
                rec["finished_at_ms"] = finished_ms
                rec["duration_ms"] = max(0, finished_ms - (rec.get("started_at_ms") or finished_ms))
                rec["summary"] = final_summary or rec.get("summary") or final_status
                self._state = final_status
                persisted = copy.deepcopy(rec)

            self._persist_run(persisted)
            self.events.publish("status", self.status_snapshot())
            self.events.publish(
                "done",
                {
                    "run_id": run_id,
                    "status": final_status,
                    "summary": persisted["summary"],
                    "duration_ms": persisted["duration_ms"],
                    "step_count": len(persisted.get("steps", [])),
                },
            )

    def _append_step(self, rec: dict[str, Any], step_rec: dict[str, Any]) -> None:
        with self._lock:
            rec["steps"].append(step_rec)
            rec["summary"] = step_rec.get("summary") or rec["summary"]
        self.events.publish("step", {"run_id": rec["run_id"], **step_rec})
