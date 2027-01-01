"""Moves the program finishes by itself, so that the model is asked less often (E119; `SIGHT_SHORTCUTS=off` turns them off).

- `select`: opens a dropdown and clicks the option of that name.
- `scroll` with a text: scrolls on until that text is on the screen or the page ends.
- A control that moved in the middle of several steps is found again by its name, if only one has it.

Every press still goes through the hand (`act`) and its gates. What cannot be told for certain goes back to the model.
"""
from __future__ import annotations

import json
import os
import re
import time

PROMPT = (
    "\n\nFewer turns (each turn costs seconds):\n"
    '- "select": choose from a Dropdown in ONE action: "element" is the Dropdown, "text" the exact option. It opens the list and clicks '
    "the option. Use it instead of clicking the Dropdown, also in the middle of a batch.\n"
    '- "scroll" with "text": scrolls on by itself until that text is on the screen (a label or heading you expect further down, '
    'e.g. "Submit"), or the page ends. Use it whenever you look for something that is not on the screen.\n'
    "- When all fields of a form are filled by this batch, put the click on its button (Calculate, Search, Submit) at the end of the same batch. "
    "The batch stops by itself if a step before it fails.\n"
    '- A box that asks you to confirm what the goal wants ("Press OK to proceed"): click its OK. "esc" there means Cancel, and nothing is sent.\n'
    '- If the page says that what you need cannot be had (out of stock, sold out, closed), reply "done" and report exactly that.\n'
    '- Never click a text box before typing: "type" does that. Do every step you can already see in this one reply, not only the first.\n'
    "Example, a form with a name box [4], a Dropdown [6] and a button [9], all in one reply:\n"
    '{"thought": "Fill the form and send it.", "actions": [{"action": "type", "element": 4, "text": "Ann Lee"}, '
    '{"action": "select", "element": 6, "text": "Canada"}, {"action": "click", "element": 9}]}\n'
    'Example, the button is further down: {"thought": "Look for the button.", "actions": [{"action": "scroll", "text": "Submit", "amount": -5}]}'
)
MAX_SCROLLS = 20
SEARCH_NOTCHES = 4  # one notch moves a page by 102 px. 10 at once flew past a form, 5 past what an advert left free of the page (E128)
SCREEN_NOTCHES = 7
CLICK_WAIT_MS = 1800  # of 657 clicks that worked, about 1 in 50 took longer than 1.8 s in all (E119)


def on() -> bool:
    return os.environ.get("SIGHT_SHORTCUTS", "").strip().lower() not in ("off", "0", "false")


def with_select(schema: dict) -> dict:
    """The reply format with `select` among the actions."""
    acts = schema["properties"]["actions"]
    item = acts["items"]
    action = {**item["properties"]["action"], "enum": [*item["properties"]["action"]["enum"], "select"]}
    item = {**item, "properties": {**item["properties"], "action": action}}
    return {**schema, "properties": {**schema["properties"], "actions": {**acts, "items": item}}}


KEYS_AFTER_TYPING = ("enter", "return", "tab")
MOST_NOTCHES = 30  # Gemma wrote -5000000000000000: the reply format lets it add zeros until it runs out (E134)


def as_meant(actions: list) -> list:
    """The batch as its writer meant it (E134). "type" with "keys": "enter" is two steps, text and then the key; the key was
    dropped, and a to-do list or a search box waited for it for the whole run. Amounts are held to what a screen can scroll."""
    out: list = []
    for item in actions:
        if not isinstance(item, dict):
            out.append(item)
            continue
        kind, keys = item.get("action"), str(item.get("keys") or "").strip().lower()
        if kind == "scroll" and isinstance(item.get("amount"), (int, float)):
            item = {**item, "amount": int(max(-MOST_NOTCHES, min(MOST_NOTCHES, item["amount"])))}
        if kind == "key" and not keys and item.get("text"):  # the key's name stood in the wrong field
            item = {**item, "keys": str(item["text"]).strip(), "text": None}
        if kind != "type" or keys not in KEYS_AFTER_TYPING:
            out.append(item)
            continue
        if item.get("text"):  # without a text only the key is meant; typing nothing would empty the field
            out.append({**item, "keys": None})
        out.append({"action": "key", "element": None, "to_element": None, "text": None, "keys": "enter" if keys == "return" else keys, "amount": None})
    return out


_PRESSED = re.compile(r"\b(submit|send|save|add|buy|order|pay|delete|remove|checkout|check out|confirm|accept|log ?in|sign ?(in|up)|ok|close|cancel)\b", re.I)


def into_the_box(actions: list, els: list[dict]) -> list:
    """A click on a box and then text without a place are one step: text for that box (E140). As two, the click on a box that had the caret
    already "did nothing", the rest was not sent, and the text was lost: in 54 of about 110 such replies, on more than ten sites, Mistral's
    among them. What got through was written behind the old text ("CarrotCauliflower")."""
    out: list = []
    for item in actions:
        before = out[-1] if out and isinstance(out[-1], dict) else {}
        n = before.get("element")
        if isinstance(item, dict) and item.get("action") == "type" and item.get("text") and before.get("action") == "click" and item.get("element") in (None, n):
            el = els[n - 1] if isinstance(n, int) and 1 <= n <= len(els) else {}
            if el.get("role") in ("TextBox", "Button", "TextLabel", "Place") and not _PRESSED.search(el.get("label") or "") and not before.get("_refuse"):
                out[-1] = {**item, "element": n}
                continue
        out.append(item)
    return out


def in_sight(actions: list, els: list[dict]) -> int:
    """The number of what a reply wants to scroll to although it is on the screen, or 0. Gemma did that 213 times in 68 runs: it sees the
    caption "Width", looks for its box further down, and hears that nothing was scrolled (E140)."""
    first = actions[0] if len(actions) == 1 and isinstance(actions[0], dict) else {}
    if first.get("action") != "scroll" or not first.get("text"):
        return 0
    label = _shows(str(first["text"]), els)
    return next((i for i, e in enumerate(els, 1) if e.get("label") == label and not e.get("_synthetic")), 0) if label else 0


def box_of(n: int, els: list[dict]) -> int:
    """The number of the box that the caption `n` stands beside or over, or 0."""
    c = els[n - 1]["bounds"]
    right, low, mid = c["x"] + c["width"], c["y"] + c["height"], c["y"] + c["height"] / 2
    near = []
    for i, e in enumerate(els, 1):
        b = e["bounds"]
        role = "Button" if e.get("role") == "Icon" and re.fullmatch(r"\W*\d[\d.,]*\W*", e.get("label") or "") else e.get("role")  # a small number box
        if i == n or e.get("_synthetic") or role not in ("TextBox", "Dropdown", "Button") or b["width"] < 30 or not 14 <= b["height"] <= (240 if role == "TextBox" else 90):
            continue
        if role == "Button" and re.search(r"[^\W\d_]{3}", e.get("label") or ""):
            continue  # a button with words on it is no box
        if b["y"] <= mid <= b["y"] + b["height"] and -6 <= b["x"] - right <= 260:
            near.append((b["x"] - right, i))
        elif -4 <= b["y"] - low <= 40 and b["x"] - 20 <= c["x"] <= b["x"] + b["width"]:
            near.append((b["y"] - low + 20, i))
    return min(near)[1] if near else 0


def already_there(prompt: str, text: str, n: int, els: list[dict]) -> str:
    """The request again, for a model that wants to scroll to what it has in front of it."""
    box = 0 if els[n - 1].get("role") == "TextBox" else box_of(n, els)
    return prompt + (f"\n\nNo scrolling is needed: [{n}] {els[n - 1]['label'][:80]!r} is on the screen now. "
                     + (f'The box that belongs to it is [{box}]: use "type" with element {box} to fill it. ' if box else "")
                     + f'Use what is on the screen. Only if you mean another {text[:60]!r} further down, use "scroll" with "amount" and no text.')


def box_in_front(obs: dict, els: list[dict]) -> str:
    """What a box in front of a dimmed page says. It is gone once it was answered, and a model that was asked to report its words looked
    for them for 15 steps (E140)."""
    ids = {r["id"] for r in obs.get("regions") or [] if r.get("dims_page")}
    words: list[str] = []
    for e in els:
        label = " ".join((e.get("label") or "").split())
        if e.get("region") in ids and e.get("role") != "Icon" and len(_plain(label)) > 2 and not any(label in w for w in words):
            words = [w for w in words if w not in label] + [label]
    return " / ".join(words)[:200]


def says_the_same(actions: list, before: list | None) -> bool:
    """Whether a reply is the last one over again. Not "done" (said twice after a second look) nor scrolling on without a goal."""
    kinds = {a.get("action") for a in actions if isinstance(a, dict) and not (a.get("action") == "scroll" and not a.get("text"))}
    return bool(actions) and actions == before and bool(kinds - {"done", "give_up"})


def _at(screen: str, actions: list) -> str:
    return screen + json.dumps(actions, sort_keys=True)


def remember(replies: dict[str, int], screen: str, actions: list, step: int) -> None:
    if says_the_same(actions, actions):  # only what counts as a repeat at all
        replies[_at(screen, actions)] = step


def been_here(replies: dict[str, int], screen: str, actions: list) -> int:
    """The step that gave this very reply on this very screen, or 0. A reply that led back to where it was given leads there again:
    Submit, scroll, scroll, Submit. 53 of 194 runs of Gemma 4 12B had such a circle longer than one step (E136)."""
    return replies.get(_at(screen, actions), 0) if says_the_same(actions, actions) else 0


def something_else(prompt: str, actions: list, leave_out: bool = False) -> str:
    """The request again, for a model that asked for a step which is refused by now. The list of failures in the middle of the request
    says so too, and was passed over: of 24 such moments Gemma 4 12B asked for the same step again in 20, with these words at the end
    in 10 (E137). `leave_out` also takes the control out of the list, for when that did not help either."""
    first = actions[0] if len(actions) == 1 and isinstance(actions[0], dict) else {}
    kind, n, text = first.get("action"), first.get("element"), str(first.get("text") or "").strip()
    if kind == "scroll" and text:
        return prompt + (f'\n\n"{text}" was looked for on this page before and did not show. Do not scroll for it again. '
                         "Use what is on the screen now, or go to another page.")
    if kind in ("click", "double_click") and isinstance(n, int):
        if leave_out:
            prompt = re.sub(rf"^[ \t]*\[{n}\] .*\n?", "", prompt, flags=re.M)
            return prompt + ("\n\nWhat you wanted to click was clicked before and is not in the list any more. It may have worked: go on with the "
                             "next part of the goal. Otherwise use another element.")
        return prompt + (f"\n\n[{n}] was clicked before and cannot be used now. If it is a box that holds a value, a click shows nothing: "
                         f'use "type" with element {n} and the text. If it was a button, it may have worked: go on with the next part of '
                         "the goal. Otherwise use another element.")
    return prompt + "\n\nThese steps were done before and did not help; they are refused now. Do something else."


def perform(kind: str, item: dict, el: dict | None, req: dict, look, act, els: list[dict], els_now: list[dict], again=None, refuse=None) -> dict:
    """One step of a reply with the shortcuts on, for the agent and Cue alike. `els` is the list the model saw, `els_now` the last look;
    `again(answer)` may send the step once more where it stands (E116)."""
    if kind == "select" and el:
        return select(look, act, el, req, item.get("text") or "", els_now, refuse)
    if kind == "scroll" and item.get("text"):
        return scroll_to(look, act, req, item["text"], els_now)
    res = act(req)
    if kind == "scroll" and res.get("status") == "Done" and abs(req.get("scroll") or 0) > SCREEN_NOTCHES:
        res = {**res, "detail": f"{res.get('detail') or ''}; this was more than one screen, what lies between was not seen (5 is one screen)"}
    lost = ("Stale", "TargetLost")
    if el and res.get("status") in lost and again:
        res = again(res)
    if el and res.get("status") in lost:
        obs, now = look()
        moved = same_by_name(el, els, now)
        if moved:
            res = act({**req, "target": target_of(moved, obs)})
    return res


STILL_LIMIT_S = 1.5
STILL_SHARE = 0.04  # an advert or a caret may go on moving


def still_path(session: str, rev: dict | None) -> str:
    """The eye's quick look: where pixels changed, without reading the screen again; 304 when none did."""
    since = f"&if_sequence={rev['sequence']}&if_epoch={rev['epoch']}" if rev else ""
    return f"/sessions/{session}/observe?tier=0{since}"


_ADDS = re.compile(r"\badd(ed)? to (the |your |my )?(cart|basket|bag|trolley)\b", re.I)
_SENDS = re.compile(r"\b(submit|send|save|register|sign ?up|subscribe|apply|update)\b", re.I)


def advice(kind: str, el: dict | None, res: dict, short: bool = True) -> str:
    """What to add to the hand's answer so that the model does not repeat what cannot help (E125)."""
    status = res.get("status")
    if status == "NeedsUser":
        return (". Only a person can allow this. Do not try to get there another way (address, key, another button). "
                'Do what else the goal asks for, then "give_up" and report what you found and what is left for the person')
    if short and kind == "click" and _ADDS.search((el or {}).get("label") or "") and (status == "NoEffect" or status == "Done" and res.get("target_only")):
        return (". It may have been added all the same: many shops are slow to show it. Do not press it again before you have looked "
                "at the number on the cart or into the cart")
    if short and kind == "click" and _SENDS.search((el or {}).get("label") or "") and (status == "NoEffect" or status == "Done" and res.get("target_only")):
        return (". It may have worked: a site often puts its message at the top of the page, out of view. "
                'Before you press it again, use "key" "ctrl+home" and look for a new message there')
    return ""


_TO_CHECKOUT = re.compile(r"\b(proceed|continue|go|move|get)\b.{0,20}\bto\b.{0,40}(\bcheck-?out\b|\blists? the order\b|\border (page|summary|overview|review)\b)"
                          r"|\b(press|click|open|start)\b.{0,20}\bcheck-?out\b", re.I)
_NOT_ASKED = re.compile(r"\b(not|never|no|without|before|except|until|instead|avoid|stop|nothing)\b|n['\u2019]t\b", re.I)


def asks_for_checkout(goal: str) -> bool:
    """Whether the person's task says to go on to the checkout page (Nick, 12-31: "Proceed to checkout" may be pressed then). In doubt no:
    the hand asks a person as before. Buying and paying are gated whatever this says."""
    parts = re.split(r"[.;:!?,\n]|\bbut\b|\bthen\b", goal)
    return any(_TO_CHECKOUT.search(p) and not _NOT_ASKED.search(p) for p in parts) and not any(
        _TO_CHECKOUT.search(p) and _NOT_ASKED.search(p) for p in parts)


_WINDOW_HAS_IT_TOO = re.compile(r"\W*(x|\u00d7|close|menu|minimi[sz]e|maximi[sz]e|restore)\W*", re.I)


def only_in_its_place(req: dict) -> dict:
    """A "Close" or "Menu" counts only where the model saw it. The hand looks a name up again on the whole screen when it is gone from its
    place: a shop's message had faded, the one "Close" left was that of the tab, and the window was gone (two sites, E130). With this it
    says that the target is lost, and the model looks again."""
    target = req.get("target") or {}
    if not target.get("bounds") or not _WINDOW_HAS_IT_TOO.fullmatch(target.get("label") or ""):
        return req
    return {**req, "target": {**target, "in_place": True}}


def may_slide(history: list[str]) -> bool:
    """Whether the last step can have set the page moving. Typing into a box does not, nor does what had no effect."""
    return bool(history) and not history[-1].startswith("type ") and "-> Done" in history[-1]


def wait_until_still(peek, limit: float = STILL_LIMIT_S, pause: float = 0.08) -> int:
    """After a step: wait while most of the picture still moves (a page that slides or opens). What was read off a sliding page
    was not there any more when it was clicked (E123). `peek(revision)` gives (status, observation); returns the number of looks."""
    end, rev, looks = time.monotonic() + limit, None, 0
    while time.monotonic() < end:
        status, obs = peek(rev)
        looks += 1
        if status != 200 or not isinstance(obs, dict) or "revision" not in obs:
            return looks  # 304: nothing moved. Anything else is for the full look to report
        size = (obs.get("frame_width") or 0) * (obs.get("frame_height") or 0)
        moved = sum(b["width"] * b["height"] for b in obs.get("dirty_regions") or [])
        if rev and moved <= STILL_SHARE * size:
            return looks
        rev = obs["revision"]
        time.sleep(pause)
    return looks


def _plain(text: str | None) -> str:
    return re.sub(r"[^\w.+-]+", " ", (text or "").lower()).strip()


def _inside(e: dict, box: dict) -> bool:
    b = e["bounds"]
    x, y = b["x"] + b["width"] / 2, b["y"] + b["height"] / 2
    return box["x"] <= x <= box["x"] + box["width"] and box["y"] <= y <= box["y"] + box["height"]


def target_of(el: dict, obs: dict) -> dict:
    rev = {"epoch": obs["revision"]["epoch"], "sequence": obs["revision"]["sequence"]}
    if el.get("_synthetic"):
        return {"bounds": el["bounds"], "rev": rev}
    return {"id": el["id"], "label": el["label"], "role": el["role"], "bounds": el["bounds"], "region": el.get("region"), "rev": rev}


def same_by_name(el: dict, before: list[dict], now: list[dict]) -> dict | None:
    """The control `el` where it is now: same kind, same name, and the only one of that name both then and now."""
    if el.get("_synthetic") or not _plain(el.get("label")):
        return None

    def alike(els: list[dict]) -> list[dict]:
        return [e for e in els if e.get("role") == el.get("role") and e.get("label") == el.get("label")]
    then, there = alike(before), alike(now)
    return there[0] if len(then) == 1 and len(there) == 1 else None


def dropdown_for(el: dict, els: list[dict]) -> dict:
    """The dropdown meant when its caption was named instead: the nearest one right below it or beside it in its row."""
    if el.get("role") != "TextLabel":
        return el
    a, near = el["bounds"], []
    for e in els:
        b = e["bounds"]
        if e.get("role") != "Dropdown":
            continue
        below, beside = b["y"] - (a["y"] + a["height"]), b["x"] - (a["x"] + a["width"])
        if -5 <= below <= 60 and b["x"] < a["x"] + a["width"] and a["x"] < b["x"] + b["width"]:
            near.append((below, id(e), e))
        elif -5 <= beside <= 200 and abs(b["y"] + b["height"] / 2 - a["y"] - a["height"] / 2) <= 15:
            near.append((beside, id(e), e))
    return min(near)[2] if near else el


def select(look, act, dropdown: dict, req: dict, option: str, before: list[dict], refuse=None) -> dict:
    """`look()` gives (observation, elements), `act(req)` the hand's answer; `req` is the click on the dropdown.
    `refuse(option element, elements)` may return a reason not to click it."""
    wanted = _plain(option)
    if not wanted:
        return {"status": "Error", "detail": "select needs the option in \"text\""}
    if _plain(dropdown.get("label")) == wanted:
        return {"status": "Done", "detail": f"{option!r} was chosen already"}
    res = act(req)
    if res.get("status") != "Done":
        return res
    obs, els = look()
    old = {(e.get("label"), round(e["bounds"]["x"]), round(e["bounds"]["y"])) for e in before}
    # New since the list opened, so that a word of the page behind it is not taken for the option
    new = [e for e in els if not e.get("_synthetic") and not _inside(e, dropdown["bounds"])
           and (e.get("label"), round(e["bounds"]["x"]), round(e["bounds"]["y"])) not in old]
    # The eye reads "Yes" as "Yes-" at times: such an end counts only if no option has exactly the name asked for
    fits = [e for e in new if _plain(e.get("label")) == wanted] or [e for e in new if _plain(e.get("label")).rstrip(" -.") == wanted]
    joined = any(f" {wanted} " in f" {_plain(e.get('label'))} " for e in new)
    if not fits and (joined or new and dropdown.get("role") == "Dropdown") and not _PRESSES.search(option):
        return _select_by_typing(look, act, dropdown, req, option)
    if len(fits) != 1:
        if not fits and dropdown.get("role") == "TextBox":
            return {"status": "NotSeen", "detail": f"no list with {option!r} opened: this looks like a text box, use \"type\" for it"}
        why = "is not among the options that show" if not fits else "is there more than once"
        return {"status": "NotSeen", "detail": f"the list was opened, but {option!r} {why}: look at the list and click the option, or scroll the list"}
    no = refuse(fits[0], els) if refuse else None
    if no:
        return {"status": "Rejected", "detail": no}
    res = act({**{k: v for k, v in req.items() if k != "target"}, "do": "click", "target": target_of(fits[0], obs)})
    return {**res, "detail": f"chose {fits[0]['label']!r}"} if res.get("status") == "Done" else res


# The hand's gated words (gates.rs): an option named so is clicked, where the hand asks a person, never chosen by its first letters
_PRESSES = re.compile(r"\b(send|resend|submit|delete|remove|trash|discard|buy|pay|purchase|checkout|confirm|publish|post|transfer|"
                      r"unsubscribe|accept|agree|allow|uninstall|reset|print|place order|don.?t save|do not save|close without saving)\b", re.I)


def _select_by_typing(look, act, dropdown: dict, req: dict, option: str) -> dict:
    """The list is open and the option cannot be told apart in it (the eye reads "0-1 2-4 5-9" as one thing, or it is further
    down): type its name and press Enter, as a person does, then read what the box shows (E127)."""
    rest = {k: v for k, v in req.items() if k not in ("target", "expect")}
    for step in ({"do": "type", "text": option}, {"do": "key", "keys": "enter"}):
        res = act({**rest, **step})
        if res.get("status") not in ("Done", "NoEffect"):
            return res
    b = dropdown["bounds"]
    shown = [e.get("label") or "" for e in look()[1] if _inside(e, b)]
    if any(_plain(s).rstrip(" -.") == _plain(option) for s in shown):
        return {"status": "Done", "detail": f"chose {option!r}, the box shows it now"}
    now = next((s for s in shown if s), "")
    return {"status": "NotSeen", "detail": f"the list was opened and {option!r} typed, but the box shows {now[:60]!r}: "
                                           "look at it, and choose with \"key\" \"down\" or \"up\" and \"enter\" if it is wrong"}


def told(kind: str, target: str, item: dict, status: str, detail: str = "") -> str:
    """One step for "Done so far". What was typed, chosen or looked for is part of it: without that a model filled the same
    boxes again and scrolled for the same words up and down (E127)."""
    text = " ".join(str(item.get("text") or "").split())
    if len(text) > 200:  # cut at 60 an address looked mistyped, and was "corrected" to the same one (E137)
        text = text[:200] + " ... (shortened here)"
    if kind == "type" and text:
        said = f"type {text!r} into {target!r}" if item.get("element") else f"type {text!r}"
    elif kind == "select":
        said = f"select {text!r} in {target!r}"
    elif kind == "scroll" and text:
        said = f"scroll to {text!r}"
        if "page ended" in detail:
            status += " (it is not further up)" if (item.get("amount") or -5) > 0 else " (it is not further down)"
    elif kind == "scroll":
        said = "scroll up" if (item.get("amount") or -5) > 0 else "scroll down"
    else:
        said = f"{kind} {target!r}"
    return f"{said} -> {status}"


def came_later(before: list[dict], now: list[dict], most: int = 4) -> str:
    """After "NoEffect": the words that stand on the page now and did not before. A slow shop says "Product added" two seconds
    after the click; told only that something had changed, a model added it again (E127)."""
    address, old = address_of(now), {_plain(e.get("label")) for e in before}
    new: list[str] = []
    for e in now:
        label = e.get("label") or ""
        if len(_plain(label)) >= 4 and _plain(label) not in old and not _in_browser_rows(e, address) and label not in new:
            new.append(label)
    if not new:
        return ""
    return (" New on the screen since then: " + ", ".join(repr(x[:60]) for x in new[:most])
            + ". If that is what the step was for, it worked: do not do it again")


_ADDRESS = re.compile(r"^(https?://)?[\w-]+(\.[\w-]+)*\.[a-z]{2,}(:\d+)?/\S*", re.I)
_BARE_ADDRESS = re.compile(r"^(www\.)?[\w-]{2,}(\.[\w-]+)*\.[a-z]{2,}$", re.I)


def address_of(els: list[dict]) -> dict | None:
    """What stands in the browser's address bar, if the list shows one: the topmost address, in the upper part of the window."""
    def topmost(form: re.Pattern, down_to: int) -> dict | None:
        return min((e for e in els if e["bounds"]["y"] <= down_to and form.match((e.get("label") or "").strip())), key=lambda e: e["bounds"]["y"], default=None)
    return topmost(_ADDRESS, 110) or topmost(_BARE_ADDRESS, 75)  # the first page of a site shows its name alone (bstackdemo.com)


def _in_browser_rows(e: dict, address: dict | None) -> bool:
    """In the row of the address or above it (the tabs), so of the browser and not of the page."""
    if not address or e.get("_synthetic"):
        return False
    a, b = address["bounds"], e["bounds"]
    return b["y"] + b["height"] / 2 <= a["y"] + a["height"] + 4


_BROWSER_USED = re.compile(r"\W*(back|forward|refresh|reload|new tab)\W*", re.I)
_ABOUT_BROWSER = re.compile(r"\b(browser|firefox|chrome|edge|tabs?|bookmarks?|extensions?|add-?ons?|downloads?|history|windows?|close|minimi[sz]e|maximi[sz]e)\b", re.I)


def without_browser_signs(els: list[dict], goal: str = "") -> list[dict]:
    """The list without the browser's own signs, but for back, forward, reload, the address and the titles of the tabs. Nameless ones
    first (E126), then all: Firefox's list of tabs was read "Ca" and taken for the cart, "Close" in it closed the only tab and with it
    the window; its "Menu" and "Close" were pressed for those of the page (E130). Kept when the goal is about the browser."""
    address = address_of(els)

    def of_no_use(e: dict) -> bool:
        label = (e.get("label") or "").strip()
        if e is address or not _in_browser_rows(e, address) or _BROWSER_USED.fullmatch(label):
            return False
        return not label or not _ABOUT_BROWSER.search(goal) and (e.get("role") == "Icon" or len(re.sub(r"\W", "", label)) <= 5)
    return [e for e in els if not of_no_use(e)]


def _shows(text: str, els: list[dict]) -> str | None:
    # After a search the address and the tab hold the words looked for, though the page does not show them yet (E126)
    address = address_of(els)
    wanted, els = _plain(text), [e for e in els if not _in_browser_rows(e, address)]
    return next((e["label"] for e in els if f" {wanted} " in f" {_plain(e.get('label'))} "), None) if wanted else None


def scroll_to(look, act, req: dict, text: str, els: list[dict]) -> dict:
    """Scrolls in the direction of `req` until `text` shows, in steps small enough that nothing is passed unseen. The page has ended
    when two looks after a scroll are the same. Not found: back to where it began, since a model left at the foot of a page was lost."""
    amount = req.get("scroll") or -5
    req = {**req, "scroll": max(-SEARCH_NOTCHES, min(SEARCH_NOTCHES, amount))}
    found = _shows(text, els)
    if found:
        return {"status": "Done", "detail": f"{found[:60]!r} is on the screen already, nothing was scrolled: "
                                                "use it now, or scroll with \"amount\" alone to go further"}

    def picture(now: list[dict]) -> list[tuple]:
        return [(e.get("label"), round(e["bounds"]["y"] / 8)) for e in now if e.get("label")]
    seen, still = picture(els), 0
    for n in range(1, MAX_SCROLLS + 1):
        res = act(req)
        if res.get("status") in ("Stale", "TargetLost") and "target" in req:
            req = {k: v for k, v in req.items() if k != "target"}  # what the pointer stood on has scrolled away
            res = act(req)
        if res.get("status") != "Done":
            return res
        _obs, now = look()
        found = _shows(text, now)
        if found:
            return {"status": "Done", "detail": f"scrolled {n} times, {found[:60]!r} is on the screen now"}
        still = still + 1 if picture(now) == seen else 0
        if still >= 2:
            break
        seen = picture(now)
    why = "the page ended" if still >= 2 else f"scrolled {n} times"
    back = act({**{k: v for k, v in req.items() if k != "target"}, "scroll": -req["scroll"] * (n - still)}) if n > still else {"status": "Done"}
    if back.get("status") not in ("Done", "NoEffect"):
        return back
    other = "up" if amount < 0 else "down"
    return {"status": "Done", "detail": f"{why} and {text!r} did not show; the page is back where it was. It may be further {other}, or have another name"}
