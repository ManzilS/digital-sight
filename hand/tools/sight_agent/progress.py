"""What changed since the last action, in words a small model acts on.

The hand can only report "input sent" for a scroll, and a click's "Done" says that something moved,
not what. This compares the element lists before and after and says: the scroll moved nothing, this
label became that one, this message appeared, these controls are still untried. It uses only what
the eye saw, never the page.
"""
from __future__ import annotations

import difflib
import re

# Never suggested as "not tried yet".
_RISKY = re.compile(r"\b(delete|remove|pay|buy|checkout|check out|purchase|place order|unsubscribe|"
                    r"discard|erase|format|sign out|log out|reset)\b", re.I)
# "The cheapest nonstop": right only once the whole list was seen.
_COMPARE = re.compile(r"\b(cheapest|lowest|highest|earliest|latest|newest|oldest|largest|smallest|biggest|"
                      r"shortest|longest|fastest|most|least|best)\b", re.I)
# Controls that leave a screen without doing anything on it.
_LEAVE = re.compile(r"^\W*(go )?back\b|^\W*(close|return to\b.*)\W*$", re.I)
_USABLE = ("Button", "Icon", "TextBox", "Checkbox", "Radio", "Toggle", "Dropdown", "Tab", "Link")
_LOOKALIKE = str.maketrans({"o": "0", "l": "1", "i": "1", "|": "1", "s": "5"})


def _name(e: dict) -> str:
    return " ".join((e.get("label") or "").split())


def _key(text: str) -> str:
    """Letters and digits only, with the pairs the reader mixes up (O/0, l/1) made equal."""
    return re.sub(r"[^a-z0-9|]", "", text.lower()).translate(_LOOKALIKE)


def _real(els: list[dict]) -> list[dict]:
    return [e for e in els if _name(e) and not e.get("_synthetic")]


def _near(a: dict, b: dict, tol: float = 8.0) -> bool:
    p, q = a["bounds"], b["bounds"]
    return abs(p["x"] - q["x"]) <= tol and abs(p["y"] - q["y"]) <= tol


def _reads_same(a: str, b: str) -> bool:
    """The same text, allowing a misread letter but no other number ("Row 3" is not "Row 8")."""
    a, b = a.lower(), b.lower()
    if re.findall(r"\d+", a) != re.findall(r"\d+", b) and _key(a) != _key(b):
        return False
    return difflib.SequenceMatcher(None, _key(a), _key(b)).ratio() >= 0.8


def same_place_share(prev: list[dict], cur: list[dict]) -> float:
    """Share of the earlier labels still standing where they were. Labels that repeat are left
    out: a list that moved by one row still has a "Select" in every place."""
    prev, cur = _real(prev), _real(cur)
    if not prev or not cur:
        return 0.0
    names = [_name(p) for p in prev]
    once = [p for p in prev if names.count(_name(p)) == 1] or prev
    kept = sum(any(_near(p, c) and _reads_same(_name(p), _name(c)) for c in cur) for p in once)
    return kept / len(once)


def task_words(task: str, els: list[dict]) -> str:
    """Where the task's own words stand on screen, exactly. A small model asked for "Trailrunner 2"
    picked the button "Trailrunner"; of labels inside one another only the longest is named."""
    said = " " + re.sub(r"[^a-z0-9]+", " ", task.lower()) + " "
    hits: list[tuple[str, int, str]] = []
    for i, e in enumerate(els, 1):
        n = _name(e)
        key = re.sub(r"[^a-z0-9]+", " ", n.lower()).strip()
        if len(key) >= 5 and " " in key and not e.get("_synthetic") and f" {key} " in said:
            hits.append((key, i, n))
    if not hits or len(hits) > 6:
        return ""
    best = [h for h in hits if not any(h[0] != o[0] and h[0] in o[0] for o in hits)]
    return "Words of your task on this screen, exactly: " + ", ".join(f"[{i}] {n!r}" for _, i, n in best) + ".\n"


def table_rows(els: list[dict]) -> list[str]:
    """Each table row on screen as one line, without the words every row repeats ("Select")."""
    rows: dict[str, list[dict]] = {}
    for e in _real(els):
        if str(e.get("group") or "").startswith("table-row"):
            rows.setdefault(e["group"], []).append(e)
    if len(rows) < 3:
        return []
    names = [{_name(e) for e in r} for r in rows.values()]
    every = set.intersection(*names)
    out = []
    for r in sorted(rows.values(), key=lambda r: min(e["bounds"]["y"] for e in r)):
        cells = [_name(e) for e in sorted(r, key=lambda e: e["bounds"]["x"]) if _name(e) not in every]
        if len(cells) >= 2:
            out.append(", ".join(cells)[:140])
    return out


def label_changes(prev: list[dict], cur: list[dict]) -> list[tuple[str, str]]:
    """(before, after) for labels that changed in place: "Cart (1)" -> "Cart (2)"."""
    out = []
    for p in _real(prev):
        if any(_near(p, c) and _key(_name(c)) == _key(_name(p)) for c in _real(cur)):
            continue
        for c in _real(cur):
            a, b = _name(p), _name(c)
            moved_in = any(_near(c, q) and _key(_name(q)) == _key(b) for q in _real(prev))
            if (not moved_in and _near(p, c) and max(len(a), len(b)) <= 60
                    and p.get("role") != "TextLabel" and c.get("role") != "TextLabel"
                    # one read cut short ("ducts" for "All products") is not a change
                    and _key(a) not in _key(b) and _key(b) not in _key(a)):
                out.append((a, b))
                break
    return out


def new_messages(prev: list[dict], cur: list[dict]) -> list[str]:
    """Sentences that were not on screen before."""
    before = [_key(_name(e)) for e in _real(prev)]
    out = []
    for e in _real(cur):
        t = _name(e)
        k = _key(t)
        if e.get("role") not in ("TextLabel", "Dropdown") or len(t.split()) < 3 or len(t) > 160:
            continue
        if not any(k in b or b and difflib.SequenceMatcher(None, k, b).ratio() >= 0.8 for b in before):
            out.append(t)
    return out


class Progress:
    """Follows one task. Call `acted` after each action and `look` with each new element list."""

    STUCK_AFTER = 2  # actions in a row that changed nothing
    MAX_HOLDS = 2  # per task, in case the list is not what is being compared

    def __init__(self, task: str = "") -> None:
        self._compare = bool(_COMPARE.search(task))
        self._more_below = False
        self._holds = 0
        self._rows: list[str] = []  # table rows read on this page, also those scrolled away
        self._came: tuple[set[str], str] | None = None  # (dead ends of the screen before, label clicked)
        self._useful = False  # something worked on this screen
        self._prev: list[dict] | None = None
        self._acts: list[tuple[str, str, str, int]] = []  # since the last look
        self._idle = 0
        # (labels of a screen, labels used on it, labels that led from it to a dead end)
        self._tried: list[tuple[set[str], set[str], set[str]]] = []
        self._bottom_reached = False
        self._seen: dict[str, str] = {}  # value with digits -> the line it stood in

    def acted(self, action: str, label: str | None, status: str, amount: int | None = None) -> None:
        self._acts.append((action, label or "", status, amount or 0))
        if self._prev is not None and label and action in ("click", "double_click"):
            self._screen(self._prev)[1].add(_key(label))

    def hold(self, el: dict | None) -> str | None:
        """Why a click should wait: the task compares items, the list goes on below the window and
        the click picks a row of it. The note alone was ignored (flights `2026-12-22_1803` t3, t5)."""
        if not (el and self._compare and self._more_below and self._holds < self.MAX_HOLDS
                and str(el.get("group") or "").startswith("table-row")):
            return None
        self._holds += 1
        return ("not clicked: the list goes on below the window and the task needs all of it compared. "
                "Scroll down first, then choose.")

    def _screen(self, els: list[dict]) -> tuple[set[str], set[str], set[str]]:
        labels = {_key(_name(e)) for e in _real(els)}
        for known in self._tried:
            both = len(known[0] & labels)
            if both and both / len(known[0] | labels) >= 0.6:
                return known
        self._tried.append((labels, set(), set()))
        return self._tried[-1]

    def look(self, els: list[dict], window_bottom: float | None = None) -> tuple[str, str | None]:
        """(lines for the prompt, replacement for "Last result" or None)."""
        prev, acts = self._prev, self._acts
        self._prev, self._acts = els, []
        lines: list[str] = []
        last = None
        if prev is not None and acts:
            still = min(same_place_share(prev, els), same_place_share(els, prev))
            changes = label_changes(prev, els) if still >= 0.5 else []
            messages = new_messages(prev, els) if still >= 0.5 else []
            action, label, status, amount = acts[-1]
            if still < 0.5 and action != "scroll":
                self._bottom_reached = False
                self._rows = []
                self._useful = False
                came_by_click = action in ("click", "double_click") and label and not _LEAVE.search(label)
                self._came = (self._screen(prev)[2], label) if came_by_click else None
            elif still < 0.5:
                self._bottom_reached = False
            if action == "scroll" and status == "Done" and still >= 0.85:
                way = "up" if amount > 0 else "down"
                last = (f"NoEffect: nothing moved. This screen has nothing more to show {way}wards"
                        f"; scrolling again will not help.")
                self._bottom_reached = self._bottom_reached or way == "down"
                self._idle += 1
            elif status in ("NoEffect", "TargetLost", "Rejected") and not changes and not messages:
                self._idle += 1
            else:
                self._idle = 0
                self._useful = self._useful or (still >= 0.5 and action != "scroll")
            if changes:
                lines.append("Changed by your last action: "
                             + "; ".join(f"{a!r} is now {b!r}" for a, b in changes[:4]) + ".")
            if messages:
                lines.append("New text on screen: " + " | ".join(repr(m) for m in messages[:3])
                             + ". Read it before you act.")
        if self._idle >= self.STUCK_AFTER:
            rest = self.untried(els)
            leave = [(i, n) for i, n in rest if _LEAVE.search(n)]
            if self._came and not self._useful:
                self._came[0].add(self._came[1])
            if leave and not self._useful:
                lines.append(f"Nothing works on this screen, so it is probably the wrong one. Leave it with "
                             f"[{leave[0][0]}] {leave[0][1]!r} and take another way.")
            elif rest:
                lines.append("What you are doing has no effect. Controls on this screen you have not used yet: "
                             + ", ".join(f"[{i}] {n!r}" for i, n in rest) + ".")
        ends = self._screen(els)[2]
        if ends:
            rest = self.untried(els)
            lines.append("You were on this screen before. " + ", ".join(repr(n) for n in sorted(ends))
                         + " led to a screen where nothing worked: do not click it again"
                         + (". Not used yet: " + ", ".join(f"[{i}] {n!r}" for i, n in rest) if rest else "") + ".")
        if self._compare:
            rows = table_rows(els)
            gone = [r for r in self._rows if not any(_reads_same(r, h) for h in rows)]
            if gone and rows:
                lines.append("Rows of this list you already read, now out of view: " + " | ".join(gone[:12])
                             + ". Compare them too.")
            self._rows = gone + rows
        lines += self._recall(els)
        self._remember(els)
        self._more_below = bool(window_bottom and not self._bottom_reached and self.cut_off(els, window_bottom))
        if self._more_below:
            lines.append("The page goes on below the window. Scroll down before you compare items or "
                         "decide that something is missing.")
        return "".join(line + "\n" for line in lines), last

    def untried(self, els: list[dict], limit: int = 8) -> list[tuple[int, str]]:
        used = self._screen(els)[1]
        out = []
        for i, e in enumerate(els, 1):
            n = _name(e)
            if (e.get("role") in _USABLE and not e.get("_synthetic") and len(_key(n)) >= 2
                    and _key(n) not in used and len(n) <= 60 and not _RISKY.search(n)):
                out.append((i, n))
        # A long list (dates, options) says nothing; keep words before numbers.
        out.sort(key=lambda t: (not re.search(r"[A-Za-z]{3}", t[1]), t[0]))
        return sorted(out[:limit])

    @staticmethod
    def cut_off(els: list[dict], window_bottom: float) -> bool:
        """Two or more things run into the lower edge of the window (a taskbar stops short of it),
        or an evenly spaced table ends with less than one row of room left under it."""
        low = [e for e in _real(els)
               if e["bounds"]["y"] + e["bounds"]["height"] >= window_bottom - 4]
        if len(low) >= 2:
            return True
        rows: dict[str, list[float]] = {}
        for e in els:
            if str(e.get("group") or "").startswith("table-row"):
                b = e["bounds"]
                top, end = rows.get(e["group"], [b["y"], b["y"] + b["height"]])
                rows[e["group"]] = [min(top, b["y"]), max(end, b["y"] + b["height"])]
        spans = sorted(rows.values())
        if len(spans) < 4:
            return False
        steps = sorted(b[0] - a[0] for a, b in zip(spans, spans[1:]))
        return window_bottom - spans[-1][1] < steps[len(steps) // 2]

    def _remember(self, els: list[dict]) -> None:
        for e in _real(els):
            if e.get("role") == "TextBox":
                continue
            for v in re.findall(r"[A-Za-z0-9][A-Za-z0-9\-/]*\d[A-Za-z0-9\-/]*", _name(e)):
                self._seen.setdefault(v.upper(), _name(e)[:90])

    def _recall(self, els: list[dict]) -> list[str]:
        """Values read on earlier screens that fit an empty field's example ("NW-000000")."""
        out = []
        for i, e in enumerate(els, 1):
            hint = _name(e)
            if e.get("role") != "TextBox" or not re.fullmatch(r"[A-Za-z#]*[-#]?(0{3,}|1234\d*|[X#]{4,})", hint):
                continue
            shape = re.compile("".join(r"\d" if ch in "0123456789X#" else re.escape(ch) for ch in hint.upper()))
            fits = [(v, line) for v, line in self._seen.items() if shape.fullmatch(v) and v != hint.upper()]
            if fits:
                out.append(f"Field [{i}] {hint!r} takes a value like one you read earlier: "
                           + "; ".join(f"{v} (in {line!r})" for v, line in fits[-3:]) + ".")
        return out
