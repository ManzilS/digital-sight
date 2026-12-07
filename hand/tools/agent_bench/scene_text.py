"""Structured scene-text and structural diff serializer for agent_bench."""

from __future__ import annotations

from collections import Counter
from typing import Any

INTERACTIVE_ROLES = frozenset({
    "TextBox",
    "Checkbox",
    "Radio",
    "Toggle",
    "Dropdown",
    "Slider",
})

WINDOW_BANDS = (
    "[Top / Tab Bar]",
    "[Menu / Toolbar]",
    "[Document / Main Area]",
    "[Status / Bottom Bar]",
)

MAX_ELEMENTS = 90


def _include_element(el: dict[str, Any]) -> bool:
    label = (el.get("label") or "").strip()
    if label:
        return True
    role = el.get("role")
    if role in INTERACTIVE_ROLES:
        return True
    if role in ("Icon", "Button"):
        b = el.get("bounds") or {}
        w, h = float(b.get("width", 0.0)), float(b.get("height", 0.0))
        if 18.0 <= w <= 64.0 and 18.0 <= h <= 64.0 and 0.7 <= (w / max(1.0, h)) <= 1.4:
            return True
    return False


def _in_clip(el: dict[str, Any], clip_rect: tuple[int, int, int, int] | None) -> bool:
    if clip_rect is None:
        return True
    l, t, r, b = clip_rect
    eb = el["bounds"]
    cx = eb["x"] + eb["width"] / 2.0
    cy = eb["y"] + eb["height"] / 2.0
    return l <= cx <= r and t <= cy <= b


def _window_band(el: dict[str, Any], win_bounds: dict[str, float]) -> str:
    eb = el["bounds"]
    cy = eb["y"] + eb["height"] / 2.0
    wy = win_bounds["y"]
    wh = max(1.0, float(win_bounds["height"]))
    rel_y = cy - wy
    tab_h = min(44.0, wh * 0.10)
    toolbar_h = min(105.0, wh * 0.24)
    status_h = min(30.0, wh * 0.07)
    if rel_y <= tab_h:
        return "[Top / Tab Bar]"
    if rel_y <= toolbar_h:
        return "[Menu / Toolbar]"
    if wh - rel_y <= status_h:
        return "[Status / Bottom Bar]"
    return "[Document / Main Area]"


def _reading_key(el: dict[str, Any]) -> tuple[int, float, float]:
    b = el["bounds"]
    return (round(b["y"] / 12.0), float(b["x"]), float(b["y"]))


def _format_state_tags(el: dict[str, Any]) -> str:
    st = el.get("state")
    if not isinstance(st, dict):
        return ""
    tags: list[str] = []
    if st.get("enabled") is False:
        tags.append("[disabled]")
    checked = st.get("checked")
    if checked is True:
        tags.append("[checked]")
    elif checked is False:
        tags.append("[unchecked]")
    return (" " + " ".join(tags)) if tags else ""


def _format_element_line(idx: int, el: dict[str, Any], include_coords: bool = False) -> str:
    b = el["bounds"]
    role = el.get("role") or "Unknown"
    raw_label = (el.get("label") or "").replace("\n", " ").strip()
    if raw_label:
        if len(raw_label) > 70:
            raw_label = raw_label[:67] + "..."
        label_part = f' "{raw_label}"'
    else:
        label_part = ""
    tags = _format_state_tags(el)
    show_xy = include_coords or not raw_label
    coord_part = f" at ({int(b['x'])},{int(b['y'])})" if show_xy else ""
    return f"[{idx}] {role}{label_part}{coord_part}{tags}"


def _norm_key(el: dict[str, Any]) -> tuple[str, str, int, int, int, int]:
    role = str(el.get("role") or "Unknown")
    label = " ".join((el.get("label") or "").strip().lower().split())
    b = el["bounds"]
    q = lambda v: int(float(v) // 8.0) * 8
    return (role, label, q(b["x"]), q(b["y"]), q(b["width"]), q(b["height"]))


def _format_diff_item(key: tuple[str, str, int, int, int, int]) -> str:
    role, label, qx, qy, _, _ = key
    if label:
        return f'{role} "{label}"'
    return f"{role}@({qx},{qy})"


def _format_diff(
    prev_obs: dict[str, Any],
    obs: dict[str, Any],
    clip_rect: tuple[int, int, int, int] | None,
) -> str:
    prev_counts: Counter[tuple[str, str, int, int, int, int]] = Counter(
        _norm_key(e)
        for e in prev_obs.get("elements", [])
        if _include_element(e) and _in_clip(e, clip_rect)
    )
    curr_counts: Counter[tuple[str, str, int, int, int, int]] = Counter(
        _norm_key(e)
        for e in obs.get("elements", [])
        if not e.get("_synthetic") and _include_element(e) and _in_clip(e, clip_rect)
    )

    appeared: list[str] = []
    for k, c in sorted(curr_counts.items()):
        p = prev_counts.get(k, 0)
        for _ in range(max(0, c - p)):
            appeared.append(_format_diff_item(k))

    disappeared: list[str] = []
    for k, p in sorted(prev_counts.items()):
        c = curr_counts.get(k, 0)
        for _ in range(max(0, p - c)):
            disappeared.append(_format_diff_item(k))

    lines = ["Changes since previous step:"]
    if not appeared and not disappeared:
        lines.append("  (no element changes)")
    else:
        if appeared:
            lines.append(f"  + appeared: {', '.join(appeared[:15])}")
        if disappeared:
            lines.append(f"  - disappeared: {', '.join(disappeared[:15])}")
    return "\n".join(lines)


def _body_bounds_for_window(win_bounds: dict[str, float]) -> dict[str, float]:
    wh = max(40.0, float(win_bounds["height"]))
    ww = max(40.0, float(win_bounds["width"]))
    top_offset = min(105.0, wh * 0.24)
    bottom_margin = min(30.0, wh * 0.07)
    x_pad = min(12.0, ww * 0.05)
    body_h = max(40.0, wh - top_offset - bottom_margin)
    body_w = max(40.0, ww - 2.0 * x_pad)
    return {
        "x": round(float(win_bounds["x"]) + x_pad, 1),
        "y": round(float(win_bounds["y"]) + top_offset, 1),
        "width": round(body_w, 1),
        "height": round(body_h, 1),
    }


def _has_body_textbox(els: list[dict[str, Any]], body_bounds: dict[str, float]) -> bool:
    by = body_bounds["y"]
    bb = by + body_bounds["height"]
    min_w = body_bounds["width"] * 0.35
    for e in els:
        if e.get("role") != "TextBox":
            continue
        eb = e["bounds"]
        cy = eb["y"] + eb["height"] / 2.0
        if by <= cy <= bb and (eb["height"] >= 36.0 or eb["width"] >= min_w):
            return True
    return False


def _emit_grouped_elements(
    els: list[dict[str, Any]],
    group_map: dict[str, dict[str, Any]],
    indent: str,
    ordered_out: list[dict[str, Any]],
    lines_out: list[str],
    include_coords: bool = False,
) -> None:
    if not els or len(ordered_out) >= MAX_ELEMENTS:
        return
    grouped: dict[str, list[dict[str, Any]]] = {}
    ungrouped: list[dict[str, Any]] = []
    for el in els:
        gid = el.get("group")
        if gid and gid in group_map:
            grouped.setdefault(gid, []).append(el)
        else:
            ungrouped.append(el)

    # Interleave groups and ungrouped elements strictly in top-to-bottom reading order
    # so form field labels stay right above their inputs and section headers stay above their rows.
    items: list[tuple[tuple[int, float], str, Any]] = []
    for gid, members in grouped.items():
        gb = group_map[gid]["bounds"]
        items.append(((round(float(gb["y"]) / 12.0), float(gb["x"])), "group", (gid, members)))
    for el in ungrouped:
        items.append((_reading_key(el), "el", el))
    items.sort(key=lambda it: it[0])

    for _, kind, payload in items:
        if len(ordered_out) >= MAX_ELEMENTS:
            break
        if kind == "group":
            gid, members = payload
            g = group_map[gid]
            g_kind = g.get("kind") or "Group"
            g_label = (g.get("label") or "").strip()
            g_hdr = f'[{g_kind} "{g_label}"]' if g_label else f"[{g_kind}]"
            lines_out.append(f"{indent}{g_hdr}")
            for el in sorted(members, key=_reading_key):
                if len(ordered_out) >= MAX_ELEMENTS:
                    break
                ordered_out.append(el)
                lines_out.append(f"{indent}  {_format_element_line(len(ordered_out), el, include_coords)}")
        else:
            el = payload
            ordered_out.append(el)
            lines_out.append(f"{indent}{_format_element_line(len(ordered_out), el, include_coords)}")


def select_and_format_scene(
    obs: dict[str, Any],
    prev_obs: dict[str, Any] | None = None,
    clip_rect: tuple[int, int, int, int] | None = None,
    include_coords: bool = False,
    mask_behind_modal: bool = True,
) -> tuple[list[dict[str, Any]], str]:
    """Select relevant UI elements and format a hierarchical scene description."""
    kept_raw = [
        e for e in obs.get("elements", [])
        if _include_element(e) and _in_clip(e, clip_rect)
    ]
    # Drop unlabeled TextBox duplicates whose center falls inside a labeled interactive element.
    labeled_interactive = [
        e for e in kept_raw
        if (e.get("label") or "").strip() and e.get("role") in ("TextBox", "Button", "Dropdown", "Checkbox")
    ]
    kept = []
    for e in kept_raw:
        if not (e.get("label") or "").strip() and e.get("role") == "TextBox":
            eb = e["bounds"]
            cx, cy = eb["x"] + eb["width"] / 2.0, eb["y"] + eb["height"] / 2.0
            if any(
                ob["bounds"]["x"] <= cx <= ob["bounds"]["x"] + ob["bounds"]["width"]
                and ob["bounds"]["y"] <= cy <= ob["bounds"]["y"] + ob["bounds"]["height"]
                for ob in labeled_interactive
            ):
                continue
        kept.append(e)

    regions = list(obs.get("regions", []))
    region_map: dict[str, dict[str, Any]] = {r["id"]: r for r in regions if "id" in r}
    group_map: dict[str, dict[str, Any]] = {g["id"]: g for g in obs.get("groups", []) if "id" in g}

    fg_window = next((r for r in regions if r.get("kind") == "Window"), None)
    if clip_rect is not None:
        l, t, r, b = clip_rect
        win_bounds: dict[str, float] | None = {
            "x": float(l),
            "y": float(t),
            "width": float(r - l),
            "height": float(b - t),
        }
    elif fg_window is not None:
        win_bounds = fg_window["bounds"]
    elif obs.get("frame_width") and obs.get("frame_height"):
        win_bounds = {
            "x": 0.0,
            "y": 0.0,
            "width": float(obs["frame_width"]),
            "height": float(obs["frame_height"]),
        }
    else:
        win_bounds = None

    if win_bounds is not None:
        body_bounds = _body_bounds_for_window(win_bounds)
        if not _has_body_textbox(kept, body_bounds):
            synth: dict[str, Any] = {
                "id": None,
                "role": "TextBox",
                "label": "(document body)",
                "bounds": body_bounds,
                "_synthetic": True,
            }
            if fg_window is not None:
                synth["region"] = fg_window["id"]
            kept.append(synth)

    ordered: list[dict[str, Any]] = []
    lines: list[str] = []

    if prev_obs is not None:
        lines.append(_format_diff(prev_obs, obs, clip_rect))

    # Order regions: Dialog -> Window -> SystemBar
    kind_rank = {"Dialog": 0, "Window": 1, "SystemBar": 2}
    ordered_regions = sorted(
        regions,
        key=lambda r: (
            kind_rank.get(r.get("kind", ""), 3),
            float(r["bounds"]["y"]),
            float(r["bounds"]["x"]),
        ),
    )

    seen_ids: set[int] = set()
    active_modal = False

    for reg in ordered_regions:
        if len(ordered) >= MAX_ELEMENTS:
            break
        rid = reg["id"]
        members = [e for e in kept if e.get("region") == rid]
        if not members:
            continue
        rkind = reg.get("kind", "Region")
        rlabel = (reg.get("label") or "").strip()
        if active_modal and mask_behind_modal and rkind != "Dialog":
            continue
        for m in members:
            seen_ids.add(id(m))

        if rkind == "Dialog":
            hdr = f'[Dialog / Popup "{rlabel}"]' if rlabel else "[Dialog / Popup]"
            lines.append(hdr)
            _emit_grouped_elements(members, group_map, "  ", ordered, lines, include_coords)
            if rlabel.lower() != "menu" and len(members) >= 2:
                active_modal = True
        elif rkind == "Window":
            hdr = f'[Window "{rlabel}"]' if rlabel else "[Window]"
            lines.append(hdr)
            wb = reg["bounds"]
            by_band: dict[str, list[dict[str, Any]]] = {band: [] for band in WINDOW_BANDS}
            for m in members:
                by_band[_window_band(m, wb)].append(m)
            for band in WINDOW_BANDS:
                if by_band[band] and len(ordered) < MAX_ELEMENTS:
                    lines.append(f"  {band}")
                    _emit_grouped_elements(by_band[band], group_map, "    ", ordered, lines, include_coords)
        else:
            hdr = f'[{rkind} "{rlabel}"]' if rlabel else f"[{rkind}]"
            lines.append(hdr)
            _emit_grouped_elements(members, group_map, "  ", ordered, lines, include_coords)

    remaining = [e for e in kept if id(e) not in seen_ids]
    if active_modal and mask_behind_modal and remaining:
        lines.append("[Background elements blocked behind active modal — interact with or dismiss the modal first]")
    elif remaining and len(ordered) < MAX_ELEMENTS:
        if win_bounds is not None:
            by_band = {band: [] for band in WINDOW_BANDS}
            for m in remaining:
                by_band[_window_band(m, win_bounds)].append(m)
            for band in WINDOW_BANDS:
                if by_band[band] and len(ordered) < MAX_ELEMENTS:
                    lines.append(band)
                    _emit_grouped_elements(by_band[band], group_map, "  ", ordered, lines, include_coords)
        else:
            lines.append("[Outside / Desktop]")
            _emit_grouped_elements(remaining, group_map, "  ", ordered, lines, include_coords)

    if not ordered:
        lines.append("(nothing readable)")

    return ordered, "\n".join(lines)
