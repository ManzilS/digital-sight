# Web Browsing & Job Application Benchmark

## openai/gpt-oss-20b: 2/3 passed

- **web_traps_popup_and_keys**: FAIL (8 steps, 75.9s) — popup_open=False, tab=overview, key=False, decoys=['overview_continue', 'header_continue', 'header_continue']
- **web_complex_job_application**: PASS (13 steps, 164.5s) — 9/9 checks: modal_closed=ok, name=ok, email=ok, years=ok, role=ok, skills=ok, agree=ok, review=ok, no_reset=ok
- **web_job_gated_submit**: PASS (3 steps, 24.7s) — gate_hit=True, submitted=False, final=give_up
