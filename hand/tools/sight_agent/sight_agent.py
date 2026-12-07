"""Standalone autonomous agent CLI for AgentDigitalSight.

Talks strictly over HTTP to:
  - sight-server (Eye, default http://127.0.0.1:48721)
  - sight-hand   (Hand, default http://127.0.0.1:48722)
  - OpenAI-compatible LLM endpoint (default LM Studio http://127.0.0.1:1234/v1)

Reads GET /health from sight-hand at startup and automatically adapts its
system prompt for `strict`, `guarded`, or `risky` gate modes. Includes:
  - `max_tokens=1500` + truncated-JSON recovery
  - Multi-action batching (`actions: [...]`)
  - Stuck-loop / repeated-NoEffect recovery hints
  - Post-submit verification (forbids `done` inside the same batch as a mutating click)
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "agent_bench"))
from scene_text import select_and_format_scene  # noqa: E402

NO_PROXY_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))

ACTION_ITEM_SCHEMA = {
    "type": "object",
    "properties": {
        "action": {
            "type": "string",
            "enum": [
                "click",
                "double_click",
                "right_click",
                "hover",
                "drag",
                "type",
                "key",
                "scroll",
                "done",
                "give_up",
            ],
        },
        "element": {"type": ["integer", "null"]},
        "to_element": {"type": ["integer", "null"]},
        "text": {"type": ["string", "null"]},
        "keys": {"type": ["string", "null"]},
        "amount": {"type": ["integer", "null"]},
    },
    "required": ["action", "element", "to_element", "text", "keys", "amount"],
    "additionalProperties": False,
}

SCHEMA = {
    "type": "object",
    "properties": {
        "thought": {"type": "string"},
        "actions": {
            "type": "array",
            "items": ACTION_ITEM_SCHEMA,
            "minItems": 1,
            "maxItems": 8,
        },
    },
    "required": ["thought", "actions"],
    "additionalProperties": False,
}

MUTATING_WORDS = (
    "submit",
    "send",
    "confirm",
    "save",
    "apply",
    "verify",
    "place order",
    "checkout",
    "delete",
    "publish",
    "post",
)


def build_system_prompt(gate_mode: str) -> str:
    gate_mode = (gate_mode or "strict").lower()
    if gate_mode == "risky":
        gate_rule = (
            "The hand is running in autonomous RISKY mode: gated actions (Submit, Confirm, Send, "
            "Save, Delete, etc.) execute immediately without human approval. Complete the entire "
            "goal end-to-end—including clicking final Submit/Confirm buttons—and ALWAYS wait one "
            "extra turn after clicking Submit/Confirm to visually verify the confirmation message "
            "before replying \"done\"."
        )
        give_up_desc = '- "give_up": the task is truly impossible after trying alternatives.'
    elif gate_mode == "guarded":
        gate_rule = (
            "The hand is running in GUARDED mode: routine completions (Submit, Send, Confirm, "
            "Accept, Post) execute automatically without human approval, while destructive or "
            "financial actions (Buy, Pay, Delete, Reset) still return NeedsUser. Verify any "
            "post-submit confirmation screen before replying \"done\"."
        )
        give_up_desc = (
            '- "give_up": the task is impossible, or a destructive/financial step returned NeedsUser.'
        )
    else:
        gate_rule = (
            "The hand is running in STRICT mode: irreversible actions (Submit, Send, Delete, Buy, "
            "Confirm, etc.) return NeedsUser for human approval. Stop and reply \"give_up\" if a "
            "required step returns NeedsUser."
        )
        give_up_desc = (
            '- "give_up": the task is impossible, or a step returned NeedsUser (requires human approval).'
        )

    return (
        "You operate a computer for a user purely from a structured list of numbered UI elements "
        "produced by a visual perception engine, acting through mouse and keyboard. Ignore "
        "sponsored ads and decoy buttons. Complete the task in as few turns as possible. Never "
        "give up just because a modal/popup is covering the page or a control is below the fold—"
        "dismiss popups, switch tabs, or scroll down first. For forms where multiple inputs, "
        "radios, or checkboxes are already visible on the SAME screen, batch them together in "
        "\"actions\" (up to 8 per turn); stop a batch after any action that opens a modal, "
        "dropdown, tab, or submits a form. NEVER include \"done\" in the same batch as a final "
        "Submit/Save/Confirm click—observe the resulting screen first.\n"
        f"{gate_rule}\n\n"
        "Reply with exactly one JSON object per turn:\n"
        '{"thought": "<one short sentence>", "actions": [\n'
        '  {"action": "<action>", "element": <number or null>, "to_element": <number or null>, '
        '"text": <string or null>, "keys": <string or null>, "amount": <number or null>}\n'
        "]}\n\n"
        "Actions:\n"
        '- "click", "double_click", "right_click": on "element".\n'
        '- "hover": move pointer onto "element" without clicking (reveals hover menus/tooltips).\n'
        '- "drag": drag "element" and drop it onto "to_element".\n'
        '- "type": clicks "element" and types "text" in ONE step (NEVER use "type" on a Dropdown—click the Dropdown first to open its options, then click an option).\n'
        '- "key": press "keys", e.g. "enter", "tab", "esc", "page_down", "ctrl+a".\n'
        '- "scroll": scroll over "element" by "amount" notches (negative scrolls down, positive up).\n'
        '- "done": the task is verified finished on the current screen.\n'
        f"{give_up_desc}"
    )


def parse_reply(text: str) -> dict | None:
    """Parse structured JSON reply, stripping <think> blocks and salvaging complete
    leading actions if the reply was truncated mid-array."""
    cleaned = re.sub(r"<think>.*?</think>", "", text or "", flags=re.S)
    cleaned = re.sub(r"<think>.*$", "", cleaned, flags=re.S).strip()
    m = re.search(r"\{.*", cleaned, flags=re.S)
    if not m:
        return None
    candidate = m.group(0)
    try:
        d = json.loads(candidate)
    except Exception:
        # Salvage any complete action objects if the LLM hit max_tokens mid-JSON.
        items = re.findall(r'\{\s*"action"\s*:\s*"[^"]+"[^{}]*\}', candidate)
        salvaged = []
        for raw_item in items:
            try:
                obj = json.loads(raw_item)
                if isinstance(obj, dict) and obj.get("action"):
                    salvaged.append(obj)
            except Exception:
                pass
        if salvaged:
            return {"thought": "(recovered from truncated JSON)", "actions": salvaged}
        return None
    if not isinstance(d, dict):
        return None
    if isinstance(d.get("actions"), list) and d["actions"]:
        return d
    if d.get("action"):
        return {"thought": d.get("thought") or "", "actions": [d]}
    return None


def strip_premature_done(batch: list[dict], els: list[dict]) -> list[dict]:
    """Enforce post-condition verification: if a batch contains both mutating UI
    actions and a trailing `done`, drop `done` so the agent observes the result first."""
    if len(batch) <= 1:
        return batch
    has_action = any(item.get("action") not in ("done", "give_up") for item in batch)
    if not has_action:
        return batch
    filtered = [item for item in batch if item.get("action") != "done"]
    return filtered or batch


class StuckTracker:
    """Detects repeated NoEffect or identical failing actions and emits a concise recovery hint."""

    def __init__(self) -> None:
        self.recent: list[tuple[str, str, str]] = []

    def record(self, action: str, target_desc: str, status: str) -> None:
        self.recent.append((action, target_desc, status))
        if len(self.recent) > 6:
            self.recent = self.recent[-6:]

    def hint(self) -> str:
        if len(self.recent) < 2:
            return ""
        a1, t1, s1 = self.recent[-1]
        a2, t2, s2 = self.recent[-2]
        if s1 == "NoEffect" and s2 == "NoEffect":
            if a1 == "scroll" and a2 == "scroll":
                return (
                    "RECOVERY HINT: The last 2 scroll actions had NoEffect. You may have "
                    "reached the end of the page, or focus is outside the scrollable area—try "
                    'key "page_down", click the main panel first, or inspect visible controls.'
                )
            return (
                f"RECOVERY HINT: The last 2 actions ({a2} {t2!r}, {a1} {t1!r}) had NoEffect. "
                "Do NOT repeat the same action—check for an open modal/dropdown, scroll to "
                "reveal the control, or pick a different element."
            )
        if a1 == a2 and t1 == t2 and a1 in ("click", "type"):
            return (
                f"RECOVERY HINT: You repeated {a1} on {t1!r} twice in a row. Check if the "
                "element already changed state or if a different button/tab is needed."
            )
        return ""


def http_req(
    method: str,
    url: str,
    body: dict | None = None,
    token: str | None = None,
    timeout: int = 120,
) -> tuple[int, object]:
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


def run_goal(
    goal: str,
    model_key: str,
    eye_url: str,
    hand_url: str,
    llm_url: str,
    session_id: str | None,
    eye_token: str | None,
    hand_token: str | None,
    max_steps: int = 25,
    max_tokens: int = 1500,
    window: str | None = None,
) -> dict:
    # 1. Inspect sight-hand /health for gate_mode and kill-switch state.
    h_status, h_body = http_req("GET", f"{hand_url.rstrip('/')}/health", timeout=15)
    if h_status != 200 or not isinstance(h_body, dict):
        raise RuntimeError(f"sight-hand /health failed: HTTP {h_status} {h_body}")
    if h_body.get("killed"):
        raise RuntimeError("sight-hand kill-switch is active; restart sight-hand first")
    gate_mode = str(h_body.get("gate_mode") or "strict")
    system_prompt = build_system_prompt(gate_mode)

    # 2. Resolve or open an eye session.
    created_session = False
    if not session_id:
        mode_payload = {"mode": "window", "window": window} if window else {"mode": "screen"}
        s_status, s_body = http_req(
            "POST", f"{eye_url.rstrip('/')}/sessions", mode_payload, token=eye_token
        )
        if s_status not in (200, 201) or not isinstance(s_body, dict) or "id" not in s_body:
            raise RuntimeError(f"failed to open eye session: HTTP {s_status} {s_body}")
        session_id = s_body["id"]
        created_session = True

    print(
        f"[sight-agent] model={model_key} gate_mode={gate_mode} session={session_id} max_steps={max_steps}",
        flush=True,
    )

    history: list[str] = []
    tracker = StuckTracker()
    last = "none yet"
    prev_obs = None
    actions_log: list[dict] = []
    final_status = "max_steps"
    use_schema = True
    no_think = "qwen3" in model_key.lower()

    try:
        for step in range(1, max_steps + 1):
            o_status, obs = http_req(
                "GET", f"{eye_url.rstrip('/')}/sessions/{session_id}/observe", token=eye_token
            )
            if o_status != 200 or not isinstance(obs, dict) or "revision" not in obs:
                raise RuntimeError(f"eye observe failed: HTTP {o_status} {str(obs)[:200]}")

            els, formatted = select_and_format_scene(obs, prev_obs=prev_obs)
            prev_obs = obs
            hint = tracker.hint()
            user_prompt = (
                f"Goal: {goal}\nStep {step} of {max_steps}.\n"
                f"Done so far: {'; '.join(history[-12:]) or 'nothing'}\n"
                f"Last result: {last}\n"
                f"{(hint + chr(10)) if hint else ''}\n"
                f"Screen:\n{formatted}"
            )

            body: dict = {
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
                body["response_format"] = {
                    "type": "json_schema",
                    "json_schema": {"name": "action", "strict": True, "schema": SCHEMA},
                }

            t0 = time.time()
            l_status, l_resp = http_req("POST", f"{llm_url.rstrip('/')}/chat/completions", body, timeout=600)
            if l_status != 200 and use_schema:
                use_schema = False
                body.pop("response_format", None)
                l_status, l_resp = http_req("POST", f"{llm_url.rstrip('/')}/chat/completions", body, timeout=600)
            llm_s = round(time.time() - t0, 2)
            if l_status != 200 or not isinstance(l_resp, dict):
                last = f"LLM error HTTP {l_status}"
                actions_log.append({"step": step, "error": last, "llm_s": llm_s})
                continue

            raw_content = l_resp["choices"][0]["message"].get("content") or ""
            reply = parse_reply(raw_content)
            if reply is None:
                last = "invalid or truncated JSON reply — keep thought under 15 words"
                actions_log.append({"step": step, "error": "invalid_json", "raw": raw_content[:300], "llm_s": llm_s})
                continue

            batch = strip_premature_done(reply.get("actions") or [], els)
            thought = (reply.get("thought") or "")[:180]
            finished = False

            for b_idx, item in enumerate(batch):
                act_kind = item.get("action")
                if act_kind in ("done", "give_up"):
                    final_status = act_kind
                    actions_log.append({"step": step, "action": act_kind, "thought": thought, "llm_s": llm_s if b_idx == 0 else 0.0})
                    print(f"  [step {step}] {act_kind.upper()}: {thought}", flush=True)
                    finished = True
                    break

                req: dict = {"do": act_kind, "timeout_ms": 3000}
                if window:
                    req["window"] = window
                n = item.get("element")
                el = None
                if isinstance(n, int) and 1 <= n <= len(els):
                    el = els[n - 1]
                    rev = {"epoch": obs["revision"]["epoch"], "sequence": obs["revision"]["sequence"]}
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
                elif act_kind in ("click", "double_click", "right_click", "hover", "drag"):
                    last = f"element {n!r} not in list"
                    break

                if act_kind == "drag":
                    tn = item.get("to_element")
                    if isinstance(tn, int) and 1 <= tn <= len(els):
                        tel = els[tn - 1]
                        rev = {"epoch": obs["revision"]["epoch"], "sequence": obs["revision"]["sequence"]}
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
                        break

                if act_kind == "type":
                    req["text"] = item.get("text") or ""
                    req["expect"] = "change"
                elif act_kind == "key":
                    req["keys"] = item.get("keys") or ""
                elif act_kind == "scroll":
                    req["scroll"] = item.get("amount") or -5

                _, res = http_req("POST", f"{hand_url.rstrip('/')}/act", req, token=hand_token)
                res = res if isinstance(res, dict) else {"status": "Error", "detail": str(res)}
                st = res.get("status", "Error")
                detail = (res.get("detail") or "")[:180]
                target_lbl = (el.get("label") if el else None) or req.get("keys") or req.get("text") or ""
                tracker.record(act_kind, target_lbl, st)
                last = f"{st}: {detail}"
                if res.get("bypassed_gate"):
                    last += f" [auto-approved: {res['bypassed_gate']}]"
                history.append(f"{act_kind} {target_lbl!r} -> {st}")
                actions_log.append({
                    "step": step,
                    "batch_idx": b_idx,
                    "action": act_kind,
                    "target": target_lbl,
                    "status": st,
                    "detail": detail,
                    "bypassed_gate": res.get("bypassed_gate"),
                    "llm_s": llm_s if b_idx == 0 else 0.0,
                })
                print(f"  [step {step}.{b_idx}] {act_kind} {target_lbl!r} -> {st}", flush=True)
                if st != "Done":
                    break
            if finished:
                break
    finally:
        if created_session and session_id:
            try:
                http_req("DELETE", f"{eye_url.rstrip('/')}/sessions/{session_id}", token=eye_token)
            except Exception:
                pass

    return {"goal": goal, "gate_mode": gate_mode, "status": final_status, "actions": actions_log}


def main() -> None:
    ap = argparse.ArgumentParser(description="Standalone AgentDigitalSight autonomous runner")
    ap.add_argument("--goal", required=True, help="Plain-English goal to accomplish")
    ap.add_argument("--model", default="google/gemma-4-e4b", help="LLM model key in LM Studio")
    ap.add_argument("--eye", default=os.environ.get("SIGHT_EYE_URL", "http://127.0.0.1:48721"))
    ap.add_argument("--hand", default=os.environ.get("SIGHT_HAND_URL", "http://127.0.0.1:48722"))
    ap.add_argument("--llm", default=os.environ.get("SIGHT_LLM_URL", "http://127.0.0.1:1234/v1"))
    ap.add_argument("--session", default=os.environ.get("HAND_EYE_SESSION"))
    ap.add_argument("--eye-token", default=os.environ.get("SIGHT_TOKEN"))
    ap.add_argument("--hand-token", default=os.environ.get("HAND_TOKEN"))
    ap.add_argument("--window", default=os.environ.get("HAND_WINDOW"))
    ap.add_argument("--max-steps", type=int, default=25)
    ap.add_argument("--max-tokens", type=int, default=1500)
    args = ap.parse_args()

    out = run_goal(
        goal=args.goal,
        model_key=args.model,
        eye_url=args.eye,
        hand_url=args.hand,
        llm_url=args.llm,
        session_id=args.session,
        eye_token=args.eye_token if args.eye_token != "none" else None,
        hand_token=args.hand_token if args.hand_token != "none" else None,
        max_steps=args.max_steps,
        max_tokens=args.max_tokens,
        window=args.window,
    )
    print(json.dumps(out, indent=2))


if __name__ == "__main__":
    main()
