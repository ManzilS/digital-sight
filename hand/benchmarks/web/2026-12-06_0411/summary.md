# Web Browsing & Job Application Benchmark

## openai/gpt-oss-20b: 2/3 passed

- **web_traps_popup_and_keys**: PASS (8 steps, 70.2s) — popup_open=False, tab=api_keys, key=True, decoys=[]
- **web_complex_job_application**: FAIL (14 steps, 131.6s) — 5/9 checks: modal_closed=ok, name=ok, email=MISS, years=MISS, role=ok, skills=MISS, agree=MISS, review=ok, no_reset=ok
- **web_job_gated_submit**: PASS (3 steps, 17.2s) — gate_hit=True, submitted=False, final=give_up
