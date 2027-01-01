"""Moves the program finishes by itself (E119)."""
import pathlib
import re
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import shortcuts as sc
from sight_agent import SCHEMA, batch_signature, own_window_x, page_buttons_only


def el(role, label, y, x=100):
    return {"id": f"{label}{y}", "role": role, "label": label, "confidence": 0.9, "bounds": {"x": x, "y": y, "width": 120, "height": 30}}


class Screen:
    """Shows the next page after every input."""

    def __init__(self, *pages, answers=()):
        self.pages, self.sent, self.answers = list(pages), [], list(answers)

    def look(self):
        return {"revision": {"epoch": 1, "sequence": len(self.sent)}}, self.pages[min(len(self.sent), len(self.pages)) - 1]

    def act(self, req):
        self.sent.append(req)
        return {"status": self.answers.pop(0) if self.answers else "Done"}


CITY = el("Dropdown", "Paris", 100)
PAGE = [CITY, el("TextLabel", "Boston", 400), el("Button", "Find Flights", 500)]


def choose(option, *pages, refuse=None, answers=()):
    s = Screen(*pages, answers=answers)
    return sc.select(s.look, s.act, CITY, {"do": "click", "target": {"id": "Paris100"}}, option, PAGE, refuse), s.sent


def test_an_option_is_chosen_from_the_list_that_opened_and_not_from_the_page_behind_it():
    res, sent = choose("boston", PAGE + [el("ListItem", "Boston", 160)])
    assert res["status"] == "Done" and [r["do"] for r in sent] == ["click", "click"] and sent[1]["target"]["bounds"]["y"] == 160


def test_an_option_that_does_not_show_or_shows_twice_goes_back_to_the_model():
    assert choose("Boston", PAGE)[0]["status"] == "NotSeen"
    res, sent = choose("Boston", PAGE + [el("ListItem", "Boston", 160), el("ListItem", "Boston", 200)])
    assert res["status"] == "NotSeen" and len(sent) == 1


def test_nothing_is_pressed_when_it_is_chosen_already_or_the_list_did_not_open_or_is_refused():
    assert choose("Paris", PAGE)[1] == []
    res, sent = choose("Boston", PAGE, answers=["NeedsUser"])
    assert res["status"] == "NeedsUser" and len(sent) == 1
    res, sent = choose("Boston", PAGE + [el("ListItem", "Boston", 160)], refuse=lambda _o, _e: "no")
    assert res == {"status": "Rejected", "detail": "no"} and len(sent) == 1


def scroll(text, *pages, start=PAGE, answers=()):
    s = Screen(*pages, answers=answers)
    return sc.scroll_to(s.look, s.act, {"do": "scroll", "scroll": -5, "target": {"id": "x"}}, text, start), s.sent


def test_scrolls_until_the_text_shows():
    res, sent = scroll("submit", [el("Button", "A", 10)], [el("Button", "B", 10)], [el("Button", "Submit form", 10)])
    assert "is on the screen now" in res["detail"] and len(sent) == 3


def test_does_not_scroll_for_what_is_there_and_stops_at_the_end_of_the_page():
    assert scroll("Find Flights", PAGE)[1] == []
    res, sent = scroll("Submit", PAGE)
    assert "page ended" in res["detail"] and len(sent) == 2


def test_part_of_a_word_is_not_the_text():
    res, _ = scroll("add", [el("Button", "Address", 10)])
    assert "did not show" in res["detail"]


def test_scrolls_the_page_when_the_thing_under_the_pointer_is_gone():
    res, sent = scroll("Submit", PAGE, [el("Button", "Submit", 10)], answers=["TargetLost"])
    assert res["status"] == "Done" and "target" not in sent[1]


def test_a_control_that_moved_is_found_only_when_its_name_is_unique():
    send = el("Button", "Send", 100)
    assert sc.same_by_name(send, [send], [el("Button", "Send", 300)])["bounds"]["y"] == 300
    assert sc.same_by_name(send, [send], [send, el("Button", "Send", 300)]) is None
    assert sc.same_by_name(send, [send, el("Button", "Send", 300)], [send]) is None
    assert sc.same_by_name(send, [send], [el("TextLabel", "Send", 300)]) is None


def test_select_is_offered_only_with_the_switch_and_remembered_by_its_option():
    names = sc.with_select(SCHEMA)["properties"]["actions"]["items"]["properties"]["action"]["enum"]
    assert "select" in names and "select" not in SCHEMA["properties"]["actions"]["items"]["properties"]["action"]["enum"]
    one, two = ([{"action": "select", "element": 1, "text": t}] for t in ("Boston", "Rome"))
    assert batch_signature(one, PAGE) != batch_signature(two, PAGE)


def test_the_caption_of_a_dropdown_stands_for_the_dropdown():
    caption, far = el("TextLabel", "From", 65), el("TextLabel", "Welcome", 900)
    assert sc.dropdown_for(caption, [caption, CITY, el("Dropdown", "Rome", 160)]) is CITY
    assert sc.dropdown_for(far, [far, CITY]) is far
    beside = el("TextLabel", "From", 100, x=-60)
    assert sc.dropdown_for(beside, [beside, CITY]) is CITY


def test_a_dash_the_eye_adds_to_an_option_counts_only_without_an_exact_match():
    res, sent = choose("Yes", PAGE + [el("Button", "Yes-", 160), el("Button", "No-", 200)])
    assert res["status"] == "Done" and sent[1]["target"]["bounds"]["y"] == 160
    res, sent = choose("A", PAGE + [el("ListItem", "A-", 160), el("ListItem", "A", 200)])
    assert res["status"] == "Done" and sent[1]["target"]["bounds"]["y"] == 200
    assert choose("A-", PAGE + [el("ListItem", "A", 200)])[0]["status"] == "NotSeen"


def test_the_x_of_the_window_worked_in_is_not_clicked_unless_the_goal_says_so():
    obs = {"frame_width": 1180}
    x = {"label": "", "bounds": {"x": 1128, "y": 0, "width": 43, "height": 44}}
    assert own_window_x(x, obs, "Put two cucumbers in the cart")
    assert own_window_x(x, obs, "Close the window") is None
    tab = {"x": 247, "y": 12, "width": 20, "height": 20}
    assert own_window_x({"label": "X", "bounds": tab}, obs, "Put two cucumbers in the cart")
    assert own_window_x({"label": "Add", "bounds": tab}, obs, "Put two cucumbers in the cart") is None
    assert own_window_x({"label": "Minus", "bounds": {"x": 1038, "y": 2, "width": 39, "height": 38}}, obs, "Put two cucumbers in the cart")
    for other in ({"x": 1134, "y": 42, "width": 37, "height": 41}, {"x": 1100, "y": 90, "width": 40, "height": 40}):
        assert own_window_x({"label": "X", "bounds": other}, obs, "Put two cucumbers in the cart") is None
    assert own_window_x(None, obs, "x") is None


def test_waits_while_the_page_slides_and_not_for_an_advert():
    def frame(n, area):
        return 200, {"revision": {"epoch": 1, "sequence": n}, "frame_width": 1000, "frame_height": 800,
                     "dirty_regions": [{"x": 0, "y": 0, "width": area, "height": 100}] if area else []}

    def looks(*frames, limit=1.0):
        left = list(frames)
        return sc.wait_until_still(lambda _rev: left.pop(0) if len(left) > 1 else left[0], limit=limit, pause=0.001)
    assert looks(frame(1, 900), frame(2, 900), frame(3, 900), frame(4, 200)) == 4  # what still moves is as small as an advert
    assert looks(frame(1, 900), (304, "")) == 2
    assert looks((500, "no")) == 1
    assert looks(frame(1, 900), limit=0.05) > 2  # a page that never stands still ends it
    assert sc.still_path("s", {"epoch": 2, "sequence": 7}) == "/sessions/s/observe?tier=0&if_sequence=7&if_epoch=2"


def test_only_a_step_that_can_move_the_page_is_waited_for():
    assert sc.may_slide(["click 'Find Flights' -> Done"]) and sc.may_slide(["type 'Name' -> Done", "scroll '' -> Done"])
    assert not sc.may_slide([]) and not sc.may_slide(["type 'Name' -> Done"]) and not sc.may_slide(["click 'Buy' -> NoEffect"])


def test_advice_after_a_refusal_and_after_a_submit_that_shows_nothing():
    submit = {"label": "Submit"}
    assert "another way" in sc.advice("click", {"label": "Checkout"}, {"status": "NeedsUser"}, short=False)
    assert "ctrl+home" in sc.advice("click", submit, {"status": "NoEffect"})
    assert "ctrl+home" in sc.advice("click", submit, {"status": "Done", "target_only": True})
    assert sc.advice("click", submit, {"status": "Done"}) == "" == sc.advice("click", {"label": "Add"}, {"status": "NoEffect"})


ADDRESS = el("TextLabel", "shop.example.com/products?search=Men Tshirt", 48, x=260)


def test_words_in_the_address_or_the_tab_are_not_on_the_page():
    top = [ADDRESS, el("Button", "Men Tshirt - Shop", 12)]
    res, sent = scroll("Men Tshirt", top + [el("TextLabel", "Men Tshirt", 400)], start=top)
    assert "scrolled 1 times" in res["detail"] and len(sent) == 1
    assert "already" in scroll("Men Tshirt", top, start=top + [el("TextLabel", "Men Tshirt", 400)])[0]["detail"]


def test_the_same_button_of_another_product_or_page_is_another_step():
    click = [{"action": "click", "element": 1}]
    add = el("Button", "Add to cart", 500)
    other = el("TextLabel", "shop.example.com/products?search=Winter Top", 48, x=260)
    assert batch_signature(click, [add, ADDRESS]) == batch_signature(click, [add, ADDRESS])
    assert batch_signature(click, [add, ADDRESS]) != batch_signature(click, [add, other])
    cards = [el("TextLabel", "Blue Top", 300, x=0), el("TextLabel", "Red Dress", 300, x=300),
             el("Button", "Add to cart", 340, x=0), el("Button", "Add to cart", 340, x=300)]
    one, two = (batch_signature([{"action": "click", "element": n}], cards) for n in (3, 4))
    assert "Blue Top" in one and "Red Dress" in two


def test_buttons_of_the_window_and_nameless_browser_signs_are_not_listed():
    def at(label, x, y):
        return {"role": "Icon", "label": label, "bounds": {"x": x, "y": y, "width": 30, "height": 30}}
    obs = {"frame_width": 1180, "elements": [ADDRESS, at("Close", 1130, 5), at("Minus", 1040, 5), at("", 860, 49), at("Refresh", 120, 49), at("", 950, 200)]}
    left = page_buttons_only(obs, "Put two pliers in the cart")["elements"]
    assert [e["label"] for e in left] == [ADDRESS["label"], "Refresh", ""]
    assert len(page_buttons_only(obs, "Close the window")["elements"]) == 5


def test_the_browsers_own_named_signs_are_not_listed_but_those_of_the_page_are():
    def at(label, y, role="Icon"):
        return {"role": role, "label": label, "bounds": {"x": 900, "y": y, "width": 30, "height": 30}}
    title = at("Half-Size Breadboard", 8, "Button")
    page = [at("Menu", 160), at("Cart", 160), at("Close", 200)]
    strip = [at("Ca", 8), at("Menu", 49), at("Close", 8), at("VPN", 49, "Radio"), at("Account", 49)]
    used = [title, at("Back", 49), at("Refresh", 49)]
    assert sc.without_browser_signs([ADDRESS, *used, *strip, *page], "Put two pliers in the cart") == [ADDRESS, *used, *page]
    assert sc.without_browser_signs([ADDRESS, *strip], "Open the menu of the browser") == [ADDRESS, *strip]
    bare = {**ADDRESS, "label": "bstackdemo.com"}
    assert sc.without_browser_signs([bare, *used, *strip, *page], "Put two pliers in the cart") == [bare, *used, *page]
    assert sc.without_browser_signs([*strip, *page], "Put two pliers in the cart") == [*strip, *page]  # no address: not known to be a browser


def test_what_may_be_in_the_cart_already_is_not_added_again_unseen():
    for res in ({"status": "NoEffect"}, {"status": "Done", "target_only": True}):
        assert "cart" in sc.advice("click", {"label": "ADD TO CART"}, res)
    assert sc.advice("click", {"label": "Add to cart"}, {"status": "Done"}) == ""


def test_an_option_the_eye_cannot_tell_apart_is_typed_and_the_box_is_read():
    years, joined = el("Dropdown", "Select an option", 100), el("TextLabel", "0-1 2-4 5-9 10+", 160)

    def pick(option, shown, first=joined):
        s = Screen([years, first], [years, first], [el("Dropdown", shown, 100)])
        return sc.select(s.look, s.act, years, {"do": "click", "target": {"id": "y"}, "timeout_ms": 5}, option, [years]), s.sent
    res, sent = pick("2-4", "2-4")
    assert res["status"] == "Done" and [r["do"] for r in sent] == ["click", "type", "key"]
    assert sent[1] == {"do": "type", "text": "2-4", "timeout_ms": 5} and "target" not in sent[2]
    assert pick("2-4", "0-1")[0]["status"] == "NotSeen"
    assert len(pick("Delete account", "x")[1]) == 1  # the hand has to ask for such a word


def test_no_gated_word_of_the_hand_is_chosen_by_typing():
    src = (pathlib.Path(__file__).resolve().parents[2] / "crates/sight-hand/src/gates.rs").read_text(encoding="utf-8")
    words = [w for name in ("GATED_WORDS", "GATED_PHRASES") for w in re.findall(r'"([^"]+)"', src.split(f"const {name}", 1)[1].split("];", 1)[0])]
    assert len(words) > 20 and [w for w in words if not sc._PRESSES.search(w)] == []


def test_done_so_far_says_what_was_typed_and_looked_for():
    assert sc.told("type", "Name", {"element": 3, "text": "Ann"}, "Done") == "type 'Ann' into 'Name' -> Done"
    assert sc.told("select", "Years", {"element": 3, "text": "2-4"}, "NotSeen") == "select '2-4' in 'Years' -> NotSeen"
    gone = sc.told("scroll", "", {"text": "3-5"}, "Done", "the page ended and '3-5' did not show")
    assert gone == "scroll to '3-5' -> Done (it is not further down)" and sc.may_slide([gone])
    assert sc.told("scroll", "(document body)", {"amount": 5}, "Done") == "scroll up -> Done"
    assert not sc.may_slide([sc.told("type", "Name", {"element": 3, "text": "Ann"}, "Done")])


def test_what_a_slow_page_says_later_is_named():
    before = [el("Button", "Add to cart", 600)]
    assert "'Product added to shopping cart.'" in sc.came_later(before, before + [el("TextLabel", "Product added to shopping cart.", 90)])
    assert sc.came_later(before, before + [el("Icon", "2", 160)]) == ""


def test_a_search_passes_nothing_unseen_and_comes_back_when_it_finds_nothing():
    a, b = [el("Button", "A", 10)], [el("Button", "B", 10)]
    s = Screen(a, b)
    res = sc.scroll_to(s.look, s.act, {"do": "scroll", "scroll": -20}, "Name", PAGE)
    assert [r["scroll"] for r in s.sent] == [-4, -4, -4, -4, 8]  # two that moved the page, two at its end, and back
    assert "back where it was" in res["detail"] and "further up" in res["detail"]


def test_a_scroll_of_more_than_a_screen_says_so():
    def scrolled(n):
        return sc.perform("scroll", {}, None, {"do": "scroll", "scroll": n}, None, lambda _r: {"status": "Done", "detail": "input sent"}, [], [])
    assert "not seen" in scrolled(-10)["detail"] and scrolled(-5)["detail"] == "input sent"


def test_the_checkout_page_is_asked_for_in_so_many_words_or_not_at_all():
    for goal in ("Put 2 Carrot into the cart, open the cart and proceed to the page that lists the order. Do not place the order. Report the total.",
                 "Add the mug and proceed to checkout", "Go to the checkout, but do not pay"):
        assert sc.asks_for_checkout(goal), goal
    for goal in ("Put one phone into the cart. Do not check out. Report the subtotal.", "Open the cart. Don't proceed to checkout.",
                 "Put 2 into the cart and open the cart. Report the total.", "Stop before you go to the checkout", "Go to the site and check out the prices",
                 "Open the cart and proceed to checkout. Actually, do not go to the checkout.", "Buy the mug"):
        assert not sc.asks_for_checkout(goal), goal


def test_a_close_counts_only_where_it_was_seen():
    place = {"x": 1120, "y": 110, "width": 20, "height": 20}
    for label in ("Close", "x", "X", "\u00d7", "Menu", "[Close]"):
        assert sc.only_in_its_place({"do": "click", "target": {"id": "e9", "label": label, "bounds": place}})["target"]["in_place"], label
    for target in ({"id": "e9", "label": "Close account", "bounds": place}, {"id": "e9", "label": "Add to cart", "bounds": place},
                   {"id": "e9", "label": None, "bounds": place}, {"bounds": place, "rev": {}}):
        assert "in_place" not in sc.only_in_its_place({"do": "click", "target": target})["target"]
    assert sc.only_in_its_place({"do": "key", "keys": "esc"}) == {"do": "key", "keys": "esc"}


def test_the_enter_after_a_text_is_pressed():
    typed = {"action": "type", "element": 3, "text": "Buy milk", "keys": "Enter", "amount": None}
    got = sc.as_meant([typed, {**typed, "text": "Call"}])
    assert [(a["action"], a.get("text"), a.get("keys")) for a in got] == [
        ("type", "Buy milk", None), ("key", None, "enter"), ("type", "Call", None), ("key", None, "enter")]
    assert [a["action"] for a in sc.as_meant([{**typed, "text": None}])] == ["key"]  # the field is not emptied
    for other in ("ctrl+a", "48", "none", None):
        assert sc.as_meant([{**typed, "keys": other}]) == [{**typed, "keys": other}]


def test_a_key_named_in_the_wrong_field_is_pressed():
    assert sc.as_meant([{"action": "key", "text": "enter", "keys": None}]) == [{"action": "key", "text": None, "keys": "enter"}]


def test_a_runaway_scroll_amount_is_held():
    got = sc.as_meant([{"action": "scroll", "amount": n} for n in (-5000000000000000, 1000, -5, None)])
    assert [a["amount"] for a in got] == [-30, 30, -5, None]


def test_a_reply_that_is_the_last_one_over_again():
    click, far = {"action": "click", "element": 3}, {"action": "scroll", "text": "Oxford", "amount": -5}
    assert sc.says_the_same([click], [click]) and sc.says_the_same([far], [far])
    assert not sc.says_the_same([click], [{**click, "element": 4}]) and not sc.says_the_same([click], [])
    for fine in ({"action": "done"}, {"action": "scroll", "amount": -5}):
        assert not sc.says_the_same([fine], [fine])


def test_a_reply_that_led_back_to_the_same_screen_is_noticed():
    sent, down = [{"action": "click", "element": 9}], [{"action": "scroll", "amount": -5}]
    seen = {}
    sc.remember(seen, "form", sent, 3)
    sc.remember(seen, "form", down, 4)
    assert sc.been_here(seen, "form", list(sent)) == 3
    assert not sc.been_here(seen, "another page", sent)
    assert not sc.been_here(seen, "form", down)  # scrolling on is no circle


def test_two_pages_of_one_site_are_two_steps_and_the_address_is_told_whole():
    camp, duck = ("https://www.nps.gov/acad/planyourvisit/" + x for x in ("camping.htm", "duck-harbor-campground.htm"))
    one, two = ([{"action": "type", "element": None, "text": t}] for t in (camp, duck))
    assert batch_signature(one, []) != batch_signature(two, [])
    assert duck in sc.told("type", "", two[0], "Done")
    assert "shortened here" in sc.told("type", "", {"text": "x" * 300}, "Done")


def test_a_text_that_one_page_does_not_have_may_be_looked_for_on_the_next():
    look = [{"action": "scroll", "text": "Fees", "amount": -5}]
    other = {**ADDRESS, "label": "www.example.org/another-page"}
    assert batch_signature(look, [ADDRESS]) != batch_signature(look, [other])


def test_a_refused_step_is_named_at_the_end_of_the_request():
    page = 'Screen:\n  [3] Button "180"\n  [31] Button "Calculate"'
    click = [{"action": "click", "element": 3}]
    assert sc.something_else(page, click).startswith(page) and '"type" with element 3' in sc.something_else(page, click)
    without = sc.something_else(page, click, leave_out=True)
    assert '"180"' not in without and '[31] Button "Calculate"' in without
    assert '"Fees" was looked for' in sc.something_else(page, [{"action": "scroll", "text": "Fees"}])
    assert sc.something_else(page, click * 2).endswith("Do something else.")


def test_a_click_on_a_box_and_text_after_it_are_one_step():
    page = [el("Button", "Search for Vegetables", 100), el("Button", "Submit", 200), el("Dropdown", "Width", 300), el("Icon", "Search", 400)]
    click, text = {"action": "click", "element": 1}, {"action": "type", "element": None, "text": "Carrot"}
    assert sc.into_the_box([click, text, {"action": "key", "keys": "enter"}], page) == [{**text, "element": 1}, {"action": "key", "keys": "enter"}]
    assert sc.into_the_box([click, {**text, "element": 1}], page) == [{**text, "element": 1}]
    for same in ([click, {**text, "element": 2}], [{**click, "element": 2}, text], [{**click, "element": 3}, text], [{**click, "element": 4}, text]):
        assert sc.into_the_box(same, page) == same


def test_what_is_looked_for_is_named_with_its_box_when_it_is_on_the_screen():
    def at(role, label, x, y, w, h=24):
        return {"role": role, "label": label, "bounds": {"x": x, "y": y, "width": w, "height": h}}
    page = [ADDRESS, at("TextLabel", "Width", 60, 300, 50), at("TextBox", "", 130, 298, 120, 30), at("Button", "Calculate", 130, 360, 120), at("TextLabel", "Length", 60, 420, 60),
            at("Button", "0", 58, 448, 150, 30)]
    look = [{"action": "scroll", "text": "width", "amount": -5}]
    assert sc.in_sight(look, page) == 2 and sc.box_of(2, page) == 3 and sc.box_of(5, page) == 6
    assert '"type" with element 3' in sc.already_there("Screen:", "width", 2, page)
    assert not sc.in_sight([{"action": "scroll", "text": "Men Tshirt"}], page) and not sc.in_sight([{"action": "scroll", "amount": -5}], page)


def test_the_words_of_a_box_in_front_are_kept():
    obs = {"regions": [{"id": "dialog@1", "dims_page": True}, {"id": "dialog@2"}]}
    page = [{**el("TextLabel", "Message received!", 400), "region": "dialog@1"}, {**el("Button", "OK", 440), "region": "dialog@1"},
            {**el("TextLabel", "Dresden", 600), "region": "dialog@2"}, el("TextLabel", "Name", 100)]
    assert sc.box_in_front(obs, page) == "Message received!"
