import json

from plan import Plan, _holds


def el(label, role="TextLabel"):
    return {"role": role, "label": label, "bounds": {"x": 0, "y": 0, "width": 80, "height": 20}}


def plan(*steps):
    p = Plan("Put 3 iPod Nano into the cart and report the total.")
    assert p.take(json.dumps({"steps": [{"goal": g, "change": "", "check": c, "value": v} for g, c, v in steps]}))
    return p


CART = (("The page of the iPod Nano is open", "title", "iPod Nano"), ("The quantity is 3", "text", "3"),
        ("The cart is open", "address", "checkout/cart"), ("Report the total", "look", "total"))


def test_whole_words_only():
    assert _holds("Qty 3", "3") and not _holds("13", "3") and not _holds("$3.50", "3") and not _holds("x", "")


def test_a_goal_is_ticked_off_by_its_check():
    p = plan(*CART)
    p.look([el("Shop")], "Home", "shop.example.org")
    assert "[NOW] The page of the iPod Nano" in p.lines()
    p.spent()
    p.look([el("1")], "iPod Nano", "shop.example.org/p")
    assert p.now == 1 and "[reached] The page of the iPod Nano" in p.lines()
    p.spent()
    p.look([el("3")], "iPod Nano", "shop.example.org/p")
    p.spent()
    p.look([el("$366.00")], "Shopping Cart", "shop.example.org/?route=checkout/cart")
    assert p.now == 3 and not p.check_done()


def test_a_check_that_passed_from_the_start_proves_nothing():
    p = plan(("The quantity is 3", "text", "3"), ("Report the total", "look", ""))
    p.look([el("3")], "Shop", "shop.example.org")
    p.spent()
    p.look([el("3")], "Shop", "shop.example.org")
    assert p.now == 0
    assert not p.claimed() and p.now == 1  # the model has to say it


def test_a_claim_against_the_check_is_refused_once():
    p = plan(*CART)
    p.look([el("Shop")], "Home", "shop.example.org")
    assert "its check fails" in p.claimed() and p.now == 0
    assert not p.claimed() and p.now == 1


def test_the_model_says_at_which_step_it_is():
    p = plan(("a", "look", ""), ("b", "look", ""), ("The quantity is 3", "text", "3"), ("c", "look", ""), ("Report the total", "look", ""))
    p.look([el("Shop")], "Home", "shop.example.org")
    assert not p.at(None) and not p.at(1) and p.now == 0
    assert "its check fails" in p.at(4) and p.now == 2  # two at once, then the check says no
    assert not p.at(9) and p.now == 4  # said again; the report itself is never skipped


def test_done_is_held_while_goals_are_open():
    p = plan(*CART)
    p.look([], "Home", "shop.example.org")
    assert "'The quantity is 3'" in p.check_done() and p.check_done() and not p.check_done()


def test_a_goal_that_takes_too_long_asks_for_a_new_plan():
    p = plan(*CART)
    p.look([], "Home", "shop.example.org")
    for _ in range(p.REPLAN_AFTER):
        p.spent()
    assert p.needs_new() and "did not work: 'The page of the iPod Nano is open'" in p.ask_text("...")
    p.replans = p.MAX_REPLANS
    assert not p.needs_new()


def test_what_the_model_made_up_is_no_check():
    p = plan(("a", "text", "Total: $20.00"), ("b", "text", "look"), ("c", "text", "Thank you!"), ("d", "text", "iPod Nano"), ("e", "address", "cart"),
             ("f", "look", "born 1846"))
    assert [(s["check"], s["value"]) for s in p.steps] == [("look", ""), ("look", ""), ("look", "Thank you!"), ("text", "iPod Nano"),
                                                           ("address", "cart"), ("look", "")]
    assert "20.00" not in p.lines()


def test_a_reply_without_a_plan_changes_nothing():
    p = Plan("x")
    assert not p.take("no") and not p.take('{"steps": 3}') and not p.take('{"steps": []}') and p.lines() == "" and not p.check_done()
    assert p.take('{"steps": [{"goal": "a", "check": "magic", "value": "b"}]}') and p.steps[0]["check"] == "look"
