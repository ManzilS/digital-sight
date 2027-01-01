"""Structured scene-text and structural diff serializer for agent_bench."""

from __future__ import annotations

import os
import re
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

# About 10 tokens a line, so 140 lines stay well inside an 8k context. At 90, a browser's own
# tab strip and toolbar (~17 elements) plus a long table pushed the table's last rows out.
# At 140 a table of 21 rows lost its last four without a word, the right one among them (scrapethissite.com).
MAX_ELEMENTS = 220
MAX_LABEL_CHARS = 240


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
    if checked is True and el.get("role") not in ("Checkbox", "Radio", "Toggle"):
        # The eye marks the one chip filled differently from its look-alikes (a chosen date,
        # an active tab) as checked; for those "selected" is the plain word.
        tags.append("[selected]")
    elif checked is True:
        tags.append("[checked]")
    elif checked is False:
        tags.append("[unchecked]")
    return (" " + " ".join(tags)) if tags else ""


_NOT_A_NAME = re.compile(
    r"(?i)^\W*(add|minimi[sz]e|maximi[sz]e|menu|plus|minus|close|more|new|sale|sold ?out|in stock|out of stock|free shipping|quick ?view|"
    r"(as low as|from|or|now|was|regular|unit|sale)\b.{0,14}\d.*|(\d[\d.,]*\s*)?(reviews?|ratings?|stars?)\b.*|.{0,12}\b(off|usd|eur|gbp)\W*)\W*$")

# Buttons that do something with one thing of several. A link of the same name twice (an author, a brand) needs no owner.
_DOES = re.compile(r"(?i)\b(add|buy|view|details?|learn|read|shop|select|choose|quick|order|notify|pre-?order|remove|delete|edit|open|install|"
                   r"download|get|book|reserve|try|see|preview|compare|save|reply|archive|options?|cart|basket|bag|apply|rent|watch|start)\b")


def _squeezed(text: str | None) -> str:
    return re.sub(r"[^a-z0-9]", "", (text or "").lower())


def _is_name(text: str) -> bool:
    """Words that can be the name of a thing: no price, no sign, no "from $4"."""
    letters, digits = len(re.findall(r"[^\W\d_]", text)), len(re.findall(r"\d", text))
    return letters >= 3 and letters >= digits and not _NOT_A_NAME.match(text)


def card_names(els: list[dict[str, Any]]) -> dict[int, str]:
    """Number -> what a button belongs to, where buttons of one name stand there several times: the product over each "Add to cart".
    In the list the names of a row of products come first and then a row of equal buttons, so nothing tied them together (E115)."""
    def mid(b: dict[str, float]) -> float:
        return b["x"] + b["width"] / 2

    named = [(i, e, _squeezed(e.get("label"))) for i, e in enumerate(els, 1) if e.get("label") and not e.get("_synthetic")]
    times: dict[str, int] = {}
    for _, _, k in named:
        times[k] = times.get(k, 0) + 1
    texts = [(e["bounds"], " ".join(e["label"].split()), k) for _, e, k in named if e.get("role") != "Icon" and _is_name(e["label"])]
    out: dict[int, str] = {}
    for key in {k for _, e, k in named if e.get("role") == "Button" and len(k) >= 3 and 2 <= times[k] <= 24 and _DOES.search(e["label"])}:
        group = [(i, e["bounds"]) for i, e, k in named if k == key and e.get("role") == "Button"]
        steps = [abs(mid(a) - mid(b)) for _, a in group for _, b in group if abs(a["y"] - b["y"]) <= 14 and abs(mid(a) - mid(b)) > 40]
        reach = min(steps) / 2 if steps else 0.0  # half a column; 0: the buttons stand under each other, one per row
        ways: list[dict[int, tuple[float, str, float, float]]] = []
        for up in (True, False):  # the name stands over its button, or (some shops) under it
            found: dict[int, tuple[float, str, float, float]] = {}
            for i, b in group:
                column = [g for _, g in group if g is not b and (not reach or abs(mid(g) - mid(b)) < reach)]
                low, high = b["y"], b["y"] + b["height"]
                near = []
                for t, text, k in texts:
                    top, end = t["y"], t["y"] + t["height"]
                    if times[k] > 1 or k == key or reach and abs(mid(t) - mid(b)) >= reach:
                        continue
                    gap = low - end if up else top - high
                    if not (-6 if reach else -b["height"] - 4) <= gap <= 420:
                        continue
                    if any(g["y"] + g["height"] <= low and g["y"] >= top - 4 if up else g["y"] >= high and g["y"] + g["height"] <= end + 4 for g in column):
                        continue  # another button of this name stands between them: it belongs to that one
                    near.append((gap, text, t["x"] - b["x"], mid(t) - mid(b)))
                near.sort(key=lambda x: x[0])
                if near:
                    pair = near[:2] if len(near) > 1 and near[1][0] - near[0][0] <= 45 else near[:1]
                    found[i] = (near[0][0], " / ".join(x[1].strip(" .") for x in (reversed(pair) if up else pair))[:80], *near[0][2:])
            ways.append(found)
        over, under = ways
        gaps = [sorted(x[0] for x in w.values())[len(w) // 2] if len(w) * 2 >= len(group) else 1e9 for w in ways]
        usual = 1 if reach and gaps[1] < gaps[0] * 0.6 else 0
        # a card cut off by the top of the page has the page's own headline over its button, at another distance than the others
        best = {i: x for i, x in (over, under)[usual].items() if not reach or abs(x[0] - gaps[usual]) <= max(30.0, gaps[usual] * 0.35)}
        if reach and len(best) > 2:
            # names stand at one edge of their buttons, or over the middle of them; what stands elsewhere is no name of a card
            def spread(n: int) -> tuple[float, float]:
                at = sorted(x[n] for x in best.values())
                middle = at[len(at) // 2]
                return sorted(abs(v - middle) for v in at)[len(at) // 2], middle

            n = min((2, 3), key=lambda n: spread(n)[0])
            middle = spread(n)[1]
            best = {i: x for i, x in best.items() if abs(x[n] - middle) <= 14}
        if len({x[1] for x in best.values()}) > 1:  # only where it tells them apart
            out |= {i: x[1] for i, x in best.items()}
    return out


_VALUE = re.compile(r"^\W{0,2}\d[\d.,]*\s*(%|years?|months?|days?)?\W{0,2}$", re.I)


def box_captions(els: list[dict[str, Any]]) -> dict[int, str]:
    """Number -> the caption of a box that holds a number. A filled box is listed by what stands in it, and its caption came lines
    before or after it: of several amounts on a page of a calculator none said which was the price of the house (E126)."""
    words = [(i, e["bounds"], " ".join(e["label"].split()).strip(" -.:")) for i, e in enumerate(els, 1)
             if not e.get("_synthetic") and e.get("role") in ("TextLabel", "Button", "TextBox") and _is_name(e.get("label") or "")]
    out: dict[int, str] = {}
    for i, e in enumerate(els, 1):
        if e.get("_synthetic") or e.get("role") not in ("Button", "TextBox", "Dropdown") or not _VALUE.match((e.get("label") or "").strip()):
            continue
        b = e["bounds"]
        mid = b["y"] + b["height"] / 2
        near = []
        for n, c, text in words:
            gap = b["x"] - (c["x"] + c["width"])
            if n == i or len(text) > 40 or _squeezed(e["label"]) in _squeezed(text):
                continue
            if abs(c["y"] + c["height"] / 2 - mid) <= 12 and -8 <= gap <= 220:
                between = any(o is not e and abs(o["bounds"]["y"] + o["bounds"]["height"] / 2 - mid) <= 12
                              and c["x"] + c["width"] - 4 < o["bounds"]["x"] + o["bounds"]["width"] / 2 < b["x"] for o in els if not o.get("_synthetic"))
                if not between:
                    near.append((max(gap, 0.0), text))
            elif e["role"] != "Button" and -4 <= b["y"] - (c["y"] + c["height"]) <= 30 and abs(c["x"] - b["x"]) <= 36:
                near.append((b["y"] - (c["y"] + c["height"]) + 5, text))
        if near:
            out[i] = min(near)[1]
    return out


def _format_element_line(idx: int, el: dict[str, Any], include_coords: bool = False) -> str:
    b = el["bounds"]
    role = el.get("role") or "Unknown"
    raw_label = (el.get("label") or "").replace("\n", " ").strip()
    if raw_label:
        # Long enough for a sentence of body text: a 70-character cap cut
        # "June 8 at 4:00 PM" to "June 8 a..." and hid the answer from the model.
        if len(raw_label) > MAX_LABEL_CHARS:
            raw_label = raw_label[: MAX_LABEL_CHARS - 3] + "..."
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


Item = tuple[tuple[float, float, float, float], str, Any]  # left, top, right, bottom; kind; what it is

GUTTER = 12.0  # an empty strip this wide parts two areas


def _lines_of(items: list[Item]) -> list[float]:
    """The heights at which something stands, one for each line."""
    out: list[float] = []
    boxes = [e["bounds"] for _, kind, it in items for e in (it[1] if kind == "group" else [it])]
    for y in sorted(b["y"] + b["height"] / 2 for b in boxes):
        if not out or y - out[-1] > 6:
            out.append(y)
    return out


def _line_up(left: list[Item], right: list[Item]) -> float:
    """How far the lines of two neighbours stand at the same heights, as in a table, a form or a row of cards: 1 always, 0 no more often
    than by chance. Beside a long menu every line has a neighbour at its height, which says nothing."""
    a, b = _lines_of(left), _lines_of(right)
    out = 0.0
    for one, other in ((a, b), (b, a)):
        met = sum(any(abs(y - z) <= 5 for z in other) for y in one) / len(one)
        chance = min(0.9, 11.0 * len(other) / max(1.0, max(a + b) - min(a + b)))
        out = max(out, (met - chance) / (1 - chance))
    return out


def split_areas(items: list[Item], depth: int = 0) -> list[tuple[tuple[float, float] | None, list[Item]]]:
    """Parts of a page that are read one after the other: (from, to) across for a side area, None for what runs over the whole width.
    Read by height alone, a menu at the side and the list beside it come mixed line by line (E138). Two areas are parted by an empty
    strip from top to bottom with four lines or more on either side that do not line up."""
    best: tuple[float, float, float, float] | None = None
    for strip in sorted({i[0][2] for i in items}) if depth < 4 and len(items) >= 8 else ():
        across = sorted((i[0][1], i[0][3]) for i in items if i[0][0] < strip + GUTTER and i[0][2] > strip)
        top = min(i[0][1] for i in items)
        runs, at = [], top - 1
        for y0, y1 in [*across, (max(i[0][3] for i in items) + 1, 0.0)]:
            runs.append((at, y0))
            at = max(at, y1)
        for y0, y1 in runs:
            if y1 - y0 < 160 or best and y1 - y0 <= best[0]:
                continue
            inside = [i for i in items if i[0][1] >= y0 - 2 and i[0][3] <= y1 + 2]
            left, right = [i for i in inside if i[0][2] <= strip], [i for i in inside if i[0][0] >= strip]
            if min(len(_lines_of(left)), len(_lines_of(right))) < 4:
                continue
            together = _line_up(left, right)
            worth = (y1 - y0) * (1 - max(0.0, together))
            if together < 0.45 and (best is None or worth > best[0] + 8):
                best = (worth, strip, y0, y1)
    if best is None:
        return [(None, items)]
    _, strip, y0, y1 = best
    inside = [i for i in items if i[0][1] >= y0 - 2 and i[0][3] <= y1 + 2]
    rest = [i for i in items if i not in inside]
    above, below = [i for i in rest if i[0][1] < y0], [i for i in rest if i[0][1] >= y0]
    out = split_areas(above, depth + 1) if above else []
    for side in ([i for i in inside if i[0][2] <= strip], [i for i in inside if i[0][2] > strip]):
        for span, part in split_areas(side, depth + 1):
            out.append((span or (min(i[0][0] for i in side), max(i[0][2] for i in side)), part))
    return out + (split_areas(below, depth + 1) if below else [])


def _into_cards(items: list[Item]) -> tuple[list[Item], dict[int, list[Item]]]:
    """Cards, and by id() of a card's element what lies inside it, so that a card and its parts stay together."""
    cards = [i for i in items if i[1] == "el" and not i[2].get("_synthetic") and i[0][2] - i[0][0] >= 120 and 60 <= i[0][3] - i[0][1] <= 420]
    size = {id(c): (c[0][2] - c[0][0]) * (c[0][3] - c[0][1]) for c in cards}
    held: dict[int, list[Item]] = {}
    top: list[Item] = []
    for i in items:
        x0, y0, x1, y1 = i[0]
        mine = [c for c in cards if c is not i and c[0][0] - 4 <= x0 and x1 <= c[0][2] + 4 and c[0][1] - 4 <= y0 and y1 <= c[0][3] + 4
                and (x1 - x0) * (y1 - y0) < size[id(c)] * 0.7]
        if mine:
            held.setdefault(id(min(mine, key=lambda c: size[id(c)])[2]), []).append(i)
        else:
            top.append(i)
    return top, held


def _emit_grouped_elements(
    els: list[dict[str, Any]],
    group_map: dict[str, dict[str, Any]],
    indent: str,
    ordered_out: list[dict[str, Any]],
    lines_out: list[str],
    include_coords: bool = False,
    by_areas: bool = False,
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
    def box(b: dict[str, Any]) -> tuple[float, float, float, float]:
        return float(b["x"]), float(b["y"]), float(b["x"]) + float(b["width"]), float(b["y"]) + float(b["height"])

    items: list[Item] = [(box(group_map[gid]["bounds"]), "group", (gid, members)) for gid, members in grouped.items()]
    items += [(box(el["bounds"]), "el", el) for el in ungrouped]
    items.sort(key=lambda i: (round(i[0][1] / 12.0), i[0][0], i[0][1]))

    def emit(items: list[Item], held: dict[int, list[Item]], indent: str) -> None:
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
                # Table cells read left to right even when a two-line cell starts higher.
                order = (lambda e: float(e["bounds"]["x"])) if g_kind == "TableRow" else _reading_key
                for el in sorted(members, key=order):
                    if len(ordered_out) >= MAX_ELEMENTS:
                        break
                    ordered_out.append(el)
                    lines_out.append(f"{indent}  {_format_element_line(len(ordered_out), el, include_coords)}")
            else:
                ordered_out.append(payload)
                lines_out.append(f"{indent}{_format_element_line(len(ordered_out), payload, include_coords)}")
                emit(held.get(id(payload), []), held, indent + "  ")

    if not by_areas:
        emit(items, {}, indent)
        return
    whole = [i for i in items if i[1] == "el" and i[2].get("_synthetic")]
    top, held = _into_cards([i for i in items if i not in whole])
    emit(whole, {}, indent)
    parts = split_areas(top)
    left, right = min((i[0][0] for i in items), default=0.0), max((i[0][2] for i in items), default=0.0)
    for span, part in parts:
        if span is None:
            emit(part, held, indent)
            continue
        middle = ((span[0] + span[1]) / 2 - left) / max(1.0, right - left)
        name = "left" if middle < 0.36 else "right" if middle > 0.64 else "middle"
        lines_out.append(f"{indent}[Area {name}]")
        emit(part, held, indent + "  ")


_URL_RE = re.compile(
    r"(?:https?://)?(?:localhost(?::\d+)?|127\.0\.0\.1(?::\d+)?|100\.\d+\.\d+\.\d+(?::\d+)?|"
    r"[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*\.(?:com|org|net|io|dev|ai|gov|edu|co|app|gg|tv|me))(?:/[^\s\"'<>]*)?",
    re.IGNORECASE,
)

# Desktop shortcuts/apps whose names look like domains (avoid false Site= matches).
_NON_SITE_NAMES = frozenset({"battle.net", "paint.net", "dotnet", "asp.net"})

_KNOWN_APPS: tuple[tuple[str, str], ...] = (
    ("agentdigitalsight", "Cue"),
    ("cue", "Cue"),
    ("microsoft edge", "Microsoft Edge"),
    ("google chrome", "Google Chrome"),
    ("firefox", "Firefox"),
    ("brave", "Brave"),
    ("visual studio code", "Visual Studio Code"),
    ("windows terminal", "Windows Terminal"),
    ("powershell", "PowerShell"),
    ("cmd.exe", "Command Prompt"),
    ("command prompt", "Command Prompt"),
    ("file explorer", "File Explorer"),
    ("notepad++", "Notepad++"),
    ("notepad", "Notepad"),
    ("calculator", "Calculator"),
    ("task manager", "Task Manager"),
    ("settings", "Settings"),
    ("paint", "Paint"),
    ("snipping tool", "Snipping Tool"),
    ("discord", "Discord"),
    ("slack", "Slack"),
    ("spotify", "Spotify"),
    ("steam", "Steam"),
    ("obsidian", "Obsidian"),
    ("notion", "Notion"),
    ("safari", "Safari"),
    ("finder", "Finder"),
)

_NON_TITLE_HINTS = ("launch ", "type ", "click ", "steps", "run goal", "live step", "http/1.")


def infer_visual_context(obs: dict[str, Any]) -> dict[str, str | None]:
    """Purely visual inference of OS, active app, active dialog/overlay, and browser site."""
    elements = obs.get("elements") or []
    regions = obs.get("regions") or []

    fw = float(obs.get("frame_width") or 0.0)
    fh = float(obs.get("frame_height") or 0.0)
    if fw <= 0.0 or fh <= 0.0:
        for e in elements:
            b = e.get("bounds") or {}
            fw = max(fw, float(b.get("x", 0.0)) + float(b.get("width", 0.0)))
            fh = max(fh, float(b.get("y", 0.0)) + float(b.get("height", 0.0)))
        for r in regions:
            b = r.get("bounds") or {}
            fw = max(fw, float(b.get("x", 0.0)) + float(b.get("width", 0.0)))
            fh = max(fh, float(b.get("y", 0.0)) + float(b.get("height", 0.0)))

    win_score = 0
    mac_score = 0
    linux_score = 0
    os_name: str | None = None

    all_labels_low: list[str] = []
    top_menu_labels: set[str] = set()
    title_candidates: list[str] = []
    has_recycle_bin = False

    if fw > 0.0 and fh > fw * 1.15:
        os_name = "Mobile"
    else:
        for reg in regions:
            if reg.get("kind") == "SystemBar":
                by = float((reg.get("bounds") or {}).get("y", 0.0))
                if fh > 0.0 and by >= fh * 0.85:
                    win_score += 2
                elif fh > 0.0 and by <= fh * 0.06:
                    mac_score += 1
                    linux_score += 1

    for e in elements:
        lbl = (e.get("label") or "").strip()
        if not lbl:
            continue
        low = lbl.lower()
        all_labels_low.append(low)
        b = e.get("bounds") or {}
        x, y = float(b.get("x", 0.0)), float(b.get("y", 0.0))

        if "recycle bin" in low:
            has_recycle_bin = True

        if fh > 0.0:
            if y <= fh * 0.055 and len(lbl) <= 48 and not any(h in low for h in _NON_TITLE_HINTS):
                title_candidates.append(low)
            if y <= fh * 0.10 and len(lbl) <= 20:
                top_menu_labels.add(low)

        if os_name != "Mobile":
            if low in ("minimize", "maximize", "close") and fw > 0.0 and fh > 0.0 and y <= fh * 0.12:
                if x >= fw * 0.82:
                    win_score += 1
                elif x <= fw * 0.12:
                    mac_score += 2
            if fh > 0.0 and y >= fh * 0.90 and low in ("search", "qsearch"):
                win_score += 2
            if any(
                k in low
                for k in ("powershell", "microsoft edge", "file explorer", "taskbar", "recycle bin", "c:\\windows")
            ):
                win_score += 2
            if "finder" in low or low == "safari":
                mac_score += 2
            if low in ("activities", "applications") and fh > 0.0 and y <= fh * 0.06:
                linux_score += 2

    if os_name != "Mobile":
        best = max(win_score, mac_score, linux_score)
        if best >= 2:
            if win_score >= mac_score and win_score >= linux_score:
                os_name = "Windows"
            elif mac_score >= linux_score:
                os_name = "macOS"
            else:
                os_name = "Linux"

    # 1. Detect active OS dialogs / overlays (Run dialog, Error popup, Start Menu).
    dialog_name: str | None = None
    has_ok = any(l == "ok" for l in all_labels_low)
    has_cancel = any(l == "cancel" for l in all_labels_low)
    has_browse = any(l.startswith("browse") for l in all_labels_low)
    if (has_ok and has_cancel and has_browse) or any(
        "type the name of a program" in l for l in all_labels_low
    ):
        dialog_name = "Windows Run"
    else:
        err_lbl = next(
            (
                l
                for l in all_labels_low
                if any(
                    k in l
                    for k in ("system error", "application error", "windows cannot find", "cannot find")
                )
            ),
            None,
        )
        if err_lbl and (has_ok or any(l == "close" for l in all_labels_low)):
            dialog_name = f"Error Popup ({err_lbl[:36]})"
        elif any("type here to search" in l for l in all_labels_low) or (
            any(l == "pinned" for l in all_labels_low)
            and any(l in ("recommended", "all apps", "all") for l in all_labels_low)
        ):
            dialog_name = "Start Menu"

    # 2. Detect active App from Window regions first, then top titlebar, then Windows 11 Notepad / Desktop cues.
    app_name: str | None = None
    window_regions = [r for r in regions if r.get("kind") == "Window" and (r.get("label") or "").strip()]
    if window_regions:
        # Prefer the largest labeled Window region.
        def _area(reg: dict[str, Any]) -> float:
            rb = reg.get("bounds") or {}
            return float(rb.get("width", 0.0)) * float(rb.get("height", 0.0))

        best_win = max(window_regions, key=_area)
        raw_win = (best_win.get("label") or "").strip()
        raw_low = raw_win.lower()
        for pat, canonical in _KNOWN_APPS:
            if pat in raw_low:
                app_name = canonical
                break
        if not app_name:
            app_name = raw_win[:48]

    if not app_name and title_candidates:
        for pat, canonical in _KNOWN_APPS:
            if any(pat in cand for cand in title_candidates):
                app_name = canonical
                break

    # Windows 11 Notepad uses an "Untitled" (or "*.txt") tab + File/Edit/View menu bar without saying "Notepad".
    if not app_name and {"file", "edit", "view"}.issubset(top_menu_labels):
        if any("untitled" in c or c.endswith(".txt") for c in title_candidates):
            app_name = "Notepad"

    if not app_name and has_recycle_bin and not window_regions:
        app_name = "Desktop"

    # 3. Detect browser Site strictly from URL-like bar/text elements (never desktop Icon shortcuts like Battle.net).
    site: str | None = None
    if fh > 0.0:
        for e in elements:
            role = str(e.get("role") or "")
            if role == "Icon":
                continue
            b = e.get("bounds") or {}
            if float(b.get("y", 0.0)) > fh * 0.16:
                continue
            lbl = (e.get("label") or "").strip()
            if not lbl:
                continue
            m = _URL_RE.search(lbl)
            if m:
                cand_site = m.group(0)[:64]
                if cand_site.lower() in _NON_SITE_NAMES:
                    continue
                site = cand_site
                break

    return {"os": os_name, "app": app_name, "dialog": dialog_name, "site": site}


def _format_visual_context(obs: dict[str, Any]) -> str | None:
    ctx = infer_visual_context(obs)
    parts: list[str] = []
    if ctx["os"]:
        parts.append(f"OS={ctx['os']}")
    if ctx["app"]:
        parts.append(f"App={ctx['app']}")
    if ctx.get("dialog"):
        parts.append(f"Dialog={ctx['dialog']}")
    if ctx["site"]:
        parts.append(f"Site={ctx['site']}")
    if not parts:
        return None
    return "Context (visual): " + " | ".join(parts)


def select_and_format_scene(
    obs: dict[str, Any],
    prev_obs: dict[str, Any] | None = None,
    clip_rect: tuple[int, int, int, int] | None = None,
    include_coords: bool = False,
    mask_behind_modal: bool = True,
    by_areas: bool | None = None,
) -> tuple[list[dict[str, Any]], str]:
    """Select relevant UI elements and format a hierarchical scene description."""
    if by_areas is None:
        by_areas = os.environ.get("SIGHT_AREAS", "").strip().lower() in ("on", "1", "true")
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
    group_map: dict[str, dict[str, Any]] = {g["id"]: g for g in obs.get("groups", []) if "id" in g}

    # A group (a table line, a toolbar) is one unit: its members go in the region and band of
    # its first member, so a region or band edge can't cut a table line in two and print the
    # date and merchant in one place and the amount in another.
    # The eye lists members in reading order (a table line left to right), so its first member
    # is the anchor; failing that, the first in our reading order.
    by_id = {e.get("id"): e for e in kept if e.get("id") is not None}
    anchor_of: dict[str, dict[str, Any]] = {}
    for gid, g in group_map.items():
        first = next((by_id[m] for m in g.get("members") or [] if m in by_id), None)
        if first is not None:
            anchor_of[gid] = first
    for e in sorted(kept, key=_reading_key):
        gid = e.get("group")
        if gid and gid in group_map and gid not in anchor_of:
            anchor_of[gid] = e
    kept = [
        {**e, "region": anchor_of[e["group"]].get("region")} if e.get("group") in anchor_of else e
        for e in kept
    ]

    def band_of(el: dict[str, Any], bounds: dict[str, float]) -> str:
        return _window_band(anchor_of.get(el.get("group") or "", el), bounds)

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
        # Meant for editors like Notepad. On a web page it is a box that is not there: what was typed into it was lost on four sites of five (E139).
        if not _has_body_textbox(kept, body_bounds) and not infer_visual_context(obs)["site"]:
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

    ctx_line = _format_visual_context(obs)
    if ctx_line:
        lines.append(ctx_line)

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
            # Only a dimmed page hides what is behind. Pieces of maps and banners of shops were taken for dialogs, and the page was gone (E139).
            if reg.get("dims_page") and len(members) >= 2:
                active_modal = True
        elif rkind == "Window":
            hdr = f'[Window "{rlabel}"]' if rlabel else "[Window]"
            lines.append(hdr)
            wb = reg["bounds"]
            by_band: dict[str, list[dict[str, Any]]] = {band: [] for band in WINDOW_BANDS}
            for m in members:
                by_band[band_of(m, wb)].append(m)
            for band in WINDOW_BANDS:
                if by_band[band] and len(ordered) < MAX_ELEMENTS:
                    lines.append(f"  {band}")
                    _emit_grouped_elements(by_band[band], group_map, "    ", ordered, lines, include_coords, by_areas and band == WINDOW_BANDS[2])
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
                by_band[band_of(m, win_bounds)].append(m)
            for band in WINDOW_BANDS:
                if by_band[band] and len(ordered) < MAX_ELEMENTS:
                    lines.append(band)
                    _emit_grouped_elements(by_band[band], group_map, "  ", ordered, lines, include_coords, by_areas and band == WINDOW_BANDS[2])
        else:
            lines.append("[Outside / Desktop]")
            _emit_grouped_elements(remaining, group_map, "  ", ordered, lines, include_coords)

    if not ordered:
        lines.append("(nothing readable)")
    left_out = len(kept) - len(ordered)
    if len(ordered) >= MAX_ELEMENTS and left_out > 0 and not (active_modal and mask_behind_modal):
        lines.append(f"[{left_out} more things on this screen are not listed: scroll down a little to read them]")

    text = "\n".join(lines)
    for i, whose in (box_captions(ordered) | card_names(ordered)).items():
        text = re.sub(rf"(?m)^( *\[{i}\] .*)$", lambda m, whose=whose: f"{m[1]}, for {whose!r}", text, count=1)
    return ordered, text
