"""Tests for progress.py: python -m pytest hand/tools/sight_agent/test_progress.py"""
from progress import Progress, label_changes, task_words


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
