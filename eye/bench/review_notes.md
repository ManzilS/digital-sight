# Failure patterns from hand review

Each entry is something seen while checking the engine's draft labels (`labels_auto.json`), with the code it comes from and a fix to try. Add new ones as you find them.

## windows_screenshot_easy.jpg (reviewed 2026-11-30)

Overall the labels are mostly right. About 10 of ~300 drafts are completely wrong. Most of the noise is extra boxes, not bad ones.

### 1. Boxes on empty background
- `auto-windows-screenshot-easy-084`: a 176×66 "Button" on plain black desktop. Every pixel inside has the same color, and the detector's confidence is 0.27.
- The same happens with tiny boxes (about 12×24) in the Explorer file list at x≈1539, with confidence 0.22–0.37, for example `-113` and `-138`.
- **Cause:** the detector keeps anything scoring 0.22 or more (`Tier1Config::confidence_threshold`). Nothing checks whether the box contains anything.
- **Fix to try:** drop a detection that has no text, no recognized icon, confidence under ~0.35, and an almost uniform interior (max channel spread under ~12). Empty input fields are also flat, so the confidence and text checks are needed. For example, the Explorer search box (`-044`) scores 0.86.

### 2. Neighboring captions merged into one label
- `auto-windows-screenshot-easy-018`: "FurMark_w...chat-deal-t..." is two desktop captions, "FurMark_w..." and "chat-deal-t...".
- `-014`: "7- Google Cloud S..." picked up a stray "7-" from beside it.
- **Cause:** the text finder joins nearby text into one line. Desktop captions sit close together on the same row, so the gap between them gets bridged.
- **Fix to try:** split an OCR line at a gap wider than about 1.2× the text height when the pieces sit under different icons. Fusion step 4 already does this for wide controls, but not for loose text lines.

### 3. Icon glyphs read as letters
- The refresh icon (↻) is read as "C".
- Icons with text drawn inside (the Docs icon) get that text as their name.
- **Cause:** OCR runs on everything. A 1–2 character span inside an Icon box becomes the icon's label, so the icon classifier, which only runs on icons that have no text, never gets a turn.
- **Fix to try:** when an Icon's only text is 1–2 characters, try `classify_icon_crop` first and keep the OCR text only if no icon matches.

### 4. Unknown icons
- Most of the remaining misses are icons the engine has no name for. The built-in classifier knows 25 symbols (`sight-core/src/icons.rs`).

### 5. One control split into several boxes
- Many controls get a few overlapping or adjacent boxes that should be one. These are not wrong boxes; there are just too many.
- Groups drawn in the review page (Ctrl-click, then G) can record which boxes belong together, and those groups would give a merge rule something to test against.
