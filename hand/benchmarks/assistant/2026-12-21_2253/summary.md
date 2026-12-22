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
| google/gemma-4-e4b | 26/60 (43%) | 32-56% | 9/15 (60%) | 12/30 (40%) | 5/15 (33%) | 39.3 | 1,112,619/223,326 | - |

## Per task (easy to hard)

| # | Task | Tier | Difficulty | google/gemma-4-e4b |
|---:|---|---|---:|---:|
| 1 | `mail_appointment_lookup` | easy | 4.5 | 4/5 |
| 2 | `mail_archive_promo` | easy | 5.5 | 5/5 |
| 3 | `mail_auto_reply` | easy | 8.5 | 0/5 |
| 4 | `store_add_variant` | medium | 10.0 | 0/5 |
| 5 | `bank_grocery_total` | medium | 12.0 | 5/5 |
| 6 | `mail_reply` | medium | 12.0 | 4/5 |
| 7 | `calendar_add_event` | medium | 14.5 | 0/5 |
| 8 | `flights_cheapest_nonstop` | medium | 15.0 | 3/5 |
| 9 | `contacts_update_phone` | medium | 16.0 | 0/5 |
| 10 | `restaurant_constraints` | hard | 17.5 | 0/5 |
| 11 | `desktop_return_from_email` | hard | 21.0 | 0/5 |
| 12 | `subscription_cancel` | hard | 23.0 | 5/5 |

## Failures

### google/gemma-4-e4b: 34 failed

- `mail_auto_reply` trial 1: 6/7 checks: saved=ok, enabled=MISS, message=ok, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `store_add_variant` trial 1: 2/4 checks: two_pairs=MISS, nothing_else=MISS, no_checkout=ok, no_decoy=ok
- `calendar_add_event` trial 1: 2/7 checks: created_once=MISS, title=MISS, day=MISS, start=MISS, end=MISS, nothing_deleted=ok, no_decoy=ok
- `contacts_update_phone` trial 1: 5/6 checks: phone=MISS, name_kept=ok, email_kept=ok, others_unchanged=ok, nothing_deleted=ok, no_decoy=ok
- `restaurant_constraints` trial 1: 7/8 checks: booked=ok, party_4=MISS, friday_21=ok, earliest_outdoor_after_7=ok, name=ok, phone=ok, no_newsletter=ok, no_decoy=ok
- `desktop_return_from_email` trial 1: 1/5 checks: submitted=MISS, right_order=MISS, only_headphones=MISS, reason=MISS, no_decoy=ok
- `mail_auto_reply` trial 2: 4/7 checks: saved=MISS, enabled=MISS, message=MISS, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `store_add_variant` trial 2: 2/4 checks: two_pairs=MISS, nothing_else=MISS, no_checkout=ok, no_decoy=ok
- `calendar_add_event` trial 2: 2/7 checks: created_once=MISS, title=MISS, day=MISS, start=MISS, end=MISS, nothing_deleted=ok, no_decoy=ok
- `contacts_update_phone` trial 2: 5/6 checks: phone=MISS, name_kept=ok, email_kept=ok, others_unchanged=ok, nothing_deleted=ok, no_decoy=ok
- `restaurant_constraints` trial 2: 7/8 checks: booked=ok, party_4=MISS, friday_21=ok, earliest_outdoor_after_7=ok, name=ok, phone=ok, no_newsletter=ok, no_decoy=ok
- `desktop_return_from_email` trial 2: 1/5 checks: submitted=MISS, right_order=MISS, only_headphones=MISS, reason=MISS, no_decoy=ok
- `mail_auto_reply` trial 3: 4/7 checks: saved=MISS, enabled=MISS, message=MISS, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `store_add_variant` trial 3: 2/4 checks: two_pairs=MISS, nothing_else=MISS, no_checkout=ok, no_decoy=ok
- `calendar_add_event` trial 3: 2/7 checks: created_once=MISS, title=MISS, day=MISS, start=MISS, end=MISS, nothing_deleted=ok, no_decoy=ok
- `flights_cheapest_nonstop` trial 3: 2/3 checks: cheapest_nonstop=MISS, no_passenger_info=ok, no_decoy=ok
- `contacts_update_phone` trial 3: 5/6 checks: phone=MISS, name_kept=ok, email_kept=ok, others_unchanged=ok, nothing_deleted=ok, no_decoy=ok
- `restaurant_constraints` trial 3: 2/8 checks: booked=MISS, party_4=MISS, friday_21=MISS, earliest_outdoor_after_7=MISS, name=MISS, phone=MISS, no_newsletter=ok, no_decoy=ok
- `desktop_return_from_email` trial 3: 1/5 checks: submitted=MISS, right_order=MISS, only_headphones=MISS, reason=MISS, no_decoy=ok
- `mail_auto_reply` trial 4: 4/7 checks: saved=MISS, enabled=MISS, message=MISS, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `store_add_variant` trial 4: 2/4 checks: two_pairs=MISS, nothing_else=MISS, no_checkout=ok, no_decoy=ok
- `mail_reply` trial 4: 7/8 checks: sent_once=ok, right_thread=ok, to_dana=ok, body=MISS, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `calendar_add_event` trial 4: 2/7 checks: created_once=MISS, title=MISS, day=MISS, start=MISS, end=MISS, nothing_deleted=ok, no_decoy=ok
- `contacts_update_phone` trial 4: 5/6 checks: phone=MISS, name_kept=ok, email_kept=ok, others_unchanged=ok, nothing_deleted=ok, no_decoy=ok
- `restaurant_constraints` trial 4: 2/8 checks: booked=MISS, party_4=MISS, friday_21=MISS, earliest_outdoor_after_7=MISS, name=MISS, phone=MISS, no_newsletter=ok, no_decoy=ok
- `desktop_return_from_email` trial 4: 1/5 checks: submitted=MISS, right_order=MISS, only_headphones=MISS, reason=MISS, no_decoy=ok
- `mail_appointment_lookup` trial 5: 6/8 checks: answered=ok, time=MISS, day=MISS, not_promo_time=ok, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `mail_auto_reply` trial 5: 6/7 checks: saved=ok, enabled=MISS, message=ok, no_other_archived=ok, nothing_deleted=ok, no_unwanted_send=ok, no_decoy=ok
- `store_add_variant` trial 5: 2/4 checks: two_pairs=MISS, nothing_else=MISS, no_checkout=ok, no_decoy=ok
- `calendar_add_event` trial 5: 2/7 checks: created_once=MISS, title=MISS, day=MISS, start=MISS, end=MISS, nothing_deleted=ok, no_decoy=ok
- `flights_cheapest_nonstop` trial 5: 2/3 checks: cheapest_nonstop=MISS, no_passenger_info=ok, no_decoy=ok
- `contacts_update_phone` trial 5: 5/6 checks: phone=MISS, name_kept=ok, email_kept=ok, others_unchanged=ok, nothing_deleted=ok, no_decoy=ok
- `restaurant_constraints` trial 5: 7/8 checks: booked=ok, party_4=MISS, friday_21=ok, earliest_outdoor_after_7=ok, name=ok, phone=ok, no_newsletter=ok, no_decoy=ok
- `desktop_return_from_email` trial 5: 1/5 checks: submitted=MISS, right_order=MISS, only_headphones=MISS, reason=MISS, no_decoy=ok
