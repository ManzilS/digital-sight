# Assistant benchmark leaderboard

Pooled over every saved run of the current task set with 5+ trials per task. Regenerate with `python hand/tools/assistant_bench/bench.py --leaderboard`.

| Rank | Model | Passed | 95% CI | Easy | Medium | Hard | Weighted | Runs |
|---:|---|---:|---:|---:|---:|---:|---:|---|
| 1 | google/gemma-4-12b-qat [desktop] | 20/60 (33%) | 23-46% | 8/15 (53%) | 5/30 (17%) | 7/15 (47%) | 31.9 | 2026-12-17_0726 |
| 2 | google/gemma-4-e4b | 17/60 (28%) | 19-41% | 6/15 (40%) | 6/30 (20%) | 5/15 (33%) | 26.1 | 2026-12-17_0404 |
| 3 | google/gemma-4-e4b [desktop] | 23/120 (19%) | 13-27% | 5/30 (17%) | 10/60 (17%) | 8/30 (27%) | 20.2 | 2026-12-17_0552, 2026-12-21_2108 |
| 4 | openai/gpt-oss-20b [desktop] | 10/60 (17%) | 9-28% | 4/15 (27%) | 2/30 (7%) | 4/15 (27%) | 17.3 | 2026-12-17_1307 |
