import pathlib
import sys
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import run as web_run


class WebBenchTests(unittest.TestCase):
    def test_wizard_checker(self) -> None:
        ok, _ = web_run._check_wizard({
            "org_name": "Helios Labs",
            "admin_email": "ops@helios.io",
            "country": "Germany",
            "start_date": "2026-09-15",
            "plan": "Team Pro",
            "sso": True,
            "promo_applied": True,
            "review_reached": True,
            "confirmed": False,
        })
        self.assertTrue(ok)
        bad, detail = web_run._check_wizard({"org_name": "Helios Labs", "country": "Canada"})
        self.assertFalse(bad)
        self.assertIn("country=MISS", detail)

    def test_long_scroll_checker(self) -> None:
        ok, _ = web_run._check_long_scroll({
            "maya_promoted": True,
            "webhook_url": "https://hooks.acme.dev/v2",
            "webhook_active": True,
            "webhook_saved": True,
            "decoy_clicks": [],
        })
        self.assertTrue(ok)
        bad, _ = web_run._check_long_scroll({
            "maya_promoted": True,
            "webhook_url": "https://hooks.acme.dev/v2",
            "webhook_active": True,
            "webhook_saved": True,
            "decoy_clicks": ["delete_workspace"],
        })
        self.assertFalse(bad)

    def test_login_mfa_checker(self) -> None:
        ok, _ = web_run._check_login_mfa({
            "email": "ops@acme.dev",
            "otp_entered": "482910",
            "unlocked": True,
            "decoy_clicks": [],
        })
        self.assertTrue(ok)

    def test_summarize_trials_detects_flakiness(self) -> None:
        stats = web_run.summarize_trials([
            {"task": "t1", "pass": True, "steps": 4, "seconds": 10.0},
            {"task": "t1", "pass": False, "steps": 8, "seconds": 20.0},
            {"task": "t2", "pass": True, "steps": 3, "seconds": 5.0},
            {"task": "t2", "pass": True, "steps": 3, "seconds": 7.0},
        ])
        self.assertTrue(stats["t1"]["flaky"])
        self.assertEqual(stats["t1"]["passed"], 1)
        self.assertEqual(stats["t1"]["pass_rate"], 0.5)
        self.assertFalse(stats["t2"]["flaky"])
        self.assertEqual(stats["t2"]["mean_seconds"], 6.0)


if __name__ == "__main__":
    unittest.main()
