import unittest
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from sight_agent import StuckTracker, build_system_prompt, parse_reply, strip_premature_done


class TestSightAgent(unittest.TestCase):
    def test_prompt_adapts_to_gate_mode(self):
        strict = build_system_prompt("strict")
        guarded = build_system_prompt("guarded")
        risky = build_system_prompt("risky")
        self.assertIn("STRICT mode", strict)
        self.assertIn("GUARDED mode", guarded)
        self.assertIn("RISKY mode", risky)
        self.assertIn("without human approval", risky)

    def test_parse_reply_salvages_truncated_json(self):
        truncated = (
            "<think>reasoning about scroll</think>\n"
            '{"thought": "fill webhook", "actions": ['
            '{"action": "type", "element": 5, "text": "https://a.com", "keys": null, "amount": null}, '
            '{"action": "click", "element": 6, "text": null, "ke'
        )
        parsed = parse_reply(truncated)
        self.assertIsNotNone(parsed)
        self.assertEqual(len(parsed["actions"]), 1)
        self.assertEqual(parsed["actions"][0]["action"], "type")
        self.assertEqual(parsed["actions"][0]["element"], 5)

    def test_strip_premature_done_keeps_verify_turn(self):
        batch = [
            {"action": "click", "element": 9},
            {"action": "done", "element": None},
        ]
        cleaned = strip_premature_done(batch, [])
        self.assertEqual(len(cleaned), 1)
        self.assertEqual(cleaned[0]["action"], "click")

    def test_stuck_tracker_emits_recovery_hint(self):
        st = StuckTracker()
        st.record("scroll", "body", "NoEffect")
        self.assertEqual(st.hint(), "")
        st.record("scroll", "body", "NoEffect")
        self.assertIn("page_down", st.hint())


if __name__ == "__main__":
    unittest.main()
