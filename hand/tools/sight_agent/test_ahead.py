from ahead import Ahead, find


def el(role, label, x=0, y=0, w=80, h=20):
    return {"role": role, "label": label, "bounds": {"x": x, "y": y, "width": w, "height": h}}


def step(when, name, action="click", of=None, text=None, keys=None):
    return {"when": when, "action": action, "name": name, "of": of, "text": text, "keys": keys}


SHOP = [el("TextLabel", "Blue Top", 300, 335), el("Button", "Add to cart", 300, 370), el("TextLabel", "Winter Top", 540, 335), el("Button", "Add to cart", 540, 370)]
ADDED = [*SHOP, el("TextLabel", "Added!", 400, 100), el("Button", "View Cart", 400, 140)]


def test_a_button_is_found_by_name_and_owner_not_by_number():
    assert find(SHOP, "Add to cart", "Winter Top")[0] == 4 and find(SHOP, "Add to cart")[0] is None
    assert find([el("Icon", "Menu"), *SHOP], "Add to cart", "Winter Top")[0] == 5
    assert find(SHOP, "Add to cart", "Red Top")[0] is None


def test_the_next_step_is_done_when_its_sign_appeared():
    a = Ahead()
    a.take({"next": [step("Added!", "View Cart"), step("Shopping Cart", "Continue")]}, SHOP)
    assert a.following(ADDED, "Done: expected result seen")["actions"][0]["element"] == 6
    assert a.saved == 1 and len(a.steps) == 1
    assert a.following(ADDED, "Done: x") is None and not a.steps and "Continue" in a.stopped[-1]


def test_a_list_ends_when_something_does_not_fit():
    for els, last, s in ((ADDED, "NoEffect: nothing changed", step("Added!", "View Cart")), (SHOP, "Done: x", step("Added!", "View Cart")),
                         (SHOP, "Done: x", step("Winter Top", "Blue Top")), (ADDED, "Done: x", step("Added!", "Checkout")),
                         ([*ADDED, el("TextLabel", "Something went wrong")], "Done: x", step("Added!", "View Cart")),
                         ([*ADDED, el("Button", "Place order")], "Done: x", step("Added!", "Place order")),
                         (ADDED, "Done: scrolled (not clicked: the list goes on)", step("Added!", "View Cart"))):
        a = Ahead()
        a.take({"next": [s]}, SHOP)
        assert a.following(els, last) is None and not a.steps and a.stopped


def test_no_list_no_step():
    a = Ahead()
    a.take({"actions": []}, SHOP)
    assert a.following(ADDED, "Done: x") is None and not a.stopped


def test_a_new_button_or_a_new_page_is_proof_enough():
    a = Ahead()
    a.take({"next": [step("a window says it was added", "View Cart"), step("cart page", "Blue Top")]}, SHOP, address="shop.com/list")
    assert a.following(ADDED, "Done: x", address="shop.com/list")["actions"][0]["element"] == 6
    assert a.following(SHOP, "Done: x", address="shop.com/cart")["actions"][0]["element"] == 1


def test_what_is_left_of_the_actions_goes_on_by_name():
    a = Ahead()
    a.take({"actions": [{"action": "click", "element": 2}, {"action": "click", "element": 4}]}, SHOP)
    a.rest([{"action": "click", "element": 4}])
    moved = [el("Icon", "Menu"), *SHOP]
    assert a.following(moved, "Done: x")["actions"][0]["element"] == 5


def test_words_that_were_sent_are_not_sent_again():
    a = Ahead()
    a.take({"actions": []}, SHOP)
    a.rest([{"action": "key", "keys": "enter"}, {"action": "click", "element": 2}], "Done: 'Flask' was typed into the search field and sent with enter")
    assert [x["name"] for x in a.steps] == ["Add to cart"]
