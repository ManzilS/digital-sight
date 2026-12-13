"""Cue FastAPI backend server (`0.0.0.0:48720`).

Serves the mobile-first Cue Web UI from `cue/web/dist/` and exposes `/api/*`
endpoints that proxy strictly over loopback (`127.0.0.1`) to Eye, Hand, and
LM Studio, plus an autonomous goal runner with real-time SSE events.
"""

from __future__ import annotations

import asyncio
import hmac
import json
import os
import sys
import time
from pathlib import Path
from typing import Any

# Ensure repo root is importable when invoked as `python cue/server/app.py`
REPO_ROOT = Path(__file__).resolve().parents[2]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from fastapi import FastAPI, HTTPException, Query, Request, Response
from fastapi.responses import FileResponse, HTMLResponse, JSONResponse, StreamingResponse

from cue.server.clients import (
    EyeClient,
    HandClient,
    LlmClient,
    UpstreamError,
    discover_tailscale_urls,
)
from cue.server.mock_backend import MockBackend
from cue.server.runner import (
    EventBus,
    GoalRunner,
    estimate_tokens,
    select_and_format_scene,
)


def _env_truthy(name: str) -> bool:
    return (os.environ.get(name) or "").strip().lower() in ("1", "true", "yes", "on")


def _read_audit_jsonl(path: Path, limit: int = 100) -> list[dict[str, Any]]:
    if not path.exists():
        return []
    entries: list[dict[str, Any]] = []
    try:
        with path.open("r", encoding="utf-8", errors="replace") as fh:
            for line in fh:
                line = line.strip()
                if not line:
                    continue
                try:
                    obj = json.loads(line)
                    if isinstance(obj, dict):
                        entries.append(obj)
                except json.JSONDecodeError:
                    continue
    except OSError:
        return []
    return list(reversed(entries[-limit:]))


def _normalize_target_ref(
    raw_target: Any,
    *,
    element_id: Any = None,
    role_hint: Any = None,
) -> dict[str, Any] | None:
    """Normalize string or dict target into canonical Hand `TargetRef`."""
    if isinstance(raw_target, dict):
        t = dict(raw_target)
        if element_id and not t.get("id"):
            t["id"] = str(element_id)
        if role_hint and not t.get("role"):
            t["role"] = str(role_hint)
        return t if t else None
    if isinstance(raw_target, str):
        label = raw_target.strip()
        t: dict[str, Any] = {}
        if label:
            t["label"] = label
        if element_id:
            t["id"] = str(element_id)
        if role_hint:
            t["role"] = str(role_hint)
        return t if t else None
    if element_id or role_hint:
        t = {}
        if element_id:
            t["id"] = str(element_id)
        if role_hint:
            t["role"] = str(role_hint)
        return t
    return None


def _normalize_hand_act_payload(payload: dict[str, Any]) -> dict[str, Any]:
    """Normalize shorthand UI payloads into canonical `sight-hand` `ActRequest`."""
    if not isinstance(payload, dict):
        return {"do": "click"}
    out: dict[str, Any] = {}
    out["do"] = str(payload.get("do") or payload.get("action") or "click")

    target = _normalize_target_ref(
        payload.get("target"),
        element_id=payload.get("element_id"),
        role_hint=payload.get("role_hint"),
    )
    if target is not None:
        out["target"] = target

    to_target = _normalize_target_ref(payload.get("to_target"))
    if to_target is not None:
        out["to_target"] = to_target

    if payload.get("keys") is not None:
        out["keys"] = payload["keys"]
    elif payload.get("key") is not None:
        out["keys"] = payload["key"]

    if payload.get("scroll") is not None:
        out["scroll"] = payload["scroll"]
    elif payload.get("amount") is not None:
        out["scroll"] = payload["amount"]

    for passthrough in ("text", "dx", "dy", "expect", "timeout_ms", "approval_id", "window"):
        if payload.get(passthrough) is not None:
            out[passthrough] = payload[passthrough]

    return out


def _constant_time_eq(a: str, b: str) -> bool:
    return hmac.compare_digest(a.encode("utf-8"), b.encode("utf-8"))


class CueContext:
    """Holds server state, clients, mock backend, active session, and runner."""

    def __init__(
        self,
        *,
        mock_mode: bool | None = None,
        pin: str | None = None,
        port: int | None = None,
        runs_path: Path | None = None,
        audit_path: Path | None = None,
        web_dist_dir: Path | None = None,
    ) -> None:
        self.mock_mode = _env_truthy("CUE_MOCK") if mock_mode is None else mock_mode
        raw_pin = os.environ.get("CUE_PIN") if pin is None else pin
        self.pin = raw_pin.strip() if raw_pin and raw_pin.strip() else None
        self.port = port if port is not None else int(os.environ.get("CUE_PORT") or "48720")

        self.eye = EyeClient()
        self.hand = HandClient()
        self.llm = LlmClient()
        self.mock = MockBackend() if self.mock_mode else None

        self.active_session: str | None = "mock-session-1" if self.mock_mode else None
        self._last_obs_by_session: dict[str, dict[str, Any]] = {}

        self.events = EventBus()
        self.runs_path = runs_path or (REPO_ROOT / "cue" / "data" / "runs.jsonl")
        env_audit = os.environ.get("HAND_AUDIT_LOG")
        self.audit_path = audit_path or (
            Path(env_audit) if env_audit else (REPO_ROOT / "cue" / "data" / "hand_audit.jsonl")
        )
        self.web_dist_dir = web_dist_dir or (REPO_ROOT / "cue" / "web" / "dist")

        self.runner = GoalRunner(
            mock_mode=self.mock_mode,
            mock_backend=self.mock,
            eye_client=self.eye,
            hand_client=self.hand,
            llm_client=self.llm,
            event_bus=self.events,
            get_active_session=self.get_active_session,
            set_active_session=self.set_active_session,
            runs_path=self.runs_path,
        )

    def get_active_session(self) -> str | None:
        return self.active_session

    def set_active_session(self, session_id: str | None) -> None:
        self.active_session = session_id

    def resolve_session_id(self, requested: str | None = None) -> str:
        sid = (requested or "").strip() or (self.active_session or "").strip()
        if sid:
            return sid
        if self.mock_mode and self.mock:
            self.active_session = "mock-session-1"
            return self.active_session
        # Try discovering an existing Eye session
        code, body = self.eye.list_sessions()
        if code == 200 and isinstance(body, dict):
            sessions = body.get("sessions") or []
            if sessions and isinstance(sessions[0], dict) and sessions[0].get("id"):
                self.active_session = str(sessions[0]["id"])
                return self.active_session
        raise HTTPException(
            status_code=404,
            detail="No active Eye session. Create or select a session first.",
        )

    def is_authenticated(self, request: Request) -> bool:
        if not self.pin:
            return True
        cookie_pin = request.cookies.get("cue_pin") or ""
        if cookie_pin and _constant_time_eq(cookie_pin, self.pin):
            return True
        header_pin = request.headers.get("x-cue-pin") or ""
        if header_pin and _constant_time_eq(header_pin, self.pin):
            return True
        auth = request.headers.get("authorization") or ""
        if auth.lower().startswith("bearer "):
            token = auth[7:].strip()
            if token and _constant_time_eq(token, self.pin):
                return True
        return False


def create_app(
    *,
    mock_mode: bool | None = None,
    pin: str | None = None,
    port: int | None = None,
    runs_path: Path | None = None,
    audit_path: Path | None = None,
    web_dist_dir: Path | None = None,
) -> FastAPI:
    ctx = CueContext(
        mock_mode=mock_mode,
        pin=pin,
        port=port,
        runs_path=runs_path,
        audit_path=audit_path,
        web_dist_dir=web_dist_dir,
    )

    app = FastAPI(title="Cue — AgentDigitalSight Control Interface", version="0.1.0")
    app.state.ctx = ctx

    # ------------------------------------------------------------------
    # Optional PIN Auth Middleware
    # ------------------------------------------------------------------

    @app.middleware("http")
    async def pin_auth_middleware(request: Request, call_next):
        path = request.url.path
        if (
            ctx.pin
            and path.startswith("/api/")
            and path not in ("/api/status", "/api/auth/unlock")
        ):
            if not ctx.is_authenticated(request):
                return JSONResponse(
                    status_code=401,
                    content={"error": "unauthorized", "detail": "PIN unlock required."},
                )
        try:
            return await call_next(request)
        except UpstreamError as exc:
            return JSONResponse(
                status_code=exc.status_code,
                content={"error": "upstream_unavailable", "detail": str(exc)},
            )

    # ------------------------------------------------------------------
    # System & Auth
    # ------------------------------------------------------------------

    @app.get("/api/status")
    def api_status(request: Request) -> dict[str, Any]:
        if ctx.mock_mode and ctx.mock:
            eye_info = {"ok": True, "detail": "mock", "health": ctx.mock.eye_health()}
            hand_info = {"ok": True, "detail": "mock", "health": ctx.mock.hand_health()}
            llm_info = {
                "ok": True,
                "models": ctx.mock.llm_list_models(),
                "url": ctx.llm.base_url,
            }
        else:
            eye_ok, eye_h = ctx.eye.health()
            eye_info = {
                "ok": eye_ok,
                "detail": "ok" if eye_ok else str(eye_h.get("detail") if isinstance(eye_h, dict) else eye_h),
                "health": eye_h if isinstance(eye_h, dict) else {},
            }
            hand_ok, hand_h = ctx.hand.health()
            hand_info = {
                "ok": hand_ok,
                "detail": "ok" if hand_ok else str(hand_h.get("detail") if isinstance(hand_h, dict) else hand_h),
                "health": hand_h if isinstance(hand_h, dict) else {},
            }
            llm_ok, models, llm_err = ctx.llm.list_models()
            llm_info = {
                "ok": llm_ok,
                "models": models,
                "url": ctx.llm.base_url,
                **({"detail": llm_err} if llm_err else {}),
            }

        return {
            "ok": True,
            "mock_mode": ctx.mock_mode,
            "tailscale_urls": discover_tailscale_urls(ctx.port),
            "pin_required": bool(ctx.pin),
            "authenticated": ctx.is_authenticated(request),
            "eye": eye_info,
            "hand": hand_info,
            "llm": llm_info,
            "active_session": ctx.active_session,
            "runner": ctx.runner.status_snapshot(),
        }

    @app.post("/api/auth/unlock")
    async def api_auth_unlock(request: Request, response: Response) -> dict[str, Any]:
        body = await request.json() if await request.body() else {}
        submitted = str(body.get("pin") or "").strip()
        if not ctx.pin:
            return {"ok": True}
        if not _constant_time_eq(submitted, ctx.pin):
            raise HTTPException(status_code=401, detail="Invalid PIN.")
        response.set_cookie(
            key="cue_pin",
            value=ctx.pin,
            httponly=True,
            samesite="lax",
            path="/",
            max_age=60 * 60 * 24 * 30,
        )
        return {"ok": True}

    # ------------------------------------------------------------------
    # Eye Proxy (`/api/eye/*`)
    # ------------------------------------------------------------------

    @app.get("/api/eye/sources")
    def api_eye_sources() -> Any:
        if ctx.mock_mode and ctx.mock:
            return ctx.mock.eye_sources()
        code, body = ctx.eye.sources()
        return JSONResponse(status_code=code, content=body)

    @app.get("/api/eye/test-set")
    def api_eye_test_set() -> Any:
        if ctx.mock_mode and ctx.mock:
            return ctx.mock.eye_test_set()
        code, body = ctx.eye.test_set()
        return JSONResponse(status_code=code, content=body)

    @app.get("/api/eye/sessions")
    def api_eye_list_sessions() -> Any:
        if ctx.mock_mode and ctx.mock:
            return ctx.mock.eye_list_sessions()
        code, body = ctx.eye.list_sessions()
        return JSONResponse(status_code=code, content=body)

    @app.post("/api/eye/sessions")
    async def api_eye_create_session(request: Request) -> Any:
        payload = await request.json()
        if ctx.mock_mode and ctx.mock:
            sess = ctx.mock.eye_create_session(payload)
            ctx.set_active_session(sess["id"])
            return sess
        code, body = ctx.eye.create_session(payload)
        if code in (200, 201) and isinstance(body, dict) and body.get("id"):
            ctx.set_active_session(str(body["id"]))
        return JSONResponse(status_code=code, content=body)

    @app.post("/api/eye/session/select")
    async def api_eye_select_session(request: Request) -> dict[str, Any]:
        payload = await request.json()
        sid = str(payload.get("session_id") or "").strip()
        if not sid:
            raise HTTPException(status_code=400, detail="session_id is required")
        ctx.set_active_session(sid)
        return {"ok": True, "active_session": sid}

    @app.delete("/api/eye/sessions/{session_id}")
    def api_eye_delete_session(session_id: str) -> Any:
        if ctx.mock_mode and ctx.mock:
            res = ctx.mock.eye_delete_session(session_id)
            if ctx.active_session == session_id:
                ctx.set_active_session(ctx.mock._active_session or None)
            return res
        code, body = ctx.eye.delete_session(session_id)
        if ctx.active_session == session_id:
            ctx.set_active_session(None)
        return JSONResponse(status_code=code, content=body)

    @app.get("/api/eye/observe")
    def api_eye_observe(
        session_id: str | None = Query(default=None),
        include_coords: int = Query(default=0),
    ) -> dict[str, Any]:
        sid = ctx.resolve_session_id(session_id)
        t0 = time.perf_counter()
        if ctx.mock_mode and ctx.mock:
            obs = ctx.mock.eye_observe(sid)
        else:
            code, obs = ctx.eye.observe(sid)
            if code != 200 or not isinstance(obs, dict):
                raise HTTPException(status_code=code, detail=str(obs))
        eye_ms = int((time.perf_counter() - t0) * 1000)

        prev_obs = ctx._last_obs_by_session.get(sid)
        els, scene_text = select_and_format_scene(
            obs,
            prev_obs=prev_obs,
            include_coords=bool(include_coords),
        )
        ctx._last_obs_by_session[sid] = obs

        return {
            "observation": obs,
            "elements": els,
            "scene_text": scene_text,
            "token_estimate": estimate_tokens(scene_text),
            "eye_ms": eye_ms,
        }

    @app.get("/api/eye/frame.jpg")
    def api_eye_frame(session_id: str | None = Query(default=None)) -> Response:
        sid = ctx.resolve_session_id(session_id)
        if ctx.mock_mode and ctx.mock:
            jpg = ctx.mock.eye_frame_jpg(sid)
            return Response(
                content=jpg,
                media_type="image/jpeg",
                headers={"Cache-Control": "no-store"},
            )
        code, raw, ctype = ctx.eye.frame_jpg(sid)
        if code != 200:
            raise HTTPException(status_code=code, detail="Failed to fetch frame from Eye")
        return Response(
            content=raw,
            media_type=ctype or "image/jpeg",
            headers={"Cache-Control": "no-store"},
        )

    @app.post("/api/eye/query")
    async def api_eye_query(request: Request) -> Any:
        payload = await request.json()
        sid = ctx.resolve_session_id(payload.pop("session_id", None))
        if ctx.mock_mode and ctx.mock:
            return ctx.mock.eye_query(sid, payload)
        code, body = ctx.eye.query(sid, payload)
        return JSONResponse(status_code=code, content=body)

    @app.post("/api/eye/test-image")
    async def api_eye_test_image(request: Request) -> Any:
        payload = await request.json()
        sid = ctx.resolve_session_id(payload.get("session_id"))
        name = str(payload.get("name") or "").strip()
        if not name:
            raise HTTPException(status_code=400, detail="name is required")
        if ctx.mock_mode and ctx.mock:
            return ctx.mock.eye_load_test_image(sid, name)
        code, body = ctx.eye.load_test_image(sid, name)
        return JSONResponse(status_code=code, content=body)

    @app.get("/api/eye/memory")
    def api_eye_memory() -> Any:
        if ctx.mock_mode and ctx.mock:
            return ctx.mock.eye_list_memory()
        code, body = ctx.eye.list_memory()
        return JSONResponse(status_code=code, content=body)

    @app.post("/api/eye/memory/teach")
    async def api_eye_memory_teach(request: Request) -> Any:
        payload = await request.json()
        if ctx.mock_mode and ctx.mock:
            res = ctx.mock.eye_teach_memory(payload)
            if "error" in res:
                return JSONResponse(status_code=400, content=res)
            return res
        code, body = ctx.eye.teach_memory(payload)
        return JSONResponse(status_code=code, content=body)

    @app.delete("/api/eye/memory/{label}")
    def api_eye_memory_delete(label: str) -> Any:
        if ctx.mock_mode and ctx.mock:
            return ctx.mock.eye_delete_memory(label)
        code, body = ctx.eye.delete_memory(label)
        return JSONResponse(status_code=code, content=body)

    # ------------------------------------------------------------------
    # Hand Proxy (`/api/hand/*`)
    # ------------------------------------------------------------------

    @app.get("/api/hand/health")
    def api_hand_health() -> Any:
        if ctx.mock_mode and ctx.mock:
            return ctx.mock.hand_health()
        ok, body = ctx.hand.health()
        return JSONResponse(status_code=200 if ok else 503, content=body)

    @app.get("/api/hand/approvals")
    def api_hand_approvals() -> Any:
        if ctx.mock_mode and ctx.mock:
            return ctx.mock.hand_approvals()
        code, body = ctx.hand.approvals()
        return JSONResponse(status_code=code, content=body)

    @app.post("/api/hand/act")
    async def api_hand_act(request: Request) -> Any:
        raw_payload = await request.json()
        payload = _normalize_hand_act_payload(raw_payload)
        if ctx.mock_mode and ctx.mock:
            return ctx.mock.hand_act(payload)
        code, body = ctx.hand.act(payload)
        return JSONResponse(status_code=code, content=body)

    @app.get("/api/hand/audit")
    def api_hand_audit(limit: int = Query(default=100, ge=1, le=1000)) -> dict[str, Any]:
        file_entries = _read_audit_jsonl(ctx.audit_path, limit=limit)
        if file_entries:
            return {"entries": file_entries}
        if ctx.mock_mode and ctx.mock:
            return {"entries": ctx.mock.hand_audit(limit=limit)}
        return {"entries": []}

    # ------------------------------------------------------------------
    # Autonomous Goal Runner & SSE Events (`/api/runs/*`, `/api/events`)
    # ------------------------------------------------------------------

    @app.post("/api/runs")
    async def api_runs_start(request: Request) -> dict[str, Any]:
        payload = await request.json()
        goal = str(payload.get("goal") or "").strip()
        model = str(payload.get("model") or "").strip()
        if not model:
            _, avail, _ = ctx.llm.list_models() if not ctx.mock_mode else (True, ["mock-model"], None)
            model = avail[0] if avail else "local-model"
        max_steps = int(payload.get("max_steps") or 25)
        max_tokens = int(payload.get("max_tokens") or 1500)
        window = payload.get("window")
        try:
            return ctx.runner.start_run(
                goal=goal,
                model=model,
                max_steps=max_steps,
                max_tokens=max_tokens,
                window=window,
            )
        except ValueError as exc:
            raise HTTPException(status_code=400, detail=str(exc)) from exc
        except RuntimeError as exc:
            raise HTTPException(status_code=409, detail=str(exc)) from exc

    @app.get("/api/runs")
    def api_runs_list(limit: int = Query(default=50, ge=1, le=200)) -> dict[str, Any]:
        return {"runs": ctx.runner.list_runs(limit=limit)}

    @app.post("/api/runs/pause")
    def api_runs_pause() -> dict[str, Any]:
        return ctx.runner.pause()

    @app.post("/api/runs/resume")
    def api_runs_resume() -> dict[str, Any]:
        return ctx.runner.resume()

    @app.post("/api/runs/stop")
    def api_runs_stop() -> dict[str, Any]:
        return ctx.runner.stop()

    @app.get("/api/runs/{run_id}")
    def api_runs_get(run_id: str) -> dict[str, Any]:
        rec = ctx.runner.get_run(run_id)
        if not rec:
            raise HTTPException(status_code=404, detail=f"Run {run_id!r} not found.")
        return rec

    @app.get("/api/events")
    async def api_events(request: Request) -> StreamingResponse:
        loop = asyncio.get_running_loop()
        q = ctx.events.subscribe(loop)

        async def event_stream():
            try:
                # Immediately push current runner status snapshot
                init_payload = json.dumps(ctx.runner.status_snapshot(), ensure_ascii=False)
                yield f"event: status\ndata: {init_payload}\n\n"
                while True:
                    if await request.is_disconnected():
                        break
                    try:
                        item = await asyncio.wait_for(q.get(), timeout=15.0)
                        ev_name = item.get("event", "log")
                        ev_data = json.dumps(item.get("data", {}), ensure_ascii=False)
                        yield f"event: {ev_name}\ndata: {ev_data}\n\n"
                    except asyncio.TimeoutError:
                        yield ": keepalive\n\n"
            finally:
                ctx.events.unsubscribe(q)

        return StreamingResponse(
            event_stream(),
            media_type="text/event-stream",
            headers={
                "Cache-Control": "no-cache",
                "Connection": "keep-alive",
                "X-Accel-Buffering": "no",
            },
        )

    # ------------------------------------------------------------------
    # Static SPA Serving (`cue/web/dist/` at `/` with fallback to `index.html`)
    # ------------------------------------------------------------------

    @app.get("/{full_path:path}", include_in_schema=False)
    def serve_spa(full_path: str) -> Response:
        if full_path.startswith("api/"):
            raise HTTPException(status_code=404, detail="API endpoint not found")

        dist_dir = ctx.web_dist_dir.resolve()
        if dist_dir.exists():
            rel = full_path.lstrip("/")
            if rel:
                candidate = (dist_dir / rel).resolve()
                if str(candidate).startswith(str(dist_dir)) and candidate.is_file():
                    return FileResponse(candidate)
            index_file = dist_dir / "index.html"
            if index_file.is_file():
                return FileResponse(index_file)

        return HTMLResponse(
            content=(
                "<!doctype html><html><body style='font-family:sans-serif;background:#0f172a;color:#e2e8f0;padding:2rem'>"
                "<h1>Cue Backend Running</h1>"
                "<p>Frontend bundle not found in <code>cue/web/dist/</code>. "
                "Build it with <code>cd cue/web &amp;&amp; npm install &amp;&amp; npm run build</code>.</p>"
                "</body></html>"
            ),
            status_code=200,
        )

    return app


app = create_app()


def main() -> None:
    import uvicorn

    host = os.environ.get("CUE_HOST", "0.0.0.0")
    port = int(os.environ.get("CUE_PORT", "48720"))
    urls = discover_tailscale_urls(port)
    print(f"[cue] starting on http://{host}:{port} (mock={_env_truthy('CUE_MOCK')})", flush=True)
    for u in urls:
        print(f"[cue] reachable at {u}", flush=True)
    uvicorn.run(app, host=host, port=port, log_level="info")


if __name__ == "__main__":
    main()
