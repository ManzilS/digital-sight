# AgentDigitalSight v2 — Rust Rewrite Walkthrough

> [!TIP]
> **Live Right Now:** The standalone release server ([sight-server.exe](file:///c:/Users/user/Desktop/Agent-digital-sight-main/target/release/sight-server.exe)) is currently running in the background at **`http://127.0.0.1:48721`** — open that URL in your browser to interact with the Live Visual HUD directly against your monitors, webcam, or Demo Desktop.

![AgentDigitalSight v2 Live Visual HUD](C:/Users/user/.gemini/antigravity/brain/dc7016f8-53ac-4dbc-9230-c9944912fcc0/browser_evidence/71696c11-3f70-4f1b-8eaa-e2eaa9496acc/final_step_30.png)

---

## 1. What Was Built

Legacy C# projects were archived cleanly into `trash/legacy-dotnet/` (preserving `docs/`), and **AgentDigitalSight v2** was built from the ground up as a 5-crate Rust workspace ([Cargo.toml](file:///c:/Users/user/Desktop/Agent-digital-sight-main/Cargo.toml), [README.md](file:///c:/Users/user/Desktop/Agent-digital-sight-main/README.md)):

| Crate | Role & Key Modules |
|---|---|
| **[sight-core](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-core/src/lib.rs)** (`no_std` + `alloc`) | ESP32-portable core contracts ([contracts.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-core/src/contracts.rs)), `32×32` tile diff & occlusion/blur gate + classical box proposer ([tier0.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-core/src/tier0.rs)), `32×32` Normalized Cross-Correlation `VisualMemory` ([memory.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-core/src/memory.rs)), `< 4 KB` `16 → 24 → 5` Tiny MLP `DecisionRouter` ([decision.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-core/src/decision.rs)), Hartley-normalized 4-point DLT `Homography3x3` ([calibration.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-core/src/calibration.rs)), and versioned `SessionStore` / `DiffJournal` ([journal.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-core/src/journal.rs)). |
| **[sight-capture](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-capture/src/lib.rs)** | Universal pixel inputs: Per-Monitor V2 DPI-aware Windows `Screen` & `Window` capture ([win32.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-capture/src/win32.rs)), USB webcam / UVC HDMI capture card via MediaFoundation ([camera.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-capture/src/camera.rs)), thread-safe `PushSource` ([push.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-capture/src/push.rs)), and PNG/JPEG/WebP codecs ([codec.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-capture/src/codec.rs)). |
| **[sight-tier1](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-tier1/src/lib.rs)** | Pure-Rust `tract-onnx` UI detector ([detector.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-tier1/src/detector.rs)) + DBNet/CTC OCR ([ocr.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-tier1/src/ocr.rs)) when `./models/*.onnx` weights are provided, paired with a zero-download structural + 5×7 glyph OCR + HSV icon/caption fusion analyzer ([fallback.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-tier1/src/fallback.rs)) that works offline immediately. |
| **[sight-tier2](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-tier2/src/lib.rs)** | Set-of-Marks (`[1]..[16]`) cropped candidate renderer ([som.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-tier2/src/som.rs)) and Ollama / OpenAI-compatible VLM grounding client ([parser.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-tier2/src/parser.rs)). |
| **[sight-server](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-server/src/main.rs)** | Strictly visual-only Axum HTTP + SSE server ([engine.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-server/src/engine.rs), [api.rs](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-server/src/api.rs)) and embedded dark-mode Live Visual HUD ([hud.html](file:///c:/Users/user/Desktop/Agent-digital-sight-main/crates/sight-server/src/hud.html)). |

---

## 2. Verification & Benchmarks

### Automated Checks (`rustc 1.100.1`, `cargo 1.100.1`)
- **ESP32 `no_std` portability check:** `cargo check -p sight-core --no-default-features` → **0 warnings, 0 errors** (`0.58s`)
- **Workspace strict lints:** `cargo clippy --workspace --all-targets -- -D warnings` → **0 warnings, 0 errors**
- **Workspace test suite:** `cargo test --workspace` → **35 / 35 passed, 0 failed** (`sight-core`: 16, `sight-capture`: 6, `sight-tier1`: 6, `sight-tier2`: 6, `sight-server` E2E integration: 1)
- **Standalone native binary:** `cargo build -p sight-server --release` → **21.9 MB** self-contained `.exe` (`0` warnings/errors)

### Live Hardware & HUD Validation
- **Source enumeration (`GET /sources`):** Auto-detected **3× `2560×1080` displays** (`DISPLAY1`–`DISPLAY3`), **1× webcam** (`USB Live camera`), and `Push Frame Stream`.
- **4-Point Homography Calibration (`POST /sessions/{id}/calibrate`):** Verified perspective mapping to a `300 × 200 mm` physical plane with `2.25e-14` reprojection RMSE.
- **Query Cascade & Visual Memory Latencies (Release):**
  - Static cached scene read (`T0Classical`): **`1.25 ms`**
  - Cold Tier 1 ROI discovery + `VisualMemory` patch store (`T1Onnx`): **`3.01 ms`**
  - Warm `T0Memory` `32×32` NCC fast-path lookup (`Confidence: 100.0%`, `ncc=1.000`, `margin=1.000`, zero Tier 1/2 calls): **`~18–21 ms`** end-to-end HTTP round-trip (including JPEG/frame diffing + proposal scan).
- **Visual HUD (`http://127.0.0.1:48721`):** Verified 0 JS console errors, clean single bounding boxes + green `SafePoint` crosshairs on `CHROME` (`87%`), `SAVE` (`100%` `T0 MEMORY`), `CANCEL` (`88%`), and `SETTINGS` (`89%`), plus live SSE diff events.

---

## 3. Quick Commands Reference

```powershell
# Run the server (already running right now on http://127.0.0.1:48721)
.\target\release\sight-server.exe

# Optional: enable Ollama Tier 2 VLM escalation
$env:SIGHT_VLM_ENDPOINT = "http://127.0.0.1:11434/v1/chat/completions"
$env:SIGHT_VLM_MODEL = "qwen2.5vl:3b"
.\target\release\sight-server.exe

# Run all tests & ESP32 no_std check
& "$env:USERPROFILE\.cargo\bin\cargo.exe" test --workspace
& "$env:USERPROFILE\.cargo\bin\cargo.exe" check -p sight-core --no-default-features
```
