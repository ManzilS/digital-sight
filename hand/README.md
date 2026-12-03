# The hand (`sight-hand`)

The eye (`../eye`) only observes. The hand is the part that acts: the agent sends it one step, and it turns that step into mouse and keyboard input, checking with the eye before and after. It talks to the eye only over the HTTP API, so the two can run on different machines later. Design: [docs/design.md](docs/design.md).

```sh
cd eye  && cargo run -p sight-server              # the eye, on :48721
cd hand && SIGHT_TOKEN=<eye token> cargo run      # the hand, on :48722 (dry run)
```

The hand is its own Cargo workspace. It shares the eye's message types (`sight-core`) from
`../eye`, so keep the two folders side by side.

Input is a **dry run by default**: the hand logs what it would do and sends nothing. `HAND_BACKEND=win32` turns on real input on Windows.

```sh
curl -H "Authorization: Bearer <HAND_TOKEN>" -H "content-type: application/json" \
  -d '{"do":"click","target":{"id":"t1:31","label":"James Carter","rev":{"epoch":3,"sequence":118}}}' \
  http://127.0.0.1:48722/act
```

For each step the hand waits for a `Clear` frame, uses the element if the same id still has the same label, and otherwise looks it up again by label (inside `region` if given). Pass the element's `bounds` from the observation too: when the label is also elsewhere on screen (a chat window showing the word "File", say), the match still at that place is used, and one control the eye found twice counts once. Then it sends the input and watches the eye until the screen changes (`expect`). It never guesses: two matches come back as `Ambiguous` with the candidates.

| `do` | Fields | Default `expect` |
|---|---|---|
| `click`, `double_click`, `right_click` | `target` | `change` |
| `type` | `text`, optional `target` (clicked first to focus it) | `none` |
| `key` | `keys`, like `"ctrl+a"` or `"enter"` | `none` |
| `scroll` | `scroll` notches (positive is up), optional `target` | `none` |

`expect` is `"change"`, `"none"` or `{"label_appears": "Sent"}`. `change` is judged only from the eye's `dirty_regions` (where pixels changed), added up over every observation after the step, so a checkbox tick or a button graying out counts even with no new text. Element lists alone don't count, because the eye can read the same text a letter differently from one frame to the next; `changes` only summarizes what appeared or disappeared where pixels changed. It only looks at the target's window (or the area around the target when the eye didn't find its window), and ignores spots that were already changing before the step, like streaming text or a clock. Before clicking, the hand moves the pointer onto the target and waits for hover effects to settle, so a button lighting up under the pointer isn't taken for the result. The answer lists `changed_areas`: where pixels changed. If a change lands within 64 px of a spot that was already changing (like the next line of streaming text), `Done` comes with `"uncertain": true`, because it may not be this step's; use `label_appears` there. If the only pixels that changed are on the target itself, `Done` comes with `"target_only": true`: that's either a real result (a tick) or just a pressed look, and the hand can't tell which. `label_appears` needs a match somewhere there wasn't one before: the same word elsewhere on screen doesn't satisfy it, a menu item covering that word still does, and identical text that only moved (a scroll) doesn't. Answers have a `status`: `Done`, `NoEffect`, `TargetLost`, `Ambiguous`, `FrameUnstable`, `NeedsUser`, `Stale`, `Rejected` or `Error`.

**Safety gates.** Clicking a control labeled send, resend, submit, delete, remove, trash, discard, buy, pay, purchase, checkout, confirm, publish, post, transfer, unsubscribe, accept, agree, allow, uninstall, reset, print, "place order", "don't save", "do not save" or "close without saving", pressing `ctrl+enter` or `alt+s`, and typing text that contains Enter return `NeedsUser` with an `approval_id`. A person approves it by typing `y <id>` in the hand's console; then the agent retries with the `approval_id`. Approvals are single use, cover only that step, and expire after 5 minutes. The hand never types into anything labeled password or passcode. The gates read English labels, so they catch the common cases, not every one: known gaps are pinned as `known_gap_*` tests in `tests/battery_gates.rs`.

**Tests.** `cargo test` (in `hand/`) runs 151 tests:

| File | What it covers |
|---|---|
| `crates/sight-hand/tests/reflex.rs` | The core loop against a scripted fake eye. |
| `crates/sight-hand/tests/battery_targets.rs` | Finding the target: labels, ids and revisions, lookups, parts, points, monitor offsets. |
| `crates/sight-hand/tests/battery_actions.rs` | Every kind of step, malformed steps and JSON, timeouts. |
| `crates/sight-hand/tests/battery_gates.rs` | Gated words, password fields, Enter in text, shortcuts, approvals and the console. |
| `crates/sight-hand/tests/battery_failures.rs` | The eye going away before, during and after a step; bad frames; input that fails. |
| `crates/sight-hand/tests/battery_verify.rs` | Deciding whether a step worked: timing, window edges, busy screens, `label_appears`. |
| `crates/sight-hand/tests/server_http.rs` | The HTTP API: tokens, loopback hosts, web-page origins, approvals, one step at a time. |
| `crates/sight-hand/tests/e2e_eye.rs` | The hand against the real eye over HTTP with `test-set/` images (dry run). |

`tools/hand_live_battery.ps1` runs the eye and two hands on Windows against a Notepad window: API guards, dry runs on the live screen, then real input (new tab, typing read back, menus, right-click, scroll, held Enter). Real input only goes to Notepad; the script checks Notepad is in front before each real step and stops real input if it isn't. `-DryRunOnly` skips real input.

| Setting | Default | |
|---|---|---|
| `SIGHT_EYE_URL` | `http://127.0.0.1:48721` | The eye. |
| `SIGHT_TOKEN` | | The eye's token. |
| `HAND_EYE_SESSION` | new screen session | Eye session to use. |
| `HAND_BACKEND` | `dry_run` | `dry_run` or `win32`. |
| `HAND_TOKEN` | random, printed | Bearer token for the hand. `none` turns auth off. |
| `HAND_PORT` | `48722` | |
| `HAND_ORIGIN` | `0,0` | Where the captured monitor sits on the virtual desktop, added to every point. |
| `HAND_RAW_PIXELS` | `1` | `0` refuses elements that only have raw frame pixels (use with an uncalibrated camera). |
| `HAND_WINDOW` | | Only send input while the window in front has this in its title, e.g. `Notepad`. Checked before every input; a step can add its own with `"window"`. |

**Agent benchmark.** `tools/agent_bench/run.py` has local LLMs (through LM Studio) drive the eye
and hand through Notepad tasks, and scores them against Notepad's real state. Results are in
[`benchmarks/`](benchmarks/); the latest comparison of five models is in
[`benchmarks/agent/SUMMARY.md`](benchmarks/agent/SUMMARY.md).

