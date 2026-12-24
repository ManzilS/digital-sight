"""Pure parts of the real-website runs; no browser is opened."""
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from desktop_run import field_box, start_of_line


def el(role, label, x, y, w, h):
    return {"role": role, "label": label, "bounds": {"x": x, "y": y, "width": w, "height": h}}


def test_a_word_in_a_line_leads_to_the_link_at_its_start():
    line = el("TextLabel", "json (Python module, in json", 372, 417, 210, 16)
    word, other = el("Button", "json", 548, 417, 36, 16), el("Button", "module", 460, 417, 40, 16)
    els = [line, word, other]
    assert start_of_line(word, els)["x"] == 374
    assert start_of_line(line, els)["width"] == 20
    assert start_of_line(other, els) is None  # that line starts with another word


def test_the_magnifier_is_not_the_field():
    assert field_box(el("Icon", "Search docs.", 334, 128, 36, 36))["x"] == 376
    field = el("TextBox", "Search docs", 330, 119, 482, 54)
    assert field_box(field) == field["bounds"]
