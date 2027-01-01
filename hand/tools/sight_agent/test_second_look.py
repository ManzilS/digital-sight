import json

import second_look as sl


def reply(fault, *values):
    return json.dumps({"values": [{"asked": a, "shown": s, "same": same} for a, s, same in values], "fault": fault})


def test_a_difference_is_a_fault():
    assert sl.read(reply("Weight is 65.", ("91", "65", False))) == "Weight is 65."
    assert sl.read("```json\n" + reply("Another product.", ("Combination Pliers", "Pliers", False)) + "\n```") == "Another product."


def test_a_form_that_was_not_sent_needs_no_other_value():
    assert sl.read(reply("The form was not sent.", ("Alex Test", "Alex Test", True)))


def test_one_misread_letter_is_no_fault_but_one_digit_is():
    assert sl.read(reply("Another name.", ("Garden chair", "Garden chain", False))) == ""
    assert sl.read(reply("Another text.", ("Good morning", "Good.morning", False))) == ""
    assert sl.read(reply("Another text.", ("Message: Good morning", "Good.morning", False))) == ""
    assert sl.read(reply("Another phone.", ("Pixel 4 XL", "Pixel 3 XL", False)))
    assert sl.read(reply("Another gender.", ("Female", "Male", False)))
    assert sl.read(reply("Two things.", ("Garden chair", "Garden chain", False), ("49", "94", False)))


def test_a_reply_that_cannot_be_read_does_not_hold_up_the_run():
    for raw in ("", "all fine", "{broken", '{"fault": null}', '{"fault": ""}', '{"fault": ["x"]}'):
        assert sl.read(raw) == ""


def test_it_objects_twice_at_most_and_not_when_nothing_was_done_since():
    asked, faults = [], iter(["The cart has 6 instead of 3.", "The form was not sent.", "Another colour."])

    def ask(messages):
        asked.append(messages)
        return reply(next(faults), ("3", "6", False))

    look = sl.SecondLook(ask)
    assert look.fault("goal", ["a"], "answer", "screen")
    assert look.fault("goal", ["a"], "answer", "screen") == ""  # it stands by its answer
    assert look.fault("goal", ["a", "b"], "answer", "screen") == "The form was not sent."
    assert look.fault("goal", ["a", "b", "c"], "answer", "screen") == ""
    assert len(asked) == 2


def test_the_same_objection_is_not_made_twice():
    look = sl.SecondLook(lambda _: reply("The row shows $362, which does not fit.", ("366", "362", False)))
    assert look.fault("goal", ["a"], "answer", "screen") and look.fault("goal", ["a", "b"], "answer", "screen") == ""


def test_an_empty_reply_is_asked_for_once_more():
    replies = ["", reply("Wrong.", ("3", "6", False))]
    assert sl.SecondLook(lambda _: replies.pop(0)).fault("goal", [], "answer", "screen") == "Wrong."


def test_a_failed_request_is_no_fault():
    def ask(_):
        raise OSError("offline")

    assert sl.SecondLook(ask).fault("goal", [], "answer", "screen") == ""


def test_it_can_be_turned_off(monkeypatch):
    monkeypatch.setenv("SIGHT_SECOND_LOOK", "off")
    assert sl.SecondLook(lambda _: 1 / 0).fault("goal", [], "answer", "screen") == ""


def test_the_thoughts_of_the_model_are_not_in_the_request():
    text = json.dumps(sl.messages("the goal", ["click 'Add' -> Done"], "the answer", "the screen"))
    assert all(part in text for part in ("the goal", "click 'Add'", "the answer", "the screen")) and "Notes" not in text


def test_a_small_model_is_asked_only_what_the_answer_leaves_out():
    asked = []

    def ask(messages):
        asked.append(messages)
        return json.dumps({"asked": ["total"], "missing": ["total"]} if "650" not in messages[1]["content"] else {"asked": ["total"], "missing": []})

    look = sl.SecondLook(ask, only_the_answer=True)
    said = look.fault("Report the total.", ["click"], "I can see the total.", "THE SCREEN")
    assert said.startswith(sl.NOT_SAID) and "in your thought" in sl.told(said)
    assert "THE SCREEN" not in json.dumps(asked)
    assert look.fault("Report the total.", ["click", "scroll"], "It is 650.", "") == ""
