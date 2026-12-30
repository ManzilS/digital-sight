"""The same step again on a page that never stands still (E116)."""
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from sight_agent import act_where_it_stands


def el(role, label, y, x=100):
    return {"id": f"{label}{y}", "role": role, "label": label, "confidence": 0.9, "bounds": {"x": x, "y": y, "width": 120, "height": 30}}


PAGE = [el("Button", n, 60 * i + 40) for i, n in enumerate(["Home", "Prices", "Contact", "Search", "Buy", "Help"])]
LOST = {"status": "TargetLost", "detail": ""}


def again(el_, now, req=None, answers=("Done",)):
    sent, left = [], list(answers)

    def act(r):
        sent.append(r)
        return {"status": left.pop(0) if left else "Done"}
    seen = {"elements": now, "revision": {"epoch": 1, "sequence": 9}}
    return act_where_it_stands(lambda: seen, act, req or {"do": "click"}, LOST, el_, PAGE)["status"], sent


def test_a_control_still_in_its_place_is_used_with_its_name():
    status, sent = again(PAGE[4], PAGE)
    assert status == "Done" and sent[0]["target"]["label"] == "Buy" and sent[0]["target"]["rev"]["sequence"] == 9


def test_a_sign_without_a_name_goes_by_its_place_on_a_page_that_stands_still():
    sign = el("Icon", None, 200, x=400)
    status, sent = again(sign, PAGE)
    assert status == "Done" and sent[0]["target"]["any_frame"]
    moved = [{**e, "bounds": {**e["bounds"], "y": e["bounds"]["y"] + 60}} for e in PAGE]
    assert again(sign, moved) == ("TargetLost", [])


def test_a_named_control_is_never_used_by_its_place_alone():
    other = [e if e["label"] != "Help" else {**e, "label": "Buy now"} for e in PAGE]
    assert again(PAGE[5], other) == ("TargetLost", [])


def test_the_page_itself_is_scrolled_without_a_place():
    body = {**el("TextBox", "(document body)", 100), "_synthetic": True}
    status, sent = again(body, [], {"do": "scroll", "scroll": -5, "target": {"bounds": body["bounds"]}})
    assert status == "Done" and "target" not in sent[0]
