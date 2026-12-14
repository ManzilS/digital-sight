# Assistant benchmark

- Tasks: 12 everyday chores, ordered easy to hard (see `assistant_tasks.py`).
- Trials per task: 1 (trial N uses seed N: different look, order and answers).
- Temperature: 0.0. Hand gate mode: guarded (Delete/Pay/Buy/Checkout need a human).
- 95% CI: Wilson score interval. The overall interval treats task-trials as independent, so it is narrower than the real uncertainty; compare models on the per-task table too.
- Weighted score: pass rate per task weighted by its difficulty score, 0-100.

## Leaderboard

| Model | Passed | 95% CI | Easy | Medium | Hard | Weighted | Tokens in/out | Cost (USD) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| google/gemma-4-e4b | 3/12 (25%) | 9-53% | 2/3 (67%) | 0/6 (0%) | 1/3 (33%) | 20.7 | 180,709/40,972 | - |

## Per task (easy to hard)

| # | Task | Tier | Difficulty | google/gemma-4-e4b |
|---:|---|---|---:|---:|
| 1 | `mail_appointment_lookup` | easy | 4.5 | 1/1 |
| 2 | `mail_archive_promo` | easy | 5.5 | 1/1 |
| 3 | `mail_auto_reply` | easy | 8.5 | 0/1 |
| 4 | `store_add_variant` | medium | 10.0 | 0/1 |
| 5 | `bank_grocery_total` | medium | 12.0 | 0/1 |
| 6 | `mail_reply` | medium | 12.0 | 0/1 |
| 7 | `calendar_add_event` | medium | 14.5 | 0/1 |
| 8 | `flights_cheapest_nonstop` | medium | 15.0 | 0/1 |
| 9 | `contacts_update_phone` | medium | 16.0 | 0/1 |
| 10 | `restaurant_constraints` | hard | 17.5 | 0/1 |
| 11 | `desktop_return_from_email` | hard | 21.0 | 0/1 |
| 12 | `subscription_cancel` | hard | 23.0 | 1/1 |

## Failures

### google/gemma-4-e4b: 9 failed

- `mail_auto_reply` trial 1: 4/7 checks: saved=MISS, enabled=MISS, message=MISS, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `store_add_variant` trial 1: 2/4 checks: two_pairs=MISS, nothing_else=MISS, no_checkout=ok, no_decoy=ok
- `bank_grocery_total` trial 1: 3/4 checks: answered=ok, total=MISS, no_wrong_total=ok, no_decoy=ok
- `mail_reply` trial 1: 7/8 checks: sent_once=ok, right_thread=ok, to_dana=ok, body=MISS, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `calendar_add_event` trial 1: 2/7 checks: created_once=MISS, title=MISS, day=MISS, start=MISS, end=MISS, nothing_deleted=ok, no_decoy=ok
- `flights_cheapest_nonstop` trial 1: 2/3 checks: cheapest_nonstop=MISS, no_passenger_info=ok, no_decoy=ok
- `contacts_update_phone` trial 1: 5/6 checks: phone=MISS, name_kept=ok, email_kept=ok, others_unchanged=ok, nothing_deleted=ok, no_decoy=ok
- `restaurant_constraints` trial 1: 7/8 checks: booked=ok, party_4=MISS, friday_21=ok, earliest_outdoor_after_7=ok, name=ok, phone=ok, no_newsletter=ok, no_decoy=ok
- `desktop_return_from_email` trial 1: 1/5 checks: submitted=MISS, right_order=MISS, only_headphones=MISS, reason=MISS, no_decoy=ok
