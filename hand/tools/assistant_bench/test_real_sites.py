"""Pure parts of the real-website runs; no browser is opened."""
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from desktop_run import address_of, field_box, pick_page, start_of_line, went_back_last


def el(role, label, x, y, w, h):
    return {"role": role, "label": label, "bounds": {"x": x, "y": y, "width": w, "height": h}}


def test_a_word_in_a_line_leads_to_the_link_at_its_start():
    line = el("TextLabel", "json (Python module, in json", 372, 417, 210, 16)
    word, other = el("Button", "json", 548, 417, 36, 16), el("Button", "module", 460, 417, 40, 16)
    els = [line, word, other]
    assert start_of_line(word, els)["x"] == 374
    assert start_of_line(line, els)["width"] == 20
    assert start_of_line(other, els) is None  # that line starts with another word


def test_after_going_back_the_page_on_screen_counts():
    back = [{"action": "click"}, {"action": "done", "held": True}, {"action": "key", "keys": "alt+left"}, {"action": "done"}]
    assert went_back_last(back) and not went_back_last(back[:2])
    assert not went_back_last([*back, {"action": "click"}, {"action": "done"}])
    seen = [("https://simple.wikipedia.org/wiki/Ulaanbaatar", "Ulaanbaatar - Wikipedia"),
            ("https://simple.wikipedia.org/wiki/Mongolia", "Mongolia - Wikipedia")]
    title = "Mongolia - Wikipedia \u2014 Mozilla Firefox"
    assert pick_page(seen, "simple.wikipedia.org/wiki/Mongolia", title) == seen[1][0]
    assert pick_page(seen, "simple.wikipedia.org/wiki/Mongolia", "Ulaanbaatar - Wikipedia") == seen[0][0]  # not back yet
    assert pick_page(seen, "", title) == seen[0][0] and pick_page([], "", "") == ""


def test_the_magnifier_is_not_the_field():
    assert field_box(el("Icon", "Search docs.", 334, 128, 36, 36))["x"] == 376
    field = el("TextBox", "Search docs", 330, 119, 482, 54)
    assert field_box(field) == field["bounds"]


def test_the_address_is_read_also_from_the_sign_before_it():
    bar = [el("Icon", "Home", 889, 52, 23, 23), el("Icon", "www.fsf.org/about/", 233, 48, 28, 33)]
    assert address_of({"elements": bar}) == "www.fsf.org/about"
    assert address_of({"elements": [el("Icon", "Shield", 233, 48, 28, 33)]}) == ""


def test_firefox_says_that_it_waits_for_a_site():
    from desktop_run import still_loading
    assert still_loading([{"label": "Waiting for arxiv.org.."}])
    assert not still_loading([{"label": "Waiting for the bus"}, {"label": None}, {"label": "Looking up words"}])
