# Web Benchmark (holdout split)

- Trials per task: 5  
- LLM temperature: 0.0  
- 95% intervals are Wilson score intervals; overall intervals treat task-trials as independent, which overstates precision when tasks differ in difficulty.

> Held-out results: read the pass rates, not the transcripts. If you open a failure to debug it, move that task to the tuning set and replace it (see hand/benchmarks/web/HOLDOUT.md).

## google/gemma-4-e4b: 6/50 task-trials passed (12%, 95% CI 6-24%)

| Task | Passed | Pass Rate | 95% CI | Flaky | Mean Actions | Mean s |
|---|---:|---:|---:|---|---:|---:|
| `ho_notify_prefs_toggles` | 0/5 | 0% | 0-43% | no | 10.8 | 116.3s |
| `ho_shipping_address_form` | 0/5 | 0% | 0-43% | no | 15.2 | 126.2s |
| `ho_invoice_row_action` | 1/5 | 20% | 4-62% | YES | 6.0 | 75.7s |
| `ho_docs_search_result` | 2/5 | 40% | 12-77% | YES | 7.6 | 37.9s |
| `ho_booking_calendar_stepper` | 3/5 | 60% | 23-88% | YES | 10.6 | 64.8s |
| `ho_faq_read_and_submit` | 0/5 | 0% | 0-43% | no | 6.8 | 47.3s |
| `ho_dark_profile_dropdown` | 0/5 | 0% | 0-43% | no | 10.2 | 77.0s |
| `ho_cart_icons` | 0/5 | 0% | 0-43% | no | 7.8 | 94.0s |
| `ho_pricing_toggle_choose` | 0/5 | 0% | 0-43% | no | 6.0 | 49.0s |
| `ho_report_async_download` | 0/5 | 0% | 0-43% | no | 11.8 | 80.7s |
