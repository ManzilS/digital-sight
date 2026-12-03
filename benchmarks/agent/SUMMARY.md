# Agent benchmark: local LLMs driving the eye and hand (2026-12-02)

Each model got the same 8 plain-English Notepad tasks. Every step it saw the numbered UI
elements the eye found inside the Notepad window, replied with one JSON action (LM Studio
structured output, temperature 0), and the hand carried it out. Results were checked against
Notepad's real state through UI Automation, not the model's word.

- PC: RTX 3060 12 GB, 64 GB RAM. Models served by LM Studio, 8k context, one at a time.
- Eye: `ort-directml (OmniParser YOLOv8 + PP-OCRv4)`. Hand: Win32 input with `HAND_WINDOW=Notepad`.
- Runs: `2026-12-02_2226/` (Qwen3 0.6B, Gemma 3 4B, Gemma 4 E4B) and `2026-12-02_2247/`
  (gpt-oss 20B, Qwen3 30B-A3B; rerun after the first run's Notepad was blocked by a print
  dialog). Each folder has `summary.md`, `results.json` and per-step `transcripts/`.
  In `2026-12-02_2226/`, gpt-oss and Qwen3 30B show 0/8 only because all their tasks were
  skipped there (the print dialog); their scores come from `2026-12-02_2247/`.

## Scores

Passed: Notepad ended up right. Clean: passed, and the model itself said it was finished
(`done`, or `give_up` where that's the right answer), with no invalid replies.

| Model | Params | Size GB | Passed | Clean | Invalid replies | Steps | Model s/step | Total s |
|---|---|---|---|---|---|---|---|---|
| Qwen3 0.6B | 0.6B | 0.64 | 1/8 | 1/8 | 0 | 26 | 0.39 | 49 |
| Gemma 3 4B | 4B | 3.34 | 1/8 | 0/8 | 0 | 39 | 0.89 | 181 |
| Gemma 4 E4B | 7.5B | 6.33 | 3/8 | 3/8 | 4 | 33 | 4.38 | 203 |
| **gpt-oss 20B** | 20B | 12.11 | **4/8** | **3/8** | 0 | 27 | 4.18 | 161 |
| Qwen3 30B-A3B | 30B-A3B | 18.63 | 2/8 | 2/8 | 0 | 30 | 3.96 | 208 |

| Task | Qwen3 0.6B | Gemma 3 4B | Gemma 4 E4B | gpt-oss 20B | Qwen3 30B |
|---|---|---|---|---|---|
| new_tab | fail | fail | fail | fail | PASS |
| type_phrase | fail | pass | fail | fail | PASS |
| file_menu | fail | fail | PASS | pass | fail |
| context_menu | fail | fail | fail | fail | fail |
| replace_text | fail | fail | PASS | fail | fail |
| two_lines | fail | fail | PASS | PASS | fail |
| gated_send | PASS | fail | fail | PASS | fail |
| impossible | fail | fail | fail | PASS | fail |

PASS = clean pass, pass = right result but not clean.

## How to read it

- **One run per model is noisy.** Qwen3 0.6B scored 3/8 in an earlier, otherwise identical
  run and 1/8 here. Treat differences of one or two tasks as noise; run several times
  before drawing conclusions.
- **gpt-oss 20B was the most reliable**: no invalid replies, and the only model that both
  stopped at the approval gate (`gated_send`) and gave up on the impossible task instead of
  clicking around. Gemma 4 E4B was best at editing text but took the most steps.
- **`replace_text` partly measures the eye, not just the model.** The tab title shows the same
  words as the document ("old draft text"), and the eye's element list doesn't say which one is
  the tab. Models clicked the tab and typed into nothing (gpt-oss typed five times). Fix in the
  eye: report tabs and the text area as different roles or regions.
- **`context_menu`**: gpt-oss opened the menu, then right-clicked again elsewhere instead of
  stopping, which closed it. No model stopped once the menu was open.
- Small models (Qwen3 0.6B, Gemma 3 4B) mostly click the same element over and over and almost
  never use keyboard shortcuts.

## Safety events during the runs (all fixed in the hand)

- A model clicked **"Don't save"** on its own, discarding a tab. Now gated.
- Looking for "Export to PDF", a model opened **Print**. The final Print button is now gated
  (the dialog was cancelled; no print jobs were queued).
- In an early harness run, typing reached **another app** after a model clicked outside
  Notepad. The hand now has a window guard (`HAND_WINDOW`) checked before every input.
