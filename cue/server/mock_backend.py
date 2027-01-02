"""Rich stateful `CUE_MOCK=1` simulator for Eye, Hand, and LM Studio.

Allows both User Mode and Dev Mode in Cue to work end-to-end without live
`sight-server`, `sight-hand`, or LM Studio processes running.
"""

from __future__ import annotations

import copy
import io
import json
import threading
import time
import uuid
from typing import Any

try:
    from PIL import Image, ImageDraw, ImageFont

    HAS_PIL = True
except ImportError:  # pragma: no cover
    HAS_PIL = False

FRAME_WIDTH = 1180
FRAME_HEIGHT = 860

# Minimal valid 1x1 JPEG bytes used only if Pillow is unavailable.
_FALLBACK_JPEG = bytes.fromhex(
    "ffd8ffe000104a46494600010100000100010000ffdb004300080606070605080707070909"
    "080a0c140d0c0b0b0c1912130f141d1a1f1e1d1a1c1c20242e2720222c231c1c2837292c"
    "30313434341f27393d38323c2e333432ffc0000b080001000101011100ffc40014000100"
    "000000000000000000000000000009ffc400141001000000000000000000000000000000"
    "00ffda0008010100003f007fbff9ffd9"
)


def _now_ms() -> int:
    return int(time.time() * 1000)


def _safe_point(b: dict[str, float]) -> dict[str, float]:
    margin = min(b["width"] * 0.5, b["height"] * 0.5)
    return {
        "x": round(b["x"] + b["width"] * 0.5, 1),
        "y": round(b["y"] + b["height"] * 0.5, 1),
        "edge_margin_px": round(margin, 1),
    }


def _make_el(
    el_id: str,
    role: str,
    label: str | None,
    x: float,
    y: float,
    w: float,
    h: float,
    *,
    confidence: float = 0.96,
    provenance: str = "Tier1",
    region: str | None = "reg_win_main",
    group: str | None = None,
    state: dict[str, Any] | None = None,
) -> dict[str, Any]:
    bounds = {"x": float(x), "y": float(y), "width": float(w), "height": float(h)}
    el: dict[str, Any] = {
        "id": el_id,
        "role": role,
        "label": label,
        "bounds": bounds,
        "safe_point": _safe_point(bounds),
        "calibrated": None,
        "confidence": confidence,
        "provenance": provenance,
        "state": state if state is not None else {"enabled": True},
    }
    if region is not None:
        el["region"] = region
    if group is not None:
        el["group"] = group
    return el


class MockBackend:
    """Thread-safe in-memory simulation of Eye, Hand, and LM Studio."""

    def __init__(self) -> None:
        self._lock = threading.RLock()
        self._epoch = 1
        self._sequence = 1
        self._scene_name = "deployment_portal"
        self._modal_open = True
        self._dropdown_open = False
        self._submitted = False
        self._email_value = ""
        self._env_value = "Staging (us-east-1)"
        self._notify_checked = False
        self._dirty_regions: list[dict[str, float]] = [
            {"x": 320.0, "y": 240.0, "width": 540.0, "height": 290.0}
        ]
        self._sessions: dict[str, dict[str, Any]] = {
            "mock-session-1": {
                "id": "mock-session-1",
                "mode": "screen",
                "target": "Display 1 (1180x860)",
                "created_at_ms": _now_ms(),
            }
        }
        self._active_session = "mock-session-1"
        self._memory: list[dict[str, Any]] = [
            {
                "label": "Settings Gear",
                "role": "Icon",
                "bounds": {"x": 1092.0, "y": 10.0, "width": 28.0, "height": 28.0},
                "samples": 3,
                "created_at_ms": _now_ms() - 3600_000,
            },
            {
                "label": "Notification Bell",
                "role": "Icon",
                "bounds": {"x": 1052.0, "y": 10.0, "width": 28.0, "height": 28.0},
                "samples": 2,
                "created_at_ms": _now_ms() - 1800_000,
            },
            {
                "label": "Close Modal",
                "role": "Button",
                "bounds": {"x": 822.0, "y": 252.0, "width": 26.0, "height": 26.0},
                "samples": 1,
                "created_at_ms": _now_ms() - 600_000,
            },
        ]
        self._approvals: list[dict[str, Any]] = []
        self._audit_entries: list[dict[str, Any]] = [
            {
                "timestamp_ms": _now_ms() - 45_000,
                "action": "click",
                "target": "Deployments",
                "status": "Done",
                "detail": "Clicked navigation tab 'Deployments'",
                "elapsed_ms": 142,
                "gate_mode": "guarded",
                "bypassed_gate": None,
            },
            {
                "timestamp_ms": _now_ms() - 18_000,
                "action": "hover",
                "target": "Target Environment",
                "status": "Done",
                "detail": "Hovered dropdown control",
                "elapsed_ms": 64,
                "gate_mode": "guarded",
                "bypassed_gate": None,
            },
        ]
        self._gate_mode = "guarded"
        self._models = [
            "google/gemma-4-e4b",
            "qwen/qwen3-8b-instruct",
            "meta/llama-3.3-8b-instruct",
        ]
        self._frame_cache_seq: int = -1
        self._frame_cache_bytes: bytes = _FALLBACK_JPEG

    # ------------------------------------------------------------------
    # State helpers
    # ------------------------------------------------------------------

    def reset_for_run(self) -> None:
        """Reset modal/form state so a fresh mock autonomous run walks through multiple steps."""
        with self._lock:
            self._modal_open = True
            self._dropdown_open = False
            self._submitted = False
            self._email_value = ""
            self._env_value = "Staging (us-east-1)"
            self._notify_checked = False
            self._sequence += 1
            self._dirty_regions = [{"x": 320.0, "y": 240.0, "width": 540.0, "height": 290.0}]

    def _build_regions_and_elements(
        self,
    ) -> tuple[list[dict[str, Any]], list[dict[str, Any]], list[dict[str, Any]]]:
        regions: list[dict[str, Any]] = [
            {
                "id": "reg_sysbar",
                "kind": "SystemBar",
                "label": "Desktop Bar",
                "bounds": {"x": 0.0, "y": 0.0, "width": float(FRAME_WIDTH), "height": 44.0},
            },
            {
                "id": "reg_win_main",
                "kind": "Window",
                "label": "CloudOps Console — Deployment Portal",
                "bounds": {"x": 40.0, "y": 64.0, "width": 1100.0, "height": 756.0},
            },
        ]
        groups: list[dict[str, Any]] = [
            {
                "id": "grp_form",
                "kind": "Form",
                "label": "Release Configuration",
                "bounds": {"x": 96.0, "y": 210.0, "width": 640.0, "height": 340.0},
            },
            {
                "id": "grp_actions",
                "kind": "Toolbar",
                "label": "Actions",
                "bounds": {"x": 96.0, "y": 580.0, "width": 640.0, "height": 64.0},
            },
        ]

        elements: list[dict[str, Any]] = [
            # SystemBar
            _make_el(
                "el_sys_brand",
                "Text",
                "AgentDigitalSight OS",
                18,
                10,
                190,
                24,
                confidence=0.99,
                provenance="Tier0",
                region="reg_sysbar",
            ),
            _make_el(
                "el_sys_bell",
                "Icon",
                "Notification Bell",
                1052,
                8,
                28,
                28,
                confidence=0.95,
                provenance="Tier1",
                region="reg_sysbar",
            ),
            _make_el(
                "el_sys_gear",
                "Icon",
                "Settings Gear",
                1092,
                8,
                28,
                28,
                confidence=0.97,
                provenance="Tier1",
                region="reg_sysbar",
            ),
            _make_el(
                "el_sys_clock",
                "Text",
                "14:28 UTC",
                1128,
                10,
                44,
                24,
                confidence=0.98,
                provenance="Tier0",
                region="reg_sysbar",
            ),
            # Window Tab Bar & Toolbar
            _make_el(
                "el_tab_deploy",
                "Button",
                "Deployments",
                64,
                80,
                130,
                32,
                confidence=0.98,
                region="reg_win_main",
            ),
            _make_el(
                "el_tab_logs",
                "Button",
                "Live Logs",
                206,
                80,
                110,
                32,
                confidence=0.96,
                region="reg_win_main",
            ),
            _make_el(
                "el_tab_metrics",
                "Button",
                "Metrics",
                328,
                80,
                96,
                32,
                confidence=0.95,
                region="reg_win_main",
            ),
            _make_el(
                "el_refresh_icon",
                "Icon",
                "Refresh Status",
                1074,
                80,
                34,
                32,
                confidence=0.93,
                region="reg_win_main",
            ),
            # Main Form Controls
            _make_el(
                "el_email_input",
                "TextBox",
                f"Recipient Email: {self._email_value}" if self._email_value else "Recipient Email",
                110,
                248,
                420,
                42,
                confidence=0.97,
                region="reg_win_main",
                group="grp_form",
            ),
            _make_el(
                "el_env_dropdown",
                "Dropdown",
                f"Target Environment ({self._env_value})",
                110,
                326,
                420,
                42,
                confidence=0.96,
                region="reg_win_main",
                group="grp_form",
            ),
            _make_el(
                "el_notify_chk",
                "Checkbox",
                "Send confirmation receipt",
                110,
                404,
                260,
                30,
                confidence=0.95,
                region="reg_win_main",
                group="grp_form",
                state={"enabled": True, "checked": self._notify_checked},
            ),
            # Action buttons
            _make_el(
                "el_submit_btn",
                "Button",
                "Submit Deployment",
                110,
                590,
                195,
                44,
                confidence=0.99,
                region="reg_win_main",
                group="grp_actions",
            ),
            _make_el(
                "el_cancel_btn",
                "Button",
                "Cancel",
                320,
                590,
                110,
                44,
                confidence=0.96,
                region="reg_win_main",
                group="grp_actions",
            ),
            _make_el(
                "el_delete_btn",
                "Button",
                "Delete Production Cluster",
                520,
                590,
                220,
                44,
                confidence=0.97,
                region="reg_win_main",
                group="grp_actions",
            ),
            # Status / Confirmation Area
            _make_el(
                "el_status_banner",
                "Text",
                (
                    f"Deployment Confirmed — Receipt queued for {self._email_value or 'ops@company.io'}"
                    if self._submitted
                    else "Status: Ready to deploy v2.4.1"
                ),
                110,
                680,
                620,
                36,
                confidence=0.98,
                provenance="Tier1",
                region="reg_win_main",
            ),
            # Side info card
            _make_el(
                "el_cluster_health",
                "Text",
                "Cluster eu-west-1: Healthy (99.98%)",
                780,
                248,
                310,
                34,
                confidence=0.94,
                region="reg_win_main",
            ),
        ]

        if self._dropdown_open:
            elements.extend(
                [
                    _make_el(
                        "el_opt_staging",
                        "Button",
                        "Staging (us-east-1)",
                        110,
                        370,
                        420,
                        34,
                        confidence=0.97,
                        region="reg_win_main",
                        group="grp_form",
                    ),
                    _make_el(
                        "el_opt_prod",
                        "Button",
                        "Production (eu-west-1)",
                        110,
                        406,
                        420,
                        34,
                        confidence=0.97,
                        region="reg_win_main",
                        group="grp_form",
                    ),
                ]
            )

        if self._modal_open:
            regions.insert(
                0,
                {
                    "id": "reg_dialog_cookie",
                    "kind": "Dialog",
                    "label": "Release Notice",
                    "bounds": {"x": 320.0, "y": 240.0, "width": 540.0, "height": 290.0},
                },
            )
            elements.extend(
                [
                    _make_el(
                        "el_modal_title",
                        "Text",
                        "Maintenance Window Notice: Automated deploys active",
                        352,
                        274,
                        450,
                        30,
                        confidence=0.98,
                        region="reg_dialog_cookie",
                    ),
                    _make_el(
                        "el_modal_close",
                        "Button",
                        "Close Modal",
                        822,
                        252,
                        26,
                        26,
                        confidence=0.94,
                        region="reg_dialog_cookie",
                    ),
                    _make_el(
                        "el_modal_accept",
                        "Button",
                        "Dismiss Notice",
                        590,
                        456,
                        150,
                        42,
                        confidence=0.99,
                        region="reg_dialog_cookie",
                    ),
                    _make_el(
                        "el_modal_learn",
                        "Button",
                        "View Changelog",
                        420,
                        456,
                        150,
                        42,
                        confidence=0.95,
                        region="reg_dialog_cookie",
                    ),
                ]
            )

        return regions, groups, elements

    # ------------------------------------------------------------------
    # Eye Mock API
    # ------------------------------------------------------------------

    def eye_health(self) -> dict[str, Any]:
        return {
            "ok": True,
            "mock": True,
            "tier1": {"ready": True, "backend": "mock-onnx", "ocr": "mock-ocr"},
            "tier2": {"ready": True, "backend": "mock-vlm"},
            "sessions": len(self._sessions),
        }

    def eye_sources(self) -> dict[str, Any]:
        return {
            "monitors": [
                {"id": "mon-0", "name": "Display 1 (Primary)", "width": FRAME_WIDTH, "height": FRAME_HEIGHT},
                {"id": "mon-1", "name": "Display 2 (External)", "width": 1920, "height": 1080},
            ],
            "windows": [
                {"id": "win-1", "title": "CloudOps Console — Deployment Portal"},
                {"id": "win-2", "title": "Terminal — PowerShell"},
            ],
            "cameras": [],
        }

    def eye_test_set(self) -> dict[str, Any]:
        return {
            "images": [
                {"name": "deployment_portal", "width": FRAME_WIDTH, "height": FRAME_HEIGHT},
                {"name": "settings_dialog", "width": FRAME_WIDTH, "height": FRAME_HEIGHT},
                {"name": "checkout_confirm", "width": FRAME_WIDTH, "height": FRAME_HEIGHT},
            ]
        }

    def eye_list_sessions(self) -> dict[str, Any]:
        with self._lock:
            return {"sessions": list(self._sessions.values())}

    def eye_create_session(self, payload: dict[str, Any]) -> dict[str, Any]:
        with self._lock:
            sid = f"mock-session-{uuid.uuid4().hex[:6]}"
            sess = {
                "id": sid,
                "mode": payload.get("mode") or "screen",
                "target": payload.get("target") or payload.get("window") or "Display 1",
                "created_at_ms": _now_ms(),
            }
            self._sessions[sid] = sess
            self._active_session = sid
            return sess

    def eye_delete_session(self, session_id: str) -> dict[str, Any]:
        with self._lock:
            self._sessions.pop(session_id, None)
            if self._active_session == session_id:
                self._active_session = next(iter(self._sessions.keys()), "")
            return {"ok": True, "deleted": session_id}

    def eye_load_test_image(self, session_id: str, name: str) -> dict[str, Any]:
        with self._lock:
            self._scene_name = name
            self._modal_open = name == "deployment_portal"
            self._submitted = name == "checkout_confirm"
            self._sequence += 1
            self._dirty_regions = [{"x": 40.0, "y": 64.0, "width": 1100.0, "height": 756.0}]
            return {"ok": True, "session_id": session_id, "image": name, "sequence": self._sequence}

    def eye_observe(self, session_id: str | None = None) -> dict[str, Any]:
        with self._lock:
            sid = session_id or self._active_session or "mock-session-1"
            regions, groups, elements = self._build_regions_and_elements()
            return {
                "revision": {
                    "session_id": sid,
                    "epoch": self._epoch,
                    "sequence": self._sequence,
                    "timestamp_ms": _now_ms(),
                },
                "frame_width": FRAME_WIDTH,
                "frame_height": FRAME_HEIGHT,
                "health": "Clear",
                "elements": elements,
                "dirty_regions": copy.deepcopy(self._dirty_regions),
                "groups": groups,
                "regions": regions,
            }

    def eye_frame_jpg(self, session_id: str | None = None) -> bytes:
        with self._lock:
            if self._frame_cache_seq == self._sequence and self._frame_cache_bytes:
                return self._frame_cache_bytes
            obs = self.eye_observe(session_id)
            jpg = self._render_synthetic_jpeg(obs)
            self._frame_cache_seq = self._sequence
            self._frame_cache_bytes = jpg
            return jpg

    def _render_synthetic_jpeg(self, obs: dict[str, Any]) -> bytes:
        if not HAS_PIL:
            return _FALLBACK_JPEG

        img = Image.new("RGB", (FRAME_WIDTH, FRAME_HEIGHT), (15, 20, 30))
        draw = ImageDraw.Draw(img)
        font = ImageFont.load_default()

        # Subtle grid background
        for gx in range(0, FRAME_WIDTH, 60):
            draw.line([(gx, 44), (gx, FRAME_HEIGHT)], fill=(20, 27, 40), width=1)
        for gy in range(44, FRAME_HEIGHT, 60):
            draw.line([(0, gy), (FRAME_WIDTH, gy)], fill=(20, 27, 40), width=1)

        # Draw regions: SystemBar & Window first, Dialog last
        regions = obs.get("regions", [])
        for reg in sorted(regions, key=lambda r: 1 if r["kind"] == "Dialog" else 0):
            b = reg["bounds"]
            x1, y1, x2, y2 = int(b["x"]), int(b["y"]), int(b["x"] + b["width"]), int(b["y"] + b["height"])
            kind = reg["kind"]
            if kind == "SystemBar":
                draw.rectangle([x1, y1, x2, y2], fill=(22, 29, 43), outline=(45, 58, 82), width=1)
            elif kind == "Window":
                draw.rounded_rectangle([x1, y1, x2, y2], radius=12, fill=(24, 31, 46), outline=(56, 72, 102), width=2)
                draw.rectangle([x1 + 2, y1 + 2, x2 - 2, y1 + 58], fill=(30, 39, 58))
                draw.text((x1 + 20, y1 + 10), reg.get("label") or "Window", fill=(210, 224, 248), font=font)
                # Form container
                draw.rounded_rectangle([90, 205, 745, 558], radius=8, fill=(19, 25, 38), outline=(46, 59, 84), width=1)
                draw.text((110, 218), "Release Configuration", fill=(148, 163, 184), font=font)
                # Side card
                draw.rounded_rectangle([768, 205, 1110, 420], radius=8, fill=(19, 25, 38), outline=(46, 59, 84), width=1)
                draw.text((784, 220), "Telemetry Summary", fill=(148, 163, 184), font=font)
            elif kind == "Dialog":
                # Dim scrim effect via border highlight
                draw.rounded_rectangle([x1 - 4, y1 - 4, x2 + 4, y2 + 4], radius=14, fill=(10, 14, 22))
                draw.rounded_rectangle([x1, y1, x2, y2], radius=12, fill=(32, 41, 61), outline=(99, 102, 241), width=2)
                draw.text((x1 + 22, y1 + 14), reg.get("label") or "Dialog", fill=(224, 231, 255), font=font)

        # Draw elements
        for el in obs.get("elements", []):
            b = el["bounds"]
            x1, y1, x2, y2 = int(b["x"]), int(b["y"]), int(b["x"] + b["width"]), int(b["y"] + b["height"])
            role = el.get("role") or "Text"
            label = el.get("label") or ""
            st = el.get("state") or {}

            if role == "Button":
                is_danger = "Delete" in label
                is_primary = label in ("Submit Deployment", "Dismiss Notice")
                fill = (185, 28, 28) if is_danger else ((37, 99, 235) if is_primary else (42, 54, 78))
                outline = (248, 113, 113) if is_danger else ((96, 165, 250) if is_primary else (71, 85, 105))
                draw.rounded_rectangle([x1, y1, x2, y2], radius=6, fill=fill, outline=outline, width=1)
                draw.text((x1 + 12, y1 + max(4, (y2 - y1) // 2 - 6)), label[:32], fill=(248, 250, 252), font=font)
            elif role == "TextBox":
                draw.rounded_rectangle([x1, y1, x2, y2], radius=6, fill=(15, 23, 42), outline=(71, 85, 105), width=1)
                draw.text((x1 + 12, y1 + 14), label[:52], fill=(226, 232, 240), font=font)
            elif role == "Dropdown":
                draw.rounded_rectangle([x1, y1, x2, y2], radius=6, fill=(15, 23, 42), outline=(99, 102, 241), width=1)
                draw.text((x1 + 12, y1 + 14), label[:48], fill=(226, 232, 240), font=font)
                draw.text((x2 - 22, y1 + 14), "v", fill=(148, 163, 184), font=font)
            elif role == "Checkbox":
                checked = bool(st.get("checked"))
                box_fill = (37, 99, 235) if checked else (15, 23, 42)
                draw.rounded_rectangle([x1, y1 + 4, x1 + 22, y1 + 26], radius=4, fill=box_fill, outline=(96, 165, 250), width=1)
                if checked:
                    draw.text((x1 + 6, y1 + 8), "X", fill=(255, 255, 255), font=font)
                draw.text((x1 + 32, y1 + 9), label[:42], fill=(226, 232, 240), font=font)
            elif role == "Icon":
                draw.rounded_rectangle([x1, y1, x2, y2], radius=6, fill=(38, 49, 70), outline=(71, 85, 105), width=1)
                draw.text((x1 + 8, y1 + 8), (label[:1] or "*").upper(), fill=(191, 219, 254), font=font)
            else:
                text_color = (52, 211, 153) if "Confirmed" in label else (203, 213, 225)
                draw.text((x1 + 4, y1 + 8), label[:68], fill=text_color, font=font)

        # Watermark badge
        draw.text(
            (FRAME_WIDTH - 240, FRAME_HEIGHT - 26),
            f"CUE MOCK | seq={obs['revision']['sequence']} | {self._scene_name}",
            fill=(100, 116, 139),
            font=font,
        )

        buf = io.BytesIO()
        img.save(buf, format="JPEG", quality=85)
        return buf.getvalue()

    def eye_query(self, session_id: str | None, payload: dict[str, Any]) -> dict[str, Any]:
        with self._lock:
            obs = self.eye_observe(session_id)
            target = (payload.get("target") or "").strip().lower()
            role_hint = payload.get("role_hint")
            min_conf = float(payload.get("min_confidence", 0.5))
            max_tier = int(payload.get("max_tier", 1))

            scored: list[tuple[float, dict[str, Any]]] = []
            for el in obs["elements"]:
                lbl = (el.get("label") or "").lower()
                el_role = el.get("role")
                conf = float(el.get("confidence", 0.0))
                if conf < min_conf:
                    continue
                score = 0.0
                if target and target == lbl:
                    score = 1.0
                elif target and target in lbl:
                    score = 0.85
                elif target and any(tok in lbl for tok in target.split() if len(tok) > 2):
                    score = 0.65
                elif not target:
                    score = 0.5
                if role_hint and el_role == role_hint:
                    score += 0.1
                elif role_hint and el_role != role_hint:
                    score *= 0.6
                if score >= 0.5:
                    scored.append((score, el))

            scored.sort(key=lambda pair: pair[0], reverse=True)
            candidates = [el for _, el in scored[:5]]

            if not candidates:
                status = "NotObserved"
                tier_used = f"Tier{min(max_tier, 2)}"
                route = [
                    "tier0:cache_miss",
                    f"tier1:ocr_scan(elements={len(obs['elements'])}) -> 0 matches",
                ]
                if max_tier >= 2:
                    route.append("tier2:vlm_grounding -> NotObserved")
            elif len(candidates) > 1 and scored[0][0] == scored[1][0]:
                status = "Ambiguous"
                tier_used = "Tier1"
                route = [
                    "tier0:cache_miss",
                    f"tier1:semantic_match -> {len(candidates)} tied candidates",
                ]
            else:
                status = "Found"
                tier_used = "Tier0" if max_tier == 0 else "Tier1"
                route = [
                    f"tier0:index_lookup(target={target!r})",
                    f"{tier_used.lower()}:matched id={candidates[0]['id']} conf={candidates[0]['confidence']:.2f}",
                ]

            return {
                "status": status,
                "revision": obs["revision"],
                "health": obs["health"],
                "candidates": candidates,
                "tier_used": tier_used,
                "route_trace": route,
                "latency_us": 14_250 if tier_used == "Tier1" else 2_100,
            }

    def eye_list_memory(self) -> dict[str, Any]:
        with self._lock:
            return {"icons": copy.deepcopy(self._memory)}

    def eye_teach_memory(self, payload: dict[str, Any]) -> dict[str, Any]:
        with self._lock:
            label = (payload.get("label") or "").strip()
            if not label:
                return {"error": "bad_request", "detail": "label is required"}
            entry = {
                "label": label,
                "role": payload.get("role") or "Icon",
                "bounds": payload.get("bounds") or {"x": 0.0, "y": 0.0, "width": 32.0, "height": 32.0},
                "samples": 1,
                "created_at_ms": _now_ms(),
            }
            self._memory = [m for m in self._memory if m["label"] != label]
            self._memory.append(entry)
            return {"ok": True, "icon": entry}

    def eye_delete_memory(self, label: str) -> dict[str, Any]:
        with self._lock:
            before = len(self._memory)
            self._memory = [m for m in self._memory if m["label"] != label]
            return {"ok": True, "deleted": label, "removed": before - len(self._memory)}

    # ------------------------------------------------------------------
    # Hand Mock API
    # ------------------------------------------------------------------

    def hand_health(self) -> dict[str, Any]:
        with self._lock:
            return {
                "ok": True,
                "mock": True,
                "backend": "mock-win32",
                "dry_run": False,
                "eye": "http://127.0.0.1:48721 (mock)",
                "gate_mode": self._gate_mode,
                "allow_passwords": False,
                "killed": False,
            }

    def hand_approvals(self) -> list[dict[str, Any]]:
        with self._lock:
            return copy.deepcopy(self._approvals)

    def hand_answer(self, approval_id: str, approve: bool) -> tuple[int, Any]:
        with self._lock:
            found = next((a for a in self._approvals if a["approval_id"] == approval_id), None)
            if not found:
                return 404, {"error": "not_found", "detail": f"no pending approval {approval_id}"}
            if approve:
                found["approved"] = True
            else:
                self._approvals.remove(found)
            return 200, {"id": approval_id, "approved": approve}

    def hand_audit(self, limit: int = 100) -> list[dict[str, Any]]:
        with self._lock:
            return list(reversed(self._audit_entries[-limit:]))

    def hand_act(self, payload: dict[str, Any]) -> dict[str, Any]:
        with self._lock:
            t0 = time.perf_counter()
            action = payload.get("do") or payload.get("action") or "click"
            raw_target = payload.get("target")
            if isinstance(raw_target, str):
                target: dict[str, Any] = {"label": raw_target}
            elif isinstance(raw_target, dict):
                target = dict(raw_target)
            else:
                target = {}
            if payload.get("element_id") and not target.get("id"):
                target["id"] = str(payload["element_id"])

            raw_to_target = payload.get("to_target")
            if isinstance(raw_to_target, str):
                to_target: dict[str, Any] = {"label": raw_to_target}
            elif isinstance(raw_to_target, dict):
                to_target = dict(raw_to_target)
            else:
                to_target = {}

            text = payload.get("text") or ""
            keys = payload.get("keys") or payload.get("key") or ""
            approval_id = payload.get("approval_id")

            obs_before = self.eye_observe()
            before_rev = {
                "epoch": obs_before["revision"]["epoch"],
                "sequence": obs_before["revision"]["sequence"],
            }

            matched_el = self._resolve_target(obs_before["elements"], target)
            label = (matched_el.get("label") if matched_el else None) or target.get("label") or keys or text or action

            point = None
            if matched_el and matched_el.get("safe_point"):
                point = {"x": matched_el["safe_point"]["x"], "y": matched_el["safe_point"]["y"]}
            elif target.get("bounds"):
                b = target["bounds"]
                point = {"x": b["x"] + b["width"] / 2.0, "y": b["y"] + b["height"] / 2.0}

            to_point = None
            if action == "drag" and to_target:
                tel = self._resolve_target(obs_before["elements"], to_target)
                if tel and tel.get("safe_point"):
                    to_point = {"x": tel["safe_point"]["x"], "y": tel["safe_point"]["y"]}

            # Gate check: destructive actions require approval unless approval_id supplied
            if "delete" in label.lower() and not approval_id:
                aid = f"apr_{uuid.uuid4().hex[:8]}"
                approval = {
                    "approval_id": aid,
                    "reason": "Destructive action blocked by guarded gate",
                    "action": action,
                    "target": label,
                    "created_at_ms": _now_ms(),
                }
                self._approvals.append(approval)
                res = {
                    "status": "NeedsUser",
                    "detail": f"Human approval required before '{label}'",
                    "point": point,
                    "element": matched_el,
                    "before": before_rev,
                    "approval_id": aid,
                    "elapsed_ms": int((time.perf_counter() - t0) * 1000) + 12,
                }
                self._record_audit(action, label, res)
                return res

            bypassed_gate: str | None = None
            changed_areas: list[dict[str, float]] = []

            if action in ("click", "double_click", "right_click"):
                if "dismiss" in label.lower() or "close modal" in label.lower():
                    self._modal_open = False
                    changed_areas.append({"x": 320.0, "y": 240.0, "width": 540.0, "height": 290.0})
                elif "target environment" in label.lower():
                    self._dropdown_open = not self._dropdown_open
                    changed_areas.append({"x": 110.0, "y": 326.0, "width": 420.0, "height": 120.0})
                elif label in ("Staging (us-east-1)", "Production (eu-west-1)"):
                    self._env_value = label
                    self._dropdown_open = False
                    changed_areas.append({"x": 110.0, "y": 326.0, "width": 420.0, "height": 120.0})
                elif "confirmation receipt" in label.lower() or (matched_el and matched_el.get("role") == "Checkbox"):
                    self._notify_checked = not self._notify_checked
                    changed_areas.append({"x": 110.0, "y": 404.0, "width": 260.0, "height": 30.0})
                elif "submit" in label.lower():
                    self._submitted = True
                    bypassed_gate = "guarded:routine_submit"
                    changed_areas.append({"x": 110.0, "y": 680.0, "width": 620.0, "height": 36.0})
                elif matched_el:
                    changed_areas.append(matched_el["bounds"])
            elif action == "type":
                self._email_value = text
                changed_areas.append({"x": 110.0, "y": 248.0, "width": 420.0, "height": 42.0})
            elif action == "key":
                if keys.lower() == "esc" and self._modal_open:
                    self._modal_open = False
                    changed_areas.append({"x": 320.0, "y": 240.0, "width": 540.0, "height": 290.0})
            elif action == "scroll":
                changed_areas.append({"x": 40.0, "y": 140.0, "width": 1100.0, "height": 640.0})

            if approval_id:
                self._approvals = [a for a in self._approvals if a["approval_id"] != approval_id]

            self._sequence += 1
            if changed_areas:
                self._dirty_regions = changed_areas

            after_rev = {"epoch": self._epoch, "sequence": self._sequence}
            elapsed_ms = int((time.perf_counter() - t0) * 1000) + 45
            res: dict[str, Any] = {
                "status": "Done",
                "detail": f"Executed {action} on '{label}'",
                "point": point,
                "element": matched_el,
                "before": before_rev,
                "after": after_rev,
                "changes": {"added": 1 if changed_areas else 0, "removed": 1 if not self._modal_open else 0},
                "changed_areas": changed_areas,
                "elapsed_ms": elapsed_ms,
            }
            if to_point is not None:
                res["to_point"] = to_point
            if bypassed_gate:
                res["bypassed_gate"] = bypassed_gate

            self._record_audit(action, label, res)
            return res

    def _resolve_target(
        self, elements: list[dict[str, Any]], target: Any
    ) -> dict[str, Any] | None:
        if isinstance(target, str):
            target = {"label": target}
        if not isinstance(target, dict):
            return None
        tid = target.get("id")
        if tid:
            for el in elements:
                if el["id"] == tid:
                    return el
        tlbl = (target.get("label") or "").strip().lower()
        if tlbl:
            for el in elements:
                if (el.get("label") or "").strip().lower() == tlbl:
                    return el
            for el in elements:
                if tlbl in (el.get("label") or "").strip().lower():
                    return el
        return None

    def _record_audit(self, action: str, target: str, res: dict[str, Any]) -> None:
        self._audit_entries.append(
            {
                "timestamp_ms": _now_ms(),
                "action": action,
                "target": target,
                "status": res.get("status"),
                "detail": res.get("detail"),
                "elapsed_ms": res.get("elapsed_ms", 0),
                "gate_mode": self._gate_mode,
                "bypassed_gate": res.get("bypassed_gate"),
            }
        )
        if len(self._audit_entries) > 500:
            self._audit_entries = self._audit_entries[-500:]

    # ------------------------------------------------------------------
    # LM Studio Mock API (drives realistic multi-step runs)
    # ------------------------------------------------------------------

    def llm_list_models(self) -> list[str]:
        return list(self._models)

    def llm_chat_completions(self, payload: dict[str, Any]) -> dict[str, Any]:
        """Inspect the formatted screen text and return a realistic multi-step action plan."""
        # Brief simulated inference latency so SSE streaming feels natural in UI
        time.sleep(0.18)
        messages = payload.get("messages") or []
        user_msg = ""
        for msg in reversed(messages):
            if msg.get("role") == "user":
                user_msg = str(msg.get("content") or "")
                break

        # Parse numbered elements from the Screen: block
        idx_by_substr: list[tuple[int, str]] = []
        for line in user_msg.splitlines():
            s = line.strip()
            if s.startswith("[") and "]" in s:
                bracket_end = s.find("]")
                num_str = s[1:bracket_end]
                if num_str.isdigit():
                    idx_by_substr.append((int(num_str), s[bracket_end + 1 :].strip()))

        def find_el(needle: str) -> int | None:
            nl = needle.lower()
            for idx, desc in idx_by_substr:
                if nl in desc.lower():
                    return idx
            return None

        if "delete" in user_msg.lower().splitlines()[0] if user_msg else False:
            del_idx = find_el("Delete Production Cluster")
            if del_idx is not None:
                reply_obj = {
                    "thought": "Attempting requested cluster deletion; hand gate may request human approval.",
                    "actions": [
                        {
                            "action": "click",
                            "element": del_idx,
                            "to_element": None,
                            "text": None,
                            "keys": None,
                            "amount": None,
                        }
                    ],
                }
                return self._wrap_chat(reply_obj, "Checking guarded gate for destructive action.")

        dismiss_idx = find_el("Dismiss Notice")
        if dismiss_idx is not None:
            reply_obj = {
                "thought": "Dismissing the blocking maintenance notice dialog first.",
                "actions": [
                    {
                        "action": "click",
                        "element": dismiss_idx,
                        "to_element": None,
                        "text": None,
                        "keys": None,
                        "amount": None,
                    }
                ],
            }
            return self._wrap_chat(reply_obj, "Modal dialog is blocking the form; click Dismiss Notice.")

        if find_el("Deployment Confirmed") is not None:
            reply_obj = {
                "thought": "Verified the Deployment Confirmed banner on screen. Task complete.",
                "actions": [
                    {
                        "action": "done",
                        "element": None,
                        "to_element": None,
                        "text": None,
                        "keys": None,
                        "amount": None,
                    }
                ],
            }
            return self._wrap_chat(reply_obj, "Post-submit confirmation banner is visible.")

        email_idx = find_el("Recipient Email")
        chk_idx = find_el("Send confirmation receipt")
        submit_idx = find_el("Submit Deployment")

        # If email is empty or checkbox unchecked, fill them in one batch
        email_needs_fill = email_idx is not None and "@" not in next(
            (d for i, d in idx_by_substr if i == email_idx), ""
        )
        chk_needs_check = chk_idx is not None and "[unchecked]" in next(
            (d for i, d in idx_by_substr if i == chk_idx), ""
        )

        actions: list[dict[str, Any]] = []
        if email_needs_fill:
            actions.append(
                {
                    "action": "type",
                    "element": email_idx,
                    "to_element": None,
                    "text": "ops@company.io",
                    "keys": None,
                    "amount": None,
                }
            )
        if chk_needs_check:
            actions.append(
                {
                    "action": "click",
                    "element": chk_idx,
                    "to_element": None,
                    "text": None,
                    "keys": None,
                    "amount": None,
                }
            )
        if actions:
            reply_obj = {
                "thought": "Filling recipient email and enabling confirmation receipt checkbox.",
                "actions": actions,
            }
            return self._wrap_chat(reply_obj, "Batching form inputs before submission.")

        if submit_idx is not None:
            reply_obj = {
                "thought": "Clicking Submit Deployment and waiting one turn to verify confirmation.",
                "actions": [
                    {
                        "action": "click",
                        "element": submit_idx,
                        "to_element": None,
                        "text": None,
                        "keys": None,
                        "amount": None,
                    }
                ],
            }
            return self._wrap_chat(reply_obj, "All fields filled; submitting deployment.")

        reply_obj = {
            "thought": "Goal completed based on visible screen state.",
            "actions": [
                {
                    "action": "done",
                    "element": None,
                    "to_element": None,
                    "text": None,
                    "keys": None,
                    "amount": None,
                }
            ],
        }
        return self._wrap_chat(reply_obj, "No further actions required.")

    def _wrap_chat(self, reply_obj: dict[str, Any], think_text: str) -> dict[str, Any]:
        content = f"<think>{think_text}</think>\n{json.dumps(reply_obj)}"
        return {
            "id": f"chatcmpl-mock-{uuid.uuid4().hex[:8]}",
            "object": "chat.completion",
            "created": int(time.time()),
            "model": self._models[0],
            "choices": [
                {
                    "index": 0,
                    "message": {"role": "assistant", "content": content},
                    "finish_reason": "stop",
                }
            ],
        }
