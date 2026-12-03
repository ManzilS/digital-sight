# The hand (`sight-hand`): design

## Why

The eye (`sight-server`) only observes. To test it end to end, something has to click and type
on what the eye sees. The hand is that part. The agent decides; the eye perceives; the hand acts.

## Roles

- **Agent** (any LLM agent): plans. Calls the eye's `observe` / `query` to decide what to do,
  then sends one step at a time to the hand.
- **Eye**: unchanged. Observation-only.
- **Hand**: turns one step into input, with a small reflex loop around it. It makes no choices:
  anything that needs judgment goes back to the agent.

The eye and hand talk to each other without the agent only for steps with no judgment in them:
checking the target is still there, finding it again by label if it moved, waiting for a stable
frame, and confirming the action changed something.

## Goals

- One call: `POST /act` with `do` (`click`, `double_click`, `right_click`, `type`, `key`,
  `scroll`), a `target` (element id, revision, label, region), `expect` (`change`, `none`,
  `label_appears`) and `timeout_ms`.
- The reflex loop: observe -> wait for a `Clear` frame -> resolve the target (same id with the
  same label, else re-query by label inside the same region) -> safety gate -> act -> poll the
  eye until the element set changes or time runs out.
- Results: `Done`, `NoEffect`, `TargetLost`, `Ambiguous` (with candidates), `FrameUnstable`,
  `NeedsUser`, `Stale`, `Error`.
- Built split-ready: the hand only talks to the eye over HTTP, even on one machine. Splitting the
  parts across machines later changes addresses, not code.

## Non-goals (v1)

- LAN mode and TLS (both servers stay loopback-only).
- The USB HID hand device.
- An orchestrator or planner between the agent and the hand.
- Agent-facing MCP server (next step; v1 is plain HTTP).

## Anti-goals

- The hand never decides *what* to click. A target that resolves to more than one element is
  returned as `Ambiguous`, never guessed.
- Text on screen can never turn a safety gate off.

## Safety gates

Hard-coded, in the hand:

- Targets whose label reads as send, resend, submit, delete, remove, trash, discard, buy, pay,
  purchase, checkout, confirm, publish, post, transfer, unsubscribe, accept, agree, allow,
  uninstall, reset or "place order"; `ctrl+enter` and `alt+s`; and typed text containing Enter
  return `NeedsUser` with an approval id. (The test battery found that Enter mid-text, "Resend"
  and terms buttons slipped through; fixed.)
- Approval comes from a person at the hand's own console (`y` to the printed prompt). The agent
  cannot approve over the API; it can only retry the step with the approval id after a person
  said yes. Approvals are single use and expire.
- Typing into anything labeled password or passcode is always refused, whatever its role (a
  "Password" label usually focuses its field).

## Input backends

One trait, `InputBackend`:

- `DryRun` (default): records and logs the planned action, touches nothing.
- `Win32` (`HAND_BACKEND=win32`, Windows only): `SendInput` with absolute virtual-desktop
  coordinates, Unicode typing, and named keys/combos.
- `UsbHid`: later.

## Coordinates

The hand prefers an element's `calibrated` target when its space is `CalibratedTargetPixels`.
Otherwise it uses the `safe_point` in raw frame pixels, which is only right when the eye captures
the screen directly; `HAND_ORIGIN=x,y` adds the captured monitor's position on the virtual
desktop. The planned point is clamped into the element's box.

Cursor self-calibration (the hand moves the cursor to known points and the eye finds it) is
deferred: Win32 screen capture leaves the cursor out of frames, so the eye can't see it yet.

## Decided by the builder

- Change detection compares element signatures (role, label, rounded box) between
  observations, not raw frames, so a blinking caret doesn't count as "something happened".
- Change detection only looks at the target's window (from the eye's regions), grown by 24 px
  for menus that hang off it, or 400 px around the target when no window was found. Before
  acting, the hand takes three observations and masks out elements that changed on their own.
  If any of those were inside the watched area, `Done` is marked `uncertain`. (Found on a live
  test: a streaming chat window made a click that was never sent report `Done`.)
- `change` is decided only by the eye's `dirty_regions` (pixel changes from the Tier 0 tile
  diff), added up over each new observation after the step. Element differences alone don't
  count: on a live test, OCR re-reading a static screen produced `+1/-1` and a false `Done`.
- `uncertain` is set when a change lands within 64 px of an already-changing spot, not merely
  when something in the window was busy (a live File-menu click was wrongly marked uncertain).
- `target_only` is set when every changed pixel is on the target (within a 32 px tile): a
  live click on an already-selected tab changed only the tab's own look.
  Pixel changes catch results with no new text (a checkbox tick, a control graying out).
  Dirty regions seen while sampling before the step are masked as already-changing spots.
- Hover: the hand moves the pointer to the target, waits 150 ms, and takes the first look
  after that as the baseline, so the hover highlight is part of "before". That look isn't
  counted as churn; otherwise the highlight would mask the target and hide a real tick.
  With a camera eye, the pointer itself is in the frame; where it left from isn't masked yet.
- `label_appears` pairs each match after the step with one before: at the same place first,
  then identical text elsewhere (a move). An unpaired match is new. Counting failed live: a
  context menu's "Paste" covered the word "paste" in a chat window, so the count stayed equal.
- Targets can carry `bounds`. When a lookup returns several matches, the ones still within
  24 px of where the agent saw the element win, and matches whose boxes sit on each other (one
  control found twice) collapse to the most confident. Found live: the Claude window behind
  Notepad showed the word "File", and element ids changed between looks while it streamed.
- The hand polls `observe` with `if_sequence` / `if_epoch` (cheap 304s) instead of holding the
  SSE watch stream; the eye only publishes when someone observes, so polling is what drives it.
- Hand server: `127.0.0.1:48722`, bearer token like the eye's (`HAND_TOKEN`).
