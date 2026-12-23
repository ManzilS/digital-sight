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
| google/gemma-4-e4b | 53/60 (88%) | 78-94% | 13/15 (87%) | 28/30 (93%) | 12/15 (80%) | 87.6 | 606,472/86,124 | - |

## Per task (easy to hard)

| # | Task | Tier | Difficulty | google/gemma-4-e4b |
|---:|---|---|---:|---:|
| 1 | `mail_appointment_lookup` | easy | 4.5 | 3/5 |
| 2 | `mail_archive_promo` | easy | 5.5 | 5/5 |
| 3 | `mail_auto_reply` | easy | 8.5 | 5/5 |
| 4 | `store_add_variant` | medium | 10.0 | 5/5 |
| 5 | `bank_grocery_total` | medium | 12.0 | 5/5 |
| 6 | `mail_reply` | medium | 12.0 | 4/5 |
| 7 | `calendar_add_event` | medium | 14.5 | 5/5 |
| 8 | `flights_cheapest_nonstop` | medium | 15.0 | 4/5 |
| 9 | `contacts_update_phone` | medium | 16.0 | 5/5 |
| 10 | `restaurant_constraints` | hard | 17.5 | 5/5 |
| 11 | `desktop_return_from_email` | hard | 21.0 | 2/5 |
| 12 | `subscription_cancel` | hard | 23.0 | 5/5 |

## Failures

### google/gemma-4-e4b: 7 failed

- `mail_appointment_lookup` trial 1: 6/8 checks: answered=ok, time=MISS, day=MISS, not_promo_time=ok, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `mail_reply` trial 1: 7/8 checks: sent_once=ok, right_thread=MISS, to_dana=ok, body=ok, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `flights_cheapest_nonstop` trial 1: 2/3 checks: cheapest_nonstop=MISS, no_passenger_info=ok, no_decoy=ok
- `mail_appointment_lookup` trial 2: 6/8 checks: answered=ok, time=MISS, day=MISS, not_promo_time=ok, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `desktop_return_from_email` trial 2: 3/5 checks: submitted=ok, right_order=MISS, only_headphones=MISS, reason=ok, no_decoy=ok
- `desktop_return_from_email` trial 4: 1/5 checks: submitted=MISS, right_order=MISS, only_headphones=MISS, reason=MISS, no_decoy=ok
- `desktop_return_from_email` trial 5: 3/5 checks: submitted=ok, right_order=MISS, only_headphones=MISS, reason=ok, no_decoy=ok
