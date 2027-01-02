"""Standalone autonomous agent CLI for AgentDigitalSight.

Talks strictly over HTTP to:
  - sight-server (Eye, default http://127.0.0.1:48721)
  - sight-hand   (Hand, default http://127.0.0.1:48722)
  - OpenAI-compatible LLM endpoint: local (default LM Studio http://127.0.0.1:1234/v1) or a
    cloud provider picked by a model prefix, e.g. `openrouter:google/gemini-2.5-flash` with
    OPENROUTER_API_KEY set (see llm_providers.py)

Reads GET /health from sight-hand at startup and automatically adapts its
system prompt for `strict`, `guarded`, or `risky` gate modes. Includes:
  - `max_tokens=1500` + truncated-JSON recovery
  - Multi-action batching (`actions: [...]`)
  - Stuck-loop / repeated-NoEffect recovery hints
  - Post-submit verification (forbids `done` inside the same batch as a mutating click)
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import re
import sys
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "agent_bench"))
from scene_text import card_names, select_and_format_scene  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
from llm_providers import ProviderConfigError, resolve, response_text, response_usage, request_fields, thinking_body, told_not_to_think  # noqa: E402
from progress import same_place_share  # noqa: E402
import debug_screen  # noqa: E402
import pointing  # noqa: E402
import second_look  # noqa: E402
import shortcuts  # noqa: E402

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
            "The hand is running in autonomous self-piloting RISKY mode: gated actions (Submit, Confirm, Send, "
            "Save, Delete, etc.) execute immediately without human approval. The user handed you this task to "
            "complete end-to-end without intervention:\n"
            "- When an error, popup, or NoEffect occurs, DO NOT repeat the failed move and DO NOT give up early—"
            "actively pivot to a different strategy:\n"
            '  * If clicking a dialog button (e.g. "OK", "Close") has NoEffect, dismiss it via keyboard ("enter", "space", "esc", or "alt+f4").\n'
            '  * If launching an app via "win+r" fails or throws a system error, try Start Menu ("win" -> type app name -> "enter"), '
            "an alternative app/tool (e.g. PowerShell, WordPad, browser, VS Code), or resolve the blocker and continue.\n"
            '  * If an app opened behind another window, use "alt+tab" or click its taskbar icon.\n'
            "- ALWAYS wait one extra turn after a final Submit/Confirm/Save action to visually verify completion before replying \"done\"."
        )
        give_up_desc = '- "give_up": ONLY after genuinely trying multiple different recovery approaches and confirming the task is truly impossible.'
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
        '- "type": clicks "element" and REPLACES whatever text it already holds with "text" (or, if "element" is null, types into the already-focused field without clearing it, e.g. the Run dialog or an open Notepad canvas), in ONE step (NEVER use "type" on a Dropdown—click the Dropdown first to open its options, then click an option).\n'
        '- "key": press shortcut/control keys using "keys" (NEVER put typed text in "key"), e.g. "enter", "tab", "esc", "page_down", "ctrl+a", "win+r", "win+d".\n'
        '- "scroll": scroll over "element" by "amount" notches (negative scrolls down, positive up).\n'
        'An open Dropdown lists its options below it. If the option you need is not in that list, the list '
        'is longer than what shows: scroll over one of its options (amount -5) and look again. Clicking the '
        'Dropdown itself again only closes the list.\n'
        '- "done": the task is verified finished on the current screen.\n'
        f"{give_up_desc}\n\n"
        "OS & Browser Shortcuts (check the 'Context (visual): OS=...' header when present):\n"
        '- Windows: to open an app not currently on screen (e.g. Notepad, Calculator, Edge, Terminal), '
        'press key "win+r" to open Run, then on the next turn type the app name (e.g. "notepad") and press "enter" '
        '(or press "win", type the app name, and press "enter"). Use "win+d" to minimize all / show desktop, '
        '"alt+tab" to switch windows, "ctrl+l" to focus a browser URL bar, "ctrl+t" for a new tab, '
        'and "ctrl+a"/"ctrl+c"/"ctrl+v"/"ctrl+s" for editing.\n'
        '- macOS: use "win+space" (Cmd+Space) for Spotlight, "win+l" for URL bar, "win+t" for new tab.\n'
        '- Linux: use "win" for application launcher, "ctrl+l" for URL bar, "ctrl+t" for new tab.\n\n'
        "Verification & Error Handling:\n"
        "- NEVER assume an app opened or a text field is focused just because you sent a shortcut or command. "
        "Check the CURRENT screen's 'Context (visual): App=...' header and visible window/elements first.\n"
        '- Do NOT trust a "Done: expected result seen" message by itself as proof of completion—your own goal '
        'text inside the Cue panel or terminal logs can match typed words. Only reply "done" when the actual '
        "target application/window is visibly on screen and shows the completed result.\n"
        '- If an error dialog appears (e.g. "System Error", "Cannot find") or the target app did not open, '
        'dismiss the error and try an alternative (e.g. Start menu "win" search), or reply "give_up" and explain why—NEVER reply "done".\n'
        '- If the "Already tried & failed" section lists an approach that already failed, NEVER repeat it—'
        'try a genuinely different method, or reply "give_up" with a clear explanation to the user of what failed.'
    )


def bad_reply(text: str) -> str:
    """What to tell the model about a reply without actions. Told only to keep its thought short, one repeated its sentence 14 times (E121)."""
    if "{" in (text or ""):
        return "invalid or truncated JSON reply — keep thought under 15 words"
    return ('your last reply was only a sentence without "actions", so NOTHING was done. Reply with the JSON object and put the step '
            'you named into "actions"')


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
        d = json.JSONDecoder().raw_decode(candidate)[0]  # what comes after it (a closing ``` or a remark) does not matter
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
            said = re.search(r'"thought"\s*:\s*"((?:[^"\\]|\\.)*)"', candidate)
            return {"thought": said[1] if said else "(recovered from truncated JSON)", "actions": salvaged, "salvaged": True}
        return None
    if not isinstance(d, dict):
        return None
    if isinstance(d.get("actions"), list) and d["actions"]:
        # ["done"] or [{...}, "done"] instead of {"action": "done"}: one such reply ended a run with an error (Qwen 3.8, Adafruit)
        d["actions"] = [{"action": x.strip().lower()} if isinstance(x, str) else x for x in d["actions"]
                        if isinstance(x, dict) or isinstance(x, str) and x.strip().lower() in ("done", "give_up", "wait")]
        if not isinstance(d.get("thought"), str):
            d["thought"] = str(d.get("thought") or "")
        return d if d["actions"] else None
    if d.get("action"):
        return {"thought": d.get("thought") or "", "actions": [d]}
    return _named_calls(cleaned)


LONGEST_ANSWER = 4000
_CALL = re.compile(r"\b(select|click|double_click|right_click|hover|type|key|scroll|drag|wait|done|give_up)\s*(?=\{)")


def _named_calls(text: str) -> dict | None:
    """'I will set the price.click{"element": 20}': the action stands before the braces instead of in them (Mistral 5 Flash, 8 replies lost)."""
    acts, said = [], None
    for m in _CALL.finditer(text):
        try:
            args = json.JSONDecoder().raw_decode(text[m.end():])[0]
        except ValueError:
            continue
        said = text[:m.start()].strip() if said is None else said
        acts.append({**args, "action": m[1]})
    return {"thought": said or "", "actions": acts} if acts else None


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


def screen_fingerprint(formatted_scene: str) -> str:
    """Compact fingerprint of the current visual scene (context + stable labels, ignoring diff/clock)."""
    lines = formatted_scene.splitlines()
    parts: list[str] = []
    if lines and lines[0].startswith("Context (visual):"):
        parts.append(lines[0].strip().lower())
    labels: list[str] = []
    for line in lines:
        s = line.strip()
        if not s or s.startswith("Changes since") or s.startswith("+ appeared:") or s.startswith("- disappeared:"):
            continue
        m = re.search(r'"([^"]+)"', s)
        if m:
            lbl = m.group(1).strip().lower()
            # Ignore clock-like labels (e.g. "5:23 pm 12/7/2026") so ticking clocks don't look like progress.
            if re.search(r"\b\d{1,2}:\d{2}\s*(?:am|pm)\b", lbl):
                continue
            # A choice that was ticked changes nothing but its state.
            state = re.search(r"\[(?:un)?checked\]|\[selected\]", s[m.end():])
            labels.append(lbl[:40] + (state.group(0) if state else ""))
    parts.extend(sorted(set(labels)))
    return "|".join(parts)


SAME = 200  # with 24 every page under https://www.nps.gov/acad was one try, and the third one was blocked (E137)


def batch_signature(batch: list[dict], els: list[dict]) -> str:
    """Human-readable normalized signature for an action batch (for deduplication & failure memory)."""
    segs: list[str] = []
    owners: dict[int, str] | None = None
    address = shortcuts.address_of(els)
    for item in batch:
        act = str(item.get("action") or "").strip().lower()
        if not act:
            continue
        if act == "key":
            k = str(item.get("keys") or "").strip().lower()
            segs.append(f'key "{k}"')
        elif act == "type":
            t = str(item.get("text") or "").strip()
            el_n = item.get("element")
            lbl = ""
            if isinstance(el_n, int) and 1 <= el_n <= len(els):
                lbl = (els[el_n - 1].get("label") or "").strip()
            if lbl:
                segs.append(f'type "{t[:SAME]}" into "{lbl[:SAME]}"')
            else:
                segs.append(f'type "{t[:SAME]}"')
        elif act in ("click", "double_click", "right_click", "hover"):
            el_n = item.get("element")
            lbl = ""
            if isinstance(el_n, int) and 1 <= el_n <= len(els):
                el = els[el_n - 1]
                lbl = (el.get("label") or "").strip() or f"{el.get('role', 'El')}#{el_n}"
            else:
                lbl = str(el_n)
            # "Add to cart" of another product, or on another page, is another step and no repetition (E126)
            owners = card_names(els) if owners is None else owners
            where = f" for {owners[el_n][:40]!r}" if el_n in owners else f" at {address['label'].strip()[-40:]}" if address else ""
            segs.append(f'{act} "{lbl[:SAME]}"{where}')
        elif act == "scroll":
            to = str(item.get("text") or "").strip()
            # what one page does not have, the next may
            on = f" at {address['label'].strip()[-40:]}" if address and to else ""
            segs.append(f"scroll {item.get('amount') or -5}" + (f' to "{to[:SAME]}"{on}' if to else ""))
        elif act == "select":
            el_n = item.get("element")
            lbl = (els[el_n - 1].get("label") or "").strip() if isinstance(el_n, int) and 1 <= el_n <= len(els) else str(el_n)
            segs.append(f'select "{str(item.get("text") or "")[:SAME]}" in "{lbl[:SAME]}"')
        elif act == "drag":
            segs.append(f"drag #{item.get('element')}->#{item.get('to_element')}")
        else:
            segs.append(act)
    return " -> ".join(segs)


def open_list_options(dropdown: dict, els: list[dict]) -> list[dict]:
    """The visible options of a Dropdown's open list, top to bottom: three or more elements
    stacked right under it, inside its width. Empty when no list is open."""
    b = dropdown.get("bounds") or {}
    try:
        x0, x1 = b["x"], b["x"] + b["width"]
        bottom = b["y"] + b["height"]
    except (KeyError, TypeError):
        return []
    opts = []
    for o in els:
        ob = o.get("bounds") or {}
        if o is dropdown or "x" not in ob or o.get("role") not in (
                # the option cut off at the list's edge often reads as a TextBox
                "Button", "TextLabel", "Icon", "Radio", "Checkbox", "TextBox"):
            continue
        cx = ob["x"] + ob["width"] / 2
        if x0 <= cx <= x1 and bottom - 4 <= ob["y"] <= bottom + 400:
            opts.append(o)
    opts.sort(key=lambda o: o["bounds"]["y"])
    if len(opts) < 3 or opts[0]["bounds"]["y"] > bottom + 40:
        return []
    return opts


def open_list_under(dropdown: dict, els: list[dict]) -> dict | None:
    """The first option of a Dropdown's open list. A scroll the model aims at the Dropdown
    itself only scrolls the page (or nothing); over an option it moves the list. None when no
    list is open."""
    opts = open_list_options(dropdown, els)
    return opts[0] if opts else None


# what comes under such a button is the result, not a list: "Calculate New Date" was scrolled five times instead of clicked (timeanddate.com)
_SENDS_FORM = re.compile(r"^\W*(calculate|compute|submit|send|convert|apply|continue|save|search|add to)\b", re.I)


class ListOpeners:
    """Controls seen to open a list, whatever the eye calls them. Once a time is chosen, a list
    control reads "10:30 AM" like any button, and the model clicked it open and shut to the end
    of the trial (calendar, development seeds 6 and 14)."""

    def __init__(self) -> None:
        self._known: list[dict] = []
        # lists now open: [their control, what stood under it before, a click went elsewhere since]
        self._open: list[list] = []

    @staticmethod
    def _at(a: dict, b: dict) -> bool:
        p, q = a.get("bounds") or {}, b.get("bounds") or {}
        return "x" in p and "x" in q and abs(p["x"] - q["x"]) <= 8 and abs(p["y"] - q["y"]) <= 8

    def look(self, clicked: dict | None, prev_els: list[dict] | None, els: list[dict]) -> None:
        """After a click on `clicked`: three or more things under it that were not there before
        are the list it opened."""
        if clicked and prev_els is not None and not _SENDS_FORM.search(clicked.get("label") or ""):
            for o in self._open:
                o[2] = o[2] or not self._at(o[0], clicked)
            stayed = sum(any(self._at(p, e) and p.get("label") == e.get("label") for e in els) for p in prev_els)
            if (len(self._new(clicked, prev_els, els)) >= 3 and any(self._at(clicked, e) for e in els)
                    and stayed * 2 >= len(prev_els)  # else another page came, not a list
                    and not any(self._at(o[0], clicked) for o in self._open)):
                self._open.append([clicked, prev_els, False])
                if not self.knows(clicked):
                    self._known.append(clicked)
        self._open = [o for o in self._open if any(self._at(o[0], e) for e in els)
                      and len(self._new(o[0], o[1], els)) >= 3]

    def _new(self, control: dict, before: list[dict], els: list[dict]) -> list[dict]:
        return [o for o in open_list_options(control, els)
                if not any(self._at(o, p) and _squash(o.get("label")) == _squash(p.get("label")) for p in before)]

    def is_open(self, el: dict | None) -> bool:
        """A click on `el` was seen to open a list, and that list is still there."""
        return bool(el) and any(self._at(o[0], el) for o in self._open)

    def left_open(self, el: dict | None) -> bool:
        """`el` opened a list that is still open although something else was clicked since."""
        return bool(el) and any(o[2] and self._at(o[0], el) for o in self._open)

    def left_open_line(self, els: list[dict]) -> str:
        """An open list hides what is under it: with one over "Save event" the model looked for a
        way to save until its steps ran out (calendar, development seeds 6 and 12)."""
        left = [f"[{i}] {e.get('label')!r}" for i, e in enumerate(els, 1) if self.left_open(e)]
        if not left:
            return ""
        return (f"The list under {' and '.join(left)} is still open and hides what is behind it, perhaps the "
                f"button you need. If you have chosen from it, click {left[0]} once to close it.\n")

    def knows(self, el: dict | None) -> bool:
        return bool(el) and (el.get("role") == "Dropdown" or any(self._at(el, k) for k in self._known))


def _squash(text: str | None) -> str:
    return re.sub(r"[^a-z0-9]", "", (text or "").lower())


def options_named(thought: str | None, options: list[dict]) -> list[str]:
    """Labels of the visible options that the model's own thought names ("I need to select
    4:30 PM ..."), so an open list is not scrolled away from the option it is looking for."""
    said = _squash(thought)
    named = []
    for o in options:
        key = _squash(o.get("label"))
        # not inside a longer number: "2:30 PM" is not named by "12:30 PM"
        if len(key) >= 3 and re.search(r"(?<!\d)" + re.escape(key), said):
            named.append(o["label"])
    return named


def _option_shape(text: str) -> str:
    """What kind of value it is: "4:30 PM" and "11:00 AM" both read "0:0?M"."""
    return re.sub(r"(?<=0)[AP](?=M$)", "?", re.sub(r"\d+", "0", re.sub(r"\s+", "", text).upper()))


def _values_like(shape: str, text: str) -> list[str]:
    words = re.findall(r"[^\s,;()\"']+", text)
    runs = [" ".join(words[i:i + n]).strip(".") for i in range(len(words)) for n in (1, 2, 3)]
    return [r for r in dict.fromkeys(runs) if _option_shape(r) == shape]


def already_chosen(control: dict, thought: str | None, task: str) -> bool:
    """A list control that shows the value the task names, clicked to choose that same value: the
    click only opens its list again. "5:30 PM" was set, and clicked 13 times more (calendar,
    development seed 7)."""
    label = control.get("label") or ""
    shape = _option_shape(label)
    if "0" not in shape or len(shape) < 3 or not _values_like(shape, task):
        return False
    here = _squash(label)
    said = {_squash(v) for v in _values_like(shape, thought or "")}
    return here in {_squash(v) for v in _values_like(shape, task)} and said == {here}


def wanted_option(control: dict, els: list[dict], thought: str | None, task: str) -> str | None:
    """The value the open list of `control` has to be scrolled to: it looks like the options
    ("4:30 PM" among times), the thought or else the task names it, and it is neither among the
    visible options nor already standing elsewhere on screen. Opening a list of times and scrolling
    it took the model 4 to 6 of its 22 steps (calendar, development seeds 6 to 15)."""
    options = open_list_options(control, els)
    shapes = [_option_shape(o.get("label") or "") for o in options]
    shape = max(set(shapes), key=shapes.count) if shapes else ""
    if "0" not in shape or shapes.count(shape) < 3 or len(shape) < 3:
        return None
    chosen = {_squash(e.get("label")) for e in els if not any(e is o for o in options)}
    in_list = {_squash(o.get("label")) for o in options}

    asked = _values_like(shape, task)
    said = {_squash(v) for v in _values_like(shape, thought or "")}
    left = [v for v in asked if _squash(v) not in chosen]
    pick = next((v for v in left if _squash(v) in said), left[0] if left else None)
    return pick if pick and _squash(pick) not in in_list else None


_FINAL_CLICK = re.compile(r"\b(send|submit|confirm|save|book|reserve|apply|update|finish|complete|place"
                          r"|archive|delete|remove|add to cart)\b"
                          r"|\bcancel\s+(my\s+)?(subscription|membership|plan|order)\b", re.I)
_CONFIRMED = re.compile(r"\b(sent|saved|submitted|confirmed|booked|reserved|cancell?ed|updated|received"
                        r"|archived|deleted|removed|added"
                        r"|success(ful(ly)?)?|thank(s| you)|all set|is complete)\b", re.I)


def confirmation_line(last_click: str | None, els: list[dict], prev_els: list[dict] | None) -> str:
    """After a click on a Send/Submit/Save-like control, a short message that just appeared and
    says it worked ("Message sent.") is pointed out, so the model replies done instead of doing
    the task again (mail_reply `2026-12-22_0827` t2 sent the reply, missed the banner and sent
    three more). Returns "" when there is no such message."""
    if not last_click or not _FINAL_CLICK.search(last_click):
        return ""
    before = {(e.get("label") or "").strip().lower() for e in (prev_els or [])}
    for e in els:
        lbl = (e.get("label") or "").strip()
        # two words at least: a lone "Sent" is the mail folder, not news of a send
        # "No thanks, continue to cancel" is a retention offer's button, not a confirmation
        if "no thanks" in lbl.lower():
            continue
        if len(lbl.split()) >= 2 and len(lbl) <= 80 and lbl.lower() not in before and _CONFIRMED.search(lbl):
            return (f"After your click on {last_click!r} the screen now says {lbl!r}. If that "
                    f"finishes the task, reply \"done\" instead of doing it again.\n")
    return ""


_ELEMENT_LINE = re.compile(r'^(\s*\[\d+\] \w+ "(.*?)")(.*)$')


def mark_dead_clicks(formatted: str, dead: dict[str, int], at_least: int = 2) -> str:
    """Tag each listed element whose label was clicked `at_least` times in a row with no effect,
    right on its own line: the small model ignores the RECOVERY HINT above the list but reads
    the element it is about to pick (calendar `2026-12-22_0954` t1 clicked a month-view "18"
    17 times)."""
    if not dead:
        return formatted
    out = []
    for line in formatted.splitlines():
        m = _ELEMENT_LINE.match(line)
        n = dead.get(m.group(2)) if m else None
        if n and len(m.group(2).split()) >= 4:
            # a line of an open email read as a button: clicked 9 times over with its own "Archive"
            # on screen (archive, development seed 6). Without a number it cannot be chosen.
            line = re.sub(r"\[\d+\] \w+", "- Text", line, count=1) + " (only text: clicking it does nothing)"
        elif n and n >= at_least:
            line = f"{line} (clicked {n} times, nothing happened: pick something else)"
        out.append(line)
    return "\n".join(out)


class OpenListScroller:
    """Which way to scroll each open list. A list at its end gives no NoEffect (the hand only
    reports "input sent" for a scroll), so the end is seen from the options not having changed
    since the last scroll; the direction then reverses (calendar `2026-12-22_1056` t4 sat at
    6:00-9:00 PM for 13 steps, past the 4:30 PM it wanted)."""

    MAX_REFUSALS = 2  # in a row, in case the model names an option it does not want

    def __init__(self) -> None:
        self._sign: dict[str, int] = {}
        self._seen: dict[str, set[str]] = {}
        self._refused: dict[str, int] = {}

    def not_sent(self, name: str) -> None:
        """The last scroll did not go through, so the list standing still is not its end."""
        self._seen.pop(name, None)

    def plan(self, name: str, options: list[dict], amount: int | None,
             thought: str | None) -> tuple[int, list[str]]:
        """(notches to scroll, []) or (0, labels) when the thought names a visible option."""
        named = options_named(thought, options)
        if named and self._refused.get(name, 0) < self.MAX_REFUSALS:
            self._refused[name] = self._refused.get(name, 0) + 1
            return 0, named
        self._refused[name] = 0
        now = {_squash(o.get("label")) for o in options} - {""}
        before = self._seen.get(name)
        sign = self._sign.get(name) or (1 if (amount or -5) > 0 else -1)
        if before and len(now & before) >= 0.8 * max(len(now), len(before)):
            sign = -sign
        self._sign[name], self._seen[name] = sign, now
        return sign * abs(amount or 5), []


NOTES_KEPT = 8  # with 3, prices read on the first of five screens were gone at the last one (E127)


def notes_line(thoughts: list[str], keep: int = 3) -> str:
    """The model's own last few thoughts, so a fact it read on an earlier screen (an order
    number in an email) survives switching to the screen where it is needed. Empty and
    repeated thoughts are dropped; returns "" when there is nothing to carry."""
    picked: list[str] = []
    for t in reversed(thoughts):
        t = (t or "").strip()
        if t and t not in picked:
            picked.append(t)
        if len(picked) == keep:
            break
    if not picked:
        return ""
    return "Your earlier notes (oldest first): " + " | ".join(reversed(picked)) + "\n"


class StuckTracker:
    """Episodic attempt & failure memory: tracks what was tried, why it failed, prevents
    repeating exhausted approaches, and triggers graceful user notification when stuck."""

    MAX_FAILED_RETRIES = 2
    # With 4 the agent gave up in all ten tries that it failed, after 5 to 17 steps of 20 and more (E115)
    MAX_CONSECUTIVE_FAILURES = 8

    def __init__(self, gate_mode: str = "strict") -> None:
        self.gate_mode = (gate_mode or "strict").lower()
        self.max_consecutive_failures = self.MAX_CONSECUTIVE_FAILURES
        self.max_exhausted_blocks = 4 if self.gate_mode == "risky" else 2
        self.recent: list[tuple[str, str, str, str]] = []
        self.failed_attempts: dict[str, dict[str, object]] = {}
        self.attempt_counts: dict[str, int] = {}
        self.consecutive_failures: int = 0
        self.exhausted_blocks: int = 0
        self._pending_step: tuple[str, list[dict], str] | None = None
        self._seen: set[str] = set()

    def record(self, action: str, target_desc: str, status: str, role: str = "") -> None:
        self.recent.append((action, target_desc, status, role or ""))
        if len(self.recent) > 6:
            self.recent = self.recent[-6:]

    def correct_last(self) -> None:
        """The last action worked after all: no advice that it did nothing or was repeated."""
        if self.recent:
            action, target, _, role = self.recent[-1]
            self.recent[-1] = (action, target, "Worked", role)

    def is_exhausted(self, sig: str) -> tuple[bool, str]:
        """Return (True, reason) if this exact approach has already failed MAX_FAILED_RETRIES times."""
        if not sig:
            return False, ""
        info = self.failed_attempts.get(sig)
        if info and int(info.get("count", 0)) >= self.MAX_FAILED_RETRIES:
            return True, str(info.get("reason") or "failed repeatedly without progress")
        return False, ""

    def record_blocked(self, sig: str, reason: str) -> None:
        self.exhausted_blocks += 1
        self.consecutive_failures += 1
        entry = self.failed_attempts.setdefault(sig, {"count": 0, "reason": reason})
        entry["count"] = int(entry.get("count", 0)) + 1
        entry["reason"] = reason

    def begin_step_result(self, sig: str, step_results: list[dict], before_fp: str) -> None:
        """Store step execution outcome so the next observation can judge real visual progress."""
        if not sig:
            return
        self.attempt_counts[sig] = self.attempt_counts.get(sig, 0) + 1
        fail_res = next(
            (r for r in step_results if r.get("status") not in ("Done", "done", "NeedsUser")),
            None,
        )
        if fail_res is not None and fail_res.get("status") in ("Stale", "TargetLost", "FrameUnstable"):
            # nothing was sent: the screen moved between the look and the step. That says nothing about the approach (E116)
            self._pending_step = None
            return
        if fail_res is not None:
            st = str(fail_res.get("status") or "Error")
            det = str(fail_res.get("detail") or "").strip()
            reason = f"{st}: {det}" if det else st
            self._mark_failure(sig, reason[:140])
            self._pending_step = None
        else:
            # Defer final verdict until we observe the next screen fingerprint.
            self._pending_step = (sig, step_results, before_fp)

    def observe_after_step(self, after_fp: str) -> None:
        """Compare the post-step screen fingerprint to detect 'Done: input sent' actions that made no progress."""
        if self._pending_step is None:
            return
        sig, _results, before_fp = self._pending_step
        self._pending_step = None
        same_screen = bool(before_fp) and (after_fp == before_fp)
        new_screen = bool(after_fp) and after_fp not in self._seen and not same_screen
        self._seen.update(fp for fp in (before_fp, after_fp) if fp)
        repeated = self.attempt_counts.get(sig, 0) >= 2
        if same_screen:
            self._mark_failure(sig, "screen did not change after action")
        elif repeated and not (new_screen and sig.startswith("scroll ") and " -> " not in sig):
            # Scrolling on to a part not seen yet is progress (E117). Repeating the exact same batch multiple times means it isn't reaching the goal.
            self._mark_failure(sig, "done more than once; it may have worked already, go on with the next part")
        else:
            self._progress()

    def _progress(self) -> None:
        """The task moved on: what failed before may work now (Submit once the form is filled), so it
        gets one more try, and earlier blocks no longer count towards giving up (E117)."""
        self.consecutive_failures = 0
        self.exhausted_blocks = 0
        for entry in self.failed_attempts.values():
            entry["count"] = min(int(entry.get("count", 0)), self.MAX_FAILED_RETRIES - 1)

    def _mark_failure(self, sig: str, reason: str) -> None:
        self.consecutive_failures += 1
        entry = self.failed_attempts.get(sig)
        if entry is None:
            self.failed_attempts[sig] = {"count": 1, "reason": reason}
        else:
            entry["count"] = int(entry.get("count", 0)) + 1
            entry["reason"] = reason

    def format_failures(self) -> str:
        """Compact prompt block listing already-tried approaches and why they failed."""
        if not self.failed_attempts:
            return ""
        if self.gate_mode == "risky":
            header = (
                "Already tried & failed (DO NOT repeat these — pivot to a DIFFERENT recovery strategy: "
                'e.g. keyboard "enter"/"esc"/"alt+f4" if a click had NoEffect, Start Menu "win" if "win+r" failed, '
                "or an alternative tool/path):"
            )
        else:
            header = (
                'Already tried & failed (DO NOT repeat these — try a different approach or reply "give_up" to inform the user):'
            )
        lines = [header]
        # Show most recent / highest-count failures (up to 6).
        items = list(self.failed_attempts.items())[-6:]
        for sig, info in items:
            cnt = int(info.get("count", 1))
            reason = str(info.get("reason") or "failed")
            tag = f"{cnt}x EXHAUSTED" if cnt >= self.MAX_FAILED_RETRIES else f"{cnt}x"
            lines.append(f"- [{tag}] {sig} — {reason}")
        return "\n".join(lines)

    def should_abort(self) -> str | None:
        """Return a clear user-facing explanation if the agent is stuck in a loop and should stop."""
        if self.exhausted_blocks >= self.max_exhausted_blocks or self.consecutive_failures >= self.max_consecutive_failures:
            summary_parts = []
            for sig, info in list(self.failed_attempts.items())[-4:]:
                cnt = int(info.get("count", 1))
                reason = str(info.get("reason") or "failed")
                summary_parts.append(f"{sig} ({cnt}x: {reason})")
            tried = "; ".join(summary_parts) if summary_parts else "repeated actions made no progress"
            return f"Stopped because the agent got stuck repeating failed approaches. Tried: {tried}."
        return None

    def hint(self) -> str:
        if len(self.recent) < 2:
            return ""
        a1, t1, s1, r1 = self.recent[-1]
        a2, t2, s2, _r2 = self.recent[-2]
        if s1 == "Worked":
            return ""
        if a1 == a2 == "click" and t1 == t2 and r1 == "Dropdown":
            # Seen on calendar_add_event: 18 clicks on "Choose start time" while 4:30 PM sat
            # further down its open list (run 2026-12-21_2253 and again after the E8 prompt).
            return (
                f"RECOVERY HINT: You clicked the Dropdown {t1!r} twice in a row. Each click opens or "
                "closes its list, so clicking it again will not show new options. When its list is open, "
                "its options are the elements listed just below it. If the option you need is not among "
                'them, use "scroll" with "element" set to one of those options and "amount" -5, then look again.'
            )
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
        if a1 == a2 and t1 == t2 and a1 in ("click", "type", "key"):
            return (
                f"RECOVERY HINT: You repeated {a1} on {t1!r} twice in a row. Check if the "
                "element already changed state or if a different button/tab is needed."
            )
        return ""


def act_where_it_stands(observe, act, req: dict, res: dict, el: dict, els: list[dict], tries: int = 3) -> dict:
    """A page that never stands still (an advert, a clock) outdates what was seen, and the hand sends nothing. Look again, and send
    the same step while the page and the control are where they were. A list that moved on by a row is no such page."""
    for _ in range(tries):
        if res.get("status") not in ("Stale", "TargetLost"):
            return res
        obs = observe()
        if not isinstance(obs, dict) or "revision" not in obs:
            return res
        now, _text = select_and_format_scene(obs, prev_obs=None)
        still = min(same_place_share(els, now), same_place_share(now, els))
        same = next((x for x in now if x.get("role") == el.get("role") and (x.get("label") or "") == (el.get("label") or "")
                     and all(abs(x["bounds"][k] - el["bounds"][k]) <= 8 for k in ("x", "y", "width", "height"))), None)
        # Never by its place alone when it has a name: the hand would not see that it says "Buy".
        nameless = el.get("_synthetic") or not el.get("label")
        if still < 0.6 or not same and not (nameless and still >= 0.9):
            break
        rev = {"epoch": obs["revision"]["epoch"], "sequence": obs["revision"]["sequence"]}
        place = same or el
        target = ({"bounds": place["bounds"], "rev": rev, "any_frame": True} if nameless else
                  {"id": same["id"], "label": same["label"], "role": same["role"], "bounds": same["bounds"], "region": same.get("region"), "rev": rev})
        res = act({**req, "target": target})
        res = res if isinstance(res, dict) else {"status": "Error", "detail": str(res)}
    if res.get("status") in ("Stale", "TargetLost") and req.get("do") == "scroll" and el.get("_synthetic"):
        res = act({k: v for k, v in req.items() if k != "target"})  # the page itself needs no place
    return res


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


PICTURE_TOLD = ("\n\nA picture of the same screen comes with every request. See in it where things stand, which row and column they belong to, what is "
                "selected and whether your last step did what you meant. Name what you act on by its number in the list.")


def with_picture(text: str, jpg: bytes | None):
    """The user message with a picture of the screen beside the list (E132), or the text alone."""
    if not jpg:
        return text
    return [{"type": "text", "text": text},
            {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64," + base64.b64encode(jpg).decode("ascii")}}]


def while_checking(call, check, every: float = 0.1):
    """The result of `call`, with `check()` run all the while: a pause or an end need not wait for the model's reply."""
    if not check:
        return call()
    got: dict = {}

    def work() -> None:
        try:
            got["result"] = call()
        except BaseException as exc:  # noqa: BLE001  raised again below, in the run itself
            got["error"] = exc
    worker = threading.Thread(target=work, daemon=True)
    worker.start()
    while worker.is_alive():
        check()
        worker.join(every)
    if "error" in got:
        raise got["error"]
    return got["result"]


class Services:
    """What the loop needs from outside: the model, the eye and the hand, over HTTP. Cue has its own, with its stop button, its
    pause and its approvals, and runs the same loop (`run_steps`), so that both always work the same way."""

    def __init__(self, model_key: str, eye_url: str, hand_url: str, llm_url: str, session_id: str | None, eye_token: str | None, hand_token: str | None) -> None:
        self.llm, self.model_id = resolve(model_key, llm_url)
        self.llm.check_ready()
        self.provider = self.llm.provider.name
        self.eye_url, self.hand_url, self.eye_token, self.hand_token = eye_url.rstrip("/"), hand_url.rstrip("/"), eye_token, hand_token
        self.session_id, self.created = session_id, False

    def health(self) -> dict:
        status, body = http_req("GET", f"{self.hand_url}/health", timeout=15)
        if status != 200 or not isinstance(body, dict):
            raise RuntimeError(f"sight-hand /health failed: HTTP {status} {body}")
        return body

    def open(self, window: str | None) -> None:
        if self.session_id:
            return
        mode_payload = {"mode": "window", "target": window} if window else {"mode": "screen"}
        status, body = http_req("POST", f"{self.eye_url}/sessions", mode_payload, token=self.eye_token)
        if status not in (200, 201) or not isinstance(body, dict) or "id" not in body:
            raise RuntimeError(f"failed to open eye session: HTTP {status} {body}")
        self.session_id, self.created = body["id"], True

    def observe(self) -> dict:
        status, obs = http_req("GET", f"{self.eye_url}/sessions/{self.session_id}/observe", token=self.eye_token)
        if status != 200 or not isinstance(obs, dict) or "revision" not in obs:
            raise RuntimeError(f"eye observe failed: HTTP {status} {str(obs)[:200]}")
        return obs

    def peek(self, rev: dict | None) -> tuple[int, object]:
        return http_req("GET", self.eye_url + shortcuts.still_path(self.session_id, rev), token=self.eye_token)

    def picture(self) -> bytes:
        req = urllib.request.Request(f"{self.eye_url}/sessions/{self.session_id}/frame.jpg", headers={"Authorization": f"Bearer {self.eye_token or ''}"})
        with NO_PROXY_OPENER.open(req, timeout=10) as got:
            return got.read()

    def act(self, req: dict) -> dict:
        got = http_req("POST", f"{self.hand_url}/act", req, token=self.hand_token)[1]
        return got if isinstance(got, dict) else {"status": "Error", "detail": str(got)}

    def chat(self, body: dict) -> tuple[int, object]:
        return self.llm.chat(body, timeout=600)

    def say(self, text: str) -> None:
        print(text, flush=True)

    def stepped(self, step: dict) -> None:
        """Gets every step once it is over: what the model was told, what it said and what came of it."""

    def close(self) -> None:
        if self.created and self.session_id:
            try:
                http_req("DELETE", f"{self.eye_url}/sessions/{self.session_id}", token=self.eye_token)
            except Exception:
                pass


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
    before_step=None,
    before_act=None,
    check=None,
) -> dict:
    """One goal, with the eye, the hand and the model reached over HTTP. The hooks are explained at `run_steps`."""
    services = Services(model_key, eye_url, hand_url, llm_url, session_id, eye_token, hand_token)
    return run_steps(goal, model_key, services, max_steps, max_tokens, window, before_step, before_act, check)


def run_steps(goal: str, model_key: str, services, max_steps: int = 25, max_tokens: int = 1500, window: str | None = None,
              before_step=None, before_act=None, check=None) -> dict:
    """`before_step(step, obs, els)` may return a reason to end the run. `before_act(action, element, els)` may return a reason
    not to do a step, which the model is told. `check()` is called before every action and while the model thinks; it may wait (a pause)
    or raise (the end)."""
    model_id, provider, say = services.model_id, services.provider, services.say

    # 1. Inspect sight-hand /health for gate_mode and kill-switch state.
    h_body = services.health()
    if h_body.get("killed"):
        raise RuntimeError("sight-hand kill-switch is active; restart sight-hand first")
    gate_mode = str(h_body.get("gate_mode") or "strict")
    short = shortcuts.on()
    system_prompt = build_system_prompt(gate_mode) + (shortcuts.PROMPT if short else "")
    schema = shortcuts.with_select(SCHEMA) if short else SCHEMA
    # "on": beside the list, "only": instead of it. The picture leaves the PC with a cloud model, like the list
    pictures = os.environ.get("SIGHT_PICTURE", "")
    pictures = pictures if pictures in ("on", "only") else ""
    points = pictures == "only" or bool(pictures) and os.environ.get("SIGHT_POINT") == "on"
    if pictures == "on":
        system_prompt += PICTURE_TOLD + (pointing.BESIDE_LIST if points else "")
    elif pictures:
        system_prompt += pointing.PICTURE_ONLY
    if points:
        schema = pointing.with_places(schema)

    # 2. Resolve or open an eye session.
    services.open(window)

    say(f"[sight-agent] model={model_key} gate_mode={gate_mode} session={services.session_id} max_steps={max_steps}")

    history: list[str] = []
    thoughts: list[str] = []
    said_before: list = []  # the actions of the last reply
    tracker = StuckTracker(gate_mode=gate_mode)
    last = "none yet"
    prev_obs = None
    seen_last: list[dict] = []
    box_said = ""
    prev_fp = ""
    actions_log: list[dict] = []
    replies_at: dict[str, int] = {}
    final_status = "max_steps"
    # NanoGPT sorts the keys of a strict format, so "actions" came before "thought" and elements were left out (E94)
    use_schema = provider != "nanogpt"
    no_think = "qwen3" in model_id.lower()

    def ask_again(messages: list[dict]) -> str:
        if no_think:
            messages[-1]["content"] += " /no_think"
        status, resp = services.chat({"model": model_id, "messages": messages, "temperature": 0, "max_tokens": second_look.REPLY_TOKENS, "stream": False,
                                 **request_fields(provider, model_id)})
        return response_text(resp) if status == 200 and isinstance(resp, dict) else ""

    second = second_look.SecondLook(ask_again, only_the_answer=told_not_to_think(provider, model_id))

    show = debug_screen.start(goal, model_key, max_steps, services.picture)

    now: dict = {}  # the step being done, as `services.stepped` gets it
    hand_from = 0.0

    def step_over() -> None:
        if now:
            now["timings"]["hand_ms"] = int((time.time() - hand_from) * 1000) if hand_from else 0
            now["summary"] = now["thought"] or ", ".join(f"{r.get('action')} {r.get('target', '')}".strip() for r in now["results"]) or last
            services.stepped(dict(now))
            now.clear()

    try:
        for step in range(1, max_steps + 1):
            looked = time.time()
            if short and shortcuts.may_slide(history):
                shortcuts.wait_until_still(services.peek)
            obs = services.observe()

            jpg = None
            if pictures:
                try:
                    jpg = services.picture()
                except OSError as exc:
                    say(f"  [step {step}] no picture: {exc!r}")
            look_s = round(time.time() - looked, 2)
            found = obs.get("elements") or []
            if window:
                obs = page_buttons_only(obs, goal)
            els, formatted = select_and_format_scene(obs, prev_obs=prev_obs)
            prev_obs = obs
            show.looked(step, els, look_s, formatted, found)
            stop = before_step(step, obs, els) if before_step else None
            if stop:
                final_status = "stopped"
                actions_log.append({"step": step, "action": "abort", "detail": stop})
                break
            curr_fp = screen_fingerprint(formatted)
            tracker.observe_after_step(curr_fp)
            said = shortcuts.box_in_front(obs, els) if short else ""
            if said and said != box_said:
                history.append(f"a box came up in front: {said!r}")
            box_said = said
            abort_msg = tracker.should_abort()
            if abort_msg:
                final_status = "stuck"
                actions_log.append({"step": step, "action": "abort", "detail": abort_msg})
                show.note(f"Stopped: {abort_msg}")
                say(f"  [step {step}] ABORT: {abort_msg}")
                break
            if short and last.startswith("NoEffect") and prev_fp and curr_fp != prev_fp:
                last += " (the screen did change a little later: look at it before trying again)" + shortcuts.came_later(seen_last, els)
            seen_last = els
            prev_fp = curr_fp

            hint = tracker.hint()
            failures_block = tracker.format_failures()
            user_prompt = (
                f"Goal: {goal}\nStep {step} of {max_steps}.\n"
                f"Done so far: {'; '.join(history[-12:]) or 'nothing'}\n"
                f"Last result: {last}\n"
                f"{notes_line(thoughts, NOTES_KEPT if short else 3)}"
                f"{(failures_block + chr(10)) if failures_block else ''}"
                f"{(hint + chr(10)) if hint else ''}\n"
                f"Screen:\n{pointing.header(formatted) if jpg and pictures == 'only' else formatted}"
            )

            body: dict = {
                "model": model_id,
                "messages": [
                    {"role": "system", "content": system_prompt},
                    {"role": "user", "content": with_picture(user_prompt + (" /no_think" if no_think else ""), jpg)},
                ],
                "temperature": 0,
                "max_tokens": max_tokens,
                "stream": False,
                **request_fields(provider, model_id),
            }
            if use_schema:
                body["response_format"] = {
                    "type": "json_schema",
                    "json_schema": {"name": "action", "strict": True, "schema": schema},
                }

            show.asked(user_prompt)
            hand_from = 0.0
            now.update(step=step, prompt=user_prompt, scene_text=formatted, raw_llm="", thought="", actions=[], results=[], timings={"eye_ms": int(look_s * 1000), "llm_ms": 0})
            t0 = time.time()
            l_status, l_resp = while_checking(lambda: services.chat(body), check)
            if l_status != 200 and use_schema:
                use_schema = False
                body.pop("response_format", None)
                l_status, l_resp = while_checking(lambda: services.chat(body), check)
            llm_s = round(time.time() - t0, 2)
            if l_status != 200 or not isinstance(l_resp, dict):
                last = f"LLM error HTTP {l_status}"
                now.update(raw_llm=str(l_resp)[:400], results=[{"status": "Error", "detail": last}])
                now["timings"]["llm_ms"] = int(llm_s * 1000)
                step_over()
                show.note(last)
                actions_log.append({"step": step, "error": last, "llm_s": llm_s})
                continue

            usage = response_usage(l_resp)
            raw_content = response_text(l_resp)
            reply = parse_reply(raw_content)
            if reply is None:
                last = bad_reply(raw_content)
                now.update(raw_llm=raw_content, results=[{"status": "Error", "detail": last}])
                now["timings"]["llm_ms"] = int(llm_s * 1000)
                step_over()
                show.answered(raw_content, "", [], llm_s)
                show.note("The reply had no usable action in it")
                say(f"  [step {step}] NO ACTION in the reply: {raw_content[:80]!r}")
                actions_log.append({"step": step, "error": "invalid_json", "raw": raw_content[:300], "llm_s": llm_s})
                continue

            wants = shortcuts.as_meant(reply.get("actions") or [])
            came_back = shortcuts.been_here(replies_at, curr_fp, wants)
            harder = thinking_body(provider, model_id, body) if came_back or shortcuts.says_the_same(wants, said_before) else None
            if harder:  # about to repeat itself: asked once more before anything is pressed, this time it may think (E134)
                why = f"the same reply as in step {came_back}, on the same screen" if came_back else "the reply was the last one over again"
                say(f"  [step {step}] THINKS AGAIN: {why}")
                t0 = time.time()
                h_status, h_resp = while_checking(lambda: services.chat(harder), check)
                llm_s = round(llm_s + time.time() - t0, 2)
                better = parse_reply(response_text(h_resp)) if h_status == 200 and isinstance(h_resp, dict) else None
                if better and better.get("actions"):
                    reply, raw_content, usage = better, response_text(h_resp), response_usage(h_resp)
            said_before = shortcuts.as_meant(reply.get("actions") or [])
            shortcuts.remember(replies_at, curr_fp, said_before, step)

            def planned(said: list[dict]) -> tuple[list[dict], str]:
                todo = strip_premature_done(said, els)
                if points:
                    todo = pointing.resolve(todo, els, found, obs, goal)
                if short:
                    todo = shortcuts.into_the_box(todo, els)
                ends = all(item.get("action") in ("done", "give_up") for item in todo)
                return todo, "" if ends else batch_signature(todo, els)

            batch, sig = planned(said_before)
            for leave_out in (False, True) if short else ():  # a step that is refused anyway: asked for another one first (E137)
                there = 0 if leave_out else shortcuts.in_sight(batch, els)
                if there:
                    say(f"  [step {step}] IN SIGHT ALREADY: [{there}] {els[there - 1]['label'][:60]!r}")
                    instead = shortcuts.already_there(user_prompt, str(batch[0]["text"]), there, els)
                elif tracker.is_exhausted(sig)[0]:
                    say(f"  [step {step}] ASKED FOR ANOTHER STEP{' without it in the list' if leave_out else ''}: {sig[:120]}")
                    instead = shortcuts.something_else(user_prompt, said_before, leave_out)
                else:
                    break
                asked = {**body, "messages": [body["messages"][0], {"role": "user", "content": with_picture(instead + (" /no_think" if no_think else ""), jpg)}]}
                t0 = time.time()
                h_status, h_resp = while_checking(lambda b=asked: services.chat(b), check)
                llm_s = round(llm_s + time.time() - t0, 2)
                other = parse_reply(response_text(h_resp)) if h_status == 200 and isinstance(h_resp, dict) else None
                if other and other.get("actions"):
                    reply, raw_content, usage = other, response_text(h_resp), response_usage(h_resp)
                    said_before = shortcuts.as_meant(other["actions"])
                    shortcuts.remember(replies_at, curr_fp, said_before, step)
                    batch, sig = planned(said_before)
            if short and shortcuts.in_sight(batch, els):  # it means another one further on
                batch = [{**batch[0], "text": None}]
                sig = batch_signature(batch, els)
            answer = (reply.get("thought") or "")[:LONGEST_ANSWER]  # whole: with "done" it is what the user gets
            thought = answer[:180]
            thoughts.append(thought)
            show.answered(raw_content, thought, batch, llm_s)
            now.update(raw_llm=raw_content, thought=thought, actions=batch)
            now["timings"]["llm_ms"] = int(llm_s * 1000)
            hand_from = time.time()
            finished = False
            step_results: list[dict] = []
            obs_now, els_now = obs, els  # the last look, newer than `els` once a shortcut has looked again

            def look() -> tuple[dict, list[dict]]:
                nonlocal obs_now, els_now
                if short:
                    shortcuts.wait_until_still(services.peek)
                try:
                    got = services.observe()
                except RuntimeError:  # one failed look in the middle of a step: the one before it still counts
                    return obs_now, els_now
                if window:
                    got = page_buttons_only(got, goal)
                obs_now, els_now = got, select_and_format_scene(got, prev_obs=None)[0]
                return obs_now, els_now

            def act(r: dict) -> dict:
                r = shortcuts.only_in_its_place(r)
                if shortcuts.asks_for_checkout(goal):
                    r = {**r, "task_asks_checkout": True}
                return services.act(r)

            exhausted, ex_reason = tracker.is_exhausted(sig)
            if exhausted:
                tracker.record_blocked(sig, ex_reason)
                last = f"Blocked repeated failed approach ({sig}): {ex_reason}"
                history.append(f"BLOCKED {sig}")
                show.note(last)
                now["results"].append({"action": "blocked", "target": sig, "status": "Blocked", "detail": last})
                actions_log.append({"step": step, "action": "blocked", "target": sig, "detail": last})
                say(f"  [step {step}] BLOCKED: {last}")
                abort_msg = tracker.should_abort()
                if abort_msg:
                    final_status = "stuck"
                    actions_log.append({"step": step, "action": "abort", "detail": abort_msg})
                    say(f"  [step {step}] ABORT: {abort_msg}")
                    finished = True
                batch = []

            for b_idx, item in enumerate(batch):
                if check:
                    check()
                act_kind = item.get("action")
                if act_kind == "done" and short and step < max_steps:
                    t0 = time.time()
                    fault = while_checking(lambda: second.fault(goal, history, answer, formatted), check)
                    llm_s = round(llm_s + time.time() - t0, 2)
                    if fault:
                        last = second_look.told(fault)
                        show.did(b_idx, "Rejected", f"second look: {fault}", 0)
                        now["results"].append({"action": "second_look", "status": "NotYet", "detail": fault})
                        actions_log.append({"step": step, "action": "second_look", "thought": answer, "detail": fault, "llm_s": llm_s})
                        say(f"  [step {step}] SECOND LOOK: {fault}")
                        break
                if act_kind in ("done", "give_up"):
                    final_status = act_kind
                    show.did(b_idx, "Done", "", 0)
                    now["results"].append({"action": act_kind, "status": act_kind, "detail": answer})
                    actions_log.append({"step": step, "action": act_kind, "thought": answer, "llm_s": llm_s if b_idx == 0 else 0.0})
                    say(f"  [step {step}] {act_kind.upper()}: {answer}")
                    finished = True
                    break

                req: dict = {"do": act_kind, "timeout_ms": 3000}
                if window:
                    req["window"] = window
                n = item.get("element")
                el = None
                if isinstance(n, int) and 1 <= n <= len(els):
                    el = els[n - 1]
                    if act_kind == "select":
                        el = shortcuts.dropdown_for(el, els)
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
                elif act_kind in ("click", "double_click", "right_click", "hover", "drag", "select"):
                    last = f"element {n!r} not in list"
                    now["results"].append({"action": act_kind, "status": "Error", "detail": last})
                    show.did(b_idx, "Rejected", last, 0)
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
                        now["results"].append({"action": act_kind, "status": "Error", "detail": last})
                        break

                if act_kind == "type":
                    req["text"] = item.get("text") or ""
                    req["replace"] = "target" in req  # a named field: its old text is replaced
                    req["expect"] = "change"
                elif act_kind == "key":
                    req["keys"] = item.get("keys") or ""
                elif act_kind == "scroll":
                    req["scroll"] = item.get("amount") or -5
                elif act_kind == "select":
                    req["do"] = "click"
                if short and req["do"] == "click":
                    req["timeout_ms"] = shortcuts.CLICK_WAIT_MS

                sent_at = time.time()
                show.doing(b_idx)
                refused = item.get("_refuse") or own_window_x(el, obs, goal) if window and act_kind in ("click", "double_click") else None
                if not refused and before_act:
                    refused = before_act("click" if act_kind == "select" else act_kind, el, els)
                if refused:
                    res = {"status": "Rejected", "detail": refused}
                else:
                    def again(first: dict, req: dict = req, el: dict | None = el) -> dict:
                        return act_where_it_stands(lambda: look()[0], act, req, first, el, els)
                    if short:
                        res = shortcuts.perform(act_kind, item, el, req, look, act, els, els_now, again,
                                                (lambda o, now: before_act("click", o, now)) if before_act else None)
                    else:
                        res = act(req)
                        if el and res.get("status") in ("Stale", "TargetLost"):
                            res = again(res)
                res = res if isinstance(res, dict) else {"status": "Error", "detail": str(res)}
                st = res.get("status", "Error")
                detail = (res.get("detail") or "")[:180] + shortcuts.advice(act_kind, el, res, short)
                target_lbl = (el.get("label") if el else None) or req.get("keys") or req.get("text") or ""
                tracker.record(act_kind, target_lbl, st, (el or {}).get("role", ""))
                step_results.append({"action": act_kind, "target": target_lbl, "status": st, "detail": detail})
                now["results"].append({**step_results[-1], "point": res.get("point"), "bypassed_gate": res.get("bypassed_gate"), "approval_id": res.get("approval_id")})
                last = f"{st}: {detail}"
                show.did(b_idx, st, detail, time.time() - sent_at)
                if res.get("bypassed_gate"):
                    last += f" [auto-approved: {res['bypassed_gate']}]"
                history.append(shortcuts.told(act_kind, target_lbl, item, st, detail) if short else f"{act_kind} {target_lbl!r} -> {st}")
                actions_log.append({
                    "step": step,
                    "batch_idx": b_idx,
                    "action": act_kind,
                    "target": target_lbl,
                    "keys": req.get("keys"),
                    "text": req.get("text"),
                    **({"scroll": req["scroll"], "to_text": item.get("text")} if act_kind == "scroll" else {}),
                    "status": st,
                    "detail": detail,
                    "bypassed_gate": res.get("bypassed_gate"),
                    "llm_s": llm_s if b_idx == 0 else 0.0,
                    "thought": thought if b_idx == 0 else None,
                    "look_s": look_s if b_idx == 0 else 0.0,
                    "tokens": usage if b_idx == 0 else {},
                    "act_s": round(time.time() - sent_at, 2),
                })
                say(f"  [step {step}.{b_idx}] {act_kind} {target_lbl!r} -> {st}")
                # Words typed where the caret stands: "nothing changed" was wrong where it was looked at (E132), and the Enter or Tab after them was lost
                if st != "Done" and not (points and st == "NoEffect" and act_kind == "type" and not el):
                    break
            if sig and not finished and not exhausted:
                tracker.begin_step_result(sig, step_results, curr_fp)
                abort_msg = tracker.should_abort()
                if abort_msg:
                    final_status = "stuck"
                    actions_log.append({"step": step, "action": "abort", "detail": abort_msg})
                    say(f"  [step {step}] ABORT: {abort_msg}")
                    finished = True
            step_over()
            if finished:
                break
    finally:
        step_over()
        show.finished(getattr(sys.exc_info()[0], "status", "error") if sys.exc_info()[0] else final_status)
        services.close()

    return {"goal": goal, "gate_mode": gate_mode, "status": final_status, "actions": actions_log}


_MAY_CLOSE = re.compile(r"\b(close|quit|exit|minimi[sz]e|maximi[sz]e)\b", re.I)


def own_window_x(el: dict | None, obs: dict, goal: str) -> str | None:
    """Why not to click `el`, if it is the X of the very window the run works in. Three runs on three sites ended that way:
    the X was taken for that of a pop-up, or it had no name (E120). `obs` must be a look at that window alone."""
    if not el or not obs.get("frame_width") or _MAY_CLOSE.search(goal):
        return None
    b = el["bounds"]
    x, y = b["x"] + b["width"] / 2, b["y"] + b["height"] / 2
    # The X of a browser's only tab closes the window too, and so did a sign without a name up there
    in_tab_row = y <= 40 and b["width"] <= 60 and re.sub(r"\W", "", el.get("label") or "").lower() in ("x", "close", "")
    # Minimise and maximise stand left of the X; "Minus" was clicked for the amount of an article, and the window was gone (E124)
    if not in_tab_row and (x < obs["frame_width"] - 150 or y > 34 or b["width"] > 60):
        return None
    return "that is a button of the window you work in (close, minimise), not of the page. A pop-up or panel has its own X inside the page"


def page_buttons_only(obs: dict, goal: str) -> dict:
    """The look without what must not be clicked anyway: the buttons of the window itself, and signs of the browser without a name.
    What is not in the list cannot be taken for a button of the page (E126)."""
    if not isinstance(obs.get("elements"), list):
        return obs
    els = [e for e in obs["elements"] if not e.get("bounds") or not own_window_x(e, obs, goal)]
    return {**obs, "elements": shortcuts.without_browser_signs(els, goal)}


def main() -> None:
    ap = argparse.ArgumentParser(description="Standalone AgentDigitalSight autonomous runner")
    ap.add_argument("--goal", required=True, help="Plain-English goal to accomplish")
    ap.add_argument(
        "--model",
        default="google/gemma-4-e4b",
        help="Local model key (LM Studio), or provider:model for the cloud, e.g. "
        "openrouter:google/gemini-2.5-flash (key from OPENROUTER_API_KEY)",
    )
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

    try:
        resolve(args.model, args.llm)[0].check_ready()
    except ProviderConfigError as exc:
        raise SystemExit(f"sight-agent: {exc}") from None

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
