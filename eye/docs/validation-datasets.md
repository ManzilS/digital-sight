# Validation Datasets for AgentDigitalSight

This document catalogs public labeled datasets suited for validating **AgentDigitalSight** (`sight-core`, `sight-tier1`, `sight-tier2`, and the `bench` / `bench_seq` harnesses) across four evaluation categories, along with known label-quality pitfalls and a recommended three-tier validation protocol.

---

## Target Harness Schemas (`bench` & `bench_seq`)

All single-frame datasets imported for `bench` must match [`eye/bench/labels.json`](../bench/labels.json) (see [`eye/bench/README.md`](../bench/README.md) and [`LabelFile` / `LabelCase`](../crates/sight-server/src/bin/bench.rs)):

```json
{
  "version": 1,
  "notes": "...",
  "images": {
    "example.png": [1920, 1080]
  },
  "cases": [
    {
      "id": "ssv2-0001",
      "image": "example.png",
      "target": "Close",
      "role_hint": "Icon",
      "box": [1880, 8, 24, 24],
      "difficulty": "medium",
      "tags": ["screenspot-v2", "desktop", "icon"]
    }
  ]
}
```

- `box`: **`[x, y, width, height]` in display pixels** (full resolution, EXIF rotation applied).
- `role_hint`: Optional `ElementRole` variant (`Button`, `Icon`, `TextBox`, `Toggle`, `Checkbox`, `Radio`, `Dropdown`, `Slider`, `TextLabel`, `Container`, `Unknown`) or `null`.
- Scoring: a query is a **hit** when the engine's top candidate `safe_point` (or box center) falls inside `box`.

Multi-frame datasets map to [`eye/bench/sequences.json`](../bench/sequences.json):
- `{ "version": 1, "viewport": [w, h], "sequences": [{ "name", "description", "frames": [{ "image", "step", "cases": [{ "id", "target", "box", "difficulty", "tags" }] }] }] }`.

---

## 1. Single-Frame Desktop / Web / Mobile UI Grounding (Direct Fit for `bench`)

| Dataset | Repo / URL | License | Splits & Size | Resolution Profile | Ground-Truth Schema |
|---|---|---|---|---|---|
| **ScreenSpot** | HF: `rootsautomation/ScreenSpot` (or `bevaya/ScreenSpot`) / GH: `njucckevin/SeeClick` | Apache-2.0 | 610 screenshots, ~1,272 instructions (mobile, desktop, web) | Mobile ~1080p, Web/Desktop ~1440p–1920p | `[x, y, w, h]` in pixels (some mirrors convert to `[x1, y1, x2, y2]` or normalized `[0, 1]`); `data_type` (`text` / `icon`), `data_source` |
| **ScreenSpot-v2** | HF: `OS-Copilot/screenspot-v2` / GH: `OS-Copilot/OS-Atlas` | Apache-2.0 | 1,581 samples across mobile, desktop, web | Mixed mobile + desktop (1080p–2K) | Normalized `[x, y, w, h]` in `[0, 1]` (or `[x1, y1, x2, y2]` in derived exports); cleaned boxes & instructions |
| **ScreenSpot-Pro** | HF: `likaixin/ScreenSpot-Pro` / GH: `likaixin2000/ScreenSpot-Pro-GUI-Grounding` | MIT | 1,581 tasks across 23 professional desktop apps (5 categories: Dev, Creative, CAD, Scientific, Office) | High-DPI desktop (2560×1440 up to 3840×2160 / 4K) | Pixel `[x1, y1, x2, y2]` in native resolution (Voxel51 mirror uses normalized `[x, y, w, h]` in `[0, 1]`); `ui_type` / `label` (`text` / `icon`), `application`, `platform` |
| **WaveUI-25k** | HF: `agentsea/wave-ui-25k` | Composite / Inherited (MIT, CC-BY, AGPL-3.0 depending on source) | ~25,000 labeled UI elements (curated from WebUI, Roboflow Website Screenshots, GroundUI-18k, etc.) | Mixed web & desktop screenshots | Parquet with `image`, `instruction`/`text`/`caption`, `bbox` (varies by subset: normalized `[0, 1]`/`[0, 1000]` or pixel `[x1, y1, x2, y2]`) |
| **ShowUI-desktop** | HF: `showlab/ShowUI-desktop` / GH: `showlab/ShowUI` | Derived from OmniACT (research/eval) | Desktop grounding subset derived from OmniACT + GPT-4o recaptioning | Desktop (1080p–1440p) | Normalized `[x1, y1, x2, y2]` or point `[x, y]` in `[0, 1]` |
| **ShowUI-web** | HF: `showlab/ShowUI-web` / GH: `showlab/ShowUI` | Apache-2.0 | Web grounding subset | Web viewports (~1280×720 to 1920×1080) | Normalized `[x1, y1, x2, y2]` / point `[x, y]` in `[0, 1]` |
| **UI-Vision** | HF: `ServiceNow/ui-vision` | Open research / check HF card | ~1.46k rows across 83 desktop applications (Element Grounding, Layout Grounding, Action Prediction) | Desktop (1080p–4K) | `[x1, y1, x2, y2]` (pixel or normalized depending on split) + interaction targets |
| **OmniACT** | HF: `Writer/omniact` | Research / Evaluation | 9.8k+ desktop & web task-action pairs across macOS, Linux, Windows, Web | Desktop & Web (1080p+) | Action scripts + target coordinates / bounding boxes `[x1, y1, x2, y2]` |

### Known Pitfalls & Label Quality Notes
- **ScreenSpot v1 vs. v2**: ScreenSpot v1 contains misaligned boxes, ambiguous instructions, and cropped-off targets (~10–15% of desktop/icon samples). **Prefer ScreenSpot-v2** (`OS-Copilot/screenspot-v2`) for baseline grounding regression testing.
- **ScreenSpot-Pro**: Targets occupy a very small fraction of the screen (often 16×16 to 32×32 px on a 3840×2160 canvas). Downscaling the full frame to 1080p or 720p before Tier 1 detection/OCR destroys icon legibility and causes misses; use this dataset specifically to validate tiling, high-DPI scaling, and small-icon recall.
- **WaveUI-25k**: Because it aggregates multiple upstream sources, verify source-level licenses before redistributing subsets, and normalize `bbox` ordering (`[x1, y1, x2, y2]` vs `[x, y, w, h]`) per record.
- **ShowUI / OmniACT**: Some OmniACT/ShowUI annotations provide a single click point `[x, y]` rather than a full box; point-only records cannot be scored with `bench`'s inside-box hit check unless expanded to a small tolerance box (not recommended for strict grounding).

---

## 2. Icon & Widget Classification / Detection (`sight-core` Icons + `sight-tier1`)

| Dataset | Repo / URL | License | Splits & Size | Resolution Profile | Ground-Truth Schema |
|---|---|---|---|---|---|
| **Rico / RicoSCA** | GH: `google-research/google-research` / HF: `Voxel51/rico`, `bevaya/RICO-SCA` | CC-BY-4.0 / Apache-2.0 (code) | Rico: ~66k–72k Android screens; RicoSCA: cleaned screen-context-action subset | Mobile portrait (typically 1440×2560 scaled / 1080×1920) | Android view hierarchy JSON with pixel `[x1, y1, x2, y2]` bounds + `class` / `clickable` / `content-desc` |
| **Widget Captioning** | GH: `google-research-datasets/widget-caption` / HF: `bevaya/RICO-WidgetCaptioning` | CC-BY-4.0 | ~162k widget captions across ~61k Rico screens | Mobile portrait (Rico) | Node IDs linked to Rico view hierarchy `[x1, y1, x2, y2]` + natural language widget captions |
| **Enrico** | GH: `luileito/enrico` | CC-BY-4.0 / Research | 1,460 mobile UI screens across 20 design topics | Mobile portrait (Rico subset) | Screen-level topic labels + Rico view hierarchy boxes |
| **Clay** | GH: `google-research-datasets/clay` | Apache-2.0 | Cleaned subset of Rico (~59k screens) with human-verified UI object types | Mobile portrait (Rico) | `[x1, y1, x2, y2]` boxes + 24 semantic UI types (`BUTTON`, `IMAGE`, `CHECKBOX`, `TEXT_INPUT`, `ICON`, etc.) |
| **WebUI** | GH: `jsuarez5341/webui` (Wu et al., CHI 2023) | Research / Open | WebUI-7k (7k) / WebUI-70k (70k) / WebUI-400k crawled web pages | Desktop & mobile web viewports | DOM accessibility tree + rendered `[x, y, w, h]` / `[x1, y1, x2, y2]` element boxes and roles |
| **OmniParser IconSet / Detectors** | GH: `microsoft/OmniParser` / HF: `microsoft/OmniParser`, `microsoft/OmniParser-v2.0` | MIT (code) / check model weights | Curated web interactable region & icon-captioning datasets + YOLO/Florence-2 weights | Web & desktop screenshots | `[x1, y1, x2, y2]` interactable region boxes + functional icon descriptions |

### Known Pitfalls & Label Quality Notes
- **Raw Rico**: View hierarchies frequently contain invisible, off-screen, or overlapping container bounds that do not match rendered pixels. **Use Clay** for clean semantic widget-type classification (`Button`, `Checkbox`, `TextBox`, `Icon`), and **Widget Captioning** for icon-to-text semantic matching.
- **WebUI**: Dynamic/lazy-loaded web pages occasionally have slight scroll-offset drift between DOM boxes and screenshots; filter out zero-area or out-of-viewport boxes.

---

## 3. Multi-Frame / Sequential Stateful UI Trajectories (Fit for `bench_seq`)

| Dataset | Repo / URL | License | Splits & Size | Resolution Profile | Ground-Truth Schema |
|---|---|---|---|---|---|
| **Multimodal-Mind2Web** | HF: `osunlp/Multimodal-Mind2Web` / GH: `OSU-NLP-Group/Mind2Web` | Open RAIL-M (`openrail`) | `train`: 7,775 actions (1,009 tasks); `test_task`: 1,339 (177 tasks); `test_website`: 1,019 (142 tasks); `test_domain`: 4,060 (694 tasks) | Full-page & viewport web screenshots | Paired HTML DOM + screenshot + target element `bounding_box_rect` (`x, y, width, height`) + action (`CLICK`, `TYPE`, `SELECT`) |
| **GUIAct** | HF: `yiye2023/GUIAct` / GH: `yiye3/GUICourse` | Apache-2.0 / CC-BY-4.0 | Web-Single, Web-Multi, and Smartphone train/test splits | Web (1080p) & Mobile | Multi-step trajectories with normalized `[x1, y1, x2, y2]` / click points and natural language step instructions |
| **AndroidControl** | GH: `google-research/google-research/tree/master/android_control` / HF: `leosltl/Android-Control` | Apache-2.0 | ~15k episodes across 833 Android apps; splits: `task_unseen`, `app_unseen`, `category_unseen` | Mobile portrait (Android) | Per-step screenshot + accessibility tree + action (`click`, `scroll`, `type`) + target `(x, y)` / element bounds |
| **AITW (Android in the Wild)** | GH: `google-research/google-research/tree/master/android_in_the_wild` / HF: `leosltl/Android-in-the-Wild` | CC-BY-4.0 | ~715k episodes across 5 subsets (`general`, `google_apps`, `install`, `single`, `web_shopping`) | Mobile portrait (Android) | TFRecords with per-step screenshots, dual-point gestures (`touch_yx`, `lift_yx` normalized `[0, 1]`), and UI element annotations |

### Known Pitfalls & Label Quality Notes
- **Multimodal-Mind2Web**: Many screenshots are full-page tall captures rather than fixed-viewport frames; `bench_seq` assumes a fixed `viewport` (`[1440, 900]`), so crop or filter to above-the-fold targets when adapting to `sequences.json`.
- **AITW**: Contains noisy crowd-sourced touch coordinates and lacks tight bounding boxes for many steps; **AndroidControl** is cleaner and provides accessibility-tree element bounds alongside actions.

---

## 4. Live End-to-End Agent Execution + Physical Camera-to-Screen Validation

### 4a. Live OS Agent Benchmarks
| Benchmark | Repo / URL | License | Scope & Size | Notes for AgentDigitalSight |
|---|---|---|---|---|
| **OSWorld** | GH: `xlang-ai/OSWorld` | Apache-2.0 | 369+ open-ended real-OS tasks (Ubuntu, Chrome, LibreOffice, GIMP, VS Code, etc.) | Evaluates end-to-end task completion inside VMware/Docker/QEMU; ideal for testing `sight-server` + `hand` closed-loop execution |
| **WindowsAgentArena (WAA)** | GH: `microsoft/WindowsAgentArena` | MIT | 150+ native Windows desktop tasks (Edge, Settings, File Explorer, Office, VS Code) | Directly targets Windows desktop UX where `sight-server` DirectML GPU acceleration runs |

### 4b. Physical Camera-to-Screen / Recapture / Perspective OCR Datasets (Phase 2)
| Dataset | Source / URL | License | Scope & Size | Relevance to Phase 2 Homography + OCR |
|---|---|---|---|---|
| **MIDV-500** | `docsaid.org` / arXiv:1807.05786 | CC-BY-SA-4.0 / Research | 500 video clips (15,000+ frames) of 50 ID document types | Rigid planar homography ground truth (4 corner points) + OCR text fields under hand-held camera motion & lighting |
| **MIDV-2020** | `univ-lr.fr` / arXiv:2107.00396 | CC-BY-SA-4.0 / Research | 1,000 video clips + 2,000 scans + photos of 1,000 mock documents | Larger-scale perspective-warped OCR & corner-detection validation |
| **DLC-2021** | Document Liveness Challenge (MIDV extension) | Research | Video clips including **screen-recapture** (camera pointing at LCD/OLED monitor) | Directly tests **moiré interference**, glare, and screen-bezel perspective distortion for Phase 2 camera-to-screen pipelines |
| **Doc3D** | `github.com/cvlab-stonybrook/Doc3D-dataset` | Research | 100k synthetic 3D-warped document images | Non-linear surface curvature & perspective unwarping benchmarks |
| **FHDMi / LCDMoire / RawVDemoiré** | IEEE TIP / CVPR / NTIRE challenges | Research | Paired clean-screen vs. camera-captured moiré frames | Evaluates OCR and detector resilience to high-frequency RGB subpixel aliasing on photographed monitors |

---

## 5. Recommended Tiered Validation Protocol

### Tier A — Fast CI & Regression Slice (~200 cases)
- **Goal**: Catch regressions in Tier 0/Tier 1 grounding (`found_ok`, `WRONG_found`, `p50/p95` latency) in under 2 minutes on GPU.
- **Source**: Stratified sample of 200 cases from **ScreenSpot-v2** (covering desktop, web, mobile; `text` and `icon`) + optional 100-case slice from **WaveUI-25k**.
- **Command**:
  ```powershell
  python eye/tools/import_dataset.py `
    --input path/to/screenspot_v2.json `
    --images-dir path/to/screenspot_v2/images `
    --name ssv2_ci200 `
    --limit 200 --seed 42
  cargo run --release -p sight-server --bin bench -- `
    --labels eye/bench/labels_ssv2_ci200.json `
    --images eye/test-set
  ```

### Tier B — High-DPI Professional Desktop Slice (ScreenSpot-Pro)
- **Goal**: Stress-test small-target recall, dense toolbars, and high-resolution frame handling (2K–4K) across Creative, CAD, Dev, Scientific, and Office apps.
- **Source**: **ScreenSpot-Pro** (`likaixin/ScreenSpot-Pro`, full 1,581 cases or `--limit 300 --difficulty hard`).
- **Command**:
  ```powershell
  python eye/tools/import_dataset.py `
    --input path/to/screenspot_pro.json `
    --images-dir path/to/screenspot_pro/images `
    --name sspro `
    --limit 300 --seed 42
  cargo run --release -p sight-server --bin bench -- `
    --labels eye/bench/labels_sspro.json `
    --images eye/test-set
  ```

### Tier C — Stateful Trajectories, Live OS & Physical Camera Validation
1. **Incremental / Warm-State (`bench_seq`)**: Adapt multi-step trajectories from **Multimodal-Mind2Web** (viewport-cropped) and **AndroidControl** into `sequences.json` to verify tile-diff caching (`incremental vs full` agreement = 100%).
2. **Closed-Loop OS Agents**: Run `sight-server` + `hand` against **WindowsAgentArena** (native Windows) and **OSWorld** (cross-platform) to measure end-to-end task success rate.
3. **Phase 2 Physical Camera-to-Screen**: Validate perspective rectification (homography corner estimation) and OCR under moiré/glare using **DLC-2021** (screen-recaptured clips) and **MIDV-2020** before testing on live hardware camera feeds.
