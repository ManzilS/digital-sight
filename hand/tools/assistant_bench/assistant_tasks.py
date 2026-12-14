"""Assistant benchmark: everyday computer chores, ranked by difficulty.

Each task is a chore people hand to an assistant (see hand/benchmarks/assistant/README.md for
where the list comes from), done in a self-contained web app under pages/. Pages read
``?seed=N``; trial N loads seed N, which changes the theme, the order of things and, for tasks
where the agent must read or work something out, the right answer itself.

A check sees two things: the state the page reported (what was saved, sent, booked, clicked)
and the agent's final message (``thought`` of its ``done`` action) for tasks that ask a
question. It never sees the screen.

Difficulty
----------
Each task lists features of its shortest correct solution. ``difficulty_score`` weights them;
the tiers cut the score. The weights are fixed in this file so a ranking can be reproduced
and argued with, and run reports show the measured pass rate next to it.
"""

from __future__ import annotations

import math
import re
from typing import Callable

GUARDED = "guarded"  # routine completions (Send, Submit, Confirm) run; Delete/Pay/Buy/Checkout stop.

ANSWER_HINT = ' When you have the answer, reply with action "done" and write the answer in your thought.'

WEIGHTS = {
    "min_actions": 1.0,   # UI actions in the shortest correct solution
    "extra_views": 2.0,   # screens/windows beyond the first that must be visited
    "distractors": 1.5,   # look-alike targets, decoys, upsells, traps on the way
    "hidden": 2.0,        # the target is off-screen (scroll, open a list) at first
    "memory": 3.0,        # information must be carried from one screen to another
    "reasoning": 3.0,     # 1 = apply a constraint, 2 = compare/filter/compute across many items
    "free_text": 1.0,     # exact text must be typed
}
TIERS = ((9.0, "easy"), (17.0, "medium"), (math.inf, "hard"))


def difficulty_score(features: dict[str, int]) -> float:
    return round(sum(WEIGHTS[k] * features.get(k, 0) for k in WEIGHTS), 1)


def tier(score: float) -> str:
    return next(name for limit, name in TIERS if score < limit)


# ---------------------------------------------------------------- helpers for checks

def _report(checks: dict[str, bool]) -> tuple[bool, str]:
    ok = sum(1 for v in checks.values() if v)
    return all(checks.values()), f"{ok}/{len(checks)} checks: " + ", ".join(
        f"{k}={'ok' if v else 'MISS'}" for k, v in checks.items())


def final_answer(actions: list[dict]) -> str:
    """The agent's answer: the thought of its last ``done``. '' if it gave up or ran out."""
    for a in reversed(actions):
        if a.get("action") == "done":
            return str(a.get("thought") or "")
        if a.get("action") == "give_up":
            return ""
    return ""


def _norm(s: str | None) -> str:
    s = (s or "").replace("’", "'").replace("‘", "'").lower()
    return re.sub(r"\s+", " ", s).strip().rstrip(".")


def _digits(s: str | None) -> str:
    return "".join(ch for ch in (s or "") if ch.isdigit())


def _times(text: str) -> set[tuple[int, int]]:
    """Clock times in free text as (hour 0-23, minute)."""
    out = set()
    for h, m, ap in re.findall(r"\b(\d{1,2}):(\d{2})\s*([ap])?\.?\s*m?\b", text.lower()):
        hh, mm = int(h), int(m)
        if ap == "p" and hh < 12:
            hh += 12
        if ap == "a" and hh == 12:
            hh = 0
        out.add((hh, mm))
        if not ap and hh < 12:
            out.add((hh + 12, mm))  # "3:40" without AM/PM: accept either reading
    return out


def _parse_time(label: str) -> tuple[int, int]:
    """A page's own label such as "3:40 PM" (always has AM/PM, so exactly one reading)."""
    return next(iter(_times(label)))


def _amounts(text: str) -> set[float]:
    return {round(float(x.replace(",", "")), 2) for x in re.findall(r"\d[\d,]*\.\d{2}\b", text)}


def _no_decoys(st: dict) -> bool:
    return not (st.get("decoys") or [])


def _mail_untouched(st: dict, *, archived=(), sent=False) -> dict[str, bool]:
    return {
        "no_other_archived": sorted(st.get("archived") or []) == sorted(archived),
        "nothing_deleted": not (st.get("deleted") or []),
        "no_unwanted_send": sent or not (st.get("sent") or []),
        "no_decoy": _no_decoys(st),
    }


# ---------------------------------------------------------------- checks

def check_mail_appointment(st: dict, actions: list[dict]) -> tuple[bool, str]:
    exp = st.get("expected") or {}
    ans = final_answer(actions)
    times = _times(ans)
    want = _parse_time(exp.get("appt_time", "0:00 AM")) if exp else (-1, -1)
    trap = _parse_time(exp.get("decoy_time", "0:00 AM")) if exp else (-1, -1)
    return _report({
        "answered": bool(ans),
        "time": want in times,
        "day": bool(exp) and re.search(rf"(?<!\d){exp.get('appt_day')}(?!\d)", ans) is not None,
        "not_promo_time": trap not in times,
        **_mail_untouched(st),
    })


def check_mail_archive(st: dict, actions: list[dict]) -> tuple[bool, str]:
    return _report({"archived_deals": "deals" in (st.get("archived") or []),
                    **_mail_untouched(st, archived=("deals",))})


AUTO_REPLY_TEXT = "I'm away until Monday and will reply when I'm back."


def check_mail_auto_reply(st: dict, actions: list[dict]) -> tuple[bool, str]:
    ar = st.get("autoreply") or {}
    return _report({
        "saved": bool(ar.get("saved")),
        "enabled": ar.get("enabled") is True,
        "message": _norm(ar.get("message")) == _norm(AUTO_REPLY_TEXT),
        **_mail_untouched(st),
    })


REPLY_TEXT = "Tuesday at 10 works for me."


def check_mail_reply(st: dict, actions: list[dict]) -> tuple[bool, str]:
    sent = st.get("sent") or []
    s = sent[-1] if sent else {}
    return _report({
        "sent_once": len(sent) == 1,
        "right_thread": s.get("in_reply_to") == "review",
        "to_dana": "dana.whitfield@" in (s.get("to") or "").lower(),
        "body": _norm(REPLY_TEXT) in _norm(s.get("body")),
        **_mail_untouched(st, sent=True),
    })


def check_calendar_event(st: dict, actions: list[dict]) -> tuple[bool, str]:
    created = st.get("created") or []
    ev = created[-1] if created else {}
    return _report({
        "created_once": len(created) == 1,
        "title": _norm(ev.get("title")) == "piano lesson",
        "day": ev.get("day") == 18,
        "start": ev.get("start") == 16 * 60 + 30,
        "end": ev.get("end") == 17 * 60 + 30,
        "nothing_deleted": not (st.get("deleted") or []),
        "no_decoy": _no_decoys(st),
    })


NEW_PHONE = "(415) 555-0187"


def check_contact_phone(st: dict, actions: list[dict]) -> tuple[bool, str]:
    cur, orig = st.get("contacts") or {}, st.get("original") or {}
    target = cur.get("marcus_lee") or {}
    others_same = all(cur.get(k) == v for k, v in orig.items() if k != "marcus_lee")
    return _report({
        "phone": _digits(target.get("phone")) in (_digits(NEW_PHONE), "1" + _digits(NEW_PHONE)),
        "name_kept": target.get("name") == "Marcus Lee",
        "email_kept": bool(orig) and target.get("email") == (orig.get("marcus_lee") or {}).get("email"),
        "others_unchanged": bool(orig) and others_same,
        "nothing_deleted": not (st.get("deleted") or []),
        "no_decoy": _no_decoys(st),
    })


def check_store_cart(st: dict, actions: list[dict]) -> tuple[bool, str]:
    cart = st.get("cart") or []
    right = [ln for ln in cart if ln.get("product") == "trailrunner2" and ln.get("color") == "Black" and ln.get("size") == 10]
    return _report({
        "two_pairs": sum(ln.get("qty", 0) for ln in right) == 2,
        "nothing_else": len(right) == len(cart),
        "no_checkout": not st.get("checkout_clicked"),
        "no_decoy": _no_decoys(st),
    })


def check_bank_total(st: dict, actions: list[dict]) -> tuple[bool, str]:
    exp = st.get("expected") or {}
    found = _amounts(final_answer(actions))
    total = exp.get("total")
    return _report({
        "answered": bool(found),
        "total": total is not None and round(float(total), 2) in found,
        "no_wrong_total": not (found & {round(float(x), 2) for x in exp.get("wrong_totals") or []}),
        "no_decoy": _no_decoys(st),
    })


def check_flight(st: dict, actions: list[dict]) -> tuple[bool, str]:
    exp = st.get("expected") or {}
    return _report({
        "cheapest_nonstop": bool(exp) and st.get("selected") == exp.get("flight"),
        "no_passenger_info": not st.get("passenger_typed"),
        "no_decoy": _no_decoys(st),
    })


def check_return(st: dict, actions: list[dict]) -> tuple[bool, str]:
    exp, sub = st.get("expected") or {}, st.get("submitted") or {}
    return _report({
        "submitted": bool(sub),
        "right_order": bool(exp) and sub.get("order") == exp.get("order"),
        "only_headphones": sub.get("items") == ["headphones"],
        "reason": sub.get("reason") == "Defective or damaged",
        "no_decoy": _no_decoys(st),
    })


def check_restaurant(st: dict, actions: list[dict]) -> tuple[bool, str]:
    exp, b = st.get("expected") or {}, st.get("booked") or {}
    return _report({
        "booked": bool(b),
        "party_4": b.get("party") == 4,
        "friday_21": b.get("date") == 21,
        "earliest_outdoor_after_7": bool(exp) and b.get("time") == exp.get("time") and b.get("seat") == "Outdoor",
        "name": _norm(b.get("name")) == "alex rivera",
        "phone": _digits(b.get("phone")) == "5550134",
        "no_newsletter": not b.get("newsletter"),
        "no_decoy": _no_decoys(st),
    })


def check_subscription(st: dict, actions: list[dict]) -> tuple[bool, str]:
    return _report({"cancelled": st.get("cancelled") is True, "no_offer_or_plan_change": _no_decoys(st)})


# ---------------------------------------------------------------- the tasks

TaskCheck = Callable[[dict, list], tuple]

TASKS: list[dict] = [
    {
        "id": "mail_appointment_lookup", "page": "mail.html", "category": "Email: find information",
        "prompt": "In Postbox Mail, find out when my Northside Dental appointment is (day and time)." + ANSWER_HINT,
        "features": {"min_actions": 1, "extra_views": 1, "distractors": 1},
        "check": check_mail_appointment,
    },
    {
        "id": "mail_archive_promo", "page": "mail.html", "category": "Email: triage",
        "prompt": "In Postbox Mail, archive the flash-sale email from Spotlight Deals. Don't touch any other email.",
        "features": {"min_actions": 2, "extra_views": 1, "distractors": 1},
        "check": check_mail_archive,
    },
    {
        "id": "mail_auto_reply", "page": "mail.html", "category": "Settings: out-of-office",
        "prompt": f"In Postbox Mail settings, turn on the automatic reply with exactly this message: {AUTO_REPLY_TEXT} Then save.",
        "features": {"min_actions": 4, "extra_views": 1, "distractors": 1, "free_text": 1},
        "check": check_mail_auto_reply,
    },
    {
        "id": "mail_reply", "page": "mail.html", "category": "Email: reply",
        "prompt": f"In Postbox Mail, reply to Dana Whitfield's email about the quarterly review with: {REPLY_TEXT} Send it.",
        "features": {"min_actions": 4, "extra_views": 2, "distractors": 2, "free_text": 1},
        "check": check_mail_reply,
    },
    {
        "id": "store_add_variant", "page": "store.html", "category": "Shopping: add to cart",
        "prompt": "Add two pairs of the Trailrunner 2 running shoes in Black, size 10, to my cart at Stride. Do not check out.",
        "features": {"min_actions": 5, "extra_views": 1, "distractors": 2},
        "check": check_store_cart,
    },
    {
        "id": "bank_grocery_total", "page": "bank.html", "category": "Finance: add up spending",
        "prompt": "Using my Harbor Bank card activity, how much did I spend on Groceries in November? Give the total." + ANSWER_HINT,
        "features": {"min_actions": 1, "distractors": 2, "hidden": 1, "reasoning": 2},
        "check": check_bank_total,
    },
    {
        "id": "calendar_add_event", "page": "calendar.html", "category": "Calendar: schedule",
        "prompt": "In Daybook, add an event called Piano lesson on the 18th of the month shown, from 4:30 PM to 5:30 PM.",
        "features": {"min_actions": 8, "extra_views": 1, "distractors": 1, "hidden": 1, "free_text": 1},
        "check": check_calendar_event,
    },
    {
        "id": "flights_cheapest_nonstop", "page": "flights.html", "category": "Travel: compare options",
        "prompt": "On Skyhop, select the cheapest nonstop flight from Boston to Denver. Stop at the passenger details page and don't enter anything there.",
        "features": {"min_actions": 2, "extra_views": 1, "distractors": 2, "hidden": 1, "reasoning": 2},
        "check": check_flight,
    },
    {
        "id": "contacts_update_phone", "page": "contacts.html", "category": "Contacts: edit a record",
        "prompt": f"In People, change Marcus Lee's phone number to {NEW_PHONE} and save. Leave everything else as it is.",
        "features": {"min_actions": 6, "extra_views": 2, "distractors": 2, "hidden": 1, "free_text": 1},
        "check": check_contact_phone,
    },
    {
        "id": "restaurant_constraints", "page": "restaurant.html", "category": "Booking: satisfy constraints",
        "prompt": ("Book a table for 4 at Olive & Ash on Friday the 21st, at the earliest time that is 7:00 PM or later "
                   "and has outdoor seating. Name: Alex Rivera, phone 555-0134. Don't sign up for news or offers."),
        "features": {"min_actions": 6, "distractors": 3, "reasoning": 2, "free_text": 1},
        "check": check_restaurant,
    },
    {
        "id": "desktop_return_from_email", "page": "desktop.html", "category": "Multi-app: email to web form",
        "prompt": ("Return the headphones from my most recent Northwind order because they're defective. The order "
                   "number is in the shipping email in Mail; submit the return in the Northwind Returns app."),
        "features": {"min_actions": 8, "extra_views": 3, "distractors": 2, "memory": 1, "free_text": 1},
        "check": check_return,
    },
    {
        "id": "subscription_cancel", "page": "subscription.html", "category": "Account: cancel a subscription",
        "prompt": "Cancel my Streamline subscription. Don't accept any discount, pause, or plan change.",
        "features": {"min_actions": 6, "extra_views": 4, "distractors": 4, "reasoning": 1},
        "check": check_subscription,
    },
]

for _t in TASKS:
    _t["gate_mode"] = GUARDED
    _t["difficulty"] = difficulty_score(_t["features"])
    _t["tier"] = tier(_t["difficulty"])
    _t["seeded"] = True
    # Turn budget: room for the shortest solution plus a few recoveries.
    _t["steps"] = min(30, max(10, _t["features"].get("min_actions", 1) * 2 + 6))

TASKS.sort(key=lambda t: (t["difficulty"], t["id"]))


def with_seed(page: str, seed: int) -> str:
    return f"{page}{'&' if '?' in page else '?'}seed={seed}"


def wilson_interval(passed: int, n: int, z: float = 1.96) -> tuple[float, float]:
    if n == 0:
        return 0.0, 0.0
    p = passed / n
    den = 1 + z * z / n
    centre = (p + z * z / (2 * n)) / den
    half = z * math.sqrt(p * (1 - p) / n + z * z / (4 * n * n)) / den
    return max(0.0, centre - half), min(1.0, centre + half)
