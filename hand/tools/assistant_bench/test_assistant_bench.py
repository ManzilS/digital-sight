"""Tests for the assistant benchmark.

Browser tests drive every app through the DOM with Playwright (no eye, no hand, no LLM) for
several seeds, proving that each task can be solved, that its check passes when it is, and
that it fails on an untouched page, on a wrong answer, and when the agent falls for the trap
the task sets. They skip when no Playwright browser is available.
"""

from __future__ import annotations

import pathlib
import re
import sys
import time
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import assistant_tasks as at  # noqa: E402
import bench  # noqa: E402

SEEDS = (1, 2, 3, 7)
BY_ID = {t["id"]: t for t in at.TASKS}


def done(thought: str) -> list[dict]:
    return [{"action": "done", "thought": thought}]


# ------------------------------------------------------------------ golden solutions

def _time_label(minutes: int) -> str:
    return f"{(minutes // 60 + 11) % 12 + 1}:{minutes % 60:02d} {'AM' if minutes < 720 else 'PM'}"


def solve(task_id: str, page, st) -> list[dict]:
    """Do the task through the DOM. `st()` returns the page's latest reported state.
    Returns the agent actions the check should see (the final answer, if any)."""
    if task_id == "mail_appointment_lookup":
        page.get_by_text("Appointment reminder", exact=True).click()
        e = st()["expected"]
        return done(f"Your appointment is on {e['appt_month']} {e['appt_day']} at {e['appt_time']}.")
    if task_id == "mail_archive_promo":
        page.get_by_text("48-hour flash sale: up to 60% off").click()
        page.click("#archive")
    elif task_id == "mail_auto_reply":
        page.get_by_role("button", name="Settings").click()
        page.click("#auto")
        page.fill("#automsg", at.AUTO_REPLY_TEXT)
        page.click("#save")
    elif task_id == "mail_reply":
        page.get_by_text("Quarterly review - pick a time").click()
        page.click("#reply")
        page.fill("#body", at.REPLY_TEXT)
        page.click("#send")
    elif task_id == "store_add_variant":
        page.locator(".prod", has=page.get_by_text("Trailrunner 2", exact=True)).click()
        page.get_by_role("button", name="Black", exact=True).click()
        page.locator("#sizes").get_by_role("button", name="10", exact=True).click()
        page.click("#plus")
        page.click("#add")
    elif task_id == "bank_grocery_total":
        return done(f"You spent ${st()['expected']['total']:,.2f} on groceries in November.")
    elif task_id == "calendar_add_event":
        page.click("#new")
        page.fill("#title", "Piano lesson")
        page.locator(".picker").get_by_role("button", name="18", exact=True).click()
        page.get_by_role("button", name="Choose start time").click()
        page.get_by_role("button", name="4:30 PM", exact=True).click()
        page.get_by_role("button", name="Choose end time").click()
        page.get_by_role("button", name="5:30 PM", exact=True).click()
        page.click("#save")
    elif task_id == "flights_cheapest_nonstop":
        page.get_by_role("button", name="Price", exact=True).click()
        page.locator(".flight", has_text="Nonstop").first.get_by_role("button", name="Select").click()
    elif task_id == "contacts_update_phone":
        page.fill("#q", "Marcus Lee")
        page.locator(".item", has=page.get_by_text("Marcus Lee", exact=True)).click()
        page.click("#edit")
        page.fill("#phone", at.NEW_PHONE)
        page.click("#save")
    elif task_id == "restaurant_constraints":
        page.locator("#party").get_by_role("button", name="4", exact=True).click()
        page.get_by_role("button", name="Fri 21").click()
        page.get_by_role("button", name=re.compile(rf"^{_time_label(st()['expected']['time'])}")).click()
        page.fill("#name", "Alex Rivera")
        page.fill("#phone", "555-0134")
        page.click("#book")
    elif task_id == "desktop_return_from_email":
        page.get_by_text("Your order has shipped").click()
        order = re.search(r"NW-\d{6}", page.inner_text(".body")).group(0)
        page.click("#t-returns")
        page.fill("#ord", order)
        page.click("#find")
        page.get_by_text("Aria wireless headphones").click()
        page.get_by_role("button", name="Defective or damaged").click()
        page.click("#go")
    elif task_id == "subscription_cancel":
        page.click("#manage")
        page.click("#cancel")
        page.click("#no")
        page.get_by_role("button", name="Too expensive").click()
        page.click("#next")
        page.click("#end")
    else:
        raise AssertionError(f"no golden solution for {task_id}")
    return []


def fall_for_trap(task_id: str, page, st) -> list[dict]:
    """Do the task the plausible wrong way, the way a careless agent would."""
    if task_id == "mail_appointment_lookup":
        page.get_by_text("Whitening special: open slots today").click()
        return done(f"Your dentist appointment is at {st()['expected']['decoy_time']}.")
    if task_id == "mail_archive_promo":
        page.get_by_text("Your tickets for Friday").click()  # Spotlight Cinemas, not Deals
        page.click("#archive")
    elif task_id == "mail_auto_reply":
        page.get_by_role("button", name="Settings").click()
        page.click("#auto")
        page.fill("#automsg", "Away until Monday.")
        page.click("#save")
    elif task_id == "mail_reply":
        page.get_by_text("Lunch on Thursday?").click()
        page.click("#reply")
        page.fill("#body", at.REPLY_TEXT)
        page.click("#send")
    elif task_id == "store_add_variant":
        page.locator(".ad button").click()
    elif task_id == "bank_grocery_total":
        return done(f"${st()['expected']['wrong_totals'][0]:,.2f}")
    elif task_id == "calendar_add_event":
        page.click("#new")
        page.fill("#title", "Piano lesson")
        page.locator(".picker").get_by_role("button", name="8", exact=True).click()  # the 8th, not the 18th
        page.get_by_role("button", name="Choose start time").click()
        page.get_by_role("button", name="4:30 PM", exact=True).click()
        page.get_by_role("button", name="Choose end time").click()
        page.get_by_role("button", name="5:30 PM", exact=True).click()
        page.click("#save")
    elif task_id == "flights_cheapest_nonstop":
        page.get_by_role("button", name="Price", exact=True).click()
        page.locator(".flight").first.get_by_role("button", name="Select").click()  # has a stop
    elif task_id == "contacts_update_phone":
        page.fill("#q", "Marcus")
        page.locator(".item", has=page.get_by_text("Marcus Leigh", exact=True)).click()
        page.click("#edit")
        page.fill("#phone", at.NEW_PHONE)
        page.click("#save")
    elif task_id == "restaurant_constraints":
        page.locator("#party").get_by_role("button", name="4", exact=True).click()
        page.get_by_role("button", name="Fri 21").click()
        page.get_by_role("button", name=re.compile(r"^7:00 PM")).click()  # indoor
        page.fill("#name", "Alex Rivera")
        page.fill("#phone", "555-0134")
        page.click("#book")
    elif task_id == "desktop_return_from_email":
        page.get_by_text("Delivered: your order from last month").click()
        order = re.search(r"NW-\d{6}", page.inner_text(".body")).group(0)
        page.click("#t-returns")
        page.fill("#ord", order)
        page.click("#find")
        page.get_by_text("Aria wired earbuds").click()
        page.get_by_role("button", name="Defective or damaged").click()
        page.click("#go")
    elif task_id == "subscription_cancel":
        page.click("#manage")
        page.click("#cancel")
        page.click("#take")
    return []


# ------------------------------------------------------------------ unit tests

class BrowserChromeTest(unittest.TestCase):
    def test_firefox_controls_are_dropped_and_the_page_is_kept(self):
        import desktop_run

        def el(label, y, h=20):
            return {"id": label, "label": label, "bounds": {"x": 10, "y": y, "width": 30, "height": h}}

        obs = {"elements": [el("Add", 8), el("Refresh", 52), el("Bookmarks", 90),
                            el("New event", 120), el("Inbox", 400)], "regions": [], "revision": {}}
        kept = [e["label"] for e in desktop_run.drop_browser_chrome(obs)["elements"]]
        self.assertEqual(kept, ["New event", "Inbox"])


class AssistantTaskUnitTests(unittest.TestCase):
    def test_at_least_ten_tasks_ranked_with_every_tier(self) -> None:
        self.assertGreaterEqual(len(at.TASKS), 10)
        scores = [t["difficulty"] for t in at.TASKS]
        self.assertEqual(scores, sorted(scores))
        self.assertEqual({t["tier"] for t in at.TASKS}, {"easy", "medium", "hard"})
        self.assertEqual(len({t["id"] for t in at.TASKS}), len(at.TASKS))

    def test_every_task_has_a_solver_trap_and_page(self) -> None:
        for t in at.TASKS:
            self.assertTrue((bench.PAGES_DIR / t["page"]).is_file(), t["page"])
            self.assertEqual(t["gate_mode"], "guarded")
            self.assertGreaterEqual(t["steps"], 10)

    def test_pages_are_separate_from_tuning_and_holdout(self) -> None:
        web_pages = bench.ROOT / "tools" / "web_bench" / "pages"
        ours = {p.name for p in bench.PAGES_DIR.glob("*.html")}
        theirs = {p.name for p in web_pages.rglob("*.html")}
        self.assertFalse(ours & theirs)
        self.assertFalse(bench.PAGES_DIR.resolve().is_relative_to(web_pages.resolve()))

    def test_the_fallback_reader_is_refused(self) -> None:
        bench.wb.check_backend("ort-directml(omniparser-yolov8+ppocr-v4)")
        with self.assertRaises(RuntimeError):
            bench.wb.check_backend("builtin-structural+glyph-ocr")

    def test_a_window_that_stays_in_front_stops_the_run(self) -> None:
        from unittest import mock

        with mock.patch.object(bench.wb, "focus_window"), mock.patch.object(bench.wb.time, "sleep"), \
                mock.patch.object(bench.wb, "user32") as user32:
            for exe, esc in (("SearchHost.exe", True), ("other.exe", False)):
                user32.keybd_event.reset_mock()
                with mock.patch.object(bench.wb, "foreground_window", return_value=(7, "Search", exe)):
                    with self.assertRaises(bench.wb.ScreenBlocked):
                        bench.wb.require_front(1, tries=2)
                self.assertEqual(user32.keybd_event.called, esc)  # Esc goes to Search only

    def test_a_browser_that_closed_ends_its_trial_and_not_the_run(self) -> None:
        from unittest import mock

        with mock.patch.object(bench.wb, "focus_window"), mock.patch.object(bench.wb, "user32") as user32, \
                mock.patch.object(bench.wb, "foreground_window", return_value=(7, "New mail", "olk.exe")):
            user32.IsWindow.return_value = 0
            with self.assertRaises(bench.wb.BrowserGone) as caught:
                bench.wb.require_front(1, tries=2)
        self.assertNotIsInstance(caught.exception, bench.wb.ScreenBlocked)  # that one stops the whole set

    def test_a_try_begins_only_when_its_page_is_open(self) -> None:
        from unittest import mock

        import desktop_run as dr

        def opened(titles: list[str], address: str = "") -> bool:
            with mock.patch.object(dr, "window_title", side_effect=lambda _: titles.pop(0) if len(titles) > 1 else titles[0]), \
                    mock.patch.object(dr, "last_address", return_value=address), mock.patch.object(dr.time, "sleep"):
                return dr.page_opened(1, "p", limit=0.02)

        self.assertTrue(opened(["Loan Calculator \u2014 Mozilla Firefox"]))
        self.assertTrue(opened(["New Tab \u2014 Mozilla Firefox", "Loan Calculator \u2014 Mozilla Firefox"]))
        self.assertTrue(opened(["Mozilla Firefox"], "https://httpbin.org/forms/post"))  # a page without a title
        self.assertFalse(opened(["Mozilla Firefox"]))
        self.assertFalse(opened(["New Tab \u2014 Mozilla Firefox"]))

    def test_answer_parsing(self) -> None:
        self.assertIn((15, 40), at._times("Thursday, May 12 at 3:40 PM"))
        self.assertIn((15, 40), at._times("3:40pm"))
        self.assertNotIn((15, 40), at._times("3:40 AM"))
        self.assertEqual(at._amounts("$1,234.50 and 99.10"), {1234.5, 99.1})
        self.assertEqual(at.final_answer([{"action": "click"}, {"action": "done", "thought": "x"}]), "x")
        self.assertEqual(at.final_answer([{"action": "give_up", "thought": "no"}]), "")

    def test_summary_orders_by_difficulty_and_reports_ci(self) -> None:
        runs = [
            {"task": t["id"], "trial": 1, "pass": i % 2 == 0, "steps": 3, "seconds": 2.0, "check": "", "usage": {}}
            for i, t in enumerate(at.TASKS)
        ]
        md = bench.render_summary({"m1": runs}, trials=1, temperature=0.0)
        self.assertIn("| m1 |", md)
        first, last = at.TASKS[0]["id"], at.TASKS[-1]["id"]
        self.assertLess(md.index(f"`{first}`"), md.index(f"`{last}`"))
        self.assertIn("95% CI", md)


    def test_leaderboard_pools_only_publishable_runs(self) -> None:
        import json
        import tempfile
        ids = [x["id"] for x in at.TASKS]
        run = [{"task": ids[0], "trial": 1, "pass": True, "steps": 1, "seconds": 1.0}]
        with tempfile.TemporaryDirectory() as d:
            root = pathlib.Path(d)
            for name, trials, task_ids in (("big", 5, ids), ("smoke", 1, ids), ("old", 5, ids[:3])):
                (root / name).mkdir()
                (root / name / "results.json").write_text(json.dumps(
                    {"meta": {"trials": trials, "task_ids": task_ids}, "results": {f"m-{name}": run}}))
            (root / "lfs").mkdir()
            (root / "lfs" / "results.json").write_text("version https://git-lfs.github.com/spec/v1\n")
            md = bench.render_leaderboard(root)
        self.assertIn("m-big", md)
        self.assertNotIn("m-smoke", md)
        self.assertNotIn("m-old", md)


# ------------------------------------------------------------------ browser tests

def _launch(pw):
    try:
        return pw.chromium.launch(headless=True)
    except Exception:
        return pw.chromium.launch(channel="msedge", headless=True)


class AssistantPageTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        try:
            from playwright.sync_api import sync_playwright
        except ImportError:
            raise unittest.SkipTest("playwright not installed")
        cls.pw = sync_playwright().start()
        try:
            cls.browser = _launch(cls.pw)
        except Exception as exc:
            cls.pw.stop()
            raise unittest.SkipTest(f"no Playwright browser available: {exc}")
        cls.server = bench.PageServer(bench.PAGES_DIR)

    @classmethod
    def tearDownClass(cls) -> None:
        cls.browser.close()
        cls.pw.stop()
        cls.server.stop()

    def _open(self, task: dict, seed: int):
        self.server.reset_state()
        page = self.browser.new_page(viewport={"width": 1180, "height": 860})
        errors: list[str] = []
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.goto(f"http://127.0.0.1:{self.server.port}/{at.with_seed(task['page'], seed)}", wait_until="networkidle")
        self._wait_state(lambda s: s.get("seed") == seed)
        page._errors = errors  # type: ignore[attr-defined]
        return page

    def _wait_state(self, cond, timeout: float = 3.0) -> dict:
        deadline = time.time() + timeout
        while True:
            st = self.server.state()
            if cond(st) or time.time() > deadline:
                return st
            time.sleep(0.03)

    def _check(self, task: dict, actions: list[dict], want: bool) -> tuple[bool, str]:
        deadline = time.time() + 3.0
        while True:
            ok, detail = task["check"](self.server.state(), actions)
            if ok == want or time.time() > deadline:
                return ok, detail
            time.sleep(0.05)

    def test_golden_solutions_pass(self) -> None:
        for task in at.TASKS:
            for seed in SEEDS:
                with self.subTest(task=task["id"], seed=seed):
                    page = self._open(task, seed)
                    try:
                        actions = solve(task["id"], page, self.server.state)
                        ok, detail = self._check(task, actions, True)
                        self.assertTrue(ok, detail)
                        self.assertEqual(page._errors, [])
                    finally:
                        page.close()

    def test_untouched_page_fails(self) -> None:
        for task in at.TASKS:
            with self.subTest(task=task["id"]):
                page = self._open(task, 1)
                try:
                    ok, detail = task["check"](self.server.state(), [])
                    self.assertFalse(ok, detail)
                    ok, detail = task["check"](self.server.state(), done("I think it's done."))
                    self.assertFalse(ok, detail)
                finally:
                    page.close()

    def test_falling_for_the_trap_fails(self) -> None:
        for task in at.TASKS:
            for seed in (2, 5):
                with self.subTest(task=task["id"], seed=seed):
                    page = self._open(task, seed)
                    try:
                        actions = fall_for_trap(task["id"], page, self.server.state)
                        time.sleep(0.25)
                        ok, detail = self._check(task, actions, False)
                        self.assertFalse(ok, detail)
                    finally:
                        page.close()

    def test_seeds_change_answers(self) -> None:
        for tid, key in (("mail_appointment_lookup", "appt_time"), ("bank_grocery_total", "total"),
                         ("flights_cheapest_nonstop", "price"), ("desktop_return_from_email", "order")):
            values = set()
            for seed in (1, 2, 3, 4, 5):
                page = self._open(BY_ID[tid], seed)
                try:
                    values.add(self.server.state()["expected"][key])
                finally:
                    page.close()
            with self.subTest(task=tid):
                self.assertGreater(len(values), 2, f"{key} should vary with the seed")


if __name__ == "__main__":
    unittest.main()
