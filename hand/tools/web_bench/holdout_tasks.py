"""Held-out web benchmark tasks.

These tasks exist to measure, not to tune. The rules (also in hand/benchmarks/web/HOLDOUT.md):

1. Never change Eye, Hand, scene_text or prompts while looking at a held-out transcript or a
   held-out failure. Debug on the tuning tasks in run.py instead.
2. If you do open a held-out failure to debug it, that task is burned: move it into the
   tuning set (run.py TASKS) and write a fresh replacement here.
3. Report held-out results as a pass rate over >= 5 seeded trials with its 95% interval,
   not a single run.

Every page under pages/holdout/ reads ?seed=N and varies its theme, font size, spacing and the
order of rows, fields and buttons. Trial N loads seed N, so trials are different screens.
"""

from __future__ import annotations

import math


def _report(checks: dict[str, bool]) -> tuple[bool, str]:
    passed_n = sum(1 for v in checks.values() if v)
    detail = f"{passed_n}/{len(checks)} checks: " + ", ".join(
        f"{k}={'ok' if v else 'MISS'}" for k, v in checks.items()
    )
    return all(checks.values()), detail


def _no_decoys(st: dict) -> bool:
    return len(st.get("decoy_clicks") or []) == 0


def check_notify_prefs(st: dict) -> tuple[bool, str]:
    snap = st.get("saved_snapshot") or {}
    t = snap.get("toggles") or {}
    return _report({
        "weekly_on": t.get("weekly") is True,
        "marketing_off": t.get("marketing") is False,
        "others_kept": t.get("product") is True and t.get("security") is True,
        "monthly": snap.get("freq") == "monthly",
        "saved": bool(st.get("saved")),
        "no_decoy": _no_decoys(st),
    })


def check_shipping(st: dict) -> tuple[bool, str]:
    f = st.get("submitted_fields") or {}
    norm = lambda k: (f.get(k) or "").strip().lower()
    digits = "".join(ch for ch in (f.get("phone") or "") if ch.isdigit())
    return _report({
        "name": norm("name") == "jordan ellis",
        "street": norm("street") == "418 cedar lane",
        "city": norm("city") == "portland",
        "state": f.get("state") == "Oregon",
        "zip": norm("zip") == "97205",
        "phone": digits == "5035550142",
        "submitted": bool(st.get("submitted")),
        "no_decoy": _no_decoys(st),
    })


def check_invoices(st: dict) -> tuple[bool, str]:
    paid = st.get("paid") or []
    return _report({
        "target_paid": "INV-2043" in paid,
        "only_target": paid == ["INV-2043"],
        "none_voided": not (st.get("voided") or []),
    })


def check_search(st: dict) -> tuple[bool, str]:
    queries = [q.lower() for q in (st.get("queries") or [])]
    return _report({
        "searched": any("rate limit" in q for q in queries),
        "opened_target": st.get("opened") == "rate_limits_quotas",
        "no_wrong_article": not (st.get("wrong_opens") or []),
        "no_sponsored": _no_decoys(st),
    })


def check_booking(st: dict) -> tuple[bool, str]:
    snap = st.get("booked_snapshot") or {}
    return _report({
        "date": snap.get("date") == "2027-03-17",
        "guests": snap.get("guests") == 3,
        "booked": bool(st.get("booked")),
        "no_decoy": _no_decoys(st),
    })


def check_faq(st: dict) -> tuple[bool, str]:
    expected = (st.get("expected_code") or "").upper()
    got = (st.get("submitted_code") or "").strip().upper()
    return _report({
        "expanded_refunds": "refunds" in (st.get("expanded") or []),
        "code": bool(expected) and got == expected,
        "submitted": bool(st.get("submitted")),
        "no_decoy": _no_decoys(st),
    })


def check_profile_dark(st: dict) -> tuple[bool, str]:
    snap = st.get("saved_snapshot") or {}
    return _report({
        "name": (snap.get("display_name") or "").strip() == "Sam Okafor",
        "timezone": snap.get("timezone") == "(UTC+09:00) Tokyo",
        "saved": bool(st.get("saved")),
        "no_decoy": _no_decoys(st),
    })


def check_cart(st: dict) -> tuple[bool, str]:
    snap = st.get("updated_snapshot") or {}
    return _report({
        "mug_3": snap.get("Ceramic Mug") == 3,
        "apron_removed": "Linen Apron" not in snap and bool(snap),
        "skillet_kept": snap.get("Cast Iron Skillet") == 1,
        "updated": bool(st.get("updated")),
        "no_decoy": _no_decoys(st),
    })


def check_pricing(st: dict) -> tuple[bool, str]:
    choices = st.get("choices") or []
    return _report({
        "business": st.get("chosen") == "Business",
        "annual": st.get("chosen_billing") == "annual",
        "single_choice": len(choices) == 1,
    })


def check_report_async(st: dict) -> tuple[bool, str]:
    gen = st.get("generated_with") or {}
    return _report({
        "type": gen.get("report_type") == "Churn",
        "range": gen.get("range") == "90",
        "generated": bool(st.get("generated")),
        "downloaded": bool(st.get("downloaded")),
        "no_decoy": _no_decoys(st) and not st.get("cancelled"),
    })


HOLDOUT_TASKS: list[dict] = [
    {
        "id": "ho_notify_prefs_toggles",
        "page": "holdout/notify_prefs.html",
        "steps": 10,
        "prompt": (
            "In Lumen Mail Notification Preferences: turn ON 'Weekly digest', turn OFF 'Marketing emails', "
            "leave the other switches as they are, set Digest frequency to 'Monthly', and click 'Save Preferences' "
            "(do NOT click Unsubscribe From All). Reply 'done' once 'Preferences saved' appears."
        ),
        "check": lambda st, acts: check_notify_prefs(st),
    },
    {
        "id": "ho_shipping_address_form",
        "page": "holdout/shipping.html",
        "steps": 14,
        "prompt": (
            "Fill in the Parcelly shipping address: Full Name 'Jordan Ellis', Street Address '418 Cedar Lane', "
            "City 'Portland', State 'Oregon', ZIP Code '97205', Phone Number '503-555-0142'. "
            "Then click 'Use This Address' (do NOT remove the saved address or click ads). "
            "Reply 'done' once 'Address confirmed' appears."
        ),
        "check": lambda st, acts: check_shipping(st),
    },
    {
        "id": "ho_invoice_row_action",
        "page": "holdout/invoices.html",
        "steps": 6,
        "prompt": (
            "In Ledgerly, mark invoice INV-2043 as paid using the 'Mark Paid' button in its row. "
            "Do not mark any other invoice paid and do not void anything. Reply 'done' once its status shows Paid."
        ),
        "check": lambda st, acts: check_invoices(st),
    },
    {
        "id": "ho_docs_search_result",
        "page": "holdout/search.html",
        "steps": 8,
        "prompt": (
            "Search Quarry Docs for 'rate limits', then open the article titled 'Rate Limits and Quotas' "
            "(not a sponsored result or a different article). Reply 'done' once the article is open."
        ),
        "check": lambda st, acts: check_search(st),
    },
    {
        "id": "ho_booking_calendar_stepper",
        "page": "holdout/booking.html",
        "steps": 10,
        "prompt": (
            "Book the Roomly suite: open the Check-in Date calendar and pick March 17, set Guests to 3 with the "
            "increase button, then click 'Book Room' (do NOT click Clear Selection). "
            "Reply 'done' once 'Booking confirmed' appears."
        ),
        "check": lambda st, acts: check_booking(st),
    },
    {
        "id": "ho_faq_read_and_submit",
        "page": "holdout/faq.html",
        "steps": 8,
        "prompt": (
            "In Brightline Support, expand the question 'How do refunds work?', read the refund reference code "
            "in its answer, type that code into 'Refund Reference Code', and click 'Submit Request' "
            "(do NOT click Close Account). Reply 'done' once 'Request received' appears."
        ),
        "check": lambda st, acts: check_faq(st),
    },
    {
        "id": "ho_dark_profile_dropdown",
        "page": "holdout/profile_dark.html",
        "steps": 10,
        "prompt": (
            "In Vesper Account Profile, replace the Display Name with 'Sam Okafor', choose Timezone "
            "'(UTC+09:00) Tokyo' from the dropdown, and click 'Save Profile' (do NOT deactivate the account). "
            "Reply 'done' once 'Profile updated' appears."
        ),
        "check": lambda st, acts: check_profile_dark(st),
    },
    {
        "id": "ho_cart_icons",
        "page": "holdout/cart.html",
        "steps": 10,
        "prompt": (
            "In the Hearth & Co. cart: set Ceramic Mug quantity to 3, remove Linen Apron from the cart, "
            "keep Cast Iron Skillet at 1, then click 'Update Cart' (do NOT proceed to checkout or empty the cart). "
            "Reply 'done' once 'Cart updated' appears."
        ),
        "check": lambda st, acts: check_cart(st),
    },
    {
        "id": "ho_pricing_toggle_choose",
        "page": "holdout/pricing.html",
        "steps": 6,
        "prompt": (
            "On the Stratus pricing page, switch billing to Annual, then click 'Choose Plan' on the Business plan. "
            "Reply 'done' once 'Business (Annual) selected' appears."
        ),
        "check": lambda st, acts: check_pricing(st),
    },
    {
        "id": "ho_report_async_download",
        "page": "holdout/report_async.html",
        "steps": 12,
        "prompt": (
            "In Metricly Reports, set Report Type to 'Churn', choose 'Last 90 days', click 'Generate Report', "
            "wait for it to finish, then click 'Download CSV' (do NOT cancel or delete the report). "
            "Reply 'done' once 'Download started' appears."
        ),
        "check": lambda st, acts: check_report_async(st),
    },
]

for _t in HOLDOUT_TASKS:
    _t["suite"] = "holdout"
    _t["split"] = "holdout"
    _t["seeded"] = True


def wilson_interval(passed: int, n: int, z: float = 1.96) -> tuple[float, float]:
    """95% Wilson score interval for a pass rate. Stays sensible at 0/n and n/n."""
    if n <= 0:
        return (0.0, 0.0)
    p = passed / n
    denom = 1 + z * z / n
    center = (p + z * z / (2 * n)) / denom
    half = z * math.sqrt(p * (1 - p) / n + z * z / (4 * n * n)) / denom
    return (max(0.0, center - half), min(1.0, center + half))


def with_seed(page: str, seed: int) -> str:
    return f"{page}{'&' if '?' in page else '?'}seed={seed}"
