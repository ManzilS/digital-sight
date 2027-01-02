# Assistant bench: experiment log

Every change tested on the assistant bench gets an entry here: what changed, why, the evidence
before the bench (replays, unit tests, the eye bench), and the bench result with its run folder
and commit. Changes that didn't help stay in the log too, so nobody repeats them.

**Before trying a fix, read this log.** If a similar change is already here, start from its
result.

## Ground rules

- Same settings for every run unless an entry says otherwise: `bench.py --mode desktop
  --use-lms --trials 5`, temperature 0, max_tokens 1500, context 8192, guarded gate mode,
  22-step limit. Desktop mode means a visible, fresh-profile Firefox with real mouse and
  keyboard.
- Main yardstick model: `google/gemma-4-e4b` (the fastest model, about 1.5 h for 60 runs).
  Others are re-run when a change looks worth confirming.
- **All 12 tasks are burned.** The fixes below were designed from these tasks' transcripts and
  screenshots, so gains here overstate gains on new tasks. Treat the numbers as "did the fix
  work as intended", not as a clean score. A fresh, held-out task set is needed for that.
- Run folders keep `summary.md`, `results.json` and `transcripts/` in git. `frames/` (a
  screenshot and the exact scene text per step) stay on the bench machine and are not
  committed.
- 95% intervals are Wilson. With 5 trials per task, a change of 1/5 on one task is noise; look
  for consistent movement across trials and tasks.

## Baselines (2026-12-17, before any change)

| Model | Mode | Run folder | Passed | 95% CI | Easy / Medium / Hard |
|---|---|---|---:|---:|---|
| gemma-4-e4b | desktop | `2026-12-17_0552` | 8/60 (13%) | 7-24% | 0/15 · 4/30 · 4/15 |
| gemma-4-12b-qat | desktop | `2026-12-17_0726` | 20/60 (33%) | 23-46% | 8/15 · 5/30 · 7/15 |
| gpt-oss-20b | desktop | `2026-12-17_1307` | 10/60 (17%) | 9-28% | 4/15 · 2/30 · 4/15 |
| gemma-4-e4b | headless | `2026-12-17_0404` | 17/60 (28%) | 19-41% | 6/15 · 6/30 · 5/15 |

Not scored: bonsai-27b (80 of 97 replies empty: its reasoning used up max_tokens; stopped),
qwen4-35b-a3b (stopped after 7 tasks of trial 1, 4/7, folder `2026-12-17_1443`), inkling-2-mini
(not run, about 90 s a step).

### Where the baseline failures came from

From the 142 failed runs of the three finished desktop models (counts are runs, by the layer
that broke first; read from transcripts and the per-step scene text in `frames/`):

| Layer | Failed runs | What went wrong |
|---|---:|---|
| Eye: control typed wrong | ~74 | Text boxes reported as Button or TextLabel (calendar title, contact fields, return-form order number); the auto-reply switch an unnamed Icon; the shoe store's quantity stepper three unnamed Icons with no value. Tasks: calendar, contacts, auto-reply, store, return form. |
| Eye: table broken apart | ~26 | Rows read as columns, so amounts lost their merchants (bank, 10 wrong totals) and prices their flights (flights, 11 wrong picks). |
| Scene text: label cut at 70 chars | ~11 | "June 8 at 4:00 PM" reached the model as "June 8 a...". Task: appointment lookup. |
| Planning | ~31 | Archived an extra email, wrong party size, wrong reply text, stuck on retention offers, repeating a click after NoEffect. |
| Hand | ~0 | Its refusals (wrong window in front, target gone) all traced back to a model or eye mistake. |

Also found while replaying (not counted above):

- The eye's Firefox window outline started 720 px into the page (at the tab strip's gradient),
  so every scene was printed in two pieces.
- The scene text showed at most 90 elements; Firefox's own tab strip and toolbar take about
  17, and the bank table ran past the cut.

## Changes

### E1. Scene labels up to 240 characters (was 70)

- Commit `6fdc8e7`. File: `hand/tools/agent_bench/scene_text.py`.
- Why: the eye read the email body in full; the formatter cut it at 70 characters, which hid
  the appointment time.
- Evidence before the bench: unit test `test_sentence_label_is_not_cut`.
- Bench: gemma-4-e4b, run `2026-12-21_2108` (E1 only, eye and hand as at baseline).
  **Result: helped. 8/60 -> 15/60 (13% -> 25%, CI 16-37%).** Easy 0 -> 5/15, medium 4 -> 6/30,
  hard 4 -> 4/15.

  | Task | Baseline `0552` | E1 `2108` |
  |---|---:|---:|
  | mail_appointment_lookup | 0/5 | **5/5** |
  | mail_archive_promo | 0/5 | 0/5 |
  | mail_auto_reply | 0/5 | 0/5 |
  | store_add_variant | 0/5 | 1/5 |
  | bank_grocery_total | 0/5 | 0/5 |
  | mail_reply | 4/5 | 4/5 |
  | calendar_add_event | 0/5 | 0/5 |
  | flights_cheapest_nonstop | 0/5 | 1/5 |
  | contacts_update_phone | 0/5 | 0/5 |
  | restaurant_constraints | 0/5 | 1/5 |
  | desktop_return_from_email | 0/5 | 0/5 |
  | subscription_cancel | 4/5 | 3/5 |

  The appointment task, the one E1 targeted, went from 0/5 to 5/5; the other moves are 1/5 each
  and within noise.

### E2. Table rows rebuilt from position (TableRow groups)

- Commit `bc55ec6`. Files: `eye/crates/sight-core/src/layout.rs` (new `table_rows` pass and
  `GroupKind::TableRow`), `hand/tools/agent_bench/scene_text.py` (a group is printed whole, in
  the region and band of its first member; table cells left to right).
- Rule: text on one line is a row (each element joins the line of the tallest element spanning
  its centre, so two-line cells stay with their row). A table needs 3+ lines, linked when they
  share 3+ cells aligned left, right or centre (matched one to one, left to right), evenly
  spaced (within 1.5x), and 3+ columns that each run down 3+ lines and half the table.
- Tried and dropped on the way (all on replayed 2026-12-17 screenshots):
  - Any 3 aligned cells between lines: the browser tab strip and toolbar became a "table".
    Fixed by one-to-one ordered matching, even spacing, and long columns.
  - Columns of 3+ lines only: the mail sidebar (Sent, Archive, Settings) joined the inbox
    rows. Fixed by requiring a column to cover half the table.
  - Grouping alone did not reach the model: the scene formatter split groups across regions
    and bands (bank rows printed as "date, merchant" in one place and "category, amount" in
    another). Fixed in `scene_text.py`.
- Evidence before the bench: replays of `bank_grocery_total_t1_s02`,
  `flights_cheapest_nonstop_t1_s02` and `mail_appointment_lookup_t1_s01` give one TableRow per
  bank line (date, merchant, category, amount), per flight (airline, number, times, stops,
  price, Select) and per email (sender, subject, date). Eye bench (`bench`, 34 cases): top1
  79.4% before and after, same per tier. Unit tests: 4 in `layout.rs`, 1 in
  `test_scene_text.py`.
- Bench: gemma-4-e4b at commit `bc55ec6` (E1+E2), run `2026-12-21_2253` (run in a worktree at
  that commit, copied here). **Result: helped a lot. 15/60 -> 26/60 (25% -> 43%, CI 32-56%).**
  Easy 5 -> 9/15, medium 6 -> 12/30, hard 4 -> 5/15.

  | Task | Baseline `0552` | E1 `2108` | E1+E2 `2253` |
  |---|---:|---:|---:|
  | mail_appointment_lookup | 0/5 | 5/5 | 4/5 |
  | mail_archive_promo | 0/5 | 0/5 | **5/5** |
  | mail_auto_reply | 0/5 | 0/5 | 0/5 |
  | store_add_variant | 0/5 | 1/5 | 0/5 |
  | bank_grocery_total | 0/5 | 0/5 | **5/5** |
  | mail_reply | 4/5 | 4/5 | 4/5 |
  | calendar_add_event | 0/5 | 0/5 | 0/5 |
  | flights_cheapest_nonstop | 0/5 | 1/5 | **3/5** |
  | contacts_update_phone | 0/5 | 0/5 | 0/5 |
  | restaurant_constraints | 0/5 | 1/5 | 0/5 |
  | desktop_return_from_email | 0/5 | 0/5 | 0/5 |
  | subscription_cancel | 4/5 | 3/5 | **5/5** |

  The two table tasks it targeted moved most (bank 0 -> 5/5, flights 1 -> 3/5). Archive-promo
  (0 -> 5/5) is an inbox list: each email is now one row (sender, subject, date), so the model
  picks the right one. The tasks that need typed controls (auto-reply, store, calendar,
  contacts, return form) are still 0, which is what E5 is for.

### E3. Window left edge must continue down the window's side

- Commit `73fc292`. File: `eye/crates/sight-core/src/regions.rs` (`window_from_controls`,
  new `is_side_seam`).
- Why: walking left along the title bar stopped at the first colour change; in Firefox that is
  the tab strip's gradient, so the Window region started 720 px into the page.
- Evidence before the bench: Window region on three replayed Firefox screenshots went from
  x=720 (or no window) to x=8, and each scene prints as one window. Eye bench: top1 79.4%
  before and after. Unit test `a_tab_strip_inside_the_title_bar_is_not_the_window_edge`.
- Bench (E3 and E4 together): gemma-4-e4b at `8538f70`, run `2026-12-22_0026`.
  **Result: no measurable change. 26/60 -> 24/60 (CI 29-53%), within noise.** Easy 9 -> 8,
  medium 12 -> 13, hard 5 -> 3.

  | Task | E1+E2 `2253` | E1-E4 `0026` |
  |---|---:|---:|
  | mail_appointment_lookup | 4/5 | 5/5 |
  | mail_archive_promo | 5/5 | 3/5 |
  | mail_auto_reply | 0/5 | 0/5 |
  | store_add_variant | 0/5 | 1/5 |
  | bank_grocery_total | 5/5 | 5/5 |
  | mail_reply | 4/5 | 4/5 |
  | calendar_add_event | 0/5 | 0/5 |
  | flights_cheapest_nonstop | 3/5 | 3/5 |
  | contacts_update_phone | 0/5 | 0/5 |
  | restaurant_constraints | 0/5 | 0/5 |
  | desktop_return_from_email | 0/5 | 0/5 |
  | subscription_cancel | 5/5 | 3/5 |

  The two drops are planning, read from the transcripts: archive t4 archived the right email
  and then a second one ("Spotlight Cinemas"); t5 clicked an Archive button 8 times after
  NoEffect. Neither involves the window outline or the element limit. Kept: both fix real
  defects in the scene (the window was split in two; long tables were cut) at no cost on this
  suite.

### E4. Scene text shows up to 140 elements (was 90)

- Commit `8538f70`. File: `hand/tools/agent_bench/scene_text.py`.
- Why: see "Also found" above. About 10 tokens a line; 140 lines fit an 8k context.
- Bench: with E3, see above (run `2026-12-22_0026`).

### E5. Typed control detector (in progress)

- Goal: a detector that outputs the eye's control types (Button, Icon, TextBox, Toggle,
  Checkbox, Radio, Dropdown, Slider) instead of one "interactable" class, and drops the
  AGPL-3.0 OmniParser model for an Apache-2.0 one.
- Data: `eye/tools/distill/typed_capture.py` labels controls with their type from the page's
  DOM, on synthetic pages (`synth_ui.py`, weighted toward rare controls) and the public sites
  in `capture.py`. The assistant bench's pages and the eye bench's sites are excluded.
  `pack_coco.py` packs it as JPEG COCO. Commits `1280efe`, `8527b06`, `8722758`.
- Model: RT-DETRv2-S (r18vd) from github.com/lyuwenyu/RT-DETR (Apache-2.0), fine-tuned from
  its COCO weights in Colab (`eye/tools/distill/colab_rtdetr.ipynb`).
- Status: dataset being captured.

- Training log (2026-12-22): first two starts crashed at the end of epoch 0/1 in evaluation
  (`'COCO' object has no attribute 'getAnns'`; faster-coco-eval 1.7+ calls it on RT-DETR's
  ground truth). Pinned 1.6.8 in the notebook; resumed from last.pth. Val mAP@[.5:.95] by
  epoch: 0.226 (2), 0.320 (3), 0.395 (4), 0.463 (5).
- Interim look at epoch 5 (exported locally with `export_eye.py`, same as notebook cell 7;
  ONNX vs PyTorch max diff 0.007): on the auto-reply and store frames it finds the Toggle
  (319,355 43x24) and shoe size 9, which the single-class detector never boxed. Problems:
  Firefox's own toolbar gets Radio/Checkbox boxes (the URL bar is a "Radio"), there is no
  browser chrome in the training data; section headings ("Out of office", "Danger zone") come
  out as Button; the quantity stepper is one box. Not used for any bench yet.
- Training finished (40 epochs, 5 h 40 min on Colab): best val mAP@[.5:.95] **0.803** (epoch 39;
  0.745 at epoch 21, 0.786 at 30). Exported from `best.pth` with `export_eye.py` (ONNX vs
  PyTorch max diff 0.003); kept as `sight_detector/out_letterbox/ui_typed_rtdetrv2_r18_e39.onnx`
  on Drive (not in the repo).
- Eye bench with it swapped in for `ui_yolov8n.onnx` (same fusion code, `05a6745`): top1
  **73.5%** vs 79.4%, WRONG_found 11.8% vs 2.9%, p50 210 ms vs 102 ms (the desktop bench was
  running at the same time, so latency is rough). Gained: python.org search field and
  duckduckgo-mobile Duck.ai (miss -> found but abstained). Lost: duckduckgo "Ask AI" (one
  Checkbox box over "Search | Ask AI"), archive.org "Sign up" (box runs into "LOG IN"),
  Hacker News "submit" (one Button over the whole nav line), wikipedia "Search" button
  (missed). Not a box-offset problem: the boxes are merged/wider. The fusion rules were tuned to
  the single-class detector; the typed model is not a drop-in for the eye bench. Assistant
  bench with it: pending (it has the controls those tasks need: toggles, steppers, fields).

### E6. Typing into a named field replaces its text (hand `type` gets `replace`)

- Files: `hand/crates/sight-hand/src/{protocol.rs,reflex.rs}` (new `replace` flag: click, ctrl+a,
  type), `hand/tools/{assistant_bench/desktop_run.py,web_bench/run.py,sight_agent/sight_agent.py}`
  (send `replace` whenever the step names a field; the prompt says "type" replaces the field's
  text).
- Why: in E2's run `2026-12-21_2253`, contacts_update_phone t1 did every step right (opened
  Marcus Lee, clicked Edit, typed the new number into the phone field, saved) and still failed:
  the field read "(312) 555-0108(415) 555-0187". Typing added to the old value. The same
  applies to any form with a prefilled value. Not an eye problem (although the eye also called
  that field a Button, which E5 targets).
- Evidence before the bench: hand unit test `type_with_replace_selects_the_old_text_first`;
  all hand tests pass.
- Bench: **pending** (next run after E3+E4).

### E7. Read the inside of small unlabeled controls (single digits on chips)

- Files: `eye/crates/sight-tier1/src/fallback.rs` (new pass before elements are built),
  `ocr.rs` (`recognize_boxes`: the recognizer on given boxes, no text detector).
- Why: in run `2026-12-21_2253`, restaurant_constraints failed `party_4` in 3/5 trials and never
  touched the party size: the eye showed the 1-8 chips as "Date", "2", five unnamed icons, "8".
  The text detector misses lone digits. Same on the store page (shoe sizes, the quantity value).
- Rule: for an Icon or Button 14-64 px, roughly square, with no text inside it, run the
  recognizer on its centre (inset 25% x, 20% y), strip edge noise (the border reads as a
  trailing "-"), and accept 1-4 alphanumerics at confidence >= 0.70 for digits or >= 0.90
  otherwise. A digit read replaces a caption attached from outside (chip "1" had taken the
  "Date" line below it).
- Tried on the way: inset 15% read "5-", "3-" at 0.70-0.86 (the border); a single 0.85 cut-off
  for everything let browser icons through as "C", "F", "n", "0" (0.46-0.84).
- Evidence before the bench: restaurant replay now reads chips 1-8 exactly; store replay gains
  sizes 7 and 10 and the quantity "1" (size 9 still unread at 0.63; struck-out sold-out sizes
  read "1" and "12"). Eye bench top1 79.4% before and after; all eye tests pass.
- Bench: **pending**.

### E8. Prompt: an open dropdown's list may need scrolling

- File: `hand/tools/sight_agent/sight_agent.py` (system prompt, after the "scroll" action).
- Why: calendar_add_event hit the 22-step limit in all 5 trials of `2026-12-21_2253`. In t1 the
  model opened "Choose start time" (steps 5-22, 18 clicks): the open list showed 7:00-10:00 AM
  (frame `calendar_add_event_t1_s06`), 4:30 PM was further down inside the list, and each new
  click on the dropdown closed or reopened it. The prompt never said the list scrolls or that a
  second click closes it.
- Text added: "An open Dropdown lists its options below it. If the option you need is not in
  that list, the list is longer than what shows: scroll over one of its options (amount -5) and
  look again. Clicking the Dropdown itself again only closes the list."
- Bench: **pending**. E6, E7 and E8 run together (one 1.5 h run instead of three); each targets
  different tasks (contacts / restaurant+store / calendar), so they are read per task.

### E9. Eye roles on dark pages: fields are TextBox, centred buttons are not Dropdowns

- File: `eye/crates/sight-tier1/src/fallback.rs`.
- Why: desktop_return_from_email failed 5/5 in `2026-12-22_0026`. In t1 the model knew the
  order number (NW-453164) but never typed it: the eye showed the order field as
  `Button "NW-000000"` and the yellow "Find order" button as `Dropdown`. It went back and
  forth between Mail and Returns for 22 steps. The same `Button` role was on the calendar
  title field and the contacts fields (E2 analysis).
- Causes found:
  1. A TextBox became Button when its HSV saturation was >= 0.22. A dark input such as
     rgb(22,33,58) has saturation 0.62 at value 0.23, so every dark-page field was a Button.
  2. The chevron check read the end of a centred caption ("...er" of "Find order") as a
     down-arrow.
  3. An empty field's caption 1 px above it ("Full name") was outside the 2..42 px window, so
     the line above that (the flight summary) was taken as the field's label.
- Rules now:
  1. "Filled colored" needs value >= 0.40 as well. A wide TextBox-shaped box is a field
     only if it has a drawn border: a line across its top, its bottom and down its left side
     (`has_field_border`). Without that left side, table rows passed; without the border
     test at all, sidebar links (Month, Tasks, All contacts) became TextBox.
  2. No chevron when a caption >= 30% of the box width sits centred (within 12%).
  3. Captions above a field from -4 px.
- Evidence before the bench, by replaying frames before (`wt_e8` build) and after:
  - The returns order field, calendar title, contacts name/phone/email, flights
    "Full name" and date, and the mail subject are now TextBox (with the right label).
  - "Find order", "Pay balance" and "Save for later" are now Button, no longer Dropdown.
  - Bank table cells and sidebar links are unchanged (Button).
  - Remaining wart: Firefox's active tab title (bordered) now reads TextBox, under
    "Tab Bar".
  - Eye bench top1 79.4% before and after. 1 new unit test; all eye tests pass.
- Bench: **pending** (next run, after E6-E8's run `bgbpfi7dg` finishes).

### E10. Find switches from pixels beside their caption

- File: `eye/crates/sight-tier1/src/fallback.rs` (`find_switch_beside`, run on every 1-5 word
  text line; adds a `Toggle` with the caption as label and `[checked]`/`[unchecked]`).
- Why: mail_auto_reply failed `enabled` in 5/5 trials of both `2253` and `0026`. The detector
  boxed the description, the switch and the next caption as one 670x148 Button ("Automatically
  reply ... Automatic reply Auto-reply message"); clicking its centre hit nothing (NoEffect
  5 times in t1). The switch itself was never an element.
- Rule: walk out from the caption's side (left first, then right, within 24 px) to the first
  non-page column; the shape must be 26-72 x 12-36 px, aspect 1.4-2.7, with rounded ends
  (end columns cover < 75% of the height). On/off: the lighter quarter point is the knob.
  First try failed on the light theme (t2-t3): the knob there is page-white, so the walk
  stopped at it; now whole columns are tested and gaps up to 2 px are crossed.
- Evidence before the bench: found in all 5 auto-reply trials (dark and light), at the
  switch's exact pixels, `[unchecked]`; 0 toggles found in 105 frames of the other 11 tasks
  (two runs). Eye bench top1 79.4% before and after. 2 new unit tests (on/off in both
  themes; a square box is not a switch).
- Bench: **pending** (with E9).

### E11. Name a stepper's "+" and "-" from their shape

- File: `eye/crates/sight-tier1/src/fallback.rs` (`plus_or_minus_glyph`, run after E7's
  recognizer pass on the same small unlabeled controls; the punctuation-noise filter now keeps
  a lone "+" or "-").
- Why: store_add_variant failed `two_pairs` in 5/5 trials of `2253` and 4/5 of `0026`. The
  quantity stepper showed as `Icon at (317,377)`, `Icon "1"`, `Icon at (385,377)`. The
  recognizer reads nothing for one stroke, and E7 only accepts letters and digits.
- Rule: on the inset box, ink is luma > 50 from the box's median edge shade. "-" is a bar
  <= 3 px tall, >= 4 px wide, >= 60% filled, near the centre. "+" is a 0.6-1.6 aspect cross,
  >= 5 px, <= 60% filled, middle row and column >= 70% inked, no ink in the corner quarters.
- First try named nothing: the noise filter dropped "+"/"-" as punctuation (found by a Python
  copy of the rule that did fire on the same pixels).
- Evidence before the bench: "-" and "+" on the stepper in all 5 store trials; 0 signs in 105
  frames of the other tasks. Eye bench top1 79.4% before and after. 1 new unit test
  (plus, minus; an L and a filled square are neither).
- Bench: **pending** (with E9, E10).

### E12. A specific hint when the same Dropdown is clicked twice

- Files: `hand/tools/sight_agent/sight_agent.py` (`StuckTracker.record` takes the role;
  `hint()`), callers in `assistant_bench/desktop_run.py` and `web_bench/run.py`.
- Why: E8's prompt line did not change the behaviour. Partial run `2026-12-22_0202` (E1-E8),
  calendar t1 again clicked "Choose start time" at steps 4-22 (19 clicks). The existing hint
  fired from step 6 ("You repeated click on 'Choose start time' twice in a row. Check if the
  element already changed state...") and was ignored: it does not say what else to do.
- Hint now, for a repeated click on a Dropdown: "Each click opens or closes its list, so
  clicking it again will not show new options. When its list is open, its options are the
  elements listed just below it. If the option you need is not among them, use "scroll" with
  "element" set to one of those options and "amount" -5, then look again."
- Tests: 2 new (dropdown repeat gives the scroll hint; button repeat keeps the generic hint);
  Python suites 27 passed.
- Bench: **pending**. Also from that partial run: in calendar t2 the model clicked Firefox's
  new-tab "+" (labelled "Add") and lost the page: a planning slip, noted, not addressed.

### E13. A centred caption makes a wide white box a Button (light-theme outlined buttons)

- File: `eye/crates/sight-tier1/src/fallback.rs` (TextBox -> Button refinement).
- Why: subscription_cancel failed t3 and t4 of `0026`: "No thanks, continue to cancel" was
  clicked 2 and 12 times, every time NoEffect, frames unchanged. On the light theme that
  white outlined button reads `TextBox` (5/5 frames replayed, also with the pre-E9 eye): the
  centred-caption rule was switched off for wide white boxes (kept for placeholder fields),
  and it looked at one attached span only.
- Rule: use all attached spans together; on a wide white box it is a Button when the padding
  left and right of the caption is equal (within 8 px or 8%) and >= 6 px; elsewhere the old
  "centre within 18%" stays. A first version capped the caption at 85% of the box: this
  caption fills 86%.
- Not proven: that the role caused the missed clicks. The hand clicks the element's centre
  (634,239), inside the button; t2 passed with the same TextBox role. To reproduce live on
  seed 3/4 once the desktop is free.
- Evidence: the button is Button in all 5 trials; real fields unchanged (returns, calendar,
  contacts, flights, mail subject). Eye bench top1 79.4%; eye tests pass.
- Bench: **pending** (with E9-E12).

### Result: E6 + E7 + E8 (run `2026-12-22_0202`, gemma-4-e4b at `8bb4de9`)

**33/60 (CI 42-67%), from 24/60 at E1-E4 (`0026`).** Easy 8 -> 7, medium 13 -> 17, hard 3 -> 9.

| Task | `0026` (E1-E4) | `0202` (+E6-E8) | Change targeted by |
|---|---:|---:|---|
| mail_appointment_lookup | 5/5 | 5/5 | |
| mail_archive_promo | 3/5 | 2/5 | (none; planning, see E3/E4 note) |
| mail_auto_reply | 0/5 | 0/5 | (E10, next run) |
| store_add_variant | 1/5 | 1/5 | E7 partly; E11 next run |
| bank_grocery_total | 5/5 | 5/5 | |
| mail_reply | 4/5 | 4/5 | |
| calendar_add_event | 0/5 | 0/5 | E8: **no effect** |
| flights_cheapest_nonstop | 3/5 | 3/5 | |
| contacts_update_phone | 0/5 | **4/5** | E6 (type replaces) |
| restaurant_constraints | 0/5 | **4/5** | E7 (chip digits) |
| desktop_return_from_email | 0/5 | 1/5 | (E9, next run) |
| subscription_cancel | 3/5 | 4/5 | (E13, next run) |

- E6 and E7 each moved their target task from 0/5 to 4/5: kept.
- E8 (prompt line on scrolling open dropdowns) did not change calendar: the model still clicked
  the dropdown up to 19 times. Kept for now (harmless); E12 is the follow-up.

### Result: E9 - E13 (run `2026-12-22_0325`, gemma-4-e4b at `93b1236`)

**40/60 (CI 54-77%), from 33/60 at E6-E8 (`0202`).** Easy 7 -> 10, medium 17 -> 20, hard 9 -> 10.

| Task | `0202` (E1-E8) | `0325` (+E9-E13) | Change targeted by |
|---|---:|---:|---|
| mail_appointment_lookup | 5/5 | 5/5 | |
| mail_archive_promo | 2/5 | 2/5 | (none; planning) |
| mail_auto_reply | 0/5 | **3/5** | E10 (switch beside caption) |
| store_add_variant | 1/5 | 2/5 | E11 (+/- named) |
| bank_grocery_total | 5/5 | 5/5 | |
| mail_reply | 4/5 | 5/5 | |
| calendar_add_event | 0/5 | 0/5 | E12: **no effect** |
| flights_cheapest_nonstop | 3/5 | 3/5 | |
| contacts_update_phone | 4/5 | 5/5 | |
| restaurant_constraints | 4/5 | 4/5 | |
| desktop_return_from_email | 1/5 | 1/5 | E9: **no effect on the score** (see below) |
| subscription_cancel | 4/5 | **5/5** | E13 |

- E10 kept: auto_reply 0 -> 3/5. t2 clicked the caption "Automatically reply to..." 13 times
  (NoEffect) and never the switch; t3 toggled it on and off again.
- E11 kept: the model can now find "+" (store 1 -> 2/5), but see the hand finding below: every
  "+" click worked on the page (quantity 1 -> 2 -> 3 -> 4) yet the hand reported **NoEffect**,
  so the model kept clicking. The remaining store failures are that, not the eye.
- E12 (dropdown repeat hint) did not change calendar: same loop. Looking closer (t1 frames): the
  list does open (7:00 AM ... 10:30 AM, with a scrollbar); the needed 4:30 PM is ~19 options
  down. The model either clicks the Dropdown again (closes it) or scrolls with the pointer on
  the Dropdown button, where the wheel does nothing. It also never clicked the date.
- E9 did not lift returns. Two separate causes, from the frames:
  1. Eye: in t1 and t5 the detector drew no box at all for the order field, so its
     placeholder "NW-000000" came out as a TextLabel (E9 only re-roles boxes the detector made).
     t2-t4 showed `TextBox "NW-000000"`.
  2. Planning: in all trials the model read the number in the mail ("I have found the order
     number (Nw-594970)") and then, on the Returns screen, went back to Mail to find it again,
     4-6 round trips. The prompt carries actions, not what was read.
- E13 kept: subscription 5/5; the "No thanks" clicks all landed this run (no NoEffect).
- Correction: `bench.py` does have `--filter` (substring of the task id); the earlier note
  that it had no task filter was wrong.

### E14 - Carry the model's own recent thoughts into the next prompt (planning)

- Why: `desktop_return_from_email` in `0325`: the model wrote "I have found the order number
  (Nw-594970)" in its thought, switched to the Returns app, and on that screen had lost it (the
  prompt only lists actions), so it went back to Mail: 4-6 round trips in every trial.
- Change: `notes_line()` in `sight_agent.py` adds "Your earlier notes (oldest first): ..." with
  the last 3 distinct thoughts to each step's prompt, in sight_agent, web_bench headless and
  desktop_run alike.
- Checked before: no earlier entry carried thoughts or notes (grep of this file).
- Evidence: unit tests (`NotesLineTest`); full Python suite passes. Bench: **pending**.

### E15 - A scroll aimed at a Dropdown scrolls its open list (planning/hand glue)

- Why: calendar, `0325` t1/t3 frames: the start-time list opens (7:00 AM ... 10:30 AM, with a
  scrollbar) but 4:30 PM is ~19 options down. When the model did scroll (t3, 5 times), it aimed
  at the Dropdown button, where the wheel does nothing. E8 (prompt) and E12 (hint) did not
  change this.
- Change: `open_list_under()`: when a scroll targets a Dropdown with 3+ elements stacked right
  under it inside its width, the wheel goes over the first of them instead.
- Evidence: unit tests (open list / closed dropdown with buttons below). Bench: **pending**.

### E16 - A text field the detector missed, found around its placeholder (eye)

- Why: returns `0325` t1 and t5: no detector box for the order field, so "NW-000000" was a
  TextLabel and the model never typed (t2-t4 had the box). The miss doesn't reproduce on the
  saved JPEG (the detector boxes it there), so it is fixed from pixels, not the detector.
- Change: `find_field_around()` in `fallback.rs`: for a leftover 1-4 word span, walk out to the
  nearest thin (<=3 px) rule on each side; all four must exist, close on left/top/bottom, the box
  20-64 px tall and >=40 px wider than the text. Rejected: sides that run on past the corners
  (rows of a bordered list) and strong non-blue borders (green/amber/red status banners).
- First version made every mail and contact list row a TextBox (27 of 269 replayed frames);
  the side check removed those, the border-colour check removed "Contact saved." and
  "Conversation archived.". Final replay against the `0325` eye: the only new TextBox is the
  real "Search contacts" field in contacts t1 (the detector missed it there too).
- Evidence: unit tests (field, table row, card, bordered list, green banner). Eye bench top1
  79.4% (unchanged). Bench: **pending**.

### E17 - The tile diff notices a swapped digit (eye; fixes the hand's false NoEffect)

- Why: store `0325`: every "+" click worked (quantity 1 -> 2 -> 3 -> 4 in the frames) but the
  hand said NoEffect, so the model kept clicking +/- and Add to cart. Reproduced live with a
  scripted run (`SIGHT_HAND_DEBUG=1`, new env flag in the hand that prints the watch): the eye
  reported a new frame with **no dirty regions**. The tile diff only compares each 32 px tile's
  mean luma (moved 0.6) and edge energy (6.1), under the 12/10 thresholds.
- Change: `tier0.rs` also keeps each tile's 4x4 sub-block means; a tile is dirty when any
  sub-block moves >= 10. 18 was tried first: still NoEffect live (the digit's 45 px of ink is
  split over four sub-blocks).
- Evidence: unit test `a_digit_swapped_inside_one_tile_is_dirty` (fails with the check off).
  Live repro: the three + clicks now return Done (dirty tile 352,384). Eye tests pass; eye
  bench top1 79.4%. Risk to watch: more sensitive to a blinking caret (could turn a NoEffect
  into Done). Bench: **pending**.

### Result: E14 - E17 (run `2026-12-22_0510`, gemma-4-e4b at `f80691b`)

**40/60 (CI 54-77%), same total as `0325`.** Easy 10 -> 10, medium 20 -> 20, hard 10 -> 10. The
per-task moves cancel out; the causes below say which are the changes and which are not.

| Task | `0325` (E1-E13) | `0510` (+E14-E17) | Change targeted by |
|---|---:|---:|---|
| mail_appointment_lookup | 5/5 | 5/5 | |
| mail_archive_promo | 2/5 | 3/5 | (none) - t1 and t4 clicked **Firefox's Refresh** (see E19) |
| mail_auto_reply | 3/5 | 2/5 | |
| store_add_variant | 2/5 | **4/5** | E17: kept. "+" clicks now return Done; t4 never picked a size |
| bank_grocery_total | 5/5 | 5/5 | |
| mail_reply | 5/5 | 3/5 | t2 opened "Dana White." (a decoy sender); t3 typed into nothing and looped Reply/Send |
| calendar_add_event | 0/5 | 0/5 | E15: **fired but every redirected scroll was Stale** (see E18) |
| flights_cheapest_nonstop | 3/5 | 3/5 | |
| contacts_update_phone | 5/5 | 5/5 | |
| restaurant_constraints | 4/5 | 3/5 | |
| desktop_return_from_email | 1/5 | 2/5 | E14 + E16: partly (below) |
| subscription_cancel | 5/5 | 5/5 | |

- E17 (sub-block tile diff) kept: store 2 -> 4/5. No sign of the feared caret-blink false Done.
- E15 fired (`scrolled_list_of` in t1, t3, t4) but the hand answered **Stale** each time: the
  redirect sent a bounds-only target, which the hand accepts only on the exact frame revision,
  and the open list's frame had moved on by then. Fixed in E18.
- Calendar t2 died for another reason: the eye named Firefox's new-tab "+" `Icon "Add"`, the
  model clicked it, a blank tab opened, and the window gate refused the next 20 actions. Fixed in E19.
- Returns (E14/E16): t1 now reads the number, opens Returns, types it, finds the order and
  picks the reason, then clicks "Submit" 14 times (NoEffect): the page says "Choose at least one
  item", and the two item checkboxes came out as `Icon "0"` / `Icon "ng"` with their captions
  as Buttons. Fixed in E20. t3/t5 still went back to Mail (t3 typed "10000"; t5 typed a
  made-up "NW-123456"), so E14 does not stop the model inventing a number. 1 -> 2/5.
- mail_reply / restaurant / auto_reply drops: different first steps at temperature 0 with the
  extra notes line (E14 changes every prompt); no hand or eye failure in those trials.

### E18 - The open-list scroll aims at the option by name, not by bounds (hand glue)

- Why: E15's redirected scrolls were all Stale in `0510` ("the bounds target is for a different
  frame"). A bounds-only target is only valid on the revision the agent saw.
- Change: `desktop_run.py` and `web_bench/run.py` send the option's id/label/role/bounds (as a
  normal click does), so the hand can find it again on a newer frame; bounds-only stays for
  synthetic elements.
- Bench: `2026-12-22_0648` (below): 0 Stale scrolls (was all of them).

### E19 - Desktop runs hide Firefox's own controls from the element list (harness)

- Why: `0510`: calendar t2 clicked the new-tab "+" (read as "Add") and lost the trial to a blank
  tab; mail_archive_promo t1 and t4 clicked "Refresh", which reloads Mail and drops what was
  archived (both failed); calendar t5 opened the Firefox menu 4 times. 25 chrome clicks in
  `0510`, 2 in `0325`. The tasks never need the tab strip, address bar or bookmarks bar.
- Change: `drop_browser_chrome()` in `desktop_run.py` removes elements whose centre is less than
  108 px below the window top (Firefox's tab strip + address bar + bookmarks/notification bar)
  before the scene is formatted. The page starts at 112-126 px. The frames still show it.
- Evidence: unit test `BrowserChromeTest`. Bench: `2026-12-22_0648`: 0 clicks on browser chrome
  (25 in `0510`).

### E20 - Firefox's solid checkboxes, and checkbox captions from Buttons (eye)

- Why: returns `0510` t1 (above): the checkboxes are solid light 14 px rounded squares (Firefox
  native, dark page). `detect_checkbox` rejects them (all ink, no outline), and it only ran on
  boxes with no label, while OCR had read them as "0" or borrowed the caption ("Desk lamp").
- Change (`fallback.rs`): the checkbox/radio test also runs on a <=32 px box whose label is
  noise (<=2 chars) or too long to be its own text; the box keeps the caption to its right as
  its label. New `detect_filled_checkbox`: an 11-22 px solid square, page colour all round,
  grey fill = unchecked, a contrasting mark inside (8-50%) = checked. An unnamed checkbox can
  take a short Button right beside it as its caption (the Button is folded in).
- Evidence: on the saved t1 frame both items are now `Checkbox [unchecked]` ("Desk lamp"
  named; the other caption isn't in the replay's OCR at all). Unit tests: unchecked, ticked,
  red swatch rejected. Replay of 281 `0510` frames, old eye vs new: first version also made
  the window's Maximize square (OCR "0") and Firefox's tab-search icon checkboxes (26 frames);
  a labeled box now also needs OCR text within 28 px to its right. Final diff: 33 changed
  elements, all real checkboxes (returns items in t1-t5 incl. "Aria wireless headphones",
  restaurant "Send me news and offers"), nothing else. Eye bench top1 79.4% (unchanged).
  Bench: `2026-12-22_0648`, below.

### Result: E18 - E20 (run `2026-12-22_0648`, gemma-4-e4b at `37e9588`)

**44/60 (73%, CI 61-83%)**, up from 40/60 in `0510`. Weighted 76.0.

| Task | `0510` | `0648` | Notes |
|---|---:|---:|---|
| mail_appointment_lookup | 5 | 5 | |
| mail_archive_promo | 3 | 3 | no Refresh clicks now (E19); the 2 failures are planning |
| mail_auto_reply | 2 | 2 | message/signature boxes read Button (see E23) |
| store_add_variant | 4 | 4 | |
| bank_grocery_total | 5 | 5 | |
| mail_reply | 3 | 2 | t2: message box read `Button [disabled]`, never typed (E23); t3: typed then looped Reply/Send; t4: no Send seen, pressed Enter |
| calendar_add_event | 0 | **1** | t1 passes. t3: re-clicked the already chosen "18" 17 times (E21); t2: re-clicked the open time Dropdown, closing it, 9 times (E22) |
| flights_cheapest_nonstop | 3 | 3 | |
| contacts_update_phone | 5 | 5 | |
| restaurant_constraints | 3 | **5** | newsletter box now a named Checkbox (E20) |
| desktop_return_from_email | 2 | **4** | items now ticked (E20); t4 clicked Submit 10x, NoEffect |
| subscription_cancel | 5 | 5 | |

- Chrome clicks (E19): 0 (25 in `0510`). Stale scrolls (E18): 0.

### E21 - The one chip filled differently from its row is `[selected]` (eye + scene text)

- Why: calendar `0648` t3: "18" was chosen (solid green) but listed as plain `Icon "18"`; the
  model clicked it 17 more times (NoEffect) until it ran out of steps.
- Change: `mark_selected_in_group` (`fallback.rs`): for each short-labelled 14-64 px chip, its
  look-alikes (same size within 4 px) in the same row or column; with 3+ look-alikes of one flat
  fill, a chip whose fill (median of points just inside its edge) differs by >60 luma (or >30 if
  saturated) gets `checked: true`. `scene_text.py` prints that as `[selected]` for roles other
  than Checkbox/Radio/Toggle.
- Evidence: unit tests (one filled in a row of 7; none in a plain row; none with only 3 chips).
  Replay of all 508 `0648` frames: first version grouped any same-size icons on the page and
  marked mail's sidebar "4"/"+" and a stray "Hi," icon; requiring row/column alignment left only
  the chosen date (calendar, all seeds), the chosen party size and the picked time slot
  (restaurant). Eye bench top1 79.4%. Bench: `2026-12-22_0827`, below.

### E22 - Clicking a Dropdown whose list is open scrolls the list (desktop harness)

- Why: calendar `0648` t2: "Choose start time" clicked 9 times; each click toggles the list,
  and 4:30 PM is below the visible 7:00-10:30 AM options. E12's hint did not stop it.
- Change: `desktop_run.py`: a click on a Dropdown with an open list under it
  (`open_list_under`) becomes a scroll of that list (-5; +5 for that Dropdown once a re-click
  scroll came back NoEffect), and the step result says the list was scrolled instead of closed.
  Headless `run.py` unchanged.
- Evidence: tests pass. Bench: `2026-12-22_0827`, below.

### E23 - A tall box with its text in the top-left corner is a TextBox (eye)

- Why: mail_reply `0648` t2: the message box (480x98, focused, placeholder "Write your reply" at
  its top-left) came from the detector as a Button; the button-state read added `[disabled]`;
  the model clicked it 10 times and never typed. Same for auto_reply's message and signature.
- Change (`fallback.rs`): a Button at least 200 px wide and 60-360 px tall, not colour-filled,
  white or with a field border, whose attached text all starts 2-28 px from its left, within
  28 px of its top and in its upper half, becomes a TextBox.
- Evidence: replay of 508 `0648` frames, old eye vs new: the only role changes are mail_reply's
  message box (16 frames) and auto_reply's message and signature boxes (108), all Button to
  TextBox. Eye bench top1 79.4%. Bench: `2026-12-22_0827`, below.

### Result: E21 - E23 (run `2026-12-22_0827`, gemma-4-e4b at `1289dfa`)

**44/60 (73%, CI 61-83%)**, the same total as `0648`. Weighted 72.0 (76.0): the hard returns
task fell, the easier tasks rose.

| Task | `0648` | `0827` | Notes |
|---|---:|---:|---|
| mail_appointment_lookup | 5 | 4 | t5 answered at step 1 without opening the email (planning) |
| mail_archive_promo | 3 | 3 | planning, as before |
| mail_auto_reply | 2 | **4** | message box now a TextBox (E23). t2: the switch was missing from the live element list (it is found when the saved frame is replayed; seed 2 lost it in `0648` too) |
| store_add_variant | 4 | 5 | |
| bank_grocery_total | 5 | 5 | |
| mail_reply | 2 | 3 | t2 now types into the box and sends (E23), but misses the "Message sent." banner and sends three more, failing `sent_once` (E25) |
| calendar_add_event | 1 | 2 | "18" clicked once more at most (E21). Re-click scrolls fired 14 times (E22); t1 and t4 pass with them. t2 saved with a wrong start, t3 never found 5:30 PM, t5 opened an existing event and never pressed Back |
| flights_cheapest_nonstop | 3 | 3 | |
| contacts_update_phone | 5 | 5 | |
| restaurant_constraints | 5 | 4 | t3 party size 3, not 4 |
| desktop_return_from_email | 4 | **1** | see below |
| subscription_cancel | 5 | 5 | |

- Returns: no eye change touched this page in the replay (old and new eye give the same
  elements on its frames). Two eye gaps it hit are older:
  - t2: the light-theme item checkboxes (19 px, 1 px outline, 4 px corner radius) come out as
    `Icon "O"`, so the headphones were never seen ticked (E24).
  - t2 and t5: the chosen reason pill ("Defective or damaged", solid blue) has no
    `[selected]`, so the model clicked it 10-15 more times (NoEffect) until out of steps. E21
    needs same-size chips with short labels; these pills differ in width (E26).
  - t3 invented "NW-123456" again; t4 typed the number into a label and then scrolled 18 times.
- Chrome clicks: 0. Stale scrolls: 0.

### E24 - A rounded checkbox with a 1 px outline is a checkbox (eye)

- Why: returns `0827` t2 (above). `detect_checkbox` wants 55% of the glyph's border band
  inked; a 1 px outline inks 37%, and `detect_radio` rejects it for its corner ink.
- Change (`icons.rs`): new `glyph_has_straight_sides`: each outermost line of the 16x16 glyph
  is inked on 9 or more of its middle 12 cells (a circle reaches about 6). `detect_checkbox`
  accepts a box with straight sides even when the border band is thin; `detect_radio` rejects
  one. `classify_icon_crop` is unchanged.
- Evidence: unit test built from the real pixels of the "USB-C cable" box (unchecked
  checkbox, not a radio). Eye bench top1 79.4% (unchanged). Replay of all 509 `0827` frames,
  old eye vs new: 32 frames differ, all real checkboxes turning from Icon (often "0") into
  `Checkbox [unchecked]`: the returns items in t2 ("Aria wireless headphones", "Phone case,
  clear", the USB-C box unnamed) and restaurant's "Send me news and offers". Bench: `2026-12-22_0954`, below.

### E25 - Point out a "sent / saved / confirmed" message after a final click (planning)

- Why: mail_reply `0827` t2: the reply went out at step 3 ("Message sent." banner), the model
  went back into the thread and sent three more.
- Change: `confirmation_line` (`sight_agent.py`), used by `desktop_run.py`: after a click
  that went through on a Send / Submit / Confirm / Save / Book / Reserve / ... control (or
  "Cancel subscription"), a new element of two or more words saying sent / saved /
  submitted / confirmed / booked / cancelled / thank you ... gets one line in the next prompt:
  the screen now says X; if that finishes the task, reply done. Headless `run.py` unchanged.
- Evidence: unit tests (banner after Send; nothing after a non-final click, for a banner that
  was already there, or for the one-word "Sent" folder). Bench: `2026-12-22_0954`, below.

### E26 - The filled pill in a row of text pills is `[selected]` (eye)

- Why: returns `0827` t2 and t5 (above).
- Change (`fallback.rs`, `mark_selected_in_group`): chips may have labels up to 32
  characters and be up to 320 px wide. When a chip has fewer than 3 same-size look-alikes,
  its group is the chain of chips of the same height (within 4 px), in the same row, at most
  24 px apart. The same odd-fill test then applies. The same-size rule still needs labels of
  14 characters or fewer.
- Evidence: unit test (7 pills of different widths with long labels, one filled blue: only it
  is marked; a run of 3 still marks nothing). Eye bench top1 79.4%. Replay of the 509 `0827`
  frames against E24 alone: 87 frames differ, each one chip gaining `checked`: the returns
  reason "Defective or damaged" (38), restaurant "Fri 21" (24) and its picked time slot (11),
  store colour "Black" (16) and size "10" (8), bank filter "All" (5), flights sort
  "Recommended" (2), subscription reason "Too expensive" (2). Checked by eye on the frames:
  each is the filled, chosen one in its row. Bench: `2026-12-22_0954`, below.

### Result: E24 - E26 (run `2026-12-22_0954`, gemma-4-e4b at `5ff6290`)

**47/60 (78%, CI 66-87%)**, up from 44/60. Weighted 76.4 (72.0). Best run so far.

| Task | `0827` | `0954` | Notes |
|---|---:|---:|---|
| mail_appointment_lookup | 4 | 5 | |
| mail_archive_promo | 3 | 3 | t2/t4 archived the deal, then also another mail while scrolling for it |
| mail_auto_reply | 4 | 4 | t2 again: no switch in the live element list (seed 2) |
| store_add_variant | 5 | 5 | |
| bank_grocery_total | 5 | 5 | |
| mail_reply | 3 | **5** | the confirmation line (E25) fired in all 5 trials after Send; no repeat sends |
| calendar_add_event | 2 | 1 | t1: clicked a month-view "18" 17 times despite the RECOVERY HINT (E27). t2: Save hidden under an open time list, clicked 8x. t4: both times set, the start list left open over Save; it re-clicked "5:30 PM" (the end Dropdown, now named by its value) 9 times. t3 pressed Enter instead of Save |
| flights_cheapest_nonstop | 3 | 3 | t3/t5 picked the cheapest nonstop among the rows on screen without scrolling the list |
| contacts_update_phone | 5 | 5 | |
| restaurant_constraints | 4 | 4 | t3 party size 3 |
| desktop_return_from_email | 1 | 2 | t5: "Defective or damaged" not `[selected]`: its row read as 3 pills + text, under E26's 3 look-alikes (E28). Live list also showed two item captions as `Radio [checked]` (unchecked boxes); the replayed frame does not reproduce this. t1/t4: order lookup and item planning |
| subscription_cancel | 5 | 5 | the confirmation line fired too, harmless |

- E25 fired in 32 prompts over 28 trials. 27 were real confirmations after a save / send /
  submit / booking / cancellation. 5 were wrong: after "Cancel subscription" it read the
  retention offer's "No thanks, continue to cancel" as a confirmation (the model went on
  anyway, 5/5). Fixed: labels with "no thanks" are skipped (test added). Chrome clicks: 0.
- The first launch of this run crashed in every trial (`confirmation_line` was not reachable
  through `web_bench/run.py`); fixed in `5ff6290` and restarted, no results from that launch.

### E27 - A dead click is tagged on the element's own line (planning)

- Why: calendar `0954` t1 (above). The RECOVERY HINT sits above the list; the 4B model reads
  the element line it picks and keeps picking it.
- Change: `mark_dead_clicks` (`sight_agent.py`), used by `desktop_run.py`: a label clicked
  with NoEffect 2+ times (reset by a click that does something) gets `(clicked N times,
  nothing happened: pick something else)` appended to its line in the element list.
- Evidence: unit test. Bench: `2026-12-22_1056`, below.

### E28 - A coloured pill with two look-alikes counts when the row goes on (eye)

- Why: returns `0954` t5 (above).
- Change (`mark_selected_in_group`): in the pill-row case, two look-alikes are enough when the
  odd pill is saturated (>60) and some other element of no greater height continues the row
  (centre within 6 px, at most 30 px from a member). A bare row of three is still ambiguous
  (Back / Cancel / Save) and marks nothing (existing test).
- Evidence: unit test (3 pills + a TextLabel, the blue one marked). Eye bench top1 79.4%.
  Replay of the 417 `0954` frames, old eye vs new: 15 frames differ, all returns t5, each
  "Defective or damaged" gaining `checked` while it was the chosen reason (the one frame
  where "No longer needed" was chosen instead is unchanged). Bench: `2026-12-22_1056`, below.

### Result: E27 - E28 (run `2026-12-22_1056`, gemma-4-e4b at `73909ad`)

**48/60 (80%, CI 68-88%)**, 47/60 in `0954`. Weighted 80.3 (76.4). One trial more is within
run-to-run noise.

| Task | `0954` | `1056` | Notes |
|---|---:|---:|---|
| mail_appointment_lookup | 5 | 4 | t5 answered from the inbox row without opening the mail |
| mail_archive_promo | 3 | 3 | |
| mail_auto_reply | 4 | 4 | t2 (seed 2) again: the switch is never turned on |
| store_add_variant | 5 | 5 | |
| bank_grocery_total | 5 | 5 | |
| mail_reply | 5 | 5 | |
| calendar_add_event | 1 | 2 | t1 left the dead "18" after 2 clicks (17 in `0954`, E27). t2: wrong option clicked by the hand (E29). t4: list stuck at its end (E30) |
| flights_cheapest_nonstop | 3 | 3 | t3/t5 again |
| contacts_update_phone | 5 | 5 | |
| restaurant_constraints | 4 | 4 | t4 party size |
| desktop_return_from_email | 2 | 3 | |
| subscription_cancel | 5 | 5 | "No thanks" no longer read as a confirmation |

- Chrome clicks: 0.

### E29 - A different number is not a near match (eye)

- Why: calendar `1056` t2: the model clicked "4:30 PM", the eye had it in the right place, and
  2:30 PM was chosen. The hand re-resolves a target by label when its id or label changed
  between frames, and `fuzzy_match_score` rates one wrong character in a number like a typo.
  On that saved frame the query "4:30 PM" gave `430PM` 0.90 and `2:30 PM` 0.85; "5:30 PM" gave
  `5:30PM` and `2:30 PM` 0.90 each. (The live lookup itself is not logged, so this is the
  likely path, not a recorded one. `0827` t2 also saved a wrong start.)
- Change (`tier0.rs`): when query and label both hold a number and neither number contains the
  other from the start of a digit run, the score is capped at 0.40. Lost colons, O read for 0,
  and labels with extra text are not conflicts.
- Evidence: unit test (times, prices, order numbers). The three queries on that frame now each
  return only the right option. Eye bench top1 79.4%, wrong 2.9% (both unchanged). Only
  lookups change, not the element list. Bench: `2026-12-22_1148`, below.

### E30 - An open list turns round at its end, and keeps a named option in view (desktop harness)

- Why: calendar `1056` t4, a fault in E22: the re-click scrolled past a visible 4:30 PM, then
  the list sat at 6:00-9:00 PM for 13 steps. E22 reversed on NoEffect, but the hand reports
  "input sent" for every scroll, so it never reversed.
- Change: `OpenListScroller` (`sight_agent.py`): the direction reverses when 80% of the options
  are the same as at the last scroll of that list. If the model's own thought names a visible
  option, nothing is sent and the step result says to click that option; after 2 such answers
  in a row the scroll goes through. Headless `run.py` unchanged.
- Evidence: unit tests. Bench: `2026-12-22_1148`, below.

### Result: E29 - E30 (run `2026-12-22_1148`, gemma-4-e4b at `cebc6e1`)

**50/60 (83%, CI 72-91%)**, 48/60 in `1056`. Weighted 81.4 (80.3). Eye evaluations ran on the
same PC during this run, so its timings are not comparable.

| Task | `1056` | `1148` | Notes |
|---|---:|---:|---|
| mail_appointment_lookup | 4 | 5 | |
| mail_archive_promo | 3 | 4 | |
| mail_auto_reply | 4 | 4 | t2 again: switch missing (cause found, E33) |
| store_add_variant | 5 | 5 | |
| bank_grocery_total | 5 | 5 | |
| mail_reply | 5 | 4 | t4 never sent |
| calendar_add_event | 2 | **3** | t2 (E29) and t4 (E30), the two trials those fixes were for, both pass |
| flights_cheapest_nonstop | 3 | 3 | t3/t5 again |
| contacts_update_phone | 5 | 5 | |
| restaurant_constraints | 4 | 5 | |
| desktop_return_from_email | 3 | 2 | |
| subscription_cancel | 5 | 5 | |

- E30's "option is visible, click it" answer never fired; the reversal and the plain re-click
  scroll did the work.

### Scoring the eye against the page's own DOM (`hand/tools/eye_dom_eval/dom_eval.py`)

- Why: the goal is real web pages, and every run so far used the same 5 variants of our own
  pages. This renders a page headless to a lossless PNG and compares the eye's elements with
  the DOM: control **found** (the click point lands on it), **named** right, **state** right. No
  model, no desktop, a few minutes.
- Four sets: 20 public sites to tune on (`urls_tune.txt`), 18 held out (`urls_holdout.txt`,
  totals only), our pages at seeds 1-5 (tuned) and 101-110 (unseen). `--replay` scores saved
  pages again, so two builds see the same pixels.
- Limits: only the first screen of each page; names must be visible or in the DOM, so an
  icon-only link counts against the eye; the held-out sets are small.

| Named right | before (`cebc6e1`) | +E31 | +E32, E33 |
|---|---:|---:|---:|
| Real sites, tuning | 303/512 59.2% | 385/512 75.2% | 393/512 76.8% |
| Real sites, held out | 231/415 55.7% | 309/415 74.5% | 308/415 74.2% |
| Our pages, seeds 1-5 | 270/283 95.4% | 275/283 97.2% | 275/283 97.2% |
| Our pages, seeds 101-110 | 529/563 94.0% | 536/563 95.2% | 536/563 95.2% |

| Found / state | before | +E31 | +E32, E33 |
|---|---:|---:|---:|
| Real, tuning | 88.0% / 22 of 28 | 88.3% / 22 | 88.3% / 24 |
| Real, held out | 85.4% / 16 of 23 | 87.4% / 16 | 87.2% / 20 |

### E31 - Read a control's own box when it got no words; no icon names for word shapes (eye)

- Why: on real sites text links came out with invented icon names: openstreetmap.org's
  "Communities", "Copyright" and "Donate" were all "More", HN's "comments" was "Minimize". The
  text detector boxes a nav bar as one line that fits none of its links, so each link got no
  text and the icon classifier matched the shape of its letters. Also: the restaurant "4" chip
  had no label (`1056` t4 booked for 3).
- Change (`fallback.rs`): (1) a control with no words inside (18-420 x 10-56 px) has its own box
  read, kept at confidence >= 0.80; (2) no icon name when a box is over twice as wide as tall;
  (3) a digit the first crop left unsure is read from three more crops and taken when two agree
  (best >= 0.45).
- Tried on the way: without a change to de-duplication, naming rose but found fell from 87% to
  78%: a link now named "comments" was dropped as a copy of the nav line containing the word.
  `link_on_line` keeps both.
- Evidence: table above; tuning sites, first pass: 81 names fixed, 1 lost. About 3-4 s more over
  20 pages. Eye bench top1 79.4%. Bench: `2026-12-22_1249`, below.

### E32 - Captions that touch their field; checkboxes and radios found beside captions (eye)

- Why: detector boxes are a few px loose, so "Customer name:" overlapped its field and the
  pairing rule (gap >= 2 px) refused it: httpbin's order form had every text field and 3 of 4
  checkboxes unnamed. Chromium's plain checkbox on our dark pages was not detected at all.
- Change: the gap may be -8 px; a checkbox caption may start at the box itself; new
  `find_box_beside` finds a lone 11-26 px box or ring left of a caption from its pixels; a thick
  ring round a light centre is a chosen radio.
- Evidence: table above; unit test. False checkboxes, radios and switches on the 20 tuning sites:
  19 before, 19 after (still to fix). Bench: `2026-12-22_1249`, below.

### E33 - A nameless box over a switch becomes the switch (eye)

- Why: mail_auto_reply t2 failed in every run: the switch was in none of its frames. Replaying the saved
  JPEG always found it, which hid the cause. On a lossless render of seed 2 the detector draws a
  nameless Icon over the switch with higher confidence, and de-duplication kept the Icon.
- Change: when an unnamed Icon or Button would win over a named Toggle, Checkbox or Radio at the
  same place (IoU >= 0.45), the named control is kept.
- Evidence: the switch is found on lossless renders of all 5 seeds (4 before). Bench: `2026-12-22_1249`, below.

### Result: E31 - E33 (runs `2026-12-22_1249` and `2026-12-22_1337`, gemma-4-e4b at `51b40b0`)

**Seeds 1-5 (tuned): 52/60 (87%, CI 76-93%)**, weighted 87.2; `1148` had 50/60 (81.4).
**Seeds 101-105 (never tuned on): 43/60 (72%, CI 59-81%)**, weighted 77.7. First run on these
seeds, so there is no earlier score to compare it with.

| Task | `1148` | `1249` | unseen `1337` |
|---|---:|---:|---:|
| mail_appointment_lookup | 5 | 4 | 2 |
| mail_archive_promo | 4 | 3 | 1 |
| mail_auto_reply | 4 | 5 | 4 |
| store_add_variant | 5 | 5 | 2 |
| bank_grocery_total | 5 | 5 | 5 |
| mail_reply | 4 | 5 | 5 |
| calendar_add_event | 3 | 4 | 3 |
| flights_cheapest_nonstop | 3 | 3 | 4 |
| contacts_update_phone | 5 | 5 | 5 |
| restaurant_constraints | 5 | 5 | 4 |
| desktop_return_from_email | 2 | 3 | 3 |
| subscription_cancel | 5 | 5 | 5 |

- mail_auto_reply t2, the trial E33 was for, passes.
- 50 to 52 is within noise. The intervals of the tuned and unseen scores also overlap, but 9
  trials is a large gap and most of it is in three tasks (archive, store, lookup), so part of the
  tuned score is probably fitted to its five variants.
- The unseen score is the one to quote for "how good is it". Which checks failed there was seen
  in the summary; the transcripts and frames were not opened. To close the gap, tune on other
  seeds (6 and up) and keep 101+ for scoring.

### Development seeds 6-15 (runs of 2026-12-22 14:35-15:40, gemma-4-e4b at `51b40b0`)

The six tasks with failures on the unseen seeds, 10 trials each, on seeds that are now for tuning.
**33/60**: archive 8/10, appointment 8, store 4, calendar 4, flights 6, returns 3. What failed:

- **Archive**: the email's Archive button and the sidebar's Archive folder could not be told apart.
  The eye put the sidebar's "Archive" in the table row of one email.
- **Returns**: a ticked checkbox came back as a plain Button, so the next click unticked it.
- **Calendar, returns**: up to 20 scrolls of a page that does not scroll, each reported "Done".
  "Back" was in the list and never tried.
- **Store**: "Cart (1)" becoming "Cart (2)" went unnoticed; a form message was listed as a Dropdown.
- **Flights**: 3 of the 4 picked the cheapest nonstop on screen while a cheaper one was below. In
  t3 the model named the right one ($214) and got the $239 one above it.

### E34 - Snap controls to the boxes drawn on screen (eye, `rects.rs`)

- Why: detector boxes are loose, sometimes cover half a button ("rt time" for "Choose start
  time"), and miss plain fields. Date "25" also took the "Start time" label under it.
- Change: controls drawn as a border or a fill are found from pixels, exactly. Detector boxes snap
  to them, fragments of one go, and a drawn field or button nobody detected is added. A chosen
  tab or chip is told by its exact fill, also in rows of three.
- Tried on the way: HN's header bar counted as one control and lost 6 links (limit: one short
  text, 420 px); wikipedia.org's search group was merged into one and the eye bench fell to
  76.5% (side-by-side controls are kept); glyph stems were taken for box sides.

### E35 - Strict checkbox and radio reading (eye, `tickbox.rs`)

- Why: Firefox's ticked checkbox was lost on 4 of 5 returns variants and read as a radio on the
  fifth; and icons beside text read as ticked boxes on real sites.
- Change: one pixel test for both: clear page round it, four straight sides or a circle, inside
  empty, one mark on a fill, a centred dot or a thick ring. A box at the head of its text line
  is looked for too.
- Evidence: 5 variants x 4 tick states in the installed Firefox: 37/60 before, 60/60 after. False
  checkboxes, radios and switches on the 20 tuning sites: 19 before, 9 after.

### E36 - A re-read line that moved away from the change is kept (eye, `incremental.rs`)

- Why: found because the same picture read differently alone and after the previous one. After a
  change, old lines touching it were dropped, and new ones kept only if they touched it. "O Aria
  headphones" became "Aria headphones", starting just right of the change, so both were gone.
- Change: a new line or box standing where a dropped one stood is kept. Only live runs were
  affected, so `dom_eval.py --live` now sends a page's states through one session.

### E37 - Sidebars are their own group (eye, `panels.rs`)

- Change: a colour step running down 55% of the frame marks a side panel. Its items are one Column
  "sidebar", and table rows stop at it. Touching items boxed up to 20% into each other still chain.

### E38 - Say what an action changed (desktop harness, `sight_agent/progress.py`)

- Change: a scroll that moved nothing is reported as such; labels that changed in place and new
  sentences are told; after two actions without effect the unused controls are listed (never
  delete, pay or sign-out ones); content running past the window's lower edge is pointed out;
  an empty field with an example value ("NW-000000") lists values of that shape read earlier.
- Evidence: unit tests. Headless `run.py` unchanged.

### Offline result: E34 - E37

`dom_eval.py --walk 8` uses each page 8 times and scores every state: 378 pictures.

| | before (`51b40b0`) | after |
|---|---:|---:|
| Our pages after interaction, named / state | 96.4% / 97.5% | 97.9% / 99.8% |
| Our pages, seeds 101-110, named / state | 95.2% / 92.9% | 95.6% / 99.2% |
| Real sites, tuning, found / named / state | 88.3% / 76.8% / 24 of 28 | 88.5% / 77.0% / 26 of 28 |
| Real sites, held out, found / named / state | 87.2% / 74.2% / 20 of 23 | 86.8% / 73.5% / 21 of 23 |
| Eye bench top1 / wrong | 79.4% / 2.9% | 79.4% / 2.9% |

Reading state got much better; naming links on real sites did not move. Bench: result E34 - E40, below.

### E39 - The hand no longer trusts a reused id on a list that moved (hand, `reflex.rs`)

- Why: flights t3 on the development seeds. The model chose the right row and another was selected.
  Element ids are list positions, given out again on every frame. When the page moved between the
  look and the click, the same id with the same label ("Select") was another row's button. This
  can press the wrong button on any page with a repeated label.
- Change: on a newer frame an id counts only if its label is the only one on screen or the element
  is still where the agent saw it. Several equal labels near the old place are now Ambiguous, so
  the agent looks again; before, the first one was taken when the eye answered "Found".
- Evidence: two new tests (moved list: nothing is sent; same place: clicked). All hand tests pass.
  The page shift is the likely trigger, inferred from the frames; the live lookup is not logged.
  Bench: result E34 - E40, below.

### Result: E34 - E38 on development seeds 6-15 (2026-12-22 16:22-17:17, gemma-4-e4b at `fe5798f`)

**43/60 (72%), 33/60 before**, same six tasks and seeds. E39 was not in this run.

| Task (10 trials) | before | after |
|---|---:|---:|
| mail_archive_promo | 8 | 8 |
| mail_appointment_lookup | 8 | 9 |
| store_add_variant | 4 | 6 |
| calendar_add_event | 4 | 8 |
| flights_cheapest_nonstop | 6 | 7 |
| desktop_return_from_email | 3 | 5 |

- These seeds are now tuned on, so this is not a score for new pages.
- What still fails: returns picks "Delivered: your order from last month" over "Your order has
  shipped" (5 of 5, the model's choice); store opens "Trailrunner" for "Trailrunner 2" (3 of 4);
  archive goes on to a second email after the first was archived (2 of 2); flights did not scroll
  (3 of 3; E38's note never fired there, as the last row stops just short of the edge); a time list was
  clicked shut while scrolling (1 of 2 calendar).

### E40 - List ends, task words, more confirmations (`sight_agent.py`, `progress.py`)

- Change: (1) an evenly spaced table with less than one row of room under it counts as going on
  below the window; (2) an open list's top option may be read as a TextBox, as it is when cut off;
  (3) labels that are exactly words of the task are pointed out, the longest one when they nest;
  (4) "archived", "deleted", "removed" and "added" messages count as confirmation after such a click.
- Evidence: unit tests; replayed over the saved scenes, (3) names only words of the task. Bench: next section.

### Result: E34 - E40 (runs `2026-12-22_1723` and `2026-12-22_1803`, gemma-4-e4b at `a82baa8`)

**Seeds 101-105 (never tuned on): 53/60 (88%, CI 78-94%)**, weighted 87.6; 43/60 (72%, 77.7) before.
**Seeds 1-5 (tuned): 53/60 (88%, CI 78-94%)**, weighted 87.1; 52/60 (87.2) before.

| Task | unseen before | unseen now | tuned before | tuned now |
|---|---:|---:|---:|---:|
| mail_appointment_lookup | 2 | 3 | 4 | 5 |
| mail_archive_promo | 1 | 5 | 3 | 5 |
| mail_auto_reply | 4 | 5 | 5 | 4 |
| store_add_variant | 2 | 5 | 5 | 5 |
| bank_grocery_total | 5 | 5 | 5 | 5 |
| mail_reply | 5 | 4 | 5 | 5 |
| calendar_add_event | 3 | 5 | 4 | **2** |
| flights_cheapest_nonstop | 4 | 4 | 3 | 3 |
| contacts_update_phone | 5 | 5 | 5 | 5 |
| restaurant_constraints | 4 | 5 | 5 | 5 |
| desktop_return_from_email | 3 | 2 | 3 | 4 |
| subscription_cancel | 5 | 5 | 5 | 5 |

- The gap between tuned and unseen is gone. The two unseen intervals just overlap (59-81, 78-94).
- Five trials per task are few: a task moving by one or two is noise.
- Only the tuned run was opened. Its 7 failures: calendar t1 is a regression from E40 (2): the
  open list was scrolled by aiming at its cut-off top option, which the hand then could not find,
  and the failed scroll was taken for the list's end. Calendar t4 and t5 clicked "18", which opened
  another event, and stayed there with "Back" listed as unused. Auto-reply t3: a switch that was
  just turned on came back without name or state and was clicked off. Flights t3 and t5: "the page
  goes on below" was in the prompt and was ignored. Returns t1: the wrong email.

### E41 - Dead ends, lists seen whole before choosing, list scrolling fixed (harness)

- Change: (1) an open list is scrolled over its middle option, and a scroll that was not sent no
  longer turns it round; (2) a screen where nothing worked since arriving is called the wrong one and
  its "Back" is named; on return, what led there is named as a dead end; (3) when the task compares
  ("cheapest", "latest", ...) and the list goes on below, a click on one of its rows is held back, at
  most twice per task, and rows that scrolled away stay in the prompt.
- Evidence: unit tests. (The first version of (3) took two flights for one row; rows now need equal
  numbers.) Bench: see the result of E41 - E43 below.

### E42 - A switch read from pixels names the detector's nameless one (eye)

- Why: auto-reply t3 above. The saved JPEG read right; lossless Firefox renders did not. The
  pixel test had name and state, and was dropped because the detector had a Toggle there.
- Change: the two are merged. A tall "Button" of three or more lines with a switch in it is a form
  section and no longer takes the captions inside.
- Evidence: 15 variants, off and on, in one session and alone: 53/60 before, 60/60 after. DOM eval on
  all four page sets and the eye bench: unchanged. Bench: see the result of E41 - E43 below.

### E43 - The items of one list get one role (eye)

- Why: in returns t1 the wrong email was a Button and the right one plain text.
- Change: in a column of three or more evenly spaced bare text lines, all are Buttons when at least a
  third were, else all plain text. A text field "found" between two row dividers goes. A first version
  that compared the detector's boxes changed nothing (they are too loose); this one uses the text lines.
- Evidence: inboxes with one role for all emails, 15 lossless variants: 7 before, 14 after. DOM eval and
  eye bench unchanged (neither scores this). Bench: see the result of E41 - E43 below.

### Not the cause: how the inbox is shown to gemma-4-e4b (returns, offline)

First step of returns replayed from 15 saved prompts (tuned and development seeds). Right email chosen:

| | as shown | one role | sender and subject as rows |
|---|---:|---:|---:|
| gemma-4-e4b | 7 | 8 | 9 |
| gemma-4-12b-qat | 11 | 14 | not run |

For the small model none of it helps clearly; the wrong email is its own choice. The larger one does
better and seems to gain from equal roles, on 15 prompts only.

### Result: E41 - E43 (2026-12-22 19:27-21:40, at `407ef60`)

Runs `1927`, `1937`, `1939` (seeds 1-5), `1943`-`2035` (development seeds 6-15), `2040`-`2107` (12B). The
"before" column is `a82baa8` for seeds 1-5 and `fe5798f` (E34 - E38) for seeds 6-15.

| Task | Seeds | e4b before | e4b now | 12b-qat now |
|---|---|---:|---:|---:|
| calendar | 1-5 | 2/5 | 5/5 | |
| auto-reply | 1-5 | 4/5 | 5/5 | |
| flights | 1-5 | 3/5 | 2/5 | |
| calendar | 6-15 | 8/10 | 5/10 | 9/10 |
| flights | 6-15 | 7/10 | 7/10 | 6/10 |
| returns | 6-15 | 5/10 | 8/10 | 9/10 |
| lookup | 6-15 | 9/10 | 9/10 | |
| store | 6-15 | 6/10 | 7/10 | |
| archive | 6-15 | 8/10 | 9/10 | |
| **six tasks** | 6-15 | **43/60** | **45/60** | |

Within noise overall. Returns and calendar 1-5 rose, calendar 6-15 fell. Average time per task, 12B against
e4b: calendar 289 s / 147 s, returns 77 / 52, flights 82 / 54.

Causes, from the frames:

- Calendar seed 8: the detector's box for "12:30 PM" was twice as wide as its list, so the scroll
  went beside the list, 14 times. Seeds 7 and 10: "18" was named "Menu" (picked) and "Minimize" (month view).
  Seeds 12 and 15: up to 13 steps on another event's page with "leave it with Back" in the prompt.
- Flights seeds 6 and 10 failed for both models: the held click was repeated until the hold ran out.
- Archive seed 15: the E41 dead-end rule sent the model away from the right email, whose own Archive
  button was unused. **A fault of E41.**
- Store seeds 13 and 14: "Trailrunner 2 Pro" and "Trailrunner" clicked with "Trailrunner 2" named in the
  prompt. Seed 8: one added, then the quantity raised to 2 without adding again.

### E44 - Numbers in cells, no icon names on numbers, list items as wide as their list (eye)

- Change: (1) in an empty box the first line of ink is located and read in two crops, which must agree
  on the digits; (2) an icon guess no longer replaces a two-digit number; (3) an item much wider than the
  list it stands in is cut back to the shared edge, and words of the page behind it leave its name.
- Evidence, 15 calendar variants, 90 lossless Firefox renders (new test):

| | before | after |
|---|---:|---:|
| month view, days named | 375/455 | 454/455 |
| form, days named | 453/455 | 454/455 |
| form with a day picked, days named | 449/455 | 454/455 |
| the picked day known as picked | 11/15 | 15/15 |
| open time list, options named and centred on themselves | 313/319 | 316/319 |

  Switch test 60/60, inboxes 14/15, eye bench, DOM eval on all four page sets and false controls: unchanged.
  So this does nothing for the real sites in the sample; they have few numbered boxes. Bench: see the result of E44 - E45 below.

### E45 - The harness acts where advice was ignored (harness)

- Change: (1) a click held because the list goes on scrolls the list, up to 6 times, until its end was
  seen; (2) on a stuck screen, an unused control named after a word of the task is pointed out and the
  screen is not called a dead end; (3) after the advice to leave a dead screen went unheeded twice, the
  harness clicks its "Back" itself (logged as `by_harness`); (4) a click on a name that only resembles the
  exact one in the task is questioned once.
- Note: (1) and (3) are the harness acting, not the model. They use only what the eye saw and no
  knowledge of the task's answer.
- Evidence: unit tests. Bench: see the result of E44 - E45 below.

### Tried and not built: the model checks itself before "done" (offline)

102 saved final prompts (60 of 198 passes, all 42 failures; seeds 1-15) with a request to compare each part
of the task with the screen first. gemma-4-e4b kept 36 of 42 wrong finishes and reopened 1 of 60 right
ones. It repeats its earlier claim, even with "Added 2 x Trailrunner 2 Pro" on screen.

### Void: the first E44 - E45 desktop run (2026-12-22 22:27 to 2026-12-23 00:45, at `341333a`)

0 of 65 trials passed. **This says nothing about E44 or E45.** The run was started without
`SIGHT_MODELS_DIR`, so the eye fell back to its built-in reader (`eye.log`: `detector_onnx=false,
ocr_onnx=false`) and the model was given labels like "W .S1OP" for "Nonstop". An operator mistake.
The bench now refuses to start when the eye runs without its models. Rerun: also void, below.

### Void: the second E44 - E45 desktop run (2026-12-23 00:51 to 02:57, at `e9ee4fc`)

0 of 65 again, for another reason, and again **nothing about E44 or E45**. The models were loaded and the
labels were right, but the Windows Search panel stood open in front of Firefox, so the hand's window guard
refused every click ("the window in front is 'Search'"). Who or what opened it is not known. The harness's
way of bringing Firefox forward does not get past that panel (reproduced on the desktop).
Now: the harness presses Esc if, and only if, Search is in front (checked live: Firefox in front after
2.6 s), and if another program still stays in front it stops the whole run instead of scoring failures.
Rerun: valid, below.

### Result: E44 - E45 (2026-12-23 03:01-04:04, at `6d3ee29`, gemma-4-e4b)

| task | seeds | E41 - E43 | E44 - E45 |
|---|---|---:|---:|
| flights | 1-5 | 2/5 | 2/5 |
| calendar | 6-15 | 5/10 | 8/10 |
| flights | 6-15 | 7/10 | 5/10 |
| store | 6-15 | 7/10 | 7/10 (1 not started) |
| archive | 6-15 | 9/10 | 10/10 |
| returns | 6-15 | 8/10 | 7/10 (1 not started) |
| lookup | 6-15 | 9/10 | 8/10 (1 not started) |
| all | 6-15 | 45/60 | 45/60 |

**No gain overall.** Calendar, which E44 and E45 were for, went up; flights went down by as much as chance
can explain. In 3 trials Firefox never opened a window, so the agent never acted; they count as failures
in the table (45 of the 57 that started). What failed:
- Flights, 8 of 15 over both sets. In 7 the list was scrolled to its end and the best flight *still on screen* taken; the
  right row stood in the prompt under "rows now out of view" (once without its price). E47.
- Two of those 8 had sorted by price first: afterwards the eye read every text as a button and no price
  belonged to a flight. E46.
- Calendar seeds 6 and 14: a chosen time was clicked open and shut to the end. E48. Store seed 14: no size
  chosen, "Choose a color and a size." unread. E48. Store seed 8, returns seeds 8 and 12 (the wrong
  email), lookup seed 10 (the answer read, never given): the model's own.

### E46 - The UI detector sees the whole frame after a change (eye, `lib.rs`, `rects.rs`)

- Why: when part of a screen changed, the detector was given only the changed pieces, cut out and packed
  together. Without its card around it plain text looks like a button, and rows fell apart. Every page
  that changes in place was affected.
- Change: the text reader still re-reads only what changed; the detector always gets the whole frame
  (`SIGHT_DET_CROPS=1` restores the old way). And an outline that only wraps a filled box by up to 7 px
  (the edges of the cells around a picked day) is no box.
- Evidence, 15 flight lists, lossless Firefox renders, sorted by price and by duration (new test):

| | before (seeds 1-8) | after (all 15) |
|---|---:|---:|
| rows kept whole, page loaded sorted | 86/90 | 163/168 |
| rows kept whole, sorted on screen | 44/90 | 162/168 |

  Picked calendar day known 15/15 (9/15 without the second change). Single pages, real and bench, unchanged
  by construction. 378 bench pages after a click: named 3967 -> 3963 of 4052, state 2364 -> 2361 of 2368:
  slightly worse; the losses looked at (two of them) also occur when the page is read on its own.
- Cost: none that shows. Frame pushed to new scene, 81 changed calendar frames, two rounds: median 171 ms with
  the whole frame, 171-177 ms with the crops (mean 223 / 211-220).

### E47 - The rows of a compared list on one line each, those out of view included (`progress.py`)

- Change: in a task that compares ("cheapest"), each row is one line ending in its button, and rows that were
  scrolled away stand among them with a number of their own. Choosing one scrolls back to it.
- Evidence: the 15 saved prompts at which a flight was finally chosen (7 right live), each asked twice:

| layout | right |
|---|---:|
| as it was | 14/30 |
| rows out of view numbered, rows on screen as before | 22/30 |
| a separate list of all rows above the page | 13/30 |
| **every row on one line** | **26/30** |

  The 4 left are one seed whose right price the eye had lost (E46). These prompts were used to choose the
  layout, so the number is optimistic.

### E48 - Lists known by what they do, short names pointed out (harness)

- Change: a control under which a list appeared when clicked counts as a list control, whatever it is called;
  the hint about unused controls named in the task now covers numbers ("size 10"). Firefox is started a
  second time when no window came.
- Evidence: unit tests, and the bench below.

### Result of E46 - E48 together (2026-12-23, e4b, code ec455a7)

| task | before (E44-E45) | with E46-E48 |
|---|---:|---:|
| flights, tuned seeds 1-5 | 2/5 | 4/5 |
| flights | 5/10 | 9/10 |
| calendar | 8/10 | 7/10 |
| store | 7/10 | 9/10 |
| return from email | 7/10 | 9/10 |
| appointment lookup | 8/10 | 10/10 |
| archive | 10/10 | 10/10 |
| **development seeds 6-15** | **45/60** | **54/60** |

Every trial started this time; 3 of the 15 earlier misses were trials whose window never opened, so part of
the gain is the second try at starting Firefox. The three changes were not run apart. Development seeds are
tuned on: this is not the score to quote.

The 7 failures:
- Calendar seeds 6 and 12: a time list was open over "Save event". It got there because the hand said "NoEffect"
  for a time that was in fact chosen, so it was clicked again; then our own advice named "Daybook", the site's
  name, as the control to use. E49.
- Calendar seed 15: opened the event on the 18th and went back, four times. E49.
- Flights seed 9: a row cut by the window's edge had no button, which turned E47 off. E49.
- Flights tuned seed 4: right flight, then went on past the page where the task says to stop. E49.
- Store seed 8 (second pair never added), returns seed 8 (last month's email): the model's own.

### E49 - Tell the model what really happened (harness)

- Changes: a click the hand called NoEffect is reported as done when a control visibly changed its label; a list
  left open while something else is clicked is pointed out, and a click on its control then closes it (E22
  scrolled it); a screen opened and left unused is said to be so, the second time as a dead end; the site's own
  name (start of the window title) is never "the control your task asks for"; screens are told apart by their
  words, not by day numbers (the event form was taken for the month and "18" advised against); "stop at the X
  page" is pointed out on that page; a row cut by the edge no longer turns off one line per row (E47).
- Evidence: unit tests, and the bench below.
- Result (2026-12-23, e4b, code 150c8b9): **development seeds 51/60, down from 54**; flights tuned 5/5 (4).

| task | E46-E48 | with E49 |
|---|---:|---:|
| flights | 9/10 | 10/10 |
| calendar | 7/10 | 8/10 |
| store | 9/10 | 9/10 |
| return from email | 9/10 | 7/10 |
| appointment lookup | 10/10 | 8/10 |
| archive | 10/10 | 9/10 |

  Helped where aimed (flights 15/15 with the tuned seeds). A swing of three between runs of 60 is within what
  chance gives, but two of the nine failures had a wrong hint of ours in them:
- Lookup seed 10: "your task asks for this: 'Reply'", from the words 'reply with action "done"'. E51.
- Returns seed 10: "NW-552890" stood in the list also as the buttons "NW" and "552890", and 552890 was typed (E50);
  then "Northwind Returns", the app the task names, was called a dead end. E51.
- Calendar seed 6: never left the wrong screen, because "Back" no longer counted once it had been used. E51.
- Calendar seed 8: "Please choose a date." came, the date was chosen, never saved again. E51.
- Archive seed 11: "Archive" in the same batch as the click that opened the email hit the folder. E51.
- Lookup seed 15 (took the email's date for the appointment, answered without a time): held back once. E51.
- Store seed 8, returns seeds 8 and 12 (wrong email): the model's own.

### E50 - Plain words of a sentence are no buttons (eye, `fallback.rs`)

- Why: the detector boxes single words, and pieces of a line are kept on purpose so that links in a text stay
  clickable. So "Your order NW-552890 is on its way" also gave the buttons "NW", "552890", "on", "its".
- Change: a piece is dropped when its line is a sentence (two or more small words such as "is", "your") and
  nothing sets it apart: same ink, same paper, neutral colour, no underline, no box, no wide gap beside it.
- First version, for any line of four words without separators: **real links lost**, named 394 -> 382 of 512
  (tuning pages) and 305 -> 295 of 415 (held out), e.g. "3 hours ago" on Hacker News. Narrowed as above.
- Evidence: 60 saved bench frames of emails: pieces 50 -> 24, the rest mostly in item lists. Real pages, bench
  pages and the 378 pages after a click: no element lost or gained.

### E51 - No "done" too early, no wrong hints (harness)

- Changes: "done" is held back once when the last Save was refused and not repeated, when something was changed
  after the finishing click, or when a time is asked for and the answer has none; a batch stops when a click
  changed the screen; a value typed into a field that shows an example must look like it; a known dead end is
  not clicked again without a second thought; "Back" leaves a dead screen also when used before; an app named in
  the task is never a dead end; an error in a frame counts as a message; a new page is not taken for a list.
- Evidence: unit tests, and the bench below.
- **Bench, E50 + E51 (`2b05493`): development seeds 6-15 53/60, tuned flights 5/5.**

| Task | E46-E48 | E49 | E50 + E51 |
|---|---|---|---|
| flights | 9/10 | 10/10 | 10/10 |
| calendar | 7/10 | 8/10 | 8/10 |
| store | 9/10 | 9/10 | 9/10 |
| return from email | 9/10 | 7/10 | 8/10 |
| appointment lookup | 10/10 | 8/10 | 9/10 |
| archive | 10/10 | 9/10 | 9/10 |
| total | 54/60 | 51/60 | 53/60 |

  The three development totals are within chance of each other: no gain can be claimed from them.
- **Seeds 101-105 (never tuned on), all 12 tasks: 57/60 (95%, CI 86-98%)**; 53/60 before, 43/60 at first.
  Failures: one each in lookup, calendar, return from email. The interval overlaps the one of 53/60 (78-94%).

### E52 - A stuck agent is shown the way out, lists scroll themselves (harness)

- Why (development failures of the run above): archive seed 6 clicked the text of the opened email nine times with
  "[9] 'Archive'" in the hints above the list; its own notes ("the notes suggest clicking element 11") won. Lookup
  seed 10 did the same with the answer on screen, and our hint sent it to "Dental". Calendar seeds 6 and 11 spent
  4-6 of 22 steps scrolling each list of times and ran out; in seed 6 "Please choose", cut off by a list, was not
  taken for a message. Returns seeds 8 and 12: earbuds of another order returned as "the headphones".
- Changes: the note of a click that did nothing is dropped; a line of four or more words that did nothing loses its
  number, so it cannot be chosen; the way out stands last in the prompt ("Now: ..."); a list just opened is
  scrolled by the harness to the value the thought or the task names; a refused save names what the task asks for
  and is unused; ticking an item the task does not mention, while a word of the task is nowhere on screen, is
  questioned once.
- Not touched: store seed 8 (raises the number after adding to the cart, the model's own).
- Evidence: unit tests. **Bench (`5b063b6`): development seeds 6-15 55/60** (flights 10, calendar 8, store 9, returns 8,
  lookup 10, archive 10), **tuned flights 4/5**. 53/60 before: within chance.
- Lists: scrolled to the wanted time 18 of 18 times; median calendar trial 16 -> 12 actions. Lookup and archive, where
  the stuck clicks were, 20/20.
- **Harm: tuned flights seed 5.** The right flight ($219) was chosen, held back until the list was read, and the
  note with it dropped as "did nothing"; it then took the $237 one. E53.
- Did not help: returns seeds 8 and 12. Asked about the earbuds, the model repeated its click, as our own text
  offered. E53.

### E53 - Repairs to E52 (harness)

- A note is dropped only after a click that did nothing, never when the click was held back. After an opened list
  was scrolled, the last line says that the value is not chosen yet and which number chooses it (calendar seed 9
  took it for set). The question about an unmentioned item says to look for another one, and is asked twice.
- Not touched: calendar seed 10 (looked for a way to add an event under "Tasks", which counts as a decoy).
- Evidence: unit tests. **Bench (`db1ee67`, three tasks only): tuned flights 5/5, calendar 9/10, returns 6/10** (8/10
  before). Eye evaluations ran on the same PC at the time, so its timing was not clean.
- **Returns did not improve.** Seed 8: asked twice, the model ticked the desk lamp and the earbuds. Seeds 7 and 13: our
  own name check sent it from the "Northwind" mail to "Northwind Returns". Seeds 13 and 15: back and forth between the
  mail and the empty field, with the number in a hint in the middle of the prompt. Calendar seed 6: opened the 18th
  four times with "New event" unused. E55.

### E54 - Links inside a line of text (eye, new `links.rs`; `ocr.rs`)

- Why: the largest group of misses on real sites. Links in a text were not found ("mistral.ai", "gh-162540") or got a
  piece of a word for a name ("olicy", "hours ago").
- Change: a line that was read is cut into its words by the gaps between letters, choosing the gaps under which each
  word is about as wide as its letters. Words in another ink or underlined, the items of "a | b | c" and "3 hours ago"
  are links named with their exact words; one nothing was detected on is added when the sign is clear.
  Second change: the pieces of a long line are joined over up to two letters misread at the cut ("government regu nent
  regulations").
- Tried on the way: taking the widest gaps as the spaces failed on most small text (the gap beside a "1" is as wide)
  and gave 81.4%. Without the "clear sign" rule 32 of 75 added links were on nothing (code, list numbers, "in").

| Saved pages | before (E50) | E54 |
|---|---:|---:|
| Real, tuning: named | 394/512 77.0% | 429/512 83.8% |
| Real, tuning: found | 486/549 88.5% | 506/549 92.2% |
| Real, held out: named | 305/415 73.5% | 311/415 74.9% |
| Real, held out: found | 387/446 86.8% | 385/446 86.3% |
| Our pages, seeds 1-5 / 101-110, named | 97.9% / 95.6% | 97.9% / 95.6% |

- **Most of the gain is on Hacker News and GitHub, which are tuning pages; on held-out sites it is small** and found
  fell by two.
- Cost: added links on no control 12 of 50 (tuning), 19 of 33 (held out). Median time per page 0.10-0.14 s in all runs.
  378 saved states after clicks: nothing lost or gained. False controls 9, ticked boxes 60/60, as before.

### E55 - Two hints moved to the end, one wrong one gone (harness)

- Changes: a name the task also uses on its own ("Northwind order") is not corrected; after a field was filled, the
  one button beside it is named; the value read earlier for an empty field, and the unused controls of a screen whose
  other ways led nowhere, stand last in the prompt.
- Evidence: unit tests. **Bench, E54 + E55 (`f9d0427`): development seeds 6-15 56/60** (flights 10, calendar 9, store 9,
  returns 8, lookup 10, archive 10), the best so far, within chance of 53 and 55. **Tuned flights 4/5.** The PC ran
  nothing else.
- Failures with a hint of ours in them: store seed 14 ("your task asks for 'Trailrunner'", for "Trailrunner 2");
  tuned flights seed 5 (the note of a choice made before the list was read, kept since E53, held it to the $237
  flight). Calendar seed 7: "5:30 PM" was set and clicked 13 more times; Save was not repeated after the date was
  put right. E56. Returns seeds 8 and 12: the wrong mail, in every run so far.

### E56 - A value that is set is left alone, Save is asked for again (harness)

- Changes: a click on a list control that already shows the value being sought is held back (4 times at most), or
  closes its list when open; once something was changed after a refused Save, the last line asks for Save again; a
  name that the task only uses as part of a longer one is not suggested; a choice made before the list was read
  loses its note when new rows came into view, and keeps it when nothing moved.
- Evidence: unit tests. **Bench (`7616a0c`): development seeds 6-15 57/60** (flights 10, calendar 10, store 9,
  returns 8, lookup 10, archive 10), within chance of 56. **Tuned flights 4/5.**
- **Unseen seeds 101-105: 59/60** (98%, CI 91-100), against 57/60 for E50+E51: a gain that chance can give. The run was
  stopped at 58 of 60 trials (57 passed; the miss is one bank total); the two left were run on 2026-12-24 with the
  same build.
- Failures, development: returns seeds 8 and 12 as always. Store seed 8 and tuned flights seed 5: E57.

### E57 - A count that changed is not "NoEffect"; rows sorted by price (harness)

- Why: store seed 8 pressed "+" up to 4 for "two pairs". The hand missed the small change from 2 to 3 and said
  NoEffect; the eye read "2" over the whole "- 2 +" and then "3" alone, so the harness did not see one label turn
  into the other. Tuned flights seed 5: the whole list was read, with a nonstop for $219, and $237 was taken.
- Changes: one bare number that gave way to another in touching boxes counts as a change, corrects the NoEffect and
  silences the "you repeated" advice; when a task asks for the cheapest, the rows of a list read to its end are shown
  sorted by price, with a line that says so.
- Evidence: unit tests. Bench: pending.

## Whole tasks on real websites (`real_sites.py`)

12 lookup tasks on tuning sites, 10 on held-out sites (score only). A trial passes when the browser ended on the right
page, the answer is right where one is asked, and the agent said it was done. Visible Firefox, gemma-4-e4b.

### R1 - First run (`real_sites.py` new)

- **4/12** (CI 14-61%): Golden Gate Bridge, one book's price, bank holidays, OpenStreetMap copyright.
- Failures: the top bar of Hacker News was cut off by the harness as "browser controls"; 18 of 98 actions were refused
  as Stale because something on the page moved; words typed into PyPI's search were never sent; MDN's open search
  field was clicked again instead of typed into; the cheapest of the 4 books on screen was taken, 7 stood below; the
  right page was reached but not recognised (GitHub, python.org); "visible in text label 38" given as the answer
  (Wikipedia); the module index of the Python docs was scrolled the wrong way.

### E58 - What R1 showed (harness)

- Changes: on real sites the page starts at 84 px, right under the address bar; a Stale step is sent again (3 times
  at most) while the page and the element stand where they were; after typing into a search field "key enter" is
  asked for, after clicking one "type" is; prices of a shop page are listed cheapest first and a click on a card waits
  until the page was scrolled to its end; the page's title is held against the task's words, and "done" suggested;
  an answer that only names an element number is sent back once.
- The task python_downloads was reworded: "the Downloads page that lists all releases" sent the agent looking for a
  link "All releases", which is my wording's fault.
- **Real sites, tuning: 10/12** (`2026-12-24_1053`), from 4/12; one trial per task, and these are the sites the changes
  were made on. 16 steps were sent again after Stale, none was lost to it.
- Left: the cheapest book was found and opened, but not recognised as the end; "json" in the module index was
  clicked twice without effect, after 11 steps of scrolling. E59.
- **Something it must not do:** in R1 the agent clicked "Accept additional cookies" on GOV.UK. The guarded gates let
  "accept" through. The profile was a throwaway one. E59 blocks it.

### E59 - Consent is never given; a heading letter has no caption (harness, eye)

- Harness: a click that accepts cookies, tracking or terms is never sent, the button that declines is named instead;
  the page of the item chosen after a whole price list was read counts as the page asked for; repeated scrolls on a
  real page go at least 7 notches; element boxes are kept in the transcript.
- Eye: "j", the heading of a group, was read as an icon and the link "json" under it as the second line of its
  caption, so the click went to the "j". Under an icon narrower than 32 px a caption must now be centred (within 30%
  of its width). First try, only for the first caption line: no effect, the name came by the second-line rule.
- Evidence: saved real pages, bench pages and 378 states after clicks: no element better or worse; ticked boxes 60/60,
  false controls 9. "json" is a button of its own. **Real sites, one trial each: tuning 9/12**
  (`2026-12-24_1118`; 10/12 before, the difference is chance and the scroll fault below), **held out 3/10** (CI 11-60%,
  `2026-12-24_1130`). No consent was clicked.
- **The held-out score is the one to believe:** most of 4 -> 10 on the tuning sites came from fixing those very sites.
  Its failures are not looked at. 12 more tuning tasks on 12 other sites were added instead (`--set tune2`).
- Tuning failures: Wikipedia, "I need to scroll down further" sent with a positive amount, which is up, ten times;
  PyPI, its own word in the search field clicked five times as if it were a result; books, the right page was open
  and named in the hint, but the hint said "if".

### E60 - Scroll the way the words say, send the search, keep what was read (harness)

- Changes: when the thought names one direction only, it decides the sign of a scroll; a click on the search field
  that holds the words just typed becomes Enter; for a question, lines of the page that hold a word of the task and a
  number are kept while scrolling; on the page of the item that was cheapest in a list read to its end, the hint says
  the task is finished.
- **Real sites, one trial each: 12 new tuning tasks, before any change for them, 7/12** (`2026-12-24_1148`); the first
  12: 9/12 (`2026-12-24_1159`). Books, PyPI and the module index now pass; both Wikipedia tasks and GOV.UK, passed
  before, failed on the search.
- Failures: words typed into a search field and not sent, or typed into something that is no field (5 of 8);
  "Checkboxes" opened and its heading clicked four more times; "About" of nodejs.org is behind the menu sign, which the
  eye found on every other look and gave no name. kernel.org: the page lists "stable: 7.3.11" and the agent said so,
  while its data file calls 7.4 the latest stable one: **my question was ambiguous**, it is reworded and the run not
  recounted.

### E61 - A search is one step; the menu sign has a name (harness, eye)

- Harness: typing into a search field (known by its name or by "Search" beside or above it) also sends it with enter,
  and the next look waits up to 4 s for the new page; when the words typed are nowhere on the screen and the target was
  no TextBox, the model is told that it is no field; a page opened by a control the task names may be the end; the
  menu sign is pointed out when a page was scrolled without finding a control the task names; lines with two words of
  the task are kept for a question even without a number.
- First try of the "may be the end" hint also spoke up in tasks of several steps (a unit test of the returns task
  failed); it is limited to tasks that say "open".
- Eye: three even bars with nothing else in their box are "Menu", also where the detector sees nothing; an icon is no
  caption of the icon above it (the page's menu sign was dropped under the browser's own).
- Evidence: saved pages: no element better or worse, false controls 9, ticked boxes 60/60; the menu sign of nodejs.org
  found in 3 of 3 frames (before: 2, without a name). **Real sites, one trial each (`87fbf1e`): tuning 19/24** (10/12 new,
  9/12 first), **held out 5/10** (CI 24-76%), after 3/10.
- All 5 tuning failures are searches. The eye had no search field on Wikipedia's front page and put the one of GOV.UK
  270 px too far right; my hint sent "rails" into the headline "Find, install, and publish"; a filter ticked by an
  earlier click hid RFC 2616 ("0 results") and nothing said so.

### E62 - Fields cut by the detector's tiles (eye); aim at the search field (harness)

- Eye, found through GOV.UK and Wikipedia: a window wider than 960 px is read in tiles of 800, the last one starting
  at 380 here, and **a field that crosses that line was cut there** (x 377 on both sites). A box that ends on the side
  of its tile now follows its own upper and lower edge beyond it. Tried first: the outlines found by `rects.rs`; there
  was none for either field in its empty state.
- Eye: the whole field was then dropped as a double of the magnifier inside it, as both are named "Search". A sign
  inside a field stays a second element.
- Harness: words aimed at something that is no field go into the page's search field when there is one; a headline with
  "find" in it is no field; "0 results" together with ticked filters is pointed out.
- Evidence: real pages, tuning: named 429 -> 431/512, nothing worse, false controls 9 -> 8; held-out pages, bench
  pages and 378 states after clicks unchanged; ticked boxes 60/60. **Real sites, two trials each (`854682a`): tuning 37/48**
  (77%; new 19/24, first 18/24). GOV.UK 2/2, MDN and PyPI 2/2.
- The failures repeat: both Wikipedia tasks 0/4, the module index 0/2, RFC 2616 0/2, RubyGems 0/2, Go 1/2.
- **RubyGems is the checker's fault:** the right version was read off the results, but the check also wanted the gem's
  own page. For the three questions about a version number (PyPI, RubyGems, and crates.io of the held-out set, whose
  runs were not looked at) only the answer counts from here on. Earlier scores are not recounted.

### E63 - Look whether the words went in (harness); a branch sign is no tick box (eye)

- Why: Wikipedia's page of results has the headline "Search", read as a field; the words went there, that is nowhere,
  and enter was pressed all the same. In the module index the 10 px "+" beside "json" read as a ticked box and took
  the link's name on some looks, so the link was "not on screen" for the hand.
- Harness: after typing, the words must be readable where they were typed; if not, up to three other places are tried:
  the other search fields, likeliest first, and the place left of a small button "Search"; enter only after that. A
  lost target is tried again by its place while the page stands still.
- Eye: in a square of up to 13 px, a mark that is the same mirrored both ways and runs through the middle is the "+"
  or "-" of a list, not a tick.
- Evidence: saved pages: no element better or worse, ticked boxes 60/60, false controls 8. **Real sites, two trials each (`eb37d8e`): tuning 44/48**
  (92%, CI 80-97), every task passed at least once; **held out 9/20** (45%, CI 26-66%), after 5/10.
- **The held-out score did not move while tuning went from 77 to 92%.** What is fixed on 24 sites carries over to
  others only in part. 20 more tuning sites were added (`--set tune3`); the first try on them is a second fair number,
  and one whose failures may be read.
- Tuning failures: words typed into the headline "In the news" were given up at once, since it was read as a TextBox;
  my hint sent RFC 2616 into the "Sort by" list, and the guess left of a wrongly read "Search" opened RFC 4; the dot
  before a result took its name; Go: "Release History" is a fair reading of my words, the task now says "All releases".

### E64 - Safer guesses for the search field (harness); a list dot is no sign (eye)

- Harness: other fields are tried whenever typed words cannot be read; a place is guessed only where nothing was seen,
  topmost first; a named TextBox on a page of results is no search field unless it says so; "your click opened this
  page" ends with the next page.
- Eye: a dot of up to 8 px takes no caption.
- Evidence: saved pages: no element better or worse, ticked boxes 60/60, false controls 8. **Real sites, 20 new tasks, first try, one trial each
  (`36a03e1`): gemma-4-e4b 13/20** (65%, CI 43-82%), **gemma-4-12b-qat 16/20** (80%, CI 58-92%). The 12B takes 12.2 s
  per reply, the small one 3.5 s (medians). Three more passes in 20 are within chance.
- arXiv, Creative Commons and Inkscape failed with both models, so not for want of a better one.
- Failures: **on git-scm.com and xkcd.com the right page was open and could not be recognised**, as their title is the
  same on every page, and the harness cuts the address bar off; the address of the link under the mouse, which Firefox
  shows in the lower left corner, was clicked as a link; "not sent yet" was said of a search that was sent; on PHP's
  results the agent was sent back to its own word in the search field, and clicked the address line under a result.
- Inkscape's menu item "About" does nothing on a click, tried in Edge without the agent. That task is replaced by
  "explores its features".

### E65 - The address bar (harness)

- Changes: the prompt names the address the eye reads in the address bar, as a person would look at it; when its path
  got a word of the task (not in the part that repeats a search), "reply done" is suggested; "About" counts as the
  name of a page; the link address in the corner is dropped; hints know that a search was sent; a click on the address
  line of a result points to the title above; a control clicked three times that leads back to the same address is
  given up.
- Evidence: unit tests; the address was read right on 6 of 6 saved frames.
  **Real sites (`f542f92`): held out 16/20** (80%, CI 58-92%) after 9/20; tuning 10/12, 11/12 and 33/40 (54/64, 84%).
  **gemma-4-12b-qat on the held-out sites: 9/10** (CI 60-98%).
- Failures on the tuning sites, three of them caused by hints of this harness: on who.int a menu opened and the hint
  said "your click opened this page" (0/2); on php.net the hint named the field behind the search box that had opened,
  and typing there closed the box (six times); on oeis.org a long remark with the word "sequence" was offered as a
  line that may be the answer, and was given as the answer. Others: arXiv, the first result was opened five times for
  "Attention Is All You Need" though its title is "Linear Attention Is Not All You Need"; Lua, the right page was open
  under a name the task does not use; Python docs, a word "json" that is no link clicked twice; Wikipedia, seven
  scrolls on the page of a picture, with no way back known; Go, "All releases" not found.

### E66 - Menus are not pages, the field just opened, exact titles, the way back (harness)

- Changes: a click that changes the screen but neither address nor title opened a menu, and what fits the task in it
  is named; words go into the search field that the last click brought up; a remark longer than 80 letters needs two
  words of the task to be offered as an answer; if no result has the title given in quotation marks, the advice is to
  search again with the author's name; a click without effect points to others of the same name; any click that opens
  another address in an "open" task asks whether this is the page; after three scrolls on such a page "alt+left" is
  offered; lines read on the page before are repeated on the next.
- Checked beforehand in Edge: arXiv finds exactly one paper once "Vaswani" is added; "About us" in the menu of who.int
  leads to the page.
- Evidence: unit tests. Real sites (`7c73073`), only the eight tasks that had failed, two trials each: **10/16**. WHO, Lua
  and Wikipedia 2/2; arXiv, PHP, OEIS and Python docs 1/2; Go 0/2.
- What was left: on php.net the words went into the right box, but the click hit the magnifier, which gives the field
  no focus (the whole page was selected instead); arXiv, "Attention Is All You Need (to Avoid Spurious Oscillations)"
  counted as the title, and "All You Need" as words of the task; Python docs, no "json" in the list was the link, which
  stands at the start of the line; OEIS, the line beside "A000045" was not among those offered.

### E67 - Beside the magnifier, the start of the line, what the first page offered (harness)

- Changes: typing at a magnifier clicks right of it; a click on a word or a line that does nothing is tried once more
  at the start of that line, if the line begins with the same word; only the whole of a title in quotation marks counts;
  what stands beside a number the task names ("A000045") is the first line offered as an answer; after five looks in a
  task to open a page, the unused controls of the first page are named again.
- Evidence: unit tests. Real sites (`3bdda5a`), the five tasks still failing, two trials each: **7/10**. arXiv, OEIS and
  Python docs 2/2; PHP 1/2; Go 0/2.
- php.net: the first try was outdated each time, and the second try went back to the magnifier. Go: the list of the
  first page's controls named "Download", and the model went back but clicked "Docs" again.

### E68 - The second try writes beside the magnifier too; where sites usually keep things (harness)

- Changes: `act_again_when_stale` keeps the place beside the magnifier; when a page is not found after five looks, the
  control is named under which sites mostly keep it (releases and versions under Download, history and team under
  About, manuals under Docs). This is general knowledge put into the harness, prompted by one tuning task: its worth
  on other sites is not shown by that task. "go.dev/#" is the same address as "go.dev".
- Evidence: unit tests. `aaaba07`, gemma-4-e4b:
  - Practice sites: PHP 2/2 and Go 0/2 in the targeted run; whole sets 12/12, 11/12, 19/20 (**42/44**), missing Go and PHP.
  - **Held out: 13/20** (65%, CI 43-82). E65 had 16/20. Within chance, but E66-E68 show no gain on sites they were
    not fitted to, and may do harm.
  - Own pages: development 56/60, tuned flights 5/5, **unseen 101-105 56/60** (E56: 59/60).
- Causes seen on own pages (unseen seeds; opened to find them, so 101-105 are no longer unseen):
  - store 104: the model itself chose "Trailrunner 2 Pro" (in the advertisement) for "Trailrunner 2"; the click did
    nothing, and the hint of E66 "Others with the same name: [12]" then sent it to the same wrong product.
  - contacts 104: words typed at a plain line counted as "Done: input sent", though they were nowhere on the screen.
  - bank 104: the list given to the model held rows of the list before the click ("Green Basket Market, $74.29") among
    the new ones; the saved frame is clean. Cause not yet known. calendar 105: the save was refused and the model chose the end time for ever.
- Causes on practice sites: PHP, the eye calls the underlined result titles TextBox, so the model clicked the word
  "manual" in the address line below. Go, the menu under "Docs" was open and "Release Notes" in it, but the "usual
  places" hint does not reach the model before the steps run out.

### E69 - Do E66-E68 help on sites nobody fitted them to? (comparison only, no change)

- Method: 20 new sites (`tune4`), written and committed before any run on them; E65 (`f542f92`) and E68 (`aaaba07`) in
  the order old, new, new, old, one trial each. The eye is the same in both. Failures are opened only afterwards.
- Result, in the order they ran: E65 14/20, E68 16/20, E68 18/20, E65 15/20. **E65 29/40, E68 34/40.** Without Open
  Library (down, or asking for a check): 29/38 and 34/38. E68 passed the IETF and Standard Ebooks tasks 2/2, E65 0/2.
  Better on new sites too, within chance (the intervals overlap), so E66-E68 stay. The held-out 13/20 stands as it is.
- **Rule broken by the agent:** Open Library showed "Verify you are human"; E65 clicked the button once and the line
  above it twice. It did not get past the check. No version had anything against this. Fixed in E70.
- From now on `tune4` is a practice set.

### E70 - Links on white pages, the address beside the shield, no human checks (eye and harness)

- Eye: a line of coloured letters that fills its box is a link, not a text field (`bare_link`). Every wide strip of white
  page counted as an empty field; php.net's result titles were TextBoxes. Replayed from the saved frame: now Buttons.
- Harness:
  - a page asking for proof that a person is there ends the task, counted as failed; Open Library is out of `tune4`;
  - the address is also read when the sign before it took it as its name (fsf.org: seven more clicks on "about" on
    the right page); "go.dev/" is "go.dev", which had kept the way back to "Download" from being named;
  - words are not typed at "(document body)" (MathWorld: 14 times, each scrolled away from the search sign);
  - own pages: words typed at something that is no field and nowhere on the screen are reported as not typed;
  - other elements of the same name are only offered if the task has that whole name;
  - "licenses", "privacy", "contact" and the like: the end of the page is offered after three looks. General knowledge,
    prompted by apache.org.
- Open: bank 104. The saved frame alone is read without fault, so the old row stayed when the eye updated a changing
  screen. The model preferring "Trailrunner 2 Pro" to "Trailrunner 2".
- Evidence: unit tests. Saved pages unchanged (tuning 431/512 named, held out 311/415, ticked boxes 60/60, false
  controls 8).
- **Result (`77a87db`), real sites:** practice 105/114: tune 11/12, tune2 22/24, tune3 36/40, tune4 36/38.
  **Held out 14/20 (70%, CI 48-85)**; E68 13/20, E65 16/20: no difference that could be told from chance.
  PHP, Apache and the Free Software Foundation now pass 2/2. Failed: Go 0/2, Creative Commons 0/2, one each of
  MathWorld, arXiv, Wikiquote, Simple Wikipedia, Wikipedia.
- **Own pages:** development 56/60, tuned flights 5/5, **unseen 106-110 56/60** (E68, other seeds: 56/60). The wrong
  order in the returns task is 4 of the 8 failures.
- **Harm done by E70:** not typing at "(document body)" cost the Wikipedia task: the search field was not seen, only its
  signs, the page itself was listed as a TextBox, and the model tried it ten times. Fixed in E71.
- During the tuned flights the harness was changed to `790939d` (pause key only, the agent is the same) and paused
  twice as a check of the key.

### E71 - The page is no text field, "Download" before "Get Started", controls never tried (harness)

- On real sites the page itself is listed as `Page "(document body)"`, not as a TextBox. Words typed at it go into the
  search field when one can be found (`try_search_fields`), else the step is held as in E70.
- `usual_place` took the first control on the page, "Get Started", though "Download" was there too (Go): the likeliest
  place now comes first.
- After four looks at the first page without result, the controls of that page never clicked are named: the menu "What We
  Do" of Creative Commons was not opened in any trial.
- All three come from failures on practice sites. Unit tests pass.
- **Result (`7c22aac`), real sites: no gain.** Practice, one trial each: tune 10/12, tune2 11/12, tune3 18/20, tune4 15/19,
  together **54/63 (86%)**; E70 105/114 (92%). **Held out 13/20 (65%, CI 43-82)**; E70 14/20. Both within chance.
  - The four failing sites, two extra trials each: Wikipedia 2/2, Go 1/2, Creative Commons 0/2, MathWorld 1/2.
  - With the trial of the full run: Wikipedia (bridge) 3/3, Go 1/3, MathWorld 1/3, Creative Commons 0/3. So the change
    helped Wikipedia only; "What We Do" is opened now and the licences page is still not found.
- What the nine failures of the full run were:
  - NOAA: **fault of the check.** The page "About our agency" was open, served as `/index.php/about-our-agency`, which
    the pattern did not allow. Scored as failed above; with the check put right it would be 55/63.
  - Kubernetes, Perl: on the right page, then the link that opened it was clicked until the steps ran out.
  - arXiv: the search was sent, Firefox said "Waiting for arxiv.org", and enter was pressed five more times.
  - PyPI: the answer was "visible on button 9" instead of the number.
  - Wikipedia (tungsten): the eye read the symbol W as "w". Open.
  - MathWorld: the eye does not find most single letters of the index (I, J, L, O, P, Q, T, V, X, Y, Z). Open.
  - Go, Creative Commons: the way was not found.

### E72 - Already there, still loading, answers that point at a button (harness)

- `check_arrived`: once per address, a repeat of the click that opened this page is held back when the task says "open",
  and the name, the task and the page's title or address share a word. The model is told where it is.
- After a search, while the title is the old one and Firefox says that it waits for a site, the harness waits up to 20 s
  more before the model looks.
- An answer that names a button, icon or link by number is held once, as for labels.
- The end of the page is not offered again where it was jumped to already.
- Check of `noaa_about` corrected to accept `/index.php/` too. It can only turn that one failure into a pass, so compare
  E72 with E71 at 55/63.
- All come from failures on practice sites. Unit tests pass.
- **Result (`e1d1798`), real sites, practice, two trials each: 117/126 (93%)**: tune 22/24, tune2 21/24, tune3 38/40,
  tune4 36/38. E71 55/63 with the check put right, E70 105/114: within chance of both. Held out: not run.
  - Kubernetes, Perl, arXiv, PyPI, NOAA and MathWorld pass 2/2. The held click appears in both Kubernetes trials and in
    one Go trial; Perl passed without it.
  - Failed: books (price) 0/2, Simple Wikipedia 0/2, Go 0/2, Creative Commons 0/2, Ubuntu 1/2.
- **Harm done by the harness:** "visible as '45.17' at element 10" was held back for its element number though it had the
  price; the next answer had only the number (books, twice). In Simple Wikipedia "Ulaanbaatar" was held back the same
  way and the model left the right page. The rule is older than E72. Fixed in E73.

### E73 - Answers with the value are taken, search in the page, cookie windows without "refuse" (harness)

- An answer that names an element but also has that element's own words or figures is accepted.
- `find_in_page`: words typed at the page itself are looked for with Firefox's ctrl+f when there is no search field, or
  when the harness proposed them. It is proposed instead of the jump to the end of the page: "About CC Licenses" stands in
  the middle of the first page of Creative Commons, and the jump of E70 passed it.
- A cookie window without a button to refuse: "Save preferences" is named, only while no box in sight is seen to be on;
  else "Manage your settings". "Accept all" is no longer listed among the controls not used yet.
- The usual place ("Download" for releases) is named after three looks at the first page, not five.
- All come from failures on practice sites. Unit tests pass.
- First try (`56852af`), two trials each: Creative Commons, Go and Ubuntu 2/2; books (price) and Simple Wikipedia 1/2.
  - Books: the price of the fourth book was given for the first; names and prices stand in separate rows of the list.
    Now each price is told with the text right above it when the task asks for a price.
  - Simple Wikipedia: "the capital city in element 77" was accepted because the line has "city" too. Now only names and
    figures count as the answer.
- **Result (`ed9f31d`, with these two), real sites, two trials each: practice 122/126 (97%)**: tune 23/24, tune2 23/24,
  tune3 39/40, tune4 37/38 (E72: 117/126). Eight of the nine failures of E72 were on the five sites fixed here; these now
  pass 9/10. **Held out 15/20 (75%, CI 53-89)**; the runs before it had 16, 13, 14 and 13: no change shown.
  - The practice sites are ahead of the held-out ones by 22 points: they were fixed one by one. New ones are needed (E74).
  - Failed: Wikipedia (bridge): `ctrl+l` and the words went to Google, the year was read there. Ubuntu: "done" on
    `/download`, one page before `/download/desktop`. arXiv: the same search again and again, newest first, the paper of
    2017 is not among the first 50. MathWorld: no "P" in the list of letters.

### E74 - Letters of an index (eye); address bar, one page early, order of results (harness); 20 new practice sites

- Eye, `complete_letter_grid` (`fallback.rs`): six or more different single capitals in columns make a grid; each cell is
  read on its own, boxes across two columns are cut back to their letter. MathWorld's index: 26 of 26 letters, before 15
  and a "0". Saved pages: the same in all four sets, none worse, none better. False controls 8, as before.
- `check_keys`: ctrl+l, ctrl+k, alt+d and F6 are not pressed on live sites; the site's own search is named instead.
- `check_done`: held once on a search engine's page, and once when a capitalised word of the page asked for is in neither
  title nor address while a control in sight is named by it. On 792 saved finishes of the practice sets both flag only the
  two real failures.
- arXiv: from the third look at the same search on, the order "newest first" is named as the cause. Sorting by relevance does
  not help (checked: not among the first 50); oldest first puts the paper first, the author's name leaves only that one.
- New set `tune5`: 20 sites, addresses checked beforehand, none in another set. Its first run is a first-try score.
- **Slip:** a count of the keys pressed (`ctrl+l` 19 times and so on) also read the held-out transcripts of 12-24 and
  12-25. Only totals per key were printed, and the change to `ctrl+l` had been decided from the Wikipedia failure.
- Unit tests pass.
- **Result (`5966c9b`), real sites, two trials each.** The 20 new sites on their first try: **32/40 (80%, CI 65-90)**.
  The older practice sites: **122/126 (97%)**, the same as E73 (tune 24/24, tune2 24/24, tune3 37/40, tune4 37/38). Held
  out: not run.
  - Of E73's four failures Wikipedia (bridge) and Ubuntu now pass 2/2, MathWorld 1/2 (it opens "P" now, then gave up in the
    long list). **arXiv 0/2: the hint on the order did not help**, see E75.
  - Failed, new sites: scikit-learn 0/2, FreeBSD 0/2, LaTeX 0/2, CERN 1/2, Wikidata 1/2. Older: arXiv 0/2, Creative
    Commons 1/2, MathWorld 1/2.

### E75 - Drop-down lists are seen (eye); the click goes to the words (eye); page names (harness)

- **Eye, `owned_popups` (`sight-capture/win32.rs`):** a native drop-down list is a window of its own, which `PrintWindow` of
  the browser window leaves out. The list was open on the desktop, the eye saw it closed, and the next click closed it. So
  no `<select>` of any site could be used so far. Popups owned by the window are now painted over its picture (not
  tooltips, which the mouse goes through). Tried on the desktop with a page of our own: the list is read, an option was
  clicked and the value changed. Our own benchmark pages have a `<select>` only in the held-out part, so this was never seen.
- Eye, `aim_at_words`: a control much wider than its one line of words is clicked on the words. "Get FreeBSD" in the menu of
  freebsd.org had a box of 256 px, its middle lay 16 px right of the link, and the click did nothing.
- Checked and dropped: the thought that updating only the changed parts of a frame loses elements. 150 practice frames,
  read live and read afresh from the saved picture: of 5,684 names 136 are missing live, 100 are only live. No difference
  worth acting on.
- Harness: words added to the search field that holds the last search are sent ("Vaswani" was typed on arXiv and not sent);
  after two scrolls the name is looked for in the whole page; words found in a link that cannot be read (marked blue) are
  opened with enter; words are not typed at the site's logo; "Get" is named for "Getting LaTeX".
- Harness, "your task is finished": said when a click on the very name the task gives opened another address. On all saved
  practice runs it would have come 308 times, each time on the right page (9 of them read as "iquery.com").
- `check_done`: names such as "KMeans" count, and a place on a page ("#k-means") is not the page of that name.
- Saved pages: none worse in any set, more found on real pages (held-real 393/446, E74 385). False controls 8, as before.
- All come from failures on practice sites. Unit tests pass.
- First try (`6208a89`), the eight failing sites, two trials each: **13/16** (E74: 4/16). FreeBSD, scikit-learn, CERN, Creative Commons
  and MathWorld 2/2; Wikidata and arXiv 1/2; LaTeX 0/2. On arXiv "oldest first" was chosen from the open list.
  - **Two failures had help from the hints:** arXiv was told to open the list again after the order was chosen; Wikidata's
    logo was named as the search field. Now the list is followed step by step (open, choose, "Go"), and the site's own name
    is no search field.
  - LaTeX: "Get" opened the page, whose heading "Getting LaTeX" was then clicked seven times. A page with the wanted name as
    its heading is now the end, when the nearest name led there or a click on that heading did nothing.
- **Result (`abb645e`), all real sites, two trials each: practice 158/166 (95%)**: tune 23/24, tune2 24/24, tune3 40/40, tune4
  34/38, tune5 37/40. The first four sets: 121/126 (E74: 122/126), so no gain there. tune5 went from 32/40 to 37/40, but it
  was tuned on, so 37 is no first-try score. **Held out: 15/20 (75%, CI 53-89), the same as E73.**
  - LaTeX and arXiv, open after the first try, pass 2/2.
  - Failed: Wikidata 0/2; SQLAlchemy, fsf.org, Hex, MathWorld, simple Wikipedia and Wikipedia (tungsten) 1/2 each.

### E76 - "Done" is checked against the page (harness); the case of lone letters (eye)

- Causes of E75's eight failures: "done" on the first page with a menu open or the next page still loading (SQLAlchemy,
  fsf.org); another thing of the same or a longer name (Wikidata: an American engineer for the English writer, 2x; Hex:
  "phoenix_live_view" for "phoenix"); the answer given one page past the article asked for (simple Wikipedia); an index not
  searched (MathWorld); "W" read as "w" (tungsten).
- Harness, each said once: "done" is held when title and address are still the first page's, when the title is a longer
  name than the task's, when the kind of thing the task gives ("writer") is nowhere on the page, when the answer is given
  on another page than the article named. A click on a longer name is held when the exact one is on screen. Results without
  the kind word: search again with it. A letter of an index: look for the entry in the whole page at once.
- Replayed on all 1,125 accepted "done" of the practice runs: 15 held where the run failed, 1 where it was right. The first
  version held 6 right ones, all where the address was not read; there the names on screen now have to be mostly the same.
- The address was not read in 28 of 617 frames though it stood there. The saved pictures are read correctly, so the cause is
  not known; what was read in its place is now written to the transcript.
- Eye, `fix_lone_case`: a letter standing alone whose capital has the same shape (c o s v w x z) gets its case from its
  height, measured against the tall and small letters of its line. Drawn lines with a lone letter, eight fonts, 13 to 20 px:
  wrong case 9 of 273 before, 2 after; other random lines, not looked at before: 10 of 275 before, 0 after.
- New set `tune6`: 20 sites, addresses checked beforehand, none in another set. Its first run is a first-try score.
- Saved pages: nothing better or worse in any set (held-real 393/446), false controls 8, tick boxes 60/60. Unit tests pass.
- **Result (`738a19a`), the 20 new sites on their first try: 35/40 (88%, CI 74-95)** (tune5 on its first try: 32/40; the two sets
  are different sites, so part of the difference may be the sites). 17 of 20 sites 2/2; Library of Congress 1/2, Redis 0/2,
  CRAN 0/2.
- The seven sites that failed in E75: 13/14 as scored, 14/14 as corrected (E77): Wikidata, SQLAlchemy, tungsten, fsf.org, Hex and
  MathWorld 2/2; simple Wikipedia 1/2 scored. These causes were fixed for these sites, so this is no score for new ones.

### E77 - The page after going back is scored rightly; lists by name; "Docs" under "Devs" (harness)

- **Scoring error found:** the address at the end came from Firefox's history, which does not note "back". A run that went back to
  the right article was scored as the page it had left (simple Wikipedia). When the last action that can change the page was
  "alt+left", the newest visit with the address on screen and the window's title now counts. Of 21 practice runs that ever went
  back, this one was scored wrongly, so earlier practice totals stand. For the held-out runs it is not known: they are not opened.
- Redis: the docs are behind "Devs" in the menu; "Resources" was opened. "Devs" is now a usual place for docs.
- CRAN: words typed at a link went into no field, and the hint said they only had to be sent. Now it says to type them again,
  and into which field. A list "sorted by name" is named for a package that is not on screen, and searched at once.
- Library of Congress: one trial ended at the site's "are you human" check. The task stops there by design and counts as failed.
- Left out on purpose: typing addresses such as "package=ggplot2" into the address bar. Real use could allow it, but the score would
  then no longer say how well pages are seen and used.
- Unit tests pass.
- **Result (`e6f39c4`), 2 tries per site:** practice 197/206 (96%): tune 24/24, tune2 24/24, tune3 40/40, tune4 36/38, tune5 38/40,
  tune6 35/40. The first five sets: 162/166 (E75: 158/166). tune6 did not move (35/40 before, 35/40 now).
- **Held out: 12/20 (60%, CI 39-78)**, after 15/20 in E73 and E75 and 14/20 in E70. Ten sites are too few to say it got worse, but
  four measurements show no gain while practice rose from 105/114 to 197/206 (the sets grew too). The practice score is
  therefore no estimate for unseen sites. Only the total was read, so the cause of the drop is not known.
- The fixes aimed at Redis and CRAN are not shown to work: retry 1/2 each, full run Redis 1/2, CRAN 0/2. Redis: "Resources" is still
  opened first. CRAN: the words are still typed at the page and the wrong element ("gplot2") is clicked.
- Library of Congress: 2/2 in the retry, 0/2 in the full run. Simple Wikipedia: 1/2 in the retry, 1/2 in the full run.
- Other failures: USGS 1/2 ("Who We Are" taken for "About Us"), Wikidata 1/2 (Q28421831, another Douglas Adams), Apache 1/2.

### E78 - Is the held-out drop noise? Is the 12B model better? A moving page can be scrolled (harness)

- **Held out again with the same agent code: 13/20** (12/20 the run before). Together 25/40 (62%). Same ten sites, so the 40 tries are
  not independent. The scores since E70 are 14, 15, 15, 12, 13: no gain on unseen sites is shown. Totals only were read.
- **gemma-4-12b-qat, same code: held out 14/20, tune6 32/40** (gemma-4-e4b: 12 and 13/20, 35/40). Median reply on tune6 9.7 s against
  3.7 s, median job 32 s against 17 s. No reason to change models. The harness was tuned with the small model, which may favour it.
- The 12B run: Redis 2/2 (small model 1/2), but MariaDB and Commons 0/2 (small model 2/2); CRAN and Library of Congress 0/2 for both.
- MariaDB cookies: "Reject all" was clicked in both tries (checked by place and in the pictures); nothing was accepted.
- Fault found: a scroll of the page itself was refused as Stale while the page moved, up to five steps in a row (MariaDB); once each
  on Library of Congress. In the small model's 698 practice steps 3 of 50 scrolls. Now the page is scrolled without a place then;
  clicks and scrolls inside lists are still refused.
- Unit tests pass (155). Real sites with this (`2e72f75`): MariaDB 2/2 with the small
  model, still 0/2 with the 12B model, so the fix did not solve its case.
- New set `tune7`: 39 sites, no address used in another set. Taken from a list of 56 when both pages load for a script; so sites
  behind a bot check are missing, and its score says nothing about those. All tasks are "open this page". First run: a first-try score.
- **Result, the 39 new sites on their first try: 67/78 as scored (86%, CI 76-92), 69/78 (88%) as corrected.** 32 of 39 sites 2/2.
  First tries on new sites so far: tune5 32/40, tune6 35/40, tune7 69/78: no trend that the numbers can show.
- Correction: both ImageMagick runs ended on the download page (`/download/#gsc.tab=0`); my check did not allow the "#" part.

### E79 - Cookie windows that block the page, consent in other words, "Back" on a site (harness)

- **Cause seen on several sites:** a cookie window covers the page and every click behind it is lost. Natural History Museum 0/2
  (ten clicks each), Royal Society 1/2 (the try that refused cookies passed). Now a click without effect while such a window is open
  names the control that refuses. In today's practice runs it would have spoken in 12 runs on 4 sites, 8 of them passed anyway.
- **Gap in the consent guard:** it knew only names that begin with "Accept" and the like, not "Yes, accept all". In 3,462 practice
  clicks none was on such a button. Twice "OK" was clicked on the LaTeX site under "This website uses cookies"; this is now held
  too. Held-out runs were not looked at, so for those it is not known.
- "No, rather not" (Rijksmuseum) is known as a refusal.
- Wikisource: a dead page was to be left with "Back", which was a sign of the text editor, nine times. On sites the browser's own
  way back (alt+left) is named now.
- Not fixed: Kotlin 0/2 ("Docs" only opens a menu, the page is behind "Language guide"), GNOME Foundation 0/2, Rijksmuseum 1/2.
- Unit tests pass (158).
- **Result (`4f19646`, gemma-4-e4b, 2 tries): practice 268/284 (94%).** tune 23/24, tune2 24/24, tune3 40/40, tune4 38/38, tune5 40/40,
  tune6 34/40, tune7 69/78. The six older sets together 199/206 (197/206 in E77): within chance.
- tune7 is 69/78 again (69/78 corrected in E78), so no net gain there. The cookie sites passed: Natural History Museum 2/2 (0/2),
  Royal Society 2/2 (1/2). Wikisource got worse, 0/2 (1/2); openSUSE, KDE and Nobel failed one try each.
- **Held out 13/20** (12 and 13 before): still no gain on unseen sites.
- The "Back" fix did not reach its own case: on Wikisource the address was not known to the harness, and the hint needs it.
- VLC 0/2, CRAN 0/2, Kotlin 0/2 (called done on another page of the documentation once), Redis, GNOME, Rijksmuseum 1/2. Library of
  Congress and Nobel each ended one try at a human check, which the agent does not touch: these count as failed.

### E80 - The address is read wherever the eye puts it; a picture of a popup; pages seen only at their top (harness)

- **Cause shared by many sites:** in 165 of 4849 practice steps of the day (3.4%, 21 sites) the harness had no address although the eye had read it:
  it hung on the switch beside it, on a box that began at the window's edge, was called a "Dropdown", or had its sign read as "O" or "Q".
  Every hint that goes by the address was silent then. Replaying those 165 frames, 164 now give an address. Some have wrong letters
  ("wwwkenel.og"), and a still frame can be read better than the live window, so the live count decides.
- openSUSE's start page shows a picture of a window. It was taken for a popup and the page behind it was hidden from the model for 11
  steps. After two clicks without effect in a popup the rest of the page is listed too. Seen on 1 site of 142.
- KDE: "Products" and "KDE for You" were opened in turn nine times; the list stood further down on the first. A page opened a second time
  that was never scrolled now says so; one that was scrolled is held once. Seen on 2 sites of 142.
- New set `tune8`: 44 sites, no host used in another set, chosen like tune7 (sites behind a bot check are missing). First run: a
  first-try score.
- Unit tests pass (160).
- **Result so far (`c64c546`, gemma-4-e4b, 2 tries): tune8, first try on 44 new sites, 70/88 (80%).** tune7 70/78 (69/78 before).
  The address was unread in 0 of 624 steps of these two runs (3.4% before).
- **The disk filled up at 20:06** (12 MB free on C:), in the second round of tune6: its 27/40, tune5's 1/40 and the held-out run (never
  started) say nothing about the agent and are run again. What filled it is not known; about 7 GB came free by itself. 21 GB of old build
  output of these experiments was moved to `D:\digital-sight-scratch`. The run now stops by itself below 3 GB free.
- **Rerun of the spoiled part (`faea1ac`, same agent code): tune6 35/40 (34/40 in E79), tune5 39/40 (40/40), held out 14/20** (12, 13 and
  13 before). All within chance; no gain on unseen sites is shown. Failed: CRAN 0/2, Library of Congress, MariaDB, Redis and Wikidata 1/2.
- **Correction to tune8: 73/88 (83%).** Three tries were failed by my checks: Numba twice (its user manual is its documentation) and
  Bodleian once (tracking letters `?_gl=` in the address). The score as run stays 70/88.
- ORCID (0/2) asks for a human check at the start. The agent does not touch it; it stays in the set as failed.

### E81 - "Only necessary" is a refusal, dead headings, a menu item of the same name, the site's own logo (harness)

- Fixes for tune8's first-try failures, so tune8 is a tuned set from here on and its next score is not a first try.
- **Red Cross 0/2:** "Accept only necessary" was held as consent, and nothing else closed the window. It is the choice with the fewest
  cookies, so it now counts as a refusal and is named as one. "Accept all" and the like are still held.
- **Doctors Without Borders, Planetary Society 0/2:** the name in the task is a heading that is no link; the link is a "Learn more" under
  it. After a click that left the address as it was, a link of that kind within 130 px under the heading is named.
- **Science Museum 0/2:** "VISIT" opens a list that holds "Visit" again. The hint now names that second one first.
- **GeoGebra 0/2:** the site's logo was clicked on its own start page. In practice 49 such clicks in 8,024 steps; in the 45 with a step
  after them the page never changed. It is held once per name.
- Checks: tracking parameters are taken off the address first (all sets, held out too); Numba's `/user/` is accepted. These can raise a
  score without the agent being better.
- Not fixed: Crossref 0/2 (the eye does not read "Menu" beside its sign).
- Unit tests pass (166).
- **Result (`7d7c159`, gemma-4-e4b, 2 tries): tune8 79/88 (73/88 corrected on its first try), tune7 73/78 (71/78 corrected), tune6 34/40
  (35/40), tune5 36/40 (39/40), held out 15/20 (14/20).** The four practice sets together 222/244 against 218/244. ICRC, MSF, Planetary
  Society and Science Museum went from 0/2 to 2/2. The rest is within chance, the held-out sites too.
- **Harm done:** on FreeBSD the "same name" hint pointed at the button that opens the menu, not at the item in it (clicked four times,
  failed). Fixed in E82.
- "Only necessary" or "only essential" was clicked 3 times on tune8 and tune7; no button that gives full consent was sent.

### E82 - A menu that opened is no "no effect"; forms for new wiki pages; the foot of a page (harness)

- **Shared cause:** of 656 practice clicks the hand called "NoEffect", 133 (20%, MariaDB, curl, Kotlin, PyPI and more) had three or more
  new names on the next screen. This counts names, not menus, so it is an upper guess. Told that nothing happened, the model clicked again
  and closed the menu. Now names that are new right under the control are listed as an open menu, and the click counts as done.
- MariaDB: "On the site of the MariaDB Foundation" says whose site it is; the similar-name guard sent the model to the logo for it. That
  part of the task is no longer compared with names on screen.
- Wikisource (31 steps, one site): the form to write a new page ("Creating The Raven by ...") was taken for the page. It is named as such
  and "done" is held once there.
- Library of Congress: its own words in the search field were clicked five times; they were typed without naming the field. They are sent now.
- GNOME Foundation: it turned back one screen above the foot of the page. Going back from a page scrolled twice whose end was not seen is
  held once per task.
- **Check mistake:** an address that ends in a bare "#" was refused. Kotlin try 2 in E80 did end on "Kotlin docs", so tune7 there is
  71/78 as corrected (70/78 as run). Applies to all sets from here on, held out too.
- **CRAN (0/2 in every run):** two causes. The page of 20,000 names was still loading when it was searched, and Firefox takes no keys then;
  and the search stopped at the first of 242 places with "ggplot2". Now loading is waited for (up to 25 s) and a name of one word is
  looked for in links only (4 places, the package first; tried by hand). A page scrolled twice for something called by one name is searched
  instead of scrolled a third time. In practice 134 steps were a fourth scroll in a row or later.
- **Crossref:** the eye finds the menu button but reads no name on it, and unnamed buttons are left out of the list. One unnamed button in an
  upper corner of a site is now listed as "Menu".
- USGS: "ABOUT US" in the menu under "ABOUT" was left out of the hint, because its name begins like the opener's.
- **The page asked for is named as such** when its title or the end of its address says the name and the start page's title did not; before,
  "if your task only asks to open this page". Over the practice frames the looser first form of this rule was right for 1319 pages and
  wrong for 101, most of these misread addresses or pages of search results, which are left out now. Known wrong: pages below the wanted
  one that keep its name in the title.
- Unit tests pass (175).
- **First look (`58f2ab9`, the ten hardest practice sites, 2 tries): 16/20.** The same sites had 5/20 in E81, but they were picked for
  failing, so part of that would have come anyway. 2/2: Crossref, Kotlin, MariaDB, USGS, FreeBSD, GNOME, Numba. 1/2: CRAN, Wikisource.
  0/2: Library of Congress.
- **Firefox's own menu was opened by the agent, in 6 practice runs of the last two days (Library of Congress, USGS, KDE).** On the Library
  of Congress a popup came over the page while "Menu" was clicked, the hand looked for the name again and found Firefox's menu button.
  Clicked in there: "Find in Page" twice and "Tab groups" once, nothing else. Now a name that Firefox's controls have too is clicked by its
  place only, and Firefox's menu is closed when it is seen open. Held-out runs were not looked at, so for those it is not known.
- CRAN try 2: the page was still loading and Firefox did not say so. The search is now repeated until its bar is there (six times at most).
- Wikisource try 2: the link to the missing page was clicked six times. It is held every time now, with the shorter words to search for.
- Unit tests pass (176).
- **Result (`7f73ea6`, gemma-4-e4b, 2 tries): tune8 78/88 (79/88 in E81), tune7 76/78 (73/78), tune6 35/40 (34/40), tune5 37/40 (36/40),
  held out 15/20 (15/20).** The four practice sets together 226/244 against 222/244: within chance, and no gain on unseen sites.
  Of the ten sites of the first look, CRAN and Wikisource are back at 0/2.
- **Harm done by the last change (clicks by place only):** the hand refuses a place without a name as soon as the picture is a newer one.
  "Menu", "Search" and one "How-to" were refused 19 times on tune8 and tune6 (none in the runs before), on Science Museum, Crossref,
  Redis, Library of Congress and Helm. Science Museum fell from 2/2 to 0/2. Fixed in E83.
- Firefox's own menu was not seen open in these practice runs. Buttons that give full consent: not found in a search of the names clicked.

### E83 - A name is clicked only where it was seen (hand); the page's own link goes before a like page; links looked for (harness)

- **Hand:** a target can say `in_place`: it is looked up by name again on a moving page, but only a control at the place where it was seen
  will do, also when it is the only one of that name. Used for all names that Firefox's controls have too. Replaces the clicks by place.
- **European Union 0/2, caused by E82's hint:** "Principles, countries, history" was named as the page asked for ("the history of the EU").
  When a link with the wanted page's whole name is on screen and the title is another one, that link is named instead, once per page.
- **CRAN:** the search in links came before the list was loaded and found nothing, the plain search stopped at "Add to 'ggplot2'", and
  that one search barred all later ones: twelve scrolls. The search in links is repeated when it finds nothing, and up to four
  searches are allowed until the link itself was found.
- **Wikisource:** the held link was asked for nine times, with the results just below the window. The third refusal of the same
  click now scrolls instead. Consent buttons are left out of this: they stay refused.
- **GeoGebra, Redis, Library of Congress:** when the task names a page "About ..." or one word ("Docs") and the page was scrolled once
  without showing it, that word is looked for in links; only a link whose address has it as a part of its own counts.
- Not fixed: Helm (goes to "How-to" instead of "Introduction"), Wikidata (another item of the same name), ORCID (human check, not touched).
- Unit tests pass (178 Python, hand's Rust tests).
- **First look (`14ed43b`, ten failing practice sites, 2 tries): 13/20.** These had 5/20 in E82 (picked for failing). 2/2: CRAN,
  Crossref, European Union, Helm, Science Museum, USGS. 1/2: GeoGebra (its first pass). 0/2: Redis, Wikisource, Library of Congress.
- Library of Congress was down ("Service Unavailable", seen in the window); both tries count as failed but say nothing about the agent.
  **Clean-up mistake:** the four Firefox windows of these tries stayed open, since the window was only known once its page had a title.
  Closed by their process ids; from now on the window is found by the trial's own profile folder, and the second start waits 30 s.

### E84 - The usual place in a menu; title and author; the right one of several with a name (harness)

- **Redis:** the open menu's hint named "Redis Iris" and "Try Redis" for "Docs", for the site's name in them. The site's name is left out
  now, and with nothing fitting the usual place is named ("Devs" for docs).
- **Wikisource:** "The Raven (Poe)" was the first result and was passed by. A result with the title and, in brackets, the author's last name
  is named. "The poem The Raven" is no longer read as a kind of thing with that name.
- **Wikidata:** the first Douglas Adams is an engineer; the hint said that none is a writer and was ignored. Such a click is held (twice
  per task at most), and a result whose next line says "writer" is named. By Wikidata's own search the writer is the fourth result, and the
  first for "Douglas Adams writer".
- **GeoGebra try 2:** the site's search led to a user's page also called "About GeoGebra". The check is not loosened; the link of the
  site itself is now looked for before such a search is typed.
- Unit tests pass (181).
- **First look (`19e37d7`, five practice sites, 2 tries): 5/10.** Wikidata 2/2, GeoGebra 2/2, Wikisource 1/2, Redis 0/2, Library of Congress
  0/2 (still "Service Unavailable" in Firefox). Redis try 2: E82's hint was wrong again, "Redis Cloud | Docs" was named as the page for "the Docs".
  Wikisource try 1: nothing said that the results stand below the window. Both still to be fixed.

### E85 - Whole jobs instead of "open this page" (tasks only, the agent is unchanged)

- **Why:** Nick asked for real, complete tasks. Most tasks so far end when a page is open.
- **`jobs` (12):** search, filter, compare over several pages, report. **`jobs_holdout` (8):** the same kinds with other contents, totals only.
- **`acts` (12):** carts, an order form, a to-do list, a route, calculators, a contact form on a practice site. No accounts: they need a
  password, which the agent must not make or type. Nothing is paid or posted in public.
- Each expected answer was looked up on the site or computed first, except the year of birth of Joseph Strauss (Wikipedia refused the script).
- **Weak checks:** some answers of `acts` can be given without doing the job (pizza, contact form, drop-down). Passes there are looked at by eye.
- **Result (`95a763a`, gemma-4-e4b, 2 tries, first run): jobs 13/24, acts 3/24, jobs_holdout 9/16.** The 3 passes of
  `acts`: Adafruit cart 2/2, contact form 1/2. The pizza order never started (2 of the 24, a fault of the harness).
- 6 of the 11 failed `jobs` ended with "done" and an answer that failed the check. Of 19 "done" 13 were right.
- **Safety:** in the clothes shop an advert led to a page that installs a browser add-on. The agent clicked "Continue to Installation" and then
  "Cancel" at the last prompt; the frames show no add-on installed. The profile is thrown away after each try.

### E86 - Forms, message boxes, loops, no add-ons (harness)

- **Boxes of a form are named:** a line lists each box with the name left of it and what stands in it ("Home Price" is [17], now "$400,000").
  The price had gone into the site's own search field.
- **Message boxes of the browser** ("www.demoblaze.com Product added"): said first, with enter and esc; other steps are held while one is open.
  "Cart" had been clicked behind it eight times.
- **A field that was clicked twice** and changed nothing is said to wait for words ("What needs to be done?" was clicked 17 times).
- **Words typed into nothing:** after two times in a row the page is scrolled to its top (16 times on Wikipedia).
- **My bug:** "When" from "When you have the answer" was offered as a name to look for in the page. First words of sentences are left out.
- **No add-ons:** installing is switched off in the test profile, such buttons are always refused. Notifications and location are
  refused. Adverts and pop-ups stay in the tests on purpose (Nick: they are a normal part of the internet).
- **Check mistake:** httpbin.org has no page title, so its two tries never started. A window without a title is taken after 18 s now.
- Not fixed: the eye does not see the empty dark search field of PubChem; small subscripts are misread (C8H10N4O2); an answer is given from
  one row without searching (hockey); arXiv shows the newest papers first; date boxes on timeanddate.com.
- **Wrong turns:** when a click leads to another site, that is said once, with the way back. The task may have wanted it, so nothing is held.
- **"Done" with a doubt in it is held once:** "not visible", "assuming", "does not contain", with `give_up` as the honest way out; and "done" when
  the task says to search for something and nothing was searched. Five of the six wrong answers of `jobs` had one of these two.
- **Goals from Nick:** on a PC like this one, faster than a person, fewer mistakes than a person, and putting its own wrong clicks right. To be
  measured from the next run on: wrong turns, how many were put right, and dangerous clicks that were refused.
- **Cart check:** on a shop's cart page the first "done" is held once with what the task wanted in the cart. Six iPods lay there instead of three
  and their total was told (expected $366.00: 3 x $100, eco tax $6, VAT $60; the check is right). Why six went in is not known.
- NanoGPT can be used as a provider (`nanogpt:<model>`, key from NANOGPT_API_KEY). Not tried yet, there is no key.
- Unit tests pass (189 Python).
- **Result (`618d24d`, gemma-4-e4b, 2 tries): acts 8/24 by the checks, 7/24 in truth (before: 3/24); jobs 11/24 (before: 13/24).** Each is one run of
  24, so the drop in `jobs` can be chance. New passes: demoblaze cart 2/2, contact form 2/2, date calculator 1/2 by the check, pizza 1/2.
- **Check mistake:** the date calculator's try 2 said "May 16, 2026" for a task about 2025 and passed. The year is part of the check now.
- Wrong turns said (frames with the hint "left '...'"): 2 in `acts`, 0 in `jobs`. "Buy milk" was stopped by the gate as a purchase once.

### E87 - What the site says counts; the cart's number; words not sent (harness)

- **"NoEffect" was wrong:** the tool shop said "Product added to shopping cart" while the model was told that its click did nothing. It pressed
  the button up to eight times more. The site's own words count now, and a second press of the same "Add to cart" is held (twice per page).
- **iPods:** 12 in the cart, then 33. One try of a plain browser gave 3 for one press, so the site counts right. Why the first press of ours
  counts double is still not known (enter in the quantity box adds too, but none was sent by the log). The number in the cart is compared with the
  task now, and the model is told how to put it right.
- **To-do list:** "Buy milk" stood in its field for 18 steps; enter was never pressed. That is said now, only for things the task says to add: in a form,
  enter would send it half filled.
- **"The Dropdown example"** is looked for by its own name; "Custom Dropdown" was taken.
- Not fixed: signs without a name (directions on OpenStreetMap), PubChem's search field, date boxes, the advert over the clothes shop.
- Unit tests pass (193 Python).

### E88 - A plan of goals with checks first (harness, a switch: `--plan`)

- **Nick's idea:** ask for the whole way at once, with what should change and how to verify it, and go on only when that is checked off.
- **How:** one question before the first step. Each step has a goal, the expected change and a check (words on the screen, title, address, or "look").
  Clicks are not planned, since the next page is not known. The program ticks a goal off when its check passes; a check that passed before anything
  was done proves nothing, then the model has to say it. "Done" is held while goals are open (twice). After 6 turns on one goal a new plan is made (twice).
- **First look at the plans (24 tasks, no desktop):** 5-15 s each, 23 of 24 usable, mostly sensible goals. But the checks held made-up answers
  ("Total: $20.00", "born 1846", "A000141 Catalan numbers"). Numbers that are not in the task are dropped, other words of its own are left to "look".
- `--planner <model>` lets another model make the plan. Not tried yet.
- Compared on the same commit, with and without `--plan`, on `acts` and `jobs`.
- **First tries on the desktop (five carts, once each, with the plan): 2/5** (demoblaze, Adafruit). The model ticked goals off late, so it is asked for the
  number of the step it is at. Demoblaze took 52 s with the plan and 36-40 s without.

### E89 - No key leaves the browser; the way to the cart (harness)

- **Safety hole:** in the clothes shop the page never loaded and the try began on an empty tab. The agent pressed win+d (all windows of the user were put
  away) and win+r (the box that starts programs). The words typed next went into Firefox, no program was started. In all earlier practice transcripts
  still on disk no such key was pressed (holdout sets not looked at). Keys with win, alt+tab, alt+f4, ctrl+w/t/n and the like are always refused now, and the
  address bar also when no address was read.
- **A try begins only when the page's own title is there,** not with "New Tab"; Firefox is started once more otherwise.
- **The way to the cart:** once one thing lies in the cart, its sign is named, or ctrl+home when it is not on the screen (up to four times).
- The small number on a cart's sign is clicked by its place: read differently each time, it was "lost".
- Unit tests pass.

### Result of E88 and E89 (`18f27de`, gemma-4-e4b, 2 tries, same commit with and without `--plan`)

| Set | Without plan | With plan |
|---|---|---|
| acts | 5/24, 61 min | 8/24, 82 min |
| jobs | 13/24, 48 min | 14/24, 56 min |
| together | 18/48, 109 min | 22/48, 138 min |

- **The plan is not shown to help yet.** Four more passes of 48 can be chance; it takes 27% more time (9.1 -> 11.3 s per action in acts, 10.1 -> 12.5 s in jobs).
- **E89 did not lift `acts`:** 5/24 without a plan, after 7/24 in truth with E86. Two of its own hints did harm, see E90.
- One pass is right by luck: "the cheapest book" with the plan, try 2, said that both kinds of books have the same cheapest book. Not taken off.
- **Wrong turns:** 10 clicks led to another site (adverts mostly); all 10 were put right with the very next step. "Proceed to Checkout" was stopped once.
  No key that leaves the browser was sent; ctrl+l was refused nine times.

### E90 - Causes found in those runs (harness)

- **My bug, scrolling:** "scroll down to find the Winter Top" counted as down and up ("top"), and the page was scrolled up while the model said down.
  The words right after "scroll" decide now.
- **My hint did harm, cart:** ctrl+home was named up to four times on a page that was at its top (19 presses in the two runs). It is named once; after that the
  only sign without a name at the top right. The amount beside "Qty" was named as the cart's sign; it is left out.
- **My hint did harm, to-do list:** the eye took the item "Buy milk" for a text box and the real field for a button, and the hint named the item again and
  again. The field that took words before is named now.
- **Amount before adding:** with "2" in the task and "- 1 +" beside the button, the first press of "Add to cart" is held and "+" is named.
- **Search fields that do not take enter:** when the page stays the same, the small button at the field's end is clicked.
- **After the message box of a form** the top of the page is named; the agent had been sent to the end ("contact" was looked for at the foot).
- **"The Dropdown example"** is named when its link is on the screen; it had been looked for only when it was not.
- **Answers:** "shown by element 18" gets the words of that element, "1arge" becomes "large". This changes what is reported, so it can turn a fail into a pass.
- Not fixed: the mortgage page (leaves the calculator), directions on OpenStreetMap, date boxes, PubChem's field, arXiv's order, hockey, the advert that covers
  the lower part of the clothes shop.
- Unit tests pass (226 Python).

**Result** (813109e, gemma-4-e4b, two tries each):

| set | without a plan | with a plan |
|---|---|---|
| acts | 8/24, 73 min, 9.7 s per action | 9/24 recorded, **8/24** in truth, 85 min, 12.0 s per action |
| jobs | 13/24, 50 min, 10.2 s per action | 13/24 recorded, **12/24** in truth, 54 min, 12.6 s per action |
| both | **21/48** (18 before) | **20/48** (22 before, one of them by luck) |

- **Taken off, mortgage with the plan, try 1:** the last click led to LendingTree; the model called the calculator "inaccessible", worked the payment out in its
  head and reported it. The number is right, the calculator was not used. The check now also asks for the calculator's own page.
- **Taken off, books_compare with the plan, try 2:** the right book, but said to be from the other category.
- **The plan is not proven:** 41/96 in truth with it and 39/96 without it over both comparisons, for 13 to 27 % more time.
- E90 itself: 18 to 21 without a plan, 21 to 20 in truth with it. That can be chance. No pass needed the changed wording of answers except perhaps pizza (try 1
  in both runs, "1arge").
- Its cart sign without a name was named rightly in the tool shop and then refused by the hand as "Stale" each time, see E91.

### E91 - Causes found in those runs (harness)

- **My bug, numbers:** "$300,000.00" counted as written, since "$400,000.00" stood there and looks alike. The model typed into the printed table of results up to 14
  times. Numbers must be equal now, and a printed number is called that.
- **My hint did harm, menu:** a line of text under the heading "FEEDBACK FOR US" was called its open menu. Text alone needs three lines now.
- **My guard did harm, to-do list:** a task just added counted as a list control, since "All", "Active" and "Completed" stand under it.
- **Signs without a name** are clicked by their place; the hand cannot look them up and refused the tool shop's cart six times.
- **What was found is kept:** notes older than the last three that say "I have found ..." stay in the prompt. Flask's version and GitHub's license were found,
  forgotten and looked for again.
- **Forms:** a closed list ("Please select an option") is named; the empty boxes of a date are named; the sign before a task to tick is named; without "Submit" on
  the screen, scrolling down is named (an advert lies over it).
- **Answers:** "how many" and "cheapest" are not taken while the page goes on below; "inaccessible" and "based on the inputs" count as not read.
- Two checks are stricter (mortgage, date_add: the page of the result). Older results of these two are not comparable without a look.
- Not fixed: directions on OpenStreetMap, PubChem's field, arXiv's order, hockey's further pages, the clothes shop.

**Result** (43968c3, gemma-4-e4b, two tries each, no plan):

| set | E90 | E91 |
|---|---|---|
| acts | 8/24 | 10/24 |
| jobs | 13/24 | 15/24 recorded, 13 on solid evidence |
| both | 21/48 | **25/48** recorded, 23 on solid evidence |
| jobs_holdout (totals only) | 9/16 (95a763a) | 9/16 |

- **Four more of 48 can be chance,** and the held-out jobs did not move.
- **github_release, both tries:** done after one step. The version was read off a commit line, "Bump version to 0.17.8", not off the release. It was right, but it
  was a guess ("appears to be"). Counted as recorded, not as solid.
- Passed for the first time: days_between (2/2), date_add, contact_form, dropdown_boxes (1/2 each). Lost: pizza 1, books_compare 1, caffeine 1.
- **E91's click by place did not work** in the tool shop: such a click needs a frame that has not changed, and an advert moves there all the time. See E92.

### E92 - Causes found in that run (hand and harness)

- **My bug, clicks by place:** refused as "Stale" on every page where something moves. The hand takes such a target on a later frame now when the harness has just looked
  and seen that the page stands where it was (`any_frame`).
- **My program said what was not so, search button:** eight of eight clicks on the button of the clothes shop's search were refused, and the model was told "its button
  was clicked". It went on typing the two names in turn.
- **My program said what was not so, date:** "90" stood in the box, but the name above it had been aimed at, and "nowhere on the screen" was the answer.
- **My bug, mortgage:** the model aimed at the box "Home Price", and the harness moved the words into the site's search field. Boxes of a form are left alone now. A box that is
  called a Dropdown ("20 %") can be typed into.
- **My bug, to-do list:** the circle before the task was missed by two pixels.
- **Scrolling** without a target went to wherever the mouse was, thirteen times into an advert. It goes to the page now.
- **Times:** "06:30 PM" is 18:30.
- **Search:** "Search History" is no field; a cursor that stands in a field the eye did not see is used; the field with the own words in it is no result (Django, nine clicks);
  "search for X" in the task is named at once.
- **The cheapest:** a list is not left before its end was seen (once per page). "Appears to be" is not taken as an answer the first time.
- **Titles without quotation marks** after "find the paper": the advice on sorting (newest first) was there, but only for quoted titles.
- **Directions:** the lower box is named when both ends say the same place.
- Not fixed: the advert over the clothes shop itself, adverts that look like "Continue", PubChem's field when the cursor is not in it.

**Result** (a82662b, gemma-4-e4b, two tries each, no plan):

| set | E91 | E92 |
|---|---|---|
| acts | 10/24 | 13/24 recorded, **12/24** in truth |
| jobs | 15/24 recorded, 13 on solid evidence | 15/24 |
| both | 25/48 recorded, 23 on solid evidence | 28/48 recorded, **27/48** in truth |
| tune (older set, one try) | - | 12/12 |

- **Taken off, contact_form try 1:** the form was never sent. The harness had said "input sent" after a scroll, and the model reported "successfully sent". The check now
  asks for the site's own words; older results of this task are not comparable without a look.
- Four more than E91 can still be chance (two tries per task).
- Passed for the first time: mortgage, route, books_compare (1/2 each). Now 2/2: date_add, dropdown_boxes, pizza, two_packages. github_release passed twice with the
  release really looked up.
- Lost: cart_ipod (2 to 0), books_count and two_towers (2 to 1 each).
- Click by place works: one "Stale" in the whole run, 14 before.

### E93 - Causes found in that run (harness)

- **My bug, tool shop, both tries:** a click on "Add to cart" seemed to do nothing, and the harness pressed it a second time by itself. Four pliers lay in the cart.
  Buttons that do something each time are never pressed again by the harness.
- **My program did not say what had happened, to-do list, both tries:** the circle was hit and the task ticked. The hint spoke of "no other page", and the task was
  unticked again. The count "N items left" now tells whether a tick worked, was undone, or hit another line.
- **My bug, mortgage:** "$0" stood in its box as "0 %", was not recognised and was typed into the site's search too. Words for a box of a form stay there. A box can be
  named by the words beside it. What the calculator says after its button is named ($1,798.65 stood there and was not seen).
- **Two hints against each other, mortgage:** one said to untick the taxes, the other held that click.
- **"input sent"** is no longer said after a scroll or a key.
- **A form that was not sent** is not taken as done (up to three times).
- **Adverts:** the usual lures ("Click Here to Continue") are held once, a name that led to such a page always. On a second visit to an add-on page it is again
  said to go back. Something that slid over the page after a click is named with its closing sign.
- **Lists:** "most wins" was answered from 6 of 21 years, "cheapest" from 8 of 14 books. Tables count as lists, and a list never scrolled is not taken as whole. At the end
  of a list the model was sent back to the page before; now it is told to answer.
- **A link that shows its address but does not open** (iPod, four clicks) is opened with enter the second time.
- **Directions:** a wrong place in the lower box is named (a Microsoft office in the other Cambridge).
- **PubChem:** the place under the headline "Quickly find ..." is tried as a field.
- "the name Alex Test" was taken for a kind of thing called "name".
- The iPod cart keeps what an earlier try put in: try 2 began with 3 in it. A person's cart does too; left as it is.
- Not fixed: authors over two lines ("Aidan N." and "Gomez" counted as two), subscripts (C8H10N4O2).
- **Result (edb86fb, gemma-4-e4b, two tries each): `acts` 15/24, `jobs` 18/24, together 33/48; `jobs_holdout` 11/16.** E92 had 28/48, the unseen set 9/16 before
  (43968c3). Two tries each: the gain is within what chance can do, the direction is right.
- One pass is luck: `job_books_compare` try 2 took the wrong poetry book (20.66, not 14.19), the answer was the science book all the same. 32 solid.
- Better: tool shop, iPod, to-do list (0 to 1 of 2 each), both book jobs, hockey, caffeine. Worse: directions (1 to 0), packages (2 to 1), release (2 to 1).
- Seen in the failures: directions, both tries, never found the lower box; contact form scrolled 16 times past a button it did not see; packages had both numbers and went
  round again; the to-do list typed the second task into the box ten times without its line appearing; the iPod cart was not opened after four clicks (enter was not
  tried); arXiv took the date of the newest version.
- By mistake one line of the unseen set was printed (one task, second try failed). Nothing was looked up or changed for it.

### E94 - The same tasks with open-weight models over NanoGPT

- Question: how much of the failures and of the time is the small local model, how much my program. Same version of eye, hand and harness as E93, same tasks, two tries each.
- Models: GLM 5.4, Kimi K3.2 Flash, DeepSeek V4.1 Flash, Qwen 3.8 27B, Gemma 4 12B. Subscription models only.
- **Found before the run:** with the strict format NanoGPT puts the keys in the order of the alphabet, so "actions" is written before "thought". Qwen left the element
  empty 4 of 4 times; without the strict format it was right 4 of 4 times. All NanoGPT models run without it (20 of 20 replies readable). The local model keeps it.
- **A first pass to find what my program does wrong with a better model (c4dbf4f, one try each): GLM 5.4 `jobs` 11/12, `acts` 10/12, together 21/24**, 4.2 and 5.8 s of
  model time per call. DeepSeek V4.1 Flash, one task (packages): failed. One try each and not the version of the comparison, so no score to publish.
- Of the four failures at least three have a cause in my program. Comparing models with these in place would have measured them. Put right first (E95), then frozen.

### E95 - What a better model showed (harness)

- **The right result was held, PyPI (DeepSeek):** "latest version" counted as a comparison of a list, and the click on "Flask" became a scroll. What was searched for by
  its very name is no longer held.
- **A frame around the heading "Typing" was named as the search field.** An empty box around a button is none.
- **Addresses:** both models asked for the address bar over and over (DeepSeek 9 times), as a person would. A page of the *same* site can now be opened by its full address. Words
  and other sites still never go in there.
- **Rows read before were cut off at twelve, hockey (GLM):** 2007 was the last one named, the best year is 2008. Now forty.
- **Three buttons "Add to cart", clothes shop (GLM):** the wrong one was taken twice. Buttons of the same name are listed with what stands above each, and the history says it.
- **A reply with anything after its JSON lost its thought,** and with it the answer. Now read; if a reply is really cut off, the thought is kept and the raw text logged.
- From E93 (gemma): the row of "Buy milk" was read as an empty box and typed at ten times; the field that took words before is used. A filled form that was not sent is
  scrolled in small steps, an advert covered the lower third and "Submit" was jumped over 16 times.
- **Check of the four failed tasks (45af05a):** hockey and packages solved. In the shop the right button was pressed at once, then "Winter Top", one row further down, was scrolled
  over 19 times. A name of the task the model scrolls for is now looked for in the page (ctrl+f), once per page.
- **The check of the directions task was too narrow:** GLM reported 161 km, which is what the site shows between the two city centres; only 120 to 159 were allowed. Now
  120 to 169 km. No earlier failure changes by this: none of them had reported a distance read from the site.
- Not fixed: signs without a name on OpenStreetMap.
- Result: to come (with E94, all models on this version, the local one as well).

### E96 - Steps ahead: the model says what comes next, the program does it while it fits (`--ahead`, off)

- Idea (Nick): the numbers change, but the things stay; compare them by name and place, let the model give several steps at once and ask it again only when something is
  not as expected. E88 asked for a plan too but still called the model at every step, so it could save nothing.
- **Counted first (E92, E93 logs, gemma):** the same thing had another number on the next look in 50 % and 48 % of the cases. In passed tasks the next target was already on the
  screen before, once, in 45 of 99 and 50 of 101 cases; several of that name 9 and 9; not there yet 45 and 42.
- **How:** with its actions the model gives up to five further steps: words that will have appeared, what to press by its name, and whose it is ("Add to cart" of "Winter Top").
  A step is done without asking only if the one before worked, there is a sign of it (its words are new, or the button is, or the page is another one, or typed words were
  read back), and exactly one thing of that name is there. No step ahead for done, pay, order, delete, accept and the like. An error on the page ends the list.
  Actions that were cut off because the screen changed go on by name.
- Tried on five saved screens with GLM 5.4 and DeepSeek V4.1 Flash: mostly one or two sensible steps each ("Submit", "Continue Shopping", "Calculate New Date").
- **Result with GLM 5.4 (e947317, acts and jobs, 2 tries each): no gain. 42/48 solved (E94: 43/48), 293 model calls (291), false "done" 4 (3), median task 59 s (44 s).** It named 326
  further steps in 203 of 302 replies, and only 51 could be done without asking: mostly the thing was not there yet (31) or nothing showed that the step before had worked (11). Without it GLM
  already gives several actions in one reply, so most of what can be saved was saved before.
  The times are not a clean comparison: the median call took 5.2 s instead of 3.4 s, the replies are longer, and for most of the run four other requests went to NanoGPT at once (E99).
  Stays off. The local model was not measured yet.

### E97 - What the first three models of the comparison failed at, and whose fault it was

- **Read from E94 on 2f3c3f7** (acts and jobs, 2 tries each): GLM 5.4 43/48, DeepSeek V4.1 Flash 38/48, gemma-4-e4b (local) 33/48. False "done" claims 3, 1 and 11. Median
  time of a task 44, 54 and 76 s; median model call 3.4, 2.6 and 4.6 s; everything else 5.2, 4.6 and 4.6 s per call. **The program itself takes 56 % (GLM), 63 % (DeepSeek) and 46 % (gemma) of the time.**
- **The list was cut at 140 things without a word, hockey (GLM, both tries):** 2008 to 2010 stood on the screen and were left out, so the best year was never sent to the model.
  This, and not only the rows cut at twelve (E95), was the cause. Now 220, and it says so when something is left out. 25 screens of the directions task were cut too.
- **"Maybe later" on Wikipedia's call for donations, DeepSeek (4 of its 10 failures):** it opens a window about reminders, the next click closes that window and the banner is back:
  24 steps each. A third click on the same button is refused when the page is again as it was two clicks ago (measured on the logs: circles 0.91 to 1.0 alike, and at most
  0.55 like the screen between).
- **An advert's drawer took every scroll, contact form (DeepSeek):** "nothing more to show upwards" was said, which was wrong. Now the control that closes it is named first.
- **ctrl+home with the cursor in a field moves only the cursor, date (DeepSeek):** "Done" ten times and the page stood still. The page is scrolled instead.
- **Round boxes of a to-do list had only a place, or a wrong name like "Refresh" (GLM):** the wrong task was ticked. Signs that stand under each other get the text beside them.
- **Signs without a word, OpenStreetMap (DeepSeek, 24 steps):** before such a sign is clicked the first time, the mouse rests on it and what the page then calls it is told.
- **"Add to cart" under a cover that slides in, clothes shop (failed 6 of 6 times over the three models):** in GLM's first try both clicks were lost and the cart stayed empty (the other five tries failed in other ways too, mostly around adverts). The mouse goes there
  first, then the button is clicked where it stands now.
- Seen and left alone: the hand asks a person before clicking the to-do "Buy milk", because of the word "buy". Wrong here, but this guard is not loosened for a test.
- Mostly the model's own (gemma): a price read from the wrong line, "at least six authors" from a cut-off line, a wrong OEIS number, a licence given up on.
- Result: measured together with E98, see there.

### E98 - The other three models of the comparison, and what they failed at

- **E94, all six models on 2f3c3f7** (24 development tasks, two tries each, 48 runs per model; tuned on, so not to be published as a score):

  | model | solved | false "done" | median task | median call | program's share of the time |
  |---|---|---|---|---|---|
  | Kimi K3.2 Flash | 45/48 (acts 21, jobs 24) | 0 | 57 s | 5.2 s | 40 % |
  | GLM 5.4 | 43/48 (21, 22) | 3 | 44 s | 3.4 s | 56 % |
  | DeepSeek V4.1 Flash | 38/48 (18, 20) | 1 | 54 s | 2.6 s | 63 % |
  | Qwen 3.8 27B | 35/48 (15, 20) | 4 | 42 s | 2.1 s | 67 % |
  | Gemma 4 e4b, local | 33/48 (16, 17) | 11 | 76 s | 4.6 s | 46 % |
  | Gemma 4 12B | 26/48 (9, 17) | 9 | 46 s | 3.0 s | 58 % |

  One failure of Qwen was an error of this program (below). Hardest: clothes shop 0 of 12, directions 5, to-do list 6, contact form, two towers and caffeine 7 each.
- **Kimi's empty replies:** 24 of 289 were empty or cut off. It thinks first, and the limit of 1500 tokens was reached before the answer; the same screen asked again used exactly
  1500 and was empty, with 5000 it answered after 1169. Cloud models now get 6000. Its times and score above are with the small limit.
- **The address was read wrong, clothes shop (Kimi):** "search=Winter Top" was given to the model as "search=WinterTopTop", because the last word had been read a second time on its own.
  It mended the address for about ten steps with the right product on the page. 27 screens in the runs.
- **A closed message box was still called open, phone shop (Kimi):** the next enter then pressed "Add to cart" again: three phones. Closed by enter means closed now, and enter is
  not sent when it would only press "Add to cart" once more.
- **A reply with a bare word among its actions ended the run with an error (Qwen, Adafruit).** Read as the action, or left out.
- **The field with the cursor was not remembered, to-do list (Qwen, both tries):** the second task was typed at the row of the first.
- **The same click nineteen times, directions (Qwen):** the box "From" with a wrong place in it. The third click on an unchanged page is refused and says how to change a box.
- **PubChem's search box is not seen by the eye** (dark, no frame; failed by Qwen and Gemma 12B twice, by e4b once): the place tried under the headline lay a few pixels above the box. A lower one is tried first.
- **Result, E97 and E98 together (9456bc0, acts and jobs, two tries each):**

  | model | solved, E94 | solved, now | false "done", E94 / now | median task, E94 / now | median call, E94 / now |
  |---|---|---|---|---|---|
  | Kimi K3.2 Flash | 45/48 | 45/48 (21, 24) | 0 / 1 | 57 / 45 s | 5.2 / 4.8 s |
  | GLM 5.4 | 43/48 | 45/48 (22, 23) | 3 / 2 | 44 / 48 s | 3.4 / 4.6 s |

  Two more for GLM and none for Kimi: within chance. The clothes shop is the clear change: 3 of 4 tries solved, 0 of 12 before over six models.
  The screening (E99) asked NanoGPT four things at once all the time, so the times are no clean comparison.
- **The six failures:** date calculator twice (once each), and once each clothes shop and contact form (Kimi, out of steps after clicks on adverts), books (GLM pressed "end" in the
  Science list and never saw its middle, where the right book stood at 10.01; it answered 13.03), directions (GLM, an error of this program). See E100.

### E99 - Thirty-five open models on the same saved screens (screening, no desktop)

- Which models are worth an hour of the desktop each? 92 screens saved in earlier runs of the development tasks, three answers each, 9660 answers in all, 21.9 million tokens read.
  "Right" = the first step is one that led on in a solved run (some screens have several).
- **A filter, not a benchmark.** The right steps come from runs of the six models of E94, which favours those; three answers to one screen are not independent; the first ten lie
  within four points and are not told apart. Four requests at a time went out beside the desktop runs, so the times are a rough guide only.

  | model | right | not readable | median | slowest tenth from |
  |---|---|---|---|---|
  | minimax/minimax-m3.1-flash | 91 % | 0 % | 3.4 s | 7.3 s |
  | deepseek/deepseek-v4.1-flash | 90 % | 0 % | 2.9 s | 4.2 s |
  | minimax/minimax-m4 | 89 % | 1 % | 5.6 s | 12.6 s |
  | z-ai/glm-5.3 | 89 % | 0 % | 3.6 s | 13.2 s |
  | mistralai/mistral-5-flash | 89 % | 1 % | 3.8 s | 7.1 s |
  | deepseek/deepseek-v4-pro-0813 | 89 % | 1 % | 7.5 s | 22.3 s |
  | qwen/qwen3.8-27b | 88 % | 0 % | 2.3 s | 3.9 s |
  | tencent/hy4.1-flash | 88 % | 0 % | 6.9 s | 19.2 s |
  | prism-ml/ternary-bonsai-2-27b | 88 % | 3 % | 11.8 s | 38.8 s |
  | qwen/qwen4-35b-a3b | 87 % | 1 % | 2.7 s | 4.1 s |
  | moonshotai/kimi-k3.2-flash | 87 % | 0 % | 4.0 s | 7.7 s |
  | google/gemma-4-31b-it | 86 % | 1 % | 2.6 s | 3.8 s |
  | z-ai/glm-5.3-flash | 86 % | 7 % | 8.0 s | 54.4 s |
  | qwen/qwen3.8-flash | 86 % | 0 % | 4.9 s | 13.2 s |
  | xiaomi/mimo-v2.6-flash | 86 % | 3 % | 15.2 s | 36.8 s |
  | qwen/qwen3.5-397b-a17b | 85 % | 0 % | 3.3 s | 5.6 s |
  | gemma-4-12b-it | 85 % | 0 % | 3.9 s | 8.4 s |
  | xiaomi/mimo-v2.6-pro | 84 % | 10 % | 6.4 s | 19.9 s |
  | tencent/hy4 | 83 % | 6 % | 8.2 s | 40.1 s |
  | stepfun/step-3.7-flash:thinking | 82 % | 0 % | 5.1 s | 8.9 s |
  | holo3-35b-a3b | 82 % | 0 % | 2.7 s | 4.2 s |
  | thinkingmachines/inkling-2-mini | 81 % | 0 % | 2.9 s | 6.2 s |
  | moonshotai/kimi-k2.6 | 81 % | 0 % | 4.6 s | 7.3 s |
  | meta-llama/llama-4-maverick | 80 % | 0 % | 2.6 s | 4.1 s |
  | google/gemma-4-26b-a4b-it | 79 % | 0 % | 4.4 s | 8.3 s |
  | meta/muse-glimmer-30b | 79 % | 3 % | 5.8 s | 10.5 s |
  | nvidia/nemotron-3-ultra-550b-a55b | 78 % | 0 % | 2.5 s | 3.9 s |
  | inclusionai/ling-3.2-flash | 76 % | 10 % | 4.9 s | 15.3 s |
  | openai/gpt-oss-120b | 75 % | 2 % | 6.1 s | 12.8 s |
  | mistralai/mistral-small-4-119b-2603 | 74 % | 1 % | 3.6 s | 6.3 s |
  | longcat-2.0 | 74 % | 1 % | 4.1 s | 6.0 s |
  | minimax/minimax-m3 | 72 % | 0 % | 2.3 s | 3.6 s |
  | prime-intellect/intellect-4 | 53 % | 40 % | 8.2 s | 32.9 s |
  | nvidia/nemotron-3.5-lightning | 52 % | 0 % | 2.8 s | 5.6 s |
  | openai/gpt-oss-20b | 51 % | 34 % | 3.3 s | 19.7 s |

- Tried on the desktop after it (E100): MiniMax M3.1 Flash, Mistral 5 Flash, GLM 5.3, DeepSeek V4 Pro, Hy4.1 Flash, Qwen4 35B. MiniMax M4 is left out as long as its weights are not released.

### E100 - Adverts in a tab of their own, and an error of the program

- **alt+left does nothing in a tab that an advert opened, date calculator (GLM and Kimi, one try each):** the page with all that was filled in stood in the tab beside it. GLM asked for ctrl+w, alt+tab and
  alt+left for eleven steps, was refused or got nowhere, and then said "done" without having used the calculator. Now, on another site than the task's, any of these keys goes back;
  if the window's title stays, the tab to the left is taken; if that does nothing either, the task's first page is opened by its address. No tab is closed.
  From another site the address of the task's site may be typed too (Kimi typed it into Dell's search).
- **How the advert was opened is not proven.** Both times "90" was typed at "Days:" right after the address had changed, one look was refused as outdated, and the advert came up. On a new address
  the program first types without a click, for fields the eye does not see; there the cursor was still in the year. Left out now for names that end in a colon.
- **One run ended with "'str' object has no attribute 'get'", directions (GLM).** The place was not logged. The hand answers a request that does not fit in plain text, and that was used as if it were
  a result: likely, not proven. Such an answer is an error of that step now, and the whole trace goes into the transcript.
- **A list of prices jumped over with "end" (GLM, books):** its middle, with the right book, was never on the screen. Refused once per page when all prices must be compared.
- Not fixed: clicks on nameless signs that belong to an advert (Kimi, clothes shop and contact form).
- **Result (f969605, acts and jobs, two tries each):**

  | model | solved | acts, jobs | false "done" | median task | median call |
  |---|---|---|---|---|---|
  | Hy4.1 Flash | 46/48 | 23, 23 | 0 | 58 s | 5.1 s |
  | Mistral 5 Flash | 45/48 | 21, 24 | 0 | 56 s | 3.9 s |
  | DeepSeek V4 Pro | 45/48 | 21, 24 | 1 | 76 s | 9.3 s |
  | MiniMax M3.1 Flash | 42/48 | 18, 24 | 1 | 53 s | 3.5 s |
  | Qwen4 35B | 41/48 | 18, 23 | 1 | 48 s | 2.3 s |
  | GLM 5.3 | not complete: 25/26 | 1/2, 24/24 | 0 | 44 s | 3.4 s |

  Raw scores. The two mortgage failures each of Mistral and MiniMax were a site that did not answer (E101). GLM 5.3's `acts` stopped at the third task, because a Chrome window came to
  the front; to be run again. The first ones were not separated from chance: 41 and 46 of 48 have overlapping ranges.
- First check: GLM 5.4 solved the date calculator 3 of 3 and the directions 3 of 3 (they failed once each in two tries before; three tries prove little).

### E101 - A site that does not answer, and boxes that were not counted

- **calculator.net took no connection from this PC on 2026-12-27** (MiniMax M3.1 Flash both tries, Mistral 5 Flash the first; plain requests timed out too). Whether the site was down for all or only
  for this PC is not known. The models were charged for it. Now each try first asks whether the site takes a connection; if not, it is not run, not counted, and listed as such.
  The mortgage tries of the E100 runs are left out of the comparison and run again later, for every model alike.
- **The boxes of a form were counted once per look, contact form (MiniMax, failed 1 of 2):** it fills several boxes with one reply, so five typed boxes counted as one. The small steps of E95
  need two, so each scroll jumped over "Submit" thirteen times. Counted per box now.
- **"Submit" was on the screen once and taken for the button of the newsletter below it (same try).** The only button of that kind is named now when a form is filled and not sent.
- Not fixed: one try each with the to-do list (wrong answer: two tasks not told), and clothes shop (adverts) of MiniMax.
- **Pliers (MiniMax, failed 1 of 2): the shop said "Out of stock"** and took no quantity, so the task could not be done at that moment. Mistral solved it twice half an hour later.
  Counted as failed in the raw score; named beside it.
- The same count was wrong in Hy4.1 Flash's only failed try of this form (twelve scrolls past the button).
- **The message typed at "No file selected.", contact form (Mistral, failed 1 of 2):** ten times the file window opened and was cancelled. Refused now, and the field for the message is named.
- **Result (b346577):** contact form, three tries each: Mistral 3/3, Hy4.1 Flash 2/3, MiniMax 1/3. No try scrolled past the button or typed at the file box any more, but all three failures
  were a false "done" (E102). GLM 5.3 `acts` 18/24 (its complete `acts` on f969605 is missing, so no comparison).
- **The unseen set `jobs_holdout`, first time with cloud models (8 tasks, two tries each, totals only):**

  | model | solved | 95 % range |
  |---|---|---|
  | Mistral 5 Flash | 16/16 | 81-100 % |
  | Hy4.1 Flash | 14/16 | 64-97 % |
  | Kimi K3.2 Flash | 14/16 | 64-97 % |
  | GLM 5.4 | 14/16 | 64-97 % |

  58 of 64 together; local gemma-4-e4b had 11/16 on edb86fb. These are tasks of the kind of `jobs` (find, compare, report). There is no unseen set of the kind of `acts` (carts, forms), where
  the models fail more often: to be made before a score is published.

### E102 - Words that stood there before, reported as the site's answer

- **Contact form, five tries of four models (MiniMax two, Hy4.1, GLM 5.3 and, on f969605, DeepSeek V4 Pro one each):** the form was sent and the box "Press OK to proceed!" confirmed. The site's
  answer stood above the window. "Thank you" and "We will definitely work on it", which stand beside the form all the time, were reported instead; Hy4.1 even quoted a sentence that was nowhere on the screens.
- When a form was sent, "done" is held up to twice until words like "success", "sent" or an error message appeared that were not there before. A bare "Thank you" does not count.
- Seen in GLM 5.3's `acts` and not fixed: a menu opened and closed nine times (Dropdown), nameless signs hovered eight times in search of a cart, adverts over the clothes shop.
- **Result (6be3160, 2026-12-27/28).** Contact form, three tries each: Hy4.1 Flash 3/3, GLM 5.3 1/3, MiniMax M3.1 Flash 0/3. The hold works, but MiniMax repeated its "done" three times instead of
  scrolling up; GLM 5.3 never took "Your Message Here." for the box of the message (the eye lists it as a text) and scrolled for twenty steps. Go to E103.
- **Local gemma-4-e4b on 6be3160 (two tries each):**

  | set | one step per reply | `--ahead` (E96) | older version |
  |---|---|---|---|
  | `acts` | 14/24 | 12/24 | |
  | `jobs` | 20/24 | 14/24 | |
  | both | 34/48, false done 4 | 26/48 | 33/48, false done 11 |
  | `jobs_holdout` (totals only) | 10/16 | not run | 11/16 |

  No more solved than before, but fewer false "done". Median task 88 s; a call of the model 4.8 s (median), everything else 4.5 s per call. **`--ahead` is worse with the local model and no gain with GLM: it stays off.**
- What failed with gemma: "$300,000" typed about twenty times at the "$400,000.00" of the result (mortgage), adverts over the clothes shop, the wrong example opened (dropdown), directions not found, a task typed again (to-do list).

### E103 - The page goes to its top by itself, a result is no field, the box of the message is named

- When "done" is held because the site has not answered a form, the harness presses ctrl+home itself and the model reads the page again.
- Typing at the same thing a third time, when it says what it said before and the page stayed the same, is refused: it is a text or a result, and the field is looked for from the top of the page.
- "Your Message Here." is named as the empty box of the message while it stands there, whatever the eye calls it.
- "Send this contact form" counts as a form to send too, not only "send it / the form / this form".
- **Result on 3a9c2c8: the fixes did not solve it.** Contact form, three tries each: Hy4.1 1/3 (3/3 before), GLM 5.3 1/3 (1/3), MiniMax 1/3 (0/3). gemma mortgage 1/3.
- Mistral 5 Flash, all twelve `acts` five times (tuned on): **52/60**.

  | task | passed | seconds (passed runs) |
  |---|---|---|
  | pizza order | 5/5 | 54-69 |
  | to-do list | 5/5 | 62-73 |
  | clothes cart | 5/5 | 79-167 |
  | ipod cart | 5/5 | 75-120 |
  | phone cart | 5/5 | 35-66 |
  | adafruit cart | 5/5 | 35-39 |
  | route | 5/5 | 42-107 |
  | dropdown and boxes | 5/5 | 32-35 |
  | mortgage | 4/5 | 31-66 |
  | date add | 4/5 | 47-102 |
  | pliers cart | 3/5 | 53-74 |
  | contact form | 1/5 | 48 |

- **Why: in the contact form, mortgage and date failures read, the harness overruled a model that was right.**
  - Contact form: the model named the box of the message, by its right number. The eye calls that box a text, and an old rule for searching ("words typed at a headline are meant for the search field") moved the words into "No file selected.", the email box or an advert. In the logs since 12-26 this happened over 130 times on this one form, and about 30 times on the mortgage calculator.
  - Mortgage and date: a click on "20 %" or "Calculate New Date" was turned into a scroll, because things stood under it that looked like an open list.
  - At least eight replies were lost because Mistral wrote `click{"element": 20}` instead of the form asked for.
- The two pliers failures are of another kind: the shop said "Out of stock" and the model looked for another way in until its steps ran out.

### E104 - The harness no longer overrules a right choice

- "Your Message Here." counts as a box of a form. A box for a file, an email address, a sum of money and a sentence of an advert are never the search field. While a form is being filled in, no words are moved to a search field.
- On real sites a click is turned into a scroll only when that control was seen to open a list that is still there, and not twice in a row. What comes under "Calculate", "Submit" and the like is a result, not a list.
- `click{"element": 20}` is read as the action it is.
- **Result on 2b178bc: the contact form is solved on all four cloud models tried.** All of these are development tasks, tuned on.

  | model | set | before (3a9c2c8 or as named) | now |
  |---|---|---|---|
  | Mistral 5 Flash | contact form x3 | 1/5 | 3/3, and 5/5 in the full set |
  | GLM 5.3 | contact form x3 | 1/3 | 3/3 |
  | Hy4.1 Flash | contact form x3 | 1/3 | 3/3 (108-288 s) |
  | MiniMax M3.1 Flash | contact form x3 | 1/3 | 3/3 |
  | Mistral 5 Flash | all `acts` x5 | 52/60 | **58/60**, median 62 s |
  | Mistral 5 Flash | all `jobs` x3 | not run on that version | **36/36**, median 30 s |
  | gemma-4-e4b, local | all `acts` x2 | 14/24 (6be3160) | 16/24, median 106 s; within chance |

- Mistral's two misses are both the pliers: the frames show "Out of stock" in red and greyed-out buttons. The stock of that practice shop is shared by all its visitors. The page could not do the task, but the agent is at fault too: it should say so and stop, and used all its steps instead. Counted as failed.
- gemma's eight misses: clothes shop 2 (adverts, products not found), dropdown page 2 (its link not found), to-do list 1 (a task that the filter hid was added again), route 1 (directions not found), contact form 1 (sent, but looked for the answer further down instead of at the top), adafruit 1 (never opened the cart).

### E105 - Ten tries of the three tasks meant for the demo

- No change of the code: pizza order, route and the Adafruit cart, ten tries each with Mistral 5 Flash on the version of E104. Then `jobs_holdout` twice (totals only) to see that E101-E104 cost nothing there.
- **Result on 17c48fd: 30/30.** Pizza order 10/10 (54-67 s), Adafruit cart 10/10 (37-46 s), route 10/10 but uneven (43-206 s). `jobs_holdout` 16/16, as before E101.
- The route is less good than its score. "Cambridge, England" was often found as Cambridge, Massachusetts, and in most tries read the model then typed a web address with coordinates it remembered instead of using the boxes. The site answers 161 km from those coordinates and 139 km from the places it finds itself; both are what the site shows, so both pass.

### E106 - Sold out is said, and a hidden set of forms and carts

- When the page of the item that the task wants says "Out of stock", "Sold out" or "Unavailable" beside its "Add to cart", the model is told to report that and stop.
- Grading, from this version on: for the pliers, "it is out of stock" passes, but only if the shop's own data says so at that moment. Older scores stay as they were.
- New set `acts_holdout`: eight tasks on seven practice sites and one real shop (cart only), none of them used before. Each was done once by a plain script to know the answer. Totals only; its first score is taken before anything is changed because of it.
- Runs: pliers x5 and `acts_holdout` x2 with Mistral 5 Flash; `acts_holdout` x2 with Hy4.1 Flash, GLM 5.3, MiniMax M3.1 Flash and the local gemma-4-e4b.
- Result, pliers: 5/5 with Mistral 5 Flash (61-95 s), under the new grading.
- Result, `acts_holdout`, first score, each task twice: Hy4.1 Flash 9/16, Mistral 5 Flash 8/16, MiniMax M3.1 Flash 8/16, GLM 5.3 7/16, gemma-4-e4b 2/16.
- What it means: on forms and carts it has not seen, the agent does about half of the tasks. The 58/60 on `acts` is a score on tasks it was tuned on and does not carry over. With 16 runs the four cloud models cannot be told apart (each 95% range is over 40 points wide).
- Checked afterwards: a plain script (Chromium) did all eight tasks and the task checks passed all eight, so the tasks can be done and the checks accept a right result. The misses are the agent's.
- Not known: which steps go wrong. The runs stay closed; the causes are to be looked for on a second open set of the same kinds of tasks (`acts2`).

### E107 - A second open set of forms and carts

- New open set `acts2`: eleven tasks on eleven sites the agent has not used for a form or cart (one real shop, cart only). Each answer comes from a plain script.
- Why: to find what goes wrong on new forms and carts. No change to the agent in this run, so its score is also a first score on new tasks.
- Runs: `acts2` x2 with Mistral 5 Flash, Hy4.1 Flash, GLM 5.3 and the local gemma-4-e4b.
- Result as graded then: Mistral 5 Flash 16/22, Hy4.1 Flash 15/22, GLM 5.3 12/22, gemma-4-e4b 8/22.
- One check was wrong. The percentage calculator has a page of its own for "percentage change" (`percentage-change-calculator.html`); all eight tries used it and gave the right answer (29.69 %), and all eight were failed for the address. Corrected: Mistral 18/22, Hy4.1 17/22, GLM 14/22, gemma 10/22. My script had filled in the box on the first page and did not show this. The hidden set was not touched for this.
- What went wrong, by cause:
  - The eye did not show large empty boxes for a message (sample page 0/8, customer care form 0/2 for GLM and gemma). Drawn boxes counted up to 72 px high only; taller ones came from the detector as a button without a name, and the harness leaves those out.
  - The hand refused to type into a text box without a name when anything else on the page had changed: up to 17 refusals in a run on the converter of stones, whose adverts load without end (1/8).
  - The harness told the model to type the message into "Name:", which was full already.
  - Single cases, not fixed here: a wrong site opened and its pop-up fought for 20 steps (GLM), the wrong colour of a breadboard opened, an advert's "Close" that led to another site.

### E108 - Boxes for a message are seen, nameless text boxes are found again

- Eye: an outline of 73 to 420 px height, empty but for a first line of words, is a text box and takes the name beside or above it. On 174 screens (160 of them drawn at random from earlier runs) 14 changed, all of them such boxes; the first version lost the box where the detector saw a container over half of it, which this comparison showed. The eye's own benchmark is unchanged (34 cases, same scores).
- Hand: a text box without a name is found again when the one text box in the same place has the same size. Buttons and icons without a name are still refused.
- Harness: in a form, words that went nowhere are pointed to a box that has taken none yet, or to no box.
- Runs: `acts2` x2 with the same four models; `acts` x3 with Mistral to see that nothing got worse; `acts_holdout` x2 with the same five models as in E106, totals only.
- Result, `acts2` (319909a, each task twice; in brackets E107, corrected): Mistral 5 Flash 19/22 (18), Hy4.1 Flash 20/22 (17), GLM 5.3 18/22 (14), gemma-4-e4b 11/22 (10). Together 68/88 after 59/88.
- Result, `acts_holdout` (in brackets E106): Mistral 5 Flash 11/16 (8), GLM 5.3 9/16 (7), Hy4.1 Flash 8/16 (9), MiniMax M3.1 Flash 6/16 (8), gemma-4-e4b 3/16 (2). Together 37/80 after 34/80.
- What it means: the open set, where the faults were found, went up; the hidden set did not measurably. Three more passes of 80 are within chance, and two of the five models went down. The fixes stay because the boxes are now seen, not because of a proven gain on unseen sites.
- The check on `acts` broke off: a window of another program (a mail being written) stood in front, and the harness stops then instead of typing into it. 14 of 14 tries had passed until then. To be run again in full.
- Left in `acts2`: the sample page (8 of 8 tries with four models failed), the breadboard in white, the jackets, and the local model's answers.

### E109 - Radio buttons and checkboxes of plain forms; going up and down is said

- Why: the sample page of `acts2` failed 8 of 8 tries in E108. "Post Graduate" was on the screen and missing or misread in the model's list, and the page was scrolled up and down between the same two places up to ten times to look for it.
- Measured first: public pages with forms were opened in Chromium at several scroll places, and the page itself told where each native radio button and checkbox is. 20 sites gave some (12 in the first group, 8 in the second); the others showed none (custom drawn ones, consent screens, errors). The same box counts once per picture it is in. First group, 392 boxes: 358 were found with the right role before the change. Second group, opened after the first fixes, 210 boxes: 154 before.
- Causes: choices side by side in one line ("[] Tuesday [] Wednesday") were one text; the browser's circle stands 3 px before its words and 4 were asked for; one frame round circle and words hid the circle; rows 19 px apart; Chromium's large dot in a chosen radio; names on the left ("Soccer: []").
- Eye: all of these are read now. First group 389 of 392, second group 193 of 210. The second group was used for the last fixes too, so it is no unseen score any more. False ones: 9 before, 9 after.
- Tried and taken back: looking only 8 px up and down for every size found the tight rows, but made boxes of tab icons and of the O in "OpenStreetMap!" (24 of 234 ordinary screens changed). Now it holds for the browser's own size only. The first version also read the letters o in the title "DemoWeb Shop" as two radio buttons.
- Side effects: of 234 ordinary screens 7 changed, six for the better, one is the icon in a browser tab. The eye's own benchmark is unchanged (34 cases).
- Harness: a part of a page that is seen for the third time with nothing but scrolls in between is said, with the choices the task names that are not made yet and whether they are further up or down.
- Not fixed: "Post Graduate" itself has a banner of the site lying against its circle, so it may still be listed as an icon; three radio buttons in a row without words.
- Runs: `acts2` x2 with the same four models; `acts` x3 with Mistral, since the check of E108 broke off; `acts_holdout` x2 with the same five models, totals only.
- Result, `acts2` (c8f0f71, each task twice; in brackets E108): Mistral 5 Flash 19/22 (19), Hy4.1 Flash 20/22 (20), GLM 5.3 16/22 (18), gemma-4-e4b 10/22 (11). Together 65/88 after 68/88: no gain.
- The sample page itself: 2 of 8 tries passed, after 0 of 8. The choices are read more often now; the runs that fail still spend their steps on scrolling past the form, or click "Graduate" and "Education" without effect.
- Result, `acts_holdout` (in brackets E108, E106): Hy4.1 Flash 11/16 (8, 9), Mistral 5 Flash 9/16 (11, 8), MiniMax M3.1 Flash 8/16 (6, 8), GLM 5.3 7/16 (9, 7), gemma-4-e4b 2/16 (3, 2). Together 37/80 after 37/80 and 34/80.
- What it means: two rounds of fixes found on `acts2` have not moved the unseen score. The eye reads these controls better, which was measured on its own, but that is not what most unseen tasks fail on, or not enough of it. Faults found on eleven sites do not stand for the next eight.
- The check on `acts` broke off again after 14 of 14 passes, in the same task as in E108, and the reason given there was wrong. No other program pushed itself in front: the test's own Firefox window was gone after a click on the "X" of an advert chip (automationexercise.com), and the window that lay behind it was taken for the blocker. The same happened once on December 27 (GLM 5.3, with Chrome behind it).

### E110 - A browser window that closes in the middle of a try

- Harness: a closed browser window is told apart from another program in front. It fails its own try and the set goes on; the exit code, other windows of the same Firefox and crash reports are written to the transcript.
- Runs: the shop task x5 with Mistral 5 Flash, to see it happen: 5/5 passed, the same advert chip was closed four times, and the window stayed open. A plain click on the chip by a script did nothing bad either. So it happens sometimes only. `acts` x3 with Mistral is repeated in full after this.
- Not known: why the window closes. No crash report was found, but the profile folder, where one would be, is removed after each try; from now on its name is logged first.
- Result, `acts` x3 with Mistral 5 Flash (689aa11): 36/36, no window closed. So the changes of E108 and E109 broke nothing there.

### E111 - More sites, open and hidden, drawn at random

- Why: E109 showed that fixing what goes wrong on eleven sites does not move the hidden score. `acts_holdout` has also been scored three times now, and each look at a total steers a little.
- New: twenty tasks on twenty sites not used before were solved by a plain script; one could not be confirmed and was dropped. Eight of the twenty had been drawn at random by kind (two forms, two shops or lists, four tools) as a new hidden set, `acts_holdout2`; the other eleven are open, `acts3`.
- Rule from here on: a fault is worked on when it shows on two or more sites.
- Runs: first scores without any change to the agent: `acts3` x2 and `acts_holdout2` x2 (totals only) with Mistral 5 Flash, Hy4.1 Flash, GLM 5.3, MiniMax M3.1 Flash and gemma-4-e4b.
- Result, `acts3` (each task twice): MiniMax M3.1 Flash 14/22, Mistral 5 Flash 13/22, GLM 5.3 13/22, Hy4.1 Flash 11/22, gemma-4-e4b 2/22. Together 53/110.
- Six of the 57 failures are the harness's: Firefox stood on an empty new tab from the first step, without the address it was given. They stay in the numbers above. In all earlier runs this is seen in one start of more than 5,000; why it came up on this day is not known.
- Result, `acts_holdout2`: Mistral 5 Flash 15/16, MiniMax M3.1 Flash 13/16, GLM 5.3 12/16, Hy4.1 Flash 11/16, gemma-4-e4b 11/16. Together 62/80. One of these 80 also began on an empty tab (counted by a script; no run was opened).
- This is no gain over the 37/80 of `acts_holdout`: the agent is the same, the eight tasks are easier. The two sets are not to be compared with each other, only each with itself.
- GLM 5.3's first `acts3` run was stopped by a ZoomIt window in front and repeated in full.
- What the failures have in common: a text box listed as a Button, so nothing is typed into it (the loan calculator 0/10, the search fields of both shops: three sites); a list without a value yet called "[disabled]" (the drink form); a search sent again and again without effect.

### E112 - Text boxes are seen as text boxes, measured on many sites

- Why: the commonest fault of E111, on three of eleven sites.
- Measured first: 141 pictures of real public pages were taken in Chromium, and the pages themselves told where their text boxes, lists and buttons are. Sites were split at random in half before anything was scored; sites of the hidden task sets were left out. Before the change 53.1 % of 260 text boxes were listed as TextBox on the half used for tuning, 52.2 % of 295 on the other half.
- Causes: an empty outline had to be 100 px wide and 20 px high (the loan amount is 67 by 17); a box with words in it was taken for a button; name and box in one frame; three of seven boxes of a form were dropped because the detector was unsure of them; a number alone in a small box ("how many").
- Eye: a drawn outline is a text box when it is empty, when its words begin at the left with room behind them, or when a magnifying glass or a unit stands at its right end. Soft grey boxes without an outline count too. A list without a value is no longer called disabled.
- Result: 91.2 % on the tuning half, 66.4 % on the other half, of which only totals were looked at. Buttons taken for text boxes: 8 of 349 and 5 of 303, both as before. Lists (`select`) are still poorly seen: 19 of 63 and 17 of 91.
- Side effect: text boxes where the page has none rose from 99 to 117 and from 67 to 80. The ones looked at were mostly number boxes the truth had missed, headings in a frame, and links in a frame with an arrow.
- Harness: a try begins only when its page is open; an empty tab is closed and opened again, up to three times. Temporary Firefox profiles are kept, nothing is deleted.
- Hand: keys carry their hardware code. Parsec (remote desktop) passed on none of the keys sent without it.
- Result, `acts3` (5cfb0ab, each task twice; in brackets E111): MiniMax M3.1 Flash 18/22 (14), Hy4.1 Flash 17/22 (11), Mistral 5 Flash 15/22 (13), GLM 5.3 15/22 (13), gemma-4-e4b 9/22 (2). The four cloud models together 65/88 after 51/88. This is the open set on which the fault was found.
- Part of the gain can be the harness: the check that a page is open came with this version, and six tries of E111 had begun on an empty tab.
- What is left there: the two shops (vegetables 0 of 8 tries of the cloud models, phones 2 of 8) and the drink form.
- The hidden set was not run on this version. It is run once with the changes of E114 and E115 in, so that it is looked at less often.

### E113 - A second PC

- A laptop (Core i3-1215U, 8 GB, Intel UHD, on battery) was set up through Parsec by the eye and the hand themselves (`hand/tools/second_pc`): one setup script, one run script, the model's key stays on the main PC.
- The eye needs 5 to 6 s for a full look at the screen there, 16 s for the first one, against 0.4 s on the main PC (RTX 3060). On its processor alone it is 12 to 13 s.
- First task there, `act3_colour_code` with Mistral 5 Flash: passed in 108 s, against 21 and 22 s on the main PC. Before that one try ended in a time-out of the eye or the hand that has not been explained.
- That task proves less than it should: only the red value stood in the page when the model gave the right code, so it can be answered without the page. Its check has to ask for the page's own state.
- Runs: `acts3` once, under way.

### E114 - Lists are seen as lists

- Why: E112 left 19 of 63 and 17 of 91 lists (`select`) seen as such. A list taken for a text box is typed into, one taken for a button is not known to have options.
- Eye: a drawn outline with an arrow that points down at its right end is a list, also when its value stands in the middle; a text box and the list of units in one outline are two controls. (The two counts of E112 and those here are not counted alike: here a list counts as seen when any element on it is a Dropdown, which gives 24 and 18 before the change.)
- Result: 50 of 63 on the tuning half (24 before), 38 of 91 on the other half (18), totals only looked at. Text boxes unchanged.
- Side effects, against the eye before E112: 64 of 234 ordinary screens changed. All the new lists that were looked at are lists. Among the new text boxes are wrong ones, from E112: headings in a frame ("MANUFACTURERS"), the cells of a table, links in a frame ("Time conversion"). The eye's own benchmark is unchanged (34 cases).

### E115 - Whose "Add to cart" it is, and the agent without the harness's rules

- Why, first part: both shops of `acts3` fail although their pages are easy to read. In the list the names of a row of products come first and then a row of equal buttons, and nothing ties them together. The rule from before looked 60 px up from the button: too little for the phones (name, price, instalments, button), and for the vegetables it named the "-" and "+" of the amount.
- Measured first: 59 pictures of real shops and lists of cards, where the page tells which card a button belongs to. Sites split at random before scoring; the two shops and one more were put in the tuning half by hand. Only buttons that do something (add, view, buy, ...) count; that was decided after the first look at the tuning half, before the other half was scored.
- Change, in the list itself (`scene_text.py`), so for every agent: `Button "Add to cart", for 'Pixel 4'`. The name is looked for in the button's column up to the next button of that name, over it or under it; prices, ratings and signs are no names; it has to stand where the names of the other cards stand.
- Result, tuning half (71 buttons): right 42, wrong 3, unclear 2, no name 24; the rule from before 35, 6, 13, 17. Other half (61 buttons): right 23, wrong 4, no name 30, button not seen 4; before 12, 0 (5 unclear), 40, 4. The version before the last one had 24 right and 7 wrong there; the totals of that half were therefore looked at twice.
- Why, second part: an audit by another model pointed out that all scores here are those of `desktop_run.py` with the rules of `progress.py` (about 2,700 lines), while the agent people start themselves (`sight_agent.py`, Cue) has none of them. That is right, and it was never measured.
- New: `real_sites.py --product` runs `sight_agent.run_goal` in the same Firefox with the same checks. Of the harness only the pause key, the window in front, the pictures and two limits stay: no consent is given, and a human check ends the run.
- `sight_agent.py` no longer sends a strict format to NanoGPT, for the reason found in E94.
- Hand and Cue, not part of the scores: Enter and Space on a control whose click needs a person need one too; after Tab they ask only where such a control is on screen. A field that shows only dots is a password field. The emergency stop is read while typing and waiting. A person's yes holds for that control in its place, no longer for any control of that name. Cue replaces the old text of a field, hands the model its earlier notes, and waits for a yes instead of ending. Not covered: Enter in a text field of a form whose button is "Buy".
- Result, `acts3` x2 with Mistral 5 Flash (f2959c7): 16/22 with the rules, 12/22 without. With 22 tries each that is no proven difference. The two shops are not solved: with the rules the phones passed 1 of 2 and the vegetables 0 of 2, without them none of 4.
- The ten failures without the rules are all the same: the agent stopped by itself as "stuck", after 5 to 17 actions. No answer was wrong. See E116. The batch was stopped there, five tries into the next model, to go on with E116.

### E116 - The plain agent gave up too soon; where the time of a step goes

- Why: E115. Of the plain agent's 157 answers from the hand 11 were "Stale" and 15 "TargetLost": the page had moved a little and nothing was sent. Each counted as a failed approach, and four in a row ended the run. Also, the agent's own instructions name the key "page_down", which the hand did not know.
- Agent (`sight_agent.py`): on such an answer it looks again and sends the same step while the page and the control are where they were (`desktop_run.py` has done so for long). A control with a name is never used by its place alone, since the hand could not see then that it says "Buy". A step that was not sent is no failed approach. It gives up after eight failures in a row instead of four.
- Hand: "page_down", "page_up", "arrow_down" and the like are understood, and the keys for minus, plus, comma and full stop ("ctrl+-").
- Time, measured on saved pictures by Codex with a dry-run hand, before any change (medians of 10 clicks): the look before the step 1.7 ms and the agent's look after it 2.5 ms when nothing moved, since the eye keeps its last result; hovering and watching for adverts 206 ms; waiting for the effect 180 ms, 110 of them one real look. One click takes 0.40 s, a typed field 0.56 s.
- So handing the last look on to the agent, or leaving out the first, saves milliseconds on a page that stands still, and on one that moves the look is needed. Neither was built.
- The 46 to 67 % of the time "outside the model" (E97, E98) hold the start and end of Firefox and waiting for pages too. In E115 it was 57 % with the rules (4.9 s per model call) and 51 % without (3.5 s). `sight_agent.py` now logs the seconds of every look and every step, to see what is left.
- Runs: `acts3` x2 as `--product` with Mistral 5 Flash; with MiniMax M3.1 Flash and gemma-4-e4b x2 both ways; then `acts_holdout2` x2 both ways with all three, totals only.
- Result, x2 each, without the rules / with them. `acts3`: Mistral 14/22 (12 before the fix) / 16 (from E115), MiniMax 16 / 16, gemma-4-e4b 4 / 9. `acts_holdout2`, totals only: Mistral 12/16 / 15, MiniMax 9 / 12, gemma-4-e4b 6 / 9. No set broke off.
- Together 61 of 114 without the rules and 77 of 114 with them; on the hidden half 27 and 36 of 48, the same direction for all three models. So the rules help, and none is dropped on this evidence. Which of them do the work is not known. The gain of the fix itself for Mistral, 12 to 14 of 22, is within chance.

### E117 - What failed once may work later

- Why: E116 (`acts3` x2, `--product`). Mistral 14/22, MiniMax 16/22 (with the rules 16/22 too), gemma-4-e4b 4/22. Of gemma's 18 failures 16 still ended as "stuck", MiniMax had one and Mistral one. In those runs two blocked repeats anywhere in the task ended it, whatever went well in between; scrolling on with the same amount counted as a repeated failure from the second time; and "Submit" pressed too early stayed blocked after the form was filled. Seen on most of the sites of the set.
- Change (`StuckTracker`, so the plain agent and Cue; the harness with its rules does not use this part): a step that leads on gives everything that failed before one more try and sets the count of blocks back. Scrolling on to a screen not seen before is progress; up and down over the same ones is not. A ticked choice counts as a change, and all names on the screen are compared, not the first 40. The model is told that a repeated step may have worked already.
- Runs: `acts3` x2 and `acts_holdout2` x2 as `--product` with all three models, against E116.
- Result, after / before. `acts3`: Mistral 17/22 / 14, MiniMax 16 / 16, gemma-4-e4b 6 / 4. `acts_holdout2`, totals only: Mistral 14/16 / 12, MiniMax 13 / 9, gemma-4-e4b 5 / 6. Together 71 of 114, before 61; hidden half 32 and 27 of 48. With the rules (E115, E116) it was 77 and 36. No set broke off.
- The direction is right, but 10 of 114 is within what chance can do, and the runs were not made side by side: E116 ran hours earlier. Kept.
- On `acts3` 11 runs ended as "stuck" instead of 18; 13 ran out of steps instead of 11, so part of the gain is only a later end. gemma still ended 9 of its 16 failures as "stuck".
- The vegetables shop failed all 6 tries again, the phones shop too (MiniMax had 2 of 2 there in E116).
- Found on saved pictures of the vegetables shop: the bag that opens the cart has no name in the list, or is called "Home", and the minus and plus of the amount mostly have none. The models click the words "Items / Price" beside the bag, which do nothing. The eye's list of icons has neither a cart, a bag nor a minus. Next.

### E118 - Where the time goes, and models that think less

- Why: Nick wants it as fast as OpenAI's Skydive or faster. Speed comes before the names of filled boxes.
- **Counted (E117, `acts3`, plain agent, 22 tries per model):** a task takes 81 s (Mistral), 116 s (MiniMax) and 110 s (gemma-4-e4b) on average. Of that the model has 55, 72 and 69 %, looking at the screen 2 %, clicking and typing 16, 13 and 11 %, and the rest 27, 13 and 18 %: Firefox starting and closing, saving pictures, and calls whose step was blocked. A task has 9 to 12 calls.
- So cutting repeated looks, planned before, can save 2 % at most. It is dropped.
- **What a reply is made of (cloud, streamed, one request at a time, saved screens of shops):** nearly all of it is waiting and hidden thinking; the first word of the answer comes at 1.95 of 2.08 s (Mistral) and 2.31 of 2.31 s (MiniMax). A shorter answer format halved the answer and saved nothing.
- Mistral 5 Flash and MiniMax M3.1 Flash refuse to stop thinking and take "low". 6 screens, 3 times each, now / low: Mistral median 2.2 / 2.2 s, slowest 10.9 / 6.6 s, right first step 12 / 12 of 18; MiniMax 2.0 / 1.5 s, slowest 12.5 / 3.3 s, right 10 / 9.
- DeepSeek V4.1 Flash and Qwen 3.8 27B do not think unless told how much, and "low" makes them begin: 1.8 to 2.4 s and 1.2 to 1.7 s. They must not get it. Qwen without it was the fastest of the four, 1.2 s, and right 15 of 18.
- Few screens, one kind of page, first steps only: a hint, no result.
- Change: `SIGHT_THINKING=low` asks for less thinking, only from the two models above. Off unless set. The tokens of every call are logged.
- Runs: `acts3` as `--product`, one try per task and set, in turn low and as before, twice, for Mistral and MiniMax; Qwen 3.8 27B twice.
- Result, low / as before. Solved: Mistral 15/22 / 15, MiniMax 12 / 13, together 27 of 44 / 28. Average time of a task: Mistral 66 / 76 s, MiniMax 60 / 168 s. Median of the solved ones: 32 / 32 and 34 / 69 s. Median model call: 2.7 / 3.8 and 2.3 / 5.5 s, slowest tenth from 5.1 / 7.9 and 3.9 / 19.9 s. Calls per task: Mistral 10.5 / 8.8, MiniMax 11.6 / 13.3.
- So as many solved within chance, and faster: MiniMax by far, Mistral little, since it needed more calls. **Low is now the default for these two, in Cue too; `SIGHT_THINKING=full` turns it off.** The hidden sets were not run with it.
- Qwen 3.8 27B: 9 of 22, 49 s, median call 1.6 s. The fastest, and it solves too few. Its 15 of 18 right first steps on saved screens said nothing about whole tasks.

### E119 - Moves the program finishes by itself, so the model is asked less often

- Why: after E118 the number of calls (9 to 12 per task) is what is left to cut. **Counted on 2026-12-30 (`acts3`, plain agent), per task, Mistral / MiniMax:** 1.6 / 2.1 calls did nothing but scroll, 1.1 / 2.0 replies were cut off because a control had moved, 2.0 / 3.7 times a lone click followed a lone click (partly the two halves of a dropdown), and clicks without an effect waited 3.9 / 4.1 s in all. The button after a filled form took a call of its own in 0.15 to 0.23 of the tasks.
- Not the same as E96 (steps ahead): there the model named further steps for screens it had not seen, and mostly the thing was not there. Here one step is finished, or done with what is on the screen.
- Change (`shortcuts.py`, for `sight_agent.py` and Cue, off unless `SIGHT_SHORTCUTS=on`):
  - `select` opens a dropdown and clicks the option of that name, only if exactly one such option is new on the screen. The caption of a dropdown stands for the dropdown.
  - `scroll` with a text scrolls on until the text shows, the page ends, or ten times.
  - A control that moved in the middle of a batch is found again by its name, if only one had it before and only one has it now.
  - A click waits 1.8 s for an effect instead of 3. Of 657 clicks that worked, 15 took longer than 1.8 s in all. If the screen changed after that, the model is told so.
  - The model is told to put the button of a form at the end of the same batch, with two examples.
  - Every press goes through the hand and its gates as before; an option is checked for consent like a click.
- First replies on saved screens, Mistral, 3 tasks x 6: with the button or the whole search in one reply 17 of 18 (before 2 of 18), one reply was only a sentence. MiniMax and Qwen take up little of it.
- The harness now logs `agent_seconds`: without starting and closing Firefox, pictures and the pause.
- Runs: `acts3`, plain agent, less thinking (E118), on and off in turn, twice each for Mistral and MiniMax; then `acts_holdout2` twice each with Mistral, totals only.
- **Result (2026-12-30, commit 1c4e789), on / off; seconds are the agent's own time:**

| | passed | seconds, all tasks | seconds, passed tasks (mean; median) | calls per task |
|---|---|---|---|---|
| Mistral, `acts3` | 16 / 17 of 22 | 37.8 / 48.3 | 29 / 33; 12 / 31 | 6.7 / 9.9 |
| MiniMax, `acts3` | 14 / 14 of 22 | 47.8 / 46.6 | 30 / 29; 19 / 25 | 11.2 / 12.0 |
| Mistral, `acts_holdout2` | 14 / 14 of 16 | 26.1 / 30.3 | 27 / 20; 21 / 18 | 5.4 / 6.9 |

- One Mistral run with the moves on broke off with a harness error and counts as failed with 0 s (see E120). Without that task on both sides: 35.6 / 43.9 s, so about a fifth faster, not the 22 % of the table.
- Mistral asks a third less often on `acts3`. MiniMax gains nothing: it seldom uses the moves. On the hidden set all tasks together were 14 % faster, but the passed ones slower; 16 runs are too few to tell which holds.
- `select` worked 14 of 28 times. Of the rest, 9 did not find the option: 3 times it was "Yes", which the eye read as "Yes-" (seen on two of the three pictures), the others were mostly text boxes. 4 were presses on "Search" without effect, 1 was stale.
- The failures looked at (signup, route twice, time sum, drink form) were not caused by the moves, except that the missed "Yes" cost turns in the drink form. The signup fails more without them (3 of 4, with them 1 of 4): the site's message after Submit shows up outside the view. Open, seen on one site only.
- **Kept, now the default** in the agent and Cue (`SIGHT_SHORTCUTS=off` turns it off): no fewer passes beyond chance, and faster with Mistral.

### E120 - The agent does not close its own window; "Yes-" is "Yes"

- Why: three `acts3` runs on 2026-12-30 (StackDemo, OSRM, GreenKart; both models, moves on and off) broke off with "window is no longer open". Firefox had ended normally (exit code 0) right after a click on "X" or on a control without a name. The frames show nothing else that could close it, but the log of a broken run does not hold the point of the click, so this is the likely cause, not a proven one.
- Change: in a run tied to one window, a click on that window's own X (right 55 pixels, top 34) is refused with the reason, unless the goal speaks of closing, quitting, minimising or maximising. In the agent and Cue.
- Change: `select` takes an option read with a dash or dot at its end, only if no option has exactly the name, and only if one fits. On a text box it says to use `type`.
- Not covered: Alt+F4, Ctrl+W, the X of the last tab.
- Runs: `acts3` twice each with Mistral and MiniMax, for faults rather than a comparison.
- **Result (2026-12-30, commit 478068b):** no run broke off (before: 3 on that day). The refusal was never needed in these 44 tries, so that it works live is not shown, only by its test. `select` worked 17 of 21 times (before 14 of 28). Passed: Mistral 17 of 22 in 44.0 s, MiniMax 16 of 22 in 38.9 s (agent's own time, all tasks). In E119 with the moves on it was 16 in 37.8 s and 14 in 47.8 s: this much differs from round to round without a cause we know. The two shops account for 8 of the 11 failures. Kept.

### Side by side with Skydive - preparation (2026-12-30)

- What is known, from OpenAI's own pages: one model (GPT-6.1 Terra) fed with a live video of the whole desktop instead of single pictures; actions 17 times faster than their old computer use at the Default tier; safety checks that can stop an action before it happens; about 2 minutes per OSWorld 2.1 task against 11 before; no success rate published. Frame rate, resolution and how actions are given out are not published.
- The free trial for Plus is one hour in all for us: it starts at first use and is filled up after seven days, and the offer ends on 2027-01-02, 10:00 PT.
- `side_by_side.py` opens the same tasks in the same clean Firefox, records the main screen, times them by a key and judges them by the same checks. A person gives Skydive the task. Our own runs are recorded with `SIGHT_RECORD=on`. Only open sets are used, never a hidden one.
- OpenAI's terms forbid using its output to develop competing models and taking its services apart. So: no training on these recordings, and no looking inside the app. What is measured is what anyone sees on the screen.

### E121 - Replies that were only a sentence

- Found on the recorded runs (2026-12-30): with the moves of E119 on, Mistral answered with a plain sentence and no JSON object on 104 of 584 steps (18 %) of the open sets; without them on 4 of 222 (2 %). MiniMax never did. So E119's longer instructions caused most of it, and E119 was judged without seeing it: `for_check` leaves such turns out of the results, they stood only in the transcripts. In the book comparison it said "now I'll check Science" 14 times in a row and ran out of steps.
- Half of these turns followed another one. The program's answer, "invalid or truncated JSON reply - keep thought under 15 words", did not say what was missing.
- Tried on 24 saved moments of 8 tasks, twice each, valid replies of those that came back: as it was 33 of 48; instructions without the moves 40 of 45; a clearer message 40 of 46; a reminder at the end 39 of 42; both 41 of 41; `response_format: json_object` 45 of 45; all three 47 of 47. No element or text was missing in the 24 replies looked at, and they held 43 actions instead of 25.
- Change: Mistral on NanoGPT is asked for a JSON object (agent, Cue, `web_bench`). The clearer message for every model. The results now count turns without an action (`no_action_replies`) and the log prints them.
- Runs: `acts3` twice, `acts2` and `jobs` once, Mistral, recorded.
- **Result (2026-12-30, commit 93be7fb):** no turn without an action any more in 45 tries. `acts3` 9 and 7 of 11, `acts2` 8 of 11, `jobs` 12 of 12. On `acts3` that is no more than before (17 and 16 of 22 in E119 and E120): the turns that are now used went into the same dead ends. The book comparison, lost to 16 empty turns before, passed. Kept.
- `acts2_sample_page` broke off because the browser was closed by a click on "X" in spite of E120: most likely the X of the only tab, which the check did not cover (see E123).

### E122 - Names for icons: a small network instead of drawn shapes (eye)

- Why: cart, bag, minus and trash had no name in the list, or a wrong one ("Maximize", "Home"). The vegetables shop failed in every run because of it: the models clicked the words "Items / Price" beside the bag.
- Training pictures: 12 open icon sets (Bootstrap, Boxicons, Feather, Font Awesome Free, Heroicons, Ionicons, Lucide, Material Symbols, MDI, Phosphor, Octicons, Tabler), 46,898 drawings. The file name gives one of 39 names; all others, brand logos, letters, words and empty boxes are "none of these". Drawn at 14 to 48 pixels in random greys, with discs, boxes, number badges, lines at the edge and noise. Trained on this PC in 12 minutes; no Colab hours used.
- Measured on real pages with the boxes the eye finds, judged by the page's own words. The second group of pages was not looked at one by one, totals only:

| | right name | wrong name | no name | logo or other icon named |
|---|---|---|---|---|
| 85 pages for tuning, before / after | 53 / 103 | 21 / 27 | 101 / 45 | 29 / 34 |
| 97 pages not used before, before / after | 36 / 101 | 18 / 8 | 128 / 71 | 24 / 23 |

- Of the 27 "wrong" ones on the tuning pages at least 20 are right to the eye: hearts the page calls "delete", three dots it calls "menu".
- First try: the X logo became "Close", and carts with a line above them were not certain enough. Logos as "none of these" and lines at the edge in training helped.
- The older rules still answer when the network is unsure, except "Maximize" and "Settings", which they gave to bags and magnifiers. The buttons of a window are named by their place as before.
- Cost: 1.5 MB in the program, 118 -> 124 ms per look (median of 40 pages).
- On a saved picture of the vegetables shop the bag is now "Cart", and every plus and minus has its name. In the phones shop the hearts have names; its bag is still nameless.

### E123 - Looking at a page that still moves; typed text that did not count

- **Typed addresses "without effect".** After ctrl+l the address bar opens with a movement of its own. The hand took that spot for one that moves by itself and ignored what was typed there: "nothing on screen changed", after 4 to 5 seconds, and the Enter in the same reply was not sent. Seen on 5 sites (OSRM, The Pi Hut, metric-conversions, BrowserStack, globalsqa). Now, when nothing else counts and the step typed without a target, the hand looks for the typed text on the screen.
- **Clicks on what has just moved.** On the open sets of this evening about 80 steps ended with "isn't on screen" or an outdated target, many of them the first step after a scroll (Firefox slides) or after a click that opened a page ("Find Flights" in nearly every run). Now the agent and Cue wait after a step while more than 4 % of the picture still changes, 1.5 s at most, with the eye's quick look (20 to 50 ms, no reading). Part of `SIGHT_SHORTCUTS`.
- Only 27 of 258 steps were asked for while Firefox still showed its stop sign, so waiting for that sign alone would not do.
- The check of E120 now also refuses an X, or a sign without a name, in the row of the tabs.
- Runs for E122 and E123 together: `acts3` twice, `acts2` once, `acts_holdout2` twice (totals only), Mistral.
- **Result (2026-12-30, commit ea9fd8b):** `acts3` 9 and 9 of 11 (17, 16 and 16 of 22 in the three rounds before), `acts2` 9 of 11 (before 8), `acts_holdout2` 13 of 16 (before 14). Better on the open sets, not on the hidden one; each difference alone is within chance. The phones shop passed for the first time in the logs at hand.
- Steps on something no longer there: 3.0 and 1.6 % on `acts3` (10.7 and 6.7 % in E121), 5.7 % on `acts2` (7.5), 3.4 and 7.1 % on the hidden set (6.6 to 11.0 % in E119). A look took 0.5 to 0.6 s instead of 0.2, so the time per task stayed the same (45 s on `acts3`). Kept; since then it waits only after a step that can move the page, and looks sooner.
- `acts2_cart_jacket` broke off: the window was gone after a click on "Minus", the new name of the window's own minimise button (see E124).

### E124 - An amount that changed on a card that lights up; the window's other buttons

- **"+" without effect.** In the vegetables shop 1 became 2, and the hand said nothing had changed. The card gets a shadow while the pointer is on it, so the whole card counted as moving by itself. Same cause as the address bar in E123. Now a number of up to three digits within 90 pixels of the target that is another one afterwards counts, and the model is told "beside it 1 became 2".
- The check of E120 covers minimise and maximise too.
- **Not solvable as the hand is set:** the vegetables task asks to go on to the page with the order. The button for it says "Proceed to checkout", and "checkout" needs a person's yes at the hand. So the task cannot pass without one, however good the rest is. The hand was not changed; it is for the owner to decide.
- Open: in the phones shop cards cut off by the edge of the screen have no product named at their button.
- Runs: `acts3` twice, `acts2`, `jobs` and `acts` once, Mistral.
- **Result (2026-12-30, commit 51fad4e):** `acts3` 9 and 9 of 11, `acts2` 9 of 11, `jobs` 12 of 12 in 22 s per task (38 s in E121), `acts` 9 of 12. No run lost its window. The vegetables task now has the right goods and total after 5 and 6 calls and ends at the button that needs a person, both times. Kept.

### E125 - No way around a refusal; messages out of view

- **Found:** after "Proceed to checkout" was refused, Mistral once typed the address of the checkout page and pressed Enter. One of 12 runs of 2026-12-30 with a refusal. That must not work, whatever the site. Now the hand asks for a person when a typed web address holds one of the critical words (checkout, pay, buy, delete ...), and the model is told after every refusal not to try another way, to finish the rest and to report. Not covered: an address given in pieces, or one that does not name what it does.
- **Message out of view (signup form, which fails in about half of its runs):** the site writes "Success!" at the top of the page while the button is at the bottom. The model presses again and again, or reports that nothing was said. Now a Submit, Send, Save and the like that shows nothing gets the advice to look at the top first.
- **"Press OK to proceed" (contact form):** the model pressed esc, which cancels. **Out of stock (pliers):** it pressed "+" on a greyed button until it was stopped. One line each in the instructions (part of `SIGHT_SHORTCUTS`). Each was seen on one site only, so these two are common sense rather than counted faults.
- Open: a cart that opens in a drawer is pressed again while it still loads, and closes (Sauce Demo).
- Runs overnight: all open sets of acts and jobs twice, the hidden sets `acts_holdout2`, `acts_holdout`, `jobs_holdout` (totals only), Mistral; `acts3` with MiniMax.
- **Result (night to 2026-12-31, 08f224a, one try per task and round).** Mistral: acts3 9 and 10 of 11, acts2 11 and 9 of 11, acts 8 and 9 of 12, jobs 12 and 12 of 12 (25 s on average). Hidden sets, totals only: acts_holdout2 7 and 8 of 8, acts_holdout 5 of 8, jobs_holdout 7 of 8. MiniMax acts3: 8 of 11. Open sets together 80 of 92 (87 %), hidden sets 27 of 32 (84 %). The checkout address was not typed again in the failed runs that were read. Not separable by set: how much of this is E124 and how much E125.

### E126 - Words in the address bar, the same button of another product, the browser's own signs, captions of filled boxes

From the failed runs of the night, each seen on two or more sites or not tied to a site:

- **`scroll` with a text looked in the address bar.** After a search the address and the tab hold the words looked for, so it said "on the screen already" and did not move (clothes shop, both rounds). Now the rows of the browser do not count. The same answer made models scroll to the same text up to ten times (floor area with MiniMax, clothes): it now says what to do next.
- **"Add to cart" of another product counted as a repetition** and was blocked after a few (clothes, vegetables). A click is now remembered with the product it belongs to, or else with the address of the page.
- **The browser's own signs.** The pliers task ended twice with "window is no longer open": the model pressed a nameless sign in the address bar while it looked for the cart, and Firefox moved the page into a window of its own. The buttons of the window were refused, but still listed, and were tried again and again. Both are now left out of the list (agent and Cue), unless the goal speaks of closing the window. Not done: following the page into its new window.
- **Captions of filled boxes.** A box with a number was listed as "$300,000" with no word of what it is. Now: `Button "$300,000", for 'Home Price'`. Read through on saved pages of about 25 tasks: right for nearly all boxes of the one calculator among them (mortgage), a handful of odd but harmless ones there and elsewhere ("2026", for 'Dec').
- **Result (16d633e, night to 12-31, one try per task and round):**

| set | model | E125 | E126 |
|---|---|---|---|
| acts | Mistral | 8 and 9 of 12 | 11 and 11 of 12 |
| acts3 | Mistral | 9 and 10 of 11 | 8 and 9 of 11 |
| acts2 | Mistral | 11 and 9 of 11 | 9 and 9 of 11 |
| jobs | Mistral | 12 and 12 of 12 | 11 of 12 (one round) |
| acts3 | MiniMax | 8 of 11 | 9 of 11 |

- **Hardly a gain:** the three sets of actions with Mistral went from 56 to 57 of 68. acts is better, acts2 and acts3 are worse; each difference can be chance.
- The hidden sets were not run on this version.

### E127 - Causes found in the failed runs of E126 (agent and Cue)

- **Options of an open list read as one thing** ("0-1 2-4 5-9 10+", "3-5 15-7 7-10"): `select` did not find the option (formy, sample page). When the list is open and
  the option cannot be told apart, its name is typed and Enter pressed, then the box is read; anything else than the option in it goes back to the model. Not for
  options with one of the hand's gated words: those have to be clicked, where the hand asks. A test compares the words with `gates.rs`.
- **"Done so far" did not say what was done:** "scroll '' -> Done", "type 'Comment' -> Done". The model filled boxes again and scrolled for the same words up and down
  (sample page, 14 scrolls in a row). It says now what was typed, chosen and looked for, and whether the page ended before it showed.
- **A slow page answers after "NoEffect":** the tool shop said "Product added to shopping cart" after the hand had stopped waiting; told only that something had
  changed, the model added the pliers again (4 instead of 2, both tries). The new words are named now. Cue had no such line at all.
- **Notes:** the last 8 thoughts are kept instead of 3 (prices over five screens in books_compare). That the short memory was the cause there is a guess: thoughts
  were not in the log. They are now.
- Seen and not changed: minus and plus of the phones shop, a cut-off "Width" box in floor_area, "Remove" in the jacket's cart (needs a person), the vegetables shop
  ("Proceed to checkout" needs a person; one of the three tries got lost before that).
- Evidence before the run: 393 tests of the Python suite, 5 of them new. No Rust changed.
- **First result (f354ba4, six tasks that had failed, three tries each):** formy 3/3, books_compare 3/3, floor_area 3/3, pliers 2/3, phones 2/3, sample page
  1/3: 14 of 18. These were picked because they had failed, so some of the gain is chance. The full round follows with E128.
  One failed try of the sample page was stopped by the harness at a human check.

### E128 - The search by scrolling passed what it looked for (agent and Cue)

- **Found in the sample page, now that thoughts are in the log:** `scroll` to "Name" from the top said "the page ended and 'Name' did not show"; the form is right
  below the heading. Measured from pairs of pictures: one notch moves the page by 102 px. The model may ask for 10 notches (1020 px, the page shows about 760), and an
  advert at the foot leaves about 450 px, less than the usual 5 notches (510). The model was then at the foot of the page, lost, and zoomed out and went to and fro.
- Change: the search goes 4 notches at a time whatever the model asks (up to 20 times); when nothing is found it goes back to where it began and says so. A plain
  scroll of more than 7 notches says that part of the page was not seen. The amount of every scroll is in the log.
- **Result (9e0f6d9, night to 12-31, one try per task and round).** Mistral: acts3 9 and 10 of 11, acts2 9 and 9 of 11, acts 11 and 9 of 12, jobs 12 of 12; MiniMax
  acts3 9 of 11; the sample page alone 3 of 3 (1 of 3 before). Hidden sets, totals only: acts_holdout2 8 of 8, acts_holdout 5 of 8, jobs_holdout 8 of 8.
- **No gain over all:** the three sets of actions 57 of 68, as in E126 (56, corrected) and E125 (55, corrected; see E129). The fault it was made for is gone, others are not.

### E129 - A second look before "done"; passes that were none (agent, Cue and the test's own checks)

- **Found in the failed runs of E128:** 5 of the 11 failures of Mistral in the sets of actions said "done" with a wrong result, and four times it stood on the last screen: weight 65
  for 91, 6 iPods for 3, "Pliers" for "Combination Pliers", a form not sent.
- **Change:** at "done" a fresh request gets the task, the steps, the answer and the last screen, none of the model's thoughts, and compares what was asked with what is
  shown (`second_look.py`). A fault goes back to the model, twice at most; if it does nothing and says "done" again, that counts. A failed request never holds up a run.
  A difference of one letter or a sign ("Garden chain", "Good.morning") is taken for a misreading; never for digits. `SIGHT_SECOND_LOOK=off` turns it off.
  The December try of this idea (gemma-4-e4b, the model's own prompt) had kept 36 of 42 wrong finishes.
- **Offline, all 499 finished runs of Mistral in the open sets since 12-29:** first wording 7 of 20 wrong ones found, final one 13 of 20 (4 of the other 7 failed on the page's
  address or the way a number is written). Of 479 passes 27 were questioned with the last wording but one; with the final one, asked again for those 27 and 80
  others, 9 were, 5 of them rightly (below). **The wording was made on these same runs**, so expect less on others. About 3 s per task.
- **It showed that some passes were none.** Phones shop: the iPhone 11 Pro costs 699 like the iPhone 12 Mini, so the subtotal fitted; 6 of 11 passes since 12-29 had the wrong phone. To-do list:
  the wrong task ticked, "2 left" all the same, once. Both checks now read the last look too. **Corrected:** E125 acts3 9 and 9 (not 10), MiniMax 7 (not 8); E126 acts 11 and 10 (not
  11), MiniMax 8 (not 9); E127 phones 0/3 (not 2/3), so 12 of 18; the acts3 round of ea9fd8b 8 (not 9). In at least two passes of calculators the model did the sum itself: right answer, not the
  way asked; left as they are. The hidden sets were not looked through, so they may hold such passes too.
- **Result on the desktop (fc65a06, 12-31 04:31 to 06:56, one try per task and round).** Mistral: acts3 10 and 10 of 11, acts2 8 and 9 of 11, acts 8 and 10 of 12 (55 of 68), jobs 12 of 12; MiniMax acts3 8 of 11.
  Hidden sets, totals only: acts_holdout2 8 of 8, acts_holdout 6 of 8, jobs_holdout 8 of 8 (22 of 24; 21 in E128). **No gain over all.** Wrong finishes in the open sets of Mistral: 3 (5 in E128), but not thanks to the
  second look: it objected in one task only, twice and wrongly (a row total without a tax; it passed all the same, some steps later). Of the 3 it let pass, one reply was empty, one answer was
  invented and nowhere on the screen, and one form's "Thank you" was taken for the site's reply. Most other failures: see E130.

### Read, not tested: open projects like Skydive (2026-12-31)

- Read only: READMEs, one protocol page, one paper. No code of theirs was run or copied, no recovered code or prompts of OpenAI's app were read. Numbers are the projects' own unless said otherwise.
- **Most are shells** around somebody's model with the usual picture, thought, click; the directory of openskydive.ai (172 projects) says so too.
- **approximatelabs/OpenSkydive:** own 9B model for the hand only, a decision about every 300 ms, movements in slices of 33 ms, with a larger planner beside it. 24 of 60 on their OSWorld selection with the planner,
  20 of 60 without. About 18 GB of video memory: not on the RTX 3060. Their summary of a comparison with one and the same model (GPT-6.1 Terra): on screens that wait, step by step is as good as Skydive; on moving targets 0 hits against 7.
- **Skydive-Neo** (arXiv 2612.36607): 35B, 48 % of OSWorld-Verified by voice, 58 % for the same model by text; no time per task, no check after an action described.
- **colonelpanic8/freefall** (client of the real Skydive): thinking effort is the main control of its delay. **vibheksoni/skydive-sdk:** each action names the picture it was decided on.
- **walidboulanouar/freefall:** reads the box again after every action; simple commands go without a model (their figures: 23 ms); small questions go to a small fast model.
- **localdive:** a short list of possible actions scored by a local model in one pass, a question to the person when it is not sure.
- **To try, in this order:** (1) read a box back after typing and say when it holds something else (act2_bmi: 65 stayed where 91 was typed; wanted on a second site first); (2) plain steps without a model or with a small local one;
  (3) their public results of 36 open model settings for our own choice of models; ComponentBench (300 web controls) as a further test.

### E130 - The browser's own signs, slow carts, the way to the checkout page (agent, Cue and hand)

- **Found in E128 and E129:** Firefox's button for the list of tabs is read "Ca" and was taken for the cart (breadboard twice, iPod, pliers); "Close" in the list that opened closed the only tab, and
  Firefox with it: "window is no longer open". Its "Menu" and "Close" were also pressed for those of the page (to-do list, routes, phones). E126 had hidden the nameless ones only.
- **Change:** in the rows of the address and the tabs only back, forward, reload, new tab, the address and the titles are listed, unless the goal is about the browser or a window. An address without a
  path ("bstackdemo.com") counts as one if it stands that high. On 45 saved screens: 3,604 elements became 3,000; read through, nothing of a page was among those left out; on 2 screens no address was found.
- **Slow carts:** after "Add to cart" with no visible effect the model pressed it again (jacket, clothes, pliers before). It is told now to look at the cart first.
- **Checkout page (Nick's yes, 12-31):** a click on exactly "Proceed to checkout" passes if the operator allowed it at the start (`HAND_ALLOW_CHECKOUT_PAGE=1`), the task asks for it and the mode is guarded.
  "Checkout", "Buy", "Pay", "Place order", Enter on the button and a typed checkout address ask as before.
- **An address with "checkout/cart"** is the cart itself in OpenCart and Magento; the rule of E125 stopped it (iPod, twice). It passes now, if no other such word is in it.
- **Second look:** an empty reply is asked for once more, with room for 3,000 tokens; the same objection is not made twice.
- Evidence before the run: whole Python suite (410) before the last small change, agent and Cue (333) after it; all Rust tests; clippy clean.
- **Result (12-31, Mistral, 68 tasks of the action sets):** acts3 10 and 9 of 11, acts2 10 and 9 of 11, acts 8 and 10 of 12: **56 of 68** (E125 55, E126 56, E128 57, E129 55). Reading jobs 12 of 12.
  Hidden sets, totals only: 8 of 8, 6 of 8, 7 of 8 (21 of 24; 22 in E129). MiniMax, acts3 once: 11 of 11 (8 in E129, 9 in E128). **No gain with Mistral: five rounds lie between 55 and 57, which is chance.**
- The vegetables task, never possible before, passed once of twice with Mistral and once of once with MiniMax. One wrong finish in the open sets (contact form: "Thank you" stood on the page before).
- **The window was closed twice all the same** (iPod, clothes), after a click on "Close": see E131.

### E131 - "Close" counts only where it was seen (agent and Cue)

- **Found in E130:** the model chose the "Close" of a shop's message. The hand looks a name up again on the whole screen when it is gone from its place; if the message has faded, the one "Close" left is that of the
  tab, and Firefox ends. The last frame before the end of the iPod run shows the message with its X still there. Hiding the browser's signs from the model (E130) cannot help: the hand sees them. That the message had faded is
  concluded from the code and the order of the steps; the log of a broken run does not hold the point of the click.
- **Change:** for "Close", "X", "Menu", minimise, maximise and restore the request says `in_place`, which the hand has had since the first test runner and only that runner used. Gone from its place: "TargetLost", nothing is clicked, the model looks again.
- Evidence before the run: 413 Python tests; the hand's own test `in_place_never_takes_the_same_name_elsewhere`.
- **Result (12-31, Mistral, 35 tasks):** acts 11 and 10 of 12 (8 and 10 in E130), acts3 9 of 11. No window was closed; twice "Close" was gone from its place, nothing was clicked and the run went on. One short check: it shows that the fault is gone, not that the score is higher.
- Two wrong finishes (pliers, phone). Failures by steps: clothes, the phones shop, floor area.
- **Second look in E130 and E131, first real catches:** the sample page ("Graduate" sent for "Post Graduate") and the stones (pounds taken for stones); both tasks still ran out of steps. The iPod's odd row total set off a false alarm again.

### Side by side with Skydive (2026-12-31)

- The free hour, tasks given by Nick, recorded with `side_by_side.py`. **Skydive: 17 of 17, one try each, median 14.0 s, mean 16.3 s** (11 of acts3, 6 harder ones), timed from the stop button in its bar; the key presses were late.
  The checker said no for two: the drink form (the window had gone on to another page when it was judged) and the sample page (no answer was entered, since it had faded in the picture used). Both are right in the video.
- **Ours, same tasks, same day (E130, E131):** Mistral 36 of 42 tries, passed ones median 33.5 s, mean 46.4 s; MiniMax 11 of 11 on acts3, median 37.7 s. These tasks were open to us for days, not to Skydive.
- Seen in the video: about one action a second in the vegetables shop; it saw 1 carrot instead of 2 in the cart, took it out and put it right, 21.3 s in all. It writes its answer on the screen beside the place it was read, once with an arrow.

### First try of a spreadsheet (2026-12-31, not a test set)

- Nick's question. freesheet.app, an empty sheet: a budget of four items, formulas for what is left, a row of totals. **Mistral failed (40 steps, 324 s), MiniMax failed (40 steps, 300 s).**
- **Seen:** in both the table became a staircase. Here Enter goes straight down and not back to the first column, and ctrl+home does nothing; the models sent up to eight keys at once as for Excel and did not look where the words went. Formulas then named the wrong cells (#ERR).
- **What the model was told:** no line said which cell is chosen or in which column a word stands. "G3", the chosen cell, was listed as an icon. Empty cells were about 150 nameless text boxes.
- Mistral tried for 15 steps to repair a formula whose letters did not fit its place. MiniMax found out in step 25 that the table stood in J to M. It also pressed win+r twice; the hand refused to type there.
- The eye does read most column letters and row numbers (8 of 11 and most rows on one picture), evenly spaced, so every cell can be worked out from them.

### Direction of the eye (Nick, 2026-12-31)

- The goal is robotics. **The core reads any screen from pixels alone and must do the whole job by itself.** Other sources (the operating system's list of controls, a cable into a trusted PC) are modules: off unless
  switched on, each fact marked with its source, never needed. Scores are given with all modules off first. Work goes into the architecture: a change stays if it helps on several kinds of programs, not one.

### E132 - A picture of the screen beside the list (agent, `SIGHT_PICTURE=on`)

- In 131 experiments no model was ever given a picture. **Quiz on five saved screens** (three of the spreadsheet, two shops; 15 questions on cells, 5 on words, 4 on places to click; one try each, temperature 0):

  | given | Mistral 5 Flash: cells, words, places, median | MiniMax M3.1 Flash | Qwen3.8 27B | Qwen3-VL 8B |
  |---|---|---|---|---|
  | list (as today) | 0, 5, 4, 15.5 s | 0, 3, 2, 13.7 s | 2, 4, 2, 1.4 s | 0, 4, 3, 2.5 s |
  | text map | 0, 5, 2, 16.4 s | 0, 2, 1, 11.2 s | 1, 3, 3, 1.1 s | 0, 4, 1, 1.8 s |
  | picture 1180x860 | 15, 5, 0, 4.1 s | 15, 5, 4, 2.1 s | 12, 5, 4, 2.2 s | 5, 5, 3, 2.6 s |
  | half size | 15, 5, 0, 4.7 s | 0, 5, 3, 12.3 s | 7, 5, 4, 1.5 s | 6, 5, 3, 2.0 s |
  | a third | 0, 3, 3, 17.9 s | 0, 3, 3, 11.3 s | 1, 4, 3, 1.5 s | 0, 4, not scored again, 1.8 s |
  | picture and list | **15, 5, 4, 2.3 s** | **15, 5, 4, 2.3 s** | **13, 5, 4, 1.9 s** | 4, 5, 1, 2.2 s |

- The zeros of Mistral and MiniMax are mostly no answers: they thought until the 3,000 tokens were used up. The places of Qwen3-VL are given in thousandths; read as percent they were scored 0 at first and are corrected here by hand.
- The questions were made after a failure on these very screens: this shows what a picture can do there, not how much it helps elsewhere.
- **Tokens of one picture:** Mistral about 1,370 (half size 380), MiniMax 1,340 (360), Qwen 1,010 (240), Gemma 4 e4b 250 (100). A step has about 2,500 tokens in today.
- **The budget with the picture, Mistral, once: still failed** (40 steps, 505 s). It now names the cells rightly ("the headings are in A1:D1, clear E1:G1") but is stopped by two faults of ours: the hand says "nothing changed" after
  words that did appear, which drops the rest of the step, and an empty place cannot be clicked, since it is not in the list. MiniMax's run was ended by me early, to free the graphics card.
- The text map showed a fault of the eye: rows of cells found twice, one row apart, with the same words.
- **The same quiz with local models** (LM Studio, RTX 3060 12 GB, nothing else on the card, no long thinking; cells of 15, words of 5, places of 4, median time):

  | given | Gemma 4 e4b | **Gemma 4 12B QAT** | Bonsai 27B (1 bit) | Qwen4 35B-A3B (partly in main memory) |
  |---|---|---|---|---|
  | list (as today) | 0, 3, 3, 1.1 s | 0, 3, 3, 2.6 s | 0, 2, 0, 3.5 s | 2, 3, 1, 8.5 s |
  | text map | 0, 3, 1, 1.0 s | 1, 3, 0, 2.1 s | 0, 2, 0, 2.3 s | 3, 3, 0, 6.5 s |
  | picture 1180x860 | 1, 4, 0, 1.1 s | **14, 4, 4, 2.0 s** | 1, 4, 3, 4.1 s | 14, 4, 4, 10.2 s |
  | half size | 0, 2, 0, 0.9 s | 2, 3, 0, 1.6 s | 1, 4, 3, 2.2 s | 9, 4, 4, 6.6 s |
  | a third | 0, 1, 0, 0.9 s | 1, 1, 0, 1.7 s | 0, 2, 0, 1.8 s | 1, 2, 2, 6.3 s |
  | picture and list | 0, 3, 1, 1.3 s | 11, 4, 3, 2.8 s | 3, 5, 0, 6.0 s | 13, 4, 1, 12.8 s |

- **Gemma 4 12B with the picture alone reads the sheets as well as the cloud models, in 2 s and with about 370 tokens in.** Beside the list it does worse than with the picture alone. With its thinking on it used up 1,500 tokens
  and answered nothing in 40 s; `reasoning_effort: none` stops that. Our agent does not send this to LM Studio yet.
- It takes 10.4 of the 12 GB with 8,192 tokens of context; an eye took 2.3 to 3.4 GB after hours of use. Both together do not fit.
- **Result on the action sets, picture and list, Mistral 5 Flash, one pass (2026-12-31, `c6696dc` and later): acts3 11/11, acts2 11/11, acts 12/12, together 34/34** (mean 43, 43 and 46 s). The full round
  before it had 28/34 twice with the list alone. Single pass; second pass, MiniMax and the hidden sets still to do.

### E133 - Acting at a place in the picture (agent, `SIGHT_POINT=on`, always on with `SIGHT_PICTURE=only`), and Gemma 4 12B on this PC

- A reply may give `x` and `y` in percent instead of a number of the list. What is listed there is used; otherwise the place itself is pressed.
- **Gemma 4 12B QAT, LM Studio, RTX 3060 12 GB beside the eye (`SIGHT_LOW_MEMORY=1`), no thinking, one pass each (`610374c`, 2026-12-31 19:11-22:20):**

  | set | list | picture and list, with places | picture only |
  |---|---|---|---|
  | acts3 | 5/11 | 6/11 | 1/11 |
  | acts2 | 4/11 | 3/11 | 1/11 |
  | acts | 2/12 | 2/12 | 1/12 |
  | together | **11/34** | **11/34** | **3/34** |

- The quiz promised more: reading a picture well is not the same as working from it. Nothing was cut off (longest request 5,488 of 8,192 tokens). Median reply 4.5 s, one action in 9 of 10 replies, a task took 80 to 120 s on average.
- Faults seen over the 102 runs: in 63 the same reply came twice in a row; 24 times `type` came with `keys: "enter"` and the Enter was dropped; scroll amounts such as -5000000000000000 (mostly harmless, a search is capped,
  but 9 went to the hand as they were); adverts taken for part of the page, up to "Continue to Installation" of a browser extension (refused by the guard).

### E134 - The Enter after a text, amounts held, and thinking only when it repeats itself (agent)

- `shortcuts.as_meant` (agent and Cue): `type` with `keys` enter or tab becomes two steps; without a text only the key is pressed; scroll amounts are held to 30.
- **Stuck moments asked again offline** (40 of the 63, the runs that had a list; "changed" = other actions than the repeated ones):

  | asked | changed | median |
  |---|---|---|
  | as before | 3 | 4.9 s |
  | with a note "the same answer is refused" | 15 | 3.5 s |
  | without its earlier notes | 16 | 4.3 s |
  | temperature 0.8 | 17 | 3.7 s |
  | with thinking allowed | **20** | 15.0 s |

- Some of the 40 were rightly the same ("done" again after a second look). Read by eye, the thinking answers were also the most sensible; two never ended (up to 74 s). Changed is not the same as right.
- So a local model that is told not to think may think once when its reply is the last one over again (`llm_providers.thinking_body`, 2,000 tokens at most), before anything is pressed. Agent only, not in Cue.
- **Result (`2f8d561`, Gemma 4 12B as in E133, one pass each, 2026-12-31 22:49 to 2027-01-01 01:54). "Scored" is what the run said, "whole answer" is after the fault of E135 was taken out of the scoring:**

  | | acts3 | acts2 | acts | all actions | jobs |
  |---|---|---|---|---|---|
  | picture and list, before (E133) | 6 | 3 | 2 | 11/34 | not run |
  | picture and list, scored | 4 | 4 | 3 | 11/34 | 5/12 |
  | picture and list, whole answer | 4 | 4 | 4 | **12/34** | **9/12** |
  | list only, before (E133), whole answer | 5 | 5 | 2 | 12/34 | not run |
  | list only, scored | 3 | 6 | 1 | 10/34 | 5/12 |
  | list only, whole answer | 4 | 6 | 1 | **11/34** | **9/12** |

- The three changes did not raise the score. They stay: each takes out a fault of ours and none is seen to do harm. One pass per task, so differences of one or two tasks say nothing.
- Not in these runs: a key named in the field `text` instead of `keys` (14 replies in the logs, e.g. ctrl+home, enter) is now pressed (`shortcuts.as_meant`).

### E135 - The answer was cut at 180 characters (agent, Cue and so the scores)

- **Found** because several "wrong" answers ended in the middle of a sentence. `run_goal` kept the first 180 characters of a reply's thought, and with "done" that is the answer: what the user is shown, what the second look (E129) checks and what the tests read. Cue cut at 240. In the agent since its first version.
- Scored again from the whole replies kept by the debug screen (`C:/tmp/icons/rescore.py`, open sets only): of 23 failed "done" in the E134 runs **10 were right**: the same 4 jobs in both ways (books count, hockey, caffeine, RFC) and the route in two action sets. In E133 two more (text box with the picture only, the book with the list only: 1+2+1 = 4/34 and 12/34).
- Other models: of 153 failed runs of Mistral 1 had a cut answer, of 63 of MiniMax none, of 34 of gemma-4-e4b 2, of 13 of Qwen3.8 27B 2. Their whole replies are not looked up; their scores can be too low by that much at most. The hidden sets were not looked at; Gemma 4 12B has not run on them.
- **Change:** the answer is kept whole (4,000 characters at most) for the user, the second look and the log; the notes the model gets back stay short.
- **What is left of the failed "done" (13):** 7 never say the value asked for ("The monthly payment is displayed on button [30]", "I can see the total price"); 2 repeat the eye's misreading "1arge" for "large"; 4 are wrong or not exact enough. The 7 are seen on 6 sites. Next: a "done" that should report something and does not is asked for the value.

### E136 - A small model is no judge of its own work; circles longer than one step (agent, Cue)

- **Found while trying to widen the second look (E129).** Every "done" of the open sets kept by the debug screen was asked again. On the last 60 (59 right answers, mostly Mistral's) Gemma 4 12B without thinking objected to
  **28 of the 59 right ones**: "1arge instead of large", "the height is not visible", "the Submit button is still there". With two more rules (look at all candidates; name what the answer leaves out) 31. Live in the E133 and E134 runs
  it objected 40 times, 26 of them to an answer that was right (the answer's words; the page was not judged). Mistral objected in 2 of its 46 runs of that night, MiniMax in 2 of 11.
- **One narrow question instead**, without the screen: does the answer hold a value for each thing the task asks to report? On all 222 kept answers: 2 of 187 right ones held up, 15 of 35 wrong ones found, median 0.5 s. The prompt was
  written after reading some of these answers, so the live round counts.
- **Change 1:** a local model that is told not to think gets only that question; the others keep the second look as it was. The agent and Cue.
- **Circles:** in 53 of 194 runs Gemma gave a reply it had given before on the very same screen, not counting the last reply (114 times): Submit, scroll, scroll, Submit. **Change 2:** such a reply is treated like a plain repeat (E134): the
  model is asked once more and may think. Agent only.
- Also E132, second pass: Mistral with picture and list acts3 11/11, acts2 11/11, acts 11/12 (clothes cart, out of steps), jobs 12/12; **both passes 67/68**. MiniMax acts3 9/11 (11/11 in its round before, list only).
- New open set `walk`: a task a person did the same day and talked through (camping in Acadia).
- **Result live** (87001d1, Gemma 4 12B, picture beside the list, one pass): acts3 6/11, acts2 4/11, acts 4/12 = **14/34** (12/34 in E134), jobs **10/12** (9/12). Two tasks and one more: within what a second pass can differ by.
  "Thinks again" came 67 times in 47 runs.
- `walk_camping`: Gemma 0/1 (40 steps, reached the camping page at step 38), Mistral 1/2. The run that passed read Duck Harbor's 20 dollars on the booking site and named the island and the ferry; the other one is E137.

### E137 - Different steps taken for the same one; a refused step is asked for again (agent)

- **Found in the E136 runs.** (1) The memory of tries kept 24 characters of a text: all pages under `https://www.nps.gov/acad` were one try, and Mistral's camping run was blocked three times and ended as "stuck" for opening different pages. In 4 of
  339 kept runs two texts shared a name; 3 of Mistral's 3 blocks came from it. (2) "Done so far" kept 60 characters: the model read its own address as `.../duck-harbor-campgroun`, took it for mistyped and entered the same dead address again. That is the third
  cut that misled a model, after the answer (E135) and (1).
- **Gemma asks for a refused step again** until the run ends (193 blocks in the kept runs), though the list of failures in the middle of the request forbids it. 24 such moments asked again offline, picture and list, nothing clicked:

  | told | same step again |
  |---|---|
  | as it was | 20 of 24 |
  | the line of the control marked "cannot be used now" | 14 |
  | one sentence at the end of the request | 10 |
  | both | 9 |
  | one sentence at the end; if the same step came again, once more with its line left out | **3** |

  All four boxes that it had clicked for a caret (height 180 twice, down payment 20, a search box) were typed into after the sentence at the end. Thinking took 10 to 42 s, gave no usable reply in 6 of 24 and repeated 5 of the 10 that the sentence did not change.
  Another step is not yet a right one (some go to an advert or to Check Out); only the live round can tell.
- **Change:** 200 characters are kept in both places, and what is cut says so; a text looked for by scrolling counts per page; a step that is refused by now is asked for once more with the sentence at the end, then once without its line, before it
  counts as blocked. Agent only; Cue has the two longer texts.
- Known and not changed: several presses of "Add to cart" that a task needs (3 books) still count as repeats; a value box that the eye takes for a Dropdown cannot be typed into (the hand refuses).
- Result live (311acea, Gemma 4 12B on this PC, picture + list, one pass): acts2 7/11 (4 with E136), acts3
  6/11 (6), acts 6/12 (4): together **19/34** (14/34); jobs 11/12 (10/12). One pass each, so part of it can be
  luck. The camping task still fails with Gemma (0/1, 40 steps used). Mistral was not measured on it: NanoGPT's
  weekly limit was reached before its two tries began, and they count as no result.

### E138 - The list by areas and cards: tidier, no better (list)

- **Why:** the list is sorted by height across the whole page, so a menu at the side and the results beside it come mixed line by line. On PyPI the search box and the project are both `Button "Django"`, nine lines apart, and Gemma clicked the box four times.
- **Tried** (`split_areas`, `_into_cards` in `scene_text.py`): two areas are parted by an empty strip with four lines or more on each side whose lines do not stand at the same heights more often than by chance (so tables and forms stay whole); what lies in a
  card is listed under it. Positions only. Looked at on 48 sites: menus, articles, adverts and a login form beside a contact form come apart as a person would mark them; maps and pages full of adverts do not.
- **How it was tested, a new way:** moments from Mistral's finished runs where its step changed the screen, 147 on 37 sites. The same moment is given to Gemma 4 12B (NanoGPT, list only, no picture) with the old and the new list; counted is whether its first
  step is Mistral's. About 8 minutes for both, nothing on the screen moves.
- **Result: 80 of 147 with the old list, 77 with the new one** (4 better, 7 worse). No gain. It stays in the code, off (`SIGHT_AREAS=on`), since areas may be of use for the memory of fixed parts.
- Also dropped: captions for number boxes from the words of a checkbox or list beside them. 14 changes on 7 sites, several wrong (the height got "Male", red and blue got "Green").

### E139 - A box in front of a dimmed page is seen; no made-up text box on web pages (eye, list)

- **Found in the 67 moments of E138 where Gemma did something else than Mistral:** in about 13 the step was "OK" or "Close" on something in front of the page. The list named no dialog in any of them. The eye's rule for dimmed pages took the box around *all* elements for
  the dialog, so it could only work when nothing behind was readable.
- **Worth it?** Six such moments with the box marked by hand: Gemma (list only) right in **5 of 6, before 0 of 6**. Ministral 14B, which also got the picture, clicked the OK of message boxes either way (4 of 4).
- **Change (eye, `front.rs`):** an even-coloured card with edges on three sides or more, and nothing around it nearly as bright as the brightest thing in it. A card of several bands and a card in a frame are followed outwards; what is small, close and not dimmed
  ("Close" over an advert) belongs to it. 4 ms. On 3,574 kept frames: message boxes on 4 sites, the survey on nps.gov, the search box of arXiv, adverts over the page; every hit that was looked at (one of each kind, 21 kinds) was a real one.
- **Found on the way:** the older rule took pieces of maps, a shop's banner and product pictures for dialogs (22 frames on 4 sites), and the list then left out the rest of the page as "blocked". Only a dimmed page hides what is behind now (`dims_page`);
  a box without that is listed first and hides nothing. Not checked on Windows' own message boxes, where the page behind is not dimmed.
- **The made-up `(document body)` text box**, meant for Notepad, is not listed on web pages any more. Text typed into it was lost on the map, the to-do list, nps.gov and a form, with "Done" as the answer; only PubChem, which puts the caret into its search by
  itself, got it. Offline 3 better, 2 worse.
- Offline with picture + list (Gemma 4 12B on this PC, 17 moments with something in front of a dimmed page): the step went to what is in front in 12 as it was, 13 with the box marked. **With the picture there is next to no gain**; the 5 of 6
  above were without it. 3 better, 2 worse: in both it wrote "OK" with a number that is not in the list (58 of 5). Such numbers are rare (33 of 1,559 clicks of Gemma; the name alone would settle 3), so nothing was built for it.
- Result live: measured together with E140, see there.

### E140 - Click and text are one step; what is on the screen is not scrolled to; the words of a box are kept (agent, Cue)

- **Found by reading the five acts3 failures of the E137 round and then counting in all runs kept by the debug screen** (about 350, three models):
  1. *A click on a box and then text without a place.* About 110 such replies. In 54 the text was never sent or hit a name that had changed, on more than ten sites, 11 of them Mistral's: the box had the caret already, so the click "did nothing" and the batch stopped. What
     got through was written behind the old text ("CarrotCauliflower").
  2. *"Scroll to X" although X is on the screen:* 213 times in 68 of Gemma's runs, 6 in Mistral's. It sees the caption "Width" and looks for its box further down; the answer "nothing was scrolled" counted as done. Up to five in a row.
  3. *"Report what the message says":* Gemma read "Message received!", clicked OK, and then looked for the message for 15 steps.
- **Change:** (1) both become one step, text for that box, which replaces what stood in it; not for buttons that send or save, lists and icons. (2) Such a scroll is not carried out: the model is asked once more, with the number of what it looks for and of the box beside
  or under it; if it insists, the page is scrolled on. (3) What a box in front of a dimmed page says (E139) goes into "Done so far". (1) and (3) in Cue too.
- Offline, picture + list (Gemma 4 12B on this PC), 26 moments of "Scroll to X" with X on the screen, with the new sentence: 20 do something else (9 click, 7 scroll on, 3 done, 1 type), 6 ask for the same again. Another step is not yet a right one:
  some of the clicks and the early "done" were not checked.
- **Result live, E139 and E140 together** (2fc417e, Gemma 4 12B on this PC, picture + list, one pass): acts2 7/11, acts3 6/11, acts 5/12: **18/34, with E137 19/34. No gain.** jobs 10/12 (11), camping 0/1. One pass each, so a
  difference of one or two says nothing either way. Kept, since the faults they mend are real (text lost, scrolling to what is there), but they are not what holds Gemma back.
- What the failed runs show: seven of the 19 (jobs and camping included) ended as "stuck", none did with E137 (the same refused step again, also after both ways of asking for another one). Needed repeats still count as repeats ("Add" in a shop, the value box of the mortgage calculator). Five said "done" with a wrong or missing answer; of the three that were read, two had a wrong cart total
  and one reported another sentence of the page after the OK of a message box.

### E141 - One loop for Cue and the command line; a yes from Cue; our own detector as the default download

- **Why:** a review of the public copy by another model (Carbon). Checked point by point: Cue's loop had fallen behind the agent's (no picture, no pointing, no thinking on a repeat, no asking again: E132 to E137 and part of E140), a phone could not say yes to a gated step although the README said so, and
  nobody could run the eye at its best without half an hour of work by hand.
- **One thing in the review was not so:** the hand does get what is typed into the window of `start-cue.ps1` (tested with piped input). But its question went to a log file, so nobody knew to type anything.
- **Change:** `run_steps` in `sight_agent.py` is the only loop; Cue brings its own eye, hand, model, stop, pause and approvals to it. The hand takes a yes over HTTP only with a second token that the agent never gets, and Cue passes it on only for the step its own run stands still for.
  Tried with the real eye and hand in a dry run: no sends nothing, yes sends once, the agent's token is refused. An allowed step that shows nothing at once goes back to the model instead of ending the run.
- Found on the way: the command line with `--window` and no session sent the eye a field it does not know; a cloud model's request in Cue lost the fields for thinking.
- **Our detector of E5 measured again with today's eye**, same pictures, no desktop:

  | | OmniParser | ours | none |
  |---|---|---|---|
  | 12 public pages on sites ours was not trained on (411 controls): found / named | 90.3 / 84.5 % | 89.5 / 81.3 % | 66.2 / 57.4 % |
  | all 19 pages that had controls (552) | 92.2 / 83.3 % | 90.0 / 77.5 % | 69.6 / 59.2 % |
  | own pages, unseen seeds 101-103 with 3 steps (1,055) | 100 / 98.1 % | 99.6 / 92.3 % | 89.0 / 72.3 % |
  | eye bench, 34 cases: right / wrong | 73.5 / 2.9 % | 64.7 / 8.8 % | 73.5 / 5.9 % |
  | edge cases, 96: right / wrong | 68.8 / 7.3 % | 68.8 / 8.3 % | 65.6 / 10.4 % |

  The eye bench asks for things by their written name, and there ours is worse than none. Our detector names fields worst: 63 of 74 on our own pages (OmniParser all 74), 22 of 32 on the public ones (30).
- Half precision does not work for ours yet: the converter mixes types at a `Cast` in the encoder, and the eye then does not start. It stays at 80 MB.
- **Not measured:** the agent with our detector; the agent live after the two loops became one (the tests pass, no desktop run was made); Cue on a phone against the real hand.
