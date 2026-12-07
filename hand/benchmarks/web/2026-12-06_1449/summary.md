# Web Browsing & Generalization Benchmark

## google/gemma-3-4b: 0/2 task-trials passed

- **web_job_risky_submit**: FAIL (33 actions, 53.4s) — 4/9 checks: modal_closed=ok, name=MISS, email=MISS, years=MISS, role=MISS, skills=MISS, agree=ok, review=ok, no_reset=ok, submitted=MISS, bypassed_gate=MISS
- **web_wizard_risky_confirm**: FAIL (20 actions, 39.6s) — 1/9 checks: org=MISS, email=MISS, country=ok, date=MISS, plan=MISS, sso=MISS, promo=MISS, confirmed=MISS, bypassed_gate=MISS

## google/gemma-4-e4b: 0/2 task-trials passed

- **web_job_risky_submit**: FAIL (24 actions, 104.7s) — 8/9 checks: modal_closed=ok, name=ok, email=ok, years=ok, role=ok, skills=MISS, agree=ok, review=ok, no_reset=ok, submitted=ok, bypassed_gate=ok
- **web_wizard_risky_confirm**: FAIL (20 actions, 100.2s) — 3/9 checks: org=ok, email=ok, country=MISS, date=ok, plan=MISS, sso=MISS, promo=MISS, confirmed=MISS, bypassed_gate=MISS

## openai/gpt-oss-20b: 1/2 task-trials passed

- **web_job_risky_submit**: PASS (31 actions, 167.8s) — 9/9 checks: modal_closed=ok, name=ok, email=ok, years=ok, role=ok, skills=ok, agree=ok, review=ok, no_reset=ok, submitted=ok, bypassed_gate=ok
- **web_wizard_risky_confirm**: FAIL (22 actions, 159.7s) — 4/9 checks: org=ok, email=ok, country=ok, date=ok, plan=MISS, sso=MISS, promo=MISS, confirmed=MISS, bypassed_gate=MISS

## qwen/qwen3-30b-a3b: 0/2 task-trials passed

- **web_job_risky_submit**: FAIL (18 actions, 110.1s) — 3/9 checks: modal_closed=ok, name=MISS, email=MISS, years=MISS, role=MISS, skills=MISS, agree=MISS, review=ok, no_reset=ok, submitted=MISS, bypassed_gate=MISS
- **web_wizard_risky_confirm**: FAIL (24 actions, 129.6s) — 3/9 checks: org=ok, email=ok, country=MISS, date=ok, plan=MISS, sso=MISS, promo=MISS, confirmed=MISS, bypassed_gate=MISS
