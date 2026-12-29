"""What changed since the last action, in words a small model acts on.

The hand can only report "input sent" for a scroll, and a click's "Done" says that something moved,
not what. This compares the element lists before and after and says: the scroll moved nothing, this
label became that one, this message appeared, these controls are still untried. It uses only what
the eye saw, never the page.
"""
from __future__ import annotations

import difflib
import re
from collections.abc import Callable

# Never suggested as "not tried yet".
_RISKY = re.compile(r"\b(delete|remove|pay|buy|checkout|check out|purchase|place order|unsubscribe|"
                    r"discard|erase|format|sign out|log out|reset)\b", re.I)
# "The cheapest nonstop": right only once the whole list was seen.
_COMPARE = re.compile(r"\b(cheapest|lowest|highest|earliest|latest|newest|oldest|largest|smallest|biggest|"
                      r"shortest|longest|fastest|most|least|best)\b", re.I)
# Controls that leave a screen without doing anything on it.
_CHEAPEST = re.compile(r"\b(cheapest|least expensive|lowest[- ](price|priced|cost|fare))\b", re.I)
_PRICE = re.compile(r"[$€£]\s?(\d[\d,]*(?:\.\d\d)?)(?![\d,])")
_LEAVE = re.compile(r"^\W*(go )?back\b|^\W*(close|return to\b.*)\W*$", re.I)
# "Stop at the passenger details page."
_STOP_AT = re.compile(r"\bstop (?:at|on|when you (?:reach|get to|are (?:at|on))) (?:the |its |your )?"
                      r"(.{3,40}?) (?:page|screen|step|form)\b", re.I)
# A click that finishes something, and words of a page that did not accept it.
_FINAL = re.compile(r"\b(send|submit|confirm|save|book|reserve|apply|update|finish|complete|place|add to)\b", re.I)
_REFUSED = re.compile(r"\b(please|must|required|missing|invalid|incorrect|error|failed|try again|"
                      r"couldn.?t|could not|can.?t|cannot|not found)\b", re.I)
_ASKS_TIME = re.compile(r"\b(day and time|what time|which time|the time of|when (is|are|my|the|does|do))\b", re.I)
_TIME = re.compile(r"\b\d{1,2}[:.]\d\d\b|\b\d{1,2} ?[ap]\.?m\b|\bnoon\b|\bmidnight\b", re.I)
_ASKS = re.compile(r"\b(find out|tell me|look up|write the answer|what is|how (many|much))\b", re.I)
_USABLE = ("Button", "Icon", "TextBox", "Checkbox", "Radio", "Toggle", "Dropdown", "Tab", "Link")
# words of a task that say nothing about what it is about
_FILLER = set("""about after again another because before being could every first from have into most
    please recent should their them then there these they they're this those until using what when where
    which while with would your you're""".split())
_LOOKALIKE = str.maketrans({"o": "0", "l": "1", "i": "1", "|": "1", "s": "5"})


# Consent to tracking or terms is the user's to give, never the agent's.
# "Accept only necessary" refuses all that can be refused (icrc.org).
_NEEDED_ONLY = (r"((only|just)( the)?( strictly)? (necessary|essential|required)\b(?! and\b)"
                r"|(strictly )?(necessary|essential|required)( cookies?)? only\b)")
_CONSENT = re.compile(r"^\W*((yes|ok(ay)?)\W+)?(i )?(accept|allow|agree|consent|enable all)\b(?!.*\b" + _NEEDED_ONLY + ")", re.I)
_OKAY = re.compile(r"^\W*(ok(ay)?|yes|got it|i understand|understood|that'?s (ok|fine))\W*$", re.I)
_CONSENT_ABOUT = re.compile(r"\b(cookies?|consent|privacy|tracking|personali[sz]ed|partners|terms)\b", re.I)
_DECLINE = re.compile(r"^\W*(reject|decline|refuse|deny|disagree|only necessary|necessary|essential|use (only )?necessary|"
                      r"continue without|no,? (thanks|rather not)|i (do not|don'?t) (accept|agree|consent)|"
                      r"(accept|allow|use) (cookies? )?" + _NEEDED_ONLY + r")\b", re.I)
_ONLY_NEEDED = re.compile(r"^\W*(necessary|essential)\W*$", re.I)  # the heading of a group, mostly
_SAVE_CHOICE = re.compile(r"^\W*(save|confirm) (my |your )?(preferences|choices?|settings|selection)\W*$", re.I)
_MANAGE = re.compile(r"^\W*(manage|customi[sz]e|change|set)\b.*\b(cookies?|trackers?|preferences|choices|settings)\b"
                     r"|^\W*(cookie|privacy) (settings|preferences|choices)\W*$", re.I)
_SEARCH = re.compile(r"\b(search|find|look ?up)\b", re.I)
# The link of a part of a menu whose heading is none.
_LINK_UNDER = re.compile(r"^\W*((learn|read|find out|see|discover) more|more|overview|introduction)\W*$", re.I)
# What a search field says, not a headline such as "Find, install, and publish" (rubygems.org).
_FIELD_NAME = re.compile(r"^\W*\w?\W*(quick )?s?earch(?! (history|tips|help|results|options|settings|tools)\b)|(?<!how )\bto search\b|^\W*(find an?|look up)\b", re.I)
_NOTHING_FOUND = re.compile(r"\bno (\w+ ){0,3}(match|results?|found)|\b[0O] results\b|\bnothing (was )?found\b"
                            r"|\bdid not match\b", re.I)
_POINTS_AT = re.compile(r"\b(label|element|text|row|item|box|field|button|icon|link)s?\b[^.\d]{0,12}\d+", re.I)
_ASKS_PRICE = re.compile(r"\b(price|cost|costs|how much)\b", re.I)
_ENGINE = re.compile(r"\bGoogle Search\b|\b(at DuckDuckGo|- Bing|- Search with|Yahoo Search)\b", re.I)
_ENGINE_HOST = re.compile(r"^(www\.)?(google|bing|duckduckgo|search\.yahoo)\.[a-z.]+(?=/|$)", re.I)
_ADDRESS_BAR = re.compile(r"\s*(ctrl ?\+ ?[lk]|alt ?\+ ?d|f6)\b", re.I)
_NEWEST_FIRST = re.compile(r"\b(newest|latest|most recent) first\b", re.I)
_OLDEST_FIRST = re.compile(r"\b(oldest|earliest) first\b", re.I)
_SITE_CLAUSE = re.compile(r"^\s*(on|in|at|from) the site of [^,]*,\s*", re.I)  # whose site it is, not what to open there
_ON_SITE = re.compile(r"^\s*(on|in|at) [^,]*,\s*", re.I)
# "open the page Get FreeBSD", "open the Install page", "open the page of the class KMeans"
_PAGE_NAME = re.compile(r"\bopen (?:the |its )?(?:page |section |entry )?(?:(?-i:of|about|called|named|with) )?(?:the |its )?"
                        r"(.{3,60}?)(?: (?:page|section|entry))?\s*\.?\s*$", re.I)
# "the package named phoenix": one word, not the first of several ("the page called All releases")
_CALLED = re.compile(r"\b(?:named|called) ([A-Za-z][\w.-]*\w)(?= and\b|[.,]? *$|[.,] )")
# "the English writer Douglas Adams": what tells one of two with the same name from the other
_BY_AUTHOR = re.compile(r"\b(?:poem|story|book|play|novel|essay|speech|song|text) ([A-Z][^.\"]*?) by (?:[A-Z][\w.]* )*([A-Z]\w+)\W*$")
_KIND_OF = re.compile(r"\bthe (?:[A-Z][a-z]+ )?((?!page|site|box|section|entry|item|class|paper|article|name\b|subject\b|title\b|email\b|message\b|option\b)[a-z]{4,}) ([A-Z]\w+(?: [A-Z]\w+)+)")
_ARTICLE = re.compile(r"\bopen the (?:article|page|entry) (?:about|of|on|for) (?:the )?([A-Z][\w' -]+?)(?= and\b|[.,])")
_ENDING = re.compile(r"[a-z]?(ing|s|es|ed|er|ers|ation|ations)")
_AMOUNT = re.compile(r"\D{0,2}(\d[\d,]*\.\d\d)")


def _stems(text: str) -> dict[str, str]:
    """First letters of each word that carries meaning -> the word ("Downloads" is "Download")."""
    return {w[:5]: w for w in re.findall(r"[a-z][a-z']{3,}", text.lower()) if w not in _FILLER}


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


def _words(text: str) -> str:
    return re.sub(r"[^a-z0-9]+", " ", text.lower()).strip()


def _named_in(task: str, els: list[dict]) -> list[tuple[str, int, str]]:
    """(words, number, label) of the labels of two or more words that the task says exactly."""
    said = f" {_words(_SITE_CLAUSE.sub('', task))} "
    # of a title in quotation marks only the whole counts: "All You Need" is in fifty others (arXiv)
    if sought := _words(wanted_title(task)):
        said = said.replace(f" {sought} ", f" {sought.replace(' ', '_')} ")
    hits: list[tuple[str, int, str]] = []
    for i, e in enumerate(els, 1):
        n = _name(e)
        key = _words(n)
        key_in = key.replace(" ", "_") if key == sought else key
        if len(key) >= 5 and " " in key and not e.get("_synthetic") and f" {key_in} " in said:
            hits.append((key, i, n))
    if len(hits) > 6:
        return []
    return [h for h in hits if not any(h[0] != o[0] and h[0] in o[0] for o in hits)]


def near_miss(task: str, el: dict | None, els: list[dict]) -> tuple[int, str] | None:
    """The element the task names exactly, when `el` only has a similar name: "Trailrunner 2 Pro"
    or "Trailrunner" for "Trailrunner 2" (store, development seeds 13 and 14)."""
    key = _words(_name(el)) if el else ""
    if len(key) < 5:
        return None
    named = _named_in(task, els)
    if any(key == h for h, _, _ in named):
        return None
    said = f" {_words(task)} "
    for h, i, n in named:
        # "my most recent Northwind order ... the Northwind Returns app": the task means both, and the
        # mail from "Northwind" was the right click (returns, development seeds 7 and 13)
        if f" {key} " in said.replace(f" {h} ", "  "):
            continue
        c, b = els[i - 1]["bounds"], el["bounds"]
        inside = (b["x"] <= c["x"] + c["width"] / 2 <= b["x"] + b["width"]
                  and b["y"] <= c["y"] + c["height"] / 2 <= b["y"] + b["height"])
        if not inside and (f" {h} " in f" {key} " or f" {key} " in f" {h} "):
            return i, n
    return None


def longer_name(task: str, text: str) -> str:
    """The name the task gives, when `text` starts with a longer one made from it: "phoenix_live_view"
    for the package named phoenix (Hex)."""
    m = _CALLED.search(task)
    return m[1] if m and re.match(rf"\W*{re.escape(m[1])}[_-][A-Za-z]", text, re.I) else ""


def task_words(task: str, els: list[dict]) -> str:
    """Where the task's own words stand on screen, exactly. A small model asked for "Trailrunner 2"
    picked the button "Trailrunner"; of labels inside one another only the longest is named."""
    best = _named_in(task, els)
    if not best:
        return ""
    return "Words of your task on this screen, exactly: " + ", ".join(f"[{i}] {n!r}" for _, i, n in best) + ".\n"


def _rows(els: list[dict]) -> tuple[list[tuple[str, dict | None]], str]:
    """(each table row on screen as one line and its button, the name of that button). The line
    leaves out the words every row repeats ("Select"); the button is one of them."""
    rows: dict[str, list[dict]] = {}
    for e in _real(els):
        if str(e.get("group") or "").startswith("table-row"):
            rows.setdefault(e["group"], []).append(e)
    if len(rows) < 3:
        return [], ""
    names = [{_name(e) for e in r} for r in rows.values()]
    every = set.intersection(*names)
    out = []

    def shared(names: set[str]) -> str:
        return next((_name(e) for r in rows.values() for e in r
                     if _name(e) in names and e.get("role") in ("Button", "Toggle")), "")
    button = shared(every)
    if not button and len(rows) >= 5:
        # a row cut by the window's edge has lost its button (flights, development seed 9)
        inner = sorted(rows.values(), key=lambda r: min(e["bounds"]["y"] for e in r))[1:-1]
        button = shared(set.intersection(*({_name(e) for e in r} for r in inner)))
        every = every | ({button} if button else set())
    for r in sorted(rows.values(), key=lambda r: min(e["bounds"]["y"] for e in r)):
        cells = [_name(e) for e in sorted(r, key=lambda e: e["bounds"]["x"]) if _name(e) not in every]
        if len(cells) >= 2:
            out.append((", ".join(cells)[:140], next((e for e in r if button and _name(e) == button), None)))
    return out, button


def table_rows(els: list[dict]) -> list[str]:
    return [line for line, _ in _rows(els)[0]]


def _same_row(a: str, b: str) -> bool:
    """The same row, also when two stacked cells ("Northjet" over "PA825") were read in the other order."""
    return _reads_same(a, b) or _reads_same(*(", ".join(sorted(t.split(", "))) for t in (a, b)))


def find_row(els: list[dict], line: str) -> dict | None:
    """The button of the row on screen that reads like `line`."""
    return next((b for text, b in _rows(els)[0] if b and _same_row(text, line)), None)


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
    return out + [c for c in _counter_change(prev, cur) if c not in out]


def _counter_change(prev: list[dict], cur: list[dict]) -> list[tuple[str, str]]:
    """The one bare number that gave way to another: a quantity or a badge. Its box may change
    shape with it: "2" was read over the whole "- 2 +", "3" alone, and since the hand missed the
    small change too, "+" was clicked up to 4 (store, development seed 8)."""
    def lone(here: list[dict], there: list[dict]) -> list[dict]:
        rest = [_name(e) for e in _real(there)]
        return [e for e in _real(here) if re.fullmatch(r"\d{1,4}", _name(e))
                and [_name(x) for x in _real(here)].count(_name(e)) > rest.count(_name(e))]
    a, b = lone(prev, cur), lone(cur, prev)
    if len(a) != 1 or len(b) != 1:
        return []
    p, q = a[0]["bounds"], b[0]["bounds"]
    touch = (p["x"] < q["x"] + q["width"] and q["x"] < p["x"] + p["width"]
             and p["y"] < q["y"] + q["height"] and q["y"] < p["y"] + p["height"])
    return [(_name(a[0]), _name(b[0]))] if touch else []


def search_field(els: list[dict], title: str = "") -> int | None:
    """Number of the page's search field, the likeliest when there are several."""
    hits = search_fields(els, title)
    return hits[0] if hits else None


# A box for a file, an email address, a sum of money: with an advert's "Search" beside them they were taken for the site's search field, and
# the message of a form was typed there 130 times, though the model had named the right box (automationexercise.com, calculator.net)
_NO_SEARCH = re.compile(r"^\W*no files? (selected|chosen)\b|^\W*(your )?e-?mail( address)?\W*$|\S@\S+\.\w|^\W*[$\u20ac\u00a3]\s?\d", re.I)


def search_fields(els: list[dict], title: str = "") -> list[int]:
    """Numbers of the elements that may be the page's search field, likeliest first: a field with a
    hint in it ("Search Wikipedia"), one with "Search" beside it, then the rest."""
    def rank(e: dict) -> tuple[int, float]:
        named = bool(_FIELD_NAME.search(_name(e))) and len(_name(e).split()) >= 2
        return (0 if named else 1 if is_search_field(e, els) and e.get("role") == "TextBox" else 2,
                -e["bounds"]["width"])
    hits = [(rank(e), i) for i, e in enumerate(els, 1) if not e.get("_synthetic") and is_search_field(e, els, title) and not _NO_SEARCH.search(_name(e))
            and not (len(_name(e).split()) >= 8 and _name(e).rstrip().endswith("."))]  # a sentence: an advert that begins with "Search, read"
    return [i for _, i in sorted(hits)]


def opened_field(prev: list[dict], els: list[dict]) -> int | None:
    """The search field that the last click brought up. php.net opens a box over the page; words typed
    into the field behind it closed the box again, six times (real sites)."""
    new = [(e["bounds"]["y"], i) for i, e in enumerate(els, 1)
           if not e.get("_synthetic") and e.get("role") != "TextLabel" and _name(e)
           and (is_search_field(e, els) or _FIELD_NAME.search(_name(e)) and len(_name(e).split()) >= 2)
           and not any(_near(e, p, 24) for p in _real(prev))]
    return min(new)[1] if new else None


# Where sites keep things, for a page that was not found by its name: "All releases" of Go is the
# lower part of "Download", and was looked for in the notes of each release.
_USUAL_PLACE = ((r"releases?|versions?|install\w*|binar\w+", (r"downloads?", r"get started")),
                (r"team|history|mission|contact\w*|who we are", (r"about\b.*",)),
                (r"manual|tutorials?|reference|guides?|docs|documentation",
                 (r"docs|documentation", r"dev(eloper)?s?", r"learn|resources")))
# "Table of available packages, sorted by name" (CRAN), "Alphabetical Index" (MathWorld)
_BY_NAME = re.compile(r"\b(sorted by name|alphabetical(ly)?( (index|list|listing|order))?|a ?[-\u2013] ?z( (index|list))?)\b", re.I)
_NO_NAME = re.compile(r"^(minimi[sz]e|maximi[sz]e|close|okay?|(learn |read |see )?more|menu|search|log ?in|sign (in|up))$", re.I)


_FOOT = re.compile(r"\b(licen[sc](es?|ing)|privacy|legal|terms|imprint|careers?|contact|sitemap|accessibility)\b", re.I)


def _gives_consent(name: str, els: list[dict]) -> bool:
    """`name` agrees to cookies, tracking or terms on this screen; also "OK" under "This website uses cookies"."""
    said = " ".join(_name(e) for e in _real(els))
    return bool(_CONSENT.search(name) and _CONSENT_ABOUT.search(said)
                or _OKAY.match(name) and re.search(r"\bcookies?\b", said, re.I))


_UNSURE = re.compile(r"\b(assum(e|ed|ing)|does(n't| not) match|not (visible|shown|found|available|listed|clearly)|could not|couldn't|cannot (find|see|confirm)|no exact match|"
                     r"(does|do|did) not (contain|show|list|have)|appears to be missing|unclear|I will use this data|(in|not )accessible|based on the inputs|appears? to be)\b", re.I)
_WHOLE_LIST = re.compile(r"\b(how many|cheapest|most|least|lowest|highest)\b", re.I)
_CHOOSE = re.compile(r"\b(?:choose|select|pick) ((?:[A-Z][\w-]*|\d+)(?: (?:[A-Z][\w-]*|\d+))*)")
_CLOSED_LIST = re.compile(r"^\W*(please )?(select|choose|pick)\b.{0,40}$", re.I)
_COMPLETE = re.compile(r"\b(?:[Mm]ark|[Tt]ick|[Cc]heck)(?: off)? ([A-Z][\w' -]+?)(?: as (?:completed?|done)| off\b|[.,])")
_DATE_PARTS = {"dd": "day", "mm": "month", "yyyy": "year"}
_FOUND_IT = re.compile(r"\b(have|has|I've|I) (already )?(found|confirmed|noted|recorded)\b|\b(is|are) (found|confirmed)\b", re.I)
_NOT_FOUND = re.compile(r"n't\b|\bnot\b|\bno\b|\bneither\b", re.I)
_SEARCH_FOR = re.compile(r"\bsearch for ([A-Z][\w'-]*(?: [A-Z][\w'-]*)*)")
_PUT_IN_CART = re.compile(r"\b(?:put|add) (.{3,80}?) (?:in|into|to) the (?:cart|basket)\b", re.I)
_LEAVES_BROWSER = re.compile(r"\b(win|windows|super|meta|cmd|command)\b|\balt ?\+ ?(tab|f4|space|esc)|\bctrl ?\+ ?(alt|esc|shift|[wtnqojhu]\b|f4)|\bf1[12]\b", re.I)
_SOLD_OUT = re.compile(r"^\W*((currently |temporarily )?(out of stock|sold out|unavailable))\W*$", re.I)
_ADDS = re.compile(r"\badd to (your |the |my )?(shopping )?(cart|basket|bag)\b", re.I)
_ONCE = re.compile(r"^\W*(add|order|buy|pay|book|delete|remove|post|publish|sign up|register|confirm)\b|^\W*\+\W*$", re.I)
_AN_ADVERT = re.compile(r"^\W*((click|tap)( here)? to (continue|start|download|open)|click here|tap [\"']?(download|open|start)\b.*)\W*$", re.I)
_LURES = re.compile(r"^\W*(continue|open|download|start|install|visit site|learn more|shop now|get started|play)( now)?\W*$", re.I)
_CLOSES = re.compile(r"^\W*(x|close)\W*$", re.I)
_TO_SEND = re.compile(r"\b(submit|send (it|(the|this)( [\w-]+){0,2} form)|fill (in|out))\b", re.I)
_EMPTY_NOTE = re.compile(r"\W*((type|write|enter)\s+)?your\s+(message|comments?)(\s+here)?\W*$", re.I)
_WENT_OUT = re.compile(r"\b(success\w*|submitted|received|(been|was|message|form) sent|thank(s| you)|error|failed|invalid|required|try again)\b", re.I)
_LEFT_OVER = re.compile(r"\b(\d+) items? left\b", re.I)
_ADDED = re.compile(r"\b(added to (your |the )?(shopping )?(cart|basket|bag)|(product|item) (was |has been )?added|you have added)\b", re.I)
_CART_SIGN = re.compile(r"^\W*(view |open |my |shopping |your )*(cart|basket)\W*\d*\W*$", re.I)
_SENDS_WORDS = re.compile(r"^\W*(add|go|ok|next|search|sign|log|post|create|update)\b", re.I)
_NUMBERS = {w: i for i, w in enumerate("one two three four five six seven eight nine ten".split(), 1)} | {"a": 1, "an": 1}
_INSTALL = re.compile(r"^\W*(continue to install(ation)?|install|add (to firefox|extension)|allow( and install)?|download( now)?|add)\W*$", re.I)
_ADDON = re.compile(r"\b(add-?ons?|browser extension|(this|the|install\w*|add) (\w+ ){0,5}extension)\b", re.I)
# a second press of these does something
_PRESSED = re.compile(r"^\W*(add|next|more|load|show|calculate|submit|send|search|plus|increase|menu|cart|continue|ok)\b|^\W*$", re.I)


def _site(address: str) -> str:
    """The last two parts of the host, three for "gov.uk" and the like."""
    host = re.split(r"[/:?#]", re.sub(r"^\W+", "", address.lower()))[0]
    host = re.sub(r"^www\.", "", host)
    parts = host.split(".")
    if len(parts) < 2 or not re.fullmatch(r"[\w.-]+\.[a-z]{2,}", host):
        return ""
    return ".".join(parts[-3 if len(parts) > 2 and len(parts[-1]) == 2 and len(parts[-2]) <= 3 else -2:])


def message_box(els: list[dict], address: str) -> str:
    """What the browser's own message box says ("www.demoblaze.com Product added"): it blocks the page behind it."""
    site = re.sub(r"^www\.", "", address.partition("/")[0]).lower()
    if "." not in site:
        return ""
    for e in _real(els):
        b, m = e["bounds"], re.match(rf"\W*(?:www\.)?{re.escape(site)}\b(?!/)\W*(.*)$", _name(e), re.I | re.S)
        if not m or b["y"] < 100:
            continue
        under = [x for x in _real(els) if x is not e and 0 < x["bounds"]["y"] - b["y"] <= 110 and -30 <= x["bounds"]["x"] - b["x"] <= 260]
        said = m[1].strip() or next((_name(x) for x in under if len(_name(x)) > 3 and abs(x["bounds"]["x"] - b["x"]) <= 40), "")
        if said and (m[1].strip() and len(m[1]) <= 80 or any(re.match(r"\W*(ok|cancel)\W*$", _name(x), re.I) for x in under)):
            return " ".join(said.split())[:120]
    return ""


_VALUE = re.compile(r"^\W*(\$|\u20ac|\u00a3)?\s?[\d.,o]*\d[\d.,o]*\s?%?\W*$|^\W*\$o\W*$|^\W*(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)\W*$|"
                    r"^\W*(dd|mm|yyyy|hh)\W*$|^$", re.I)
_SENDS = re.compile(r"^\W*(calculate|compute|submit|send|convert|apply|continue|save)\b", re.I)


def form_fields(els: list[dict]) -> list[tuple[str, int, str]]:
    """(name, element, what stands in it) of the boxes of a form: the name stands left of its box. "Home Price" and "$400,000" were
    two things among sixty, and the price went into the site's search (calculator.net)."""
    if not any(_SENDS.search(_name(e)) and e.get("role") in ("Button", "Icon", "TextBox") for e in els):
        return []
    out = []
    for i, v in enumerate(els, 1):
        b = v["bounds"]
        if (v.get("role") not in ("Button", "Dropdown", "TextBox") or not _VALUE.match(_name(v)) or b["width"] > 320 or b["height"] > 60
                or str(v.get("group") or "").startswith("table-row")):
            continue
        mid = b["y"] + b["height"] / 2
        left = [x for x in _real(els) if x is not v and re.search(r"[A-Za-z]{3}", _name(x)) and len(_name(x)) <= 40 and not _VALUE.match(_name(x))
                and abs(x["bounds"]["y"] + x["bounds"]["height"] / 2 - mid) <= 10
                and -12 <= b["x"] - x["bounds"]["x"] - x["bounds"]["width"] <= 110 and not str(x.get("group") or "").startswith("table-row")]
        if left:
            name = _name(max(left, key=lambda x: x["bounds"]["x"]))
            out.append((name.strip(" .:-"), i, _name(v)))
    return out if len(out) >= 2 else []


def is_form_box(e: dict | None, els: list[dict]) -> bool:
    """A box of a form, or a value that stands in one: words meant for it do not belong into the site's search."""
    return bool(e) and (any(els[i - 1] is e for _, i, _ in form_fields(els))
                        or bool(_name(e)) and bool(_VALUE.match(_name(e)) or _EMPTY_NOTE.match(_name(e))))


def acts_once(e: dict | None) -> bool:
    """Pressing it twice does it twice. "Add to cart" seemed to do nothing, was pressed again at once, and four pliers lay in the
    cart instead of two (practicesoftwaretesting.com)."""
    return bool(e) and bool(_ADDS.search(_name(e)) or _SENDS.search(_name(e)) or _ONCE.search(_name(e)))


def box_of(e: dict | None, els: list[dict]) -> int | None:
    """The box of a form that this name belongs to: "0" was typed at the words "Down Payment" (calculator.net)."""
    if not e or is_form_box(e, els):
        return None
    hits = [i for n, i, _ in form_fields(els) if _key(n) == _key(_name(e)) and abs(els[i - 1]["bounds"]["y"] - e["bounds"]["y"]) <= 20]
    return hits[0] if len(hits) == 1 else None


def below_label(e: dict) -> dict:
    """Where the box of a form stands whose name is above it."""
    b = e["bounds"]
    return {**b, "y": b["y"] + b["height"] + 5, "height": 30}


def search_button(els: list[dict]) -> dict | None:
    """The only button "Search" of a form that searches."""
    hits = [e for e in els if e.get("role") == "Button" and re.fullmatch(r"\W*(search|find)\W*", _name(e), re.I) and e["bounds"]["width"] <= 260]
    return hits[0] if len(hits) == 1 else None


def form_line(els: list[dict]) -> str:
    fields = form_fields(els)
    return ("Boxes of the form on this screen: " + "; ".join(f"{n!r} is [{i}]" + (f", now {v!r}" if v else ", empty") for n, i, v in fields[:12])
            + '. To change one, use action "type" with its element and the new value: it replaces the old one. Do not click it first.\n') if fields else ""


def usual_place(task: str, names: list[str]) -> str | None:
    """The control among `names` behind which a site mostly keeps what the task asks for."""
    for asked, places in _USUAL_PLACE:
        if re.search(rf"\b({asked})\b", task, re.I):
            # the likeliest place first: "Get Started" stood before "Download" on go.dev and was named
            return next((n for place in places for n in names if re.fullmatch(rf"\W*({place})\W*", n, re.I)), None)
    return None


def wanted_title(task: str) -> str:
    """A title of three words or more that the task gives in quotation marks, or after "find the paper"."""
    m = (re.search(r"[\"\u201c]([^\"\u201c\u201d]{8,120})[\"\u201d]", task)
         or re.search(r"\bfind the (?:paper|article|book) ((?:[A-Z][\w'-]*)(?: [A-Z][\w'-]*){2,})", task))
    return m[1] if m and len(m[1].split()) >= 3 else ""


def wanted_page(task: str) -> str:
    """The name of the page to open, when the task ends with it: "Get FreeBSD"."""
    m = _PAGE_NAME.search(re.split(r"(?<=\.)\s", task.strip())[0])
    return m[1].strip() if m else ""


def nearest_names(task: str, address: str, els: list[dict]) -> list[tuple[int, str]]:
    """Controls whose words are all words of the page's name, or their short forms: "Get" for "Getting
    LaTeX". The site's own name says nothing. None when a control has the whole name."""
    host = _key(address.partition("/")[0])
    want = [w for w in re.findall(r"[a-z]+", wanted_page(task).lower())
            if len(w) >= 3 and w not in _FILLER | {"the", "and", "for", "page"} and _key(w) not in host]
    if not want:
        return []
    out = []
    for i, e in enumerate(els, 1):
        own = re.findall(r"[a-z]+", _name(e).lower())
        if e.get("_synthetic") or e.get("role") not in ("Button", "Icon", "Link", "Tab", "Dropdown") or not 1 <= len(own) <= 3:
            continue
        if all(any(o == w or len(o) >= 3 and w.startswith(o) and _ENDING.fullmatch(w[len(o):])
                   or len(w) >= 3 and o.startswith(w) and _ENDING.fullmatch(o[len(w):]) for w in want) for o in own):
            out.append((i, _name(e)))
    return out[:3]


def is_site_name(e: dict | None, address: str) -> bool:
    """The logo of the site, read as a field: words typed at "WIKIDATA" opened a picture (Wikidata)."""
    name = _key(_name(e)) if e else ""
    return len(name) >= 4 and name in _key(address.partition("/")[0])


def beside_search_buttons(els: list[dict]) -> list[dict]:
    """Where the field must be when only its button was seen: left of a small control "Search"."""
    out = []
    for e in _real(els):
        b = e["bounds"]
        if not (re.fullmatch(r"\W*search\W*", _name(e), re.I) and e.get("role") in ("Button", "Icon")
                and b["width"] <= 140 and b["x"] >= 240):
            continue
        place = {**b, "x": b["x"] - 170, "width": 140}
        # only where nothing was seen: a guess beside a sort button opened RFC 4 (real sites)
        if not any(x is not e and x["bounds"]["x"] < place["x"] + 140 and x["bounds"]["x"] + x["bounds"]["width"] > place["x"]
                   and x["bounds"]["y"] < b["y"] + b["height"] and x["bounds"]["y"] + x["bounds"]["height"] > b["y"]
                   and _name(x) != "(document body)" for x in els):
            out.append(place)
    return sorted(out, key=lambda p: p["y"])


_HUMAN_CHECK = re.compile(r"^\W*((please )?(verify|confirm|check(ing)?) (that |if )?you('re| are) (a |not a )?(human|robot)|i'?m not a robot"
                          r"|human verification\b|just a moment\.\.\.)", re.I)


def human_check(els: list[dict], title: str = "") -> bool:
    """The site asks for proof that a person is there. No program may give it: the run stops."""
    return bool(_HUMAN_CHECK.search(title or "")) or any(_HUMAN_CHECK.search(_name(e)) for e in _real(els))


def _amount_of(text: str) -> float | None:
    """The number that a text is, whatever stands around it: "$300,000.00" and "300000" are the same."""
    t = re.sub(r"[\s$\u20ac\u00a3%,|]", "", text)
    t = t.translate(str.maketrans("oOlI", "0011")) if re.search(r"\d", t) else t
    return float(t) if re.fullmatch(r"\d+(\.\d+)?", t) else None


def _clock(text: str) -> tuple[int, int] | None:
    """The time of day that a text ends with: "06:30pM" and "18:30" are the same."""
    m = re.search(r"(?<!\d)(\d{1,2}) ?: ?(\d\d)(?: ?([ap])\.?m\b)?\W*$", text, re.I)
    if not m or int(m[1]) > 23 or int(m[2]) > 59:
        return None
    return int(m[1]) % 12 + (12 if m[3].lower() == "p" else 0) if m[3] else int(m[1]), int(m[2])


def words_in_box(els: list[dict], words: str, box: dict) -> bool:
    """The words just typed stand inside this box (or one of a few pixels more)."""
    k = _key(words)
    time_typed = _clock(words) if re.fullmatch(r"\W*\d{1,2} ?: ?\d\d( ?[ap]\.?m\.?)?\W*", words, re.I) else None
    number = _amount_of(words)
    for e in _real(els):
        b = e["bounds"]
        x, y = b["x"] + b["width"] / 2, b["y"] + b["height"] / 2
        near = box["x"] - 40 <= x <= box["x"] + box["width"] + 400 and abs(y - box["y"] - box["height"] / 2) <= 14
        if near and time_typed and _clock(_name(e)) == time_typed:
            return True  # typed four times: the box shows "06:30 PM" for 18:30 (httpbin.org)
        if (box["x"] - 40 <= x <= box["x"] + box["width"] + 400 and abs(y - box["y"] - box["height"] / 2) <= 14
                and k and number is not None):
            # "$300,000.00" was taken as written since "$400,000.00" stood there: it looks alike (calculator.net)
            if number in {_amount_of(w) for w in _name(e).split()} | {_amount_of(_name(e))}:
                return True
        elif (box["x"] - 40 <= x <= box["x"] + box["width"] + 400 and abs(y - box["y"] - box["height"] / 2) <= 14
                and k and (k[:14] in _key(_name(e)) or difflib.SequenceMatcher(None, k, _key(_name(e))).ratio() >= 0.7)):
            return True
    return False


def holds_words(els: list[dict], words: str) -> bool:
    """Words just typed can be read somewhere on the screen."""
    k = _key(words)[:14]
    return bool(k) and any(k in _key(_name(e)) for e in _real(els))


def is_search_field(e: dict | None, els: list[dict], title: str = "") -> bool:
    """A field for searching: named so, on a page of results, or with "Search" beside or above it."""
    if not e:
        return False
    site = re.split(r"\s[-|\u2013\u2014]\s", re.sub(r"\s[-\u2013\u2014] Mozilla Firefox$", "", title))[-1]
    if _key(_name(e)) and _key(_name(e)) == _key(site):
        return False  # the logo, left of the field: "WIKIDATA" was named as the place to type (Wikidata)
    if _FIELD_NAME.search(_name(e)) and e.get("role") != "TextLabel" and e["bounds"]["width"] >= 100:
        return True
    if e.get("role") != "TextBox" or _name(e) == "(document body)":
        return False
    b = e["bounds"]
    mid = b["y"] + b["height"] / 2
    for x in _real(els):
        c = x["bounds"]
        if x is e or not _SEARCH.search(_name(x)) or len(_name(x)) > 30:
            continue
        beside = (abs(c["y"] + c["height"] / 2 - mid) <= b["height"] / 2 + 4
                  and -b["width"] <= c["x"] - b["x"] - b["width"] <= 60)
        above = 0 <= b["y"] - c["y"] - c["height"] <= 40 and abs(c["x"] - b["x"]) <= 40
        if beside or above:
            return True
    if any(x is not e and x.get("role") in ("Button", "Link") and _name(x) and abs(x["bounds"]["x"] - b["x"]) <= 12
           and abs(x["bounds"]["y"] + x["bounds"]["height"] / 2 - mid) <= 12 for x in _real(els)):
        return False  # the frame around "Typing", a heading beside the results (pypi.org)
    # "Relevance" on a page of results is the list to sort them by
    return bool(_SEARCH.search(title)) and not _name(e)


def _page_stems(text: str) -> set[str]:
    """`_stems`, and "About" where it is the name of a page: "open the About page", not "about git"."""
    return set(_stems(text)) | ({"about"} if re.search(r"\bAbout\b", text) else set())


def path_words(address: str) -> set[str]:
    """What the path of an address says ("git-scm.com/about" -> about), without the words searched for."""
    path = re.split(r"[?#]", address)[0].partition("/")[2]
    words = re.sub(r"[-_/.]+", " ", path)
    return set(_stems(words)) | ({"about"} if re.search(r"\babout\b", words, re.I) else set())


def scroll_amount(amount: int | None, thought: str, default: int = -5) -> int:
    """Notches to scroll, negative is down. The words count when they name one direction: "I need to
    scroll down further" came with a positive amount ten times in a row (real sites, Wikipedia)."""
    n = amount or default
    way = {w.lower() for w in re.findall(r"\bscroll\w*(?: \w+){0,3}? (down|up)\b", thought, re.I)}
    if len(way) == 1 and not re.search(r"\b(up or down|down or up)\b", thought, re.I):
        # "scroll down to find the Winter Top" counted as both ways, and it went up eight times (automationexercise.com)
        return -abs(n) if way == {"down"} else abs(n)
    down = bool(re.search(r"\bscroll\w*(?: \w+){0,3} down|\b(down|further|below|bottom)\b", thought, re.I))
    up = bool(re.search(r"\b(up|upwards?|above|top)\b", thought, re.I))
    return n if down == up else (-abs(n) if down else abs(n))


def facts_for(task: str, title: str, els: list[dict]) -> list[str]:
    """Lines of the page that hold a word of the task the page is not named after, with what stands
    right of it: "Opened" and "May 27, 1937" are two elements of one line."""
    want = set(_stems(task)) - set(_stems(title)) - {"answe", "reply", "thoug", "actio", "write", "numbe"}
    # "A000045", "RFC2616": what stands beside the very number asked for says more than any word
    codes = {w.lower() for w in re.findall(r"\b(?=\w*\d\w*\d)[A-Za-z0-9]{5,}\b", task)}
    out = []
    for e in _real(els):
        exact = _name(e).lower().strip(" .:") in codes and e.get("role") != "TextBox"
        if len(_name(e)) > 160 or not exact and not want & set(_stems(_name(e))):
            continue
        b = e["bounds"]
        mid = b["y"] + b["height"] / 2
        right = sorted((x for x in _real(els) if x is not e and 0 <= x["bounds"]["x"] - b["x"] - b["width"] <= 160
                        and abs(x["bounds"]["y"] + x["bounds"]["height"] / 2 - mid) <= 8), key=lambda x: x["bounds"]["x"])
        line = " ".join([_name(e)] + [_name(x) for x in right[:1]])
        if exact:
            if right and len(re.findall(r"[A-Za-z]{3,}", _name(right[0]))) >= 2 and line not in out:
                out.insert(0, line)
            continue
        # "Tungsten is a chemical element; it has symbol W": two words of the task say as much as a number
        # a remark of 100 letters with a figure and the word "sequence" gave a wrong name as answer (OEIS)
        if line not in out and (re.search(r"\d", line) and len(line) <= 80 or len(want & set(_stems(line))) >= 2):
            out.append(line)
    return out


def priced_items(els: list[dict]) -> list[tuple[str, float, dict]]:
    """(name, price, price element) of the cards of a shop page: the text right above each price."""
    out = []
    real = _real(els)
    for e in real:
        m = _AMOUNT.fullmatch(_name(e))
        if not m:
            continue
        b, lines = e["bounds"], []
        mid, top = b["x"] + b["width"] / 2, b["y"]
        for x in sorted(real, key=lambda x: -x["bounds"]["y"]):
            c = x["bounds"]
            gap = top - (c["y"] + c["height"])
            if (abs(c["x"] + c["width"] / 2 - mid) <= 90 and -4 <= gap <= (60 if not lines else 14)
                    and c["y"] < top and re.search(r"[A-Za-z]{3}", _name(x))):
                lines.insert(0, _name(x))
                top = c["y"]
        if lines:
            out.append((" ".join(lines)[:80], float(m[1].replace(",", "")), e))
    return out if len(out) >= 3 else []


def owners(els: list[dict]) -> dict[int, str]:
    """Number -> the text above it, for buttons that stand there several times: "Add to cart" under each product. A better model
    took the wrong one of three twice (automationexercise.com)."""
    real = [(i, e) for i, e in enumerate(els, 1) if not e.get("_synthetic")]
    names = [_key(_name(e)) for _, e in real if e.get("role") == "Button"]
    out: dict[int, str] = {}
    for i, e in real:
        k, b = _key(_name(e)), e["bounds"]
        if e.get("role") != "Button" or len(k) < 3 or not 2 <= names.count(k) <= 16:
            continue
        above = sorted((b["y"] - x["bounds"]["y"], _name(x)) for _, x in real
                       if 0 <= b["y"] - x["bounds"]["y"] - x["bounds"]["height"] <= 60 and re.search(r"[A-Za-z]{3}", _name(x))
                       and abs(x["bounds"]["x"] + x["bounds"]["width"] / 2 - b["x"] - b["width"] / 2) <= 90 and names.count(_key(_name(x))) < 2)
        if above:
            out[i] = " / ".join(n.strip(" .") for _, n in reversed(above[:2]))[:70]
    # only where it tells them apart
    return {i: t for i, t in out.items() if sum(_key(_name(els[j - 1])) == _key(_name(els[i - 1])) and u != t for j, u in out.items())}


def closer(els: list[dict]) -> tuple[int, str] | None:
    """The control that closes what lies over the page: an advert's drawer had an "x-" at its corner (automationexercise.com)."""
    return next(((i, _name(e)) for i, e in enumerate(els, 1) if e.get("role") != "TextLabel" and not e.get("_synthetic")
                 and (_CLOSES.match(_name(e)) or re.fullmatch(r"\W*[xX\u00d7\u2715]\W*", _name(e)))), None)


def signs_of_rows(els: list[dict]) -> dict[int, str]:
    """For small signs that stand under each other, each left of a line of text: that text. The three round boxes of a list
    were named by their place only, and the wrong task was ticked (todomvc.com)."""
    found: dict[int, tuple[float, str]] = {}
    for i, e in enumerate(els, 1):
        b = e["bounds"]
        if e.get("role") not in ("Icon", "Checkbox", "Radio", "Button") or b["width"] > 60 or b["height"] > 60 or re.search(r"\w \w", _name(e)):
            continue
        mid = b["y"] + b["height"] / 2
        texts = [x for x in els if x is not e and not x.get("_synthetic") and len(_name(x)) >= 3 and x.get("role") != "Icon"
                 and x["bounds"]["height"] <= 90 and abs(x["bounds"]["y"] + x["bounds"]["height"] / 2 - mid) <= 14
                 and b["x"] < x["bounds"]["x"] + 4 and x["bounds"]["x"] - b["x"] - b["width"] <= 60
                 and x["bounds"]["x"] + x["bounds"]["width"] > b["x"] + b["width"] + 20]
        if texts:
            text = _name(min(texts, key=lambda x: x["bounds"]["x"]))
            if not _key(_name(e)) or _key(_name(e)) not in _key(text):
                found[i] = (b["x"] + b["width"] / 2, text)
    return {i: f"left of {name!r}" for i, (x, name) in found.items()
            if any(abs(x - y) <= 10 and name != other for j, (y, other) in found.items() if j != i)}


def name_signs(formatted: str, names: dict[int, str]) -> str:
    """The names added to the lines of these numbers."""
    for i, name in names.items():
        formatted = re.sub(rf"(?m)^( *\[{i}\] .*)$", lambda m, name=name: m[1] + f", {name}", formatted, count=1)
    return formatted


def new_messages(prev: list[dict], cur: list[dict]) -> list[str]:
    """Sentences that were not on screen before. A framed error reads as a TextBox."""
    before = [_key(_name(e)) for e in _real(prev)]
    out = []
    for e in _real(cur):
        t = _name(e)
        k = _key(t)
        if e.get("role") == "TextBox" and not (len(t.split()) >= 4 and _REFUSED.search(t)):
            continue
        if e.get("role") not in ("TextLabel", "Dropdown", "TextBox") or len(t) > 160 or (
                len(t.split()) < (2 if _REFUSED.search(t) else 3)):  # "Please choose", its end under a list
            continue
        if not any(k in b or b and difflib.SequenceMatcher(None, k, b).ratio() >= 0.8 for b in before):
            out.append(t)
    return out


def cart_sign(els: list[dict]) -> tuple[int, str] | None:
    """What opens the cart: its name, or the small number on its sign at the top right."""
    middle = max((e["bounds"]["x"] + e["bounds"]["width"] for e in els), default=0) / 2
    # the "3" beside "Qty" and "Add to cart" was named as the sign of the cart (lambdatest shop)
    rows = [e["bounds"]["y"] + e["bounds"]["height"] / 2 for e in els if _ADDS.search(_name(e)) or re.fullmatch(r"\W*(quantity|qty)\W*", _name(e), re.I)]
    named = [(i, _name(e)) for i, e in enumerate(els, 1) if e.get("role") in ("Button", "Icon", "Link") and _CART_SIGN.match(_name(e))]
    badge = [(i, _name(e)) for i, e in enumerate(els, 1) if e.get("role") in ("Button", "Icon") and e["bounds"]["y"] < 260
             and e["bounds"]["x"] > middle and re.fullmatch(r"\d{1,2}", _name(e))
             and not any(abs(e["bounds"]["y"] + e["bounds"]["height"] / 2 - y) <= 40 for y in rows)]
    return (named or badge or [None])[0]


def nameless_sign(els: list[dict]) -> int | None:
    """The only sign without a name at the top right: a cart whose small number was not read (practicesoftwaretesting.com)."""
    middle = max((e["bounds"]["x"] + e["bounds"]["width"] for e in els), default=0) / 2
    hits = [i for i, e in enumerate(els, 1) if e.get("role") == "Icon" and not _name(e) and 85 <= e["bounds"]["y"] < 260
            and e["bounds"]["x"] > middle and e["bounds"]["width"] <= 70 and e["bounds"]["height"] <= 70]
    return hits[0] if len(hits) == 1 else None


def amount_to_set(els: list[dict], button: dict, want: int) -> tuple[int, int] | None:
    """(number of the "+", presses) when the amount stands between "-" and "+" near the button that adds, and is too small."""
    b = button["bounds"]
    for i, e in enumerate(els, 1):
        p = e["bounds"]
        if _name(e) != "+" or abs(p["y"] - b["y"]) > 120 or abs(p["x"] - b["x"]) > 300:
            continue
        beside = [int(_name(x)) for x in els if re.fullmatch(r"\d{1,2}", _name(x)) and 0 < p["x"] - x["bounds"]["x"] <= 120
                  and abs(x["bounds"]["y"] + x["bounds"]["height"] / 2 - p["y"] - p["height"] / 2) <= 15]
        if len(beside) == 1 and beside[0] < want:
            return i, want - beside[0]
    return None


def button_beside(field: dict, els: list[dict]) -> dict | None:
    """The small button that stands right against the end of a search field."""
    b = field["bounds"]
    end, mid = b["x"] + b["width"], b["y"] + b["height"] / 2
    hits = [e for e in els if e.get("role") in ("Button", "Icon") and -20 <= e["bounds"]["x"] - end <= 40 and e["bounds"]["width"] <= 140
            and abs(e["bounds"]["y"] + e["bounds"]["height"] / 2 - mid) <= 14 and re.fullmatch(r"\W*(q|o|search|go|find|)\W*", _name(e), re.I)]
    return hits[0] if len(hits) == 1 else None


def whole_answer(answer: str, els: list[dict]) -> str:
    """The answer as a person can use it: "shown by element 18" gets the words of that element, "1arge" is "large"."""
    answer = re.sub(r"\b1(?=(arge|ist|ink|ight|eft|ast|evel|abel|ocation|icense|ibrary|anguage)\w*\b)", "l", answer)
    said = []
    for n in dict.fromkeys(int(m) for m in re.findall(r"\belements?\s*\[?(\d{1,3})\b", answer)):
        name = _name(els[n - 1]) if 0 < n <= len(els) else ""
        if name and name != "(document body)" and name.lower() not in answer.lower():
            said.append(f"element {n} says {name!r}")
    return answer + (f" ({'; '.join(said)})" if said else "")


def wanted_quantity(task: str) -> int | None:
    """How many of one thing go into the cart; None when the task names several things."""
    put = _PUT_IN_CART.search(task)
    if not put or re.search(r"\band\b|,", put[1]):
        return None
    first = put[1].split()[0].lower()
    return int(first) if first.isdigit() else _NUMBERS.get(first)


def cart_quantity(els: list[dict]) -> tuple[int, int] | None:
    """(element, number) under the heading "Quantity", when exactly one number stands there."""
    heads = [e["bounds"] for e in _real(els) if re.fullmatch(r"\W*(quantity|qty)\W*", _name(e), re.I)]
    under = {i: int(_name(e)) for i, e in enumerate(els, 1) if re.fullmatch(r"\d{1,3}", _name(e))
             and any(0 < e["bounds"]["y"] - h["y"] <= 200 and abs(e["bounds"]["x"] - h["x"]) <= 130 for h in heads)}
    return next(iter(under.items())) if len(under) == 1 else None


def findings_line(thoughts: list[str], keep: int = 3) -> str:
    """What the model said it had found, older than its last three notes. "Flask 3.1.3" was found, then Django's number, and by then
    Flask's was forgotten and looked for again, to the last step (pypi.org); so was the license on GitHub."""
    recent = [t.strip() for t in thoughts if (t or "").strip()][-3:]
    out: list[str] = []
    for t in thoughts:
        for s in re.split(r"(?<=[.;!])\s+(?=[A-Z])", (t or "").strip()):
            if (_FOUND_IT.search(s) and not _NOT_FOUND.search(s) and re.search(r"\d|\(|['\"]", s)
                    and s not in out and not any(s in r for r in recent)):
                out.append(s[:200])
    return "What you wrote down as found earlier: " + " | ".join(out[-keep:]) + "\n" if out else ""


class Progress:
    """Follows one task. Call `acted` after each action and `look` with each new element list."""

    STUCK_AFTER = 2  # actions in a row that changed nothing
    MAX_HOLDS = 6  # per task, in case the list is not what is being compared
    LEAVE_AFTER = 2  # times the advice to leave a dead screen may go unheeded

    def __init__(self, task: str = "") -> None:
        self._task = task
        self._title = ""  # the window's title: a control named like it is the site's own name
        stop = _STOP_AT.search(task)
        self._stop_at = _words(stop[1]) if stop else ""
        self._compare = bool(_COMPARE.search(task))
        self._surveyed = False  # the end of the list on this page was seen
        self._warned: set[str] = set()  # near misses already pointed out
        self._told_leave = 0
        self.next_line = ""  # the way out when stuck, for the very end of the prompt
        self.leave_now: int | None = None  # number of the control that leaves a dead screen
        self._before: list[dict] = []  # the screen before this one
        self._more_below = False
        self._holds = 0
        self._rows: list[str] = []  # table rows read on this page, also those scrolled away
        self._gone: list[str] = []  # of those, the ones scrolled away
        self._final: dict | None = None  # the last finishing click on this screen, and what came of it
        self._before_send: set[str] = set()  # names seen on this site before the form was sent
        self._site_answered = ""  # what the site said after it
        self.to_top = False  # the answer of the site is looked for at the top of the page, by the harness
        self._typed_on: list[tuple[str, set[str]]] = []  # (what was typed at, names on the page before it), without another step between
        self._done_held: set[str] = set()  # reasons a "done" was already held back for
        self._came: tuple[set[str], str] | None = None  # (dead ends of the screen before, label clicked)
        self._left: set[str] = set()  # labels whose screen was left again unused
        self._useful = False  # something worked on this screen
        self._prev: list[dict] | None = None
        self._acts: list[tuple[str, str, str, int]] = []  # since the last look
        self._idle = 0
        # (labels of a screen, labels used on it, labels that led from it to a dead end)
        self._tried: list[tuple[set[str], set[str], set[str]]] = []
        self._bottom_reached = False
        self._start_title = ""
        self._address = self._start_address = ""  # what the browser's address bar says
        self._sent_search = False  # the words typed last were sent with enter
        self._searched = ""  # these words, which stand in the search field from then on
        self._again: tuple[str, int] = ("", 0)  # (label, clicks on it in a row that led back to the same address)
        self._facts: list[str] = []
        self._facts_title = ""
        self._old_facts: tuple[str, list[str]] | None = None  # (title of an earlier page, its lines)
        self._cheapest_named = ""
        self._opened = ""  # the control named in the task whose click opened this page
        self._bottom_reached_with = ""  # the item clicked once the whole list of prices was read
        self._items: dict[str, tuple[str, float]] = {}  # cards with a price read on this page
        self._last_title = ""
        self._looks: list[str] = []  # the address at each look
        self._start_names: list[str] = []  # controls of the first page that were not used
        self._clicked: set[str] = set()  # labels of everything clicked so far
        self._scrolled_here = 0  # scrolls since the address changed
        self._views: list[list[dict]] = []  # screens of this page since something other than a scroll was done
        self._depth = 0  # where on the page: scrolls down less scrolls up
        self._choices: dict[str, tuple[str, bool, int]] = {}  # choices the task names -> (name, chosen, depth seen at)
        self._led: dict[str, str] = {}  # control -> address its click opened
        self._scrolled_at: set[str] = set()  # addresses whose page was scrolled
        self._same_names = True  # the address was read, or half of the names of the screen before are still there
        self._way_in = ""  # the control whose click opened this address
        self._same_search = 0  # looks at results that lack the wanted title, with nothing added to it
        self._nowhere = ""  # words typed last that went into no field
        self._found = ""  # words that were just looked for in the page and found
        self._nearest: set[str] = set()  # controls named to the model as nearest to the page's name
        self._found_exact = False  # that link is the one of this very name
        self._found_link = ""  # address of the link these words stand in
        self._arrived: tuple[str, str] | None = None  # (address, control) when the page asked for was opened by its name
        self.find_offered = ""  # the words the model was told to look for in the page
        self._sent_any = False  # a search was sent in this task
        self._home = ""  # the site the task began on
        self._pressed: list[tuple[str, str]] = []  # (name clicked or "", address), one per action
        self.wrote = ""  # words typed last into a field and not sent
        self._last_spot: dict | None = None  # the element clicked last, kept over a look
        self._site_before = ""
        self._adverts: set[str] = set()  # names whose click led to another site
        self._items_left: int | None = None
        self._ticked = False
        self._pressed_send = False
        self._added: list[tuple[str, dict]] = []  # (address, button) of what went into the cart
        self._added_held: dict[str, int] = {}
        self._to_cart = 0  # times the way to the cart was said
        self._went_up = False  # ctrl+home was offered as the way to it
        self._amount_said = 0
        self._took: list[str] = []  # names of the fields that took words
        self._written: set[str] = set()  # words typed into fields of the page
        self._typed_here: dict[str, int] = {}  # address -> fields written in
        self._took_none: list[dict] = []  # places that took none, though typed at
        self.box = ""  # what a message box of the browser says that is open now
        self._box_closed = False  # and enter or esc went to it
        self._in_focus = ""  # what was clicked last, with nothing typed since: enter presses it again
        self._none_of_kind: tuple[str, str] | None = None  # (kind, name) when no result on screen says the kind
        self._forms: set[str] = set()  # links to pages that a wiki does not have
        self._ends_seen: set[str] = set()  # addresses whose very end was jumped to
        self._dead_spots: list[dict] = []  # elements whose click did nothing on this address
        self._spot: dict | None = None  # the element clicked last
        self.opened_field: int | None = None  # number of the search field the last click brought up
        self._seen: dict[str, str] = {}  # value with digits -> the line it stood in
        self._screens: list[tuple[str, set[str]]] = []  # (what was clicked on it, names on it), of this address, since another step
        self._covered: dict[str, int] = {}  # address -> times said that something lies over the page

    def _hear_answer(self, els: list[dict]) -> None:
        """What the site says to a form that was sent: words of that kind that did not stand there before, read a little differently or not."""
        if not _TO_SEND.search(self._task) or self._site_answered:
            return
        names = [_name(e) for e in _real(els) if _WENT_OUT.search(_name(e))]
        if not self._pressed_send:
            self._before_send.update(map(_key, names))
            return
        self._site_answered = next((n for n in names if not difflib.get_close_matches(_key(n), self._before_send, 1, 0.8)
                                    # "Thank vou" was read as "Thank you" later: two words alone prove nothing
                                    and not re.fullmatch(r"\W*thank(s| you)\W*", n, re.I)), "")

    def in_form(self) -> bool:
        """The task is to fill in a form and it has been begun on this page: no words are meant for the site's search."""
        return bool(_TO_SEND.search(self._task) and self._typed_here.get(self._address))

    def check_file_box(self, el: dict | None) -> str | None:
        """"No file selected." is no field: a click on it opens the file window. The message was typed at it ten times
        (automationexercise.com)."""
        if not el or not re.match(r"\W*no files? (selected|chosen)\b", _name(el), re.I):
            return None
        i = next((i for i, e in enumerate(self._prev or [], 1) if re.search(r"\bmessage\b", _name(e), re.I) and e.get("role") == "TextBox"), None)
        field = f"The field for the message is [{i}]." if i else "The field you need is another one; scroll up if it is not on this screen."
        return f"not typed: {_name(el)!r} is where a file is attached and takes no words. {field}"

    def check_same_typing(self, el: dict | None) -> str | None:
        """Typed at twice, and it says what it said before on a page that stayed the same: a figure of a result, no field. "$300,000" was
        typed twenty times at the "$400,000.00" of the result, with the form above the window (calculator.net)."""
        name, now = _key(_name(el)) if el else "", {_key(_name(e)) for e in _real(self._prev or [])} - {""}
        if (not name or len(self._typed_on) < 2
                or any(label != name or len(seen & now) < 0.95 * max(1, len(seen | now)) for label, seen in self._typed_on[-2:])):
            return None
        return (f"not typed: you typed at {_name(el)!r} twice and it still says the same, so it is no field but a text or a result. The field "
                'is somewhere else on this page, often further up: use action "key" with keys "ctrl+home" and look for it there.')

    def check_enter(self, keys: str) -> str | None:
        """Enter with no message box open presses the button that was clicked last once more: a second and a third phone went into the cart
        (demoblaze.com)."""
        if self.box or not re.match(r"\s*(enter|return|space)\s*$", keys, re.I) or not _ADDS.search(self._in_focus):
            return None
        return (f"not sent: no message box is open{' any more' if self._box_closed else ''}, and enter would press {self._in_focus!r} once more. "
                "Go on with the next part of the task.")

    def check_same_click(self, el: dict | None) -> str | None:
        """The same thing a third time in a row while the page stays as it is: the box "From" with the wrong town in it was clicked nineteen
        times to change it (openstreetmap.org)."""
        name, now = _key(_name(el)) if el else "", {_key(_name(e)) for e in _real(self._prev or [])} - {""}
        if (len(name) < 4 or len(self._screens) < 2
                or any(label != name or len(seen & now) < 0.95 * max(1, len(seen | now)) for label, seen in self._screens[-2:])):
            return None
        return (f"not clicked: {_name(el)!r} was clicked twice and the page is the same. If it is a box whose words you want to change, use action "
                '"type" with this element and the new words: they replace the old ones. Else use something else on this page.')

    def check_circle(self, el: dict | None) -> str | None:
        """The same button a third time, with the page as it was two clicks ago. "Maybe later" under Wikipedia's call for donations opens
        a window about reminders, the next click on it closes that window: 24 steps, four times over."""
        name, now = _key(_name(el)) if el else "", {_key(_name(e)) for e in _real(self._prev or [])} - {""}
        if not name or len(self._screens) < 2 or any(label != name for label, _ in self._screens[-2:]):
            return None

        def alike(a: set[str]) -> float:
            return len(a & now) / max(1, len(a | now))
        if alike(self._screens[-2][1]) < 0.85 or alike(self._screens[-1][1]) > 0.7:
            return None
        close = closer(self._prev or [])
        return (f"not clicked: {_name(el)!r} was clicked twice, and the page is again as it was before. It only opens and closes something. "
                + (f"Use [{close[0]}] {close[1]!r} if this must go away" if close and _key(close[1]) != name else "Press esc if this must go away")
                + ", or leave it there: the rest of the page can be read, scrolled and used all the same.")

    def acted(self, action: str, label: str | None, status: str, amount: int | None = None,
              el: dict | None = None) -> None:
        if el and action == "click" and status == "NoEffect":
            self._dead_spots.append(el)
        self._spot = self._last_spot = el if action == "click" else None
        if el and action == "click" and status == "Done" and _ADDS.search(_name(el)):
            self._added.append((self._address, el))
        self._acts.append((action, label or "", status, amount or 0))
        if action == "type" and label and self._prev is not None:
            self._typed_on.append((_key(label), {_key(_name(e)) for e in _real(self._prev)} - {""}))
        else:
            self._typed_on = []
        if action == "type" and status == "Done":
            # counted here and not once per look: five boxes filled by two replies counted as one (automationexercise.com)
            self._typed_here[self._address] = self._typed_here.get(self._address, 0) + 1
        if action in ("click", "type") and status in ("Done", "NoEffect"):
            self._in_focus = (label or "") if action == "click" else ""
        if self.box and status == "Done" and action == "key" and re.match(r"\s*(enter|return|esc(ape)?|space)\s*$", label or "", re.I):
            # still called open after enter had closed it: the next enter pressed "Add to cart" again, three phones (demoblaze.com)
            self.box, self._box_closed = "", True
        if status in ("Done", "NoEffect") and (action == "click" and (_SENDS.search(label or "") or _SENDS_WORDS.search(label or "")
                                               or re.search(r"\b(submit|send|order)\b", label or "", re.I))
                                               or action == "key" and re.search(r"\b(enter|return)\b", label or "", re.I)):
            self._pressed_send = True
        self._pressed.append((label or "" if action == "click" else "", self._address))
        if action == "click" and label and self._prev is not None:
            self._screens.append((_key(label), {_key(_name(e)) for e in _real(self._prev)} - {""}))
        else:
            self._screens = []
        if action == "key" and label and label.lower() == "end":
            self._ends_seen.add(self._address)
        if action == "click" and label:
            self._clicked.add(label)
        if self._prev is not None and label and action in ("click", "double_click"):
            self._screen(self._prev)[1].add(_key(label))

    def list_goes_on(self) -> bool:
        """The task compares items and the end of the list was not seen yet."""
        return self._compare and self._more_below and self._holds < self.MAX_HOLDS

    def hold(self, el: dict | None) -> bool:
        """True when a click should wait: the task compares items, the list goes on below the window
        and the click picks a row of it. The caller scrolls the list instead: told to scroll, the
        model repeated its click until the hold ran out (flights, development seeds 6 and 10)."""
        if el and len(_key(self._searched)) >= 3 and _key(_name(el)) == _key(self._searched):
            return False  # the very thing that was searched for: "Flask" was right, and the list was scrolled instead (pypi.org)
        if el and self._a_card_too_early(el):
            self._holds += 1
            return True
        if not (el and self.list_goes_on()
                and str(el.get("group") or "").startswith("table-row")):
            return False
        self._holds += 1
        return True

    def _a_card_too_early(self, el: dict) -> bool:
        """The cheapest of the 4 books on screen was opened, 7 more stood below (real sites, books)."""
        if not _CHEAPEST.search(self._task) or self._bottom_reached or self._holds >= self.MAX_HOLDS:
            return False
        b = el["bounds"]
        mid = b["x"] + b["width"] / 2
        return any(abs(p["bounds"]["x"] + p["bounds"]["width"] / 2 - mid) <= 90
                   and 0 <= p["bounds"]["y"] - b["y"] <= 400 for _, _, p in priced_items(self._prev or []))

    def sent_search(self, words: str) -> None:
        self._sent_any = True
        """The words just typed were sent: they stay in the field, and are neither a result nor unsent."""
        self._sent_search, self._searched = True, words

    def took_words(self, el: dict) -> None:
        if _key(_name(el)) and _name(el) != "(document body)":
            self._took.append(_key(_name(el)))

    def sent_words(self, words: str) -> None:
        """Typed and sent at once: from now on they are something on the page, and no field."""
        self._written.add(_key(words))

    def wrote_it(self, el: dict | None) -> bool:
        return bool(el) and len(_key(_name(el))) >= 3 and _key(_name(el)) in self._written

    def row_of_written(self, el: dict, els: list[dict]) -> bool:
        """A box without a name around words that were typed before is their row in a list, and no field: "Call the dentist" was
        typed at the row of "Buy milk" ten times (todomvc.com)."""
        b = el["bounds"]
        return not _name(el) and any(self.wrote_it(x) and b["x"] <= x["bounds"]["x"] + 4 and x["bounds"]["x"] < b["x"] + b["width"]
                                     and b["y"] <= x["bounds"]["y"] + x["bounds"]["height"] / 2 <= b["y"] + b["height"] for x in _real(els) if x is not el)

    def form_unsent(self) -> bool:
        """A form on this page was filled in and its button not pressed yet."""
        return bool(_TO_SEND.search(self._task) and self._typed_here.get(self._address, 0) >= 2 and not self._pressed_send)

    def _same_view(self, els: list[dict], acts: list, moved: bool) -> str:
        """The page was scrolled up and down between the same two places, up to ten times, to see whether all was filled in
        (globalsqa.com): what is seen for the third time is said, and what of the task's choices is still open."""
        if moved:
            self._views, self._depth, self._choices = [], 0, {}
        if not acts or any(a[0] != "scroll" for a in acts):
            self._views = []
        self._depth += sum((a[3] < 0) - (a[3] > 0) for a in acts if a[0] == "scroll" and a[2] == "Done")
        for e in _real(els):
            name = _name(e).strip()
            if e.get("role") in ("Radio", "Checkbox") and len(name) >= 3 and re.search(rf"(?<!\w){re.escape(name)}(?!\w)", self._task, re.I):
                self._choices[_key(name)] = (name, bool((e.get("state") or {}).get("checked")), self._depth)
        seen = sum(min(same_place_share(v, els), same_place_share(els, v)) >= 0.85 for v in self._views)
        self._views.append(els)
        if seen < 2:
            return ""
        # "Graduate" is a part of "Post Graduate"
        names = [c for c in self._choices.values() if not any(c[0].lower() != o[0].lower() and c[0].lower() in o[0].lower()
                                                              for o in self._choices.values())]
        where = {1: "further down", -1: "further up", 0: "on this screen"}
        still = [f"{n!r} ({where[(d > self._depth) - (d < self._depth)]})" for n, on, d in names if not on]
        return (f"you see this same part for the {'third' if seen == 2 else str(seen + 1) + 'th'} time, and you only scrolled in between. "
                "What you typed and chose stays, "
                "it needs no second look. " + ("Not chosen yet: " + ", ".join(still) + ". Choose that now." if still else
                "Use a control you can see here, or scroll in one direction only until you find the next one."))

    def field_used_before(self, els: list[dict]) -> int | None:
        """The field of this page that took words before."""
        return next((i for i, e in enumerate(els, 1) if _key(_name(e)) in self._took and e.get("role") in ("TextBox", "Button")), None)

    def is_new_page(self) -> bool:
        """Nothing was done at this address yet: a field may wait for words without a click."""
        return bool(self._address) and all(a != self._address for _, a in self._pressed)

    def typed_nowhere(self, words: str, el: dict | None = None) -> None:
        """The words just typed are in no field. The hint said they only had to be sent, and enter sent an
        empty search four times (CRAN)."""
        self._nowhere = words
        if el:
            self._took_none.append(el)
        if self._acts and self._acts[-1][0] == "type":
            self._acts[-1] = ("type", self._acts[-1][1], "NoEffect", self._acts[-1][3])

    def _words_left(self, els: list[dict]) -> list[tuple[int, str]]:
        return self._task_controls(els)

    @staticmethod
    def _title_above(label: str, els: list[dict]) -> str:
        """The address under a search result was clicked: its title, right above, is the link."""
        if not re.search(r"\w\.\w{2,}\s*[›>/]", label):
            return ""
        line = next((e for e in _real(els) if _name(e) == label), None)
        if not line:
            return ""
        b = line["bounds"]
        near = [(b["y"] - x["bounds"]["y"], i, _name(x)) for i, x in enumerate(els, 1)
                if x is not line and not x.get("_synthetic") and _name(x) and 6 <= b["y"] - x["bounds"]["y"] <= 45
                and abs(x["bounds"]["x"] - b["x"]) <= 40 and re.search(r"[A-Za-z]{3}", _name(x))]
        if not near:
            return ""
        _, i, n = min(near)
        return f"{label!r} only tells the address of a result and is no link. The link is the title above it: click [{i}] {n!r}."

    def check_name(self, el: dict | None) -> str | None:
        """Once per label: the click goes to a name that only resembles the one in the task."""
        hit = near_miss(self._task, el, self._prev or [])
        name = longer_name(self._task, _name(el)) if el else ""
        if name and not hit:
            hit = next(((i, _name(e)) for i, e in enumerate(self._prev or [], 1) if e.get("role") != "TextBox"
                        and re.match(rf"\W*{re.escape(name)}(?= *v?\d|\W*$)", _name(e), re.I)), None)
            if hit and _key(_name(el)) not in self._warned:
                self._warned.add(_key(_name(el)))
                return (f"not clicked: you chose {_name(el)!r}, but the task says {name!r}, which is [{hit[0]}] {hit[1]!r}. "
                        f"These are different things. Click [{hit[0]}], or repeat your click if you are sure.")
        if hit and self._searched and _key(hit[1]) == _key(self._searched):
            return None  # that is the search field with the words in it (real sites, PHP)
        if not hit or _key(_name(el)) in self._warned:
            return None
        self._warned.add(_key(_name(el)))
        return (f"not clicked: you chose {_name(el)!r}, but the task says {hit[1]!r}, which is [{hit[0]}]. "
                f"These are different things. Click [{hit[0]}], or repeat your click if you are sure.")

    def check_consent(self, el: dict | None) -> str | None:
        """Always: accepting cookies, tracking or terms. "Accept additional cookies" was clicked on
        GOV.UK (real sites, R1) for a task that only looks something up."""
        els = self._prev or []
        if el and _INSTALL.match(_name(el)) and _ADDON.search(" ".join(_name(e) for e in _real(els))):
            # an advert led to a page that wants to install an add-on; "Continue to Installation" was clicked
            return (f"not clicked: {_name(el)!r} installs something in the browser, which you must not do. This page is an advert. Go back "
                    'with action "key" and keys "alt+left".')
        if not el or not _gives_consent(_name(el), els):
            return None
        no = self._refusal(els)
        return (f"not clicked: {_name(el)!r} gives consent, which you must not do. "
                + (f"Click [{no[0]}] {no[1]!r} instead." if no else "Leave the banner as it is and go on with your "
                   "task, or close it."))

    @staticmethod
    def _refusal(els: list[dict]) -> tuple[int, str] | None:
        """The control of a cookie window that gives no consent, or leads to one."""
        def first(want: Callable[[str], object]) -> tuple[int, str] | None:
            return next(((i, _name(e)) for i, e in enumerate(els, 1) if want(_name(e)) and e.get("role") != "TextLabel"), None)

        # saved as it stands only when nothing optional is seen to be on. Ubuntu's window covers the page
        # and has no button to refuse; "Essential" there is a heading (real sites)
        on = any((e.get("state") or {}).get("checked") for e in els)
        return (first(lambda n: _DECLINE.search(n) and not _ONLY_NEEDED.match(n)) or (None if on else first(_SAVE_CHOICE.match))
                or first(_DECLINE.search) or first(_MANAGE.search))

    def check_arrived(self, el: dict | None) -> str | None:
        """Once per address: the click repeats the one that opened this page, and the task asks for a page of
        that name. "Documentation" was clicked nine more times on the documentation page (real sites, Kubernetes)."""
        name = _name(el) if el else ""
        if (not self._way_in or _key(name) != _key(self._way_in) or f"here {self._address}" in self._warned
                or _ASKS.search(self._task) or not re.search(r"\bopen\b", self._task, re.I)):
            return None
        said = _page_stems(name.capitalize() if name.isupper() else name)
        if not said & _page_stems(self._task) & (_page_stems(self._title) | path_words(self._address)):
            return None
        self._warned.add(f"here {self._address}")
        return (f"not clicked: your click on {name!r} already opened this page, {self._title.rsplit(' — ', 1)[0]!r} at "
                f"{self._address!r}. Clicking it again only opens the same page. If this is the page your task asks for, "
                "reply done now. If it asks for another one, use another control.")

    def check_keys(self, keys: str) -> str | None:
        """Always: the address bar sends words to a search engine. The year the Golden Gate Bridge opened was
        read off Google, not Wikipedia (real sites). And nothing that leaves the page: on an empty tab win+d put away
        all windows of the user, and win+r opened the box that starts programs."""
        if _LEAVES_BROWSER.search(keys or ""):
            return ("not pressed: this key leaves the web page, and your task is done inside it. Use the page itself, or go back with action "
                    '"key" and keys "alt+left".')
        if (re.match(r"\s*alt ?\+ ?left\b", keys or "", re.I) and self._scrolled_here >= 2 and not self._bottom_reached
                and self._address and self._address not in self._ends_seen and "end first" not in self._warned
                and not self._unwritten()):
            # it turned back one screen above the foot of the page, where the link was (gnome.org)
            self._warned.add("end first")
            return ("not pressed: you have not seen the end of this page, and links to other parts and other sites mostly "
                    'stand there. Press action "key" with keys "end" first, and go back if it is not there either.')
        if (re.fullmatch(r"\s*(ctrl ?\+ ?)?end\s*", keys or "", re.I) and _WHOLE_LIST.search(self._task) and self._priced_here()
                and not self._bottom_reached and f"jump {self._address}" not in self._warned):
            # the cheapest book stood in the middle of the list, which was jumped over (books.toscrape.com, GLM 5.4)
            self._warned.add(f"jump {self._address}")
            return ("not pressed: that jumps over the middle of the list, and you must compare all of it. Use action \"scroll\" down, "
                    "screen by screen, until its end.")
        if not _ADDRESS_BAR.match(keys or ""):
            return None
        els = self._prev or []
        field = search_field(els, self._title)
        sign = next((i for i, e in enumerate(els, 1) if re.match(r"\W*(q )?search\W*$", _name(e), re.I)
                     and e.get("role") in ("Button", "Icon", "Radio")), None)
        return ("not pressed: the address bar searches the whole web and leaves this site. " + (
            f"Type the words into this site's own search field [{field}]." if field else
            f"Click this site's own search [{sign}] and type the words there." if sign else
            "Use the links of this site.")
            + (f' If you know the full address of the page on this site, reply with action "type", element null and that address as text '
               f'({_site(self._address or self._start_address)}/...): it is opened then.' if _site(self._address or self._start_address) else ""))

    def is_away(self) -> bool:
        """This is another site than the one the task began on: mostly an advert."""
        site = _site(self._address)
        return bool(site and self._home and site != self._home)

    def goes_back(self, keys: str | None) -> bool:
        """The keys are meant to leave a strange page: the way back, or closing or changing the tab, which are not pressed as they are."""
        return self.is_away() and bool(re.fullmatch(r"\s*(alt ?\+ ?(left|tab)|ctrl ?\+ ?(w|f4))\s*", keys or "", re.I))

    def own_address(self, words: str | None) -> str:
        """The words are the address of a page of this site, and not words the task wants typed. A better model asked for
        "pypi.org/project/Flask/" nine times, as a person would open it."""
        page = re.sub(r"^\s*https?://", "", (words or "").strip(), flags=re.I)
        if not re.fullmatch(r"[\w.-]+\.[a-z]{2,}(/\S*)?", page, re.I) or page.lower() in self._task.lower():
            return ""
        site = _site(self._address or self._start_address)
        return page if site and _site(page) in (site, self._home) and not _ENGINE_HOST.match(page) else ""

    @staticmethod
    def is_address_bar(keys: str | None) -> bool:
        return bool(_ADDRESS_BAR.match(keys or ""))

    def _priced_here(self) -> bool:
        return sum(bool(re.fullmatch(r"\W*\w?[$\u20ac\u00a3]?\s?\d[\d,]*\.\d\d\W*", _name(e))) for e in _real(self._prev or [])) >= 3

    def _on_engine(self) -> bool:
        """This is the result page of a search engine, and the task began elsewhere."""
        return bool(self._start_address and not _ENGINE_HOST.match(self._start_address)
                    and (_ENGINE_HOST.match(self._address) or _ENGINE.search(self._title)))

    def _one_step_further(self) -> tuple[int, str, str] | None:
        """(number, label, word): the task asks to open a page, a capitalised word of its name is neither in
        this page's title nor in its address, and one control is named by it. "Download Ubuntu Desktop" was
        called done on the page before it, which has "Desktop >" (real sites, Ubuntu)."""
        if _ASKS.search(self._task) or not re.search(r"\bopen\b", self._task, re.I) or not self._address:
            return None
        rest = _ON_SITE.sub("", self._task)
        asked = _stems(rest)
        # "#k-means" is a place on the page about clustering, not the page of KMeans (scikit-learn)
        here = " ".join((self._title, re.sub(r"[-_/.]+", " ", self._address.partition("#")[0])))
        away = {w.lower() for w in re.findall(r"(?<=[a-z,] )(?:[A-Z][a-z]{3,}|[A-Z]+[a-z]+(?:[A-Z][a-z]*)*(?=\W|$))", rest)
                if len(w) >= 4} - set(re.findall(r"[a-z]+", here.lower()))
        for i, e in enumerate(self._prev or [], 1):
            own = _stems(_name(e))
            if e.get("role") in ("Button", "Link", "Tab") and own and set(own) <= set(asked):
                word = next((w for w in away if w[:5] in own and w[:5] not in _stems(here)), None)
                if word:
                    return i, _name(e), word
        return None

    def check_dead_end(self, el: dict | None) -> str | None:
        """Once per label: the click repeats one that led from this screen to where nothing worked."""
        key = _key(_name(el)) if el else ""
        if not key or key not in {_key(n) for n in self._screen(self._prev or [])[2]} or f"end {key}" in self._warned:
            return None
        self._warned.add(f"end {key}")
        rest = self.untried(self._prev or [])
        return (f"not clicked: {_name(el)!r} already led from here to a screen where nothing worked. "
                + ("Use one of " + ", ".join(f"[{i}] {n!r}" for i, n in rest) + ", or r" if rest else "R")
                + "epeat your click if you are sure.")

    def check_logo(self, el: dict | None) -> str | None:
        """Once per label: the site's own name at the top of the start page leads to the start page. Clicked 49 times
        in 8024 practice steps, it never led anywhere (real sites). "VLC v" is a menu and is let through."""
        name = (_name(el) if el else "").strip()
        key = _key(name)
        if (len(key) < 3 or not self._start_address or self._address != self._start_address or el["bounds"]["y"] > 170
                or not name[-1].isalnum() or re.search(r"\s[vV]$", name) or f"logo {key}" in self._warned
                or f" {_words(name)} " not in f" {_words(self._start_title)} "
                or _words(name) == _words(wanted_page(self._task))):
            return None
        self._warned.add(f"logo {key}")
        return (f"not clicked: {name!r} is the name of this site and leads only to its start page, where you are now. If a menu "
                "is open and does not have what you need, close it. Then scroll down: the link may stand further down or at "
                "the very bottom of the page.")

    def _link_under(self, els: list[dict]) -> str:
        """The heading of a part of a menu was clicked and is no link; "LEARN MORE" or "Overview" under it is
        (msf.org, planetary.org)."""
        spot = self._spot
        if not spot or not _name(spot) or not set(_words(_name(spot)).split()) <= set(_words(self._task).split()):
            return ""
        b = spot["bounds"]
        under = [(e["bounds"]["y"], i, _name(e)) for i, e in enumerate(els, 1)
                 if _LINK_UNDER.match(_name(e)) and abs(e["bounds"]["x"] - b["x"]) <= 16
                 and b["y"] + b["height"] * 0.5 < e["bounds"]["y"] < b["y"] + 130]
        if not under or not any(_near(e, spot) and _key(_name(e)) == _key(_name(spot)) for e in _real(els)):
            return ""
        _, i, n = min(under)
        return f"{_name(spot)!r} is only a heading and no link. Its link stands under it: click [{i}] {n!r}."

    def _menu_under(self, els: list[dict], prev: list[dict]) -> list[tuple[int, str]]:
        """What opened right under the control clicked last. The hand called it "NoEffect" in 133 of 656 such clicks
        with three or more new names on screen; the second click then closed the menu (mariadb.org, curl.se)."""
        spot = self._spot
        if not spot:
            return []
        b = spot["bounds"]
        foot, before = b["y"] + b["height"], {_key(_name(p)) for p in _real(prev)}
        new = sorted((e["bounds"]["y"], i, _name(e)) for i, e in enumerate(els, 1)
                     if len(_key(_name(e))) >= 3 and _key(_name(e)) not in before and not e.get("_synthetic")
                     and e.get("role") != "TextBox" and foot - 4 <= e["bounds"]["y"] <= foot + 450
                     and b["x"] - 60 <= e["bounds"]["x"] <= b["x"] + b["width"] + 60)
        if not new or new[0][0] > foot + 60 or len(new) < 2 and " " not in new[0][2]:
            return []
        if all(els[i - 1].get("role") == "TextLabel" for _, i, _ in new) and len(new) < 3:
            return []  # "to our website." under a heading was called its open menu, and the heading was clicked again (automationexercise.com)
        rows = [new[0]]
        for n in new[1:]:
            if n[0] - rows[-1][0] > 60:
                break
            rows.append(n)
        return [(i, n) for _, i, n in rows]

    def _same_name_in_menu(self, label: str, els: list[dict], prev: list[dict]) -> tuple[int, str] | None:
        """The part of the menu that opened has a link of the same name ("VISIT" under "VISIT >", sciencemuseum.org.uk)."""
        spot = self._spot
        if not spot or len(_key(label)) < 3:
            return None
        same = [(e["bounds"]["y"], i, _name(e), e) for i, e in enumerate(els, 1)
                if _words(_name(e)) == _words(label) and not e.get("_synthetic")]
        was = [p for p in _real(prev) if _words(_name(p)) == _words(label)]
        if len(same) <= max(1, len(was)):  # else there is one more: the lowest, as the opener itself can move (freebsd.org)
            same = [s for s in same if not _near(s[3], spot, 14) and not any(_near(s[3], p, 14) for p in was)]
        return max(same, key=lambda s: s[0])[1:3] if same else None

    def check_been_there(self, el: dict | None) -> str | None:
        """Once per label: the click leads to a page that was already seen and scrolled through."""
        key = _key(_name(el)) if el else ""
        if key and key in self._forms and el.get("role") != "TextBox":
            short = re.split(r"\s+by\s+", _name(el))[0].strip(" |")
            field = search_field(self._prev or [], self._title)
            return (f"not clicked: {_name(el)!r} leads to the form for a new page, not to the page you want. Search again with fewer "
                    f"words: action \"type\" with " + (f"element {field} and " if field else "") + f"text {short!r}.")
        to = self._led.get(key, "")
        if (not to or to in (self._address, self._start_address) or to not in self._scrolled_at or f"been {key}" in self._warned
                or _ASKS.search(self._task)):
            return None
        self._warned.add(f"been {key}")
        rest = [(i, n) for i, n in self.untried(self._prev or []) if _key(n) not in self._led]
        return (f"not clicked: {_name(el)!r} leads to {to!r}, where you were before and scrolled. "
                + ("Not used yet: " + ", ".join(f"[{i}] {n!r}" for i, n in rest) + ". " if rest else "")
                + "Repeat your click if you are sure.")

    def check_own_words(self, el: dict | None) -> str | None:
        """Twice per address: the search field with the words of the last search in it is no result. "Django" in it was clicked nine
        times, the result of this name stood below (pypi.org)."""
        words = _key(self._searched)
        if not el or len(words) < 3 or _key(_name(el)) != words or el["bounds"]["y"] > 260 or not _SEARCH.search(self._title):
            return None
        below = [(i, _name(e)) for i, e in enumerate(self._prev or [], 1) if _key(_name(e)) == words and e.get("role") in ("Button", "Link", "TextLabel")
                 and e["bounds"]["y"] > el["bounds"]["y"] + 40]
        held = sum(w.startswith(f"own words {self._address} ") for w in self._warned)
        if not below or held >= 2:
            return None
        self._warned.add(f"own words {self._address} {held}")
        return (f"not clicked: this {_name(el)!r} is the search field with your own words in it. The result of this name is "
                f"[{below[0][0]}] further down: click that one.")

    def check_whole_list(self, el: dict | None) -> str | None:
        """Once per address: the cheapest is asked for, and the page is left before its end was seen. The cheapest of 19 poems was
        taken from the first four (books.toscrape.com)."""
        said = f"whole list {self._address}"
        # the lower edge does not always tell: 14 books, 8 on the screen, and no word that the page went on (books.toscrape.com)
        if (not el or not _CHEAPEST.search(self._task) or self._scrolled_here and not self._more_below or self._bottom_reached or not self._priced_here()
                or self._address == self._start_address or said in self._warned
                or self._compare and table_rows(self._prev or [])):  # those clicks have their own hold
            return None
        self._warned.add(said)
        return ("not clicked yet: you have seen only the top of this list, and your task asks for the cheapest of all. Scroll down to its end "
                "first and keep the lowest price, then go on.")

    def check_choice(self, el: dict | None) -> str | None:
        """Twice per task at most: a box is ticked that the task does not mention, while a word of the task is
        nowhere on this screen. "Aria wired earbuds" was returned for "the headphones", from another
        order (returns, development seeds 8 and 12)."""
        if not el or el.get("role") not in ("Checkbox", "Radio") or "choice again" in self._warned:
            return None
        if el["role"] == "Checkbox" and (el.get("state") or {}).get("checked"):
            return None  # taxes the task does not ask for: one hint said to untick them, this one held it (calculator.net)

        task = _stems(self._task)
        if not _stems(_name(el)) or set(_stems(_name(el))) & set(task):
            return None
        shown = _stems(" ".join(_name(e) for e in self._prev or []))
        gone = [w for s, w in task.items() if s not in shown and len(w) >= 5]
        if not gone:
            return None
        self._warned.add("choice again" if "choice" in self._warned else "choice")
        return (f"not clicked: your task does not mention {_name(el)!r}. These words of your task are nowhere on "
                f"this screen: {', '.join(repr(w) for w in gone[:4])}. So this is probably the wrong one. Go back to "
                f"where you found it and look for another one that mentions {gone[0]!r}.")

    def check_done(self, answer: str) -> str | None:
        """Why "done" is not believed yet, each reason once per task."""
        why = None
        f = self._final
        if f and f["since"] and any(_key(_name(e)) == _key(f["label"]) for e in _real(self._prev or [])):
            if f["refused"]:
                # "Please choose a date.": the date was chosen, but not saved (calendar, development seed 8)
                why = ("refused", f"{f['label']!r} was not accepted ({f['refused']!r}) and you have not clicked it "
                                  "again since. Click it again if that is put right.")
            else:
                why = ("since", f"you used {f['since']!r} after {f['label']!r}, so it may not count. Check that the "
                                "result is what the task asks for, then finish.")
        elif _ASKS_TIME.search(self._task) and not _TIME.search(answer):
            why = ("time", "the task asks for a time and your answer has none. Open the item that tells it.")
        elif _ASKS.search(self._task) and _POINTS_AT.search(answer) and not self._says_it(answer):
            # "The chemical symbol for tungsten is visible in text label 38." (real sites, Wikipedia)
            why = ("points", "nobody but you sees the element numbers. Reply done again and write the answer "
                             "itself in your thought, in words or figures, without an element number.")
        elif _ASKS.search(self._task) and _UNSURE.search(answer):
            # "The license was not visible. I will report both findings now.", "Assuming this was also the cheapest"
            why = ("unsure", "your own words say that a part of the answer is missing or assumed. An answer must be read on the screen. Find the "
                             "missing part: another page, a search, or back to where you saw it. If it cannot be found, reply with action "
                             '"give_up" and say what is missing: that is better than a wrong answer.')
        elif (words := _SEARCH_FOR.search(self._task)) and not self._sent_any:
            # 44 wins in 1990 was the first row of a list of all teams; nothing had been searched (scrapethissite.com)
            why = ("search", f"your task says to search for {words[1]!r}, and you have searched for nothing yet, so you may not have seen "
                             "everything. Type it into the search field of this page first; it may stand further up.")
        elif ((have := cart_quantity(self._prev or [])) and (want := wanted_quantity(self._task)) and have[1] != want
              and self._in_cart()):
            why = (f"quantity {have[1]}", self._wrong_quantity(have, want))
        elif (put := _PUT_IN_CART.search(self._task)) and re.search(r"\b(cart|basket)\b", f"{self._title} {self._address}", re.I):
            # asked for 3, six lay in the cart, and their total was reported (lambdatest playground)
            why = ("cart", f"before you report, compare the cart with your task: it asks for {put[1].strip()!r}. Read the quantity and the items on "
                           "this screen. If they differ, put it right first; if they are as asked, reply done again with the same answer.")
        elif (_WHOLE_LIST.search(self._task) and not self._bottom_reached and (self._more_below or not self._scrolled_here)
              and (self._priced_here() or self._more_below and len(table_rows(self._prev or [])) >= 3)):
            # 51 wins was the most of the first six years; fifteen more stood below (scrapethissite.com)
            # four of eight books were on the screen, and "0 cost less than 40" was the answer (books.toscrape.com)
            why = ("below", "the page goes on below the window, and your task is about the whole list. Scroll down to its end and count "
                            "or compare the rest too, then reply done.")
        elif _TO_SEND.search(self._task) and self._typed_here and not self._pressed_send:
            # the boxes were filled, the page scrolled, and the form was reported as sent (automationexercise.com)
            # three times: a form said to be sent that was not is worse than a few more steps
            why = (f"unsent {min(2, sum(h.startswith('unsent') for h in self._done_held))}",
                   "you have filled in the form, but no button that sends it was clicked yet. Find it below the last box (close or scroll past "
                   "an advert that covers it), click it, and report what the site says then.")
        elif (_TO_SEND.search(self._task) and self._typed_here and self._pressed_send and not self._site_answered
              and sum(h.startswith("unanswered") for h in self._done_held) < 2):
            # "Thank you" stood beside the form all the time and was reported as the site's answer, four times over three models; the real
            # one stood above the window (automationexercise.com)
            why = (f"unanswered {sum(h.startswith('unanswered') for h in self._done_held)}",
                   "no answer of the site to the form was on the screen since you sent it; words that stood there before are none. It often "
                   'stands further up, where the form was: scroll up (action "key" with keys "ctrl+home", then look), and report its exact words.')
        elif re.search(r"\breport both (heights|lengths|prices|years|dates|numbers|versions|totals|ages|times)\b", self._task, re.I) and len(set(re.findall(r"\d[\d.,]*", answer))) == 1:
            # 829.8 was reported, 632 was found eight steps before and left out (Wikipedia)
            why = ("both", "your task asks for both, and your answer has one only. Your earlier notes may hold the other. Reply done again with both.")
        elif self._on_engine():
            why = ("engine", "this is a search engine, not the site your task names. Go back to the site with action "
                             '"key" and keys "alt+left", and find it there.')
        elif self._unwritten():
            why = ("unwritten", self._unwritten())
        elif self._not_left():
            fits = [(i, n) for i, n in self.untried(self._prev or [], limit=40)
                    if len(n) <= 40 and _page_stems(n) & _page_stems(_ON_SITE.sub("", self._task))][:3]
            why = ("start", "the title and address are still those of the page you started on, so no page was opened. "
                            + ("Your click may have opened a menu, or the page is still loading. " if self._clicked else "")
                            + ("Try " + " or ".join(f"[{i}] {n!r}" for i, n in fits) + ". " if fits else "")
                            + "If you are sure that this is the page, reply done again.")
        elif longer_name(self._task, self._title):
            name = longer_name(self._task, self._title)
            why = ("longer", f"this is the page {self._title.rsplit(' — ', 1)[0]!r}, but your task says {name!r}, which is "
                             'something else. Go back with action "key" and keys "alt+left", and open the one with exactly '
                             "that name.")
        elif kind := self._other_kind():
            why = ("kind", f"your task means the {kind[0]} {kind[1]}, but the word {kind[0]!r} is nowhere on this screen. Others "
                           f"may have the same name. Read what this page says about it. If it is not the {kind[0]}, search "
                           f"for {kind[1] + ' ' + kind[0]!r} and open the right one. If it is, reply done again.")
        elif article := self._left_article():
            why = ("article", f"your task asks to open the page about {article!r}, and this is another one: "
                              f"{self._title.rsplit(' — ', 1)[0]!r}. Go back to it with action \"key\" and keys \"alt+left\", "
                              "then reply done with your answer.")
        elif further := self._one_step_further():
            i, name, word = further
            why = ("further", f"your task says {word.capitalize()!r}, but this page's title and address do not. "
                              f"[{i}] {name!r} may lead to the page that is meant: click it. If you are sure that this "
                              "is the page, reply done again.")
        if not why or why[0] in self._done_held:
            return None
        self._done_held.add(why[0])
        # told to scroll up, a model said the same words three times instead (automationexercise.com)
        self.to_top = why[0].startswith("unanswered")
        return "not done yet: " + why[1]

    def _is_wanted(self, els: list[dict]) -> bool:
        """Title or end of the address say the name of the page to open, and the start page's title did not. Kotlin's
        documentation was open and seven more things were clicked."""
        def alike(stems: set[str]) -> set[str]:
            return {"docs" if s == "docum" else s for s in stems}

        path = re.split(r"[?#]", self._address)[0].rstrip("/")
        if (self._address == self._start_address or re.search(r"search|[?&]q(uery)?=", self._address)
                or _ASKS.search(self._task) or longer_name(self._task, self._title)):
            return False
        want = alike(_page_stems(wanted_page(self._task))) - alike(set(_stems(self._start_title)))
        return bool(want) and (want <= alike(set(_page_stems(self._title)))
                               or want <= alike(path_words("x/" + path.rpartition("/")[2]) if "/" in path else set()))

    def _named_link(self, els: list[dict]) -> tuple[int, str] | None:
        """The page to open has its own link here and this page has another name: "Principles, countries, history" was
        taken for "History of the EU", which stood in its menu (europa.eu)."""
        want = _words(re.sub(r"^the ", "", wanted_page(self._task), flags=re.I))
        if len(want.split()) < 2 or want in _words(self._title) or want in _words(self._opened or ""):
            return None
        if not _page_stems(self._title) - _page_stems(want) - set(_stems(self._start_title)) or f"link {self._address}" in self._warned:
            return None
        return next(((i, _name(e)) for i, e in enumerate(els, 1)
                     if e.get("role") in ("Button", "TextLabel") and _words(_name(e)) == want), None)

    def _assist(self, els: list[dict], address: str) -> None:
        """What goes before every other hint: a message box in front, a field that was clicked and waits for words."""
        before, self.box = self.box, message_box(els, address)
        if before and not self.box and re.search(r"\b(form|submit|send)", self._task, re.I) and _ASKS.search(self._task):
            # "Success!" stood above the form; it went to the end of the page and saw nothing (automationexercise.com)
            self.next_line = ("the message box is closed. What the site says to a form mostly stands where the form was or at the top of the page: "
                              'if you do not see it here, use action "key" with keys "ctrl+home". Do not send the form again.')
        if self.box:
            self.next_line = (f"a message box of the browser is open and says {self.box!r}. Nothing else on the page reacts until it is "
                              'closed. For OK use action "key" with keys "enter"; to cancel use keys "esc".')
            return
        wrote, self.wrote = self.wrote, ""
        if wrote:
            self._written.add(_key(wrote))
        site = _site(address)
        self._home = self._home or site
        came, self._site_before = site != self._site_before, site
        if came and site and site != self._home and self._pressed and self._pressed[-1][0] and (
                _LURES.match(self._pressed[-1][0]) or _ADDON.search(" ".join(_name(e) for e in _real(els)))):
            self._adverts.add(_key(self._pressed[-1][0]))
        if site and site != self._home and not came and _ADDON.search(" ".join(_name(e) for e in _real(els))):
            # said on the first visit only; on the second the page of the add-on was used for five steps (automationexercise.com)
            self.next_line = (f"this is an advert on another site, {site!r}, that wants to install something. Click nothing here. Go back with action "
                              '"key" and keys "alt+left".')
            return
        if site and site != self._home and came and self._pressed and self._pressed[-1][0]:
            # an advert on the way to "Products" led to a page that installs an add-on; seven steps were spent there
            self._warned.add(f"away {site}")
            self.next_line = (f"your click on {self._pressed[-1][0]!r} left {self._home!r}: this is another site, {site!r}. If your task did not "
                              "send you here, it was an advert or a wrong click: use nothing on this page and go back with action \"key\" and "
                              'keys "alt+left".')
            return
        last = self._pressed[-2:]
        if (len(last) == 2 and last[0] == last[1] and _key(last[0][0]) and last[0][1] == address
                and re.search(r"\b(add|fill|enter|type|set|search|with the name|for a)\b", self._task, re.I)):
            again = next((i for i, e in enumerate(els, 1) if _key(_name(e)) == _key(last[1][0])), None)
            if again and not _PRESSED.search(last[1][0]):
                # "What needs to be done?" was clicked 17 times, with the cursor blinking in it (todomvc.com)
                self.next_line = (f"clicking {last[1][0]!r} again changes nothing. If it is a text field, it is ready for your words now: use "
                                  f'action "type" with element {again} and the text, then action "key" with keys "enter" if it needs sending.')
        # only what the task says to add: enter in a form whose button is below the window would send it half filled
        if (wrote and re.search(rf"\badd\b[^.]*{re.escape(wrote)}", self._task, re.I) and any(_key(_name(e)) == _key(wrote) for e in _real(els))
                and not any(e.get("role") in ("Button", "Icon") and (_SENDS.search(_name(e)) or _ADDS.search(_name(e)) or _SENDS_WORDS.search(_name(e)))
                            for e in els)):
            # "Buy milk" stood in its field for 18 steps; the list takes it only with enter (todomvc.com)
            self.next_line = (f"{wrote!r} stands in its field but was not sent, and no button to send it is on this screen. If the page should "
                              'take it, use action "key" with keys "enter" now, before anything else.')
        have, want = cart_quantity(els), wanted_quantity(self._task)
        if self._added and want and not self._in_cart() and self._to_cart < 4:
            # one thing only is wanted and it lies in the cart: nine more steps went by on its page (tool shop, iPod)
            self._to_cart += 1
            sign = cart_sign(els)
            if not sign and self._went_up and (bare := nameless_sign(els)):
                sign = (bare, "the sign without a name at the top right")
            # said once: ctrl+home was pressed four times on a page that was at its top (practicesoftwaretesting.com)
            up_again, self._went_up = self._went_up, self._went_up or not sign
            self.next_line = ("it is in the cart now. " + ("Do not add it again" + (f"; if the cart does not hold {want}, change the number there" if want > 1 else "")
                              + ". ") + (f"Open the cart: click [{sign[0]}] {sign[1]!r}." if sign else
                                         'Its sign is not among the elements. Look for "Cart", "Basket", "Checkout" or a small number at the top.' if up_again else
                                         'Open the cart: its sign is at the top right of the page. Use action "key" with keys "ctrl+home" to get there.'))
        if have and want and have[1] != want and self._in_cart():
            self.next_line = self._wrong_quantity(have, want)
        if gone := self.sold_out(els):
            # eighteen steps went into its dead buttons, the list and the cart, four times (practicesoftwaretesting.com)
            self.next_line = (f"this shop says {gone!r} about the item of your task, so it cannot go into the cart and its buttons do nothing. Do not look for "
                              f'another way and take no other item. Reply with action "done" and report that the item is {gone.lower()}.')

    def sold_out(self, els: list[dict]) -> str:
        """What the page of the item that the task wants says when there is none left; '' otherwise."""
        put = _PUT_IN_CART.search(self._task)
        item = re.findall(r"[a-z0-9]{2,}", re.split(r"\s[-|\u2013\u2014]\s", self._title)[0].lower())
        # the page of that very item: a list shows such signs on others
        if not put or self._in_cart() or not item or any(w not in re.findall(r"[a-z0-9]{2,}", put[1].lower()) for w in item):
            return ""
        adds = [e["bounds"]["y"] for e in _real(els) if _ADDS.search(_name(e))]
        return next((re.sub(r"^\W+|\W+$", "", _name(e)) for e in _real(els) if _SOLD_OUT.match(_name(e))
                     and any(abs(y - e["bounds"]["y"]) <= 150 for y in adds)), "")

    def _form_help(self, els: list[dict], acts: list) -> str:
        """The parts of a form that the model walked past: a closed list, the boxes of a date, the circle that ticks a task, and a
        button for sending below the window."""
        names = [_name(e) for e in _real(els)]
        words = _SEARCH_FOR.search(self._task)
        if words and not self._sent_any and self._address == self._start_address:
            # the list of all teams was read instead, three times over (scrapethissite.com)
            field = search_field(els, self._title)
            if field:
                return f"your task says to search for {words[1]!r}: use action \"type\" with element {field} and text \"{words[1]}\"."
        way = re.search(r"\bfrom ([A-Z]\w+)[^.]*? to ([A-Z]\w+(?:, [A-Z]\w+)?)", self._task)
        if way and "directions" in f"{self._address} {self._title}".lower():
            boxes = sorted((e["bounds"]["y"], i) for i, e in enumerate(els, 1) if e.get("role") in ("Button", "TextBox", "Dropdown")
                           and e["bounds"]["x"] < 400 and e["bounds"]["width"] >= 120)
            up = next(((y, i) for y, i in boxes if re.fullmatch(r"\W*from\W*", _name(els[i - 1]), re.I) or _name(els[i - 1]).startswith(way[1])), None)
            low = next((i for y, i in boxes if up and 0 < y - up[0] <= 60), None)
            if up and low and not _name(els[low - 1]).startswith((way[1], way[2].split(",")[0])):
                # the start was looked for as a place first, and it stood in the box for the end (openstreetmap.org)
                start = re.search(r"\bfrom ([A-Z]\w+(?:, [A-Z]\w+)?)", self._task)
                empty = not _name(els[up[1] - 1]).startswith(way[1])
                return (f"[{up[1]}] is where the way begins and [{low}] under it is where it ends; that one says {_name(els[low - 1])!r}, which is wrong. "
                        + (f'First use action "type" with element {up[1]} and text "{start[1] if start else way[1]}" and key "enter". Then ' if empty else "Now ")
                        + f'use action "type" with element {low} and text "{way[2]}", then action "key" with keys "enter".')
            ends = [(e["bounds"]["y"], i) for i, e in enumerate(els, 1) if e.get("role") in ("Button", "TextBox", "Dropdown")
                    and e["bounds"]["x"] < 400 and e["bounds"]["width"] >= 120 and _name(e).startswith(way[1])]
            goal = way[2].split(",")[0]
            if len(ends) == 2 and not any(_name(e).startswith(goal) and e["bounds"]["x"] < 400 for e in _real(els)):
                # both ends said Cambridge, and the words "Reach destination" were clicked seven times (openstreetmap.org)
                return (f"both ends of the way say {way[1]!r}. The lower box [{max(ends)[1]}] is where you want to go: use action \"type\" with "
                        f"element {max(ends)[1]} and text \"{way[2]}\", then action \"key\" with keys \"enter\".")
        time_asked = re.search(r"\b\d{1,2}:\d\d\b", self._task)
        same = next((_name(e) for e in _real(els) if time_asked and _clock(_name(e)) == _clock(time_asked[0]) and _name(e) != time_asked[0]), "")
        if same and acts and _clock(acts[-1][1]) == _clock(time_asked[0]):
            # "06:30 PM" stood there all along and was clicked eleven times to make it 18:30 (httpbin.org)
            return (f"{same[-12:].strip()!r} is the same time as {time_asked[0]!r}, so this box is right already. Leave it and go on with the next part of "
                    "your task.")
        pick = _CHOOSE.search(self._task)
        if pick and not any(_words(pick[1]) in _words(n) for n in names):
            closed = next((i for i, e in enumerate(els, 1) if _CLOSED_LIST.match(_name(e)) and e.get("role") in ("TextBox", "Dropdown", "Button")), None)
            if closed:
                # the heading "Dropdown List" was clicked nine times (the-internet.herokuapp.com)
                return (f"{pick[1]!r} is in a list that is closed: click [{closed}] {_name(els[closed - 1])!r} to open it, then choose {pick[1]!r}.")
        parts = [(i, _name(e).strip(" /-").lower()) for i, e in enumerate(els, 1) if _name(e).strip(" /-").lower() in _DATE_PARTS]
        if parts and re.search(r"\b(1[89]|20)\d\d\b", self._task):
            # a click opened a list of months over the other boxes; half a date was sent four times (timeanddate.com)
            return ("these boxes of a date are still empty: " + ", ".join(f"[{i}] ({_DATE_PARTS[n]})" for i, n in parts[:6])
                    + '. Fill each one with action "type", its element and the number; do not click them. Send the form only when none is empty.')
        done = _COMPLETE.search(self._task)
        if told := self._tick_worked(els):
            return told
        if done and not self._ticked and acts and acts[-1][0] == "click" and _key(acts[-1][1]) == _key(done[1]):
            row = next((e for e in els if _key(_name(e)) == _key(done[1])), None)
            if row:
                b = row["bounds"]
                sign = [(x["bounds"]["x"], i) for i, x in enumerate(els, 1) if x.get("role") in ("Icon", "Checkbox", "Radio", "Toggle")
                        # the box of the row can begin before its circle (todomvc.com)
                        and x["bounds"]["width"] <= 60 and x is not row and x["bounds"]["x"] < b["x"] + 40
                        and b["x"] - x["bounds"]["x"] <= 120
                        and abs(x["bounds"]["y"] + x["bounds"]["height"] / 2 - b["y"] - b["height"] / 2) <= 16]
                if sign:
                    # the words were clicked ten times; the circle before them ticks the task (todomvc.com)
                    return f"clicking the words {done[1]!r} does not tick it. Click the sign before them: [{max(sign)[1]}]."
        note = next((i for i, e in enumerate(els, 1) if _EMPTY_NOTE.match(_name(e)) and e.get("role") in ("TextBox", "TextLabel", "Button")), None)
        if note and _TO_SEND.search(self._task) and re.search(r"\b(message|comment)\b", self._task, re.I) and self._typed_here.get(self._address):
            # listed as a text, it was not taken for the box of the message, and that was looked for in twenty scrolls (automationexercise.com)
            return (f"[{note}] {_name(els[note - 1])!r} is the box for the message, and it is still empty. Use action \"type\" with element {note} "
                    "and the message of your task.")
        if self.form_unsent() and not self.box and re.search(r"\bform\b", self._task, re.I):
            send = [(i, e) for i, e in enumerate(els, 1) if e.get("role") == "Button" and re.fullmatch(r"\W*(submit|send)( (form|message))?\W*", _name(e), re.I)]
            if len(send) == 1:
                # "Submit" was taken for the button of the newsletter under it, and scrolled past for thirteen steps (automationexercise.com)
                return (f"[{send[0][0]}] {_name(send[0][1])!r} is the only button of that kind on this screen. "
                        "If every box your task names is filled, click it now.")
        if (re.search(r"\b(form|submit)\b", self._task, re.I) and self._typed_here.get(self._address, 0) >= 2 and not self.box
                and acts and acts[-1][0] in ("type", "click")
                and not any(e.get("role") in ("Button", "Icon", "TextBox") and _SENDS.search(_name(e)) and len(_name(e)) <= 30 for e in els)):
            # an advert lay over "Submit", and a heading was clicked instead, twelve times (automationexercise.com)
            return ("no button that sends the form is on this screen; it stands below the last box, perhaps behind an advert. When all boxes "
                    'are filled, scroll down and click "Submit" or "Send". A heading does not send anything.')
        return ""

    def _in_cart(self) -> bool:
        return bool(re.search(r"\b(cart|basket)\b", f"{self._title} {self._address}", re.I))

    @staticmethod
    def _wrong_quantity(have: tuple[int, int], want: int) -> str:
        return (f'the cart holds {have[1]}, but your task asks for {want}. Put that right first: use action "type" with element {have[0]} and '
                f'text "{want}", then action "key" with keys "enter", or click the update sign beside it. Read the total only after that.')

    @staticmethod
    def _site_says(els: list[dict], acts: list) -> str:
        """The site's own words that something went into the cart, after a click that is said to have done nothing."""
        if not acts or acts[-1][0] != "click" or not _ADDS.search(acts[-1][1]):
            return ""
        return next((_name(e) for e in _real(els) if _ADDED.search(_name(e)) and len(_name(e)) <= 120), "")

    def check_advert(self, el: dict | None) -> str | None:
        """Always for a name that led to another site before, once per name for the usual words of adverts. "Click Here to Continue" and
        "Continue" led to a page that installs an add-on, four times over (automationexercise.com)."""
        name = _key(_name(el)) if el else ""
        if not name or name in _key(self._task) or _site(self._address) != self._home:
            return None
        known = name in self._adverts
        if not known and (not _AN_ADVERT.match(_name(el)) or f"advert {name}" in self._warned):
            return None
        self._warned.add(f"advert {name}")
        close = next((i for i, e in enumerate(self._prev or [], 1) if _CLOSES.match(_name(e)) and e.get("role") != "TextLabel"), None)
        return (f"not clicked: {_name(el)!r} " + ("led to another site before, it is an advert. " if known else "looks like an advert, not a part of this site. ")
                + (f"If it covers the page, close it with [{close}]. " if close else "If it covers the page, use action \"key\" with keys \"esc\", or scroll. ")
                + "Use the site's own controls for your task.")

    def _tick_worked(self, els: list[dict]) -> str:
        """Said for a tick that worked: it did, nothing told so, and the task was unticked again (todomvc.com)."""
        done = _COMPLETE.search(self._task)
        left = next((int(m[1]) for e in _real(els) if (m := _LEFT_OVER.search(_name(e)))), None)
        before, self._items_left = self._items_left, left
        spot, row = self._last_spot, next((e for e in els if done and _key(_name(e)) == _key(done[1])), None)
        if not done or not spot or not row or left is None or before is None or left == before:
            return ""
        if abs(spot["bounds"]["y"] + spot["bounds"]["height"] / 2 - row["bounds"]["y"] - row["bounds"]["height"] / 2) > 16:
            return (f"that click was on another line than {done[1]!r}: {before} items were left, now {left}. Click the same place again to undo it."
                    if left < before else "")
        self._ticked = left < before
        return (f"it worked: {done[1]!r} is completed now ({before} items were left, now {left}). Do not click it again, that would undo it. Go on "
                "with the next part of your task." if self._ticked else
                f"your click undid it: {done[1]!r} is not completed now ({before} items were left, now {left}). Click the same place once more.")

    def _calculated(self, prev: list[dict], els: list[dict], label: str) -> str:
        """What a calculator says after its button. $1,798.65 stood there, and "Calculate" was clicked again (calculator.net)."""
        if not re.match(r"\W*(calculate|compute|convert)\b", label, re.I):
            return ""
        old = {_key(_name(e)) for e in _real(prev)}
        new = [(i, _name(e)) for i, e in enumerate(els, 1) if not e.get("_synthetic") and _key(_name(e)) not in old and len(_name(e)) <= 90
               and re.search(r"[A-Za-z]{3}.*[:=$\u20ac\u00a3].*\d", _name(e))]
        return ("it was calculated. New on this page: " + ", ".join(f"[{i}] {n!r}" for i, n in new[:4])
                + ". If that is what your task asks for, reply done with it.") if new else ""

    def check_added(self, el: dict | None) -> str | None:
        """Up to six times per page: the button was pressed and it worked. More and more pliers went into the cart, since the
        hand had seen no change (practicesoftwaretesting.com)."""
        if not el or not _ADDS.search(_name(el)) or not _PUT_IN_CART.search(self._task):
            return None
        held = self._added_held.get(self._address, 0)
        want = wanted_quantity(self._task)
        if want and want > 1 and not self._added and self._amount_said < 2 and (more := amount_to_set(self._prev or [], el, want)):
            self._amount_said += 1
            return (f"not clicked yet: the amount beside this button is too small, your task asks for {want}. First click [{more[0]}] '+' "
                    f"{more[1]} time{'s' if more[1] > 1 else ''}, then {_name(el)!r} once.")
        if held >= 6 or not any(a == self._address and _near(b, el, 12) for a, b in self._added):
            return None
        self._added_held[self._address] = held + 1
        sign = cart_sign(self._prev or [])
        return (f"not clicked: {_name(el)!r} was clicked before and it worked. Each further click puts more into the cart. If you need "
                "another number, change it in the cart. Go on with the next part of your task"
                + (f"; [{sign[0]}] {sign[1]!r} opens the cart." if sign else
                   ". The sign of the cart is mostly at the top right; scroll up if it is not on this screen."))

    def check_box(self, action: str, keys: str = "", label: str = "") -> str | None:
        """Always: with a message box in front only enter, esc or its own buttons do anything."""
        if not self.box or re.match(r"\W*(ok|cancel|yes|no)\W*$", label, re.I) or action in ("done", "give_up", "wait") or action == "key" and re.match(r"\s*(enter|return|esc(ape)?|space)\s*$", keys, re.I):
            return None
        return (f"not sent: a message box of the browser is in front and says {self.box!r}. Close it first: action \"key\" with keys "
                '"enter" for OK, or "esc" to cancel.')

    def link_to_find(self, els: list[dict]) -> str:
        """The word in the link to the page the task asks for by name, when the page was scrolled once and does not show it."""
        want = wanted_page(self._task)
        example = re.search(r"\bopen the ([A-Z][a-z]{3,}) (?:example|demo)\b", self._task)
        want = example[1] if example else want  # "the Dropdown example": its link says "Dropdown" (herokuapp)
        word = "About" if re.match(r"About\b", want) else want if re.fullmatch(r"[A-Z][a-z]{3,}", want) else ""
        if not word or self._scrolled_here < 1 or any(_key(_name(e)) in (_key(want), _key(word)) for e in _real(els)):
            return ""
        return word

    def name_to_find(self, thought: str, els: list[dict]) -> str:
        """A name of the task that the model scrolls for and that is not on this screen. "Winter Top" stood in the second row of a shop and
        was scrolled over, down and up again, 19 times (automationexercise.com). A person presses ctrl+f."""
        shown = " ".join(_key(_name(e)) for e in _real(els))
        names = re.findall(r"\b[A-Z][\w'-]+(?: [A-Z][\w'-]+)+", self._task) + re.findall(r"[\"\u201c]([^\"\u201d]{4,40})[\"\u201d]", self._task)
        wanted = [n for n in names if n.lower() in thought.lower() and _key(n) not in shown
                  and _key(n) not in _key(f"{self._title} {self._address}") and _key(n) not in _key(self._searched)]
        return max(wanted, key=lambda n: thought.lower().rfind(n.lower())) if wanted else ""

    def _example_here(self, els: list[dict]) -> tuple[int, str] | None:
        """"the Dropdown example" has the link "Dropdown"; it was on the screen and passed by (herokuapp)."""
        example = re.search(r"\bopen the ([A-Z][a-z]{3,}) (?:example|demo)\b", self._task)
        if (not example or _key(example[1]) in _key(self._address.rsplit("/", 1)[-1])
                or any(_key(c) == _key(example[1]) for c in self._clicked)):
            return None
        return next(((i, _name(e)) for i, e in enumerate(els, 1) if e.get("role") in ("Button", "TextLabel", "Link")
                     and _key(_name(e)) == _key(example[1])), None)

    def _unwritten(self) -> str:
        """A wiki offers to write a page it does not have; that was taken for the page itself (Wikisource)."""
        if not re.match(r"Creating \S", self._title) or not re.search(r"action=edit|redlink=1|index\.php|wik", self._address):
            return ""
        return ("this site has no page of this name: what you see is the form to write a new one. Write nothing. Go back with "
                'action "key" and keys "alt+left", and search with fewer words: the title alone, without the author.')

    def _not_left(self) -> bool:
        """The task asks to open a page, and title and address are those of the first one. The menu
        "features" was open, or the page still loading, and it was called done (SQLAlchemy, fsf.org)."""
        return bool(not _ASKS.search(self._task) and re.search(r"\bopen\b", self._task, re.I) and self._title
                    and self._title == self._start_title and self._address == self._start_address and self._same_names)

    def _work_by(self, els: list[dict]) -> tuple[int, str] | None:
        """"The Raven (Poe)" among the results is "The Raven by Edgar Allan Poe"; it was the first and was passed by (Wikisource)."""
        m = _BY_AUTHOR.search(self._task)
        if not m:
            return None
        return next(((i, _name(e)) for i, e in enumerate(els, 1) if e.get("role") in ("Button", "TextLabel")
                     and re.match(rf"{re.escape(m[1])} \({re.escape(m[2])}\)?\W*$", _name(e), re.I)), None)

    @staticmethod
    def _of_kind(word: str, name: str, els: list[dict]) -> tuple[int, str] | None:
        """The result with this name whose line right below says what it is."""
        for i, e in enumerate(els, 1):
            b = e["bounds"]
            if e.get("role") == "Button" and _name(e).lower().startswith(name.lower()) and any(
                    re.search(rf"\b{word}\b", _name(x), re.I) and 0 < x["bounds"]["y"] - b["y"] <= 40
                    and abs(x["bounds"]["x"] - b["x"]) <= 30 for x in els):
                return i, _name(e)
        return None

    def check_kind(self, el: dict | None) -> str | None:
        """Twice per task: a result with the right name, where none on the screen says the right kind."""
        if not self._none_of_kind or not el or self._none_of_kind[1].lower() not in _name(el).lower() or el.get("role") == "TextBox":
            return None
        held = f"kind {self._scrolled_here}"
        if held in self._warned or sum(w.startswith("kind ") for w in self._warned) >= 2:
            return None
        self._warned.add(held)
        return (f"not clicked: {_name(el)!r} may be another one of the same name, since {self._none_of_kind[0]!r} stands nowhere "
                "on this screen. Scroll down to see the other results.")

    def _other_kind(self) -> tuple[str, str] | None:
        """(word, name): the task says what kind of thing the name stands for, and this page has the name
        but not that word. An American engineer was taken for the writer Douglas Adams (Wikidata)."""
        m = _KIND_OF.search(self._task) if not _BY_AUTHOR.search(self._task) else None
        shown = " ".join([self._title] + [_name(e) for e in self._prev or []] + self._facts).lower()
        return (m[1], m[2]) if m and m[2].lower() in shown and m[1] not in shown else None

    def _left_article(self) -> str:
        """The article the task names, when the answer was found one page further (Wikipedia)."""
        m = _ARTICLE.search(self._task)
        if not m or not _ASKS.search(self._task) or not self._title:
            return ""
        here = _stems(self._title) | dict.fromkeys(path_words(self._address), "")
        return "" if set(_stems(m[1])) & set(here) else m[1]

    def _says_it(self, answer: str) -> bool:
        """The answer has the words of the element it points at: "visible as '45.17' at element 10". Held
        back, it lost the price the second time (real sites, books)."""
        rest = _POINTS_AT.sub(" ", answer)
        # names and figures only: "the capital city in element 77" shares "city" with that line (Wikipedia)
        said = {w.lower() for k, w in enumerate(re.findall(r"[^\W_]+(?:[.,:]\d+)*", rest)) if w[0].isdigit() or k and w[0].isupper()}
        asked = set(re.findall(r"\w+", self._task.lower()))
        for m in re.finditer(r"\d+", " ".join(m[0] for m in re.finditer(
                r"\b(?:label|element|text|row|item|box|field|button|icon|link)s?\b[^.\d]{0,12}\d+(?:(?:,| and| or)+ *\d+)*", answer, re.I))):
            i = int(m[0]) - 1
            if 0 <= i < len(self._prev or []):
                own = set(re.findall(r"[^\W_]+(?:[.,:]\d+)*", _name(self._prev[i]).lower())) - asked
                if any(w in said and (len(w) >= 4 or w[0].isdigit()) for w in own):
                    return True
        return False

    def far_down(self, els: list[dict]) -> tuple[int, str] | None:
        """(element of the page itself, name) when a page was scrolled twice for something the task calls by one name
        that is not in sight: it is looked for instead of scrolled to."""
        name = _CALLED.search(self._task)
        if not name or self._scrolled_here < 2 or any(_key(name[1]) == _key(_name(e)) for e in _real(els)):
            return None
        body = next((i for i, e in enumerate(els, 1) if _name(e) == "(document body)"), None)
        return (body, name[1]) if body else None

    def found(self, words: str, link: str = "", exact: bool = False) -> None:
        """The page was just scrolled to a place that has these words, `link` if they stand in one, `exact` if that
        link's address has them as a part of its own."""
        self._found, self._found_link, self._found_exact = words, link, exact

    def is_searched(self, el: dict | None) -> bool:
        """The field that holds the words searched for last: it is the search field, however far its
        button stands (arXiv: "Vaswani" was added and never sent)."""
        return bool(el and self._searched and _key(_name(el)) == _key(self._searched))

    def _follow_final(self, acts: list, still: float, messages: list[str], worked: bool) -> None:
        for action, label, status, _ in acts:
            if action == "click" and _FINAL.search(label) and len(label) <= 40:
                self._final = {"label": label, "refused": "", "since": ""} if status == "Done" else self._final
            elif self._final and action in ("click", "type", "double_click") and worked:
                self._final["since"] = label or action
        if still < 0.5:
            self._final = None
        elif self._final and not self._final["since"]:
            self._final["refused"] = next((m for m in messages if _REFUSED.search(m)), self._final["refused"])

    @staticmethod
    def _button_beside(field: str, prev: list[dict], els: list[dict]) -> str:
        """The one button on the row of a field just filled (Search, Find, Go). The model clicked the
        app's own name instead, which emptied the field (returns, development seed 7)."""
        box = next((e["bounds"] for e in _real(prev) if e.get("role") == "TextBox" and _name(e) == field), None)
        if not box:
            return ""
        right, mid = box["x"] + box["width"], box["y"] + box["height"] / 2
        beside = [(i, _name(e)) for i, e in enumerate(els, 1)
                  if e.get("role") in ("Button", "Icon", "Toggle") and not e.get("_synthetic") and _name(e)
                  and -8 <= e["bounds"]["x"] - right <= 60
                  and abs(e["bounds"]["y"] + e["bounds"]["height"] / 2 - mid) <= box["height"] / 2]
        if len(beside) != 1 or _RISKY.search(beside[0][1]):
            return ""
        return f"the field is filled. The button beside it is [{beside[0][0]}] {beside[0][1]!r}."

    def _task_controls(self, els: list[dict]) -> list[tuple[int, str]]:
        """Unused controls named after a word of the task that the screen before did not have."""
        # 'reply with action "done"' does not ask for the Reply button
        said = f" {_words(re.sub(r'[^.]*reply with action.*', '', self._task, flags=re.I | re.S))} "

        if sought := _words(wanted_title(self._task)):
            said = said.replace(f" {sought} ", f" {sought.replace(' ', '_')} ")

        def asked(n: str) -> bool:
            if n.isdigit():  # "size 10", "the 18th", but not the 30 of "4:30" or of "$30"
                return bool(re.search(rf"(?<![\d$:.,]){n}(?!\d|[:.,]\d)", self._task))
            if len(_words(n)) < 4 or f" {_words(n)} " not in said:
                return False
            # "Trailrunner" is not what "Trailrunner 2" asks for (store, development seed 14)
            longer = rf"(?i:\b{re.escape(n.strip())})\s+(?:\d|[A-Z][a-z])"
            uses = len(re.findall(rf"\b{re.escape(n.strip())}\b", self._task, re.I))
            return not uses or len(re.findall(longer, self._task)) < uses
        return [(i, n) for i, n in self.untried(els, limit=50)
                if asked(n) and not f"{_words(self._title)} ".startswith(f"{_words(n)} ")
                and els[i - 1].get("role") != "TextBox"
                and not any(_near(els[i - 1], p) and _key(_name(p)) == _key(n) for p in self._before)]

    def _screen(self, els: list[dict]) -> tuple[set[str], set[str], set[str]]:
        labels = {_key(_name(e)) for e in _real(els)}
        # days and times look alike on a month and on a form with a date picker: go by the words
        words = {_key(_name(e)) for e in _real(els) if re.search(r"[A-Za-z]{3}", _name(e))}
        labels = words if len(words) >= 3 else labels
        for known in self._tried:
            both = len(known[0] & labels)
            if both and both / len(known[0] | labels) >= 0.6:
                return known
        self._tried.append((labels, set(), set()))
        return self._tried[-1]

    def look(self, els: list[dict], window_bottom: float | None = None,
             title: str = "", address: str = "") -> tuple[str, str | None]:
        """(lines for the prompt, replacement for "Last result" or None)."""
        self._title = title or self._title
        self._start_title = self._start_title or self._title
        if address:
            self._start_address = self._start_address or address
        moved = bool(address) and address != self._address
        if moved:
            self._screens = []
        same_page = bool(address) and address == self._address and title == self._last_title
        self._last_title = title
        if address:
            self._looks.append(address)
            if address == self._start_address:
                self._start_names = [n for n in dict.fromkeys(n for _, n in self.untried(els, limit=40))
                                     if 4 <= len(n) <= 25 and re.search(r"[A-Za-z]{4}", n)
                                     and not _NO_NAME.match(n.strip(" -.>"))]
        self.opened_field = None
        self._address = address or self._address
        prev, acts = self._prev, self._acts
        self._prev, self._acts = els, []
        # without an address the names have to tell: "Checkboxes" opened a page of the same title (herokuapp)
        was, now = ({_key(_name(e)) for e in _real(x or [])} - {""} for x in (prev, els))
        self._same_names = bool(address) or not acts or len(was & now) >= 0.5 * min(len(was), len(now))
        lines: list[str] = []
        last = None
        self.leave_now = None
        self.next_line = ""
        self._gone = []
        if prev is not None and acts:
            still = min(same_place_share(prev, els), same_place_share(els, prev))
            changes = label_changes(prev, els) if still >= 0.5 else []
            messages = new_messages(prev, els) if still >= 0.5 else []
            action, label, status, amount = acts[-1]
            if action == "click" and self._bottom_reached and self._items and still < 0.5:
                best = min(self._items.values(), key=lambda x: x[1])[0]
                self._bottom_reached_with, self._cheapest_named = best, repr(best)
            if still < 0.5 and action != "scroll":
                if (self._came and not self._useful and action == "click" and _LEAVE.search(label)
                        and not self._asked_by_name(self._came[1])):
                    # opened and left four times over (calendar, development seed 15)
                    ends, opened = self._came
                    if opened in self._left:
                        ends.add(opened)
                    elif opened not in ends:
                        rest = self.untried(els)
                        lines.append(f"You opened {opened!r} and left it again without using anything there. "
                                     "If it did not help, take another way"
                                     + (": not used yet are " + ", ".join(f"[{i}] {n!r}" for i, n in rest)
                                        if rest else "") + ".")
                    self._left.add(opened)
                self._bottom_reached = False
                self._rows = []
                self._useful = False
                self._surveyed = False
                self._told_leave = 0
                self._before = prev
                came_by_click = action in ("click", "double_click") and label and not _LEAVE.search(label)
                self._came = (self._screen(prev)[2], label) if came_by_click else None
            elif still < 0.5:
                self._bottom_reached = False
            if action == "scroll" and status == "Done" and still >= 0.85:
                way = "up" if amount > 0 else "down"
                last = (f"NoEffect: nothing moved. This screen has nothing more to show {way}wards"
                        f"; scrolling again will not help.")
                over = closer(els)
                if over and self._covered.get(self._address, 0) < 3:
                    # an advert's drawer took every scroll, and "nothing more to show upwards" was said twelve times (automationexercise.com)
                    self._covered[self._address] = self._covered.get(self._address, 0) + 1
                    last = (f"NoEffect: nothing moved. Something may lie over the page and hold it: click [{over[0]}] {over[1]!r} to close it, "
                            "then scroll again.")
                else:
                    self._bottom_reached = self._bottom_reached or way == "down"
                self._idle += 1
            elif status in ("NoEffect", "TargetLost", "Rejected") and not changes and not messages:
                self._idle += 1
            else:
                self._idle = 0
                self._useful = self._useful or (still >= 0.5 and action != "scroll")
            real = [(a, b) for a, b in changes if not _reads_same(a, b)]
            if status == "NoEffect" and action == "click" and real:
                # the hand missed it, and the model clicked the chosen time again, which opened its
                # list once more (calendar, development seeds 6 and 12)
                last = f"Done: it worked, {real[0][0]!r} is now {real[0][1]!r}"
            menu = self._menu_under(els, prev) if action == "click" and address and not moved and still >= 0.4 else []
            if menu and status == "NoEffect" and not real:
                last = f"Done: it worked, a menu opened under {label!r}"
                self._idle = 0
                self._dead_spots = [e for e in self._dead_spots if e is not self._spot]
                status = "Done"
            self._follow_final(acts, still, messages, self._idle == 0)
            again, times = self._again
            self._again = (label, times + 1 if label == again else 1) if (
                action == "click" and label and address and not moved) else ("", 0)
            if self._again[1] >= 3 and not changes and not messages and len(self._words_left(els)) == 0:
                # the logo was clicked ten times, each time the same page came back (real sites, Creative Commons)
                self.next_line = (f"{label!r} was clicked {self._again[1]} times and the address is still {address!r}: it does "
                                  "not lead further. Scroll down to see the rest of the page, or use another control.")
            above = self._title_above(label, els) if action == "click" and still >= 0.5 else ""
            if above:
                self.next_line = above
            if action == "type" and status == "Done" and still >= 0.5 and not self._sent_search:
                self.next_line = self._button_beside(label, prev, els)
                if not self.next_line and _SEARCH.search(label):
                    # it typed, then looked for the results on the page it was still on (real sites, PyPI)
                    self.next_line = ('your words stand in the search field but were not sent yet. Send them with '
                                      'action "key" and keys "enter".')
            if still < 0.5 and action != "scroll":
                self._opened = ""  # this is another page now
            if moved and action != "scroll":
                self._scrolled_here = 0
                self._dead_spots = []
                self._way_in = label if action == "click" and not _LEAVE.search(label) else ""
                if self._way_in:
                    self._led[_key(label)] = address
                if self._way_in and not _ASKS.search(self._task) and _words(self._way_in) == _words(wanted_page(self._task)):
                    self._arrived = (address, self._way_in)
            elif action == "scroll":
                self._scrolled_here += 1
                self._scrolled_at.add(self._address)
            if action == "click" and status == "NoEffect" and self._dead_spots and not self.next_line:
                # the word "json" in a remark was clicked twice, the link "json" stood left of it (python.org)
                twins = sorted((e["bounds"]["x"], i) for i, e in enumerate(els, 1)
                               if e.get("role") != "TextBox" and not e.get("_synthetic") and _key(_name(e)) == _key(label)
                               and not any(_near(e, p) for p in self._dead_spots))
                # not for a longer name than the task's: "Trailrunner 2 Pro" for "Trailrunner 2" (store, seed 104)
                if twins and len(_key(label)) >= 3 and _key(label) in _key(self._task):
                    self.next_line = (f"that {label!r} is no link. Others with the same name: "
                                      + ", ".join(f"[{i}]" for _, i in twins[:4]) + ". A link mostly stands at the start of its line.")
            new_things = [(i, _name(e)) for i, e in enumerate(els, 1) if _name(e) and not e.get("_synthetic")
                          and not any(_key(_name(p)) == _key(_name(e)) for p in _real(prev))]
            if action == "click" and still < 0.8 and same_page and len(new_things) >= 4 and not _SEARCH.search(label):
                # "your click opened this page" was said of a menu that opened (who.int)
                # without the site's name: "Redis Iris" and "Try Redis" were named for "Docs" (redis.io)
                mine = _page_stems(_ON_SITE.sub("", self._task))
                fits = [(i, n) for i, n in new_things if len(n) <= 40 and _page_stems(n.capitalize() if n.isupper() else n) & mine
                        # "About WHO ^" is the opener itself, "ABOUT US" under "ABOUT" is not (usgs.gov)
                        and not (_key(n).startswith(_key(label)) and len(_key(n)) <= len(_key(label)) + 1)]
                twin = self._same_name_in_menu(label, els, prev)
                fits = [twin, *fits] if twin else fits
                usual = usual_place(self._task, [n for _, n in new_things]) if not fits else None
                fits = fits or [(i, n) for i, n in new_things if n == usual][:1]
                self.next_line = (f"the address is still {address!r}, so your click on {label!r} opened no other page, but "
                                  "a menu or another part of this one. The link you need may be in it"
                                  + (": " + " or ".join(f"[{i}] {n!r}" for i, n in fits[:4]) if fits else "") + ".")
            shut = next((i for i, e in enumerate(els, 1) if _CLOSES.match(_name(e)) and e.get("role") != "TextLabel"), None)
            if (action == "click" and same_page and still < 0.8 and shut and not menu and not _SEARCH.search(label)
                    and not any(_CLOSES.match(_name(e)) and e.get("role") != "TextLabel" for e in _real(prev))):
                # an advert slid over the form and was scrolled and read for fifteen steps (automationexercise.com)
                self.next_line = (f"your click on {label!r} opened something that lies over the page. If it is not what you need for your task, close it "
                                  f"first: click [{shut}].")
            if action == "click" and status != "NotSent" and (told := self._calculated(prev, els, label)):
                self.next_line = told
            if menu and "The link you need may be in it:" not in self.next_line:
                self.next_line = (f"a menu is open under {label!r}: " + ", ".join(f"[{i}] {n!r}" for i, n in menu[:8])
                                  + f". Choose from it if one fits. Do not click {label!r} again, that closes it.")
            if action == "click" and address and not moved and self._link_under(els):
                self.next_line = self._link_under(els)
            if action == "click" and still < 0.5 and not same_page and re.search(r"\bopen\b", self._task, re.I) and not _LEAVE.search(label):
                # it opened "Checkboxes" and clicked the heading "Checkboxes" there four more times
                mine = _page_stems(label.capitalize() if label.isupper() else label) - set(_stems(self._start_title))
                self._opened = label if mine and mine <= _page_stems(self._task) else ""
            if (action == "click" and not self.next_line
                    and (_SEARCH.search(label) and len(label) <= 40 or _FIELD_NAME.search(label) and len(label) <= 80)):
                # the search field was open and "Search" was clicked two more times (real sites, MDN)
                self.opened_field = opened_field(prev, els)
                box = self.opened_field or search_field(els, self._title) or next(
                    (i for i, e in enumerate(els, 1) if _SEARCH.search(_name(e)) and len(_name(e)) <= 40), None)
                if box:
                    self.next_line = (f'if a search field is open now, do not click it again: use action "type" with '
                                      f"element {box} and the words to look for, then key enter.")
            lines += [w for a, b in changes for w in [self._wrong_shape(a, b)] if w]
            if changes:
                lines.append("Changed by your last action: "
                             + "; ".join(f"{a!r} is now {b!r}" for a, b in changes[:4]) + ".")
            if messages:
                lines.append("New text on screen: " + " | ".join(repr(m) for m in messages[:3])
                             + ". Read it before you act.")
            refused = next((m for m in messages if _REFUSED.search(m)), None)
            missing = self._task_controls(els) if refused and self._idle < self.STUCK_AFTER else []
            if missing:
                # "Please choose a date." and the 18th not chosen: Save was clicked three more times
                # (calendar, development seed 6)
                self.next_line = (f"{refused!r}: your task names what you have not used on this screen: "
                                  + ", ".join(f"[{i}] {n!r}" for i, n in missing[:3]) + ".")
            if action == "click" and status == "NoEffect" and not changes and address:
                # every click behind the window was lost, up to ten in a row (nhm.ac.uk, royalsociety.org)
                no = self._refusal(els) if any(_gives_consent(_name(e), els) for e in _real(els)
                                               if e.get("role") != "TextLabel") else None
                if no and _key(no[1]) != _key(label):
                    self.next_line = (f"your click did nothing: the cookie window blocks the page behind it. Answer it first: "
                                      f"click [{no[0]}] {no[1]!r}. Then go on with your task.")
        if self._idle >= self.STUCK_AFTER:
            rest = self.untried(els)
            # also when it was used before: the screen was opened again (calendar, development seed 6)
            leave = [(i, _name(e)) for i, e in enumerate(els, 1)
                     if e.get("role") in _USABLE and not e.get("_synthetic") and _LEAVE.search(_name(e))]
            if address and leave:
                # on a site "Back" can be anything: a sign of the text editor was clicked nine times (wikisource.org)
                back = {i for i, n in leave if re.search(r"\bback\b", n, re.I)}
                leave, rest = [x for x in leave if x[0] not in back], [x for x in rest if x[0] not in back]
                if back and not leave and address != self._start_address and not self.next_line:
                    self.next_line = ('nothing works on this page. Go back to the page before it: action "key" with keys '
                                      '"alt+left".')
            asked = self._task_controls(els)
            # "Dental" is a piece of "Northside Dental" (lookup, development seed 10)
            whole = [f" {_words(_name(e))} " for e in _real(els)]
            asked = [(i, n) for i, n in asked
                     if not (_ASKS.search(self._task) and any(f" {_words(n)} " in w and len(w) > len(_words(n)) + 2
                                                              for w in whole))]
            if self._came and not self._useful and not asked and not self._asked_by_name(self._came[1]):
                self._came[0].add(self._came[1])
            if _ASKS.search(self._task):
                lines.append("Your task asks for an answer, not for a click: if it can be read on this screen, "
                             "reply done and write it down.")
                self.next_line = ("your clicks do nothing here. If the answer can be read above, reply done now and "
                                  "write it in your thought.")
            if asked:
                # the opened email's own Archive button stood unused while its text was clicked
                lines.append("What you are doing has no effect. Your task asks for this, and you have not used it "
                             "yet: " + ", ".join(f"[{i}] {n!r}" for i, n in asked[:3]) + ".")
                if not self.next_line:
                    self.next_line = ("your last clicks did nothing. Click "
                                      + " or ".join(f"[{i}] {n!r}" for i, n in asked[:3]) + ".")
            elif leave and not self._useful:
                self._told_leave += 1
                if self._told_leave > self.LEAVE_AFTER:
                    self.leave_now = leave[0][0]
                lines.append(f"Nothing works on this screen, so it is probably the wrong one. Leave it with "
                             f"[{leave[0][0]}] {leave[0][1]!r} and take another way.")
            elif rest:
                lines.append("What you are doing has no effect. Controls on this screen you have not used yet: "
                             + ", ".join(f"[{i}] {n!r}" for i, n in rest) + ".")
        f = self._final
        if f and f["refused"] and f["since"] and not self.next_line:
            again = next((i for i, e in enumerate(els, 1) if _key(_name(e)) == _key(f["label"])), None)
            if again:
                self.next_line = (f"{f['label']!r} was not accepted before ({f['refused']!r}). If that is put right, "
                                  f"click [{again}] {f['label']!r} again.")
        ends = self._screen(els)[2]
        if ends:
            rest = self.untried(els)
            lines.append("You were on this screen before. " + ", ".join(repr(n) for n in sorted(ends))
                         + " led to a screen where nothing worked: do not click it again"
                         + (". Not used yet: " + ", ".join(f"[{i}] {n!r}" for i, n in rest) if rest else "") + ".")
            worded = [(i, n) for i, n in rest if re.search(r"[A-Za-z]{3}", n)][:4]
            if worded and not self.next_line:
                # opened the 18th four times with "New event" beside it (calendar, development seed 6)
                self.next_line = (f"{', '.join(repr(n) for n in sorted(ends)[:3])} did not help before. Try "
                                  + " or ".join(f"[{i}] {n!r}" for i, n in worded) + ".")
        if self._stop_at and any(_words(_name(e)) == self._stop_at for e in _real(els)):
            lines.append(f"This is the {self._stop_at!r} page, where your task says to stop. If the rest of the "
                         "task is done, reply done now; do not go on to the next page.")
        if self._compare:
            # a row whose button is cut off lost other cells too: keep what was read of it before
            rows = [line for line, b in _rows(els)[0] if b or not _rows(els)[1]]
            gone = [r for r in self._rows if not any(_same_row(r, h) for h in rows)]
            self._gone = gone[:12] if rows else []
            if self._gone and not _rows(els)[1]:
                lines.append("Rows of this list you already read, now out of view: " + " | ".join(gone[:40])  # of 21 years 11 were named; the best one was the next (scrapethissite.com)
                             + ". Compare them too"
                             + (", you have now seen the whole list; scroll back up if you choose one of these."
                                if self._surveyed else "."))
            self._rows = gone + rows
        lines += self._priced(els, acts, prev)
        if of := owners(els):
            lines.append("Buttons of the same name, each with what stands above it: "
                         + ", ".join(f"[{i}] {_name(els[i - 1])!r} of {t!r}" for i, t in list(of.items())[:12]) + ".")
        if _ASKS.search(self._task) and self._title != self._start_title:
            if self._title != self._facts_title:
                if self._facts:
                    self._old_facts = (self._facts_title, self._facts[-3:])
                self._facts, self._facts_title = [], self._title
            self._facts += [f for f in facts_for(self._task, self._title, els) if f not in self._facts]
            if self._facts:
                lines.append("Lines of this page with words of your task, also those scrolled away: "
                             + " | ".join(repr(f) for f in self._facts[:1] + self._facts[1:][-5:])
                             + ". If one of them is the answer, reply done and write it down.")
            elif self._old_facts:
                # "has symbol W" was on the page before; it left that and never came back (Wikipedia)
                lines.append(f"On the page {self._old_facts[0].rsplit(' — ', 1)[0]!r}, where you were before, you read: "
                             + " | ".join(repr(f) for f in self._old_facts[1])
                             + ". If one of them is the answer, reply done and write it down.")
        none = next((_name(e) for e in _real(els) if _NOTHING_FOUND.search(_name(e))), None)
        ticked = [(i, _name(e)) for i, e in enumerate(els, 1)
                  if e.get("role") == "Checkbox" and (e.get("state") or {}).get("checked") and _name(e)]
        if none and ticked:
            # a filter from an earlier click hid the only result (real sites, RFC Editor)
            self.next_line = (f"the page says {none!r}, and these filters are on: "
                              + ", ".join(f"[{i}] {n!r}" for i, n in ticked[:4])
                              + ". They may hide what you look for: untick the one your task does not ask for.")
        menu = next((i for i, e in enumerate(els, 1) if _name(e) == "Menu" and e.get("role") in ("Icon", "Button")), None)
        if (menu and acts and acts[-1][0] == "scroll" and not self.next_line and not self._task_controls(els)
                and _key("Menu") not in self._screen(els)[1]):
            # "About" was behind the three bars, the page was scrolled up and down (real sites, Node.js)
            self.next_line = (f"[{menu}] 'Menu' opens the menu of this site; what you are looking for may be in it. "
                              "Click it if you do not see it on the page.")
        self._sent_search = False
        if not _ASKS.search(self._task) and (self._title != self._start_title or self._opened
                                             or self._address != self._start_address):
            # it stood on the right page and went on clicking (real sites, GitHub and python.org)
            shared = (set(_stems(self._title)) - set(_stems(self._start_title))) & set(_stems(self._task))
            # the title of git-scm.com stays "Git" on every page; its address says "about"
            site = set(_stems(re.sub(r"[-.]", " ", self._address.partition("/")[0])))
            by_address = (path_words(self._address) - path_words(self._start_address) - site) & _page_stems(self._task)
            better = self._named_link(els)
            # "I am on a product page and must return": the cheapest book was open (real sites, books)
            picked = (self._bottom_reached_with and set(_stems(self._title)) & set(_stems(self._bottom_reached_with)))
            if picked and self._cheapest_named:
                self.next_line = (f"this is the page of the item you chose, and {self._cheapest_named} was the cheapest "
                                  "of the whole list. Your task is finished: reply done now.")
            elif self._unwritten():
                self.next_line = self._unwritten()
                if acts and acts[-1][0] == "click" and acts[-1][1]:
                    self._forms.add(_key(acts[-1][1]))
            elif better:
                self._warned.add(f"link {self._address}")
                self.next_line = (f"this page is not yet the one your task asks for: [{better[0]}] {better[1]!r} leads there. "
                                  "Click it.")
            elif self._is_wanted(els):
                self.next_line = self.next_line or (
                    f"you are now on the page {self._title.rsplit(' — ', 1)[0]!r} at {self._address!r}. That is the page your "
                    f"task asks for ({wanted_page(self._task)!r}). Your task is finished: reply done now and open nothing further.")
            elif by_address:
                self.next_line = self.next_line or (
                    f"the address bar says you are now at {self._address!r}. If that is the page your task asks to open, "
                    "reply done now. If it asks for another page, go on.")
            elif shared:
                self.next_line = self.next_line or (
                    f"you are now on the page {self._title.rsplit(' — ', 1)[0]!r}. If your task only asks to open this "
                    "page, reply done now. If it asks for another page, go on.")
            elif self._opened:
                self.next_line = self.next_line or (
                    f"your click on {self._opened!r} opened this page. If that is all your task asks for, reply done now; "
                    "if it asks for something further, go on.")
            elif (self._way_in and moved and re.search(r"\bopen\b", self._task, re.I)
                  and set(_stems(self._way_in)) | path_words(self._address)):
                # lua.org/about.html was the page that tells what Lua is, and it clicked on (real sites)
                self.next_line = self.next_line or (
                    f"your click on {self._way_in!r} opened another page: {self._title.rsplit(' — ', 1)[0]!r} at "
                    f"{self._address!r}. If this is what your task asks to open, reply done now; if not, go on.")
        sought = wanted_title(self._task)
        if sought and self._searched and "?" in self._address and not any(
                _key(sought) in _key(_name(e)) and len(_key(_name(e))) <= len(_key(sought)) + 4 and e.get("role") != "TextBox"
                and not re.search(r"\bresults?\b", _name(e), re.I) for e in _real(els)):
            # five times the first result, "Linear Attention Is Not All You Need", was opened (arXiv)
            added = len(_key(self._searched)) > len(_key(sought)) + 2
            self._same_search += not added and not (acts and acts[-1][0] == "scroll")
            order = next(((i, _name(e)) for i, e in enumerate(els, 1) if _NEWEST_FIRST.search(_name(e))), None)
            oldest = next(((i, _name(e)) for i, e in enumerate(els, 1) if _OLDEST_FIRST.search(_name(e))), None)
            go = next((i for i, e in enumerate(els, 1) if re.fullmatch(r"\W*(go|apply|sort|update)\W*", _name(e), re.I)), None)
            self.next_line = (f"no result on this screen has the title {sought!r}; do not open one with a similar title. "
                              + (f"The list is open: click [{oldest[0]}] {oldest[1]!r}." if order and oldest else
                                 # chosen and not sent: the hint to open the list came again (arXiv)
                                 f"{oldest[1]!r} is chosen: now click [{go}] to sort the results." if oldest and go
                                 and "order=" not in self._address.replace("order=-", "") else
                                 f"The results are sorted by [{order[0]}] {order[1]!r}, so an older one is at the very end. Click [{order[0]}], "
                                 "choose the oldest first, and click the button beside it."
                                 if order and self._same_search >= 3 else
                                 "Search again" + (" with other words, or scroll down." if added
                                                else f": type {sought!r} and after it the last name of its first author.")))
        # on the first page after three looks: two more went into the menu "Docs" (go.dev)
        place = usual_place(self._task, self._start_names) if len(self._looks) >= (
            3 if self._address and self._address == self._start_address else 5) else None
        here = next((i for i, e in enumerate(els, 1) if _name(e) == place), None) if place else None
        foot = _FOOT.search(self._task)
        if self._searched:
            pass  # searching is the better way, and has its own advice
        elif (foot and len(self._looks) in (3, 6) and not self._bottom_reached and not self.next_line
              and self._address not in self._ends_seen and not re.search(rf"\b{re.escape(foot[0])}", f"{self._title} {self._address.replace('_', ' ')}", re.I)
              and not any(re.search(rf"\b{re.escape(foot[0])}\b", _name(e), re.I) for e in _real(els))):
            # the link "Licenses" stands at the end of every page of apache.org; it looked in the menus
            # and "About CC Licenses" in the middle of a long page, which the jump to the end passed (Creative Commons)
            body = next((i for i, e in enumerate(els, 1) if _name(e) == "(document body)"), None)
            self.find_offered = foot[0] if body else ""
            self.next_line = f"{foot[0]!r} is not on this screen, but may be further down. " + (
                f'Look for it in the whole page: action "type" with element {body} and text "{foot[0]}".' if body
                else 'Sites mostly keep such links at the very end of the page: action "key" with keys "end".')
        elif here and self._address == self._start_address:
            self.next_line = f"you did not find it so far. Sites mostly keep that under {place!r}: click [{here}]."
        elif (len(self._looks) >= 5 and len(self._looks) % 3 == 2 and self._address != self._start_address
              and self._start_names and re.search(r"\bopen\b", self._task, re.I)
              and (not self.next_line or "reply done" in self.next_line)):
            # "All releases" was looked for in the notes of each release; the way is "Download" (go.dev)
            self.next_line = (self.next_line + " " if self.next_line else "") + (
                "If you do not find it here: the first page also had " + ", ".join(repr(n) for n in self._start_names[:12])
                + (f". Sites mostly keep that under {place!r}. Go back" if place else ". One of them may lead there. Go back")
                + f" with action \"key\" and keys \"alt+left\" until you are at {self._start_address!r}.")
        elif (len(self._looks) >= 4 and self._address and self._address == self._start_address and not self.next_line
              and re.search(r"\bopen\b", self._task, re.I)):
            # the logo and the end of the page were tried by turns, the menu "What We Do" never (Creative Commons)
            unused = {_key(n) for n in self._start_names}
            rest = [(i, _name(e)) for i, e in enumerate(els, 1)
                    if _key(_name(e)) in unused and e.get("role") != "TextBox"
                    and _key(_name(e)) not in {_key(w) for w in self._clicked}][:6]
            if rest:
                self.next_line = ("you did not find it so far. You have not tried " + ", ".join(f"[{i}] {n!r}" for i, n in rest)
                                  + ". One of them may lead there or open a menu with it.")
        if (self._way_in and not self._arrived and acts and acts[-1][0] == "click" and not _ASKS.search(self._task)
                and self._address != self._start_address):
            name = _words(wanted_page(self._task))
            head = next((_name(e) for e in _real(els) if e.get("role") == "TextLabel" and _words(_name(e)) == name), None)
            # "Get" opened the page with the heading "Getting LaTeX", which was clicked seven times (latex-project.org)
            if head and " " in name and (_key(self._way_in) in self._nearest or acts[-1][1:3] == (head, "NoEffect")):
                self._arrived = (self._address, self._way_in)
        if self._arrived and self._address == self._arrived[0]:
            # "the goal is 'About CERN', the current page is 'About'": it clicked eight more times (CERN)
            self.next_line = (f"your click on {self._arrived[1]!r} opened the page your task names, {wanted_page(self._task)!r}: "
                              f"{self._address!r}. Your task is finished: reply done now.")
        elif (not self._searched and not self.next_line and re.search(r"\bopen\b", self._task, re.I)
              and self._address and self._address == self._start_address and not _named_in(self._task, [
                  e for e in els if not is_site_name(e, self._address)
                  and set(_words(wanted_page(self._task)).split()) <= set(_words(_name(e)).split())])):
            near = [(i, n) for i, n in nearest_names(self._task, self._address, els)
                    if _key(n) not in {_key(w) for w in self._clicked}]
            self._nearest |= {_key(n) for _, n in near}
            if near:
                # "Get" leads to "Getting LaTeX"; it went to "About" (latex-project.org)
                self.next_line = (f"nothing here is called {wanted_page(self._task)!r}. The nearest name is "
                                  + " or ".join(f"[{i}] {n!r}" for i, n in near) + ".")
        kind = _KIND_OF.search(self._task) if not _BY_AUTHOR.search(self._task) else None  # its author tells it apart
        self._none_of_kind = None
        if (kind and self._searched and _key(self._searched) == _key(kind[2])
                and _SEARCH.search(self._title) and kind[1] not in " ".join(_name(e) for e in _real(els)).lower()):
            # the first of two with this name was an engineer (Wikidata)
            self.next_line = (f"none of these says {kind[1]!r}, and several can have the name {kind[2]!r}. Scroll down to see "
                              f"the others, or search again for {kind[2] + ' ' + kind[1]!r}.")
            self._none_of_kind = (kind[1], kind[2])
        elif _SEARCH.search(self._title) and (work := self._work_by(els)):
            self.next_line = f"[{work[0]}] {work[1]!r} is the title and the author your task names: click it."
        elif kind and self._searched and _SEARCH.search(self._title) and (one := self._of_kind(kind[1], kind[2], els)):
            self.next_line = f"[{one[0]}] {one[1]!r} is the {kind[1]}: click it."
        letter = self._way_in.strip()
        at_letter = (moved and len(letter) == 1 and letter.isalpha() and not self._searched
                     and wanted_page(self._task)[:1].upper() == letter.upper())
        if at_letter:
            self.next_line = ""  # "P" of an index is the way to the entry, never the end of it
        if (self._scrolled_here == 2 or at_letter) and not self.next_line and not self._bottom_reached and not self._searched:
            # the entry stood 14 screens down an index; it gave up after three (MathWorld)
            # not a word that only begins a sentence: "When" of "When you have the answer" was searched for, seven times
            name = re.findall(r"(?<=[a-z,] )(?:[A-Z][\w'-]{3,}(?: (?=[A-Z]))?)+", _ON_SITE.sub("", self._task))
            body = next((i for i, e in enumerate(els, 1) if _name(e) == "(document body)"), None)
            if name and body and not any(_key(name[-1]) in _key(_name(e)) for e in _real(els)):
                self.find_offered = name[-1].strip()
                self.next_line = (f"{self.find_offered!r} may be much further down. Look for it in the whole page: action "
                                  f'"type" with element {body} and text "{self.find_offered}".')
        list_name = _CALLED.search(self._task)
        if list_name and not self._searched and re.search(r"\bopen\b", self._task, re.I) and not any(
                re.match(rf"\W*{re.escape(list_name[1])}\b", _name(e), re.I) for e in _real(els)):
            by_name = next(((i, _name(e)) for i, e in enumerate(els, 1) if _BY_NAME.search(_name(e))
                            and e.get("role") != "TextLabel" and _key(_name(e)) not in {_key(w) for w in self._clicked}), None)
            body = next((i for i, e in enumerate(els, 1) if _name(e) == "(document body)"), None)
            if acts and acts[-1][0] == "click" and _BY_NAME.search(acts[-1][1]) and body:
                self.find_offered = list_name[1]
                self.next_line = (f"this list is long. Look for {list_name[1]!r} in the whole page: action \"type\" with "
                                  f'element {body} and text "{list_name[1]}".')
            elif by_name:
                self.next_line = f"[{by_name[0]}] {by_name[1]!r} is a list by name, where you find {list_name[1]!r}: click it."
        if self._nowhere:
            # an item of the list was taken for a text box and named again and again; the real field had taken words before (todomvc.com)
            printed = self._took_none[-1] if self._took_none and _amount_of(_name(self._took_none[-1])) is not None else None
            field = None if printed else next((i for i, e in enumerate(els, 1) if _key(_name(e)) in self._took), None) or search_field(els, self._title) or next(
                (i for i, e in enumerate(els, 1) if e.get("role") == "TextBox" and _name(e) != "(document body)"
                 and not any(_near(e, x, 12) for x in self._took_none)), None)
            if self.in_form():
                # the message was sent to "Name:" by this line, whose box was full already (parabank.parasoft.com)
                left = [i for i, e in enumerate(els, 1) if e.get("role") == "TextBox" and not e.get("_synthetic") and _name(e) != "(document body)"
                        and _key(_name(e)) not in self._took and not self.wrote_it(e) and not is_search_field(e, els, self._title)
                        and not any(_near(e, x, 12) for x in self._took_none)]
                field = left[0] if len(left) == 1 else None
                if len(left) > 1:
                    self.next_line = (f"{self._nowhere!r} stands in no field. Boxes of the form that took no words yet: "
                                      + ", ".join(f"[{i}] {_name(els[i - 1])[:40]!r}" for i in left[:6]) + ".")
            if printed:
                # 14 times into the table of results, with the boxes of the form above the window (calculator.net)
                field = None
                self.next_line = (f"{_name(printed)!r} is a number printed on the page, not a box, so nothing was written. The boxes of the form "
                                  'are somewhere else, mostly further up: scroll up and use a box that has a frame.')
            if field and not holds_words(els, self._nowhere):
                self.next_line = (f"{self._nowhere!r} stands in no field, so there is nothing to send yet. Type it again: action "
                                  f'"type" with element {field}.')
            self._nowhere = ""
        if self._found:
            hits = [(e.get("role") == "TextLabel", i, _name(e)) for i, e in enumerate(els, 1)
                    if not e.get("_synthetic") and re.search(rf"\b{re.escape(self._found)}\b", _name(e), re.I)]
            if hits and not self._found_exact:
                self.next_line = (f"the page was scrolled to {self._found!r}: "
                                  + " or ".join(f"[{i}] {n[:60]!r}" for _, i, n in sorted(hits)[:4])
                                  + ". Click the one your task asks for, or look for the same words again to see the next place.")
            elif self._found_link:
                # the words stood in "open licenses", marked blue and unreadable, and were scrolled past (Creative Commons)
                self.next_line = (f"the page was scrolled to {self._found!r}, which stands in a link to {self._found_link!r}. "
                                  'To open it, use action "key" with keys "enter".')
            self._found = ""
        if (moved and self._way_in and address in self._looks[:-1] and address not in self._scrolled_at
                and address != self._start_address and not (self._arrived and self._arrived[0] == address)
                and not self._searched and not _ASKS.search(self._task)):
            # five times "Products", four times "KDE for You": the list stood further down on the first (kde.org)
            self.next_line = (f"you were on this page, {address!r}, before and saw only its top. If it is not yet what your "
                              "task asks to open, scroll down now to see the rest.")
        if self._bottom_reached and self._scrolled_here >= 2 and not self.next_line and _WHOLE_LIST.search(self._task) and self._priced_here():
            # all eight books were read and three counted, then it was sent back, scrolled the start page and answered four (books.toscrape.com)
            self.next_line = ("you have seen this list to its end. If your task is about this list only and there is no further page (\"next\"), take the "
                              "answer from your notes and reply done.")
        if self._scrolled_here >= 3 and self._way_in and not self.next_line:
            # nine scrolls on the page of a picture that was opened by mistake (Wikipedia)
            self.next_line = (f"you scrolled {self._scrolled_here} times on the page that {self._way_in!r} opened. If it does "
                              'not have what you need, go back to the page before it: action "key" with keys "alt+left".')
        recalled = self._recall(els)
        lines += recalled
        if len(recalled) == 1 and recalled[0].count(" (in ") == 1 and not self.next_line:
            # went back and forth between the mail and the empty field (returns, seeds 13 and 15)
            self.next_line = recalled[0] + " Type it there."
        said = self._site_says(els, acts)
        if said:
            last = f"Done: it worked, the site says {said!r}"
            self._idle = 0
            spot = self._last_spot
            if spot and not any(a == self._address and _near(b, spot, 12) for a, b in self._added):
                self._added.append((self._address, spot))
        example = self._example_here(els)
        if example:
            self.next_line = f"the example your task means is [{example[0]}] {example[1]!r}: click it."
        if address and (help_line := self._form_help(els, acts)):
            self.next_line = help_line
        again = self._same_view(els, acts, moved) if address else ""
        if again and (not self.next_line or "Not chosen yet" in again):
            self.next_line = again
        self._assist(els, address)
        self._hear_answer(els)
        self._remember(els)
        self._more_below = bool(window_bottom and not self._bottom_reached and self.cut_off(els, window_bottom))
        if self._compare and table_rows(els) and not self._more_below and self._rows:
            self._surveyed = True
        if self._surveyed:
            self._more_below = False
        if self._more_below:
            lines.append("The page goes on below the window. Scroll down before you compare items or "
                         "decide that something is missing.")
        return "".join(line + "\n" for line in lines), last

    def _priced(self, els: list[dict], acts: list, prev: list[dict] | None) -> list[str]:
        if not _CHEAPEST.search(self._task):
            # names and prices stand in two rows of the list; the price of the fourth book was given for the first
            cards = priced_items(els) if _ASKS.search(self._task) and _ASKS_PRICE.search(self._task) else []
            return ["Prices on this screen, each with the text right above it: "
                    + " | ".join(f"{n!r} {p:.2f}" for n, p, _ in cards[:12]) + "."] if cards else []
        if prev is not None and any(a[0] != "scroll" for a in acts) and same_place_share(prev, els) < 0.5:
            self._items = {}
        for name, price, _ in priced_items(els):
            self._items.setdefault(f"{_key(name)[:24]} {price}", (name, price))
        if len(self._items) < 3:
            return []
        best = sorted(self._items.values(), key=lambda x: x[1])[:8]
        return [("The whole list was read." if self._bottom_reached else "The list may go on below: scroll down to its "
                 "end before you choose.") + " Items read so far, cheapest first: "
                + " | ".join(f"{n!r} {p:.2f}" for n, p in best) + "."]

    def compared_rows(self, formatted: str, els: list[dict]) -> tuple[str, dict[int, str]]:
        """For a task that compares the rows of a list: the page text with each row on one line,
        rows that were scrolled away included, and what the numbers of those stand for.

        Listed apart and without a number, a row out of view was never chosen: the model took the
        best of the rows it could still see (flights, 7 of 8 failures of 2026-12-23)."""
        button = _rows(els)[1]
        if not self._compare or not button:
            return formatted, {}
        gone = dict(enumerate(self._gone, len(els) + 1))
        out: list[str] = []
        cells: list[str] | None = None  # of the row being read
        pad = tail = ""

        def close() -> None:
            nonlocal cells, tail
            if cells is not None:
                out.append(f"{pad}[TableRow] {', '.join(cells)}{tail}")
            cells, tail = None, ""

        for text in formatted.split("\n"):
            indent = text[: len(text) - len(text.lstrip())]
            if text.strip() == "[TableRow]":
                close()
                if gone and not any("[TableRow]" in t for t in out):
                    out += [f'{indent}[TableRow] {row} -> [{n}] Button "{button}" (scrolled out of view; '
                            f"the button works)" for n, row in gone.items()]
                cells, pad = [], indent
                continue
            m = re.match(r'\s+(\[\d+\]) (\w+) "(.*?)"(.*)$', text)
            if cells is None or not m or len(indent) <= len(pad):
                close()
                out.append(text)
            elif m[3] == button:
                tail += f" -> {text.strip()}"
            elif m[2] in ("TextLabel", "Button", "Link"):
                cells.append(m[3])
            else:  # a checkbox or a field of the row stays usable
                cells.append(text.strip())
        close()
        return "\n".join(out), gone

    def by_price(self, formatted: str) -> str:
        """The rows of a list that was read to its end, cheapest first when the task asks for that.
        $237 was taken with a nonstop $219 in the same list (flights, seed 5)."""
        if not _CHEAPEST.search(self._task) or self._more_below:
            return formatted
        lines = formatted.split("\n")
        at = [i for i, t in enumerate(lines) if t.lstrip().startswith("[TableRow] ")]
        if len(at) < 3 or at[-1] - at[0] != len(at) - 1:
            return formatted
        rows = lines[at[0]:at[-1] + 1]
        prices = [_PRICE.findall(t) for t in rows]
        if any(len(p) != 1 for p in prices):  # none read, or two of them: no telling which one counts
            return formatted
        order = sorted(range(len(rows)), key=lambda k: float(prices[k][0].replace(",", "")))
        pad = rows[0][: len(rows[0]) - len(rows[0].lstrip())]
        lines[at[0]:at[-1] + 1] = [f"{pad}(all rows of the list, sorted here by price, lowest first)"] + [
            rows[k] for k in order]
        return "\n".join(lines)

    def scrolled_back(self, els: list[dict]) -> None:
        """The caller scrolled to a row chosen by its number and now sees `els`."""
        self._prev = els

    def untried(self, els: list[dict], limit: int = 8) -> list[tuple[int, str]]:
        used = self._screen(els)[1]
        out = []
        for i, e in enumerate(els, 1):
            n = _name(e)
            if (e.get("role") in _USABLE and not e.get("_synthetic") and len(_key(n)) >= 2
                    and _key(n) not in used and len(n) <= 60 and not _RISKY.search(n) and not _CONSENT.search(n)):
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

    def _asked_by_name(self, label: str) -> bool:
        """An app or item the task names is no dead end: "submit it in the Northwind Returns app"."""
        key = _words(label)
        return " " in key and f" {key} " in f" {_words(self._task)} "

    @staticmethod
    def _shape(example: str) -> re.Pattern | None:
        """What fits a field whose example reads "NW-000000"."""
        if not re.fullmatch(r"[A-Za-z#]*[-#]?(0{3,}|1234\d*|[X#]{4,})", example):
            return None
        return re.compile("".join(r"\d" if ch in "0123456789X#" else re.escape(ch) for ch in example.upper()))

    def _wrong_shape(self, example: str, value: str) -> str:
        shape = self._shape(example)
        if not shape or shape.fullmatch(value.upper()):
            return ""
        fits = [v for v in self._seen if shape.fullmatch(v) and value.upper() in v]
        return (f"The field's example was {example!r}, but it now holds {value!r}, which does not look like it."
                + (f" You read {fits[-1]!r} earlier: type that." if fits else ""))

    def _recall(self, els: list[dict]) -> list[str]:
        """Values read on earlier screens that fit an empty field's example ("NW-000000")."""
        out = []
        for i, e in enumerate(els, 1):
            hint = _name(e)
            shape = self._shape(hint)
            if e.get("role") != "TextBox" or not shape:
                continue
            fits = [(v, line) for v, line in self._seen.items() if shape.fullmatch(v) and v != hint.upper()]
            if fits:
                out.append(f"Field [{i}] {hint!r} takes a value like one you read earlier: "
                           + "; ".join(f"{v} (in {line!r})" for v, line in fits[-3:]) + ".")
        return out
