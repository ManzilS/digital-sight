# AgentDigitalSight v2

**AgentDigitalSight v2** is a visual-only, universal UI perception engine written in Rust for computer-use and robotics agents. Instead of relying on fragile OS accessibility trees, browser DOMs, or sending full-resolution screenshots to a large vision-language model (VLM) on every turn, it runs a tiered, purely visual perception pipeline with sub-millisecond change gating, visual memory, tiny learned routing, selective ROI neural inference, and 4-point homography calibration.

AgentDigitalSight is **observation-only**: it never dispatches mouse, keyboard, or actuator input. It provides versioned, provenance-tracked visual observations, candidate bounding boxes, calibrated safe points, frame-health diagnostics, and real-time visualization for an external planner or executor.

## Research Background

Design decisions are grounded in our UI vision research notes under `docs/`:

- [UI vision landscape](docs/ui-vision-landscape.md)
- [Strong examples and benchmarks](docs/ui-vision-examples.md)
- [How the leading approaches work](docs/ui-vision-how-it-works.md)
- [Failure modes and improvement plan](docs/ui-vision-failure-modes.md)
- [Which perception combinations work best](docs/ui-vision-combination-matrix.md)
- [Efficiency ideas catalog](docs/ui-vision-efficiency-catalog.md)
- [Proposed scalable vision system design](docs/ui-vision-system-design.md)
- [Icon recognition architecture (lazy unknown icons, persistent memory, Set-of-Marks & ESP32 micro-embeddings)](docs/icon-recognition-architecture.md)

## Architecture

AgentDigitalSight v2 processes raw RGBA frames through a progressive, cost-aware visual pipeline:

```text
Frame Source (Screen / Window | Webcam / HDMI | Push HTTP/WS)
  │
  ▼
Tier 0: Tile Diff Gate (32×32) + Frame Health (blur / glare / occlusion) + Classical Proposer
  │
  ▼
Visual Memory (Bounded LRU 32×32 NCC Patch Cache — local + strided full-frame search)
  │
  ▼
Decision Router (<32 KB Tiny MLP with hand-set weights + safety rules)
  ├─ ReturnImmediate ─────────────────────────► Versioned Observation + Diff Journal
  ├─ DeferFrameUnstable ──────────────────────► FrameHealth diagnostics (no false match)
  ├─ EscalateTier1Roi ──► Tier 1: Nano ONNX UI Detector + Mobile OCR (dirty ROIs only)
  └─ EscalateTier2Vlm ──► Tier 2: Ollama / OpenAI-compatible Set-of-Marks (SoM) VLM
                                                      │
                                                      ▼
                                  4-Point Homography Calibration (SafePoint + Space)
                                                      │
                                                      ▼
                                  Loopback API + Live Visual HUD (http://127.0.0.1:48721)
```

### Workspace Crates

- **`crates/sight-core`** (`no_std` + `alloc` portable, ESP32-ready):
  - **Contracts (`contracts.rs`)**: `CoordinateSpace`, `BoundingBox`, `SafePoint`, `ElementRole`, `TierLevel`, `UiElement`, `FrameHealth` (`Clear`, `MotionBlur`, `Occluded`, `GlareOrDark`), `ObservationEnvelope`, `QueryRequest`, `QueryStatus`, `QueryResult`, and `RawFrameView` / `RawFrame`.
  - **Tier 0 (`tier0.rs`) & Layer 1 Icons (`icons.rs`)**: `TileDiffGate` (32×32 luma/edge tile diffing, connected-component dirty ROI merging, sharpness/blur, glare/darkness, and >25% transient foreground occlusion detection), `ClassicalProposer` (pure-Rust Sobel gradient + integral-image contrast box/icon proposals and fuzzy string/token matching), and polarity-invariant `16×16` glyph templates + spatial priors for common OS/browser icons (`Minimize`, `Maximize`, `Close`, `Back`, `Forward`, `Refresh`, `Search`, `Home`, `Settings`, `Share`, `More`).
  - **Visual Memory (`memory.rs`)**: Bounded LRU cache (up to 128 entries per session, plus serializable persistent icon memory in `models/icon_memory.json`) storing 32×32 zero-mean unit-variance luma patches, RGB color moments, and last-seen bounds with local-window and strided full-frame Normalized Cross-Correlation (NCC) search for moved windows or icons.
  - **Decision Router (`decision.rs`)**: 16-feature candidate extractor fed into a compact 2-layer Tiny MLP (`16 → 24 → 5`, `<4 KB` weights; total router footprint `<32 KB`) with hand-set (not yet trained or calibrated) weights and hard safety rules outputting `ReturnImmediate`, `EscalateTier1Roi`, `EscalateTier2Vlm`, or `DeferFrameUnstable`.
  - **Calibration (`calibration.rs`)**: `Homography3x3` pure-Rust 4-point Direct Linear Transform (DLT) solver with Gaussian elimination, forward/inverse projection, reprojection RMSE checks, and calibrated `SafePoint` mapping across coordinate spaces (e.g., camera pixels to physical screen or robot plane).
  - **Session Store & Diff Journal (`journal.rs`)**: Monotonic `(epoch, sequence)` revisions, staleness checks (`max_age_ms`), structural diffing (`ElementAdded`, `ElementRemoved`, `ElementMoved`, `LabelChanged`, `HealthChanged`), and a bounded ring buffer (1024 events) supporting cursor replay with explicit `Gap` and `EpochChanged` detection.
- **`crates/sight-capture`**: Universal frame ingestion supporting desktop **Screen / Window** capture, **Webcam / HDMI** capture devices, and **Push** frame streams.
- **`crates/sight-tier1`**: GPU-accelerated (`ort` + Windows DirectML with CPU fallback) neural UI perception with SAHI multi-tile ultrawide slicing, combining **OmniParser v2.0 (`models/ui_yolov8n.onnx`)** icon/control detection with **PP-OCRv4 (`models/ppocr_det.onnx`, `models/ppocr_rec.onnx`, `models/ppocr_keys.txt`)** text detection and recognition.
- **`crates/sight-tier2`**: On-demand **Set-of-Marks (SoM) VLM escalation** against local **Ollama** (auto-detected at startup on `http://127.0.0.1:11434` when a vision model is installed) or OpenAI-compatible vision endpoints when Tier 0/1 results are ambiguous or unlabelled.
- **`crates/sight-server`**: Loopback HTTP/SSE service exposing observation queries (with lazy `unknown_icon_count`), persistent icon teaching (`POST /memory/teach` -> `models/icon_memory.json`), frame ingestion, calibration, diff-journal streams, and the **Live Visual HUD** at `http://127.0.0.1:48721`.

## Key Capabilities

- **100% visual, universal coverage:** Works on native desktop apps, web browsers, canvases, games, remote desktops, embedded displays, and physical monitors viewed through a camera or HDMI capture card.
- **Embedded & edge portable:** `sight-core` compiles with `--no-default-features` (`#![no_std]` + `alloc`), enabling deployment of Tier 0 diffing, visual memory, tiny MLP routing, and homography calibration on microcontrollers such as ESP32.
- **Fast path first:** Unchanged or previously seen UI targets resolve in milliseconds via Tier 0 + Visual Memory without invoking neural models.
- **Camera-to-screen & perspective calibration:** 4-point `Homography3x3` calibration maps observed webcam/HDMI pixel coordinates into target display or actuator coordinates with reprojection error checks.
- **Live Visual HUD (`http://127.0.0.1:48721`):** Real-time browser dashboard displaying live frames, Tier 0 dirty tiles/ROIs, frame health, detected candidates, Set-of-Marks overlays, routing traces, and per-tier latency.
- **Explicit uncertainty & safety:** Unstable frames (`MotionBlur`, `Occluded`, `GlareOrDark`), stale revisions, and ambiguous matches are surfaced explicitly rather than guessed; no input dispatch is exposed.

## Quick Start

### Prerequisites

- Rust stable toolchain (`rustc` / `cargo`, e.g., `stable-x86_64-pc-windows-msvc` on Windows)
- Bundled ONNX models under `models/` (`ui_yolov8n.onnx` OmniParser v2.0 icon detector, `ppocr_det.onnx` PP-OCRv4 DBNet detector, `ppocr_rec.onnx` + `ppocr_keys.txt` English PP-OCRv4 recognizer; accelerated automatically via Windows DirectML GPU when available)
- The stock OmniParser detector export doesn't load on DirectML and runs about 13x slower on CPU. Convert it once (needs `pip install onnx onnxconverter-common`), keep the original, and use the output as `models/ui_yolov8n.onnx`:

  ```sh
  python tools/convert_detector.py models/ui_yolov8n.onnx models/ui_yolov8n.dml.onnx
  ```

  It clears an unsupported Reshape flag (no effect on this model's output) and stores the weights as fp16 (80 -> 40 MB). `/health` shows `detector_provider: "directml"` once it works.
- Optional: local Ollama or OpenAI-compatible vision model endpoint for Tier 2 VLM escalation

### Build & Test `sight-core` (including `no_std` verification)

```sh
# Verify no_std (ESP32-portable) compilation
cargo check -p sight-core --no-default-features

# Run unit tests and lint checks
cargo test -p sight-core
cargo clippy -p sight-core -- -D warnings
```

### Build & Run the Workspace & Live Visual HUD

```sh
# Build and test all workspace crates
cargo test --workspace

# Start the loopback perception server and Live Visual HUD on http://127.0.0.1:48721
cargo run -p sight-server
```

The server prints a link of the form `http://127.0.0.1:48721/#token=...`. Open that exact link to inspect live frames, dirty ROIs, visual memory hits, candidate overlays, and routing telemetry.

### Access control

The server can capture your screen, so every API call needs a bearer token:

- If `SIGHT_TOKEN` is unset, a random token is generated at startup and printed in the console. Set `SIGHT_TOKEN` to choose a fixed one. `SIGHT_TOKEN=none` turns auth off, which lets any local process read the screen.
- Send it as `Authorization: Bearer <token>`. Tokens in the query string are refused, because URLs end up in history and logs. The HUD link carries the token in the `#` fragment, which the browser never sends to the server.
- Requests whose `Host` isn't `127.0.0.1`, `localhost` or `[::1]` are refused (blocks DNS rebinding), and so are requests with a foreign `Origin`. No CORS headers are sent, so other web pages can't read responses.
- `GET /` (the HUD page itself) and `GET /health` don't need the token.

### Performance settings

- `SIGHT_CPU_THREADS`: CPU inference threads (default: half the logical cores, 2–12).
- `SIGHT_LOW_MEMORY=1`: one DirectML session per model instead of one per input shape, no CPU memory arena, and no warm-up. DirectML runs a session at full speed only for the first input shape it sees, so by default each further shape gets its own session, which costs memory. On the benchmark: peak memory on the 12 MP photos drops from about 950 MB to 700 MB, and the median cold query rises from 0.55 s to 0.67 s.
- `SIGHT_WARMUP=0`: skip the startup warm-up. By default the server compiles the GPU kernels for the common input shapes in the background at startup (about 3.5 s), so the first queries don't pay for it.
- `SIGHT_PROFILE=1`: prints per-stage Tier 1 timings (detector, OCR detection, OCR recognition, fusion) to stderr, plus each new per-shape session.

### Element parts

Some elements are made of more than one visible piece, and they list them in `parts`, each with its own `bounds` and `safe_point`. A desktop shortcut, for example, has an `Icon` part (the picture) and a `Text` part (its caption). The element's own `bounds` stays the main clickable box. `parts` is left out of the JSON when an element has none.

```json
{"label": "Recycle Bin", "role": "Icon", "bounds": {"x": 0, "y": 47, "width": 71, "height": 73},
 "parts": [
   {"kind": "Icon", "bounds": {"x": 0, "y": 47, "width": 71, "height": 53}, "safe_point": {"...": "..."}},
   {"kind": "Text", "label": "Recycle Bin", "bounds": {"x": 2, "y": 100, "width": 65, "height": 16}, "safe_point": {"...": "..."}}
 ]}
```

To aim at one piece, add `"part": "Text"` (or `"Icon"`, or `"Control"`) to a query, as in `POST /sessions/{id}/query {"target": "Recycle Bin", "part": "Text"}`. Each candidate that has that part comes back with the part's box and safe point, which is where you click to rename the shortcut. Candidates without that part are unchanged.

Parts come from the fusion step that attaches text to controls:

- Icons always split into the picture and their caption, including when the detector drew one box around both.
- Other controls get a `Text` part only when their label sits outside their box, such as a label beside a small icon.
- Text inside a button is not a separate part.

### Layout groups

An observation also lists `groups`: sets of elements that belong together, found from their positions. Each member's `group` field holds its group's id, and a query answer includes the groups of its candidates.

| `kind` | What it finds | Example |
|---|---|---|
| `WindowControls` | Minimize, maximize (or restore) and close side by side. | The top-right trio of a window, labeled `"window controls"`. |
| `Grid` | Same-size icons in at least 2 rows and 2 columns. | Desktop shortcuts, app grids. |
| `Row` | 3 or more similar-height elements in a line with small gaps. | Taskbar, toolbar, tab strip, one file row in Explorer. |
| `Column` | 3 or more similar-height elements stacked with aligned left edges. | Sidebar, list, a column of dates. |

```json
{"id": "window-controls@1752,248", "kind": "WindowControls", "label": "window controls",
 "bounds": {"x": 1756, "y": 253, "width": 113, "height": 33},
 "members": ["t1:12", "t1:13", "t1:14"]}
```

Members are in reading order. Each element joins at most one group, and the kinds are tried in the order above. A group's id comes from its kind and position, so it stays the same across frames while the layout doesn't move. The grouping runs in `sight-core` (`layout.rs`) whenever an observation is published.

### Regions

An observation also lists `regions`: the windows and system bars on screen. Each element's `region` field holds the id of the region it's in, and a query answer includes the regions of its candidates. So "Close" comes back as the close button of the window titled "Downloads", not just a close button somewhere.

| `kind` | How it's found | `label` |
|---|---|---|
| `Window` | From the window's minimize / maximize / close trio, which marks its top-right corner. The left edge is where the title bar's color ends, walking left along it. The bottom is where the seam between the window's border and the desktop ends. A maximized window runs down to the taskbar. | The first text in the title bar. |
| `SystemBar` | A layout row along the bottom of the screen (or the top of a portrait screen). | `"taskbar"`, `"navigation bar"` or `"status bar"` |

```json
{"id": "window@816,248", "kind": "Window", "label": "Downloads",
 "bounds": {"x": 821, "y": 253, "width": 1048, "height": 640}}
```

An element whose center is in several regions gets the smallest one, so a window in front wins over the one behind it. Elements outside every region, like desktop icons or a page screenshot with no window frame, have no `region`.

Not covered yet:

- Windows without a minimize / maximize / close trio, such as dialogs, popups and notifications.
- Panels inside a window, such as a sidebar or the file list.

### Conditional observe

`GET /sessions/{id}/observe?if_sequence=N&if_epoch=E` returns `304 Not Modified` only when the current frame is the one that observation `E:N` described. The frame is always captured first. Pass `if_epoch` too: sequence numbers restart after a reset, so without it a 304 is only possible before the first reset. A repeat observe of an unchanged frame returns the cached observation without re-running Tier 1.

## The hand (`sight-hand`)

The eye only observes. `crates/sight-hand` is the part that acts: the agent sends it one step, and it turns that step into mouse and keyboard input, checking with the eye before and after. It talks to the eye only over the HTTP API, so the two can run on different machines later. Design: [docs/superpowers/specs/2026-12-02-hand-design.md](docs/superpowers/specs/2026-12-02-hand-design.md).

```sh
cargo run -p sight-server                      # the eye, on :48721
SIGHT_TOKEN=<eye token> cargo run -p sight-hand # the hand, on :48722 (dry run)
```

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

**Tests.** `cargo test -p sight-hand` runs 151 tests:

| File | What it covers |
|---|---|
| `tests/reflex.rs` | The core loop against a scripted fake eye. |
| `tests/battery_targets.rs` | Finding the target: labels, ids and revisions, lookups, parts, points, monitor offsets. |
| `tests/battery_actions.rs` | Every kind of step, malformed steps and JSON, timeouts. |
| `tests/battery_gates.rs` | Gated words, password fields, Enter in text, shortcuts, approvals and the console. |
| `tests/battery_failures.rs` | The eye going away before, during and after a step; bad frames; input that fails. |
| `tests/battery_verify.rs` | Deciding whether a step worked: timing, window edges, busy screens, `label_appears`. |
| `tests/server_http.rs` | The HTTP API: tokens, loopback hosts, web-page origins, approvals, one step at a time. |
| `tests/e2e_eye.rs` | The hand against the real eye over HTTP with `test-set/` images (dry run). |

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

> **Note:** Legacy .NET prototype files have been archived under `trash/legacy-dotnet/` (ignored by git).
