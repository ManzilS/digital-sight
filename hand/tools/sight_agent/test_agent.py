import unittest
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from sight_agent import (
    OpenListScroller,
    options_named,
    ListOpeners,
    StuckTracker,
    batch_signature,
    build_system_prompt,
    confirmation_line,
    mark_dead_clicks,
    notes_line,
    open_list_under,
    parse_reply,
    screen_fingerprint,
    strip_premature_done,
    wanted_option,
    already_chosen,
)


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

    def test_parse_reply_with_the_action_before_the_braces(self):
        got = parse_reply('I\u2019ll set the down payment to zero.click{"element": 20, "text": null}type{"element": 20, "text": "0"}')
        self.assertEqual([(a["action"], a["element"]) for a in got["actions"]], [("click", 20), ("type", 20)])
        self.assertEqual(got["thought"], "I\u2019ll set the down payment to zero.")
        self.assertIsNone(parse_reply("I\u2019ll set the down payment to zero."))
        self.assertIsNone(parse_reply('click{"element": '))

    def test_parse_reply_with_a_bare_word_among_the_actions(self):
        self.assertEqual(parse_reply('{"thought": "it costs $24.95", "actions": ["done"]}')["actions"], [{"action": "done"}])
        both = parse_reply('{"thought": null, "actions": [{"action": "click", "element": 3}, "element"]}')
        self.assertEqual((both["thought"], both["actions"]), ("", [{"action": "click", "element": 3}]))
        self.assertIsNone(parse_reply('{"thought": "x", "actions": ["click it"]}'))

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

    def test_episodic_failure_memory_blocks_repeated_batch_and_aborts(self):
        st = StuckTracker()
        batch = [
            {"action": "key", "keys": "win+r"},
            {"action": "type", "element": None, "text": "notepad"},
            {"action": "key", "keys": "enter"},
        ]
        sig = batch_signature(batch, [])
        self.assertEqual(sig, 'key "win+r" -> type "notepad" -> key "enter"')

        fp_same = screen_fingerprint('Context (visual): OS=Windows | Site=Battle.net\n[1] Button "Play"')
        # Attempt 1: input sent, but screen did not change on next observe
        st.begin_step_result(sig, [{"status": "Done", "detail": "input sent"}], fp_same)
        st.observe_after_step(fp_same)
        self.assertFalse(st.is_exhausted(sig)[0])
        self.assertIn("screen did not change", st.format_failures())

        # Attempt 2: fails with NoEffect -> now EXHAUSTED
        st.begin_step_result(sig, [{"status": "NoEffect", "detail": "nothing changed"}], fp_same)
        exhausted, reason = st.is_exhausted(sig)
        self.assertTrue(exhausted)
        self.assertIn("NoEffect", reason)
        self.assertIn("EXHAUSTED", st.format_failures())

        # Attempt 3 & 4 blocked -> should_abort triggers with clear user summary
        st.record_blocked(sig, reason)
        self.assertIsNone(st.should_abort())
        st.record_blocked(sig, reason)
        abort_msg = st.should_abort()
        self.assertIsNotNone(abort_msg)
        self.assertIn('key "win+r" -> type "notepad" -> key "enter"', abort_msg)
        self.assertIn("NoEffect", abort_msg)

    def test_screen_fingerprint_ignores_clock_ticks_and_resets_on_progress(self):
        st = StuckTracker()
        fp1 = screen_fingerprint('Context (visual): OS=Windows\n[1] Icon "5:23 PM 12/7/2026"\n[2] Button "Play"')
        fp2 = screen_fingerprint('Context (visual): OS=Windows\n[1] Icon "5:24 PM 12/7/2026"\n[2] Button "Play"')
        fp3 = screen_fingerprint('Context (visual): OS=Windows | App=Notepad\n[1] TextBox "Untitled"')
        self.assertEqual(fp1, fp2)
        self.assertNotEqual(fp1, fp3)

        st.begin_step_result('key "alt+tab"', [{"status": "Done", "detail": "input sent"}], fp1)
        st.observe_after_step(fp2)
        self.assertEqual(st.consecutive_failures, 1)

        st.begin_step_result('click "Notepad"', [{"status": "Done", "detail": "ok"}], fp2)
        st.observe_after_step(fp3)
        self.assertEqual(st.consecutive_failures, 0)

    def test_a_step_that_was_never_sent_is_no_failed_approach(self):
        st = StuckTracker()
        for _ in range(12):
            st.begin_step_result('click "Blue"', [{"status": "TargetLost", "detail": "'Blue' isn't on screen"}], "x")
        self.assertIsNone(st.should_abort())
        self.assertFalse(st.is_exhausted('click "Blue"')[0])

    def test_seven_different_tries_are_not_yet_stuck(self):
        st = StuckTracker()
        for i in range(8):
            self.assertIsNone(st.should_abort())
            st.begin_step_result(f"way {i}", [{"status": "NoEffect", "detail": ""}], "x")
        self.assertIsNotNone(st.should_abort())

    @staticmethod
    def _sent(st, sig, before, after):
        st.begin_step_result(sig, [{"status": "Done", "detail": "input sent"}], before)
        st.observe_after_step(after)

    def test_scrolling_on_through_a_long_page_is_no_failed_approach(self):
        st = StuckTracker()
        for i in range(10):
            self._sent(st, "scroll 5", f"part {i}", f"part {i + 1}")
        self.assertFalse(st.is_exhausted("scroll 5")[0])
        self.assertIsNone(st.should_abort())

    def test_scrolling_up_and_down_over_the_same_screens_is_still_stuck(self):
        st = StuckTracker()
        for _ in range(8):
            self._sent(st, "scroll 5", "top", "bottom")
            self._sent(st, "scroll -5", "bottom", "top")
        self.assertIsNotNone(st.should_abort())

    def test_blocks_before_real_progress_do_not_end_the_task_later(self):
        st = StuckTracker()
        for i in range(4):
            st.record_blocked('click "Male"', "repeated")
            self._sent(st, f'type "{i}"', f"form {i}", f"form {i + 1}")
            self.assertIsNone(st.should_abort())

    def test_submit_may_be_tried_again_once_the_form_was_filled(self):
        st = StuckTracker()
        for _ in range(2):
            st.begin_step_result('click "Submit"', [{"status": "NoEffect", "detail": ""}], "empty")
        self.assertTrue(st.is_exhausted('click "Submit"')[0])
        self._sent(st, 'type "a@b.c" into "Email"', "empty", "filled")
        self.assertFalse(st.is_exhausted('click "Submit"')[0])
        self.assertIn("Submit", st.format_failures())  # still told that it did nothing before

    def test_a_ticked_box_and_the_forty_first_name_are_changes(self):
        off = '[1] Radio "Male" [unchecked]'
        self.assertNotEqual(screen_fingerprint(off), screen_fingerprint('[1] Radio "Male" [checked]'))
        names = [f'[{i}] Button "a{i:02}"' for i in range(45)]
        self.assertNotEqual(screen_fingerprint("\n".join(names)), screen_fingerprint("\n".join(names + ['[46] Text "zz"'])))

    def test_risky_mode_self_piloting_recovery_budget(self):
        prompt = build_system_prompt("risky")
        self.assertIn("self-piloting RISKY mode", prompt)
        self.assertIn("alt+f4", prompt)

        st = StuckTracker(gate_mode="risky")
        fp = screen_fingerprint('Context (visual): OS=Windows\n[1] Button "OK"')
        # Risky mode allows 5 different failed recovery attempts without prematurely aborting.
        for i in range(5):
            st.begin_step_result(f'strategy_{i}', [{"status": "NoEffect", "detail": "no change"}], fp)
        self.assertIsNone(st.should_abort())
        self.assertIn("pivot to a DIFFERENT recovery strategy", st.format_failures())


class ConfirmationLineTests(unittest.TestCase):
    def test_a_new_sent_banner_after_send_is_pointed_out(self):
        before = [{"label": "Send"}, {"label": "Write your reply"}]
        after = [{"label": "Inbox"}, {"label": "Message sent."}]
        line = confirmation_line("Send", after, before)
        self.assertIn("'Message sent.'", line)
        self.assertIn("done", line)

    def test_nothing_without_a_final_click_or_a_new_message(self):
        after = [{"label": "Message sent."}]
        self.assertEqual(confirmation_line("Inbox", after, []), "")
        self.assertEqual(confirmation_line(None, after, []), "")
        self.assertEqual(confirmation_line("Send", after, after), "")  # it was already there
        self.assertEqual(confirmation_line("Send", [{"label": "Sent"}], []), "")  # the folder, 1 word
        offer = [{"label": "No thanks, continue to cancel"}]
        self.assertEqual(confirmation_line("Cancel subscription", offer, []), "")

class DeadClickTests(unittest.TestCase):
    def test_an_element_clicked_twice_for_nothing_is_tagged_on_its_line(self):
        scene = '[Grid]\n  [27] Icon "17"\n  [28] Icon "18"\n[3] Button "New event"'
        out = mark_dead_clicks(scene, {"18": 3, "17": 1})
        self.assertIn('[28] Icon "18" (clicked 3 times, nothing happened', out)
        self.assertIn('  [27] Icon "17"\n', out)
        self.assertTrue(out.endswith('[3] Button "New event"'))
        self.assertEqual(mark_dead_clicks(scene, {}), scene)

class OpenListScrollerTests(unittest.TestCase):
    @staticmethod
    def opts(*labels):
        return [{"label": x} for x in labels]

    def test_a_list_that_stopped_moving_is_scrolled_back(self):
        s, end = OpenListScroller(), self.opts("6:00 PM", "6:30 PM", "7:00 PM")
        self.assertEqual(s.plan("Start", self.opts("7:00 AM", "7:30 AM", "8:00 AM"), None, "")[0], -5)
        self.assertEqual(s.plan("Start", end, -5, "")[0], -5)
        self.assertEqual(s.plan("Start", end, -5, "")[0], 5)  # nothing moved: the bottom
        self.assertEqual(s.plan("Start", self.opts("3:00 PM", "3:30 PM", "4:00 PM"), -5, "")[0], 5)

    def test_a_scroll_that_was_not_sent_does_not_turn_the_list_round(self):
        s, o = OpenListScroller(), self.opts("10:30 AM", "11:00 AM", "11:30 AM")
        self.assertEqual(s.plan("Start", o, None, "")[0], -5)
        s.not_sent("Start")
        self.assertEqual(s.plan("Start", o, None, "")[0], -5)

    def test_an_option_the_model_names_is_not_scrolled_away(self):
        s, o = OpenListScroller(), self.opts("2:30 PM", "4:00 PM", "430 PM")
        want = "I need to select 4:30 PM from the dropdown"
        self.assertEqual(s.plan("Start", o, None, want), (0, ["430 PM"]))
        self.assertEqual(s.plan("Start", o, None, want), (0, ["430 PM"]))
        self.assertEqual(s.plan("Start", o, None, want), (-5, []))  # it insists: scroll
        self.assertEqual(options_named("at 12:30 PM", o), [])

if __name__ == "__main__":
    unittest.main()


class DropdownRepeatHintTest(unittest.TestCase):
    def test_second_click_on_the_same_dropdown_says_to_scroll_its_list(self):
        from sight_agent import StuckTracker

        t = StuckTracker()
        t.record("click", "Choose start time", "Done", "Dropdown")
        t.record("click", "Choose start time", "Done", "Dropdown")
        hint = t.hint()
        self.assertIn('"scroll"', hint)
        self.assertIn("Choose start time", hint)

    def test_repeated_button_click_keeps_the_generic_hint(self):
        from sight_agent import StuckTracker

        t = StuckTracker()
        t.record("click", "Save", "Done", "Button")
        t.record("click", "Save", "Done", "Button")
        self.assertIn("twice in a row", t.hint())
        self.assertNotIn('"scroll"', t.hint())


class NotesLineTest(unittest.TestCase):
    def test_empty_gives_nothing(self):
        self.assertEqual(notes_line([]), "")
        self.assertEqual(notes_line(["", "  "]), "")

    def test_keeps_last_three_distinct_oldest_first(self):
        line = notes_line(["a", "Order is NW-1", "b", "b", "c"])
        self.assertEqual(line, "Your earlier notes (oldest first): Order is NW-1 | b | c\n")

    def test_fact_survives_screen_switch(self):
        line = notes_line(["I found the order number (Nw-594970).", "Open the Returns app."])
        self.assertIn("Nw-594970", line)


def _el(role, x, y, w=150, h=30, label=""):
    return {"role": role, "label": label, "bounds": {"x": x, "y": y, "width": w, "height": h}}


class OpenListUnderTest(unittest.TestCase):
    def test_scroll_goes_to_the_first_option_of_an_open_list(self):
        dd = _el("Dropdown", 270, 502, 154, 38, "Choose start time")
        opts = [_el("Button", 275, 548 + 34 * i, 120, 28, f"{7 + i}:00 AM") for i in range(6)]
        els = [_el("Dropdown", 433, 502, 148, 38), dd, *reversed(opts)]
        self.assertIs(open_list_under(dd, els), opts[0])

    def test_a_button_that_opened_a_list_is_known_as_one(self):
        time = _el("Button", 270, 470, 97, 38, "10:30 AM")
        save = _el("Button", 270, 530, 107, 38, "Save event")
        opts = [_el("Button", 283, 520 + 34 * i, 60, 20, f"{7 + i}:00 AM") for i in range(6)]
        o = ListOpeners()
        self.assertFalse(o.knows(time))
        o.look(save, [time, save], [time, save])  # nothing opened
        self.assertFalse(o.knows(save))
        o.look(time, [time, save], [time, *opts])
        self.assertTrue(o.knows(_el("Button", 270, 470, 90, 38, "4:30 PM")))  # another time chosen
        self.assertFalse(o.knows(opts[0]))

    def test_only_a_list_that_was_seen_to_open_is_open(self):
        price = _el("Dropdown", 270, 470, 97, 30, "20")
        rows = [_el("TextLabel", 283, 510 + 34 * i, 60, 20, f"Row {i}") for i in range(6)]
        o = ListOpeners()
        self.assertTrue(o.knows(price) and open_list_under(price, [price, *rows]))
        self.assertFalse(o.is_open(price))  # other rows of the page stand under it
        o.look(price, [price], [price, *rows])
        self.assertTrue(o.is_open(price))
        go = _el("Button", 270, 470, 150, 30, "Calculate New Date")
        o = ListOpeners()
        o.look(go, [go], [go, *rows])  # that is the result
        self.assertFalse(o.is_open(go) or o.knows(go))

    def test_a_list_left_open_over_other_controls_is_pointed_out(self):
        start, end = _el("Button", 270, 470, 90, 38, "4:30 PM"), _el("Button", 380, 470, 90, 38, "Choose end")
        save = _el("Button", 270, 558, 107, 38, "Save event")
        opts = [_el("Button", 275, 520 + 34 * i, 80, 30, f"{7 + i}:00 AM") for i in range(6)]
        o = ListOpeners()
        o.look(start, [start, end, save], [start, end, *opts])
        self.assertEqual(o.left_open_line([start, end, *opts]), "")  # just opened: to be chosen from
        o.look(None, [start, end, *opts], [start, end, *opts])
        self.assertFalse(o.left_open(start))
        o.look(end, [start, end, *opts], [start, end, *opts])
        self.assertIn("click [1] '4:30 PM' once to close it", o.left_open_line([start, end, *opts]))
        o.look(start, [start, end, *opts], [start, end, save])
        self.assertEqual(o.left_open_line([start, end, save]), "")

    def test_closed_dropdown_with_one_button_below_has_no_list(self):
        dd = _el("Dropdown", 270, 502, 154, 38)
        els = [dd, _el("Button", 270, 558, 107, 38, "Save event"), _el("Button", 386, 558, 78, 38)]
        self.assertIsNone(open_list_under(dd, els))

    def test_an_open_list_is_scrolled_to_the_value_the_task_names(self):
        task = "Add an event on the 18th, from 4:30 PM to 5:30 PM."
        start, end = _el("Button", 270, 470, 90, 38, "Choose start time"), _el("Button", 380, 470, 90, 38, "Choose end")
        times = [_el("Button", 275, 520 + 34 * i, 80, 30, f"{7 + i}:00 AM") for i in range(5)]
        self.assertEqual(wanted_option(start, [start, end, *times], "I open the start time", task), "4:30 PM")
        self.assertEqual(wanted_option(start, [start, end, *times], "the end time is 5:30 PM", task), "5:30 PM")
        chosen = _el("Button", 270, 470, 90, 38, "4:30 PM")
        late = [_el("Button", 385, 520 + 34 * i, 80, 30, f"{1 + i}:30 PM") for i in range(4)]
        self.assertEqual(wanted_option(end, [chosen, end, *late], "open the end time", task), "5:30 PM")
        shown = [_el("Button", 385, 520 + 34 * i, 80, 30, f"{4 + i}:30 PM") for i in range(4)]
        self.assertIsNone(wanted_option(end, [chosen, end, *shown], "I need 5:30 PM", task))
        names = [_el("Button", 275, 520 + 34 * i, 80, 30, n) for i, n in enumerate(("Norway", "Oman", "Peru"))]
        self.assertIsNone(wanted_option(start, [start, *names], "I need 5:30 PM", task))

    def test_a_line_of_text_that_did_nothing_loses_its_number(self):
        scene = '  [9] Button "Archive"\n  [15] Button "Our biggest sale of the season"'
        out = mark_dead_clicks(scene, {"Our biggest sale of the season": 1, "Archive": 1})
        self.assertIn('[9] Button "Archive"', out)
        self.assertNotIn("[15]", out)
        self.assertIn("only text", out)

    def test_a_list_that_shows_the_wanted_value_is_not_opened_again(self):
        task = "Add an event from 4:30 PM to 5:30 PM."
        end = _el("Button", 380, 470, 90, 38, "5:30 PM")
        self.assertTrue(already_chosen(end, "I need to set the end time to 5:30 PM", task))
        self.assertFalse(already_chosen(end, "The start time must be 4:30 PM", task))  # set wrongly: change it
        self.assertFalse(already_chosen(_el("Button", 1, 1, 9, 9, "10:30 AM"), "I need 5:30 PM", task))
        self.assertFalse(already_chosen(_el("Button", 1, 1, 9, 9, "Choose end time"), "I need 5:30 PM", task))


def test_the_picture_goes_beside_the_list_and_only_when_there_is_one():
    from sight_agent import with_picture
    assert with_picture("Screen:", None) == "Screen:"
    text, image = with_picture("Screen:", b"\xff\xd8")
    assert text == {"type": "text", "text": "Screen:"} and image["image_url"]["url"] == "data:image/jpeg;base64,/9g="
