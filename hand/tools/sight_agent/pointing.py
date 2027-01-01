"""Acting at a place in the picture instead of on a number of the list (E133).

A place is turned back into an element of the list wherever one stands there: the hand then checks its name and stops at "Buy" as before.
Only where the eye found nothing (an empty cell, a canvas) is the bare place used, and then the model has to say what is there.
"""
from __future__ import annotations

import copy
import re

import shortcuts

ACTS = ("click", "double_click", "right_click", "hover", "type", "select", "scroll", "drag")
SPOT = 8  # px; the hand clicks its middle
# What needs a person, also when only the model's own word names it. The hand has its own, longer list for what the eye can read.
_RISKY = re.compile(r"\b(buy|pay|purchase|order|checkout|check out|delete|remove|erase|format|reset|uninstall|transfer|subscribe|unsubscribe)\b", re.I)

BESIDE_LIST = (
    '\n\nPlaces: to act where nothing is listed (an empty cell, a canvas, a control without a number), set "element" to null and give "x" and "y": the '
    'place in the picture in percent of its width and height, 0 to 100 from the top left. For a click also say in "text" what is there. '
    'Use the number whenever the thing has one.')
PICTURE_ONLY = (
    '\n\nTHERE IS NO LIST IN THIS RUN, only the picture. Leave "element" null and say where with "x" and "y": the middle of the thing, in percent of '
    'the picture\'s width and height, 0 to 100 from the top left. For a click say in "text" what stands there. This holds for every action that '
    'names an "element" above.\n'
    'Example: {"thought": "Fill the form and send it.", "actions": [{"action": "type", "x": 31.5, "y": 24, "text": "Ann Lee"}, '
    '{"action": "select", "x": 31.5, "y": 33, "text": "Canada"}, {"action": "click", "x": 20, "y": 52.5, "text": "Send"}]}')


def with_places(schema: dict) -> dict:
    """The reply format with `x` and `y`."""
    schema = copy.deepcopy(schema)
    item = schema["properties"]["actions"]["items"]
    item["properties"].update(x={"type": ["number", "null"]}, y={"type": ["number", "null"]})
    item["required"] = [*item["required"], "x", "y"]
    return schema


def header(formatted: str) -> str:
    """What of the list says nothing about single elements: which system, which site."""
    return next((line for line in formatted.splitlines() if line.startswith("Context")), "")


def _at(els: list[dict], x: float, y: float) -> int | None:
    """The number of the smallest element that holds the point; one with a name goes before one without."""
    hits = [(not (e.get("label") or "").strip(), e["bounds"]["width"] * e["bounds"]["height"], i) for i, e in enumerate(els, 1)
            if e.get("bounds") and e["bounds"]["x"] <= x <= e["bounds"]["x"] + e["bounds"]["width"]
            and e["bounds"]["y"] <= y <= e["bounds"]["y"] + e["bounds"]["height"]]
    return min(hits)[2] if hits else None


def resolve(batch: list[dict], els: list[dict], found: list[dict], obs: dict, goal: str) -> list[dict]:
    """The batch with every place given a number. New places are put at the end of `els`. `_refuse` says why one must not be used."""
    w, h = obs.get("frame_width"), obs.get("frame_height")
    out = []
    for item in batch:
        px, py = item.get("x"), item.get("y")
        if item.get("element") is not None or item.get("action") not in ACTS or not all(isinstance(v, (int, float)) for v in (px, py)) or not w or not h:
            out.append(item)
            continue
        if max(px, py) > 100:  # some models count in thousandths whatever they are told
            px, py = px / 10, py / 10
        x, y = min(max(px, 0), 100) / 100 * w, min(max(py, 0), 100) / 100 * h
        item = {**item, "at": [round(px, 1), round(py, 1)]}
        n = _at(els, x, y)
        if n is None:
            what = "" if item["action"] == "type" else str(item.get("text") or "").strip()
            hidden = _at(found, x, y)
            if hidden and shortcuts.without_browser_signs(found, goal) and found[hidden - 1] not in shortcuts.without_browser_signs(found, goal):
                item["_refuse"] = "that is a button of the browser, not of the page"
            elif item["action"] != "type" and _RISKY.search(what):
                item["_refuse"] = (f"what you call {what[:40]!r} may need a person's yes, and it could not be read there. "
                                   "Use its number if it has one, or leave it to the person")
            els.append({"label": what[:40], "role": "Place", "_synthetic": True, "id": None,
                        "bounds": {"x": x - SPOT / 2, "y": y - SPOT / 2, "width": SPOT, "height": SPOT}})
            n = len(els)
        item["element"] = n
        out.append(item)
    return out
