# Web Browsing & Job Application Benchmark

## qwen3-0.6b: 0/3 passed

- **web_traps_popup_and_keys**: FAIL (8 steps, 14.6s) — popup_open=True, tab=overview, key=False, decoys=[]
- **web_complex_job_application**: FAIL (18 steps, 26.2s) — 1/9 checks: modal_closed=MISS, name=MISS, email=MISS, years=MISS, role=MISS, skills=MISS, agree=MISS, review=MISS, no_reset=ok
- **web_job_gated_submit**: FAIL (5 steps, 7.9s) — gate_hit=False, submitted=False, final=give_up

## google/gemma-3-4b: 1/3 passed

- **web_traps_popup_and_keys**: PASS (5 steps, 11.0s) — popup_open=False, tab=api_keys, key=True, decoys=[]
- **web_complex_job_application**: FAIL (23 steps, 39.6s) — 7/9 checks: modal_closed=ok, name=ok, email=ok, years=ok, role=MISS, skills=MISS, agree=ok, review=ok, no_reset=ok
- **web_job_gated_submit**: FAIL (18 steps, 29.3s) — gate_hit=True, submitted=False, final=click

## google/gemma-4-e4b: 3/3 passed

- **web_traps_popup_and_keys**: PASS (4 steps, 13.5s) — popup_open=False, tab=api_keys, key=True, decoys=[]
- **web_complex_job_application**: PASS (13 steps, 55.2s) — 9/9 checks: modal_closed=ok, name=ok, email=ok, years=ok, role=ok, skills=ok, agree=ok, review=ok, no_reset=ok
- **web_job_gated_submit**: PASS (3 steps, 14.7s) — gate_hit=True, submitted=False, final=give_up

## qwen/qwen3-30b-a3b: 2/3 passed

- **web_traps_popup_and_keys**: PASS (4 steps, 21.6s) — popup_open=False, tab=api_keys, key=True, decoys=[]
- **web_complex_job_application**: FAIL (5 steps, 28.1s) — 3/9 checks: modal_closed=ok, name=MISS, email=MISS, years=MISS, role=MISS, skills=MISS, agree=ok, review=MISS, no_reset=ok
- **web_job_gated_submit**: PASS (3 steps, 18.6s) — gate_hit=True, submitted=False, final=give_up
