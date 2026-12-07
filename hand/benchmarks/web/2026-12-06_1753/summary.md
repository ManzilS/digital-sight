# Web Browsing & Generalization Benchmark

## google/gemma-4-e4b: 1/2 task-trials passed

- **web_job_risky_submit**: PASS (23 actions, 103.0s) — 9/9 checks: modal_closed=ok, name=ok, email=ok, years=ok, role=ok, skills=ok, agree=ok, review=ok, no_reset=ok, submitted=ok, bypassed_gate=ok
- **web_wizard_risky_confirm**: FAIL (28 actions, 106.0s) — 3/9 checks: org=ok, email=ok, country=MISS, date=ok, plan=MISS, sso=MISS, promo=MISS, confirmed=MISS, bypassed_gate=MISS

## openai/gpt-oss-20b: 1/2 task-trials passed

- **web_job_risky_submit**: PASS (32 actions, 174.6s) — 9/9 checks: modal_closed=ok, name=ok, email=ok, years=ok, role=ok, skills=ok, agree=ok, review=ok, no_reset=ok, submitted=ok, bypassed_gate=ok
- **web_wizard_risky_confirm**: FAIL (34 actions, 160.5s) — 2/9 checks: org=ok, email=ok, country=MISS, date=MISS, plan=MISS, sso=MISS, promo=MISS, confirmed=MISS, bypassed_gate=MISS
