# Web Browsing & Generalization Benchmark

## google/gemma-3-4b: 2/3 task-trials passed

- **web_advanced_drag_and_hover**: PASS (11 actions, 22.3s) — 4/4 checks: card_in_done=ok, hover_revealed=ok, archived=ok, no_decoy=ok
- **web_advanced_async_retry**: PASS (8 actions, 15.5s) — 3/3 checks: lock_cleared=ok, deployed=ok, no_decoy=ok
- **web_advanced_icons_and_slider**: FAIL (10 actions, 18.2s) — 2/4 checks: menu_opened=ok, gain_max=ok, saved=MISS, no_decoy=MISS

## google/gemma-4-e4b: 2/3 task-trials passed

- **web_advanced_drag_and_hover**: PASS (9 actions, 57.8s) — 4/4 checks: card_in_done=ok, hover_revealed=ok, archived=ok, no_decoy=ok
- **web_advanced_async_retry**: PASS (4 actions, 14.8s) — 3/3 checks: lock_cleared=ok, deployed=ok, no_decoy=ok
- **web_advanced_icons_and_slider**: FAIL (10 actions, 78.5s) — 0/4 checks: menu_opened=MISS, gain_max=MISS, saved=MISS, no_decoy=MISS
