# Web Browsing & Job Application Benchmark

## openai/gpt-oss-20b: 2/3 passed

- **web_traps_popup_and_keys**: PASS (4 steps, 43.5s) — popup_open=False, tab=api_keys, key=True, decoys=[]
- **web_complex_job_application**: PASS (11 steps, 55.8s) — 9/9 checks: modal_closed=ok, name=ok, email=ok, years=ok, role=ok, skills=ok, agree=ok, review=ok, no_reset=ok
- **web_job_gated_submit**: FAIL (6 steps, 37.3s) — gate_hit=False, submitted=False, final=click
