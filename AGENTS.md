# Working on this project

An assistant that uses a computer through the screen, the way a person does. `README.md` is the overview.

- `eye/` (Rust): looks at a screen and lists what is on it as text (buttons, text boxes, menus, words). Runs locally.
- `hand/` (Rust, `sight-hand`): clicks and types, checks that something happened, asks before risky actions.
- `hand/tools/` (Python): the agent (`sight_agent`) and the test harnesses (`assistant_bench`, `web_bench`, `agent_bench`).
- `cue/`: web page for phone and desktop to give the assistant a goal, watch it and stop it.
- `hand/benchmarks/assistant/EXPERIMENTS.md`: every change that was tested, with its result. Search it before proposing a fix: it may have been tried.

## Limits

- Delete nothing, in this folder or elsewhere. Move what is not needed to `trash/`.
- Do not commit, push, switch branches, stash, reset or rewrite history unless the message asks for it. Test runs follow HEAD. No AI attribution in commits.
- Uncommitted changes you did not make belong to someone else: leave them as they are, and say so if they are in your way.
- Do not start desktop tests, or anything that moves the mouse, types or opens windows, unless the message asks for it: other tests use the same screen.
- Hidden test sets (`holdout`, `jobs_holdout`, `acts_holdout`, `acts_holdout2`): never open their transcripts, screenshots or per-task results. Totals only.
- Never read, print or store API keys. No purchases, no accounts, no passwords, no public posts.
- A fault is worked on when it shows on two or more sites; no fixes made for one site.

## Checks

- Python: `python -m ruff check hand/tools`, `python -m pytest -q hand/tools/sight_agent hand/tools/assistant_bench hand/tools/web_bench hand/tools/agent_bench`
- Rust, from `eye/` or `hand/`: `cargo fmt --all`, `cargo test --release -q --workspace`, `cargo clippy --release -q`

Report what was changed, what was measured, and what was not checked. Plain words, failures included.
