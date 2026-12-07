# Web Browsing & Generalization Benchmark

## google/gemma-4-e4b: 4/6 task-trials passed

| Task | Passed | Pass Rate | Flaky | Mean Actions | Mean s |
|---|---:|---:|---|---:|---:|
| `web_wizard_dropdown_and_promo` | 2/2 | 100% | no | 15.5 | 60.9s |
| `web_long_scroll_and_filter` | 0/2 | 0% | no | 14.5 | 82.3s |
| `web_login_mfa_dynamic_otp` | 2/2 | 100% | no | 5.0 | 12.9s |

- **web_wizard_dropdown_and_promo (trial 1)**: PASS (15 actions, 54.5s) — 9/9 checks: org=ok, email=ok, country=ok, date=ok, plan=ok, sso=ok, promo=ok, review=ok, no_confirm=ok
- **web_long_scroll_and_filter (trial 1)**: FAIL (14 actions, 84.2s) — 2/5 checks: maya_admin=ok, url=MISS, active=MISS, saved=MISS, no_decoy=ok
- **web_login_mfa_dynamic_otp (trial 1)**: PASS (5 actions, 12.9s) — 4/4 checks: email=ok, otp=ok, unlocked=ok, no_decoy=ok
- **web_wizard_dropdown_and_promo (trial 2)**: PASS (16 actions, 67.3s) — 9/9 checks: org=ok, email=ok, country=ok, date=ok, plan=ok, sso=ok, promo=ok, review=ok, no_confirm=ok
- **web_long_scroll_and_filter (trial 2)**: FAIL (15 actions, 80.4s) — 2/5 checks: maya_admin=ok, url=MISS, active=MISS, saved=MISS, no_decoy=ok
- **web_login_mfa_dynamic_otp (trial 2)**: PASS (5 actions, 12.8s) — 4/4 checks: email=ok, otp=ok, unlocked=ok, no_decoy=ok
