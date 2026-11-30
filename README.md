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

### Conditional observe

`GET /sessions/{id}/observe?if_sequence=N&if_epoch=E` returns `304 Not Modified` only when the current frame is the one that observation `E:N` described. The frame is always captured first. Pass `if_epoch` too: sequence numbers restart after a reset, so without it a 304 is only possible before the first reset. A repeat observe of an unchanged frame returns the cached observation without re-running Tier 1.

> **Note:** Legacy .NET prototype files have been archived under `trash/legacy-dotnet/` (ignored by git).
