# Edge-case benchmark notes

`bench/edge/*.html` are synthetic pages built to break the engine. Each target element carries
`data-bench="<query>"`, so `python bench/capture_edge.py` writes exact ground truth to
`bench/labels_edge.json` and screenshots to `test-set/edge_*.png`. Run them with
`bench --labels bench/labels_edge.json`.

Pages:

| Page | What it covers |
|---|---|
| buttons | tiny and huge buttons, icon-only buttons, disabled and ghost buttons, all-caps, emoji, inline links (also at 2x DPI) |
| dark_toolbar | a dark IDE: dense menu bar and toolbar, Save vs Save All, duplicate words |
| forms | placeholders, label above a field, checkboxes, toggles, a slider, radios, a dropdown |
| text | gradient and striped backgrounds, truncated text, italic serif, low contrast, 9 px text, rotated text, script font |
| modal | a dialog over a dimmed page with look-alike buttons behind it, a toast |
| i18n | Chinese, Japanese, Korean, Arabic (RTL), Cyrillic, accented Latin |
| windows | two overlapping desktop windows with ─ ▢ ✕ controls, a calculator keypad, a taskbar |
| mobile | a 3x phone layout: app bar icons, chips, a FAB, a bottom tab bar |

Each iteration fixes the worst failure pattern in the engine generally (no per-case rules), and
keeps the change only if the edge set improves without making the main benchmark worse.

## Baseline (2026-12-01)

Edge: 96 cases, found_ok 53.1%, WRONG 7.3%, abstain 39.6% (`results/edge_baseline.json`).
Main: 57 cases, found_ok 75.4%, WRONG 3.5%.

Failure patterns, largest first:

1. **Icon-only controls get no name** (about 19 cases): gear, trash, magnifier, hamburger,
   heart, a modal's ✕, window ─ ▢ ✕, bell, a FAB's +. The detector finds all of them; the
   name is what's missing.
2. **Queries that name the role or action** (about 8): "Home tab", "Dark mode toggle",
   "Volume slider", "Open menu", "Close dialog". The label is just "Home" or "Menu", and the
   matcher scores a label that covers only part of the query low (on purpose, so "WIKIPEDIA"
   doesn't match "Search Wikipedia").
3. **Menu and toolbar words merged into one OCR line** (about 7): "File EditView
   NavigateCodeRefactor", "Build Run ToolsHelp". These cause most of the WRONG answers.
4. **Non-Latin text** (5): the recognizer is English-only. Needs a multilingual model.
5. Window controls are not named on either window, and only one trio per screen can be.

## Iteration 1: icon glyph extraction (kept)

Edge 53.1% → **54.2%** (WRONG 7.3% → 7.3%). Main 75.4% → **77.2%** (WRONG 3.5% → 3.5%).

Causes found with `cargo run --release -p sight-server --example icon_debug`:

- **Thin strokes vanished.** The glyph grid took one sample pixel per cell, so 1-2 px strokes
  (outline icons, ─ ▢ ✕) fell between samples. Each cell now takes the strongest pixel in its
  block.
- **ClearType looked like a logo.** Colored edge pixels on gray glyphs counted as 3+ hues, so
  the glyph was rejected as a multicolor app logo. A hue now has to cover 3% of the crop.
- **Glyphs on filled buttons.** A FAB or calculator key made the whole fill count as ink
  against the page. When the ink looks like a solid fill, contrast is also measured against the
  button's own fill color.
- **OCR beat the classifier.** OCR reads glyphs as letters ("X" for ✕, "I" for ☰, "C" for
  refresh), and the classifier only ran on icons with no text. Now 1-2 characters inside an
  icon's own box (no caption outside it) let the classifier decide.

Gained: `edge-buttons-hidpi-menu`, `phone-share`, `web-wikipedia-portal-search-button`.
Lost: `web-python-org-search-field` (OK → abstain): its magnifier is now named "Search" too,
so two "Search" candidates compete. The right one is still ranked first.

Checkbox detection's border threshold went from 0.65 to 0.55: a 2 px frame measures about 0.57
with block sampling, and the empty-center test is what tells a checkbox from other icons.

Still open from pattern 1: the gear, trash and magnifier at 36 px score below the 0.76 cutoff
(their outline style differs from the built-in prototypes), the bell is misread as Home, and
the window glyphs score low because the crop includes the title bar's border line.

## Iteration 2: role and action words in queries (kept)

Edge 54.2% → **58.3%** (WRONG 7.3% → 7.3%). Main unchanged at 77.2% (WRONG 3.5%).

- The matcher (`fuzzy_match_score`) now also scores a query without words that describe the
  action or the kind of control ("open", "click", "tap", "button", "tab", "toggle", "dialog",
  "slider" and so on), at 0.95 of that score so a label that has the words still wins. "Open
  menu", "Close dialog", "Search tab" and "Profile tab" now match "Menu", "Close", "Search" and
  "Profile". Content words still count: "WIKIPEDIA" still doesn't match "Search Wikipedia".
- A query naming a control whose label sits beside it (toggle, switch, checkbox, slider, field,
  input, dropdown) trusts a match that isn't that kind of control less (x0.75), so the engine
  abstains instead of pointing at the label.

Gained: `edge-modal-close-dialog`, `edge-mobile-open-menu`, `edge-mobile-search-tab`,
`edge-mobile-profile-tab`. `edge-forms-notifications-toggle` went WRONG → abstain, and
`edge-forms-remember-me-checkbox` went abstain → WRONG (one detector box covers the checkbox
and its text, and its center lands on the text).

Tried and dropped: answering with the control beside the matched label. The detector's boxes
around form labels are too coarse ("Dark mode" sat in a 319x162 box spanning several rows), so
"beside" picked the wrong neighbor ("Monthly" for "Dark mode toggle") and WRONG rose to 10.4%.
That needs a label-to-control pairing at fusion time, from OCR text boxes rather than detector
boxes.
