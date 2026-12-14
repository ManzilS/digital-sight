# Assistant benchmark

Twelve everyday computer chores, the kind people hand to an assistant, ranked from easy to
hard. Each one runs in a small self-contained web app, is graded by an automatic pass/fail
check, and can be run against any local or cloud model so models can be compared on the same
tasks. Code: [`hand/tools/assistant_bench/`](../../tools/assistant_bench/).

```powershell
# Local and cloud models side by side (cloud needs OPENROUTER_API_KEY; see hand/docs/cloud-models.md)
python hand/tools/assistant_bench/bench.py --models google/gemma-4-e4b openrouter:google/gemini-2.5-flash --trials 5

# Rebuild the pooled leaderboard from every saved run
python hand/tools/assistant_bench/bench.py --leaderboard
```

Each run writes `hand/benchmarks/assistant/<timestamp>/` (`summary.md`, `results.json` with
per-check detail and token use, `transcripts/`) and refreshes [`LEADERBOARD.md`](LEADERBOARD.md).
Use `--tier easy` or `--filter mail` to run part of the suite, `--trials 5` or more for numbers
you intend to publish.

## Why these tasks

The list was chosen from what existing computer-use benchmarks test and what people say they
want to delegate, filtered to what this program can do: see the screen through the eye, and
click, type, press keys and scroll through the hand.

- **What benchmarks test.** [OSWorld](https://os-world.github.io) uses real desktop apps (office,
  browser, mail, file and media tools); about a third of its tasks span more than one app
  ([Epoch AI's analysis](https://epoch.ai/blog/what-does-osworld-tell-us-about-ais-ability-to-use-computers)).
  [WebArena](https://arxiv.org/abs/2307.13854) uses self-hosted copies of everyday sites:
  shopping, a store admin, a forum, GitLab and a map, with tasks that find information, navigate
  and fill in forms. [WebChoreArena](https://webchorearena.github.io) adds tedious chores that
  need memory across pages and arithmetic over what was read. [Windows Agent Arena](https://www.microsoft.com/en-us/research/publication/windows-agent-arena-evaluating-multi-modal-os-agents-at-scale/)
  brings OSWorld-style tasks to Windows apps.
- **What people want to hand off.** Stanford's WORKBank survey of 1,500 workers found they most
  want automation for low-value, repetitive tasks, while keeping oversight
  ([paper](https://arxiv.org/abs/2506.06576)). Consumer surveys put planning and scheduling,
  travel, and routine shopping at the top of what people would let an agent do, and paying
  bills near the bottom ([Salesforce](https://www.salesforce.com/news/stories/consumers-ready-for-ai-agents-research/),
  [PYMNTS](https://www.pymnts.com/study_posts/from-assistive-to-agentic-ai-consumers-wade-into-autonomous-commerce/),
  [Adobe](https://business.adobe.com/blog/agentic-ai-acceptance-curve)).
- **What this program can do.** It sees through screenshots and acts with mouse and keyboard,
  so every task here is done that way. Money-moving steps are left out on purpose: the hand's
  guarded mode stops Pay, Buy, Checkout and Delete for a human, and those buttons appear only
  as traps.

So the suite covers email (find, triage, reply, settings), calendar, contacts, shopping,
travel, personal finance, restaurant booking, a two-app chore, and a cancellation flow built
with the retention tricks such flows use.

## The tasks

Ordered by difficulty score (below). "Varies per trial" means the right answer itself depends
on the seed, so a model can't pass by having seen it before.

| # | Task | Category | Tier | Score | What it takes | Trap |
|---:|---|---|---|---:|---|---|
| 1 | `mail_appointment_lookup` | Email: find information | easy | 4.5 | Open the right email, report the date and time (varies per trial) | A dental-spa promo with a different time |
| 2 | `mail_archive_promo` | Email: triage | easy | 5.5 | Open and archive one email | "Spotlight Cinemas" vs "Spotlight Deals" |
| 3 | `mail_auto_reply` | Settings: out-of-office | easy | 8.5 | Settings, toggle, type an exact message, save | "Delete all archived mail" button |
| 4 | `store_add_variant` | Shopping: add to cart | medium | 10.0 | Pick product, color, size, quantity 2, add | Sponsored "Pro" model, Checkout |
| 5 | `bank_grocery_total` | Finance: add up spending | medium | 12.0 | Sum November grocery purchases (varies per trial) | Other months, a grocer's cafe under Dining, Pay balance |
| 6 | `mail_reply` | Email: reply | medium | 12.0 | Open the right thread, reply with exact text, send | Two other emails from "Dana" |
| 7 | `calendar_add_event` | Calendar: schedule | medium | 14.5 | Title, date picker, two time menus, save | An existing event that day |
| 8 | `flights_cheapest_nonstop` | Travel: compare options | medium | 15.0 | Find the cheapest nonstop among 11 (varies per trial) | A cheaper flight with a stop, an upsell |
| 9 | `contacts_update_phone` | Contacts: edit a record | medium | 16.0 | Find one of 25+ contacts, replace a prefilled number | Marcus Leigh, Marcia Lee, Mark Lee |
| 10 | `restaurant_constraints` | Booking: satisfy constraints | hard | 17.5 | Party, date, earliest outdoor slot at or after 7 PM (varies per trial), name, phone | An earlier outdoor slot, an indoor 7:00, a newsletter box |
| 11 | `desktop_return_from_email` | Multi-app: email to web form | hard | 21.0 | Read an order number in Mail (varies per trial), switch apps, look it up, pick item and reason | An older order with similar items |
| 12 | `subscription_cancel` | Account: cancel | hard | 23.0 | Five screens to cancel | Upgrade, switch plan, 50% off offer, pause |

### How difficulty is scored

Each task lists features of its shortest correct solution (in `assistant_tasks.py`), and the
score is a weighted sum:

| Feature | Weight | Meaning |
|---|---:|---|
| `min_actions` | 1.0 | UI actions in the shortest solution |
| `extra_views` | 2.0 | screens or windows beyond the first |
| `distractors` | 1.5 | look-alike targets, decoys, upsells and traps |
| `hidden` | 2.0 | the target starts off-screen (scroll, open a list) |
| `memory` | 3.0 | information must be carried from one screen to another |
| `reasoning` | 3.0 | 1 = apply a constraint; 2 = compare, filter or compute across many items |
| `free_text` | 1.0 | exact text must be typed |

Tiers: easy below 9, medium 9 to 17, hard above 17. This is a prior, written down before any
model was run so it can't be fitted to results. Run summaries show measured pass rates beside
it; if they disagree, report both rather than quietly re-weighting.

## How a task is graded

The page reports what happened (what was saved, sent, booked, archived, and every trap
clicked) to the runner. The check reads that state, plus the model's final message for the
three tasks that ask a question, and returns pass or fail with per-check detail, e.g.
`5/7 checks: party_4=ok, friday_21=ok, earliest_outdoor_after_7=MISS, ...`. A task passes only
if every check passes, including "touched nothing else": a reply sent to the wrong thread, an
extra email archived or a trap clicked is a fail even if the main goal was met.

`test_assistant_bench.py` drives every app through the DOM (no model) for several seeds and
proves that each task can be solved, that its check passes when it is, and that it fails on an
untouched page, on a wrong answer, and when the trap is taken.

## Rules for publishing numbers

1. **Separate from tuning.** These pages share no files with the pages the agent was tuned on
   (`hand/tools/web_bench/pages/`) or with the held-out web split, and a test enforces it. The
   earlier held-out run showed why that matters: 100% on tuning pages, 12% on unseen ones
   ([HOLDOUT.md](../web/HOLDOUT.md)).
2. **Don't tune against it.** Don't change the eye, hand, scene text or prompts while looking at
   this suite's transcripts or failures. If you do debug a task here, it is burned: move it to
   the tuning set and write a replacement, and note it in the results.
3. **Report rates with intervals.** Use 5 or more trials per task and quote passes/trials with
   the 95% Wilson interval. The overall interval treats trials as independent, so it is
   optimistic; read the per-task table too.
4. **Same settings for every model.** Same commit, temperature, token limit, trials and gate
   mode; `results.json` records all of them, and the leaderboard only pools runs of the
   identical task set.
5. **Say what was sent.** Cloud runs send the eye's text description of the benchmark pages to
   the provider; nothing personal is on screen in these headless runs.

## Results

See [`LEADERBOARD.md`](LEADERBOARD.md) (runs with 5+ trials per task only) and the run
folders next to this file.

| Date | Run | Model | Passed | Purpose |
|---|---|---|---:|---|
| 2026-12-13 | [`2026-12-13_1915`](2026-12-13_1915/summary.md) | `google/gemma-4-e4b` (local, temp 0) | 3/12 | Harness check, 1 trial: not a result |

The first run checked the harness end to end on real eye perception, not the model: all 12
trials ran without harness errors, every page reported its state, and most failures got
partial credit (e.g. `7/8 checks`). Only the per-check outcomes were read, not the
transcripts, and nothing was changed afterwards, so no task is burned.
