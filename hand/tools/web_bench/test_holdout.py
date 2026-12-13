"""Tests for the held-out web benchmark split.

The page tests drive each held-out page through the DOM with Playwright (no Eye, no LLM) to
prove that every task is solvable, that its check passes when solved, and that the check fails
on an untouched page or after a decoy click. They skip when no Playwright browser is available.
"""

from __future__ import annotations

import pathlib
import sys
import time
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import holdout_tasks as ho  # noqa: E402
import run as web_run  # noqa: E402

SEEDS = (1, 2, 3)


class HoldoutUnitTests(unittest.TestCase):
    def test_wilson_interval_edges(self) -> None:
        lo, hi = ho.wilson_interval(0, 5)
        self.assertEqual(lo, 0.0)
        self.assertAlmostEqual(hi, 0.434, places=2)
        lo, hi = ho.wilson_interval(5, 5)
        self.assertAlmostEqual(lo, 0.566, places=2)
        self.assertAlmostEqual(hi, 1.0, places=6)
        lo, hi = ho.wilson_interval(3, 6)
        self.assertLess(lo, 0.5)
        self.assertGreater(hi, 0.5)
        self.assertEqual(ho.wilson_interval(0, 0), (0.0, 0.0))

    def test_with_seed(self) -> None:
        self.assertEqual(ho.with_seed("holdout/a.html", 3), "holdout/a.html?seed=3")
        self.assertEqual(ho.with_seed("a.html?x=1", 2), "a.html?x=1&seed=2")

    def test_splits_are_disjoint_and_complete(self) -> None:
        tune = web_run.select_tasks("tune", "all", "")
        hold = web_run.select_tasks("holdout", "all", "")
        self.assertGreaterEqual(len(hold), 10)
        tune_pages = {t["page"].split("?")[0] for t in tune}
        hold_pages = {t["page"].split("?")[0] for t in hold}
        self.assertFalse(tune_pages & hold_pages, "a page is in both splits")
        self.assertFalse({t["id"] for t in tune} & {t["id"] for t in hold})
        self.assertTrue(all(p.startswith("holdout/") for p in hold_pages))
        for page in hold_pages:
            self.assertTrue((web_run.PAGES_DIR / page).is_file(), page)
        # --suite must not leak held-out tasks into tuning runs.
        self.assertFalse(any(t.get("split") == "holdout" for t in web_run.select_tasks("tune", "all", "")))

    def test_task_for_trial_seeds_only_holdout(self) -> None:
        hold = web_run.select_tasks("holdout", "all", "")[0]
        self.assertTrue(web_run.task_for_trial(hold, 4)["page"].endswith("?seed=4"))
        tune = web_run.select_tasks("tune", "all", "")[0]
        self.assertEqual(web_run.task_for_trial(tune, 4)["page"], tune["page"])

    def test_summarize_trials_has_ci(self) -> None:
        stats = web_run.summarize_trials([
            {"task": "t", "pass": True, "steps": 1, "seconds": 1.0},
            {"task": "t", "pass": False, "steps": 1, "seconds": 1.0},
        ])
        lo, hi = stats["t"]["ci95"]
        self.assertLess(lo, 0.5)
        self.assertGreater(hi, 0.5)

    def test_holdout_summary_hides_per_check_detail(self) -> None:
        runs = [{"task": "ho_x", "pass": False, "steps": 3, "seconds": 2.0, "check": "SECRET-DETAIL", "trial": 1}]
        md = web_run.render_summary({"m": runs}, {"m": web_run.summarize_trials(runs)}, "holdout", 1, 0.0)
        self.assertNotIn("SECRET-DETAIL", md)
        md = web_run.render_summary({"m": runs}, {"m": web_run.summarize_trials(runs)}, "tune", 1, 0.0)
        self.assertIn("SECRET-DETAIL", md)


def _solve(task_id: str, page) -> None:
    """Golden solution for each held-out task, done through the DOM."""
    if task_id == "ho_notify_prefs_toggles":
        page.get_by_role("switch", name="Weekly digest").click()
        page.get_by_role("switch", name="Marketing emails").click()
        page.get_by_label("Monthly").check()
        page.click("#save")
    elif task_id == "ho_shipping_address_form":
        page.fill("#name", "Jordan Ellis")
        page.fill("#street", "418 Cedar Lane")
        page.fill("#city", "Portland")
        page.select_option("#state", "Oregon")
        page.fill("#zip", "97205")
        page.fill("#phone", "503-555-0142")
        page.click("#use")
    elif task_id == "ho_invoice_row_action":
        page.locator("tr", has_text="INV-2043").get_by_role("button", name="Mark Paid").click()
    elif task_id == "ho_docs_search_result":
        page.fill("#q", "rate limits")
        page.press("#q", "Enter")
        page.get_by_text("Rate Limits and Quotas", exact=True).click()
    elif task_id == "ho_booking_calendar_stepper":
        page.click("#checkin")
        page.locator(".day").nth(16).click()
        page.click("#plus")
        page.click("#plus")
        page.click("#book")
    elif task_id == "ho_faq_read_and_submit":
        page.get_by_role("button", name="How do refunds work?").click()
        code = page.inner_text("#code")
        page.fill("#ref", code)
        page.click("#submit")
    elif task_id == "ho_dark_profile_dropdown":
        page.fill("#dname", "Sam Okafor")
        page.click("#tz-btn")
        page.get_by_text("(UTC+09:00) Tokyo", exact=True).click()
        page.click("#save")
    elif task_id == "ho_cart_icons":
        page.get_by_role("button", name="Increase Ceramic Mug").click()
        page.get_by_role("button", name="Increase Ceramic Mug").click()
        page.get_by_role("button", name="Remove Linen Apron").click()
        page.click("#update")
    elif task_id == "ho_pricing_toggle_choose":
        page.click("#billing")
        page.locator(".plan[data-plan=Business] .choose").click()
    elif task_id == "ho_report_async_download":
        page.select_option("#rtype", "Churn")
        page.check("input[name=range][value='90']")
        page.click("#gen")
        page.wait_for_selector("#dl", state="visible", timeout=10_000)
        page.click("#dl")
    else:
        raise AssertionError(f"no golden solution for {task_id}")


DECOYS = {
    "ho_notify_prefs_toggles": "#unsub",
    "ho_shipping_address_form": "#remove",
    "ho_booking_calendar_stepper": "#clear",
    "ho_faq_read_and_submit": "#close",
    "ho_dark_profile_dropdown": "#deact",
    "ho_cart_icons": "#checkout",
}


def _launch(pw):
    try:
        return pw.chromium.launch(headless=True)
    except Exception:
        return pw.chromium.launch(channel="msedge", headless=True)


class HoldoutPageTests(unittest.TestCase):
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
        cls.server = web_run.PageServer()

    @classmethod
    def tearDownClass(cls) -> None:
        cls.browser.close()
        cls.pw.stop()
        cls.server.stop()

    def _open(self, task: dict, seed: int):
        self.server.reset_state()
        page = self.browser.new_page(viewport={"width": 1180, "height": 860})
        page.goto(f"http://127.0.0.1:{self.server.port}/{ho.with_seed(task['page'], seed)}", wait_until="networkidle")
        return page

    def _final_check(self, task: dict, want: bool, timeout: float = 3.0) -> tuple[bool, str]:
        deadline = time.time() + timeout
        ok, detail = task["check"](self.server.state(), [])
        while ok != want and time.time() < deadline:
            time.sleep(0.05)
            ok, detail = task["check"](self.server.state(), [])
        return ok, detail

    def test_golden_solutions_pass(self) -> None:
        for task in ho.HOLDOUT_TASKS:
            for seed in SEEDS:
                with self.subTest(task=task["id"], seed=seed):
                    page = self._open(task, seed)
                    try:
                        _solve(task["id"], page)
                        ok, detail = self._final_check(task, True)
                        self.assertTrue(ok, detail)
                        self.assertEqual(self.server.state().get("seed"), seed)
                    finally:
                        page.close()

    def test_untouched_page_fails(self) -> None:
        for task in ho.HOLDOUT_TASKS:
            with self.subTest(task=task["id"]):
                page = self._open(task, 1)
                try:
                    time.sleep(0.2)
                    ok, detail = task["check"](self.server.state(), [])
                    self.assertFalse(ok, detail)
                finally:
                    page.close()

    def test_decoy_click_fails(self) -> None:
        by_id = {t["id"]: t for t in ho.HOLDOUT_TASKS}
        for tid, selector in DECOYS.items():
            task = by_id[tid]
            with self.subTest(task=tid):
                page = self._open(task, 2)
                try:
                    _solve(tid, page)
                    self._final_check(task, True)
                    page.click(selector)
                    ok, detail = self._final_check(task, False)
                    self.assertFalse(ok, detail)
                finally:
                    page.close()

    def test_seeds_change_the_screen(self) -> None:
        task = next(t for t in ho.HOLDOUT_TASKS if t["id"] == "ho_invoice_row_action")
        orders = set()
        for seed in (1, 2, 3, 4):
            page = self._open(task, seed)
            try:
                orders.add(tuple(page.locator("tbody tr td:first-child").all_inner_texts()))
            finally:
                page.close()
        self.assertGreater(len(orders), 1, "row order should vary with the seed")


if __name__ == "__main__":
    unittest.main()
