"""Runner regressions using in-memory services, never desktop input."""
import copy
import json
import threading
from unittest.mock import Mock

import pytest

from cue.server.runner import EventBus, GoalRunner


def setup_runner(tmp_path, monkeypatch, actions):
    monkeypatch.setenv("SIGHT_SECOND_LOOK", "off")  # the replies below are counted out
    element = {"id": "field", "label": "Search", "role": "TextBox",
               "bounds": {"x": 10, "y": 10, "width": 100, "height": 30}}
    obs = {"revision": {"epoch": 1, "sequence": 1}, "elements": [element]}
    monkeypatch.setattr("sight_agent.select_and_format_scene", lambda *a, **k: ([element], "1 Search"))
    hand = Mock()
    hand.health.return_value = (True, {"gate_mode": "strict"})
    hand.act.return_value = (200, {"status": "Done"})
    eye = Mock()
    eye.observe.side_effect = lambda sid: (200, copy.deepcopy(obs))
    eye.peek.return_value = (304, {})
    llm = Mock()
    replies = iter(actions)
    llm.chat_completions.side_effect = lambda *a, **k: (200, {"choices": [{"message": {"content": json.dumps(next(replies))}}]})
    runner = GoalRunner(mock_mode=False, mock_backend=None, eye_client=eye,
                        hand_client=hand, llm_client=llm, event_bus=EventBus(),
                        get_active_session=lambda: "session", set_active_session=lambda _: None,
                        runs_path=tmp_path / "runs.jsonl")
    return runner, hand, llm, obs


def start(runner):
    return runner.start_run(goal="Use the form", model="test", max_steps=3)["run_id"]


def finish(runner):
    runner._thread.join(3)
    if runner._thread.is_alive():
        runner.stop()
        runner._thread.join(3)
        pytest.fail("runner did not finish")


DONE = {"thought": "Finished", "actions": [{"action": "done"}]}


@pytest.mark.parametrize("targeted", [True, False])
def test_type_replaces_only_targeted_field(tmp_path, monkeypatch, targeted):
    action = {"action": "type", "text": "new"}
    if targeted:
        action["element"] = 1
    runner, hand, _, _ = setup_runner(tmp_path, monkeypatch, [{"actions": [action]}, DONE])
    start(runner)
    finish(runner)
    assert hand.act.call_args.args[0]["replace"] is targeted


def test_previous_notes_reach_next_prompt(tmp_path, monkeypatch):
    runner, _, llm, _ = setup_runner(tmp_path, monkeypatch, [
        {"thought": "The reference is ABC-42", "actions": [{"action": "key", "keys": "ctrl+a"}]}, DONE])
    start(runner)
    finish(runner)
    assert "Your earlier notes (oldest first): The reference is ABC-42" in llm.chat_completions.call_args.args[0]["messages"][1]["content"]


@pytest.mark.parametrize("outcome", ["approved", "missing", "stop", "retry_stale"])
def test_approval_wait_and_resume(tmp_path, monkeypatch, outcome):
    runner, hand, _, _ = setup_runner(tmp_path, monkeypatch, [
        {"actions": [{"action": "click", "element": 1}]}, DONE])
    pending = threading.Event()
    release = threading.Event()
    hand.act.side_effect = [
        (200, {"status": "NeedsUser", "approval_id": "local-1", "detail": "Approve at hand"}),
        (200, {"status": "Stale" if outcome == "retry_stale" else "Done", "detail": "screen changed"}),
    ]

    def approvals():
        pending.set()
        release.wait(2)
        return 200, [] if outcome == "missing" else [{"id": "local-1", "approved": True}]

    hand.approvals.side_effect = approvals
    rid = start(runner)
    try:
        assert pending.wait(1), "NeedsUser must wait and poll the hand"
        assert runner.status_snapshot()["state"] == "needs_approval"
        assert runner.get_run(rid)["finished_at_ms"] is None
        with pytest.raises(RuntimeError):
            start(runner)
        if outcome == "stop":
            runner.stop()
        release.set()
        finish(runner)
        rec = runner.get_run(rid)
        if outcome == "approved":
            assert rec["status"] == "done"
            initial, retry = [c.args[0] for c in hand.act.call_args_list]
            assert retry == {**initial, "approval_id": "local-1"}
        else:
            assert rec["status"] == ("stopped" if outcome == "stop" else "error")
            assert hand.act.call_count == (2 if outcome == "retry_stale" else 1)
            assert any(word in rec["summary"].lower() for word in ["stop", "refus", "expir", "chang", "stale"])
    finally:
        release.set()
        runner.stop()
        runner._thread.join(3)


def test_an_allowed_step_that_shows_nothing_at_once_goes_back_to_the_model(tmp_path, monkeypatch):
    runner, hand, llm, _ = setup_runner(tmp_path, monkeypatch, [{"actions": [{"action": "click", "element": 1}]}, DONE])
    hand.act.side_effect = [(200, {"status": "NeedsUser", "approval_id": "a1"}), (200, {"status": "NoEffect", "detail": "nothing changed in time"})]
    hand.approvals.return_value = (200, [{"id": "a1", "approved": True}])
    rid = start(runner)
    finish(runner)
    assert runner.get_run(rid)["status"] == "done" and hand.act.call_count == 2
    assert "nothing changed in time" in llm.chat_completions.call_args.args[0]["messages"][1]["content"]


def test_stop_while_approval_remains_unapproved(tmp_path, monkeypatch):
    runner, hand, _, _ = setup_runner(tmp_path, monkeypatch, [
        {"actions": [{"action": "click", "element": 1}]}])
    polled = threading.Event()
    hand.act.return_value = (200, {"status": "NeedsUser", "approval_id": "local-1"})

    def approvals():
        polled.set()
        return 200, [{"id": "local-1", "approved": False}]

    hand.approvals.side_effect = approvals
    rid = start(runner)
    try:
        assert polled.wait(1)
        assert runner.get_run(rid)["finished_at_ms"] is None
        runner.stop()
        finish(runner)
        assert runner.get_run(rid)["status"] == "stopped"
        assert hand.act.call_count == 1
    finally:
        runner.stop()
        runner._thread.join(3)


def test_stop_wins_over_a_polling_error(tmp_path, monkeypatch):
    runner, hand, _, _ = setup_runner(tmp_path, monkeypatch, [
        {"actions": [{"action": "click", "element": 1}]}])
    hand.act.return_value = (200, {"status": "NeedsUser", "approval_id": "local-1"})

    def approvals():
        runner.stop()
        raise RuntimeError("connection closed")

    hand.approvals.side_effect = approvals
    rid = start(runner)
    finish(runner)
    assert runner.get_run(rid)["status"] == "stopped"
    assert hand.act.call_count == 1


def test_the_shortcuts_run_in_cue_too_and_stop_ends_them(tmp_path, monkeypatch):
    monkeypatch.setenv("SIGHT_SHORTCUTS", "on")
    runner, hand, llm, _ = setup_runner(tmp_path, monkeypatch, [
        {"actions": [{"action": "scroll", "element": 1, "text": "Submit", "amount": -5}]}, DONE])
    start(runner)
    finish(runner)
    assert hand.act.call_count == 2 and "the page ended" in runner.list_runs()[0]["summary"] + llm.chat_completions.call_args.args[0]["messages"][1]["content"]

    runner, hand, _, _ = setup_runner(tmp_path, monkeypatch, [
        {"actions": [{"action": "scroll", "element": 1, "text": "Submit", "amount": -5}]}, DONE])
    hand.act.side_effect = lambda _req: (runner.stop(), (200, {"status": "Done"}))[1]
    start(runner)
    finish(runner)
    assert hand.act.call_count == 1 and runner.list_runs()[0]["status"] == "stopped"


def test_a_wrong_finish_goes_back_to_the_model(tmp_path, monkeypatch):
    runner, hand, llm, _ = setup_runner(tmp_path, monkeypatch, [
        DONE, {"values": [{"asked": "3", "shown": "6", "same": False}], "fault": "The cart has 6 instead of 3."},
        {"actions": [{"action": "click", "element": 1}]}, DONE])
    monkeypatch.setenv("SIGHT_SECOND_LOOK", "on")
    start(runner)
    finish(runner)
    assert hand.act.call_count == 1 and runner.list_runs()[0]["status"] == "done"
    assert "The cart has 6 instead of 3." in llm.chat_completions.call_args_list[2].args[0]["messages"][1]["content"]


def test_cue_runs_the_very_loop_of_the_command_line():
    import sight_agent
    from cue.server import runner
    assert runner.run_steps is sight_agent.run_steps and sight_agent.run_goal.__module__ == runner.run_steps.__module__


def test_with_pictures_on_the_model_gets_one_in_cue_too(tmp_path, monkeypatch):
    monkeypatch.setenv("SIGHT_PICTURE", "on")
    runner, _, llm, _ = setup_runner(tmp_path, monkeypatch, [DONE])
    runner.eye.frame_jpg.return_value = (200, b"JPG", "image/jpeg")
    start(runner)
    finish(runner)
    content = llm.chat_completions.call_args.args[0]["messages"][1]["content"]
    assert [part["type"] for part in content] == ["text", "image_url"]


@pytest.mark.parametrize("approve", [True, False])
def test_a_person_answers_in_cue_and_only_for_the_step_that_waits(tmp_path, monkeypatch, approve):
    runner, hand, _, _ = setup_runner(tmp_path, monkeypatch, [{"actions": [{"action": "click", "element": 1}]}, DONE])
    hand.act.side_effect = [(200, {"status": "NeedsUser", "approval_id": "a1", "detail": "click Buy"}), (200, {"status": "Done"})]
    pending = [{"id": "a1", "approved": False}, {"id": "other", "approved": False}]
    hand.approvals.side_effect = lambda: (200, copy.deepcopy(pending))

    def answer(aid, yes):
        if yes:
            pending[0]["approved"] = True
        else:
            pending.pop(0)
        return 200, {"id": aid, "approved": yes}

    hand.answer.side_effect = answer
    assert runner.answer_approval("a1", True)[0] == 409  # no run waits
    rid = start(runner)
    for _ in range(200):
        if runner.status_snapshot()["approval"]:
            break
        threading.Event().wait(0.01)
    assert runner.status_snapshot()["approval"] == {"id": "a1", "detail": "click Buy"}
    assert runner.answer_approval("other", True)[0] == 409 and not hand.answer.called
    assert runner.answer_approval("a1", approve)[0] == 200
    finish(runner)
    assert runner.get_run(rid)["status"] == ("done" if approve else "error")
    assert hand.act.call_count == (2 if approve else 1) and runner.status_snapshot()["approval"] is None


def test_the_step_that_was_going_on_at_a_stop_is_in_the_history(tmp_path, monkeypatch):
    runner, hand, _, _ = setup_runner(tmp_path, monkeypatch, [{"thought": "Go", "actions": [{"action": "key", "keys": "tab"}] * 2}])
    hand.act.side_effect = lambda _req: (runner.stop(), (200, {"status": "Done"}))[1]
    rid = start(runner)
    finish(runner)
    rec = runner.get_run(rid)
    assert rec["status"] == "stopped" and hand.act.call_count == 1 and rec["steps"][0]["results"][0]["status"] == "Done"
