"""A plan of goals made before the first step (E88, Nick's idea of 2026-12-26).

The model is asked once for the whole way: for each step the goal, what should change on the screen, and how to
check it. Clicks are not planned: a page that was not opened yet cannot be known. The program checks what it can
itself (words on the screen, in the title, in the address) and moves on only when the check passes. What it cannot
check the model has to confirm. A goal that is not reached in time leads to a new plan from the screen as it is.
"""

from __future__ import annotations

import json
import re

KINDS = ("text", "title", "address", "look")

PLAN_SCHEMA = {
    "type": "object",
    "properties": {
        "steps": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "goal": {"type": "string"},
                    "change": {"type": "string"},
                    "check": {"type": "string", "enum": list(KINDS)},
                    "value": {"type": "string"},
                },
                "required": ["goal", "change", "check", "value"],
                "additionalProperties": False,
            },
            "minItems": 1,
            "maxItems": 10,
        },
    },
    "required": ["steps"],
    "additionalProperties": False,
}

PLAN_SYSTEM = (
    "You plan a task that will be done in a web browser, before it is done. Give the whole way as a short list of steps, "
    "in order. A step is a goal that can be seen when it is reached, such as 'the cart holds 3 of them', not a single click: "
    "you do not know yet how the next pages look. Each thing the task asks for needs its own step; if two things are to be found, "
    "that is two steps. The last step is to report the answer, if the task asks for one.\n"
    "For each step give:\n"
    '- "goal": what is reached then, with the exact names and numbers of the task.\n'
    '- "change": what will look different on the screen.\n'
    '- "check": how a program can test it. "text": the words in "value" stand on the screen. "title": the title of the page '
    'has them. "address": the address of the page has them. "look": it can only be judged by looking; "value" says what to look at.\n'
    '- "value": the few words to look for. Use only words or numbers that the task itself gives or that are certain to be there. '
    'Never guess a number, a price or an address. If you are not sure, use "look".\n'
    'Reply with one JSON object: {"steps": [{"goal": "...", "change": "...", "check": "...", "value": "..."}]}'
)


def _plain(text: str) -> str:
    return " ".join(re.sub(r"[^a-z0-9.]+", " ", (text or "").lower()).split())


def _holds(where: str, value: str) -> bool:
    """`value` as whole words: "3" is not found in "13" or "3.50"."""
    want = _plain(value)
    return bool(want) and re.search(rf"(?<![a-z0-9.]){re.escape(want)}(?![a-z0-9]|\.\d)", _plain(where)) is not None


_SURE = {"cart", "basket", "shopping", "checkout", "search", "results", "the", "a", "of", "for", "and", "to", "in", "is"}


def _checked(step: dict, task: str) -> tuple[str, str]:
    """(check, value) without what the model made up: "born 1846", "Total: $20.00" and "A000141" were in its first plans, before any
    page was open. Words that are neither the task's nor sure leave the judging to the model; an invented number is dropped."""
    kind, value = step.get("check"), " ".join(str(step.get("value") or "").split())[:100]
    known = set(_plain(task).replace(".", " ").split())
    words = [w for w in _plain(value).replace(".", " ").split()]
    if any(re.search(r"\d", w) and w not in known for w in words) or _plain(value) in (*KINDS, "done"):
        return "look", ""
    if kind not in KINDS or not words or any(w not in known | _SURE for w in words) or all(w in _SURE for w in words) and kind == "text":
        return "look", value
    return str(kind), value


class Plan:
    REPLAN_AFTER = 6  # turns spent on one goal
    MAX_REPLANS = 2
    MAX_DONE_HELD = 2

    def __init__(self, task: str) -> None:
        self.task = task
        self.steps: list[dict] = []
        self.now = 0
        self.turns = 0  # spent on the current goal
        self.replans = 0
        self.reached: list[str] = []  # goals of earlier plans, too
        self.events: list[dict] = []  # for the log
        self._already = False  # the check passed before anything was done for this goal
        self._refused = False  # the goal was called reached although its check fails
        self._done_held = 0
        self.note = ""
        self.usage: list[tuple[float, str]] = []  # (seconds, raw reply) of each planning call

    # --- making a plan -------------------------------------------------------------------------

    def ask_text(self, screen: str) -> str:
        done = "".join(f"\n- {g}" for g in self.reached)
        late = self.steps[self.now]["goal"] if self.steps and self.now < len(self.steps) else ""
        return (f"Task: {self.task}\n"
                + (f"Reached so far:{done}\n" if done else "")
                + (f"This step of the old plan did not work: {late!r}. Plan the rest anew from this screen, by another way.\n" if late else "")
                + f"The screen now:\n{screen}")

    def take(self, reply: str) -> bool:
        """Use the plan in `reply`; without a usable one the old plan, or none, stays."""
        cleaned = re.sub(r"<think>.*?</think>", "", reply or "", flags=re.S)
        m = re.search(r"\{.*\}", cleaned, re.S)
        try:
            raw = json.loads(m[0])["steps"] if m else []
        except (ValueError, KeyError, TypeError):
            raw = []
        steps = [{"goal": " ".join(str(s["goal"]).split())[:160], "change": " ".join(str(s.get("change") or "").split())[:160],
                  **dict(zip(("check", "value"), _checked(s, self.task)))}
                 for s in raw if isinstance(s, dict) and s.get("goal")] if isinstance(raw, list) else []
        if not steps:
            self.events.append({"plan": "unusable"})
            return False
        self.steps, self.now = steps, 0
        self._begin()
        self.events.append({"plan": steps})
        return True

    def _begin(self) -> None:
        self.turns, self._already, self._refused = 0, False, False

    # --- following it --------------------------------------------------------------------------

    def _passes(self, step: dict, els: list[dict], title: str, address: str) -> bool | None:
        """None when only the model can tell."""
        if step["check"] == "look":
            return None
        if step["check"] == "title":
            return _holds(title, step["value"])
        if step["check"] == "address":
            want = re.sub(r"[^a-z0-9]", "", step["value"].lower())
            return bool(want) and want in re.sub(r"[^a-z0-9]", "", address.lower())
        return any(_holds(e.get("label") or "", step["value"]) for e in els)

    def _is_report(self, i: int) -> bool:
        return i == len(self.steps) - 1 and bool(re.search(r"\b(report|answer|tell|state|reply|write down)\b", self.steps[i]["goal"], re.I))

    def _tick(self, how: str) -> None:
        self.reached.append(self.steps[self.now]["goal"])
        self.events.append({"reached": self.steps[self.now]["goal"], "by": how, "turns": self.turns})
        self.now += 1
        self._begin()

    def look(self, els: list[dict], title: str, address: str) -> None:
        """Tick off what this screen proves. A check that passed before anything was done proves nothing."""
        self.note = ""
        while self.now < len(self.steps) and not self._is_report(self.now):
            passes = self._passes(self.steps[self.now], els, title, address)
            if self.turns == 0:
                self._already = bool(passes)
                break
            if not passes or self._already:
                break
            self._tick("check")
        self.seen = (els, title, address)

    def claimed(self) -> str:
        """The model says that the current goal is reached. Why this is not believed, or ""."""
        if self.now >= len(self.steps) or self._is_report(self.now):
            return ""
        step = self.steps[self.now]
        if self._passes(step, *self.seen) is False and not self._refused:
            self._refused = True
            self.events.append({"not_believed": step["goal"], "check": [step["check"], step["value"]]})
            return (f"you said that {step['goal']!r} is reached, but its check fails: {self._check_words(step)}. Look again at what your last "
                    "action did. If it is reached all the same, say so once more.")
        self._tick("word" if self._refused else "look")
        return ""

    def at(self, step: object) -> str:
        """The model says at which step (from 1) it is: those before it are claimed as reached. The first doubt, or ""."""
        if not isinstance(step, int) or isinstance(step, bool):
            return ""
        while self.now < min(step - 1, len(self.steps)) and not self._is_report(self.now):
            doubt = self.claimed()
            if doubt:
                return doubt
        return ""

    def spent(self) -> None:
        self.turns += 1

    def needs_new(self) -> bool:
        return (bool(self.steps) and self.now < len(self.steps) and not self._is_report(self.now)
                and self.turns >= self.REPLAN_AFTER and self.replans < self.MAX_REPLANS)

    def check_done(self) -> str | None:
        """"done" with goals still open is held, twice per task at most."""
        rest = [s["goal"] for i, s in enumerate(self.steps) if i >= self.now and not self._is_report(i)]
        if not rest or self._done_held >= self.MAX_DONE_HELD:
            return None
        self._done_held += 1
        self.events.append({"done_held": rest})
        return ("not done yet: these steps of your plan are not checked off: " + "; ".join(repr(g) for g in rest[:4])
                + ". Do them first. If this screen shows that they are reached, set plan_step to the step after them.")

    @staticmethod
    def _check_words(step: dict) -> str:
        return {"text": f"the words {step['value']!r} stand on the screen", "title": f"the page's title has {step['value']!r}",
                "address": f"the address has {step['value']!r}"}.get(step["check"], step["value"] or "look at the screen")

    def lines(self) -> str:
        """The plan for the prompt."""
        if not self.steps:
            return ""
        out = ["Your plan:"]
        for i, s in enumerate(self.steps):
            if i < self.now:
                out.append(f"  {i + 1}. [reached] {s['goal']}")
            elif i == self.now:
                out.append(f"  {i + 1}. [NOW] {s['goal']} (should change: {s['change'] or 'unknown'}; check: {self._check_words(s)})")
            else:
                out.append(f"  {i + 1}. [later] {s['goal']}")
        out.append('First compare this screen with the plan: set "plan_step" to the number of the first step that is not reached yet, and choose '
                   f"the action for that step. It was {min(self.now + 1, len(self.steps))} before your last action; go on to the next number as soon as a step is reached.")
        return "\n".join(out) + "\n"
