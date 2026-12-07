"""Minimal zero-dependency MCP server (JSON-RPC 2.0 over stdio) for AgentDigitalSight.

Exposes `sight-server` (Eye) and `sight-hand` (Hand) as standard MCP tools so any
MCP-compatible agent (Claude Code, Antigravity, Cursor, etc.) can perceive and act
on a computer purely from pixels:
  - `hand_health`: inspect backend, dry_run, gate_mode (strict|guarded|risky), killed
  - `observe_screen`: capture & return numbered hierarchical scene text + structural diff
  - `query_element`: find elements matching a label/role query
  - `act`: execute one mouse/keyboard step via `sight-hand` using element numbers from `observe_screen`

Environment variables:
  SIGHT_EYE_URL    (default http://127.0.0.1:48721)
  SIGHT_HAND_URL   (default http://127.0.0.1:48722)
  SIGHT_TOKEN      (optional bearer token for eye; "none" to disable)
  HAND_TOKEN       (optional bearer token for hand; "none" to disable)
  HAND_EYE_SESSION (optional existing eye session id; auto-creates screen session if unset)
  HAND_WINDOW      (optional window title guard)
"""

from __future__ import annotations

import json
import os
import sys
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "agent_bench"))
from scene_text import select_and_format_scene  # noqa: E402

NO_PROXY_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))

TOOLS = [
    {
        "name": "hand_health",
        "description": "Check sight-hand status, input backend, safety gate_mode (strict/guarded/risky), and kill-switch state.",
        "inputSchema": {"type": "object", "properties": {}, "additionalProperties": False},
    },
    {
        "name": "observe_screen",
        "description": "Capture the screen via sight-server and return numbered hierarchical UI elements plus changes since the previous observation.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "include_coords": {
                    "type": "boolean",
                    "description": "Include raw (x,y) coordinates on each element line (default false).",
                },
            },
            "additionalProperties": False,
        },
    },
    {
        "name": "query_element",
        "description": "Search the current eye session for elements matching a text label and optional role hint.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "text": {"type": "string", "description": "Label or text to search for."},
                "role_hint": {"type": "string", "description": "Optional ElementRole (Button, TextBox, Dropdown, Checkbox, etc.)."},
            },
            "required": ["text"],
            "additionalProperties": False,
        },
    },
    {
        "name": "act",
        "description": "Send one mouse or keyboard action to sight-hand. Reference elements by their 1-based number from the latest observe_screen call.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "do": {
                    "type": "string",
                    "enum": ["click", "double_click", "right_click", "hover", "drag", "type", "key", "scroll"],
                },
                "element": {"type": "integer", "description": "1-based element number from observe_screen."},
                "to_element": {"type": "integer", "description": "Destination 1-based element number (for do='drag')."},
                "dx": {"type": "number", "description": "Optional horizontal pixel offset (for do='drag')."},
                "dy": {"type": "number", "description": "Optional vertical pixel offset (for do='drag')."},
                "text": {"type": "string", "description": "Text to type (for do='type')."},
                "keys": {"type": "string", "description": "Key or combo like 'enter', 'ctrl+a', 'page_down' (for do='key')."},
                "scroll": {"type": "integer", "description": "Scroll notches: negative scrolls down, positive scrolls up (for do='scroll')."},
                "expect": {"type": "string", "enum": ["change", "none"], "description": "Post-action verification mode."},
                "approval_id": {"type": "string", "description": "Single-use approval_id if a prior step returned NeedsUser."},
            },
            "required": ["do"],
            "additionalProperties": False,
        },
    },
]


def _http(
    method: str,
    url: str,
    body: dict[str, Any] | None = None,
    token: str | None = None,
    timeout: int = 60,
) -> tuple[int, Any]:
    headers: dict[str, str] = {}
    data = None
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    if token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with NO_PROXY_OPENER.open(req, timeout=timeout) as r:
            raw = r.read().decode("utf-8", errors="replace")
            try:
                return r.status, json.loads(raw)
            except Exception:
                return r.status, raw
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", errors="replace")
        try:
            return e.code, json.loads(raw)
        except Exception:
            return e.code, raw


class SightMcpServer:
    def __init__(
        self,
        eye_url: str | None = None,
        hand_url: str | None = None,
        eye_token: str | None = None,
        hand_token: str | None = None,
        session_id: str | None = None,
        window: str | None = None,
    ) -> None:
        self.eye_url = (eye_url or os.environ.get("SIGHT_EYE_URL") or "http://127.0.0.1:48721").rstrip("/")
        self.hand_url = (hand_url or os.environ.get("SIGHT_HAND_URL") or "http://127.0.0.1:48722").rstrip("/")
        et = eye_token if eye_token is not None else os.environ.get("SIGHT_TOKEN")
        ht = hand_token if hand_token is not None else os.environ.get("HAND_TOKEN")
        self.eye_token = None if et in (None, "", "none") else et
        self.hand_token = None if ht in (None, "", "none") else ht
        self.session_id = session_id or os.environ.get("HAND_EYE_SESSION") or None
        self.window = window or os.environ.get("HAND_WINDOW") or None
        self.prev_obs: dict[str, Any] | None = None
        self.last_obs: dict[str, Any] | None = None
        self.last_els: list[dict[str, Any]] = []

    def _ensure_session(self) -> str:
        if self.session_id:
            return self.session_id
        payload = {"mode": "window", "target": self.window} if self.window else {"mode": "screen"}
        st, body = _http("POST", f"{self.eye_url}/sessions", payload, self.eye_token)
        if st not in (200, 201) or not isinstance(body, dict) or "id" not in body:
            raise RuntimeError(f"failed to open eye session: HTTP {st} {body}")
        self.session_id = body["id"]
        return self.session_id

    def call_tool(self, name: str, args: dict[str, Any]) -> dict[str, Any]:
        if name == "hand_health":
            st, body = _http("GET", f"{self.hand_url}/health")
            return {"content": [{"type": "text", "text": json.dumps({"http": st, "health": body}, indent=2)}]}

        if name == "observe_screen":
            sid = self._ensure_session()
            st, obs = _http("GET", f"{self.eye_url}/sessions/{sid}/observe", token=self.eye_token)
            if st != 200 or not isinstance(obs, dict) or "revision" not in obs:
                return {"isError": True, "content": [{"type": "text", "text": f"observe failed: HTTP {st} {obs}"}]}
            include_coords = bool(args.get("include_coords", False))
            els, formatted = select_and_format_scene(obs, prev_obs=self.prev_obs, include_coords=include_coords)
            self.prev_obs = obs
            self.last_obs = obs
            self.last_els = els
            rev = obs.get("revision", {})
            header = f"Session {sid} rev=({rev.get('epoch')},{rev.get('sequence')}) elements={len(els)}\n"
            return {"content": [{"type": "text", "text": header + formatted}]}

        if name == "query_element":
            sid = self._ensure_session()
            q: dict[str, Any] = {"text": args["text"]}
            if args.get("role_hint"):
                q["role_hint"] = args["role_hint"]
            st, body = _http("POST", f"{self.eye_url}/sessions/{sid}/query", q, self.eye_token)
            return {"content": [{"type": "text", "text": json.dumps({"http": st, "result": body}, indent=2)}]}

        if name == "act":
            req: dict[str, Any] = {"do": args["do"], "timeout_ms": 3000}
            if self.window:
                req["window"] = self.window
            if args.get("element") is not None:
                n = int(args["element"])
                if not (1 <= n <= len(self.last_els)) or self.last_obs is None:
                    return {
                        "isError": True,
                        "content": [{"type": "text", "text": f"element {n} not found in latest observe_screen (have {len(self.last_els)})"}],
                    }
                el = self.last_els[n - 1]
                rev = {
                    "epoch": self.last_obs["revision"]["epoch"],
                    "sequence": self.last_obs["revision"]["sequence"],
                }
                if el.get("_synthetic"):
                    req["target"] = {"bounds": el["bounds"], "rev": rev}
                else:
                    req["target"] = {
                        "id": el["id"],
                        "label": el.get("label"),
                        "role": el.get("role"),
                        "bounds": el["bounds"],
                        "region": el.get("region"),
                        "rev": rev,
                    }
            if args.get("to_element") is not None:
                tn = int(args["to_element"])
                if not (1 <= tn <= len(self.last_els)) or self.last_obs is None:
                    return {
                        "isError": True,
                        "content": [{"type": "text", "text": f"to_element {tn} not found in latest observe_screen"}],
                    }
                tel = self.last_els[tn - 1]
                rev = {
                    "epoch": self.last_obs["revision"]["epoch"],
                    "sequence": self.last_obs["revision"]["sequence"],
                }
                req["to_target"] = (
                    {"bounds": tel["bounds"], "rev": rev}
                    if tel.get("_synthetic")
                    else {
                        "id": tel["id"],
                        "label": tel.get("label"),
                        "role": tel.get("role"),
                        "bounds": tel["bounds"],
                        "region": tel.get("region"),
                        "rev": rev,
                    }
                )
            for k in ("text", "keys", "scroll", "dx", "dy", "expect", "approval_id"):
                if args.get(k) is not None:
                    req[k] = args[k]
            st, body = _http("POST", f"{self.hand_url}/act", req, self.hand_token)
            return {"content": [{"type": "text", "text": json.dumps({"http": st, "result": body}, indent=2)}]}

        return {"isError": True, "content": [{"type": "text", "text": f"unknown tool: {name}"}]}

    def handle_message(self, msg: dict[str, Any]) -> dict[str, Any] | None:
        method = msg.get("method")
        req_id = msg.get("id")
        if method == "notifications/initialized":
            return None
        if method == "initialize":
            return {
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "sight-mcp", "version": "0.1.0"},
                },
            }
        if method == "tools/list":
            return {"jsonrpc": "2.0", "id": req_id, "result": {"tools": TOOLS}}
        if method == "tools/call":
            params = msg.get("params") or {}
            try:
                res = self.call_tool(params.get("name", ""), params.get("arguments") or {})
            except Exception as e:
                res = {"isError": True, "content": [{"type": "text", "text": str(e)}]}
            return {"jsonrpc": "2.0", "id": req_id, "result": res}
        if req_id is None:
            return None
        return {
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {"code": -32601, "message": f"Method not found: {method}"},
        }


def main() -> None:
    srv = SightMcpServer()
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except Exception:
            continue
        resp = srv.handle_message(msg)
        if resp is not None:
            sys.stdout.write(json.dumps(resp) + "\n")
            sys.stdout.flush()


if __name__ == "__main__":
    main()
