"""The agent people start themselves, run with the real-website checks; no browser, model or hand is started."""
import json
import pathlib
import sys
import types

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import real_sites  # noqa: F401  (puts sight_agent on the path)
import sight_agent


def run(monkeypatch, replies, steps=3, **hooks):
    sent, asked = [], []
    obs = {"revision": {"epoch": 1, "sequence": 1}, "elements": [
        {"id": "a", "role": "Button", "label": "Accept all cookies", "confidence": 0.9,
         "bounds": {"x": 300, "y": 300, "width": 160, "height": 30}}]}

    def http(method, url, body=None, token=None, timeout=120):
        if url.endswith("/health"):
            return 200, {"gate_mode": "guarded"}
        if "observe?tier=0" in url:
            return 304, ""
        if url.endswith("/observe"):
            return 200, obs
        sent.append(body)
        return 200, {"status": "Done", "detail": ""}

    class Llm:
        provider = types.SimpleNamespace(name="nanogpt")

        def check_ready(self):
            pass

        def chat(self, body, timeout=0):
            asked.append(body)
            return 200, {"choices": [{"message": {"content": json.dumps(replies.pop(0))}}]}

    monkeypatch.setattr(sight_agent, "http_req", http)
    monkeypatch.setattr(sight_agent, "resolve", lambda *a: (Llm(), "m"))
    out = sight_agent.run_goal("look it up", "nanogpt:m", "e", "h", "l", "s", None, None, max_steps=steps, **hooks)
    return out, sent, asked


def act(action, **more):
    return {"thought": "42", "actions": [{"action": action, "element": None, "to_element": None, "text": None, "keys": None, "amount": None, **more}]}


def test_a_refused_step_is_not_sent_and_the_model_is_told(monkeypatch):
    out, sent, asked = run(monkeypatch, [act("click", element=1), act("done")],
                           before_act=lambda a, el, els: "not clicked: gives consent" if el else None)
    assert sent == [] and "gives consent" in asked[1]["messages"][1]["content"]
    assert out["status"] == "done"


def test_a_human_check_ends_the_run_before_the_model_is_asked(monkeypatch):
    out, sent, asked = run(monkeypatch, [act("done")], before_step=lambda step, obs, els: "human check")
    assert out["status"] == "stopped" and not sent and not asked


def test_the_check_reads_the_agents_own_log(monkeypatch):
    from product_run import for_check
    out, _, asked = run(monkeypatch, [act("key", keys="alt+left"), act("done")])
    actions = for_check(out["actions"])
    assert actions[0]["keys"] == "alt+left"
    assert real_sites.make_check(None, "42")({}, actions)[0]
    assert "response_format" not in asked[0]  # NanoGPT sorts the keys of a strict format


def test_a_wrong_finish_goes_back_to_the_model_and_the_log_says_so(monkeypatch):
    fault = {"values": [{"asked": "3", "shown": "6", "same": False}], "fault": "The cart has 6 instead of 3."}
    out, sent, asked = run(monkeypatch, [act("done"), fault, act("key", keys="tab"), act("done")])
    assert out["status"] == "done" and len(sent) == 1
    assert [a["action"] for a in out["actions"]] == ["second_look", "key", "done"]
    assert "The cart has 6 instead of 3." in asked[2]["messages"][1]["content"]


def test_a_long_answer_is_kept_whole_for_the_user_the_check_and_the_second_look(monkeypatch):
    from product_run import for_check
    long = "I went through all the rows of the table. " * 12 + "The most wins were 53, in 2008."
    fine = {"values": [], "fault": ""}
    out, _, asked = run(monkeypatch, [act("key", keys="tab"), {**act("done"), "thought": long}, fine])
    assert out["actions"][-1]["thought"] == long
    assert real_sites.make_check(None, r"\b53\b")({}, for_check(out["actions"]))[0]
    assert "53, in 2008" in json.dumps(asked[2]["messages"])


def test_a_step_that_is_refused_by_now_is_asked_for_again_first_told_then_without_its_line(monkeypatch):
    click, other = act("click", element=1), act("key", keys="tab")
    fine = {"values": [], "fault": ""}
    # the page never changes: the click fails twice, then it is refused
    out, sent, asked = run(monkeypatch, [click, click, click, click, other, act("done"), fine], steps=6)
    told, without = ([b["messages"][1]["content"] for b in asked if words in b["messages"][1]["content"]]
                     for words in ("[1] was clicked before and cannot be used now", "is not in the list any more"))
    assert told and '[1] Button "Accept all cookies"' in told[0]
    assert without and '[1] Button "Accept all cookies"' not in without[0]
    assert sent[-1]["keys"] == "tab" and not [a for a in out["actions"] if a["action"] == "blocked"]


def test_scrolling_to_what_is_on_the_screen_is_asked_about_and_then_goes_further(monkeypatch):
    look = act("scroll", text="Accept all cookies")
    _, sent, asked = run(monkeypatch, [look, look, act("done"), {"values": [], "fault": ""}])
    assert "No scrolling is needed: [1]" in asked[1]["messages"][1]["content"]
    assert len(sent) == 1 and sent[0]["do"] == "scroll"
