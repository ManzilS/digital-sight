# Held-out web benchmark

Everything in [`SUMMARY.md`](SUMMARY.md) was measured on the same 8 pages that Eye, scene text
and the prompts were tuned against. Those scores show progress on those pages; they do not show
how the system does on pages it has never seen. The held-out split exists to answer that.

## What it is

- 10 tasks in [`hand/tools/web_bench/holdout_tasks.py`](../../tools/web_bench/holdout_tasks.py),
  pages in [`hand/tools/web_bench/pages/holdout/`](../../tools/web_bench/pages/holdout/).
- Different domains and widgets from the tuning pages: switches, a native `<select>`, row-scoped
  buttons in a table, search results with a sponsored decoy, a calendar grid and +/- stepper,
  an accordion whose answer must be read, a custom dark-mode dropdown, icon-only cart buttons,
  three identical "Choose Plan" buttons, and an async progress bar.
- Every page reads `?seed=N` and varies its color theme (light and dark), font size, spacing,
  width, and the order of rows, fields and buttons. Trial N loads seed N, so five trials are
  five different screens, not one screen replayed.
- `test_holdout.py` solves every task through the DOM for several seeds, checking that each task
  can be solved and that each check fails when the page is untouched or a decoy is clicked.

## How to run

```powershell
python hand/tools/web_bench/run.py --split holdout --models google/gemma-4-e4b
```

Defaults to 5 trials per task (warns if you ask for fewer). Add `--temperature 0.7` to also
sample the model; at the default temperature 0 the variation comes from the seeded layouts only.
Results go to `hand/benchmarks/web_holdout/<timestamp>/`.

The summary reports each task's pass rate with a 95% Wilson interval, plus an overall rate.
The overall interval treats every task-trial as independent, so it is narrower than the
real uncertainty; compare models on the per-task table too.

## Results

| Date | Model | Passed | Rate | 95% CI | Run |
|---|---|---:|---:|---:|---|
| 2026-12-13 | `google/gemma-4-e4b` (temp 0) | 6/50 | 12% | 6-24% | [`2026-12-13_1103`](../web_holdout/2026-12-13_1103/summary.md) |

The same model and stack scores 3/3 on the tuning `basic` suite ([SUMMARY.md](SUMMARY.md)).
The gap is the point of this split: the tuning scores do not carry over to pages the stack
was not tuned on. Per-task: booking 3/5, docs search 2/5, invoice row 1/5, the other seven 0/5.

For this first run the per-check outcomes in `results.json` were read (not the transcripts)
to confirm the harness worked: every trial reported page state, none errored, and most
failures got partial credit. No code was changed after that look.

## Rules

1. **Do not tune against it.** Never change Eye, Hand, `scene_text.py` or prompts while looking
   at a held-out transcript or failure. Debug on the tuning tasks (`--split tune`).
2. **A task you debug is burned.** If you open a held-out failure to see why, move that task into
   `TASKS` in `run.py` (tuning) and write a new held-out task to replace it.
   `summary.md` for held-out runs leaves out per-check detail on purpose; it stays in `results.json`
   and the transcripts for when you decide to burn a task.
3. **Report rates, not runs.** Quote held-out results as passes/trials with the interval, at
   5 or more trials. A single held-out run is not a result.
4. **Run it rarely.** Once per meaningful change (a new model, an Eye release), not after
   every tweak. Every look at it leaks a little information into your decisions.
