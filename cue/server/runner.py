"""Background autonomous goal runner with SSE event broadcast and JSONL persistence.

The steps themselves are `run_steps` in `sight_agent.py`, the very loop the command line and the benchmarks use. What is here
is what Cue adds around it: stop and pause at any moment, a person's yes to a gated step, the live feed and the history.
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

import shortcuts  # noqa: E402
from llm_providers import parse_model_ref  # noqa: E402
from sight_agent import run_steps  # noqa: E402

from cue.server.clients import EyeClient, HandClient, LlmClient
from cue.server.mock_backend import MockBackend


class StoppedByOperator(Exception):
    """Ends the loop from wherever it is, once somebody pressed Stop."""

    status = "stopped"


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


class _Services:
    """The eye, the hand and the model as the shared loop sees them, through Cue's clients. See `Services` in sight_agent.py."""

    def __init__(self, runner: GoalRunner, rec: dict[str, Any]) -> None:
        self.runner, self.rec, self.window = runner, rec, rec.get("window")
        self.model_ref = rec["model"]
        self.provider, self.model_id = parse_model_ref(self.model_ref)
        self.session_id: str | None = None
        self.created = False

    def health(self) -> dict[str, Any]:
        body = self.runner._hand_health()
        with self.runner._lock:
            self.rec["gate_mode"] = str(body.get("gate_mode") or "strict")
        return body

    def open(self, window: str | None) -> None:
        self.session_id, self.created = self.runner._ensure_session(window)

    def observe(self) -> dict[str, Any]:
        self.runner._wait_or_stop()
        self.session_id, obs = self.runner._observe(self.session_id, self.window)
        return obs

    def peek(self, rev: dict[str, Any] | None) -> tuple[int, Any]:
        if self.runner.mock_mode:
            return 304, {}
        return self.runner.eye.peek(shortcuts.still_path(self.session_id, rev))

    def picture(self) -> bytes:
        if self.runner.mock_mode:
            raise OSError("no picture in the demo")
        code, jpg, _ = self.runner.eye.frame_jpg(self.session_id)
        if code != 200:
            raise OSError(f"HTTP {code}")
        return jpg

    def act(self, req: dict[str, Any]) -> dict[str, Any]:
        self.runner._wait_or_stop()
        got = self.runner._act(req)
        return self.runner._await_approval(self.rec, req, got) if got.get("status") == "NeedsUser" else got

    def chat(self, body: dict[str, Any]) -> tuple[int, Any]:
        return self.runner._chat({**body, "model": self.model_ref})

    def say(self, text: str) -> None:
        """The command line's own lines; here the steps are in the feed."""

    def stepped(self, step: dict[str, Any]) -> None:
        self.runner._append_step(self.rec, step)

    def close(self) -> None:
        if self.created and self.session_id and not self.runner.mock_mode:
            try:
                self.runner.eye.delete_session(self.session_id)
            except Exception:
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
        self._waiting: dict[str, str] | None = None  # the one approval this run stands still for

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
                "approval": dict(self._waiting) if self._waiting else None,
            }

    def answer_approval(self, approval_id: str, approve: bool) -> tuple[int, Any]:
        """A person's yes or no from Cue's page. Only to the step this very run stands still for: as long as it does, its agent
        cannot click anything, so it cannot click "Allow" for itself. Anything else is answered at the hand's console."""
        with self._lock:
            if not self._waiting or self._waiting["id"] != approval_id or self._stop_event.is_set():
                return 409, {"error": "not_waiting", "detail": "No run started from Cue is waiting for this approval."}
        if self.mock_mode and self.mock_backend:
            return self.mock_backend.hand_answer(approval_id, approve)
        return self.hand.answer(approval_id, approve)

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

    def _wait_or_stop(self) -> None:
        """Before every look and action, and while the model thinks: waits out a pause, ends at a stop."""
        while True:
            if self._stop_event.is_set():
                raise StoppedByOperator("Stopped by operator.")
            if self._pause_event.wait(0.1):
                if self._stop_event.is_set():
                    raise StoppedByOperator("Stopped by operator.")
                return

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
        """Stands still until a person says yes or no, here or at the hand's console, then sends the step once more."""
        aid = result.get("approval_id")
        if not aid:
            raise RuntimeError("Hand requested approval without an approval_id.")
        detail = str(result.get("detail") or "A step needs your yes.").split(". A person must approve it")[0]  # how to is said below
        with self._lock:
            if self._stop_event.is_set():
                raise StoppedByOperator("Stopped by operator.")
            self._waiting = {"id": str(aid), "detail": detail}
            self._state = rec["status"] = "needs_approval"
            rec["summary"] = detail
        self.events.publish("status", self.status_snapshot())
        self.events.publish("log", {"run_id": rec["run_id"], "level": "warn", "message": detail, "approval_id": aid})
        if not self.mock_mode:  # the hand says so too, but start-cue.ps1 sends its words to a file
            said = f"[cue] APPROVAL NEEDED {aid}: {detail}\n[cue]   Press Allow or Refuse in Cue, or type `y {aid}` or `n {aid}` at the hand's console (this window with start-cue.ps1)."
            print("\n" + said.encode("ascii", "replace").decode("ascii"), flush=True)
        try:
            while not self._stop_event.wait(0.2):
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
                    raise RuntimeError("The step was refused, or nobody answered in time and the request expired. Nothing was sent.")
                if approval.get("approved") is not True:
                    continue
                if isinstance(req.get("target"), dict) and "id" not in req["target"]:
                    raise RuntimeError("The approved step had no named control to find again; step was not retried.")
                # The hand checks that the control and its screen are still those the person was asked about.
                with self._lock:
                    self._waiting = None
                retried = self._act({**req, "approval_id": aid})
                if self._stop_event.is_set():
                    break
                if retried.get("status") not in ("Done", "NoEffect"):  # NoEffect: it was sent, the model looks what came of it
                    raise RuntimeError(f"Approved step did not complete: {retried.get('status')}: {retried.get('detail', '')}")
                with self._lock:
                    if self._stop_event.is_set():
                        break
                    self._state = rec["status"] = "running"
                return {**retried, "approval_id": aid}
            raise StoppedByOperator("Stopped by operator.")
        finally:
            with self._lock:
                self._waiting = None
            self.events.publish("status", self.status_snapshot())

    # ------------------------------------------------------------------
    # Background worker loop
    # ------------------------------------------------------------------

    def _run_loop(self, rec: dict[str, Any]) -> None:
        run_id = rec["run_id"]
        final_status, final_summary = "error", ""
        try:
            out = run_steps(rec["goal"], rec["model"], _Services(self, rec), max_steps=rec["max_steps"], max_tokens=rec["max_tokens"],
                            window=rec.get("window"), check=self._wait_or_stop)
            ended = out["actions"][-1] if out["actions"] else {}
            if out["status"] == "max_steps":
                final_status, final_summary = "max_steps", f"Reached max_steps ({rec['max_steps']})."
            elif out["status"] in ("done", "give_up"):
                final_status = "done" if out["status"] == "done" else "error"
                final_summary = ended.get("thought") or f"Agent finished with {out['status']}"
            else:  # stuck
                final_summary = ended.get("detail") or str(out["status"])
                self.events.publish("error", {"run_id": run_id, "detail": final_summary})
            if self._stop_event.is_set():
                raise StoppedByOperator("Stopped by operator.")
        except Exception as exc:
            final_status = "stopped" if self._stop_event.is_set() else "error"
            final_summary = "Stopped by operator." if self._stop_event.is_set() else str(exc)
            self.events.publish("error", {"run_id": run_id, "detail": final_summary})
        finally:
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
