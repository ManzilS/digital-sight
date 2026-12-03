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
