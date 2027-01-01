import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import pointing as pt  # noqa: E402
from sight_agent import SCHEMA  # noqa: E402

OBS = {"frame_width": 1000, "frame_height": 800}


def el(label, x, y, w=100, h=30, role="Button"):
    return {"id": label or "n", "label": label, "role": role, "bounds": {"x": x, "y": y, "width": w, "height": h}}


def test_a_place_on_a_listed_thing_is_that_thing_so_its_name_is_checked():
    els = [el(None, 0, 300, 900, 400, "TextBox"), el("Buy now", 500, 400)]
    got = pt.resolve([{"action": "click", "element": None, "x": 55, "y": 52, "text": "the green button"}], els, els, OBS, "g")
    assert got[0]["element"] == 2 and len(els) == 2


def test_an_empty_place_gets_a_number_of_its_own():
    els = [el("A", 100, 200)]
    got = pt.resolve([{"action": "type", "element": None, "x": 50, "y": 50, "text": "1200"}, {"action": "key", "keys": "tab"}], els, els, OBS, "g")
    spot = els[got[0]["element"] - 1]
    assert spot["_synthetic"] and spot["bounds"] == {"x": 496, "y": 396, "width": 8, "height": 8} and spot["label"] == "" and "_refuse" not in got[0]
    assert "element" not in got[1]
    assert pt.resolve([{"action": "click", "x": 500, "y": 500, "text": "B2"}], els, els, OBS, "g")[0]["at"] == [50, 50]  # thousandths


def test_what_the_eye_missed_and_the_model_calls_buying_is_left_to_a_person():
    for what, stops in (("Buy now", True), ("Place order", True), ("Delete file", True), ("cell B2", False), ("", False)):
        got = pt.resolve([{"action": "click", "x": 90, "y": 90, "text": what}], [], [], OBS, "g")
        assert ("_refuse" in got[0]) == stops, what


def test_a_button_of_the_browser_is_not_pointed_at():
    found = [el("shop.example.org/cart", 200, 60, 300, 20, "TextLabel"), el("Ca", 950, 10, 30, 30, "Icon"), el("Pay", 500, 500)]
    got = pt.resolve([{"action": "click", "x": 96.5, "y": 3, "text": "cart"}], [found[0], found[2]], found, OBS, "put it into the cart")
    assert "browser" in got[0]["_refuse"]


def test_numbers_and_replies_without_a_place_stay_as_they_are():
    els = [el("A", 100, 200)]
    batch = [{"action": "click", "element": 1, "x": 90, "y": 90}, {"action": "done"}, {"action": "click", "element": None}]
    assert pt.resolve(batch, els, els, OBS, "g") == batch
    item = pt.with_places(SCHEMA)["properties"]["actions"]["items"]
    assert {"x", "y"} <= set(item["required"]) and "x" not in SCHEMA["properties"]["actions"]["items"]["properties"]
    assert pt.header("Context (visual): Site=a\n[1] Button") == "Context (visual): Site=a"
