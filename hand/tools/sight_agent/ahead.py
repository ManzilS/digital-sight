"""Steps the model named in advance (E96, off by default). Numbers change from look to look, half of them, so a step says what to
press by its name and by what stands above it, and which words must have appeared before. The program finds it on the new screen and
does it without asking. Anything that does not fit ends the list, and the model is asked again with the screen as it is."""
import re

from progress import _key, _name, _real, box_of, owners

ASK = (
    '\n\nSteps ahead: also give "next", a list of up to 5 steps that follow your actions, as far as you can foresee them. They are done '
    "without asking you again, so each is checked first. Each step is "
    '{"when": one or two words exactly as they will stand on the screen by then and do not stand there now, no description, "action": "click", "type" or "key", "name": the exact words '
    'on the button or beside the field, "of": the product or row it belongs to or null, "text": what to type or null, "keys": the key or null}. '
    'Never put "done" there. Give an empty list when you do not know what will come: a wrong guess costs time.'
)
STEP = {
    "type": "object",
    "properties": {
        "when": {"type": "string"},
        "action": {"type": "string", "enum": ["click", "type", "key"]},
        "name": {"type": ["string", "null"]},
        "of": {"type": ["string", "null"]},
        "text": {"type": ["string", "null"]},
        "keys": {"type": ["string", "null"]},
    },
    "required": ["when", "action", "name", "of", "text", "keys"],
    "additionalProperties": False,
}
# not without a look by the model
_FINAL = re.compile(r"\b(pay|buy|order|purchase|delete|remove|confirm|publish|post|sign up|register|accept|agree)\b", re.I)

_REFUSED = re.compile(r"\b(error|invalid|failed|not found|no results|try again|went wrong|required)\b", re.I)


def with_next(schema: dict) -> dict:
    return {**schema, "properties": {**schema["properties"], "next": {"type": "array", "items": STEP, "maxItems": 5}},
            "required": [*schema["required"], "next"]}


def find(els: list[dict], name: str, of: str | None = None, action: str = "click") -> tuple[int | None, str]:
    """(number, "") of the one element meant, or (None, why not)."""
    want = _key(name)
    if len(want) < 2:
        return None, "no name"
    real = [(i, e) for i, e in enumerate(els, 1) if not e.get("_synthetic") and _key(_name(e))]
    hits = [i for i, e in real if _key(_name(e)) == want]
    if not hits and len(want) >= 5:
        hits = [i for i, e in real if want in _key(_name(e)) and len(_name(e)) <= len(name) + 12]
    if action == "type":
        hits = list(dict.fromkeys(box_of(els[i - 1], els) or i for i in hits))
        fields = [i for i in hits if els[i - 1].get("role") in ("TextBox", "Dropdown")]
        hits = fields or hits
    elif len(hits) > 1:  # a heading of the same words is not the button
        hits = [i for i in hits if els[i - 1].get("role") not in ("TextLabel", "TextBox")] or hits
    if of:
        above = owners(els)
        mine = [i for i in hits if _key(of) in _key(above.get(i, ""))]
        if above and any(i in above for i in hits):
            hits = mine
    if len(hits) == 1:
        return hits[0], ""
    return None, f"{len(hits)} of the name {name!r}" if hits else f"{name!r} is not here"


class Ahead:
    def __init__(self) -> None:
        self.steps: list[dict] = []
        self.saved = 0  # steps done without asking
        self.stopped: list[str] = []  # why a list ended
        self._screen = ""  # what was on the screen when the last step was chosen
        self._names: set[str] = set()
        self._address = ""
        self._els: list[dict] = []
        self._typed = False

    @staticmethod
    def _shown(els: list[dict], title: str, address: str) -> str:
        return " ".join([_key(_name(e)) for e in _real(els)] + [_key(title), _key(address)])

    def take(self, reply: dict, els: list[dict], title: str = "", address: str = "") -> None:
        """The list that came with a reply, and the screen it was made for."""
        self.steps = [s for s in reply.get("next") or [] if isinstance(s, dict) and s.get("action") in ("click", "type", "key")][:5]
        for s in self.steps:
            if s["action"] == "click" and s.get("text"):
                s["action"] = "type"  # "click" on "Days:" with the text "90"
        self._look(els, title, address)
        self._els = els
        self._typed = any(x.get("action") == "type" for x in (reply.get("actions") or [])[-1:])

    def _look(self, els: list[dict], title: str, address: str) -> None:
        self._screen, self._address = self._shown(els, title, address), address
        self._names = {_key(_name(e)) for e in _real(els) if e.get("role") != "TextBox"}

    def rest(self, batch: list[dict], last: str = "") -> None:
        """What is left of the model's own actions, cut off because the screen changed: the same things, by name."""
        above, more = owners(self._els), []
        sent = "sent with enter" in last or "by its address" in last or "button was clicked" in last
        for k, x in enumerate(batch):
            n = x.get("element")
            if k == 0 and sent and (x.get("action") == "key" and re.search(r"enter|return", x.get("keys") or "", re.I) or x.get("action") == "click"
                                    and isinstance(n, int) and 1 <= n <= len(self._els) and re.search(r"search|^\W*q?\W*$", _name(self._els[n - 1]), re.I)):
                continue  # the program sent the words already
            if x.get("action") not in ("click", "type", "key") or x["action"] != "key" and not (isinstance(n, int) and 1 <= n <= len(self._els)):
                break
            more.append({"when": "", "seen": True, "action": x["action"], "name": _name(self._els[n - 1]) if x["action"] != "key" else None,
                         "of": above.get(n), "text": x.get("text"), "keys": x.get("keys")})
        self.steps = more + self.steps

    def _drop(self, why: str) -> None:
        self.stopped.append(why)
        self.steps = []

    def following(self, els: list[dict], last: str, title: str = "", address: str = "") -> dict | None:
        """The next step as a reply of the model, if everything fits; None: ask the model."""
        if not self.steps:
            return None
        if any(_REFUSED.search(_name(e)) and _key(_name(e)) not in self._names for e in _real(els)):
            return self._drop("the page says that something is wrong")
        s, now = self.steps[0], self._shown(els, title, address)
        sign = _key(s.get("when") or "")
        if not last.startswith("Done") or "not clicked" in last:
            return self._drop(f"the step before: {last[:60]}")
        name = s.get("name") or ""
        # the step before worked: its sign is new, or the button is, or the page is another one, or what was typed was read back
        proof = (s.get("seen") or len(sign) >= 2 and sign in now and sign not in self._screen or self._typed
                 or name and _key(name) not in self._names or bool(address) and address != self._address)
        if not proof:
            return self._drop(f"no sign that the step before worked: {s.get('when')!r}")
        if _FINAL.search(f"{name} {s.get('keys') or ''}"):
            return self._drop(f"left to the model: {name!r}")
        act = {"action": s["action"], "element": None, "to_element": None, "text": s.get("text"), "keys": s.get("keys"), "amount": None}
        if s["action"] == "key":
            if not s.get("keys"):
                return self._drop("no key")
        else:
            if s["action"] == "type" and not s.get("text"):
                return self._drop("no text")
            act["element"], why = find(els, name, s.get("of"), s["action"])
            if not act["element"]:
                return self._drop(why)
        self.steps.pop(0)
        self.saved += 1
        self._look(els, title, address)
        self._typed = s["action"] == "type"
        return {"thought": "", "actions": [act]}
