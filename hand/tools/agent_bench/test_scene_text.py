"""Unit tests for scene_text.py."""

from __future__ import annotations

import pathlib
import sys
import unittest

HERE = pathlib.Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

from scene_text import _format_element_line, infer_visual_context, select_and_format_scene


def _el(
    eid: str,
    role: str,
    label: str | None,
    x: float,
    y: float,
    w: float = 100.0,
    h: float = 24.0,
    region: str | None = None,
    group: str | None = None,
    state: dict | None = None,
) -> dict:
    d = {
        "id": eid,
        "role": role,
        "label": label,
        "bounds": {"x": x, "y": y, "width": w, "height": h},
    }
    if region is not None:
        d["region"] = region
    if group is not None:
        d["group"] = group
    if state is not None:
        d["state"] = state
    return d


class SceneTextTests(unittest.TestCase):
    def test_tab_bar_vs_document_body_separation_on_duplicate_label(self) -> None:
        clip = (200, 150, 1300, 800)  # 1100x650 Notepad window
        obs = {
            "frame_width": 1920,
            "frame_height": 1080,
            "regions": [
                {
                    "id": "win1",
                    "kind": "Window",
                    "label": "Notepad",
                    "bounds": {"x": 200, "y": 150, "width": 1100, "height": 650},
                }
            ],
            "groups": [],
            "elements": [
                _el("e1", "Button", "old draft text", 240, 160, 120, 24, region="win1"),
                _el("e2", "Button", "File", 220, 210, 50, 24, region="win1"),
                _el("e3", "TextBox", "old draft text", 220, 320, 800, 400, region="win1"),
            ],
        }
        els, text = select_and_format_scene(obs, clip_rect=clip)
        self.assertEqual([e["id"] for e in els], ["e1", "e2", "e3"])
        self.assertIn("[Top / Tab Bar]", text)
        self.assertIn("[Menu / Toolbar]", text)
        self.assertIn("[Document / Main Area]", text)
        tab_idx = text.index("[Top / Tab Bar]")
        menu_idx = text.index("[Menu / Toolbar]")
        doc_idx = text.index("[Document / Main Area]")
        self.assertLess(tab_idx, menu_idx)
        self.assertLess(menu_idx, doc_idx)
        # Ensure the tab-bar element appears before Menu/Toolbar and the body element after Document/Main Area
        self.assertLess(text.index("[1] Button \"old draft text\""), menu_idx)
        self.assertGreater(text.index("[3] TextBox \"old draft text\""), doc_idx)

    def test_empty_document_body_synthesizes_virtual_textbox(self) -> None:
        clip = (200, 150, 1300, 800)
        obs = {
            "frame_width": 1920,
            "frame_height": 1080,
            "regions": [
                {
                    "id": "win1",
                    "kind": "Window",
                    "label": "Untitled - Notepad",
                    "bounds": {"x": 200, "y": 150, "width": 1100, "height": 650},
                }
            ],
            "groups": [],
            "elements": [
                _el("e1", "Button", "File", 220, 200, 50, 24, region="win1"),
                _el("e2", "TextLabel", "Ln 1, Col 1", 220, 775, 100, 20, region="win1"),
            ],
        }
        els, text = select_and_format_scene(obs, clip_rect=clip)
        synth = [e for e in els if e.get("_synthetic")]
        self.assertEqual(len(synth), 1)
        self.assertIsNone(synth[0]["id"])
        self.assertEqual(synth[0]["role"], "TextBox")
        self.assertEqual(synth[0]["label"], "(document body)")
        self.assertIn('TextBox "(document body)"', text)
        self.assertIn("[Status / Bottom Bar]", text)

    def test_unlabeled_interactive_controls_retained_with_state_tags(self) -> None:
        clip = (0, 0, 800, 600)
        obs = {
            "frame_width": 800,
            "frame_height": 600,
            "regions": [],
            "groups": [],
            "elements": [
                _el("lbl1", "TextLabel", None, 50, 50, 80, 20),  # unlabeled non-interactive -> dropped
                _el(
                    "cb1",
                    "Checkbox",
                    None,
                    50,
                    200,
                    20,
                    20,
                    state={"enabled": True, "checked": True},
                ),
                _el(
                    "tg1",
                    "Toggle",
                    None,
                    50,
                    240,
                    40,
                    20,
                    state={"enabled": False, "checked": False},
                ),
                _el("tb1", "TextBox", None, 50, 280, 400, 200),
            ],
        }
        els, text = select_and_format_scene(obs, clip_rect=clip)
        ids = [e["id"] for e in els]
        self.assertNotIn("lbl1", ids)
        self.assertIn("cb1", ids)
        self.assertIn("tg1", ids)
        self.assertIn("tb1", ids)
        self.assertIn("[checked]", text)
        self.assertIn("[disabled] [unchecked]", text)

    def test_a_chosen_chip_reads_selected_not_checked(self) -> None:
        chip = _el("d18", "Icon", "18", 50, 200, 38, 34, state={"enabled": True, "checked": True})
        self.assertEqual(_format_element_line(3, chip), '[3] Icon "18" [selected]')
        box = _el("cb", "Checkbox", "Desk lamp", 50, 240, 20, 20, state={"enabled": True, "checked": True})
        self.assertIn("[checked]", _format_element_line(4, box))

    def test_step_to_step_structural_diff_for_context_menu(self) -> None:
        clip = (200, 150, 1300, 800)
        prev_obs = {
            "frame_width": 1920,
            "frame_height": 1080,
            "regions": [
                {
                    "id": "win1",
                    "kind": "Window",
                    "label": "Notepad",
                    "bounds": {"x": 200, "y": 150, "width": 1100, "height": 650},
                }
            ],
            "groups": [],
            "elements": [
                _el("doc", "TextBox", "right click me", 220, 300, 800, 400, region="win1"),
            ],
        }
        curr_obs = {
            "frame_width": 1920,
            "frame_height": 1080,
            "regions": [
                {
                    "id": "win1",
                    "kind": "Window",
                    "label": "Notepad",
                    "bounds": {"x": 200, "y": 150, "width": 1100, "height": 650},
                },
                {
                    "id": "dlg1",
                    "kind": "Dialog",
                    "label": None,
                    "bounds": {"x": 350, "y": 320, "width": 180, "height": 140},
                },
            ],
            "groups": [
                {
                    "id": "col1",
                    "kind": "Column",
                    "label": None,
                    "bounds": {"x": 355, "y": 325, "width": 170, "height": 120},
                    "members": ["m1", "m2", "m3"],
                }
            ],
            "elements": [
                _el("doc", "TextBox", "right click me", 220, 300, 800, 400, region="win1"),
                _el("m1", "Button", "Paste", 360, 330, 150, 24, region="dlg1", group="col1"),
                _el("m2", "Button", "Copy", 360, 360, 150, 24, region="dlg1", group="col1"),
                _el("m3", "Button", "Select all", 360, 390, 150, 24, region="dlg1", group="col1"),
            ],
        }
        els, text = select_and_format_scene(curr_obs, prev_obs=prev_obs, clip_rect=clip)
        self.assertIn("Changes since previous step:", text)
        self.assertIn("+ appeared:", text)
        self.assertIn('Button "paste"', text)
        self.assertIn('Button "copy"', text)
        self.assertIn('Button "select all"', text)
        self.assertIn("[Dialog / Popup]", text)
        # Dialog elements should be ordered first
        self.assertEqual([e["id"] for e in els[:3]], ["m1", "m2", "m3"])

        # Same observation -> no element changes
        _, same_text = select_and_format_scene(curr_obs, prev_obs=curr_obs, clip_rect=clip)
        self.assertIn("(no element changes)", same_text)

    def test_visual_context_desktop_ignores_battlenet_icon_as_site(self) -> None:
        obs = {
            "frame_width": 2560,
            "frame_height": 1080,
            "regions": [
                {"id": "sb", "kind": "SystemBar", "label": "taskbar", "bounds": {"x": 0, "y": 1030, "width": 2560, "height": 50}}
            ],
            "elements": [
                _el("i1", "Icon", "Battle.net", 120, 40, 80, 80),
                _el("i2", "Icon", "Recycle Bin", 10, 300, 80, 80),
                _el("s1", "Button", "QSearch", 600, 1038, 120, 30),
            ],
        }
        ctx = infer_visual_context(obs)
        self.assertEqual(ctx["os"], "Windows")
        self.assertEqual(ctx["app"], "Desktop")
        self.assertIsNone(ctx["site"])

    def test_visual_context_win11_notepad_and_dialogs(self) -> None:
        notepad_obs = {
            "frame_width": 2560,
            "frame_height": 1080,
            "regions": [
                {"id": "sb", "kind": "SystemBar", "label": "taskbar", "bounds": {"x": 0, "y": 1030, "width": 2560, "height": 50}}
            ],
            "elements": [
                _el("t1", "TextLabel", "Untitled", 30, 14, 100, 22),
                _el("m1", "Button", "File", 20, 56, 40, 22),
                _el("m2", "Button", "Edit", 70, 56, 40, 22),
                _el("m3", "Button", "View", 120, 56, 40, 22),
            ],
        }
        ctx = infer_visual_context(notepad_obs)
        self.assertEqual(ctx["os"], "Windows")
        self.assertEqual(ctx["app"], "Notepad")

        run_obs = {
            "frame_width": 2560,
            "frame_height": 1080,
            "regions": [],
            "elements": [
                _el("b1", "Button", "OK", 180, 900, 70, 26),
                _el("b2", "Button", "Cancel", 260, 900, 70, 26),
                _el("b3", "Button", "Browse...", 340, 900, 70, 26),
            ],
        }
        self.assertEqual(infer_visual_context(run_obs)["dialog"], "Windows Run")

        err_obs = {
            "frame_width": 2560,
            "frame_height": 1080,
            "regions": [],
            "elements": [
                _el("e1", "TextLabel", "notepad.exe - System Error", 400, 300, 250, 24),
                _el("e2", "Button", "OK", 550, 420, 70, 26),
            ],
        }
        self.assertIn("Error Popup", infer_visual_context(err_obs)["dialog"] or "")


    def test_sentence_label_is_not_cut(self) -> None:
        body = "This is a reminder of your cleaning appointment on Friday, June 8 at 4:00 PM with Dr. Okafor."
        obs = {"elements": [_el("t", "TextLabel", body, 300, 300, w=700)], "regions": [], "groups": []}
        _, text = select_and_format_scene(obs)
        self.assertIn("4:00 PM with Dr. Okafor.", text)

    def test_table_row_stays_whole_across_a_region_edge(self) -> None:
        # The eye's window region covers only the right of the page; a table line straddles it.
        cells = [
            _el("d", "TextLabel", "Dec 29", 326, 305, w=50, h=18, group="tr"),
            _el("m", "TextLabel", "Green Basket Market", 437, 305, w=150, h=18, group="tr"),
            _el("a", "TextLabel", "$37.88", 1000, 305, w=44, h=18, region="win", group="tr"),
            _el("c", "Button", "Groceries", 732, 303, w=80, h=22, region="win", group="tr"),
        ]
        obs = {
            "elements": cells,
            "regions": [{"id": "win", "kind": "Window", "bounds": {"x": 700, "y": 0, "width": 480, "height": 860}}],
            "groups": [{"id": "tr", "kind": "TableRow", "members": ["d", "m", "c", "a"],
                        "bounds": {"x": 326, "y": 303, "width": 718, "height": 22}}],
            "frame_width": 1180, "frame_height": 860,
        }
        _, text = select_and_format_scene(obs)
        lines = [ln.strip() for ln in text.splitlines()]
        i = lines.index("[TableRow]")
        row = [ln.split("] ", 1)[1] for ln in lines[i + 1 : i + 5]]
        self.assertEqual(
            row,
            ['TextLabel "Dec 29"', 'TextLabel "Green Basket Market"', 'Button "Groceries"', 'TextLabel "$37.88"'],
        )

if __name__ == "__main__":
    unittest.main()


def _page(*things):
    return {"frame_width": 1180, "frame_height": 860, "groups": [], "regions": [], "elements": [
        {"id": f"e{i}", "role": role, "label": label, "bounds": {"x": x, "y": y, "width": w, "height": h}}
        for i, (role, label, x, y, w, h) in enumerate(things)]}


def _said(obs):
    return [line for line in select_and_format_scene(obs, by_areas=True)[1].splitlines() if "document body" not in line]


def test_a_menu_at_the_side_is_not_mixed_into_the_list_beside_it():
    menu = [("Button", f"Topic {n}", 40, 200 + 43 * n, 120, 20) for n in range(10)]
    hits = [("Button", f"project-{n}", 400, 215 + 100 * n, 200, 20) for n in range(5)]
    dates = [("TextLabel", f"Oct {n}, 2026", 1000, 215 + 100 * n, 80, 20) for n in range(5)]
    lines = _said(_page(*menu, *hits, *dates))
    left, right = lines.index("  [Area left]"), next(i for i, x in enumerate(lines) if x.startswith("  [Area") and "left" not in x)
    assert all("Topic" in x for x in lines[left + 1:right]) and right - left == 11
    assert "project-0" in lines[right + 1] and "Oct 0" in lines[right + 2]  # a hit and its date stay together


def test_a_table_and_a_form_are_one_area():
    table = [("TextLabel", f"{c}{r}", 60 + 300 * i, 200 + 30 * r, 60, 18) for r in range(12) for i, c in enumerate("abc")]
    assert not [x for x in _said(_page(*table)) if "[Area" in x]


def test_what_lies_in_a_card_is_listed_under_it():
    lines = _said(_page(("Button", "A high-level web framework", 320, 273, 815, 99), ("Button", "Django", 410, 299, 54, 20),
                        ("Button", "An app for 503 pages", 320, 400, 815, 95), ("Button", "django-503", 410, 420, 90, 20)))
    at = {name: next(x for x in lines if name in x) for name in ("framework", "Django", "503 pages", "django-503")}
    assert [len(x) - len(x.lstrip()) for x in at.values()] == [2, 4, 2, 4]


def test_only_a_dimmed_page_is_hidden_behind_its_box():
    obs = _page(("Button", "Search", 40, 200, 90, 20), ("TextLabel", "Product added", 420, 420, 90, 14), ("Button", "OK", 700, 480, 40, 20))
    box = {"id": "dialog@1", "kind": "Dialog", "label": None, "bounds": {"x": 410, "y": 400, "width": 350, "height": 130}}
    for e in obs["elements"][1:]:
        e["region"] = "dialog@1"
    dimmed, plain = (select_and_format_scene({**obs, "regions": [{**box, "dims_page": d}]})[1] for d in (True, False))
    assert '"OK"' in dimmed and '"Search"' not in dimmed and "blocked behind" in dimmed
    assert plain.index('"OK"') < plain.index('"Search"') and "blocked behind" not in plain


def test_a_web_page_has_no_made_up_text_box():
    page, address = ("Button", "Go", 40, 300, 60, 20), ("TextLabel", "www.example.org/form", 260, 58, 200, 16)
    assert "document body" in select_and_format_scene(_page(page))[1]
    assert "document body" not in select_and_format_scene(_page(page, address))[1]
