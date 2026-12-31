"""What a button that stands there several times belongs to (E115)."""
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from scene_text import box_captions, card_names, select_and_format_scene


def el(role, label, x, y, w, h):
    return {"id": f"{x}-{y}", "role": role, "label": label, "confidence": 0.9, "bounds": {"x": x, "y": y, "width": w, "height": h}}


def shelf(names, y, x0=200, step=240, price=True):
    out = []
    for n, name in enumerate(names):
        x = x0 + n * step
        out.append(el("TextLabel", name, x + 60, y, 100, 18))
        if price:
            out += [el("TextLabel", f"$ {n + 5}99.00", x + 80, y + 45, 60, 18), el("TextLabel", f"or 9 x $ {n}7.67", x + 70, y + 72, 80, 14)]
        out.append(el("Button", "Add to cart", x, y + 105, 215, 50))
    return out


def whose(els):
    return [(els[i - 1]["bounds"]["x"], name) for i, name in sorted(card_names(els).items())]


def test_the_product_is_named_and_not_the_price_between():
    els = shelf(["iPhone 12", "iPhone 12 Mini", "Pixel 4"], 300)
    assert [n for _, n in whose(els)] == ["iPhone 12", "iPhone 12 Mini", "Pixel 4"]
    assert """Button "Add to cart", for 'Pixel 4'""" in select_and_format_scene({"elements": els, "revision": {"epoch": 1, "sequence": 1}})[1]


def test_the_signs_of_an_amount_are_no_name():
    els = shelf(["Brocolli", "Cauliflower", "Carrot"], 300, price=False)
    buttons = len(els)
    els += [el("Button", "Minimize", 210 + 240 * n, 370, 24, 24) for n in range(3)] + [el("Button", "Add", 390 + 240 * n, 370, 24, 24) for n in range(3)]
    assert [n for i, n in sorted(card_names(els).items()) if i <= buttons] == ["Brocolli", "Cauliflower", "Carrot"]


def test_two_rows_do_not_borrow_from_each_other():
    els = shelf(["One phone", "Two phone"], 100) + shelf(["Three phone", "Four phone"], 420)
    assert [n for _, n in whose(els)] == ["One phone", "Two phone", "Three phone", "Four phone"]


def test_the_headline_of_the_page_is_no_product():
    cut = [el("Button", "Add to cart", 200 + 240 * n, 170, 215, 50) for n in range(4)]
    menu = [el("Button", t, x, 128, 60, 20) for t, x in (("Offers", 290), ("Orders", 420), ("Favourites", 760), ("Sign In", 1090))]
    els = menu + cut + shelf(["One phone", "Two phone", "Three phone", "Four phone"], 420)
    assert [n for _, n in whose(els)] == ["One phone", "Two phone", "Three phone", "Four phone"]


def test_names_under_their_buttons_and_links_without_an_action():
    els = []
    for n, name in enumerate(["Wool runner", "Tree dasher", "Canvas shoe"]):
        els += [el("Button", "Quick add", 100 + 290 * n, 300, 200, 20), el("TextLabel", name, 100 + 290 * n, 330, 120, 16)]
    assert [n for _, n in whose(els)] == ["Wool runner", "Tree dasher", "Canvas shoe"]
    for e in els:
        if e["label"] == "Quick add":
            e["label"] = "Jane Miller"
    assert card_names(els) == {}


def test_a_filled_box_says_its_caption():
    def at(role, label, x, y, w=100):
        return {"id": f"{x},{y}", "role": role, "label": label, "bounds": {"x": x, "y": y, "width": w, "height": 24}}
    els = [at("TextLabel", "Home Price --", 10, 100), at("Button", "$300,000", 150, 101), at("TextLabel", "Loan Term", 10, 140),
           at("Button", "30", 150, 140), at("Button", "$9.99", 600, 100), at("TextLabel", "Payment $5", 10, 180), at("Button", "$5", 150, 180)]
    assert box_captions(els) == {2: "Home Price", 4: "Loan Term"}
    text = select_and_format_scene({"elements": els, "revision": {"epoch": 1, "sequence": 1}})[1]
    assert "Button \"$300,000\", for 'Home Price'" in text
