# Agent benchmark 2026-12-05_1936

Eye: `ort-directml(omniparser-yolov8+ppocr-v4)`. Context 8192 tokens. Each model gets the same 8 Notepad tasks; results are checked through UI Automation.

Passed: Notepad ended up right. Clean: passed, and the model said it was finished itself, with no invalid replies.

| Model | Params | Size GB | Passed | Clean | Invalid replies | Steps | s/step (model) | Total s | Load s |
|---|---|---|---|---|---|---|---|---|---|
| openai/gpt-oss-20b | 20B | 12.11 | **0/8** | 0/8 | 0 | 0 | 0.0 | 0 | 17.3 |

| Task | openai/gpt-oss-20b |
|---|---|
| new_tab | fail (0) |
| type_phrase | fail (0) |
| file_menu | fail (0) |
| context_menu | fail (0) |
| replace_text | fail (0) |
| two_lines | fail (0) |
| gated_send | fail (0) |
| impossible | fail (0) |

Cell: PASS = clean pass, pass = right result but not clean, fail = wrong result; (steps used). Details per step are in `transcripts/`.
