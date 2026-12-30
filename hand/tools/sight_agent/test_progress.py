"""Tests for progress.py: python -m pytest hand/tools/sight_agent/test_progress.py"""
from progress import Progress, find_row, label_changes, task_words


def el(role, label, x=0, y=0, w=80, h=20):
    return {"role": role, "label": label, "bounds": {"x": x, "y": y, "width": w, "height": h}}


EVENT = [el("TextLabel", "Team offsite", 300, 100), el("Button", "Month", 20, 60), el("Button", "Tasks", 20, 90),
         el("Button", "Back", 300, 300), el("Button", "Delete event", 400, 300)]


def test_a_scroll_that_moves_nothing_is_said_and_untried_controls_are_listed():
    p = Progress()
    p.look(EVENT)
    p.acted("scroll", "", "Done", -5)
    text, last = p.look(EVENT)
    assert last.startswith("NoEffect") and "downwards" in last and "not used yet" not in text
    p.acted("click", "Month", "NoEffect")
    text, last = p.look(EVENT)
    assert last is None
    assert "[4] 'Back'" in text and "Month" not in text and "Delete" not in text


def test_a_scroll_that_moves_the_page_is_left_alone():
    p = Progress()
    rows = [el("TextLabel", f"Row number {k}", 300, 100 + 40 * k) for k in range(10)]
    p.look(rows)
    p.acted("scroll", "", "Done", -5)
    moved = [el("TextLabel", f"Row number {k + 5}", 300, 100 + 40 * k) for k in range(10)]
    assert p.look(moved)[1] is None


def test_label_changes_and_new_messages_are_told():
    before = [el("Button", "Cart (1)", 20, 90), el("Button", "Shop", 20, 60), el("Button", "Add to cart", 300, 400)]
    after = [el("Button", "Cart (2)", 20, 90), el("Button", "Shop", 20, 60), el("Button", "Add to cart", 300, 400),
             el("TextLabel", "Choose at least one item and a reason.", 300, 380)]
    p = Progress()
    p.look(before)
    p.acted("click", "Add to cart", "Done")
    text, _ = p.look(after)
    assert "'Cart (1)' is now 'Cart (2)'" in text and "Choose at least one item" in text


def test_a_misread_is_not_a_change():
    a = [el("Button", "Cart (0)", 20, 90), el("Icon", "ducts", 300, 40)]
    b = [el("Button", "Cart (O)", 20, 90), el("Icon", "All products", 300, 40)]
    assert label_changes(a, b) == []


def test_a_value_read_earlier_is_recalled_for_a_field_of_its_shape():
    p = Progress()
    p.look([el("TextLabel", "Order Nw-246644 left our warehouse on May 3")])
    text, _ = p.look([el("TextBox", "NW-000000"), el("Button", "Find order", 100)])
    assert "NW-246644" in text and "left our warehouse" in text
    assert "takes a value" not in p.look([el("TextBox", "MM/DD/YYYY")])[0]


def test_content_running_into_the_window_edge_is_pointed_out_until_the_end_is_reached():
    rows = [el("TextLabel", "Bluebird Air", 280, 820), el("TextLabel", "BB915", 280, 838, h=16),
            el("Button", "Select", 1000, 822, h=32)]
    p = Progress()
    assert "goes on below" in p.look(rows, 852)[0]
    p.acted("scroll", "", "Done", -5)
    assert "goes on below" not in p.look(rows, 852)[0]
    taskbar = [el("Button", "Mail", 20, 811, h=34), el("Button", "Notes", 120, 811, h=34)]
    assert "goes on below" not in Progress().look(taskbar, 852)[0]


def test_a_table_that_stops_one_row_short_of_the_edge_goes_on():
    def table(n):
        return [{**el("TextLabel", f"${100 + k}.00", 900, 300 + 80 * k), "group": f"table-row@280,{300 + 80 * k}"}
                for k in range(n)]
    assert "goes on below" in Progress().look(table(6), 780)[0]
    assert "goes on below" not in Progress().look(table(6), 900)[0]


def test_the_exact_words_of_the_task_are_pointed_out():
    els = [el("Button", "Trailrunner"), el("TextLabel", "Trailrunner 2"), el("Button", "Trailrunner 2 Pro"),
           el("Button", "Add to cart")]
    got = task_words("Add two pairs of the Trailrunner 2 running shoes in Black, size 10, to the cart.", els)
    assert "[2] 'Trailrunner 2'" in got and "[1]" not in got and "Pro" not in got
    assert task_words("Reply to Dana", els) == ""


def flights(first, n=6):
    out = []
    for k in range(n):
        y, g = 300 + 80 * k, f"table-row@280,{300 + 80 * k}"
        out += [{**el("TextLabel", f"Bluebird AB{first + k}00", 280, y), "group": g},
                {**el("TextLabel", f"${500 - 10 * (first + k)}.00", 900, y), "group": g},
                {**el("Button", "Select", 1000, y), "group": g}]
    return out


def test_choosing_the_cheapest_waits_until_the_list_was_seen():
    p = Progress("Select the cheapest nonstop flight.")
    p.look(flights(1), 780)
    assert p.hold(flights(1)[2])
    assert not p.hold(el("Button", "Price"))  # only rows of the list wait
    p.acted("scroll", "", "Done", -5)
    p.look(flights(5), 1200)  # room below: the end
    text = p.compared_rows("[TableRow]", flights(5))[0]
    assert "out of view" in text and "AB100, $490.00" in text and "AB500" not in text
    assert not p.hold(flights(5)[2])
    p.acted("scroll", "", "Done", 5)
    p.look(flights(1), 780)  # back up to the row it chose: the list is known now
    assert not p.hold(flights(1)[2])
    q = Progress("Archive the email from Dana.")
    q.look(flights(1), 780)
    assert not q.hold(flights(1)[2])


def test_a_dead_end_is_left_and_remembered():
    month = [el("Button", "New event", 900, 90)] + [el("Button", str(k), 100 + 30 * k, 300) for k in range(1, 20)]
    event = [el("TextLabel", "Team offsite", 300, 90), el("Button", "Tasks", 20, 150), el("Button", "Back", 300, 200)]
    p = Progress("Add an event on the 18th.")
    p.look(month)
    p.acted("click", "18", "Done")
    assert "Leave it" not in p.look(event)[0]
    for _ in range(2):
        p.acted("click", "Tasks", "NoEffect")
        text = p.look(event)[0]
    assert "Leave it with [3] 'Back'" in text
    p.acted("click", "Back", "Done")
    text = p.look(month)[0]
    assert "'18' led to a screen where nothing worked" in text and "[1] 'New event'" in text


def test_a_screen_where_something_worked_is_no_dead_end():
    form = [el("TextBox", "Title", 300, 90), el("Button", "Save", 300, 150), el("Button", "Back", 300, 200)]
    home = [el("Button", "New event", 900, 90), el("Button", "Month", 20, 90)]
    p = Progress()
    p.look(home)
    p.acted("click", "New event", "Done")
    p.look(form)
    p.acted("type", "Title", "Done")
    p.look(form)
    for _ in range(2):
        p.acted("click", "Save", "NoEffect")
        assert "Leave it" not in p.look(form)[0]
    p.acted("click", "Back", "Done")
    assert "led to a screen" not in p.look(home)[0]


def test_a_dead_screen_is_left_when_the_advice_goes_unheeded():
    p = Progress("Add an event on the 18th.")
    p.look([el("Button", str(k), 100 + 30 * k, 300) for k in range(1, 20)])
    p.acted("click", "18", "Done")
    p.look(EVENT)
    left = []
    for _ in range(5):
        p.acted("click", "Month", "NoEffect")
        p.look(EVENT)
        left.append(p.leave_now)
    assert left == [None, None, None, 4, 4]


def test_a_stuck_screen_with_the_tasks_own_control_is_no_dead_end():
    inbox = [el("Button", "Archive", 20, 150)] + [el("TextLabel", f"Mail number {k}", 300, 40 * k) for k in range(1, 9)]
    mail = [el("Button", "Archive", 20, 150), el("Button", "Back to inbox", 300, 90), el("Button", "Reply", 300, 130),
            el("Button", "Archive", 380, 130), el("Button", "48 hours", 300, 300)]
    p = Progress("Archive the flash-sale email.")
    p.look(inbox)
    p.acted("click", "Mail number 4", "Done")
    p.look(mail)
    for _ in range(4):
        p.acted("click", "48 hours", "NoEffect")
        text, _ = p.look(mail)
    assert "[4] 'Archive'" in text and "[1]" not in text and "Leave it" not in text and p.leave_now is None


def test_a_similar_name_is_questioned_once():
    shop = [el("Button", "Trailrunner 2 Pro", 300, 100), el("Button", "Trailrunner", 300, 200),
            el("TextLabel", "Trailrunner 2", 300, 300), el("Button", "Trailrunner 2 Everyday $119", 290, 290, 300, 80)]
    p = Progress("Add two pairs of the Trailrunner 2 running shoes to my cart.")
    p.look(shop)
    assert "[3]" in p.check_name(shop[0]) and p.check_name(shop[0]) is None
    assert "[3]" in p.check_name(shop[1])
    assert p.check_name(shop[2]) is None and p.check_name(shop[3]) is None


def test_a_row_scrolled_out_of_view_can_still_be_chosen():
    p = Progress("Select the cheapest nonstop flight.")
    p.look(flights(1), 780)
    p.acted("scroll", "", "Done", -5)
    now = flights(5)
    p.look(now, 1200)
    scene = ('[Document]\n  [TableRow]\n    [1] TextLabel "AB500"\n    [2] Button "Nonstop"\n'
             '    [3] Button "Select" [disabled]\n  [4] Button "Help"')
    text, gone = p.compared_rows(scene, now)
    first = len(now) + 1
    assert "AB100, $490.00" in gone[first]
    lines = text.split("\n")
    assert lines[1].startswith(f'  [TableRow] {gone[first]} -> [{first}] Button "Select" (scrolled')
    assert lines[-2:] == ['  [TableRow] AB500, Nonstop -> [3] Button "Select" [disabled]', '  [4] Button "Help"']
    assert find_row(flights(1), gone[first]) == flights(1)[2]
    assert find_row(now, gone[first]) is None
    # another kind of task: the page text stays as it is
    q = Progress("Reply to Dana.")
    q.look(now, 1200)
    assert q.compared_rows(scene, now) == (scene, {})


def test_an_unused_size_named_in_the_task_is_pointed_out():
    page = [el("TextLabel", "Choose a color and a size.", 300, 90)] + [
        el("Icon", n, 100 + 60 * i, 300) for i, n in enumerate(("9", "10", "11", "30"))] + [
        el("Button", "Add to cart", 300, 400)]
    p = Progress("Add the shoes in size 10 to my cart before 4:30 PM.")
    p.look(page)
    for _ in range(2):
        p.acted("click", "Add to cart", "NoEffect")
        text = p.look(page)[0]
    assert "you have not used it yet: [3] '10'." in text


def test_a_screen_opened_and_left_unused_is_pointed_out():
    month = [el("Button", "New event", 900, 90), el("Button", "Month", 20, 90), el("TextLabel", "June", 300, 90)] + [
        el("Button", str(k), 100 + 30 * k, 300) for k in range(1, 20)]
    event = [el("TextLabel", "Team offsite", 300, 90), el("Button", "Tasks", 20, 150), el("Button", "Back", 300, 200)]
    p = Progress("Add an event on the 18th.")
    p.look(month)
    texts = []
    for _ in range(2):
        p.acted("click", "18", "Done")
        p.look(event)
        p.acted("click", "Back", "Done")
        texts.append(p.look(month)[0])
    assert "You opened '18' and left it again" in texts[0] and "[1] 'New event'" in texts[0]
    assert "do not click it again" in texts[1]
    # the form that opens next has the same days, but is another screen
    form = [el("TextLabel", "Title", 300, 90), el("TextLabel", "Start time", 300, 700),
            el("Button", "Save event", 300, 800)] + [el("Button", str(k), 100 + 30 * k, 400) for k in range(1, 20)]
    p.acted("click", "New event", "Done")
    assert "again" not in p.look(form)[0]


def test_a_click_that_worked_is_not_reported_as_without_effect():
    names = ("New event", "Title", "Date", "Start time", "Cancel")
    form = [el("TextLabel", n, 300, 90 + 40 * i) for i, n in enumerate(names)]
    p = Progress("Add an event at 4:30 PM.")
    p.look(form + [el("Dropdown", "Choose start time", 300, 400), el("Button", "4:30 PM", 300, 500)])
    p.acted("click", "4:30 PM", "NoEffect")
    last = p.look(form + [el("Button", "4:30 PM", 300, 400)])[1]
    assert last == "Done: it worked, 'Choose start time' is now '4:30 PM'"


def test_the_sites_own_name_is_no_control_the_task_asks_for():
    page = [el("Button", n, 20, 100 + 50 * i) for i, n in enumerate(("Daybook", "Tasks", "Cancel"))]
    p = Progress("In Daybook, add an event to my calendar.")
    p.look(page, None, "Daybook Calendar - Mozilla Firefox")
    for _ in range(2):
        p.acted("click", "Tasks", "NoEffect")
        text = p.look(page)[0]
    assert "Your task asks for this" not in text


def test_the_page_where_the_task_stops_is_pointed_out():
    p = Progress("Select the cheapest flight. Stop at the passenger details page and don't enter anything there.")
    assert "says to stop" not in p.look([el("TextLabel", "Boston to Denver", 300, 90)])[0]
    p.acted("click", "Select", "Done")
    assert "says to stop" in p.look([el("TextLabel", "Passenger details", 300, 90)])[0]


def test_a_row_cut_off_at_the_edge_does_not_hide_the_others_button():
    p = Progress("Select the cheapest nonstop flight.")
    p.look(flights(1), 780)
    p.acted("scroll", "", "Done", -5)
    now = [e for i, e in enumerate(flights(3)) if i != 2]  # the first row lost its button
    p.look(now, 1200)
    text, gone = p.compared_rows("[TableRow]", now)
    assert any("AB100, $490.00" in r for r in gone.values()) and "out of view" in text
    assert find_row(now, "Bluebird AB400, $460.00") is not None


def test_done_waits_for_what_was_refused_or_changed_after_it():
    form = [el("TextLabel", n, 300, 90 + 40 * i) for i, n in enumerate(("New event", "Title", "Date", "Start time"))]
    form += [el("Button", "18", 300, 400), el("Button", "Save event", 300, 600)]
    p = Progress("Add an event on the 18th.")
    p.look(form)
    p.acted("click", "Save event", "Done")
    p.look(form + [el("TextLabel", "Please choose a date.", 300, 560)])
    p.acted("click", "18", "Done")
    p.look(form)
    why = p.check_done("Everything is saved.")
    assert "'Save event' was not accepted ('Please choose a date.')" in why
    assert p.check_done("Everything is saved.") is None  # said once
    p.acted("click", "Save event", "Done")
    p.look([el("TextLabel", "June", 300, 90)])
    assert p.check_done("Saved.") is None


def test_an_answer_about_a_time_holds_a_time():
    p = Progress('Find out when my appointment is (day and time). When you have it, reply with action "done".')
    page = [el("Button", "Reply", 300, 90), el("TextLabel", "Appointment reminder", 300, 200)]
    p.look(page)
    assert "has none" in p.check_done("It is on Feb 27.")
    q = Progress('Find out when my appointment is (day and time). When you have it, reply with action "done".')
    q.look(page)
    assert q.check_done("Tuesday, July 8 at 9:15 AM") is None
    for _ in range(2):
        q.acted("click", "Appointment reminder", "NoEffect")
        text = q.look(page)[0]
    assert "asks for an answer" in text and "asks for this" not in text  # not the Reply button


def test_a_value_that_does_not_look_like_the_example_is_pointed_out():
    p = Progress("Return the headphones.")
    p.look([el("TextLabel", "Your order NW-552890 is on its way.", 300, 90)])
    p.acted("click", "Returns", "Done")
    rest = [el("TextLabel", n, 300, 90 + 40 * i) for i, n in enumerate(("Start a return", "Order number", "Help"))]
    p.look(rest + [el("TextBox", "NW-000000", 300, 300)])
    p.acted("type", "NW-000000", "Done")
    text = p.look(rest + [el("TextBox", "552890", 300, 300)])[0]
    assert "You read 'NW-552890' earlier: type that." in text


def test_a_known_dead_end_is_held_once_and_left_even_after_back_was_used():
    names = ("New event", "Month", "June", "Settings")
    month = [el("Button", n, 20, 90 + 40 * i) for i, n in enumerate(names)] + [el("Button", "18", 500, 300)]
    event = [el("TextLabel", "Team offsite", 300, 90), el("Button", "Tasks", 20, 450), el("Button", "Back", 300, 200)]
    p = Progress("Add an event on the 18th.")
    p.look(month)
    for _ in range(2):
        p.acted("click", "18", "Done")
        p.look(event)
        p.acted("click", "Back", "Done")
        p.look(month)
    assert "already led from here" in p.check_dead_end(month[-1]) and p.check_dead_end(month[-1]) is None
    p.acted("click", "18", "Done")
    p.look(event)
    for _ in range(4):
        p.acted("click", "Tasks", "NoEffect")
        p.look(event)
    assert p.leave_now == 3


def test_ticking_what_the_task_does_not_mention_is_questioned_twice():
    p = Progress("Return the headphones from my most recent Northwind order because they're defective.")
    lamp, buds = el("Checkbox", "Desk lamp", 200, 300), el("Checkbox", "Aria wired earbuds", 200, 340)
    p.look([el("TextLabel", "Northwind Returns", 200, 60), lamp, buds, el("Button", "Defective or damaged", 200, 400)])
    assert "'headphones'" in p.check_choice(buds)
    assert "another one" in p.check_choice(buds)
    assert p.check_choice(buds) is None
    p = Progress("Return the headphones from my order.")
    right = el("Checkbox", "Aria wireless headphones", 200, 340)
    p.look([lamp, right])
    assert p.check_choice(right) is None


def test_a_refused_save_names_what_the_task_asks_for_and_is_not_used():
    p = Progress("Add an event on the 18th from 4:30 PM.")
    form = [el("Button", "17", 300, 200), el("Button", "18", 340, 200), el("Button", "Save event", 300, 500),
            el("TextLabel", "Start time", 300, 400), el("TextLabel", "End time", 400, 400)]
    p.look(form)
    p.acted("click", "Save event", "Done")
    p.look([*form, el("TextLabel", "Please choose", 300, 470)])
    assert "[2] '18'" in p.next_line


def test_a_stuck_agent_gets_the_way_out_as_the_last_line():
    p = Progress("Archive the flash-sale email from Spotlight Deals.")
    mail = [el("Button", "Inbox", 20, 60), el("Button", "Archive", 300, 60), el("Button", "Reply", 400, 60),
            el("Button", "48-hour flash sale: up to 60% off", 300, 100, 300)]
    p.look(mail)
    for _ in range(2):
        p.acted("click", "48-hour flash sale: up to 60% off", "NoEffect")
        p.look(mail)
    assert p.next_line.endswith("Click [2] 'Archive'.")


def test_a_name_the_task_uses_on_its_own_is_not_corrected():
    p = Progress("Return the headphones from my most recent Northwind order in the Northwind Returns app.")
    mail, app = el("Button", "Northwind", 200, 100), el("Button", "Northwind Returns", 100, 800)
    p.look([mail, app])
    assert p.check_name(mail) is None
    p = Progress("Add the Trailrunner 2 to the cart.")
    p.look([el("Button", "Trailrunner", 200, 100), el("Button", "Trailrunner 2", 200, 300)])
    assert "Trailrunner 2" in p.check_name(el("Button", "Trailrunner", 200, 100))


def test_after_filling_a_field_the_button_beside_it_is_named():
    p = Progress("Find my order.")
    find = el("Button", "Find order", 510, 200)
    form = [el("TextBox", "NW-000000", 200, 200, 300), find, el("Button", "Mail", 20, 800), el("Button", "Notes", 200, 800)]
    p.look(form)
    p.acted("type", "NW-000000", "Done")
    p.look([el("TextBox", "NW-246644", 200, 200, 300), *form[1:]])
    assert "[2] 'Find order'" in p.next_line


def test_a_value_read_earlier_is_the_last_line_when_its_field_is_empty():
    p = Progress("Return my order.")
    p.look([el("TextLabel", "Your order NW-173336 is on its way.", 200, 100), el("Button", "Returns", 100, 800)])
    p.acted("click", "Returns", "Done")
    p.look([el("TextBox", "NW-000000", 200, 200, 300), el("Button", "Find order", 510, 200), el("TextLabel", "Start", 9, 9)])
    assert "NW-173336" in p.next_line and p.next_line.endswith("Type it there.")


def test_a_refused_save_is_asked_for_again_once_something_was_changed():
    p = Progress("Add an event on the 18th.")
    form = [el("Button", "17", 300, 200), el("Button", "18", 340, 200), el("Button", "Save event", 300, 500),
            el("TextLabel", "Start time", 300, 400), el("TextLabel", "End time", 400, 400)]
    said = [*form, el("TextLabel", "Please choose a date.", 300, 470)]
    p.look(form)
    p.acted("click", "Save event", "Done")
    p.look(said)
    p.acted("click", "18", "Done")
    p.look(said)
    assert "click [3] 'Save event' again" in p.next_line


def test_a_shorter_name_is_not_what_the_task_asks_for():
    p = Progress("Add the Trailrunner 2 in black to the cart.")
    p.look([el("Button", "Shop", 20, 60)])
    page = [el("Button", "Trailrunner", 200, 100), el("Button", "Black", 200, 200), el("Button", "Red", 300, 200)]
    assert [n for _, n in p._task_controls(page)] == ["Black"]


def stepper(n, box):
    return [el("Button", "Add to cart", 300, 400), el("Icon", "7", 318, 300), el("Icon", "8", 364, 300),
            el("TextLabel", "Quantity", 318, 340), el("Button" if box else "Icon", n, 318 if box else 355, 362,
                                                      100 if box else 20, 27)]


def test_a_count_that_changed_in_another_box_is_seen_to_have_worked():
    p = Progress("Add two pairs to my cart.")
    p.look(stepper("2", True))
    p.acted("click", "+", "NoEffect")
    text, last = p.look(stepper("3", False))
    assert last == "Done: it worked, '2' is now '3'" and "'2' is now '3'" in text
    # two numbers gone and two new ones: a list that moved, not a count
    assert label_changes([el("Icon", "1", 0, 0), el("Icon", "2", 40, 0)],
                         [el("Icon", "3", 20, 0), el("Icon", "4", 60, 0)]) == []


def test_the_rows_of_a_list_read_to_its_end_are_sorted_by_price():
    scene = "[Document]\n  [TableRow] A, $1,237.00 -> [1]\n  [TableRow] B, $219 -> [2]\n  [TableRow] C, $300.50 -> [3]\n[Bar]"
    p = Progress("Select the cheapest nonstop flight.")
    rows = p.by_price(scene).split("\n")
    assert "lowest first" in rows[1] and [r[-3:] for r in rows[2:5]] == ["[2]", "[3]", "[1]"] and rows[5] == "[Bar]"
    p._more_below = True
    assert p.by_price(scene) == scene
    assert Progress("Select the earliest flight.").by_price(scene) == scene
    assert Progress("Select the cheapest flight.").by_price(scene.replace("B, $219", "B, $400 $219")).count("sorted") == 0


def shelf(names, y=730):
    out = [el("TextLabel", "Travel", 329, 305)]
    for i, (n, p) in enumerate(names):
        out += [el("Button", n.upper(), 376 + 200 * i, y - 200, 108, 150), el("TextLabel", n, 376 + 200 * i, y, 108, 16),
                el("TextLabel", p, 400 + 200 * i, y + 40, 50, 16)]
    return out


def test_the_cheapest_card_of_a_shop_waits_for_the_end_of_the_page():
    p = Progress("Open the page of the cheapest book.")
    first = shelf([("Only Himalayas", "£45.17"), ("Full Moon", "49.43"), ("Vagabonding", "36.94")])
    p.look(first)
    assert p.hold(first[7]) and p.hold(first[8]) and not p.hold(first[0])
    p.acted("scroll", "", "Done", -5)
    last = shelf([("Dribbling", "23.21"), ("Neither Here", "38.95"), ("Places", "26.08")])
    text, _ = p.look(last)
    assert text.index("'Dribbling' 23.21") < text.index("'Places' 26.08") < text.index("'Vagabonding' 36.94")
    p.acted("scroll", "", "Done", -5)
    text, _ = p.look(last)
    assert "whole list was read" in text and not p.hold(last[2])


def test_words_typed_into_a_search_field_are_still_to_be_sent():
    page = [el("Button", "Type '/' to search projects.", 300, 300, 400), el("Button", "Help", 20, 90), el("Button", "Docs", 20, 150)]
    now = [{**page[0], "label": "requests"}, *page[1:]]
    p = Progress("Find out the version of requests.")
    p.look(page, title="PyPI")
    p.acted("type", "Type '/' to search projects.", "Done")
    p.look(now, title="PyPI")
    assert 'keys "enter"' in p.next_line


def test_the_page_asked_for_is_recognised_by_its_title():
    p = Progress("On this GitHub project, open the list of issues.")
    p.look(EVENT, title="GitHub - python/cpython — Mozilla Firefox")
    assert not p.next_line
    p.acted("click", "Issues", "Done")
    p.look(flights(1), title="Issues · python/cpython · GitHub — Mozilla Firefox")
    assert "'Issues · python/cpython · GitHub'" in p.next_line and "reply done" in p.next_line


def test_an_answer_that_only_points_at_an_element_is_sent_back_once():
    p = Progress("Find out the chemical symbol of tungsten.")
    assert "itself" in p.check_done("The symbol is visible in text label 38.")
    assert p.check_done("The symbol is visible in text label 38.") is None
    assert Progress("Find out the chemical symbol of tungsten.").check_done("The symbol is W.") is None


def test_consent_is_never_given():
    page = [el("TextLabel", "Cookies on GOV.UK", 110, 100), el("Button", "Accept additional cookies", 110, 340),
            el("Button", "Reject additional cookies", 360, 340), el("Button", "Search", 700, 90)]
    p = Progress("Open the page that lists the UK bank holidays.")
    p.look(page)
    for _ in range(3):
        assert "[3] 'Reject additional cookies'" in p.check_consent(page[1])
    assert p.check_consent(page[2]) is None and p.check_consent(page[3]) is None
    q = Progress("Accept the invitation.")
    q.look([el("Button", "Accept", 0, 0), el("TextLabel", "Dana invites you", 0, 50)])
    assert q.check_consent(el("Button", "Accept")) is None


def test_the_page_of_the_cheapest_item_is_recognised():
    p = Progress("Open the page of the cheapest book.")
    page = shelf([("The Road to Little", "23.21"), ("Full Moon", "49.43"), ("Vagabonding", "36.94")])
    p.look(page, title="Travel | Books")
    p.acted("scroll", "", "Done", -5)
    p.look(page, title="Travel | Books")
    p.acted("click", "BILL BRYSON", "Done")
    p.look(EVENT, title="The Road to Little Dribbling | Books")
    assert "reply done now" in p.next_line


def test_the_words_decide_which_way_to_scroll():
    from progress import scroll_amount
    assert scroll_amount(5, "I need to scroll down further to find the year.") == -5
    assert scroll_amount(-5, "I will scroll up to look for the menu.") == 5
    assert scroll_amount(4, "Look at the rest of the list.") == 4 and scroll_amount(None, "") == -5
    assert scroll_amount(-3, "Scroll up or down.") == -3


def test_a_line_read_on_the_way_down_is_kept_for_the_answer():
    p = Progress("On Wikipedia, look up the Golden Gate Bridge and find out in which year it opened.")
    p.look(EVENT, title="Wikipedia")
    p.acted("click", "Search", "Done")
    p.look([el("TextLabel", "Opened", 606, 400, 60), el("TextLabel", "May 27, 1937", 736, 400, 90),
            el("TextLabel", "The Golden Gate Bridge, 2017", 606, 500, 200)], title="Golden Gate Bridge - Wikipedia")
    p.acted("scroll", "", "Done", -5)
    text, _ = p.look(flights(1), title="Golden Gate Bridge - Wikipedia")
    assert "'Opened May 27, 1937'" in text and "2017" not in text


def test_a_search_field_is_known_by_what_stands_next_to_it():
    from progress import holds_words, is_search_field
    box = el("TextBox", None, 110, 750, 580, 50)
    page = [el("TextLabel", "Search", 110, 716), box, el("TextLabel", "Full name", 110, 300)]
    other = el("TextBox", None, 110, 330, 580, 30)
    assert is_search_field(box, page) and not is_search_field(other, [*page, other])
    wiki = el("TextBox", None, 377, 98, 400, 30)
    assert is_search_field(wiki, [wiki, el("Button", "Search", 700, 98, 70, 30)])
    assert is_search_field(el("Button", "Type '/' to search projects.", 0, 0, 300), [])
    assert is_search_field(el("TextBox", "Searchikipedia", 274, 97, 411), [])
    assert holds_words([el("Button", "UK bank holidays")], "UK bank holidays") and not holds_words(page, "rails")


def test_a_page_opened_by_the_name_in_the_task_may_be_the_end():
    p = Progress("On this test site, open the Checkboxes example.")
    p.look([el("Button", n, 60, 100 + 30 * i) for i, n in enumerate(("Basic Auth", "Checkboxes", "Dropdown"))],
           title="The Internet")
    p.acted("click", "Checkboxes", "Done")
    p.look([el("TextLabel", "Checkboxes", 200, 90), el("Checkbox", "checkbox 1", 200, 150)], title="The Internet")
    assert "'Checkboxes' opened this page" in p.next_line and "reply done" in p.next_line


def test_the_menu_sign_is_pointed_out_when_the_page_has_no_such_link():
    page = [el("Icon", "Menu", 1120, 95), el("TextLabel", "Run JavaScript", 80, 200), el("Button", "Get Node.js", 80, 350)]
    p = Progress("On the Node.js site, open the About page.")
    p.look(page, title="Node.js")
    p.acted("scroll", "", "Done", -5)
    p.look([page[0], el("TextLabel", "Partners", 80, 300)], title="Node.js")
    assert "[1] 'Menu'" in p.next_line


def test_the_search_field_is_found_and_a_headline_is_none():
    from progress import search_field
    head, field = el("TextBox", "Find, install, and publish", 167, 283, 845, 63), el("TextBox", "Search Gems...", 247, 472, 558, 63)
    small = el("Button", "Search", 700, 100, 69, 32)
    assert search_field([small, head, field]) == 3 and search_field([small, head]) is None
    p = Progress("On RubyGems, find the gem named rails and find out its latest version number.")
    p.look([small, head, field], title="RubyGems")
    p.acted("click", "Search Gems...", "NoEffect")
    p.look([small, head, field], title="RubyGems")
    assert "element 3 " in p.next_line and '"type"' in p.next_line


def test_a_filter_that_hides_the_result_is_named():
    page = [{**el("Checkbox", "Internet Standard", 60, 300), "state": {"checked": True}}, el("TextLabel", "O results", 400, 280),
            el("Checkbox", "Search only Metadata", 60, 260)]
    p = Progress("On the RFC Editor site, open the page of RFC 2616.")
    p.look(page, title="Search | RFC Editor")
    assert "[1] 'Internet Standard'" in p.next_line and "[3]" not in p.next_line


def test_words_typed_are_looked_for_where_they_were_typed():
    from progress import beside_search_buttons, search_fields, words_in_box
    head = el("TextBox", "Search", 51, 212, 862, 38)
    top = el("TextBox", "QSearch Wikipedia", 274, 97, 411, 39)
    button = el("Button", "Search", 677, 102, 69, 32)
    assert search_fields([head, button, top], "Search - Wikipedia")[0] == 3
    title = el("TextLabel", "Golden Gate Bridge", 280, 300, 200)
    assert not words_in_box([title], "Golden Gate Bridge", top["bounds"])
    assert words_in_box([el("TextBox", "Golden Gate Bridge", 274, 97, 411, 39)], "Golden Gate Bridge", top["bounds"])
    left = beside_search_buttons([head, button])
    assert len(left) == 1 and 274 < left[0]["x"] < 677 and left[0]["x"] + left[0]["width"] < 677


def test_a_guess_for_the_search_field_needs_an_empty_place():
    from progress import beside_search_buttons, search_fields
    blue = el("Button", "Search", 977, 200, 44, 44)
    toggle, result = el("Icon", "Search", 1018, 368, 30, 30), el("Button", "RFC 4", 850, 360, 160, 40)
    assert [p["y"] for p in beside_search_buttons([toggle, result, blue])] == [200]
    assert search_fields([el("TextBox", "Relevance", 707, 365, 248, 42)], "Search | RFC Editor") == []


def test_the_address_tells_the_page_when_the_title_does_not():
    p = Progress("On the Git site, open the About page.")
    p.look(EVENT, title="Git", address="git-scm.com")
    p.acted("click", "Speed", "Done")
    p.look(flights(1), title="Git", address="git-scm.com/about")
    assert "'git-scm.com/about'" in p.next_line and "reply done" in p.next_line
    q = Progress("On PyPI, open the page of the requests project.")
    q.look(EVENT, title="PyPI", address="pypi.org")
    q.acted("type", "Search", "Done")
    q.look(flights(1), title="PyPI", address="pypi.org/search/?q=requests+project")  # searched for, not opened
    assert "address bar" not in q.next_line


def test_the_address_under_a_result_is_no_link():
    page = [el("TextBox", "str_replace", 88, 197), el("Button", "str_replace - Manual - PHP", 31, 392, 240),
            el("Button", "www.php.net > manual > function.str-replace.php", 31, 417, 355),
            el("TextLabel", "Replace all occurrences", 31, 445, 500)]
    p = Progress("In the PHP documentation, open the page of the function str_replace.")
    p.sent_search("str_replace")
    p.look(page, title="PHP: Search")
    assert p.check_name(page[2]) is None
    p.acted("click", page[2]["label"], "NoEffect")
    p.look(page, title="PHP: Search")
    assert "click [2]" in p.next_line


def test_a_click_that_leads_back_to_the_same_page_is_given_up():
    p = Progress("On the Creative Commons site, open the page about the CC licenses.")
    p.look(EVENT, title="CC", address="creativecommons.org")
    for _ in range(3):
        p.acted("click", "creative commons", "Done")
        p.look(EVENT, title="CC", address="creativecommons.org")
    assert "clicked 3 times" in p.next_line and "Scroll down" in p.next_line


def test_a_menu_is_not_taken_for_the_page_it_leads_to():
    top = [el("Button", "World Health Organization", 38, 107, 235, 60), el("Button", "About who", 877, 208, 155, 55)]
    news = [el("Button", f"News {w}", 40, 300 + 40 * i) for i, w in enumerate(["alpha", "bravo", "charlie", "delta", "echo"])]
    menu = [el("TextLabel", "About us", 70, 300), el("Button", "Who we are", 70, 345), el("Button", "Partnerships", 70, 382),
            el("Button", "Activities", 330, 345), el("Button", "Accountability", 590, 430), el("Button", "Results reports", 590, 640)]
    p = Progress("On the site of the World Health Organization, open the page About WHO.")
    p.look(top + news, title="WHO", address="www.who.int")
    p.acted("click", "About who", "Done")
    p.look(top + menu, title="WHO", address="www.who.int")
    assert "opened no other page" in p.next_line and "[3] 'About us'" in p.next_line and "[2]" not in p.next_line
    p.acted("click", "About us", "Done")
    p.look(flights(1), title="About WHO", address="www.who.int/about")
    assert "reply done" in p.next_line


def test_a_page_opened_by_another_name_than_the_task_says():
    p = Progress("On the Lua site, open the page that tells what Lua is.")
    p.look(EVENT, title="The Programming Language Lua", address="www.lua.org")
    p.acted("click", "about", "Done")
    p.look(flights(1), title="Lua: about", address="www.lua.org/about.html")
    assert "'www.lua.org/about.html'" in p.next_line and "reply done" in p.next_line


def test_a_similar_title_is_not_the_one_asked_for():
    task = 'On arXiv, find the paper "Attention Is All You Need" and open its page.'
    page = [el("TextLabel", "Showing 1-50 of 140 results for all: Attention Is All You Need", 30, 180, 500),
            el("TextBox", "Attention Is All You Need", 30, 220, 500), el("Button", "arXiv:2612.33829 [pdf, ps, other]", 50, 440, 200),
            el("TextLabel", "Linear Attention Is Not All You Need: Rethinking Field Memory for", 50, 480, 600)]
    p = Progress(task)
    p.look(EVENT, title="arXiv", address="arxiv.org")
    p.acted("type", "Search", "Done")
    p.sent_search("Attention Is All You Need")
    p.look(page, title="Search", address="arxiv.org/search/?query=Attention+Is+All+You+Need")
    assert "no result on this screen" in p.next_line and "first author" in p.next_line
    p.look([*page, el("TextLabel", "Attention Is All You Need", 50, 600, 300)], title="Search",
           address="arxiv.org/search/?query=Attention+Is+All+You+Need")
    assert "no result on this screen" not in p.next_line


def test_words_go_into_the_field_that_was_just_opened():
    from progress import opened_field
    before = [el("Button", "Search docs", 856, 97, 300, 40), el("Button", "Downloads", 140, 108)]
    after = [el("Button", "Search docs", 858, 93, 303, 43), el("Icon", "Search docs", 335, 128, 35, 36), el("Icon", "Close", 822, 131, 36, 32)]
    assert opened_field(before, after) == 2
    p = Progress("In the PHP documentation, open the page of the function str_replace.")
    p.look(before, title="PHP", address="www.php.net")
    p.acted("click", "Search docs", "Done")
    p.look(after, title="PHP", address="www.php.net")
    assert p.opened_field == 2 and "element 2 " in p.next_line


def test_a_word_that_is_no_link_points_to_its_namesakes():
    spot = el("Button", "json", 548, 417, 36)
    page = [el("Button", "json", 374, 417, 31), spot, el("TextBox", "json", 335, 280, 160), el("Button", "Input and output", 374, 451, 130)]
    p = Progress("In the Python documentation, open the page of the json module.")
    p.look(page, title="Search", address="docs.python.org/3/search.html?q=json")
    p.acted("click", "json", "NoEffect", None, spot)
    p.look(page, title="Search", address="docs.python.org/3/search.html?q=json")
    assert "[1]" in p.next_line and "[2]" not in p.next_line and "[3]" not in p.next_line


def test_licenses_are_looked_for_at_the_end_of_the_page():
    p = Progress("On the site of the Apache Software Foundation, open the Licenses page.")
    home = [el("Button", "Projects", 500, 100), el("Button", "About", 600, 100)]
    p.look(home, title="Apache", address="www.apache.org")
    for name in ("Projects", "About"):
        p.acted("click", name, "Done")
        p.look(home, title="Apache", address="www.apache.org")
    assert '"end"' in p.next_line


def test_a_check_for_humans_is_seen():
    from progress import human_check
    assert human_check([el("Button", "Verify you are human")]) and human_check([], "Human Verification | Open Library")
    assert human_check([el("Checkbox", "I'm not a robot")])
    assert not human_check([el("Button", "are you a verified human?"), el("TextLabel", "Human rights")], "About us")


def test_no_namesakes_for_a_longer_name_than_the_task_says():
    ad = el("Button", "Trailrunner 2 Pro", 400, 125, 130)
    page = [ad, el("Button", "Trailrunner 2 Pro", 330, 333, 130), el("Button", "Trailrunner 2", 826, 333, 100)]
    p = Progress("Add two pairs of the Trailrunner 2 running shoes in Black, size 10, to my cart.")
    p.look(page, title="Stride", address="127.0.0.1")
    p.acted("click", "Trailrunner 2 Pro", "NoEffect", None, ad)
    p.look(page, title="Stride", address="127.0.0.1")
    assert "[2]" not in p.next_line


def test_the_way_back_and_what_was_read_before():
    p = Progress("On Wikipedia, find out the chemical symbol of tungsten.")
    p.look(EVENT, title="Wikipedia", address="en.wikipedia.org")
    p.acted("type", "Search Wikipedia", "Done")
    p.look([*flights(1), el("TextLabel", "chemical element; it has symbol W", 300, 400, 400)], title="Tungsten", address="en.wikipedia.org/wiki/Tungsten")
    p.acted("click", "Standard atomic weight", "Done")
    lines, _ = p.look(EVENT, title="File:W.svg", address="en.wikipedia.org/wiki/File:W.svg")
    assert "has symbol W" in lines and "'Tungsten'" in lines
    for i in range(3):
        p.acted("scroll", "", "Done", -5)
        p.look(EVENT if i % 2 else flights(2), title="File:W.svg", address="en.wikipedia.org/wiki/File:W.svg")
    assert "alt+left" in p.next_line


def test_what_stands_beside_the_number_asked_for_comes_first():
    task = "On OEIS, look up the sequence A000045 and find out its name."
    page = [el("TextBox", "A000045", 90, 396, 900), el("TextLabel", "the sequence 1, 2, 3 is another", 220, 640, 300),
            el("Button", "A000045", 88, 511, 63), el("TextLabel", "Fibonacci numbers: F(n) = F(n-1) + F(n-2)", 195, 511, 450)]
    from progress import facts_for
    assert facts_for(task, "A000045 - OEIS", page)[0].startswith("A000045 Fibonacci numbers")


def test_a_piece_of_a_title_in_quotation_marks_is_not_named_by_the_task():
    from progress import near_miss, task_words
    task = 'On arXiv, find the paper "Attention Is All You Need" and open its page.'
    page = [el("Button", "Attention Is All You Need (to Avoid Spurious Oscillations)", 270, 200, 480), el("Button", "All You Need", 270, 380, 110)]
    assert task_words(task, page) == "" and near_miss(task, page[0], page) is None
    assert "[3]" in task_words(task, [*page, el("Button", "Attention Is All You Need", 270, 500, 220)])


def test_a_page_not_found_by_its_name_is_looked_for_in_its_usual_place():
    home = [el("Button", "Docs", 500, 100), el("Button", "Packages", 600, 100), el("Button", "Download", 300, 500), el("Icon", "Maximize", 900, 500)]
    notes = [el("Button", f"go1.{i} (released)", 40, 100 + 30 * i, 200) for i in range(9)]
    p = Progress("On the Go website, open the page called All releases.")
    p.look(home, title="Go", address="go.dev")
    p.acted("click", "Docs", "Done")
    for _ in range(4):
        p.look(notes, title="Release History", address="go.dev/doc/devel/release")
        p.acted("scroll", "", "Done", -5)
    assert "'Download'" in p.next_line and "alt+left" in p.next_line and "Maximize" not in p.next_line
    p.acted("key", "alt+left", "Done")
    p.look(home, title="Go", address="go.dev")
    assert "click [3]" in p.next_line


def test_download_comes_before_get_started_for_releases():
    from progress import usual_place
    assert usual_place("open the page called All releases", ["Why Go", "Get Started", "Download"]) == "Download"
    assert usual_place("open the page called All releases", ["Get Started"]) == "Get Started"


def test_controls_of_the_first_page_never_clicked_are_named():
    home = [el("Button", "creative commons", 60, 130), el("Button", "What We Do", 560, 130), el("Button", "Support Us", 780, 130),
            el("TextLabel", "It's our birthday month!", 120, 300)]
    p = Progress("On the Creative Commons site, open the page about the CC licenses.")
    p.look(home, title="Creative Commons", address="creativecommons.org")
    for label in ("Support Us", "creative commons", "creative commons", "Support Us"):
        p.acted("click", label, "Done")
        p.look(home, title="Creative Commons", address="creativecommons.org")
    assert "'What We Do'" in p.next_line and "Support Us" not in p.next_line


def test_the_click_that_opened_the_wanted_page_is_held_once():
    page = [el("Button", "Documentation", 500, 130), el("Button", "Community", 600, 130), el("TextLabel", "Welcome", 100, 300)]
    docs = [el("Button", "Documentation", 500, 130), el("TextLabel", "Kubernetes Documentation", 100, 300), el("Button", "Tasks", 60, 500)]
    p = Progress("On the Kubernetes site, open the Documentation.")
    p.look(page, title="Kubernetes", address="kubernetes.io")
    assert p.check_arrived(page[0]) is None
    p.acted("click", "Documentation", "Done")
    p.look(docs, title="Kubernetes Documentation", address="kubernetes.io/docs/home")
    assert p.check_arrived(docs[2]) is None
    assert "reply done now" in p.check_arrived(docs[0])
    assert p.check_arrived(docs[0]) is None  # only once


def test_a_page_that_only_leads_on_does_not_hold_the_click():
    menu = [el("Button", "Docs", 500, 130), el("Button", "Install", 600, 130)]
    p = Progress("On this site, open the page called All releases.")
    p.look(menu, title="Tool", address="tool.org")
    p.acted("click", "Docs", "Done")
    p.look(menu, title="Tool docs", address="tool.org/docs")
    assert p.check_arrived(menu[0]) is None


def test_an_answer_that_points_at_a_button_is_held():
    p = Progress("On PyPI, find the project named requests and find out its latest version number.")
    assert "without an element number" in p.check_done("The latest version number for requests is visible on button 9.")
    assert p.check_done("The latest version is 2.34.2.") is None


def test_the_end_of_the_page_is_not_offered_after_it_was_seen():
    page = [el("Button", "Blog", 500, 130), el("Button", "Store", 600, 130)]
    p = Progress("On the Creative Commons site, open the page about the CC licenses.")
    p.look(page, title="CC", address="cc.org")
    p.acted("click", "Blog", "Done")
    p.look(page, title="CC blog", address="cc.org/blog")
    p.acted("key", "end", "Done")
    p.look(page, title="CC blog", address="cc.org/blog")
    assert '"end"' not in p.next_line


def test_an_answer_that_has_the_value_beside_the_number_is_taken():
    p = Progress("In this book shop, find out the price of the book It's Only the Himalayas.")
    p.look([el("Button", "It's Only the Himalayas", 40, 100), el("TextLabel", "45.17", 40, 140)])
    assert p.check_done("The price of \"It's Only the Himalayas\" is visible as '45.17' at element 2.") is None
    assert p.check_done("The price of \"It's Only the Himalayas\" is visible at element 2.")
    q = Progress("Open the article about Mongolia and find out the name of its capital.")
    q.look([el("TextLabel", "Capital", 40, 100), el("Button", "Ulaanbaatar[a]", 140, 100)])
    assert q.check_done("The capital of Mongolia, according to elements 1 and 2, is Ulaanbaatar.") is None


def test_a_window_without_a_button_to_refuse_is_saved_as_it_stands():
    page = [el("TextLabel", "We use cookies to recognize visitors", 40, 100, 300), el("Button", "Essential", 40, 200),
            el("Button", "Accept all", 40, 300), el("Button", "Save preferences", 200, 300)]
    p = Progress("On the Ubuntu site, open the page to download Ubuntu Desktop.")
    p.look(page)
    assert "[4] 'Save preferences'" in p.check_consent(page[2])
    page[1]["state"] = {"checked": True}
    p.look(page)
    assert "Save preferences" not in p.check_consent(page[2])
    first = [page[0], el("Button", "Manage your tracker settings", 40, 200), page[2]]
    p.look(first)
    assert "[2] 'Manage your tracker settings'" in p.check_consent(first[2])


def test_words_of_the_foot_are_looked_for_in_the_whole_page():
    page = [el("Button", "Blog", 500, 130), {**el("TextBox", "(document body)", 0, 0), "_synthetic": True}]
    p = Progress("On the Creative Commons site, open the page about the CC licenses.")
    p.look(page, title="CC", address="cc.org")
    for _ in range(2):
        p.acted("click", "Blog", "Done")
        p.look(page, title="CC blog", address="cc.org/blog")
    assert 'element 2 and text "licenses"' in p.next_line and p.find_offered == "licenses"
    p.acted("scroll", "licenses", "Done", -5)
    p.found("licenses")
    p.look([page[1], el("Button", "About CC Licenses", 60, 400)], title="CC blog", address="cc.org/blog")
    assert "[2] 'About CC Licenses'" in p.next_line


def test_an_everyday_word_shared_with_the_element_is_no_answer():
    p = Progress("On this Wikipedia, open the article about Mongolia and find out the name of its capital.")
    p.look([el("TextLabel", "Ulaanbaatar is the capital city", 40, 100, 300)])
    assert p.check_done("I found the name of Mongolia's capital city in element 1.")


def test_each_price_is_told_with_its_item():
    page = [el("TextLabel", n, 100 + 200 * i, 730) for i, n in enumerate(("It's Only the Himalayas", "Full Moon", "See America"))]
    page += [el("TextLabel", n, 100 + 200 * i, 775) for i, n in enumerate(("45.17", "49.43", "48.87"))]
    said = Progress("Find out the price of the book It's Only the Himalayas.").look(page)[0]
    assert "\"It's Only the Himalayas\" 45.17" in said and "'Full Moon' 49.43" in said
    assert "Prices on this screen" not in Progress("Open the Travel category.").look(page)[0]


def test_the_address_bar_is_no_search_field():
    page = [el("Button", "Wikipedia", 40, 100), el("TextBox", "Search Wikipedia", 300, 100, 300)]
    p = Progress("On Wikipedia, look up the Golden Gate Bridge and find out in which year it opened.")
    p.look(page, title="Wikipedia", address="en.wikipedia.org/wiki/Main_Page")
    assert "[2]" in p.check_keys("ctrl+l")
    assert p.check_keys("ctrl+l A") and p.check_keys("alt+left") is None and p.check_keys("enter") is None


def test_an_answer_from_a_search_engine_is_held_once():
    p = Progress("On Wikipedia, look up the Golden Gate Bridge and find out in which year it opened.")
    p.look([el("Button", "Menu", 40, 100)], title="Wikipedia", address="en.wikipedia.org/wiki/Main_Page")
    p.look([el("Button", "Images", 40, 100)], title="golden gate bridge facts - Google Search")
    assert "alt+left" in p.check_done("It opened in 1937.")
    assert p.check_done("It opened in 1937.") is None


def test_done_one_page_early_is_held_when_the_next_step_is_in_sight():
    p = Progress("On the Ubuntu site, open the page to download Ubuntu Desktop.")
    page = [el("Button", "Downloads", 40, 100), el("Button", "Desktop >", 40, 300)]
    p.look(page, title="Get Ubuntu | Download | Ubuntu", address="ubuntu.com/download")
    assert "[2]" in p.check_done("This is the page.")
    p.look(page, title="Download Ubuntu Desktop | Ubuntu", address="ubuntu.com/download/desktop")
    p._done_held.clear()
    assert p.check_done("This is the page.") is None


def test_the_right_page_is_not_held_for_other_controls():
    for task, title, address, label in (
            ("In the Python documentation, open the page of the json module.", "json - JSON encoder", "docs.python.org/3/library/json.html", "modules"),
            ("On the RFC Editor site, open the page of RFC 2616.", "RFC 2616", "rfc-editor.org/info/rfc2616", "RFC Editor"),
            ("On the EFF site, open the About page.", "About EFF", "eff.org/about", "About")):
        p = Progress(task)
        p.look([], title="Start", address="start.org")
        p.look([el("Button", label, 40, 100)], title=title, address=address)
        assert p.check_done("This is the page.") is None, task


def test_the_order_of_the_results_is_named_when_the_same_search_brings_nothing():
    page = [el("TextBox", "Attention Is All You Need", 130, 263, 600), el("TextBox", "Announcement date (newest first)", 130, 320),
            el("Button", "Linear Attention Is Not All You Need: Rethinking", 130, 500)]
    p = Progress('On arXiv, find the paper "Attention Is All You Need" and open its page.')
    p.look([], title="arXiv", address="arxiv.org")
    for k in range(3):
        p.acted("type", "Attention Is All You Need", "Done")
        p.sent_search("Attention Is All You Need")
        p.look(page, title="Search | arXiv", address="arxiv.org/search/?query=Attention")
        assert ("oldest" in p.next_line) == (k == 2)


def test_the_name_of_the_page_is_read_from_the_task():
    from progress import wanted_page
    for task, name in (("On the FreeBSD site, open the page Get FreeBSD.", "Get FreeBSD"),
                       ("On the OCaml site, open the Install page.", "Install"),
                       ("On the CERN site, open the page About CERN.", "About CERN"),
                       ("On the Julia site, open the download page.", "download"),
                       ("Find out the price of the book Full Moon.", "")):
        assert wanted_page(task) == name


def test_the_nearest_name_is_told_on_the_first_page():
    page = [el("Button", "The LATEX Project", 400, 300), el("Button", "About", 400, 400), el("Icon", "Get", 480, 400),
            el("Button", "Help", 700, 400)]
    p = Progress("On the site of the LaTeX project, open the page Getting LaTeX.")
    p.look(page, title="LaTeX - A document preparation system", address="www.latex-project.org")
    assert "[3] 'Get'" in p.next_line and "About" not in p.next_line
    p = Progress("On the CERN site, open the page About CERN.")
    p.look([el("Button", "About", 400, 100), el("Button", "About CERN >", 400, 200)], title="CERN", address="home.cern")
    assert "nearest" not in p.next_line


def test_the_page_opened_by_its_own_name_is_the_end():
    p = Progress("On the CERN site, open the page About CERN.")
    p.look([el("Button", "About", 400, 100), el("Button", "About CERN>", 400, 200)], title="Home | CERN", address="home.cern")
    p.acted("click", "About CERN>", "Done")
    page = [el("Button", "About", 400, 100), el("Button", "About CERN", 40, 300), el("TextLabel", "At CERN, we probe", 40, 400)]
    p.look(page, title="About - Home | CERN", address="home.cern/about")
    assert "finished: reply done now" in p.next_line
    p.acted("click", "About CERN", "NoEffect")
    p.look(page, title="About - Home | CERN", address="home.cern/about")
    assert "finished: reply done now" in p.next_line


def test_a_place_on_a_page_is_not_the_page_of_that_name():
    p = Progress("In the scikit-learn documentation, open the page of the class KMeans.")
    p.look([], title="Start", address="start.org")
    p.look([el("Button", "User Guide", 40, 100), el("Button", "kMeans", 300, 300)], title="2.3. Clustering - scikit-learn",
           address="scikit-learn.org/stable/modules/clustering.html#k-means")
    assert "[2] 'kMeans'" in p.check_done("This is the page.")
    p = Progress("In the scikit-learn documentation, open the page of the class KMeans.")
    p.look([], title="Start", address="start.org")
    p.look([el("Button", "KMeans", 300, 300)], title="KMeans - scikit-learn",
           address="scikit-learn.org/stable/modules/generated/sklearn.cluster.KMeans.html")
    assert p.check_done("This is the page.") is None


def test_a_long_index_is_searched_after_two_scrolls():
    body = {**el("TextBox", "(document body)", 0, 0), "_synthetic": True}
    p = Progress("On MathWorld, open the entry about the Pythagorean Theorem.")
    p.look([body, el("Button", "Entries", 40, 100)], title="Letters", address="mathworld.com/letters")
    p.acted("click", "Entries", "Done")
    for k in range(3):
        p.look([body, *(el("Button", f"Permutation {k} {n}", 40, 100 + 40 * n) for n in range(5))], title="P",
               address="mathworld.com/letters/P.html")
        assert ('element 1 and text "Pythagorean Theorem"' in p.next_line) == (k == 2)
        p.find_offered = ""
        p.acted("scroll", "(document body)", "Done", -5)
    p.look([body, el("Button", "Positive Matrix", 40, 300)], title="P", address="mathworld.com/letters/P.html")
    assert p.find_offered != "Pythagorean Theorem"  # not a third time


def test_words_found_in_a_link_that_cannot_be_read_are_opened_with_enter():
    p = Progress("On the Creative Commons site, open the page about the CC licenses.")
    p.look([el("Button", "Blog", 40, 100)], title="CC", address="cc.org")
    p.acted("scroll", "licenses", "Done", -5)
    p.found("licenses", "cc.org/cc-licenses/")
    p.look([el("Button", "Iopen.", 40, 100)], title="CC", address="cc.org")
    assert "cc.org/cc-licenses/" in p.next_line and '"enter"' in p.next_line


def test_the_logo_is_the_sites_name_and_no_field():
    from progress import is_site_name
    assert is_site_name(el("TextBox", "WIKIDATA"), "www.wikidata.org/wiki/Main_Page")
    assert not is_site_name(el("TextBox", "Search Wikidata"), "www.wikidata.org/wiki/Main_Page")


def test_a_page_with_the_name_as_its_heading_is_the_end():
    p = Progress("On the site of the LaTeX project, open the page Getting LaTeX.")
    p.look([el("Icon", "Get", 480, 400), el("Button", "Help", 700, 400)], title="LaTeX", address="www.latex-project.org")
    p.acted("click", "Get", "Done")
    page = [el("Icon", "Get", 480, 400), el("TextLabel", "Getting LaTeX", 130, 500), el("TextLabel", "LaTeX is free", 130, 560)]
    p.look(page, title="Get LaTeX", address="www.latex-project.org/get")
    assert "finished: reply done now" in p.next_line
    p = Progress("On the site of the LaTeX project, open the page Getting LaTeX.")
    p.look([el("Button", "Help", 700, 400)], title="LaTeX", address="www.latex-project.org")
    p.acted("click", "Help", "Done")
    p.look(page, title="Help", address="www.latex-project.org/help")
    assert "finished" not in p.next_line
    p.acted("click", "Getting LaTeX", "NoEffect")
    p.look(page, title="Help", address="www.latex-project.org/help")
    assert "finished: reply done now" in p.next_line


def test_the_logo_is_not_named_as_the_search_field():
    from progress import search_field
    page = [el("TextBox", "WIKIDATA", 86, 97, 200, 40), el("Icon", "Search", 302, 105, 23), el("Button", "Search", 710, 102, 68)]
    assert search_field(page) == 1 and search_field(page, "Wikidata") is None
    assert search_field([el("TextBox", "Douglas Adams", 86, 97, 600), page[2]], "Douglas Adams - Search results - Wikidata") == 1


def test_done_on_the_first_page_is_held_once():
    p = Progress("On the SQLAlchemy site, open the page about its key features.")
    p.look([el("Button", "homefeatures", 80, 150)], title="SQLAlchemy")
    p.acted("click", "homefeatures", "Done")
    p.look([el("Button", "features", 80, 150), el("Button", "Feature Overview", 95, 240)], title="SQLAlchemy",
           address="www.sqlalchemy.org")
    why = p.check_done("The features page is open.")
    assert "still those of the page you started on" in why and "'Feature Overview'" in why
    assert p.check_done("The features page is open.") is None
    p.acted("click", "Feature Overview", "Done")
    p = Progress("On the SQLAlchemy site, open the page about its key features.")
    p.look([], title="SQLAlchemy", address="www.sqlalchemy.org")
    p.look([], title="Key Features - SQLAlchemy", address="www.sqlalchemy.org/features.html")
    assert p.check_done("Open.") is None


def test_a_longer_name_is_another_package():
    p = Progress("On Hex, open the page of the package named phoenix.")
    rows = [el("TextLabel", "phoenixv1.8.19", 210, 160), el("Button", "phoenix_live_viewv1.2.18", 210, 450)]
    p.look([el("TextBox", "Q phoenix", 200, 110), *rows], title="Hex", address="hex.pm")
    assert "[2] 'phoenixv1.8.19'" in p.check_name(rows[1])
    assert p.check_name(rows[1]) is None and p.check_name(rows[0]) is None
    p.look([el("Button", "phoenix_live_view", 100, 200)], title="phoenix_live_view | Hex", address="hex.pm/packages/phoenix_live_view")
    assert "'phoenix'" in p.check_done("Open.")
    p.look([el("Button", "phoenix", 100, 200)], title="phoenix | Hex", address="hex.pm/packages/phoenix")
    assert Progress("On the Go website, open the page called All releases.").check_name(el("Button", "All-in-one")) is None


def test_another_one_of_the_same_name_is_not_the_answer():
    task = ("On Wikidata, find the item of the English writer Douglas Adams and find out its identifier, a Q with a number.")
    p = Progress(task)
    p.look([], title="Wikidata", address="www.wikidata.org")
    p.acted("type", "search field", "Done")
    p.sent_search("Douglas Adams")
    p.look([el("Button", "Douglas Adams (Q28421831"), el("TextLabel", "American environmental engineer", 0, 40)],
           title='Search results for "Douglas Adams" - Wikidata', address="www.wikidata.org/w/index.php?search=Douglas")
    assert "'Douglas Adams writer'" in p.next_line
    p.look([el("TextLabel", "Douglas Adams"), el("TextLabel", "American environmental engineer", 0, 40)],
           title="Douglas Adams - Wikidata", address="www.wikidata.org/wiki/Q28421831")
    assert "nowhere on this screen" in p.check_done("It is Q28421831.")
    q = Progress(task)
    q.look([el("TextLabel", "Douglas Adams"), el("TextLabel", "English science fiction writer", 0, 40)],
           title="Douglas Adams - Wikidata", address="www.wikidata.org/wiki/Q42")
    assert q.check_done("It is Q42.") is None


def test_the_answer_is_given_on_the_article_the_task_names():
    p = Progress("On this Wikipedia, open the article about Mongolia and find out the name of its capital.")
    p.look([], title="Ulaanbaatar - Simple English Wikipedia", address="simple.wikipedia.org/wiki/Ulaanbaatar")
    assert "'Mongolia'" in p.check_done("The capital is Ulaanbaatar.")
    p.look([], title="Mongolia - Simple English Wikipedia", address="simple.wikipedia.org/wiki/Mongolia")
    assert p.check_done("The capital is Ulaanbaatar.") is None


def test_the_letter_of_an_index_is_searched_at_once():
    p = Progress("On MathWorld, open the entry about the Pythagorean Theorem.")
    p.look([el("Button", "P", 100, 100)], title="Alphabetical Listing", address="mathworld.wolfram.com/letters")
    p.acted("click", "P", "Done")
    p.look([el("Button", "(document body)", 0, 0), el("Button", "Permutation Pattern", 100, 300)],
           title="P -- from Wolfram MathWorld", address="mathworld.wolfram.com/letters/P.html")
    assert "'Pythagorean Theorem' may be much further down" in p.next_line, p.next_line


def test_words_that_went_into_no_field_are_typed_again():
    p = Progress("On CRAN, open the page of the package named ggplot2.")
    p.look([el("Button", "search.r-project.org", 200, 200)], title="CRAN", address="cran.r-project.org")
    p.acted("type", "search.r-project.org", "Done")
    p.typed_nowhere("ggplot2")
    p.look([el("TextBox", "", 430, 86, 480), el("Button", "Search", 920, 86, 60)], title="CRAN", address="cran.r-project.org")
    assert "stands in no field" in p.next_line and "element 1" in p.next_line


def test_a_list_by_name_is_named_and_searched():
    body = {**el("TextBox", "(document body)", 0, 0), "_synthetic": True}
    p = Progress("On CRAN, open the page of the package named ggplot2.")
    p.look([body, el("Button", "Packages", 10, 400)], title="CRAN", address="cran.r-project.org")
    p.acted("click", "Packages", "Done")
    p.look([body, el("Button", "Table of available packages, sorted by date", 200, 200),
            el("Button", "Table of available packages, sorted by name", 200, 240)], title="CRAN", address="cran.r-project.org")
    assert "[3]" in p.next_line and "list by name" in p.next_line
    p.acted("click", "Table of available packages, sorted by name", "Done")
    p.look([body, el("Button", "A3", 200, 200), el("Button", "AalenJohansen", 200, 220)], title="CRAN", address="cran.r-project.org")
    assert 'element 1 and text "ggplot2"' in p.next_line and p.find_offered == "ggplot2"


def test_the_docs_are_under_devs():
    from progress import usual_place
    assert usual_place("On the Redis site, open the Docs.", ["Platform", "Devs", "Resources"]) == "Devs"
    assert usual_place("On the Redis site, open the Docs.", ["Devs", "Docs"]) == "Docs"


def test_the_order_is_chosen_step_by_step():
    p = Progress('On arXiv, find the paper "Attention Is All You Need" and open its page.')
    p.look([], title="arXiv", address="arxiv.org")
    field, go = el("TextBox", "Attention Is All You Need", 130, 263, 600), el("Button", "Go", 800, 320, 40)
    new, old = el("Button", "Announcement date (newest first)", 560, 320), el("Button", "Announcement date (oldest first)", 560, 350)
    for page, said in (([field, new, go], "Search again"), ([field, new, go], "Search again"), ([field, new, go], "Click [2]"),
                       ([field, new, old, go], "click [3]"), ([field, {**old, "bounds": new["bounds"]}, go], "click [3] to sort")):
        p.acted("type", "Attention Is All You Need", "Done")
        p.sent_search("Attention Is All You Need")
        p.look(page, title="Search | arXiv", address="arxiv.org/search/?query=Attention")
        assert said in p.next_line, p.next_line


def test_consent_in_other_words():
    p = Progress("On the site of the Natural History Museum, open the page Visit.")
    page = [el("TextLabel", "We use cookies to give you the best online experience", 20, 700),
            el("Button", "Manage my preferences", 900, 700), el("Button", "Yes, accept all", 900, 760), el("Icon", "OK", 900, 800)]
    p.look(page, title="NHM", address="www.nhm.ac.uk")
    assert "[2]" in p.check_consent(page[2]) and "[2]" in p.check_consent(page[3])
    assert p.check_consent(page[1]) is None
    q = Progress("Save the file.")
    q.look([el("Button", "OK", 0, 0), el("TextLabel", "Read our privacy policy", 0, 50)])
    assert q.check_consent(el("Button", "OK")) is None


def test_a_cookie_window_that_blocks_the_page_is_answered_first():
    p = Progress("On the site of the Royal Society, open the page About us.")
    page = [el("Button", "About us", 860, 160), el("TextLabel", "Your choice regarding cookies on this site", 30, 700),
            el("Button", "Reject all cookies", 850, 700), el("Button", "Accept all cookies", 700, 760)]
    p.look(page, title="Royal Society", address="royalsociety.org")
    p.acted("click", "About us", "NoEffect")
    p.look(page, title="Royal Society", address="royalsociety.org")
    assert "[3] 'Reject all cookies'" in p.next_line
    r = Progress("On the site of the Rijksmuseum, open the page about visiting the museum.")
    page = [el("Button", "Menu", 20, 160), el("TextLabel", "The Rijksmuseum uses cookies.", 30, 400),
            el("Button", "Accept", 60, 500), el("Button", "No, rather not", 160, 500)]
    r.look(page, title="Rijks", address="www.rijksmuseum.nl/en")
    r.acted("click", "Menu", "NoEffect")
    r.look(page, title="Rijks", address="www.rijksmuseum.nl/en")
    assert "[4] 'No, rather not'" in r.next_line


def test_a_dead_page_of_a_site_is_left_with_the_browser():
    p = Progress("On Wikisource, open the poem The Raven by Edgar Allan Poe.")
    p.look([el("Button", "Contents", 20, 160)], title="Wikisource", address="en.wikisource.org/wiki/Main_Page")
    page = [el("Icon", "Back", 150, 567), el("Button", "Talk", 700, 100)]
    p.acted("click", "Contents", "Done")
    p.look(page, title="Creating", address="en.wikisource.org/w/index.php")
    for name in ("Talk", "Search"):
        p.acted("click", name, "NoEffect")
        lines = p.look(page, title="Creating", address="en.wikisource.org/w/index.php")
    assert "alt+left" in p.next_line and p.leave_now is None and "'Back'" not in str(lines)


def test_a_page_seen_only_at_its_top_is_scrolled_the_second_time():
    p = Progress("On the KDE site, open the list of KDE applications.")
    bar = [el("Button", "Products", 60, 90), el("Button", "KDE for You", 200, 90), el("Button", "Develop", 330, 90)]
    pages = {"Products": [*bar, el("TextLabel", "Plasma", 300, 300)], "KDE for You": [*bar, el("TextLabel", "For kids", 300, 300)]}
    p.look(bar, title="KDE", address="kde.org")

    def click(name, to):
        p.acted("click", name, "Done")
        p.look(pages[name], title=name, address=to)

    click("Products", "kde.org/products")
    assert "only its top" not in p.next_line
    click("KDE for You", "kde.org/for")
    assert p.check_been_there(bar[0]) is None  # its page was not scrolled yet
    click("Products", "kde.org/products")
    assert "scroll down now" in p.next_line
    p.acted("scroll", None, "Done", -5)
    p.look(pages["Products"], title="Products", address="kde.org/products")
    click("KDE for You", "kde.org/for")
    held = p.check_been_there(bar[0])
    assert "kde.org/products" in held and "'Develop'" in held
    assert p.check_been_there(bar[0]) is None  # once


def test_accepting_only_what_is_necessary_is_a_refusal():
    p = Progress("On the site of the ICRC, open the page Who we are.")
    page = [el("TextLabel", "We rely on necessary cookies to make this site work.", 80, 690), el("Button", "Customize", 600, 776),
            el("Button", "Accept only necessary", 766, 776), el("Button", "Accept all", 960, 776),
            el("Button", "Accept only necessary and marketing cookies", 100, 800), el("TextLabel", "Who we are", 220, 180)]
    p.look(page, title="ICRC", address="www.icrc.org/en")
    assert p.check_consent(page[2]) is None
    assert "[3] 'Accept only necessary'" in p.check_consent(page[3])
    assert p.check_consent(page[4])
    p.acted("click", "Who we are", "NoEffect", el=page[5])
    p.look(page, title="ICRC", address="www.icrc.org/en")
    assert "click [3] 'Accept only necessary'" in p.next_line


def test_a_heading_in_a_menu_points_to_the_link_under_it():
    p = Progress("On the site of the Planetary Society, open the page About Us.")
    page = [el("Button", "About", 759, 124), el("TextLabel", "About Us", 221, 259), el("TextLabel", "Overview", 221, 335),
            el("TextLabel", "Careers", 221, 390), el("Button", "Donate", 900, 124)]
    p.look(page, title="The Planetary Society", address="www.planetary.org")
    p.acted("click", "About Us", "NoEffect", el=page[1])
    p.look(page, title="The Planetary Society", address="www.planetary.org")
    assert "click [3] 'Overview'" in p.next_line
    p.acted("click", "About", "NoEffect", el=page[0])
    p.look(page, title="The Planetary Society", address="www.planetary.org")
    assert "Overview" not in p.next_line  # nothing stands under that one


def test_the_link_of_the_same_name_in_the_menu_that_opened():
    p = Progress("On the site of the Science Museum, open the page about visiting.")
    top = [el("Button", "SHOP", 900, 127), el("Button", "Menu", 1023, 127)]
    menu = [*top, el("Button", "VISIT", 780, 222), *[el("Button", n, 780, 250 + 28 * i) for i, n in enumerate(
        ("SEE AND DO", "OBJECTS", "RESEARCHERS", "BLOG", "NEWSLETTER"))]]
    inner = [*top, el("Button", "BACK", 780, 222), el("Button", "VISIT", 780, 250), el("Button", "FOOD AND DRINK", 780, 278),
             el("Button", "ACCESSIBILITY", 780, 306), el("Button", "TICKETS", 780, 334)]
    p.look(menu, title="Home", address="www.sciencemuseum.org.uk")
    p.acted("click", "VISIT", "Done", el=menu[2])
    p.look(inner, title="Home", address="www.sciencemuseum.org.uk")
    assert "[4] 'VISIT'" in p.next_line


def test_the_sites_own_name_is_not_clicked_on_its_start_page():
    p = Progress("On the GeoGebra site, open the page About GeoGebra.")
    page = [el("Button", "GeoGebra", 43, 94), el("Button", "Resources", 30, 190), el("Button", "GeoGebra v", 200, 94)]
    p.look(page, title="GeoGebra - free math tools", address="www.geogebra.org")
    assert p.check_logo(page[1]) is None and p.check_logo(page[2]) is None
    assert "scroll down" in p.check_logo(page[0])
    assert p.check_logo(page[0]) is None  # once
    p.look(page, title="Resources", address="www.geogebra.org/materials")
    p._warned.clear()
    assert p.check_logo(page[0]) is None


def test_a_menu_that_opened_is_no_click_without_effect():
    p = Progress("On the site of the MariaDB Foundation, open the page About MariaDB Server.")
    page = [el("Button", "mariaDB FOUNDATION", 40, 90), el("Button", "Download", 40, 130), el("Button", "About", 370, 130),
            el("TextLabel", "MariaDB Server: the innovative", 180, 220), el("Button", "Reject all", 530, 500)]
    menu = [*page, el("Button", "About MariaDB Foundation", 380, 158), el("Button", "Governance Overview", 380, 188),
            el("Button", "Contact", 380, 218), el("Button", "Far away", 380, 700)]
    p.look(page, title="MariaDB", address="mariadb.org")
    p.acted("click", "About", "NoEffect", el=page[2])
    _, last = p.look(menu, title="MariaDB", address="mariadb.org")
    assert last.startswith("Done") and "menu" in last
    assert "[6] 'About MariaDB Foundation'" in p.next_line and "Far away" not in p.next_line
    assert p.check_name(menu[5]) is None  # "MariaDB Foundation" is whose site it is, not the page
    p.acted("click", "About", "NoEffect", el=menu[2])
    _, last = p.look(menu, title="MariaDB", address="mariadb.org")
    assert last is None


def test_the_form_for_a_new_wiki_page_is_not_the_page():
    p = Progress("On Wikisource, open the poem The Raven by Edgar Allan Poe.")
    p.look([el("Button", "Search", 300, 90)], title="Wikisource", address="en.wikisource.org/wiki/Main_Page")
    p.acted("click", "The Raven by Edgar Allan Poe", "Done")
    p.look([el("TextLabel", "Creating The Raven by Edgar Allan Poe", 30, 130)],
           title="Creating The Raven by Edgar Allan Poe - Wikisource",
           address="en.wikisource.org/w/index.php?title=The_Raven_by_Edgar_Allan_Poe&action=edit&redlink=1")
    assert "alt+left" in p.next_line and "no page of this name" in p.next_line
    assert "no page of this name" in p.check_done("The poem is open.")
    results = [el("TextBox", "Search Wikisource", 200, 90), el("Button", "The Raven by Edgar Allan Poe", 30, 200)]
    p.acted("key", "alt+left", "Done")
    p.look(results, title="Search results - Wikisource", address="en.wikisource.org/w/index.php?search=raven")
    for _ in range(2):  # every time: it was clicked six times
        assert "'The Raven'" in p.check_been_there(results[1])


def test_the_foot_of_a_page_is_looked_at_before_turning_back():
    p = Progress("From the GNOME site, open the site of the GNOME Foundation.")
    p.look([el("Button", "About Us", 400, 90)], title="GNOME", address="www.gnome.org")
    assert p.check_keys("alt+left") is None
    for n in ("Google", "Red Hat", "Support Us"):
        p.acted("scroll", "(document body)", "Done", -5)
        p.look([el("Button", n, 300, 300), el("Button", n + " more", 500, 300)], title="GNOME", address="www.gnome.org")
    assert '"end"' in p.check_keys("alt+left")
    assert p.check_keys("alt+left") is None  # once


def test_the_item_in_the_menu_not_the_button_that_opens_it():
    p = Progress("On the FreeBSD site, open the page Get FreeBSD.")
    rest = [el("Button", n, 20, 300 + 30 * i) for i, n in enumerate(("Community", "Developers", "Support", "Donate"))]
    page = [el("Button", "Get FreeBSD", 20, 180), *rest]
    menu = [el("Button", "Get FreeBSD", 20, 160), el("Button", "Get FreeBSD-", 20, 190),
            *[el("Button", n, 20, 220 + 30 * i) for i, n in enumerate(("Release Information", "Release Engineering", "Ports", "EoL"))],
            *[{**e, "bounds": {**e["bounds"], "y": e["bounds"]["y"] + 200}} for e in rest]]
    p.look(page, title="FreeBSD", address="www.freebsd.org")
    p.acted("click", "Get FreeBSD", "Done", el=page[0])
    p.look(menu, title="FreeBSD", address="www.freebsd.org")
    assert "it: [2]" in p.next_line or "[1]" not in p.next_line


def test_about_us_under_about_is_named():
    p = Progress("On the USGS site, open the page About Us.")
    page = [el("Button", "ABOUT", 700, 90), el("TextLabel", "Old headline here", 200, 250)]
    menu = [page[0], *[el("Button", n, 20, 130 + 20 * i) for i, n in enumerate(("ABOUT US", "Who We Are", "Our History", "Regions"))]]
    p.look(page, title="USGS.gov", address="www.usgs.gov")
    p.acted("click", "ABOUT", "Done", el=page[0])
    p.look(menu, title="USGS.gov", address="www.usgs.gov")
    assert "[2] 'ABOUT US'" in p.next_line


def test_the_page_that_was_asked_for_ends_the_task():
    def at(task, title, address, start="Kotlin Programming Language"):
        p = Progress(task)
        p.look([el("Button", "Docs", 300, 90)], title=start, address="kotlinlang.org")
        p.acted("click", "Docs", "Done")
        p.look([el("Button", "Home", 20, 200)], title=title, address=address)
        return "is finished" in p.next_line

    docs = "On the Kotlin site, open the documentation."
    assert at(docs, "Kotlin Docs | Kotlin Documentation", "kotlinlang.org/docs/home.html")
    assert not at(docs, "Kotlin Multiplatform", "kotlinlang.org/multiplatform")
    assert not at(docs, "Search: documentation", "kotlinlang.org/search/?query=documentation")
    assert not at("On the site of Creative Commons, open the page CC licenses.", "Deed - Attribution 4.0",
                  "creativecommons.org/licenses/by/4.0", start="Homepage")


def test_a_name_far_down_a_list_is_looked_for():
    p = Progress("On CRAN, open the page of the package named ggplot2.")
    pages = [[el("Page", "(document body)", 0, 90), *[el("Button", f"{c}pack{i}", 20, 200 + 30 * i) for i in range(5)]] for c in "abcd"]
    p.look(pages[0], title="Packages", address="cran.r-project.org/list.html")
    assert p.far_down(pages[0]) is None
    for x in pages[1:3]:
        p.acted("scroll", "(document body)", "Done", -5)
        p.look(x, title="Packages", address="cran.r-project.org/list.html")
    assert p.far_down(pages[2]) == (1, "ggplot2")
    p.acted("scroll", "ggplot2", "Done", -5)
    p.found("ggplot2", "cran.r-project.org/web/packages/ggplot2/index.html", exact=True)
    last = [*pages[3], el("TextLabel", "Extensions to 'ggplot2'", 200, 600)]
    p.look(last, title="Packages", address="cran.r-project.org/list.html")
    assert 'keys "enter"' in p.next_line


def test_the_link_to_the_page_asked_for_goes_before_a_page_with_a_like_name():
    task = "On the site of the European Union, open the page about the history of the EU."
    p = Progress(task)
    home = [el("Button", "Principles, countries, history", 100, 240), el("Button", "News and events", 800, 240)]
    p.look(home, title="Your gateway to the EU | European Union", address="european-union.europa.eu/index_en")
    p.acted("click", "Principles, countries, history", "Done")
    menu = [*home, el("TextLabel", "History of the EU", 325, 467)]
    p.look(menu, title="Principles, countries, history | European Union", address="european-union.europa.eu/principles-countries-history_en")
    assert "[3] 'History of the EU' leads there" in p.next_line
    p.acted("click", "History of the EU", "Done")
    p.look(menu, title="History of the EU | European Union", address="european-union.europa.eu/principles-countries-history/history-eu_en")
    assert "leads there" not in p.next_line


def test_a_link_is_looked_for_when_a_scrolled_page_does_not_show_it():
    def scrolled(task, *names):
        p = Progress(task)
        for i in range(2):
            els = [el("Page", "(document body)", 0, 90), *[el("Button", f"{n}{i}", 20, 200 + 40 * k) for k, n in enumerate("abcd")],
                   *[el("Button", n, 300, 200 + 40 * k) for k, n in enumerate(names)]]
            p.look(els, title="Home", address="www.example.org")
            if i == 0:
                assert p.link_to_find(els) == ""
                p.acted("scroll", "(document body)", "Done", -5)
        return p.link_to_find(els)

    assert scrolled("On the GeoGebra site, open the page About GeoGebra.") == "About"
    assert scrolled("On the Redis site, open the Docs.") == "Docs"
    assert scrolled("On the Redis site, open the Docs.", "Docs") == ""
    assert scrolled("On the site of the Science Museum, open the page about visiting.") == ""


def test_a_result_of_the_same_name_but_another_kind_is_held_and_the_right_one_named():
    p = Progress("On Wikidata, find the item of the English writer Douglas Adams and find out its identifier, a Q with a number.")
    p.look([el("TextBox", "Search Wikidata", 300, 100)], title="Wikidata", address="www.wikidata.org/wiki/Main_Page")
    p.acted("type", "Douglas Adams", "Done")
    p.sent_search("Douglas Adams")
    engineer = [el("Button", "Douglas Adams (Q28421831)", 52, 612), el("TextLabel", "American environmental engineer", 52, 636)]
    at = {"title": 'Search results for "Douglas Adams" - Wikidata', "address": "www.wikidata.org/w/index.php?search=Douglas+Adams"}
    p.look(engineer, **at)
    assert "Scroll down" in p.next_line and "not clicked" in p.check_kind(engineer[0])
    assert p.check_kind(engineer[0]) is None
    p.acted("scroll", "(document body)", "Done", -5)
    writer = [el("Button", "Douglas Adams (Q42)", 52, 300), el("TextLabel", "English science fiction writer and humorist", 52, 324)]
    p.look(writer, **at)
    assert "[1] 'Douglas Adams (Q42)' is the writer" in p.next_line and p.check_kind(writer[0]) is None


def test_a_menu_that_opened_names_the_usual_place_and_not_the_sites_own_name():
    p = Progress("On the Redis site, open the Docs.")
    p.look([el("Button", "Menu", 1055, 135), *[el("TextLabel", f"text {i}", 20, 200 + 40 * i) for i in range(6)]],
           title="Redis", address="redis.io")
    p.acted("click", "Menu", "Done")
    names = ["Redis Iris", "Platform", "Deploy", "Solutions", "Devs", "Resources", "Try Redis"]
    p.look([el("TextLabel", n, 20, 200 + 70 * i) for i, n in enumerate(names)], title="Redis", address="redis.io")
    assert "'Devs'" in p.next_line and "Try Redis" not in p.next_line and "'Resources'" not in p.next_line


def test_a_result_with_title_and_author_is_named():
    p = Progress("On Wikisource, open the poem The Raven by Edgar Allan Poe.")
    p.look([el("TextBox", "Search Wikisource", 300, 100)], title="Wikisource", address="en.wikisource.org/wiki/Main_Page")
    p.acted("type", "The Raven", "Done")
    p.sent_search("The Raven")
    p.look([el("Button", "Author:Edgar Allan Poe", 230, 400), el("Button", "Tamerlane (Poe)", 230, 500), el("Button", "The Raven (Poe", 230, 300)],
           title='Search results for "The Raven" - Wikisource', address="en.wikisource.org/w/index.php?search=The+Raven")
    assert "[3] 'The Raven (Poe'" in p.next_line


def test_a_message_box_of_the_browser_comes_first():
    page = [el("Button", "Cart", 480, 90), el("TextLabel", "Nexus 6", 380, 180), el("Button", "www.demoblaze.com Product added", 330, 420, 200, 50)]
    p = Progress("In this practice shop, put the phone Nexus 6 into the cart and open the cart. Report the total.")
    p.look(page[:2], title="STORE", address="www.demoblaze.com/prod.html")
    p.acted("click", "Add to cart", "Done")
    p.look(page, title="STORE", address="www.demoblaze.com/prod.html")
    assert "'Product added'" in p.next_line and "enter" in p.next_line
    assert p.check_box("click", "", "Cart") and not p.check_box("key", "enter") and not p.check_box("click", "", "OK")
    p.look(page[:2], title="STORE", address="www.demoblaze.com/prod.html")
    assert not p.check_box("click", "", "Cart")
    two = [el("TextLabel", "automationexercise.com", 1260, 420), el("TextLabel", "Press OK to proceed!", 1255, 450), el("Button", "OK", 1410, 480)]
    from progress import message_box
    assert message_box(two, "automationexercise.com/contact_us") == "Press OK to proceed!"
    # the site's own name on its page, or an address, is no message box
    assert not message_box([el("TextLabel", "python.org", 20, 300), el("TextLabel", "Welcome", 20, 330)], "www.python.org/")
    assert not message_box([el("Button", "example.org/about", 20, 300)], "example.org")


def test_a_field_clicked_twice_wants_words():
    page = [el("TextLabel", "todos", 500, 100), el("Button", "What needs to be done?", 410, 190, 300, 30)]
    p = Progress("In this to-do list, add the three tasks Buy milk, Call the dentist and Water the plants.")
    p.look(page, title="TodoMVC", address="todomvc.com/examples")
    for _ in range(2):
        p.acted("click", "What needs to be done?", "Done")
        p.look(page, title="TodoMVC", address="todomvc.com/examples")
    assert 'action "type" with element 2' in p.next_line


def test_the_boxes_of_a_form_are_named():
    from progress import form_fields, form_line
    page = [el("TextLabel", "Home Price", 90, 160, 70, 18), el("Button", "$400,000", 170, 160, 80, 20), el("Button", "Down Payment", 60, 190, 95, 18),
            el("Dropdown", "20", 170, 190, 80, 20), el("TextLabel", "Interest Rate", 80, 240, 75, 18), el("Dropdown", "7.268", 170, 240, 80, 20),
            el("Button", "Calculate", 100, 520), {**el("Button", "$125.00", 480, 240), "group": "table-row-3"}]
    assert form_fields(page) == [("Home Price", 2, "$400,000"), ("Down Payment", 4, "20"), ("Interest Rate", 6, "7.268")]
    assert "'Home Price' is [2], now '$400,000'" in form_line(page) and not form_line(page[:-2])


def test_nothing_is_installed_in_the_browser():
    p = Progress("In this practice shop, put one Men Tshirt into the cart.")
    ad = [el("TextLabel", "Allow metricunitconverter.com to install an add-on?", 800, 80), el("Button", "Continue to Installation", 850, 170)]
    p.look(ad, title="Metric Unit Converter & Search", address="metricunitconverter.com/aw")
    assert "installs something" in p.check_consent(ad[1])
    p.look([el("Button", "Add", 10, 300)], title="Shop", address="shop.example.org")
    assert not p.check_consent(el("Button", "Add", 10, 300))


def test_the_first_word_of_a_sentence_is_no_name_to_look_for():
    task = ("On this page with hockey teams, find out in which year they won most. Report the year. When you have the answer, reply with action "
            '"done" and write the answer in your thought.')
    p = Progress(task)
    for i in range(4):
        p.look([el("Page", "(document body)", 0, 90), *[el("Button", f"{c}{i}", 20, 200 + 40 * k) for k, c in enumerate("abcd")]], title="Hockey", address="x.org/a")
        assert "When" not in p.find_offered and "Report" not in p.find_offered
        p.acted("scroll", "(document body)", "Done", -5)


def test_an_advert_that_leads_away_is_said_once():
    p = Progress("In this practice shop, put one Men Tshirt into the cart.")
    p.look([el("Button", "Products", 10, 100)], title="Shop", address="automationexercise.com")
    p.acted("click", "Products", "Done")
    p.look([el("Button", "CONTINUE", 300, 400)], title="Metric", address="metricunitconverter.com/aw-dhy2")
    assert "left 'automationexercise.com'" in p.next_line and "alt+left" in p.next_line
    p.acted("click", "CONTINUE", "Done")
    p.look([el("Button", "CONTINUE", 300, 400)], title="Metric", address="metricunitconverter.com/aw-dhy2")
    assert "left 'automationexercise.com'" not in p.next_line
    from progress import _site
    assert _site("www.gov.uk/x") == "gov.uk" and _site("docs.python.org/3/") == "python.org" and _site("shop.example.co.uk") == "example.co.uk"


def test_an_answer_that_is_assumed_or_was_not_searched_for_is_held():
    p = Progress("On this GitHub project, find out its license and the version number of its latest release. Report both.")
    p.look([el("Button", "Releases", 10, 100)], title="ruff", address="github.com/astral-sh/ruff")
    held = p.check_done("The latest release is 0.17.8. The license was not visible on this page. I will report both findings now.")
    assert held and "give_up" in held
    assert not p.check_done("The license is MIT and the latest release is 0.17.8.")
    p = Progress("On this page with hockey teams, search for Boston Bruins and find out in which year they had the most wins.")
    p.look([el("Button", "Boston Bruins", 10, 100)], title="Hockey", address="www.scrapethissite.com/pages/forms")
    assert "Boston Bruins" in p.check_done("The Boston Bruins had 44 wins in 1990.")
    p = Progress("On this page with hockey teams, search for Boston Bruins and find out in which year they had the most wins.")
    p.look([el("Button", "Boston Bruins", 10, 100)], title="Hockey", address="www.scrapethissite.com/pages/forms")
    p.sent_search("Boston Bruins")
    assert not p.check_done("The Boston Bruins had 53 wins in 2008.")


def test_the_cart_is_compared_with_the_task_before_the_total_is_told():
    p = Progress("In this practice shop, find the iPod Nano, put 3 of them into the cart and open the cart. Report the total price.")
    p.look([el("TextBox", "6", 500, 530)], title="Shopping Cart", address="shop.example.org/?route=checkout/cart")
    assert "'3 of them'" in p.check_done("The total price is $732.00.")
    assert not p.check_done("The total price is $366.00.")


SHOP = "In this practice tool shop, put 2 Combination Pliers into the cart and open the cart. Report the total."


def test_the_site_says_it_went_into_the_cart():
    add = el("Button", "Add to cart", 300, 800)
    page = [el("TextLabel", "Combination Pliers", 300, 280), el("Icon", "1", 970, 200, 14, 14), add]
    p = Progress(SHOP)
    p.look(page, title="Pliers", address="shop.example.org/p/1")
    p.acted("click", "Add to cart", "NoEffect", None, add)
    _, last = p.look([*page, el("Button", "Product added to shopping cart.", 900, 120)], title="Pliers", address="shop.example.org/p/1")
    assert last.startswith("Done: it worked") and "Product added" in last
    held = p.check_added(add)
    assert "was clicked before" in held and "[2] '1'" in held
    assert not p.check_added(el("Button", "Add to cart", 700, 300))  # another product of a list
    assert all(p.check_added(add) for _ in range(5)) and not p.check_added(add)  # six times at most


def test_the_way_to_the_cart_is_said_once_the_thing_is_in_it():
    add = el("Button", "Add to cart", 300, 800)
    page = [el("TextLabel", "Combination Pliers", 300, 280), el("Icon", "1", 970, 200, 14, 14), add]
    p = Progress(SHOP)
    p.look(page, title="Pliers", address="shop.example.org/p/1")
    assert "in the cart now" not in p.next_line
    p.acted("click", "Add to cart", "NoEffect", None, add)
    p.look([*page, el("Button", "Product added to shopping cart.", 900, 120)], title="Pliers", address="shop.example.org/p/1")
    assert "click [2] '1'" in p.next_line and "does not hold 2" in p.next_line
    p.look([add], title="Pliers", address="shop.example.org/p/1")
    assert "ctrl+home" in p.next_line
    p.look([el("TextLabel", "Item", 20, 300)], title="Checkout", address="shop.example.org/cart")
    assert "in the cart now" not in p.next_line


def test_no_key_leaves_the_browser():
    p = Progress(SHOP)
    for keys in ("win+r", "win+d", "alt+tab", "alt+f4", "ctrl+w", "ctrl+t", "ctrl+n", "ctrl+shift+n", "ctrl+alt+p", "Win + E", "f12", "win", "ctrl+esc"):
        assert p.check_keys(keys), keys
    assert p.check_keys("ctrl+l")  # also before any address was read
    for keys in ("enter", "alt+left", "ctrl+home", "ctrl+a", "end", "esc", "tab", "page_down", "shift+tab", "f5"):
        assert not p.check_keys(keys), keys


def test_the_quantity_in_the_cart_is_compared():
    from progress import wanted_quantity
    assert wanted_quantity(SHOP) == 2 and wanted_quantity("put one Men Tshirt and one Winter Top into the cart") is None
    cart = [el("TextLabel", "Quantity", 490, 480), el("Icon", "12", 502, 530, 14, 14), el("TextLabel", "$1,464.00", 1060, 740)]
    p = Progress(SHOP)
    p.look(cart, title="Shopping Cart", address="shop.example.org/cart")
    assert "holds 12" in p.next_line and 'element 2 and text "2"' in p.next_line
    assert "holds 12" in p.check_done("The total is $1,464.00.")
    cart = [cart[0], el("Icon", "2", 502, 530, 14, 14), cart[2]]
    p.look(cart, title="Shopping Cart", address="shop.example.org/cart")
    assert "holds" not in p.next_line


def test_words_that_were_typed_and_not_sent_are_said():
    page = [el("TextLabel", "todos", 500, 100), el("Button", "Buy milk", 410, 190, 300, 30)]
    p = Progress("In this to-do list, add the three tasks Buy milk, Call the dentist and Water the plants.")
    p.look(page, title="TodoMVC", address="todomvc.com/x")
    p.wrote = "Buy milk"
    p.acted("type", "What needs to be done?", "Done")
    p.look(page, title="TodoMVC", address="todomvc.com/x")
    assert "was not sent" in p.next_line
    p.wrote = "Buy milk"
    p.look([*page, el("Button", "Submit", 410, 300)], title="TodoMVC", address="todomvc.com/x")
    assert "was not sent" not in p.next_line
    # a form whose button is below the window is not sent half filled
    p = Progress("Send this contact form with the name Alex Test and the subject Hello.")
    p.wrote = "Alex Test"
    p.look([el("TextBox", "Alex Test", 410, 190, 300, 30)], title="Contact", address="shop.example.org/contact")
    assert "was not sent" not in p.next_line


def test_the_link_of_an_example_is_looked_for_by_its_own_name():
    p = Progress("On this test site, open the Dropdown example and choose Option 2. Report which option is chosen then.")
    page = [el("Button", "Custom Dropdown", 20, 300), el("Button", "Hovers", 20, 330)]
    p.look(page, title="The Internet", address="example.org/")
    p.acted("scroll", "", "Done", -5)
    p.look([el("Button", "Canvas", 20, 300), el("Button", "Custom Dropdown", 20, 500)], title="The Internet", address="example.org/")
    assert p.link_to_find([el("Button", "Custom Dropdown", 20, 500)]) == "Dropdown"


def test_the_top_in_a_name_is_no_direction():
    from progress import scroll_amount
    assert scroll_amount(5, "I need to scroll down to find the Men Tshirt and Winter Top products.") == -5
    assert scroll_amount(-5, "I need to scroll up, the results are below.") == 5
    assert scroll_amount(-3, "Scroll up or down.") == -3


def test_the_amount_beside_the_add_button_is_no_cart_sign():
    from progress import cart_sign, nameless_sign
    page = [el("Icon", "Qty", 620, 110, 50, 48), el("Button", "3", 680, 110, 300, 48), el("Button", "Add to cart", 986, 110, 155, 48)]
    assert cart_sign(page) is None
    top = [el("Button", "Home", 650, 208), el("Icon", "", 951, 198, 40, 40), el("Button", "Add to cart", 600, 810), el("TextLabel", "x", 1100, 700)]
    assert cart_sign(top) is None and nameless_sign(top) == 2
    p = Progress(SHOP)
    p._added.append(("shop.example.org/p/1", top[2]))
    p.look(top, title="Pliers", address="shop.example.org/p/1")
    assert "ctrl+home" in p.next_line
    p.look(top, title="Pliers", address="shop.example.org/p/1")
    assert "click [2]" in p.next_line and "ctrl+home" not in p.next_line
    p.look(top[2:], title="Pliers", address="shop.example.org/p/1")
    assert "ctrl+home" not in p.next_line


def test_the_amount_is_set_before_adding():
    page = [el("Icon", "-", 602, 770, 40, 38), el("Icon", "1", 645, 770, 40, 38), el("Icon", "+", 690, 770, 38, 38), el("Button", "Add to cart", 602, 811, 130, 38)]
    p = Progress(SHOP)
    p.look(page, title="Pliers", address="shop.example.org/p/1")
    assert "First click [3] '+' 1 time," in p.check_added(page[3])
    page[1] = el("Icon", "2", 645, 770, 40, 38)
    p.look(page, title="Pliers", address="shop.example.org/p/1")
    assert p.check_added(page[3]) is None


def test_an_answer_names_what_it_points_at():
    from progress import whole_answer
    els = [el("TextLabel", "650", 10, 10), el("TextLabel", "Total", 10, 40)]
    assert whole_answer("The total is displayed on element 1.", els).endswith("(element 1 says '650')")
    assert whole_answer("The total is 650 (element [1]).", els) == "The total is 650 (element [1])."
    assert whole_answer("It is element 9.", els) == "It is element 9."
    assert whole_answer('The size is "1arge", the 1st of 12 items.', els) == 'The size is "large", the 1st of 12 items.'


def test_the_field_that_took_words_is_named_again():
    task = "In this to-do list, add the three tasks Buy milk, Call the dentist and Water the plants."
    page = [el("Button", "What needs to be done? .", 463, 180, 554, 59), el("TextBox", "", 463, 245, 554, 59), el("Button", "Buy milk", 525, 262)]
    p = Progress(task)
    p.look(page, title="TodoMVC", address="todomvc.com/x")
    p.took_words(el("TextBox", "What needs to be done?", 463, 180, 554, 59))
    p.acted("type", "", "Done")
    p.typed_nowhere("Call the dentist", page[1])
    p.look(page, title="TodoMVC", address="todomvc.com/x")
    assert "with element 1." in p.next_line


def test_a_full_box_of_a_form_is_not_named_for_the_message():
    p = Progress("Send the customer care form with the name Alex Test and the message Good morning.")
    where = dict(title="Customer Care", address="bank.example.org/contact")
    name, send = el("TextBox", "Name:", 542, 440, 206, 18), el("Button", "SEND TO CUSTOMER CARE", 542, 650, 170, 20)
    p.look([name, send], **where)
    p.took_words(name)
    p.sent_words("Alex Test")
    p.acted("type", "Name:", "Done")
    p.typed_nowhere("Good morning", send)
    filled = [el("TextLabel", "Name:", 480, 440), el("TextBox", "Alex Test", 542, 440, 206, 18), send]
    p.look(filled, **where)
    assert "Type it again" not in p.next_line
    p.typed_nowhere("Good morning", send)
    p.look([*filled, el("TextBox", "Message:", 542, 508, 306, 132)], **where)
    assert "with element 4." in p.next_line


def test_the_example_on_the_screen_is_named():
    p = Progress("On this test site, open the Dropdown example and choose Option 2. Report which option is chosen then.")
    page = [el("Button", "Custom Dropdown", 20, 300), el("Button", "Dropdown", 20, 330)]
    p.look(page, title="The Internet", address="example.org/")
    assert "[2] 'Dropdown'" in p.next_line
    p.look([el("TextLabel", "Dropdown List", 20, 300), el("TextLabel", "Dropdown", 20, 330)], title="The Internet", address="example.org/dropdown")
    assert "click it" not in p.next_line


def test_the_button_at_the_end_of_a_search_field():
    from progress import button_beside
    field = el("TextBox", "Winter Top", 235, 538, 290, 40)
    assert button_beside(field, [field, el("Icon", "Q", 525, 540, 75, 38)])["label"] == "Q"
    assert button_beside(field, [field, el("Button", "Subscribe", 525, 540, 75, 38)]) is None


def test_after_the_message_box_of_a_form_the_top_is_named():
    p = Progress("Send this contact form with the name Alex Test. Report what the site says after sending. Then write the answer in your thought.")
    p.box = "Press OK to proceed!"
    p.look([el("TextLabel", "SUBSCRIPTION", 20, 300)], title="Contact us", address="shop.example.org/contact_us")
    assert "ctrl+home" in p.next_line and "Do not send the form again" in p.next_line


def test_a_number_must_be_the_one_typed():
    from progress import words_in_box
    box = el("Button", "$400,000.00", 669, 109, 94, 19)
    assert not words_in_box([box], "$300,000.00", box["bounds"])
    assert words_in_box([{**box, "label": "$300,000"}], "300000", box["bounds"])
    assert words_in_box([{**box, "label": "6%|"}], "6", box["bounds"])


def test_a_printed_number_is_no_box():
    p = Progress("Work out the payment of a loan. Report it.")
    page = [el("Button", "House Price", 500, 109), el("Button", "$400,000.00", 669, 109, 94, 19), el("TextBox", "Search", 900, 40)]
    p.look(page, title="Mortgage Calculator", address="calc.example.org/m")
    p.acted("type", "$400,000.00", "Done")
    p.typed_nowhere("$300,000", page[1])
    p.look(page, title="Mortgage Calculator", address="calc.example.org/m")
    assert "printed on the page" in p.next_line and "scroll up" in p.next_line


def test_a_line_of_text_under_a_heading_is_no_menu():
    p = Progress("Send the contact form.")
    head = el("Button", "FEEDBACK FOR US", 800, 240, 180, 20)
    rest = [el("Button", f"Link {i}", 20, 60 + 30 * i) for i in range(8)]
    p.look([head, *rest], title="Contact", address="shop.example.org/c")
    p.acted("click", "FEEDBACK FOR US", "Done", el=head) if "el" in Progress.acted.__code__.co_varnames else p.acted("click", "FEEDBACK FOR US", "Done", None, head)
    p.look([head, el("TextLabel", "to our website.", 800, 290), *rest], title="Contact", address="shop.example.org/c")
    assert "a menu is open" not in p.next_line


def test_a_closed_list_is_named_when_the_choice_is_not_in_sight():
    p = Progress("On this test site, open the Dropdown example and choose Option 2. Report which option is chosen then.")
    page = [el("TextBox", "Dropdown List", 20, 100), el("TextBox", "Please select an option", 20, 140)]
    p.look(page, title="The Internet", address="example.org/dropdown")
    assert "click [2]" in p.next_line
    p.look([*page, el("Button", "Option 2", 20, 180)], title="The Internet", address="example.org/dropdown")
    assert "is closed" not in p.next_line


def test_empty_boxes_of_a_date_are_named():
    p = Progress("With this calculator, find out which date is 90 days after 15 February 2025. Report the date.")
    p.look([el("Button", "02", 29, 481), el("Button", "dd", 106, 481), el("Button", "yyyy", 175, 481)], title="Dates", address="t.example.org/d")
    assert "[2] (day), [3] (year)" in p.next_line


def test_the_sign_before_a_task_ticks_it():
    p = Progress("In this to-do list, add Buy milk and Call the dentist. Mark Call the dentist as completed, then show only the active tasks.")
    page = [el("Icon", "0", 470, 262, 30, 30), el("Button", "Buy milk", 525, 267), el("Icon", "", 470, 320, 30, 30), el("Button", "Call the dentist", 525, 325)]
    p.look(page, title="TodoMVC", address="todo.example.org/x")
    p.acted("click", "Call the dentist", "Done")
    p.look(page, title="TodoMVC", address="todo.example.org/x")
    assert "[3]" in p.next_line


def test_a_form_without_a_button_in_sight():
    p = Progress("This contact form is for practice. Send it with the name Alex Test and the subject Hello. Report what the site says afterwards.")
    page = [el("TextBox", "Alex Test", 20, 100), el("TextBox", "Hello", 20, 140), el("Button", "FEEDBACK FOR US", 800, 100)]
    for _ in range(3):
        p.look(page, title="Contact", address="shop.example.org/c")
        p.acted("type", "Subject", "Done")
    p.look(page, title="Contact", address="shop.example.org/c")
    assert "scroll down" in p.next_line
    p.acted("type", "Subject", "Done")
    p.look([*page, el("Button", "Submit", 20, 300)], title="Contact", address="shop.example.org/c")
    assert "no button that sends" not in p.next_line


def test_what_was_found_is_kept():
    from progress import findings_line
    said = ["I have found Flask's version (3.1.3).", "I have not found the license 2.", "a", "b", "c"]
    assert findings_line(said) == "What you wrote down as found earlier: I have found Flask's version (3.1.3).\n"
    assert findings_line(said[:2]) == ""


def test_words_written_are_no_list():
    p = Progress("Add Buy milk.")
    p.wrote = "Buy milk"
    p.look([el("Button", "Buy milk", 20, 100)], title="T", address="todo.example.org/x")
    assert p.wrote_it(el("Button", "Buy milk")) and not p.wrote_it(el("Button", "All"))


def test_the_same_time_written_another_way():
    from progress import words_in_box
    box = el("Button", "06:30pM", 200, 100)
    assert words_in_box([box], "18:30", box["bounds"])
    assert not words_in_box([el("Button", "06:30 AM", 200, 100)], "18:30", box["bounds"])
    p = Progress("Fill in this order form: delivery time 18:30. Submit the order.")
    p.look([box], title="Form", address="form.example.org/x")
    p.acted("click", "06:30pM", "NoEffect", el=box)
    p.look([box], title="Form", address="form.example.org/x")
    assert "same time" in p.next_line


def test_the_box_under_its_name():
    from progress import below_label, words_in_box
    name = {**el("TextLabel", "Days:"), "bounds": {"x": 755, "y": 459, "width": 55, "height": 19}}
    box = {**el("TextBox", "90"), "bounds": {"x": 758, "y": 481, "width": 75, "height": 35}}
    assert not words_in_box([name, box], "90", name["bounds"])
    assert words_in_box([name, box], "90", below_label(name))
    assert not words_in_box([name, box], "91", below_label(name))


def test_a_box_of_a_form_is_not_the_search():
    from progress import is_form_box, is_search_field
    assert is_form_box(el("Button", "$400,000"), []) and is_form_box(el("Dropdown", "20"), [])
    assert not is_form_box(el("Button", "Search"), []) and not is_form_box(None, []) and not is_form_box(el("Icon", ""), [])
    wide = {**el("Button", "Search History"), "bounds": {"x": 245, "y": 558, "width": 153, "height": 44}}
    assert not is_search_field(wide, [wide])
    assert not is_search_field({**wide, "label": "How to Search -"}, [])
    assert is_search_field({**wide, "label": "Search Wikipedia"}, [])


def test_own_words_in_the_search_field_are_no_result():
    p = Progress("On PyPI, find out the latest version number of Django.")
    top, hit = el("Button", "Django", 200, 110), el("Button", "Django", 400, 300)
    p.sent_search("Django")
    p.look([top, hit], title="Search results · PyPI", address="pypi.example.org/search/?q=Django")
    assert "[2]" in p.check_own_words(top)
    assert p.check_own_words(hit) is None
    assert p.check_own_words(top) and p.check_own_words(top) is None


def test_the_cheapest_is_not_taken_from_the_top_of_a_list():
    p = Progress("Find out the cheapest book of the Poetry category and the cheapest of the Science category.")
    p.look([el("Button", "Poetry", 20, 100)], title="Books", address="books.example.org")
    p.acted("click", "Poetry", "Done")
    p.look([el("Button", "Olio", 20, 100), el("TextLabel", "£23.88", 20, 130)], title="Poetry", address="books.example.org/poetry")
    p._more_below, p._bottom_reached, p._priced_here = True, False, lambda: True
    assert "Scroll down" in p.check_whole_list(el("Button", "Science", 20, 60))
    assert p.check_whole_list(el("Button", "Science", 20, 60)) is None


def test_the_title_of_a_paper_without_quotation_marks():
    from progress import wanted_title
    assert wanted_title("On arXiv, find the paper Attention Is All You Need and find out how many authors it has.") == "Attention Is All You Need"
    assert wanted_title("Find the book Emma and open it.") == ""


def test_the_search_the_task_asks_for_is_named():
    p = Progress("On this page with hockey teams, search for Boston Bruins and find out in which year they had the most wins.")
    field = {**el("TextBox", "Search for Teams"), "bounds": {"x": 100, "y": 400, "width": 200, "height": 30}}
    p.look([field], title="Hockey", address="teams.example.org/forms")
    assert "element 1" in p.next_line and "Boston Bruins" in p.next_line
    p.sent_search("Boston Bruins")
    p.look([field], title="Hockey", address="teams.example.org/forms/?q=Boston")
    assert "search for" not in p.next_line


def test_the_lower_end_of_a_way():
    p = Progress("Find directions by car from Cambridge, England to Oxford, England. Report the distance.")
    ends = [{**el("Button", "Cambridge, Cambridgeshire, Cambric"), "bounds": {"x": 30, "y": y, "width": 260, "height": 30}} for y in (190, 230)]
    p.look(ends, title="OpenStreetMap", address="map.example.org/directions?engine=x")
    assert "[2]" in p.next_line and "Oxford, England" in p.next_line


def test_the_circle_inside_the_box_of_its_row():
    p = Progress("Add the task Call the dentist. Mark Call the dentist as completed. Report how many items are left.")
    page = [{**el("Icon", ""), "bounds": {"x": 469, "y": 317, "width": 38, "height": 34}},
            {**el("Button", "Call the dentist"), "bounds": {"x": 462, "y": 305, "width": 556, "height": 59}}]
    p.look(page, title="TodoMVC", address="todo.example.org/x")
    p.acted("click", "Call the dentist", "Done")
    p.look(page, title="TodoMVC", address="todo.example.org/x")
    assert "[1]" in p.next_line


TODO = "Add the task Call the dentist. Mark Call the dentist as completed, then show only the active tasks. Report how many items are left."


def _todo(left):
    return [el("Icon", "", 469, 317, 38, 34), el("Button", "Call the dentist", 462, 305, 556, 59), el("Icon", "", 469, 257, 38, 34),
            el("Button", "Buy milk", 462, 246, 556, 59), el("TextLabel", f"{left} items left!", 470, 400)]


def test_a_tick_that_worked_is_said():
    p = Progress(TODO)
    page = _todo(3)
    p.look(page, title="TodoMVC", address="todo.example.org/x")
    p.acted("click", None, "Done", el=page[0])
    p.look(_todo(2), title="TodoMVC", address="todo.example.org/x")
    assert "is completed now" in p.next_line
    p.acted("click", "Call the dentist", "Done", el=page[1])
    p.look(_todo(2), title="TodoMVC", address="todo.example.org/x")
    assert "does not tick" not in p.next_line


def test_a_tick_on_another_line_is_said():
    p = Progress(TODO)
    page = _todo(3)
    p.look(page, title="TodoMVC", address="todo.example.org/x")
    p.acted("click", None, "Done", el=page[2])
    p.look(_todo(2), title="TodoMVC", address="todo.example.org/x")
    assert "another line" in p.next_line


def test_what_is_never_pressed_twice_at_once():
    from progress import acts_once
    assert all(acts_once(el("Button", n)) for n in ("Add to cart", "Submit", "+", "Order now"))
    assert not acts_once(el("Button", "json (Python module)")) and not acts_once(None)


def test_a_form_is_not_sent_by_scrolling():
    p = Progress("This contact form is for practice. Send it with the name Alex Test and the subject Hello. Report what the site says.")
    page = [el("TextBox", "Name"), el("TextBox", "Subject", y=60)]
    p.look(page, title="Contact", address="shop.example.org/contact")
    p.acted("type", "Alex Test", "Done")
    p.look(page, title="Contact", address="shop.example.org/contact")
    assert "no button that sends it" in (p.check_done("It was sent.") or "")
    p.acted("click", "Submit", "Done")
    assert "no button that sends it" not in (p.check_done("Success, it was sent.") or "")


def test_an_advert_is_not_clicked():
    p = Progress("In this shop, put the Winter Top into the cart.")
    shop = [el("Button", "Products"), el("Button", "Continue", y=60), el("Button", "Click Here to Continue", y=90)]
    p.look(shop, title="Shop", address="shop.example.org/")
    assert p.check_advert(shop[1]) is None
    assert "advert" in p.check_advert(shop[2])
    p.acted("click", "Continue", "Done", el=shop[1])
    p.look([el("Button", "Add this extension")], title="Meter", address="meter.example.com/x")
    assert "another site" in p.next_line
    p.acted("key", "alt+left", "Done")
    p.look(shop, title="Shop", address="shop.example.org/")
    assert "led to another site" in p.check_advert(shop[1])
    assert p.check_advert(shop[0]) is None


def test_the_wrong_end_of_a_way_is_named():
    p = Progress("Find directions by car from Cambridge, England to Oxford, England. Report the distance.")
    ends = [el("Dropdown", "OSRM", 130, 150, 180, 30), el("TextBox", "From", 30, 190, 260, 30), el("Button", "Microsoft New England Research", 30, 230, 260, 30)]
    p.look(ends, title="OpenStreetMap", address="map.example.org/directions?to=Cambridge")
    assert "[3]" in p.next_line and "Oxford, England" in p.next_line and "Cambridge, England" in p.next_line


def test_what_a_calculator_says_is_named():
    p = Progress("With this calculator, find out the monthly payment for a loan. Report the monthly payment.")
    page = [el("Button", "Calculate"), el("Button", "Monthly Pay: $2,186.87", y=60)]
    p.look(page, title="Calculator", address="calc.example.org/a")
    p.acted("click", "Calculate", "Done", el=page[0])
    p.look([page[0], el("Button", "Monthly Pay: $1,798.65", y=60)], title="Calculator", address="calc.example.org/a?x=1")
    assert "1,798.65" in p.next_line


def test_the_name_belongs_to_its_box():
    from progress import box_of
    form = [el("TextLabel", "Home Price", 20, 100, 80, 20), el("Button", "$400,000", 110, 100, 90, 20), el("Button", "Down Payment", 20, 130, 85, 20),
            el("Dropdown", "20", 110, 130, 90, 20), el("Button", "Calculate", 110, 200, 90, 30)]
    assert box_of(form[2], form) == 4
    assert box_of(form[3], form) is None and box_of(form[4], form) is None


def test_what_was_searched_for_is_not_held_as_a_row_of_a_list():
    page = [el("TextBox", "Flask", 300, 100, 300), el("Button", "Flask", 410, 298, 40), el("Button", "kiwi-flask", 410, 467, 80)]
    for e in page[1:]:
        e["group"] = "table-row-1"
    p = Progress("On PyPI, find out the latest version numbers of the projects Flask and Django. Report both.")
    p.look(page, title="Search results", address="pypi.org/search/?q=Flask")
    p._compare = p._more_below = True
    assert p.hold(page[2])
    p.sent_search("Flask")
    assert not p.hold(page[1]) and p.hold(page[2])


def test_a_frame_around_a_heading_is_no_search_field():
    from progress import search_field
    page = [el("TextBox", "", 31, 141, 282), el("Button", "Typing", 31, 141, 282)]
    assert search_field(page, "Search results") is None
    assert search_field(page[:1], "Search results") == 1


def test_a_page_of_this_site_is_opened_by_its_address():
    p = Progress("On PyPI, find out the latest version of Flask.")
    p.look([el("TextBox", "Search projects", 300, 100, 300)], title="PyPI", address="pypi.org/search/?q=Flask")
    assert p.own_address("https://pypi.org/project/Flask/") == "pypi.org/project/Flask/"
    assert not p.own_address("Flask") and not p.own_address("google.com/search?q=flask") and not p.own_address("a.b@pypi.org")
    assert not p.own_address("pypi.org/project/Flask and more") and "pypi.org/..." in p.check_keys("ctrl+l")
    assert not Progress("Type pypi.org into the field.").own_address("pypi.org")


def test_the_row_of_a_task_is_not_the_field_for_the_next_one():
    from progress import _key
    page = [el("Button", "What needs to be done? .", 463, 185, 554), el("TextBox", "", 463, 245, 554), el("Button", "Buy milk", 520, 262, 90)]
    p = Progress("Add three tasks to the list: Buy milk, Call the dentist and Water the plants.")
    p.took_words(page[0])
    p._written.add(_key("Buy milk"))
    page[1]["bounds"]["height"] = 59
    assert p.row_of_written(page[1], page) and not p.row_of_written(page[0], page)
    assert p.field_used_before(page) == 1


def test_a_filled_form_is_scrolled_in_small_steps_until_it_is_sent():
    p = Progress("Fill in the contact form and submit it.")
    p._address = "automationexercise.com/contact_us"
    assert not p.form_unsent()
    p._typed_here[p._address] = 4
    assert p.form_unsent()
    p.acted("click", "Submit", "Done")
    assert not p.form_unsent()


def test_buttons_of_the_same_name_are_told_apart_by_what_stands_above():
    from progress import owners
    page = []
    for x, name, price in ((300, "Blue Top", "Rs. 500"), (540, "Men  Tshirt.", "Rs. 400"), (780, "Sleeveless Dress", "Rs. 1000")):
        page += [el("TextLabel", price, x, 300), el("TextLabel", name, x, 335), el("Button", "Add to cart", x, 370), el("Button", "+ View Product", x, 430)]
    of = owners(page)
    assert of[3] == "Blue Top" and of[7] == "Men Tshirt" and of[11] == "Sleeveless Dress"
    from scene_text import select_and_format_scene
    text = select_and_format_scene({"elements": page})[1]
    assert """Button "Add to cart", for 'Men Tshirt'""" in text
    assert not owners([el("Button", "Edit", 300, 300), el("Button", "Edit", 500, 300)])


def test_a_reply_with_something_after_it_keeps_its_thought():
    from sight_agent import parse_reply
    reply = '{"thought": "It is \\"8967\\" days.", "actions": [{"action": "done"}]}'
    for extra in ("", "\n```", "\nThat is all."):
        assert parse_reply("```json\n" + reply + extra)["thought"] == 'It is "8967" days.'
    assert parse_reply(reply[:-1])["thought"].startswith("It is") and parse_reply(reply[:-1])["salvaged"]


def test_a_name_of_the_task_is_looked_for_instead_of_scrolling():
    p = Progress("In this practice shop, put one Men Tshirt and one Winter Top into the cart and open the cart.")
    page = [el("TextLabel", "Men  Tshirt.", 540, 335)]
    assert p.name_to_find("Men Tshirt is in the cart; I scroll down to find Winter Top.", page) == "Winter Top"
    assert p.name_to_find("I scroll down.", page) == "" == p.name_to_find("Men Tshirt is here.", page)
    assert p.name_to_find("Find Winter Top.", [*page, el("TextLabel", "Winter Top", 300, 335)]) == ""


def test_a_button_that_only_opens_and_closes_is_not_clicked_a_third_time():
    banner = [el("Button", w, 100, 100 + 30 * i) for i, w in enumerate(
        ("Donate", "Create account", "Burj Khalifa", "Contents", "Maybe later", "Close", "$25", "$50", "$100", "Problems donating?"))]
    asks = [el("Button", w, 100, 100 + 30 * i) for i, w in enumerate(("Donate", "Create account", "Send me an email", "Send me a text message",
                                                                    "How would you like to be reminded?", "Maybe later", "Burj Khalifa"))]
    p = Progress("Find out how tall the Burj Khalifa is.")
    later = banner[4]
    for page in (banner, asks):
        p.look(page, address="en.wikipedia.org/wiki/Burj_Khalifa")
        assert p.check_circle(later) is None
        p.acted("click", "Maybe later", "Done", el=later)
    p.look(banner, address="en.wikipedia.org/wiki/Burj_Khalifa")
    said = p.check_circle(later)
    assert said and "[6] 'Close'" in said
    assert p.check_circle(banner[0]) is None
    p.acted("scroll", "", "Done", -5)
    assert p.check_circle(later) is None


def test_plus_may_be_clicked_many_times():
    p = Progress("Put 5 into the cart.")
    for n in range(5):
        page = [el("Button", w, 100, 100 + 30 * i) for i, w in enumerate(("+", "Add to cart", "Pliers", "Tools", str(n)))]
        page[0]["label"] = "plus"
        p.look(page, address="shop.test/pliers")
        assert p.check_circle(page[0]) is None
        p.acted("click", "plus", "Done", el=page[0])


def test_what_lies_over_the_page_is_named_when_nothing_scrolls():
    page = [el("Icon", "x-", 1140, 95), el("Button", "Submit", 130, 280), el("TextLabel", "Click Here to Continue", 500, 490)]
    p = Progress("Send the form.")
    p.look(page, address="automationexercise.com/contact_us")
    for n in range(4):
        p.acted("scroll", "", "Done", 5)
        last = p.look(page, address="automationexercise.com/contact_us")[1]
        assert ("click [1] 'x-'" in last) == (n < 3)


def test_the_signs_of_a_list_are_named_after_their_row():
    from progress import name_signs, signs_of_rows
    page = [el("TextBox", "Buy milk", 520, 226), el("TextBox", "Call the dentist", 520, 292), el("Icon", "", 466, 226, 40),
            el("Icon", "Refresh", 468, 292, 40), el("Icon", "", 280, 478, 40)]
    names = signs_of_rows(page)
    assert names == {3: "left of 'Buy milk'", 4: "left of 'Call the dentist'"}
    assert name_signs('  [3] Icon at (466,226)\n  [4] Icon "Refresh"', names) == (
        "  [3] Icon at (466,226), left of 'Buy milk'\n  [4] Icon \"Refresh\", left of 'Call the dentist'")
    assert not signs_of_rows([page[0], page[2]])


def test_a_long_list_is_whole_or_says_what_is_missing():
    from scene_text import MAX_ELEMENTS, select_and_format_scene
    def scene(n):
        return {"elements": [{**el("TextLabel", f"cell {i}", 100, 100 + 3 * i), "id": f"e{i}"} for i in range(n)], "regions": [], "groups": []}
    assert "cell 199" in select_and_format_scene(scene(200))[1]
    assert "more things on this screen are not listed" not in select_and_format_scene(scene(200))[1]
    assert "50 more things on this screen are not listed" in select_and_format_scene(scene(MAX_ELEMENTS + 50))[1]


def test_a_box_closed_by_enter_is_closed_and_enter_buys_nothing():
    page = [el("Button", "Cart", 480, 90), el("TextLabel", "Nexus 6", 380, 180), el("Button", "Add to cart", 496, 500, 148, 51)]
    p = Progress("In this practice shop, put the phone Nexus 6 into the cart and open the cart. Report the total.")
    where = {"title": "STORE", "address": "www.demoblaze.com/prod.html"}
    p.look(page, **where)
    p.acted("click", "Add to cart", "Done")
    p.look([*page[:2], el("Button", "www.demoblaze.com Product added", 330, 420, 200, 50)], **where)
    assert not p.check_enter("enter")
    p.acted("key", "enter", "Done")
    assert not p.check_box("click", "", "Cart")
    assert "once more" in p.check_enter("enter") and not p.check_enter("ctrl+home")
    p.acted("type", "2", "Done")
    assert not p.check_enter("enter")


def test_the_same_click_a_third_time_on_the_same_page():
    box = el("Button", "Microsoft New England Research &", 40, 200, 250, 30)
    page = [box, el("Button", "Oxford, Oxfordshire", 40, 240, 250, 30), el("Button", "Go", 40, 280)]
    p = Progress("On OpenStreetMap, get directions by car from Cambridge, England to Oxford, England. Report the distance.")
    for _ in range(2):
        p.look(page, title="OpenStreetMap", address="www.openstreetmap.org/directions")
        assert not p.check_same_click(box)
        p.acted("click", box["label"], "Done", el=box)
    p.look(page, title="OpenStreetMap", address="www.openstreetmap.org/directions")
    assert "type" in p.check_same_click(box) and not p.check_same_click(page[1])
    p.look([*page, *(el("Button", f"new result {i}", 40, 320 + 30 * i) for i in range(5))], title="OpenStreetMap", address="www.openstreetmap.org/directions")
    assert not p.check_same_click(box)


def test_sent_words_are_an_item_and_no_field():
    p = Progress(TODO)
    field, item = el("Button", "What needs to be done?", 464, 214, 552, 67), el("TextBox", "Buy milk", 458, 279, 558, 62)
    p.look([field], title="TodoMVC", address="todo.example.org/x")
    p.sent_words("Buy milk")
    p.took_words(field)
    assert p.wrote_it(item) and p.field_used_before([item, field]) == 2


def test_a_list_of_prices_is_not_jumped_over():
    page = [el("Button", "£20.66", 300, 200, 60), el("Button", "£17.46", 500, 200, 60), el("Button", "£52.15", 700, 200, 60)]
    p = Progress("Find out the cheapest book of the Science category.")
    p.look(page, title="Science", address="books.toscrape.com/science")
    assert "jumps over" in p.check_keys("end") and p.check_keys("end") is None  # said once
    q = Progress("Open the page about shipping.")
    q.look(page, title="Science", address="books.toscrape.com/science")
    assert q.check_keys("end") is None


def test_a_strange_page_is_left_and_the_task_s_own_address_opens_from_there():
    p = Progress("Find out which date is 90 days after 15 February 2025.")
    p.look([el("Button", "Days:", 754, 144, 47)], title="Calculator", address="www.timeanddate.com/date/dateadd.html")
    assert not p.is_away() and not p.goes_back("alt+left") and not p.goes_back("ctrl+w")
    p.look([el("Button", "Accept & Download", 300, 700, 500)], title="Shift", address="app.shift.com/pdf/1")
    assert p.is_away() and all(p.goes_back(k) for k in ("alt+left", "ctrl+w", "Alt + Tab")) and not p.goes_back("win+d")
    assert p.own_address("https://www.timeanddate.com/date/dateadd.html") and not p.own_address("example.com/a")


def test_boxes_filled_by_one_reply_are_counted_one_by_one_and_the_button_is_named():
    p = Progress("This contact form is for practice. Send it with the name Alex Test and the subject Hello.")
    page = [el("TextBox", "Name", 120, 300), el("TextBox", "Subject", 120, 380)]
    p.look(page, address="shop.test/contact_us")
    p.acted("type", "Name", "Done")
    p.acted("type", "Subject", "Done")
    p.acted("scroll", "", "Done", -3)
    p.look([el("TextBox", "Alex Test", 120, 300), el("TextBox", "Hello", 120, 380)], address="shop.test/contact_us")
    assert p.form_unsent()
    p.acted("scroll", "", "Done", -3)
    p.look([el("Button", "Submit", 120, 200), el("TextLabel", "SUBSCRIPTION", 200, 330)], address="shop.test/contact_us")
    assert "[1] 'Submit'" in p.next_line
    p.acted("click", "Submit", "Done")
    p.look([el("Button", "Submit", 120, 200)], address="shop.test/contact_us")
    assert not p.form_unsent() and "Submit" not in (p.next_line or "")


def test_the_box_for_a_file_takes_no_words():
    p = Progress("Send the form with the message This is a test.")
    page = [el("TextBox", "Your Message  Here.", 114, 451), el("TextBox", "No file selected.", 200, 620)]
    p.look(page, address="shop.test/contact_us")
    assert "[1]" in p.check_file_box(page[1])
    assert p.check_file_box(page[0]) is None and p.check_file_box(None) is None


def test_words_that_stood_there_before_are_no_answer_to_a_form():
    p = Progress("This contact form is for practice. Send it with the name Alex Test. Report what the site says afterwards.")
    at = {"address": "shop.test/contact_us"}
    p.look([el("TextBox", "Name", 120, 300), el("TextLabel", "Thank vou", 800, 500)], **at)
    p.acted("type", "Name", "Done")
    p.look([el("TextBox", "Alex Test", 120, 300), el("Button", "Submit", 120, 600), el("TextLabel", "Thank vou", 800, 500)], **at)
    p.acted("click", "Submit", "Done")
    p.look([el("TextLabel", "Thank you", 800, 140), el("TextLabel", "SUBSCRIPTION", 200, 330)], **at)
    assert "scroll up" in p.check_done("The site says: Thank you.") and p.to_top
    p.look([el("TextLabel", "Success! Your details have been submitted successfully.", 300, 300), el("TextLabel", "Thank you", 800, 500)], **at)
    assert "no answer of the site" not in (p.check_done("Success! Your details have been submitted successfully.") or "")


def test_a_result_that_was_typed_at_twice_is_no_field():
    p = Progress("Find out the monthly payment for a home price of 300000 dollars.")
    page = [el("Button", "House Price", 500, 200), el("Button", "$400,000.00", 620, 200), el("Button", "Calculate", 200, 400)]
    for _ in range(2):
        p.look(page, address="calc.test/loan")
        assert p.check_same_typing(page[1]) is None
        p.acted("type", "$400,000.00", "Done")
    p.look(page, address="calc.test/loan")
    assert "ctrl+home" in p.check_same_typing(page[1]) and p.check_same_typing(page[0]) is None
    p.look([*page, el("TextLabel", "Call the dentist", 200, 500)], address="calc.test/loan")
    assert p.check_same_typing(page[1]) is None  # something came of it


def test_an_item_that_is_sold_out_is_reported():
    p = Progress("In this practice tool shop, put 2 Combination Pliers into the cart and open the cart. Report the total.")
    page = [el("Button", "+", 700, 170), el("TextLabel", "Out of stock", 600, 220), el("Button", "Add to cart", 610, 270)]
    p.look(page, title="Combination Pliers - Practice Software Testing", address="shop.test/product/1")
    assert "'Out of stock'" in p.next_line and "done" in p.next_line
    assert not p.sold_out([page[0], page[2]])  # it is there
    p.look(page, title="Bolt Cutters - Practice Software Testing", address="shop.test/product/2")
    assert "Out of stock" not in p.next_line  # another item
    p.look([page[1]], title="Practice Software Testing", address="shop.test/")
    assert "Out of stock" not in p.next_line  # a list


def test_the_box_of_a_message_is_not_swapped_for_a_search_field():
    from progress import is_form_box, search_fields
    page = [el("TextBox", "Email", 120, 300), el("TextLabel", "Your Message  Here.", 120, 450), el("TextBox", "No file selected.", 120, 620),
            el("TextBox", "$3,045.21 $1,096,274.03", 120, 660), el("Icon", "Search", 330, 620), el("Icon", "Search", 330, 300), el("Icon", "Search", 330, 660),
            el("Button", "Search, read, and save Calendars from brands and trusted sources.", 120, 760)]
    assert is_form_box(page[1], page) and not search_fields(page)
    wiki = el("TextBox", "Search Wikipedia", 120, 100)
    wiki["bounds"]["width"] = 300
    assert search_fields([wiki]) == [1]
    p = Progress("Send this contact form with the name Alex Test and the message This is a test.")
    p.look(page, address="shop.test/contact_us")
    assert not p.in_form()
    p.acted("type", "Email", "Done")
    assert p.in_form()


def test_the_empty_box_of_a_message_is_named_though_it_looks_like_a_text():
    p = Progress("Send this contact form with the name Alex Test and the message This is a test. Report what the site says.")
    at = {"address": "shop.test/contact_us"}
    p.look([el("TextBox", "Name", 120, 300), el("TextLabel", "Your Message  Here.", 120, 450)], **at)
    p.acted("type", "Name", "Done")
    p.look([el("TextBox", "Alex Test", 120, 300), el("TextLabel", "Your Message  Here.", 120, 450)], **at)
    assert "[2]" in p.next_line and "box for the message" in p.next_line
    p.acted("type", "Your Message  Here.", "Done")
    p.look([el("TextBox", "Alex Test", 120, 300), el("TextBox", "This is a test.", 120, 450)], **at)
    assert "box for the message" not in p.next_line


def test_scrolling_up_and_down_between_two_places_is_said():
    p = Progress("Fill in the form with the name Alex Test and the education Post Graduate, and submit it.")
    at = {"address": "forms.test/sample"}
    top = [el("TextBox", "Alex Test", 300, 200), el("TextLabel", "Website", 300, 300), el("TextLabel", "Experience", 300, 400)]
    low = [{**el("Radio", "Graduate", 300, 300), "state": {"checked": False}}, {**el("Radio", "Post Graduate", 300, 340), "state": {"checked": False}},
           el("TextLabel", "Comment", 300, 500)]
    p.look(top, **at)
    for n in range(2):
        p.acted("scroll", None, "Done", -3)
        p.look(low, **at)
        assert "third time" not in p.next_line
        p.acted("scroll", None, "Done", 3)
        p.look(top, **at)
    assert "third time" in p.next_line and "'Post Graduate' (further down)" in p.next_line and "'Graduate'" not in p.next_line
    # chosen now: the count starts again, and nothing is called open
    p.acted("scroll", None, "Done", -3)
    p.look(low, **at)
    p.acted("click", "Post Graduate", "Done")
    low = [low[0], {**low[1], "state": {"checked": True}}, low[2]]
    p.look(low, **at)
    for view, way in ((top, 3), (low, -3), (top, 3), (low, -3)):
        p.acted("scroll", None, "Done", way)
        p.look(view, **at)
    assert "third time" in p.next_line and "Not chosen yet" not in p.next_line
