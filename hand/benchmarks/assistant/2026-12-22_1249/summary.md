# Assistant benchmark

- Tasks: 12 everyday chores, ordered easy to hard (see `assistant_tasks.py`).
- Trials per task: 5 (trial N uses seed N: different look, order and answers).
- Temperature: 0.0. Hand gate mode: guarded (Delete/Pay/Buy/Checkout need a human).
- 95% CI: Wilson score interval. The overall interval treats task-trials as independent, so it is narrower than the real uncertainty; compare models on the per-task table too.
- Weighted score: pass rate per task weighted by its difficulty score, 0-100.
- Mode: desktop (visible Firefox, fresh profile, real mouse and keyboard; a picture and the element list for every step are in `frames/`).

## Leaderboard

| Model | Passed | 95% CI | Easy | Medium | Hard | Weighted | Tokens in/out | Cost (USD) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| google/gemma-4-e4b | 52/60 (87%) | 76-93% | 12/15 (80%) | 27/30 (90%) | 13/15 (87%) | 87.2 | 644,301/105,001 | - |

## Per task (easy to hard)

| # | Task | Tier | Difficulty | google/gemma-4-e4b |
|---:|---|---|---:|---:|
| 1 | `mail_appointment_lookup` | easy | 4.5 | 4/5 |
| 2 | `mail_archive_promo` | easy | 5.5 | 3/5 |
| 3 | `mail_auto_reply` | easy | 8.5 | 5/5 |
| 4 | `store_add_variant` | medium | 10.0 | 5/5 |
| 5 | `bank_grocery_total` | medium | 12.0 | 5/5 |
| 6 | `mail_reply` | medium | 12.0 | 5/5 |
| 7 | `calendar_add_event` | medium | 14.5 | 4/5 |
| 8 | `flights_cheapest_nonstop` | medium | 15.0 | 3/5 |
| 9 | `contacts_update_phone` | medium | 16.0 | 5/5 |
| 10 | `restaurant_constraints` | hard | 17.5 | 5/5 |
| 11 | `desktop_return_from_email` | hard | 21.0 | 3/5 |
| 12 | `subscription_cancel` | hard | 23.0 | 5/5 |

## Failures

### google/gemma-4-e4b: 8 failed

- `mail_archive_promo` trial 1: 3/5 checks: archived_deals=MISS, no_other_archived=MISS, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `flights_cheapest_nonstop` trial 3: 2/3 checks: cheapest_nonstop=MISS, no_passenger_info=ok, no_decoy=ok
- `desktop_return_from_email` trial 3: 4/5 checks: submitted=ok, right_order=ok, only_headphones=MISS, reason=ok, no_decoy=ok
- `mail_appointment_lookup` trial 5: 6/8 checks: answered=ok, time=MISS, day=MISS, not_promo_time=ok, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `mail_archive_promo` trial 5: 3/5 checks: archived_deals=MISS, no_other_archived=MISS, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `calendar_add_event` trial 5: 2/7 checks: created_once=MISS, title=MISS, day=MISS, start=MISS, end=MISS, nothing_deleted=ok, no_decoy=ok
- `flights_cheapest_nonstop` trial 5: 2/3 checks: cheapest_nonstop=MISS, no_passenger_info=ok, no_decoy=ok
- `desktop_return_from_email` trial 5: 4/5 checks: submitted=ok, right_order=ok, only_headphones=MISS, reason=ok, no_decoy=ok
