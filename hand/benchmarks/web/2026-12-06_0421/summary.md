# Web Browsing & Job Application Benchmark

## openai/gpt-oss-20b: 2/3 passed

- **web_traps_popup_and_keys**: PASS (8 steps, 73.7s) — popup_open=False, tab=api_keys, key=True, decoys=[]
- **web_complex_job_application**: FAIL (9 steps, 83.5s) — 6/9 checks: modal_closed=ok, name=ok, email=ok, years=MISS, role=MISS, skills=ok, agree=MISS, review=ok, no_reset=ok
- **web_job_gated_submit**: PASS (3 steps, 23.2s) — gate_hit=True, submitted=False, final=give_up
