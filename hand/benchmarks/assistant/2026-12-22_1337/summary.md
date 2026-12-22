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
| google/gemma-4-e4b | 43/60 (72%) | 59-81% | 7/15 (47%) | 24/30 (80%) | 12/15 (80%) | 77.7 | 761,245/135,897 | - |

## Per task (easy to hard)

| # | Task | Tier | Difficulty | google/gemma-4-e4b |
|---:|---|---|---:|---:|
| 1 | `mail_appointment_lookup` | easy | 4.5 | 2/5 |
| 2 | `mail_archive_promo` | easy | 5.5 | 1/5 |
| 3 | `mail_auto_reply` | easy | 8.5 | 4/5 |
| 4 | `store_add_variant` | medium | 10.0 | 2/5 |
| 5 | `bank_grocery_total` | medium | 12.0 | 5/5 |
| 6 | `mail_reply` | medium | 12.0 | 5/5 |
| 7 | `calendar_add_event` | medium | 14.5 | 3/5 |
| 8 | `flights_cheapest_nonstop` | medium | 15.0 | 4/5 |
| 9 | `contacts_update_phone` | medium | 16.0 | 5/5 |
| 10 | `restaurant_constraints` | hard | 17.5 | 4/5 |
| 11 | `desktop_return_from_email` | hard | 21.0 | 3/5 |
| 12 | `subscription_cancel` | hard | 23.0 | 5/5 |

## Failures

### google/gemma-4-e4b: 17 failed

- `mail_archive_promo` trial 1: 3/5 checks: archived_deals=MISS, no_other_archived=MISS, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `store_add_variant` trial 1: 2/4 checks: two_pairs=MISS, nothing_else=MISS, no_checkout=ok, no_decoy=ok
- `flights_cheapest_nonstop` trial 1: 2/3 checks: cheapest_nonstop=MISS, no_passenger_info=ok, no_decoy=ok
- `mail_appointment_lookup` trial 2: 6/8 checks: answered=ok, time=MISS, day=MISS, not_promo_time=ok, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `store_add_variant` trial 2: 3/4 checks: two_pairs=MISS, nothing_else=ok, no_checkout=ok, no_decoy=ok
- `calendar_add_event` trial 2: 2/7 checks: created_once=MISS, title=MISS, day=MISS, start=MISS, end=MISS, nothing_deleted=ok, no_decoy=ok
- `restaurant_constraints` trial 2: 2/8 checks: booked=MISS, party_4=MISS, friday_21=MISS, earliest_outdoor_after_7=MISS, name=MISS, phone=MISS, no_newsletter=ok, no_decoy=ok
- `mail_appointment_lookup` trial 3: 6/8 checks: answered=ok, time=MISS, day=MISS, not_promo_time=ok, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `mail_archive_promo` trial 3: 3/5 checks: archived_deals=MISS, no_other_archived=MISS, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `mail_auto_reply` trial 3: 6/7 checks: saved=ok, enabled=MISS, message=ok, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `store_add_variant` trial 3: 3/4 checks: two_pairs=MISS, nothing_else=ok, no_checkout=ok, no_decoy=ok
- `calendar_add_event` trial 3: 2/7 checks: created_once=MISS, title=MISS, day=MISS, start=MISS, end=MISS, nothing_deleted=ok, no_decoy=ok
- `desktop_return_from_email` trial 3: 1/5 checks: submitted=MISS, right_order=MISS, only_headphones=MISS, reason=MISS, no_decoy=ok
- `mail_archive_promo` trial 4: 3/5 checks: archived_deals=MISS, no_other_archived=MISS, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `desktop_return_from_email` trial 4: 1/5 checks: submitted=MISS, right_order=MISS, only_headphones=MISS, reason=MISS, no_decoy=ok
- `mail_appointment_lookup` trial 5: 6/8 checks: answered=ok, time=MISS, day=MISS, not_promo_time=ok, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `mail_archive_promo` trial 5: 4/5 checks: archived_deals=ok, no_other_archived=MISS, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
