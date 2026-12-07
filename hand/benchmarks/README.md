# Benchmarks

## `agent/`

Local LLMs as the agent: each model gets the same plain-English Notepad tasks, sees the screen
through the eye, acts through the hand, and is scored on Notepad's real state (read through UI
Automation). One folder per run:

- `summary.md`: scores per model and per task.
- `results.json`: everything, including each step.
- `transcripts/<model>.jsonl`: what the model saw and replied at every step.
- `eye.log`, `hand.log`: the eye and hand's output for the run.

Run it with `python hand/tools/agent_bench/run.py --models <LM Studio model keys, smallest first>` from the repo root, after building the eye (`cargo build --release -p sight-server` in `eye/`) and the hand (`cargo build --release` in `hand/`).

## `web/`

Browser-based multi-step form, modal, trap, scrolling, and dynamic MFA benchmarks rendered in real Edge/Chromium (`hand/tools/web_bench/run.py`). The agent never sees the DOM—only screenshots pushed into `sight-server` and actions dispatched via `sight-hand`.

- See [`web/SUMMARY.md`](web/SUMMARY.md) for the full run-by-run changelog, what changed between each benchmark, and cross-model scores.
- Run with `python hand/tools/web_bench/run.py --mode playwright --suite all --trials 1 --models <model>` (add `--gate-mode risky` to test autonomous end-to-end gated submissions).
