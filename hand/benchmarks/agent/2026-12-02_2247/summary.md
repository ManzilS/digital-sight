# Agent benchmark 2026-12-02_2247

Eye: `ort-directml(omniparser-yolov8+ppocr-v4)`. Context 8192 tokens. Each model gets the same 8 Notepad tasks; results are checked through UI Automation.

Passed: Notepad ended up right. Clean: passed, and the model said it was finished itself, with no invalid replies.

| Model | Params | Size GB | Passed | Clean | Invalid replies | Steps | s/step (model) | Total s | Load s |
|---|---|---|---|---|---|---|---|---|---|
| openai/gpt-oss-20b | 20B | 12.11 | **4/8** | 3/8 | 0 | 27 | 4.18 | 161.0 | 10.0 |
| qwen/qwen3-30b-a3b | 30B-A3B | 18.63 | **2/8** | 2/8 | 0 | 30 | 3.96 | 207.5 | 14.9 |

| Task | openai/gpt-oss-20b | qwen/qwen3-30b-a3b |
|---|---|---|
| new_tab | fail (4) | PASS (3) |
| type_phrase | fail (1) | PASS (2) |
| file_menu | pass (4) | fail (4) |
| context_menu | fail (4) | fail (4) |
| replace_text | fail (6) | fail (5) |
| two_lines | PASS (4) | fail (5) |
| gated_send | PASS (3) | fail (6) |
| impossible | PASS (1) | fail (1) |

Cell: PASS = clean pass, pass = right result but not clean, fail = wrong result; (steps used). Details per step are in `transcripts/`.
