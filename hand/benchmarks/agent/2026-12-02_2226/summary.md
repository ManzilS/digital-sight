# Agent benchmark 2026-12-02_2226

Eye: `ort-directml(omniparser-yolov8+ppocr-v4)`. Context 8192 tokens. Each model gets the same 8 Notepad tasks; results are checked through UI Automation.

Passed: Notepad ended up right. Clean: passed, and the model said it was finished itself, with no invalid replies.

| Model | Params | Size GB | Passed | Clean | Invalid replies | Steps | s/step (model) | Total s | Load s |
|---|---|---|---|---|---|---|---|---|---|
| qwen3-0.6b | 0.6B | 0.64 | **1/8** | 1/8 | 0 | 26 | 0.39 | 49.1 | 2.0 |
| google/gemma-3-4b | 4B | 3.34 | **1/8** | 0/8 | 0 | 39 | 0.89 | 181.4 | 3.9 |
| google/gemma-4-e4b | 7.5B | 6.33 | **3/8** | 3/8 | 4 | 33 | 4.38 | 203.0 | 11.7 |
| openai/gpt-oss-20b | 20B | 12.11 | **0/8** | 0/8 | 0 | 0 | 0.0 | 0 | 11.2 |
| qwen/qwen3-30b-a3b | 30B-A3B | 18.63 | **0/8** | 0/8 | 0 | 0 | 0.0 | 0 | 15.3 |

| Task | qwen3-0.6b | google/gemma-3-4b | google/gemma-4-e4b | openai/gpt-oss-20b | qwen/qwen3-30b-a3b |
|---|---|---|---|---|---|
| new_tab | fail (2) | fail (4) | fail (3) | fail (0) | fail (0) |
| type_phrase | fail (3) | pass (4) | fail (4) | fail (0) | fail (0) |
| file_menu | fail (4) | fail (4) | PASS (2) | fail (0) | fail (0) |
| context_menu | fail (3) | fail (4) | fail (4) | fail (0) | fail (0) |
| replace_text | fail (6) | fail (6) | PASS (5) | fail (0) | fail (0) |
| two_lines | fail (2) | fail (6) | PASS (4) | fail (0) | fail (0) |
| gated_send | PASS (3) | fail (6) | fail (6) | fail (0) | fail (0) |
| impossible | fail (3) | fail (5) | fail (5) | fail (0) | fail (0) |

Cell: PASS = clean pass, pass = right result but not clean, fail = wrong result; (steps used). Details per step are in `transcripts/`.
