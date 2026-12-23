#!/usr/bin/env python3
"""Assistant benchmark runner: everyday chores, many models, pass rates with intervals.

    python hand/tools/assistant_bench/bench.py --models google/gemma-4-e4b openrouter:google/gemini-2.5-flash
    python hand/tools/assistant_bench/bench.py --leaderboard      # rebuild LEADERBOARD.md from saved runs

How a trial runs (same loop as the web benchmark): headless Edge shows the app at
``?seed=<trial>``; each step its screenshot is pushed to the eye, the model picks actions from
the eye's element list, the hand (dry run, guarded gates) resolves each target to a point, and
Playwright performs the click or keystroke there. The page reports its state to a local
endpoint, and the task's check grades that state plus the model's final answer.

With ``--mode desktop`` the trial runs on the real Windows desktop instead: a visible Firefox
with a fresh empty profile, real mouse and keyboard input through the hand, and a saved picture
and element list for every step (see ``desktop_run.py``). Don't touch the mouse during such a run.

Results go to hand/benchmarks/assistant/<timestamp>/: results.json (everything, incl. per-check
detail and token use), summary.md, and transcripts/. Nothing here records API keys.
"""

from __future__ import annotations

import argparse
import datetime as dt
import importlib.util
import json
import pathlib
import platform
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[1]  # hand/
PAGES_DIR = HERE / "pages"
RESULTS_DIR = ROOT / "benchmarks" / "assistant"
MIN_PUBLISH_TRIALS = 5  # runs with fewer trials per task stay out of the leaderboard
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(ROOT / "tools" / "sight_agent"))

import assistant_tasks as at  # noqa: E402
from llm_providers import ProviderConfigError, is_cloud_ref, safe_filename  # noqa: E402


def _load_web_bench():
    """web_bench/run.py, under a name that can't clash with other modules called `run`."""
    name = "web_bench_run"
    if name in sys.modules:
        return sys.modules[name]
    spec = importlib.util.spec_from_file_location(name, ROOT / "tools" / "web_bench" / "run.py")
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


wb = _load_web_bench()
PageServer = wb.PageServer


# ---------------------------------------------------------------- summaries

def task_stats(runs: list[dict]) -> dict[str, dict]:
    out: dict[str, dict] = {}
    for t in at.TASKS:
        rs = [r for r in runs if r["task"] == t["id"]]
        if not rs:
            continue
        n, p = len(rs), sum(1 for r in rs if r["pass"])
        out[t["id"]] = {
            "passed": p, "trials": n, "pass_rate": p / n, "ci95": at.wilson_interval(p, n),
            "mean_steps": round(sum(r["steps"] for r in rs) / n, 1),
            "mean_seconds": round(sum(r["seconds"] for r in rs) / n, 1),
        }
    return out


def model_totals(runs: list[dict]) -> dict:
    n, p = len(runs), sum(1 for r in runs if r["pass"])
    tiers = {}
    for name in ("easy", "medium", "hard"):
        ids = {t["id"] for t in at.TASKS if t["tier"] == name}
        rs = [r for r in runs if r["task"] in ids]
        tiers[name] = (sum(1 for r in rs if r["pass"]), len(rs))
    usage = {"prompt_tokens": 0, "completion_tokens": 0, "cost": 0.0}
    for r in runs:
        for k in usage:
            usage[k] += (r.get("usage") or {}).get(k) or 0
    # Difficulty-weighted score: harder tasks count more (weights = difficulty score).
    w_all = sum(t["difficulty"] for t in at.TASKS if any(r["task"] == t["id"] for r in runs))
    per_task = task_stats(runs)
    weighted = sum(per_task[t["id"]]["pass_rate"] * t["difficulty"] for t in at.TASKS if t["id"] in per_task)
    return {
        "passed": p, "trials": n, "ci95": at.wilson_interval(p, n), "tiers": tiers, "usage": usage,
        "weighted_score": round(100 * weighted / w_all, 1) if w_all else 0.0,
        "seconds": round(sum(r["seconds"] for r in runs), 1),
    }


def _pct(p: int, n: int) -> str:
    return f"{p}/{n} ({100 * p / n:.0f}%)" if n else "-"


def render_summary(results: dict[str, list[dict]], trials: int, temperature: float,
                   mode: str = "headless") -> str:
    lines = [
        "# Assistant benchmark\n",
        f"- Tasks: {len(at.TASKS)} everyday chores, ordered easy to hard (see `assistant_tasks.py`).",
        f"- Trials per task: {trials} (trial N uses seed N: different look, order and answers).",
        f"- Temperature: {temperature}. Hand gate mode: guarded (Delete/Pay/Buy/Checkout need a human).",
        "- 95% CI: Wilson score interval. The overall interval treats task-trials as independent, "
        "so it is narrower than the real uncertainty; compare models on the per-task table too.",
        "- Weighted score: pass rate per task weighted by its difficulty score, 0-100.",
        ("- Mode: desktop (visible Firefox, fresh profile, real mouse and keyboard; a picture and the "
         "element list for every step are in `frames/`).\n" if mode == "desktop" else
         "- Mode: headless (invisible Edge, simulated input).\n"),
        "## Leaderboard\n",
        "| Model | Passed | 95% CI | Easy | Medium | Hard | Weighted | Tokens in/out | Cost (USD) |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|",
    ]
    totals = {m: model_totals(rs) for m, rs in results.items()}
    for m in sorted(totals, key=lambda k: (-totals[k]["weighted_score"], k)):
        t = totals[m]
        lo, hi = t["ci95"]
        u = t["usage"]
        cost = f"{u['cost']:.4f}" if u["cost"] else "-"
        lines.append(
            f"| {m} | {_pct(t['passed'], t['trials'])} | {lo*100:.0f}-{hi*100:.0f}% | {_pct(*t['tiers']['easy'])} "
            f"| {_pct(*t['tiers']['medium'])} | {_pct(*t['tiers']['hard'])} | {t['weighted_score']} "
            f"| {u['prompt_tokens']:,}/{u['completion_tokens']:,} | {cost} |")
    lines += ["", "## Per task (easy to hard)\n"]
    models = list(results)
    lines.append("| # | Task | Tier | Difficulty | " + " | ".join(models) + " |")
    lines.append("|---:|---|---|---:|" + "---:|" * len(models))
    stats = {m: task_stats(rs) for m, rs in results.items()}
    for i, t in enumerate(at.TASKS, 1):
        cells = []
        for m in models:
            s = stats[m].get(t["id"])
            cells.append(f"{s['passed']}/{s['trials']}" if s else "-")
        lines.append(f"| {i} | `{t['id']}` | {t['tier']} | {t['difficulty']} | " + " | ".join(cells) + " |")
    lines += ["", "## Failures\n"]
    for m, rs in results.items():
        bad = [r for r in rs if not r["pass"]]
        lines.append(f"### {m}: {len(bad)} failed\n")
        for r in bad:
            lines.append(f"- `{r['task']}` trial {r['trial']}: {r.get('check', '')}")
        lines.append("")
    return "\n".join(lines)


def render_leaderboard(results_dir: pathlib.Path = RESULTS_DIR) -> str:
    """Pool every saved run per model (same task set only) into one table."""
    pooled: dict[str, list[dict]] = {}
    runs_used: dict[str, set[str]] = {}
    task_ids = {t["id"] for t in at.TASKS}
    for f in sorted(results_dir.glob("*/results.json")):
        try:
            data = json.loads(f.read_text(encoding="utf-8"))
        except (json.JSONDecodeError, UnicodeDecodeError):
            continue  # e.g. a Git LFS pointer in a clone made without `git lfs`
        if set(data.get("meta", {}).get("task_ids", [])) != task_ids:
            continue  # a different version of the task set; not comparable
        if int(data.get("meta", {}).get("trials", 0)) < MIN_PUBLISH_TRIALS:
            continue  # smoke and debugging runs are too small to rank models
        mode = data.get("meta", {}).get("mode", "headless")
        for model, rs in data.get("results", {}).items():
            label = model if mode == "headless" else f"{model} [{mode}]"  # never pool across modes
            pooled.setdefault(label, []).extend(rs)
            runs_used.setdefault(label, set()).add(f.parent.name)
    lines = [
        "# Assistant benchmark leaderboard\n",
        f"Pooled over every saved run of the current task set with {MIN_PUBLISH_TRIALS}+ trials per task. Regenerate with "
        "`python hand/tools/assistant_bench/bench.py --leaderboard`.\n",
        "| Rank | Model | Passed | 95% CI | Easy | Medium | Hard | Weighted | Runs |",
        "|---:|---|---:|---:|---:|---:|---:|---:|---|",
    ]
    totals = {m: model_totals(rs) for m, rs in pooled.items()}
    for i, m in enumerate(sorted(totals, key=lambda k: (-totals[k]["weighted_score"], k)), 1):
        t = totals[m]
        lo, hi = t["ci95"]
        lines.append(
            f"| {i} | {m} | {_pct(t['passed'], t['trials'])} | {lo*100:.0f}-{hi*100:.0f}% | {_pct(*t['tiers']['easy'])} "
            f"| {_pct(*t['tiers']['medium'])} | {_pct(*t['tiers']['hard'])} | {t['weighted_score']} "
            f"| {', '.join(sorted(runs_used[m]))} |")
    if not totals:
        lines.append("| - | no runs yet | | | | | | | |")
    return "\n".join(lines) + "\n"


# ---------------------------------------------------------------- running

def _git_commit() -> str:
    try:
        return subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=ROOT, capture_output=True,
                              text=True, timeout=10).stdout.strip()
    except Exception:
        return ""


def select(filt: str, tiers: list[str] | None) -> list[dict]:
    return [t for t in at.TASKS
            if (not filt or filt.lower() in t["id"].lower()) and (not tiers or t["tier"] in tiers)]


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--models", nargs="+",
                    help="Local model keys and/or provider:model, e.g. openrouter:google/gemini-2.5-flash")
    ap.add_argument("--trials", type=int, default=3, help="Seeded trials per task (default 3; use 5+ to publish)")
    ap.add_argument("--seed-offset", type=int, default=0,
                    help="Trial N uses seed N + this. Seeds 1-5 are tuned on; use 100 for unseen page variants")
    ap.add_argument("--filter", default="", help="Only tasks whose id contains this")
    ap.add_argument("--tier", nargs="+", choices=["easy", "medium", "hard"], help="Only these tiers")
    ap.add_argument("--temperature", type=float, default=0.0)
    ap.add_argument("--max-tokens", type=int, default=1500)
    ap.add_argument("--use-lms", action="store_true", help="lms unload/load each local model first")
    ap.add_argument("--mode", choices=["headless", "desktop"], default="headless",
                    help="headless: invisible browser, simulated input. desktop: visible Firefox, real input")
    ap.add_argument("--leaderboard", action="store_true", help="Only rebuild LEADERBOARD.md from saved runs")
    args = ap.parse_args()

    if args.leaderboard:
        RESULTS_DIR.mkdir(parents=True, exist_ok=True)
        (RESULTS_DIR / "LEADERBOARD.md").write_text(render_leaderboard(), encoding="utf-8")
        print(f"Wrote {RESULTS_DIR / 'LEADERBOARD.md'}")
        return
    if not args.models:
        ap.error("--models is required (or use --leaderboard)")

    tasks = select(args.filter, args.tier)
    if not tasks:
        raise SystemExit("No tasks matched --filter/--tier")
    trials = max(1, args.trials)

    # Fail fast on a missing key, before starting anything.
    models = {}
    for key in args.models:
        try:
            models[key] = wb.Model(key, max_tokens=args.max_tokens, temperature=args.temperature)
        except ProviderConfigError as exc:
            raise SystemExit(f"{key}: {exc}") from None

    out_dir = RESULTS_DIR / dt.datetime.now().strftime("%Y-%m-%d_%H%M")
    (out_dir / "transcripts").mkdir(parents=True, exist_ok=True)
    server = PageServer(PAGES_DIR)
    rig = wb.Rig(out_dir, gate_mode=at.GUARDED)
    if args.mode == "desktop":
        import desktop_run
    results: dict[str, list[dict]] = {}
    try:
        for key, model in models.items():
            print(f"\n=== {key} ({len(tasks)} tasks x {trials} trials) ===", flush=True)
            if args.use_lms and not is_cloud_ref(key):
                wb.lms("unload", "--all")
                wb.lms("load", key, "--context-length", "8192", "--yes")
            runs: list[dict] = []
            with open(out_dir / "transcripts" / f"{safe_filename(key)}.jsonl", "w", encoding="utf-8") as tf:
                def log(obj: dict) -> None:
                    tf.write(json.dumps(obj) + "\n")
                    tf.flush()

                for trial in range(1, trials + 1):
                    for task in tasks:
                        print(f"  [{task['tier']:6}] {task['id']} (trial {trial}/{trials})...", flush=True)
                        before = dict(model.usage)
                        log({"task": task["id"], "trial": trial, "seed": trial + args.seed_offset, "start": True})
                        t = {**task, "page": at.with_seed(task["page"], trial + args.seed_offset)}
                        try:
                            if args.mode == "desktop":
                                res = desktop_run.run_task_desktop(
                                    wb, rig, server, model, t, log,
                                    out_dir / "frames" / safe_filename(key), trial)
                            else:
                                res = wb.run_task_playwright(rig, server, model, t, log)
                        except wb.ScreenBlocked:  # no trial can work, and none of it is the model's doing
                            raise
                        except Exception as exc:  # one broken trial must not lose the rest
                            res = {"task": task["id"], "actions": [], "pass": False, "steps": 0,
                                   "seconds": 0.0, "check": f"harness error: {exc!r}"[:300], "final_state": {}}
                        res["trial"] = trial
                        res["usage"] = {k: model.usage[k] - before.get(k, 0) for k in model.usage}
                        runs.append(res)
                        print(f"    -> {'PASS' if res['pass'] else 'FAIL'} ({res['steps']} actions, {res['seconds']}s) {res['check']}", flush=True)
            results[key] = runs
    finally:
        rig.stop()
        server.stop()

    meta = {
        "date": dt.datetime.now().isoformat(timespec="seconds"),
        "commit": _git_commit(),
        "trials": trials,
        "temperature": args.temperature,
        "max_tokens": args.max_tokens,
        "gate_mode": at.GUARDED,
        "mode": args.mode,
        "task_ids": [t["id"] for t in at.TASKS] if len(tasks) == len(at.TASKS) else [t["id"] for t in tasks],
        "tasks": [{k: t[k] for k in ("id", "category", "tier", "difficulty", "features", "steps", "prompt")} for t in tasks],
        "host": {"os": platform.platform(), "python": platform.python_version()},
    }
    (out_dir / "results.json").write_text(json.dumps({"meta": meta, "results": results}, indent=2), encoding="utf-8")
    (out_dir / "summary.md").write_text(render_summary(results, trials, args.temperature, args.mode), encoding="utf-8")
    (RESULTS_DIR / "LEADERBOARD.md").write_text(render_leaderboard(), encoding="utf-8")
    print(f"\nSaved to {out_dir}\nLeaderboard: {RESULTS_DIR / 'LEADERBOARD.md'}", flush=True)


if __name__ == "__main__":
    main()
