"""Pure parts of the real-website runs; no browser is opened."""
import pathlib
import sys

import pytest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import real_sites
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


def test_a_moving_page_is_scrolled_without_a_place(monkeypatch):
    import desktop_run

    class Moved:  # everything is somewhere else at the next look
        select_and_format_scene = staticmethod(lambda obs, prev_obs: ([], ""))
        same_place_share = staticmethod(lambda a, b: 0.0)

    class Rig:
        def __init__(self):
            self.sent = []

        def act(self, req):
            self.sent.append(req)
            return {"status": "Stale" if "target" in req else "Done"}

    monkeypatch.setattr(desktop_run, "look_at", lambda rig: {})
    body, link = el("TextBox", "(document body)", 20, 47, 1138, 136), el("Button", "About", 20, 47, 90, 20)
    rig = Rig()
    res, _ = desktop_run.act_again_when_stale(Moved, rig, {"do": "scroll", "scroll": -5, "target": {}}, {"status": "Stale"}, body, [body])
    assert res["status"] == "Done" and rig.sent == [{"do": "scroll", "scroll": -5}]
    # a click or a scroll in a list keeps its place and is not sent blindly
    for do, e in (("click", body), ("scroll", link)):
        rig = Rig()
        res, _ = desktop_run.act_again_when_stale(Moved, rig, {"do": do, "target": {}}, {"status": "Stale"}, e, [e])
        assert res["status"] == "Stale" and not rig.sent


def test_the_address_is_read_wherever_the_eye_puts_it():
    def bar(*els):
        return address_of({"elements": list(els)})

    assert bar(el("TextLabel", "O llvm.org", 239, 58, 90, 16)) == "llvm.org"
    assert bar(el("Dropdown", "kotlinlang.org/docs/home.html#", 242, 47, 600, 38)) == "kotlinlang.org/docs/home.html"
    assert bar(el("Toggle", "en.wikisource.org/w/index.php?search=Raven", 865, 48, 54, 32)) == "en.wikisource.org/w/index.php?search=Raven"
    assert bar(el("Button", "scikit-learn.org/stable/a.html", 7, 47, 832, 38)) == "scikit-learn.org/stable/a.html"
    assert bar(el("Button", "mail.example.org", 300, 120, 90, 20)) == ""  # on the page, not in the bar
    assert bar(el("Radio", "VPN", 1002, 55, 18, 18), el("Button", "2 trackers blocked-", 237, 50, 90, 30)) == ""


def test_a_full_disk_stops_the_run(monkeypatch, tmp_path):
    usage = real_sites.shutil._ntuple_diskusage
    monkeypatch.setattr(real_sites.shutil, "disk_usage", lambda p: usage(10 ** 12, 10 ** 12 - 10 ** 7, 10 ** 7))
    with pytest.raises(SystemExit, match="stopped: only"):
        real_sites.check_space(tmp_path)
    monkeypatch.setattr(real_sites.shutil, "disk_usage", lambda p: usage(10 ** 12, 0, 10 ** 12))
    real_sites.check_space(tmp_path)


def test_what_counts_visitors_is_no_part_of_the_address():
    assert real_sites.plain_url("https://a.org/about?_gl=1*nt*_up*MQ..&utm_source=x") == "https://a.org/about"
    assert real_sites.plain_url("https://a.org/s?q=1&_gl=2#top") == "https://a.org/s?q=1#top"
    assert real_sites.plain_url("https://a.org/about/#us") == "https://a.org/about/#us"
    assert real_sites.plain_url("https://a.org/docs/home.html#") == "https://a.org/docs/home.html"


def test_an_unnamed_button_in_the_corner_is_the_menu():
    import desktop_run

    def el(role, label, x, y, w=60, h=30):
        return {"role": role, "label": label, "bounds": {"x": x, "y": y, "width": w, "height": h}}

    bare = el("Button", None, 10, 95, 99, 60)
    named = desktop_run.name_corner_menu({"elements": [bare, el("Icon", "Crossref", 1091, 86, 77, 81)]})["elements"]
    assert named[0]["label"] == "Menu" and named[0]["_synthetic"] and named[1]["label"] == "Crossref"
    for other in (el("Button", "Menu", 1000, 110), el("TextLabel", "Logo", 30, 110)):
        assert desktop_run.name_corner_menu({"elements": [bare, other]})["elements"][0]["label"] is None


def test_the_link_of_exactly_that_name():
    import desktop_run

    assert desktop_run.link_is("ggplot2", "cran.r-project.org/web/packages/ggplot2/index.html")
    assert not desktop_run.link_is("ggplot2", "cran.r-project.org/web/packages/ggplot2movies/index.html")
    assert not desktop_run.link_is("json", "json.org/about")


def test_a_name_the_browser_has_too_is_clicked_by_its_place():
    import desktop_run

    def el(label, y=300):
        return {"id": "e1", "role": "Button", "label": label, "bounds": {"x": 5, "y": y, "width": 40, "height": 20}}

    menu = desktop_run.target_of(el("Menu"), {"epoch": 1})
    assert menu["in_place"] and menu["label"] == "Menu" and menu["id"] == "e1"
    assert desktop_run.target_of(el("Menu of the day"), {"epoch": 1})["label"] == "Menu of the day"
    assert desktop_run.browser_menu_open([el("New Private Window"), el("Passwords")])
    assert not desktop_run.browser_menu_open([el("Passwords"), el("Menu")])
    assert desktop_run.search_bar_open([el("ggplot2|", 835)], "ggplot2")
    assert not desktop_run.search_bar_open([el("ggplot2"), el("Extensions", 835)], "ggplot2")


def test_a_sign_is_named_by_what_comes_up_under_the_mouse():
    from desktop_run import is_nameless, name_under_mouse, same_name_near
    def el(role, label, x, y, w=30, h=20):
        return {"role": role, "label": label, "id": "e", "bounds": {"x": x, "y": y, "width": w, "height": h}}
    sign, page = el("Icon", "", 320, 208), [el("Button", "Search", 200, 208), el("TextLabel", "Cambridge", 300, 600)]
    tip = el("TextLabel", "Find directions between two points", 230, 240, 200)
    assert is_nameless(sign) and not is_nameless(page[0])
    assert name_under_mouse(page, [*page, sign, tip], sign) == "Find directions between two points"
    assert name_under_mouse(page, [*page, sign, el("TextLabel", "Elsewhere on it", 900, 700)], sign) == ""
    add = [el("Button", "Add to cart", 424, 428), el("Button", "Add to cart", 661, 408)]
    assert same_name_near([el("Button", "Add to cart", 424, 400), add[1]], add[0])["bounds"]["y"] == 400
    assert same_name_near([add[1]], add[0]) is None


def test_a_word_of_the_address_that_was_read_twice():
    bar = [el("TextLabel", "automationexercise.com/products?search=Winter Top", 262, 52, 330, 20), el("TextLabel", "Top", 566, 52, 26, 20)]
    assert address_of({"elements": bar}) == "automationexercise.com/products?search=Winter+Top"
    two = [el("TextLabel", "example.org/", 262, 52, 80, 20), el("TextLabel", "a/org", 344, 52, 40, 20)]
    assert address_of({"elements": two}) == "example.org/a/org"


@pytest.mark.parametrize(("works", "how", "keys"), [
    ("alt+left", "back", ["alt+left"]), ("ctrl+pageup", "tab", ["alt+left", "ctrl+pageup"]),
    ("enter", "address", ["alt+left", "ctrl+pageup", "ctrl+l", "delete", "enter"]), ("", "", ["alt+left", "ctrl+pageup", "ctrl+l", "delete", "enter"])])
def test_an_advert_in_its_own_tab_is_left(monkeypatch, works, how, keys):
    import desktop_run
    title, sent = ["Shift"], []

    class Rig:
        def act(self, req):
            if req["do"] == "key":
                sent.append(req["keys"])
                title[0] = "Calculator" if req["keys"] == works else title[0]
            return {"status": "Done"}

    monkeypatch.setattr(desktop_run, "window_title", lambda hwnd: title[0])
    assert desktop_run.leave_strange_page(Rig(), 1, "Firefox", "https://a.org/", wait=0) == how
    assert sent == keys


def test_a_site_that_takes_no_connection_is_told_from_one_that_does():
    import socket
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        s.listen()
        port = s.getsockname()[1]
        assert real_sites.reachable(f"http://127.0.0.1:{port}/x", tries=1, wait=2)
    assert not real_sites.reachable(f"http://127.0.0.1:{port}/x", tries=1, wait=2)


def test_sold_out_counts_only_when_the_shop_says_so_too():
    said = [{"action": "done", "thought": "The pliers are out of stock, so they cannot be added."}]
    assert real_sites.make_check("cart", "28.30", lambda: True)({"url": "x"}, said)[0]
    assert not real_sites.make_check("cart", "28.30", lambda: False)({"url": "x"}, said)[0]
    assert not real_sites.make_check("cart", "28.30")({"url": "x"}, said)[0]


def test_the_right_price_with_another_phone_in_the_bag_does_not_pass():
    def el(label, x):
        return {"label": label, "bounds": {"x": x, "y": 300, "width": 100, "height": 20}}
    left = [el("iPhone 12 Mini", 0), el("Pixel 4", 200), el("SUBTOTAL", 744), el("Menu", 1080)]
    said = [{"action": "done", "thought": "The subtotal is $1598.00."}]
    check = next(real_sites.build(r) for r in real_sites.SETS["acts3"] if r[0] == "act3_cart_phones")["check"]
    st = {"url": "https://bstackdemo.com/"}
    assert not check({**st, "last_look": left + [el("iPhone 11 Pro.", 817), el("Pixel 4", 817)]}, said)[0]
    assert check({**st, "last_look": left + [el("iPhone 12 Mini", 817), el("Pixel 4", 817)]}, said)[0]


def test_two_left_with_the_wrong_task_ticked_does_not_pass():
    check = next(real_sites.build(r) for r in real_sites.SETS["acts"] if r[0] == "act_todo_list")["check"]
    st, said = {"url": "https://todomvc.com/examples/react/dist/#/active"}, [{"action": "done", "thought": "2 items are left."}]
    assert not check({**st, "last_look": [{"label": "Call the dentist"}, {"label": "Water the plants"}]}, said)[0]
    assert check({**st, "last_look": [{"label": "Buy milk"}, {"label": "Water the plants"}]}, said)[0]


def test_the_hidden_tasks_are_no_copies_of_open_ones():
    names = [r[0] for rows in real_sites.SETS.values() for r in rows]
    assert len(names) == len(set(names))
    assert not {r[1] for r in real_sites._ACTS} & {r[1] for r in real_sites._ACTS_HOLDOUT}
    old = {r[1] for name, rows in real_sites.SETS.items() if name not in ("acts3", "acts_holdout2") for r in rows}
    third, second = ({r[1] for r in rows} for rows in (real_sites._ACTS3, real_sites._ACTS_HOLDOUT2))
    assert not old & (third | second) and not third & second
