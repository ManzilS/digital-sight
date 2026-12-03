# Icon Recognition Architecture: From Lazy Detection to Micro-Embeddings

**Status:** Architecture Decision Record (ADR) — Shipped v2.1 Fast Stack + Long-Term Embedded Blueprint  
**Snapshot:** 29 November 2026

---

## 1. The Problem: Unlabeled Icons & the Case for Lazy Resolution

Modern GUI perception splits cleanly into **localization** (*where are the interactive controls?*) and **semantic labeling** (*what does each control mean?*). In AgentDigitalSight v2's Tier 1 neural pipeline:

1. **OmniParser v2.0 (`models/ui_yolov8n.onnx`)** is a single-class (`0: "icon"`) detector. On a dense `2340×1080` desktop screenshot, SAHI multi-tile inference reliably localizes `160–200+` toolbar buttons, browser favicons, window caption controls, sidebar glyphs, and taskbar shortcuts—but outputs **only bounding boxes and confidence scores**, with zero semantic class names.
2. **PP-OCRv4 (`models/ppocr_det.onnx` + `models/ppocr_rec.onnx`)** reads visible text labels and fuses them onto enclosing buttons or adjacent desktop/mobile icons. However, **pure-glyph icons**—such as `Minimize` (`-`), `Maximize` (`□`), `Close` (`×`), `Back` (`←`), `Refresh` (`↻`), `Settings` (`⚙`), `Share`, `More` (`⋮`/`⋯`), unlabelled favicons, and custom SaaS web icons—contain no text for OCR to read.

### Why Eager Icon Captioning Fails in Practice

OmniParser's reference Python pipeline pairs YOLO detection with a heavy vision-language captioner (Florence-2 / BLIP-2) that crops and captions **every detected icon upfront**. In a real-time agent perception engine, eager captioning is the wrong default:

- **Massive wasted compute:** A desktop screen often contains `100–180` icons, yet an agent step typically targets **one** control (e.g., `"Settings"` or `"Minimize"`). Running a generative VLM decoder across 150 icon crops on every `/observe` burns seconds of GPU time to describe 149 controls nobody asked about.
- **Context loss on tight crops:** A `16×16` or `24×24` pixel crop of `-` or `×` stripped of its window-frame position looks identical to a minus button, bullet dash, or clear-input icon.
- **Edge & microcontroller impossibility:** Multi-hundred-megabyte generative captioners cannot run inside an ESP32-S3 (`512 KB` SRAM, `8–16 MB` PSRAM, `8–16 MB` Flash).

### The Lazy `/observe` → On-Demand `/query` Principle

Instead of eagerly captioning every unknown glyph on every frame, AgentDigitalSight separates cheap structural awareness from targeted semantic resolution:

```text
GET /sessions/{id}/observe
  ├─ Runs Tier 0 Diff + Tier 1 ONNX Detector + PP-OCRv4 + ultra-cheap Layer 1 glyph rules
  ├─ Returns all UiElement boxes (labeled controls + unlabeled ElementRole::Icon boxes)
  └─ Reports explicit `unknown_icon_count` so planner & HUD know unlabeled icons exist (0 VLM calls)

POST /sessions/{id}/query  {"target": "Settings", "max_tier": 2}
  ├─ 1. Check Session VisualMemory (`T0Memory`, <1 ms) + Persistent Icon Memory (`icon_memory.json`)
  ├─ 2. Check already-labeled Tier 1 OCR / Layer 1 `icons.rs` candidates
  └─ 3. ONLY if unresolved: escalate candidate icon boxes to Tier 2 Set-of-Marks VLM (with full context),
        cache the resolved 32×32 visual patch into Persistent Icon Memory, and never pay VLM cost again!
```

This keeps `/observe` fast and deterministic, avoids hallucinating labels on decorative glyphs, surfaces explicit coverage (`unknown_icon_count`), and restricts expensive disambiguation to the exact moment an agent actually asks for an unlabeled icon.

---

## 2. All 6 Paths Explored

We evaluated six concrete technical approaches across both **PC (x86_64 + GPU)** and **Embedded Edge (ESP32-S3 `no_std`)** constraints.

### Path 1: Hand-Coded `16×16` Polarity-Invariant Templates + Spatial Priors (`icons.rs`)

Normalize each unlabeled icon box into a `16×16` contrast-invariant binary/ternary ink grid (auto-detecting light-on-dark vs. dark-on-light polarity), check geometric invariants (aspect ratio, ink density, symmetry, stroke distribution), match against embedded bitmasks for ~20 universal OS/browser glyphs (`Close`, `Maximize`, `Minimize`, `Back`, `Forward`, `Up`, `Refresh`, `Search`, `Home`, `Menu`, `More`, `Settings`, `Share`, `Volume`, `Add`), and apply guarded screen-region priors (e.g., top-right window caption cluster, browser nav bar) while excluding high-collision zones (OS taskbar, mobile status bar).

- **Upsides:** `0 KB` external weights, `<0.2 ms` for 100 icons, 100% deterministic, compiles under `#![no_std]` on ESP32 today, zero training pipeline required.
- **Downsides:** Covers only ~15–25 canonical geometric glyphs; brittle on stylized, skeuomorphic, multicolor brand, or domain-specific web icons (e.g., Discord, Slack, Jira, shopping cart variants, custom SVG illustrations); requires careful guards against false positives on thin borders or status indicators.

### Path 2: Runtime Raster → SVG Vectorization (`Potrace` / `VTracer`)

Trace rasterized `16×16`–`48×48` screen crops into Bézier curves/polygons at runtime (`Potrace` / `VTracer`) and match path descriptors against an SVG icon database.

- **Upsides:** Appealing in theory because most UI icons originate from vector SVG design systems; resolution-independent math once clean contours exist.
- **Downsides (Why Runtime Tracing Breaks):**
  1. **Anti-aliasing & subpixel hinting destroy contour topology:** At `16–24 px`, a gear (`⚙`) or magnifying glass has 1–2 px strokes blended with background colors via alpha anti-aliasing or ClearType subpixel rendering. Thresholding merges adjacent teeth into a blob or fractures thin strokes into disconnected islands.
  2. **Camera noise, blur, glare & JPEG blockiness:** On webcam/HDMI or phone-camera captures (`Camera_hard.jpg`), sensor noise, perspective keystone, and `8×8` DCT artifacts cause `Potrace`/`VTracer` to emit chaotic jagged splines that bear no resemblance to the clean source SVG.
  3. **SVG structural non-uniqueness:** Even two visually identical icons in SVG form can have completely different path topologies—one drawn with `<line stroke-width="2">`, another as a filled compound `<path>` with winding holes, another split across 4 `<circle>` primitives. Graph/path matching across arbitrary Bézier decompositions is slower and *less* accurate than comparing `32×32` spatial intensity/gradient features directly.
- **Key Takeaway:** Runtime raster-to-SVG vectorization is a dead end for perception—**but open SVG icon repositories are a goldmine offline** as an infinite, perfectly labeled synthetic generator for training neural models (Paths 3 & 4).

### Path 3: Tiny Closed-Set `32×32` INT8 CNN (`150–300` Fixed Classes)

Render open SVG icon packs into `32×32` augmented crops offline and train a compact depthwise-separable INT8 classifier outputting logits over a fixed taxonomy of `150–300` common UI icon classes (`trash`, `edit`, `download`, `upload`, `filter`, `cart`, `bell`, `user`, `lock`, `copy`, `play`, etc.).

- **Upsides:** Very small footprint (`~150–250 KB` INT8 weights + `<40 KB` arena RAM); fast on PC (`<1 ms` CPU/GPU) and practical on ESP32-S3 (`~4–12 ms` per icon via `ESP-DL` PIE SIMD, i.e. `~60–180 ms` for 15 icons, or **`~15–40 ms` total** when gated by spatial/query early-exit); vastly higher recall and style invariance than hand-coded templates.
- **Downsides:** **Closed vocabulary**—any icon outside the `150–300` baked classes (e.g., `"fork repository"`, `"plane mode"`, `" YouTube Studio"`, or a brand logo) cannot be represented without adding classes and retraining the classification head; fixed softmax outputs over-confident scores on out-of-distribution icons unless paired with an explicit background/rejection head.

### Path 4: Distilled Micro-Embedding CNN (`32×32` INT8 → `64-dim` CLIP-Aligned Vector) ⭐

Distill a large vision-language teacher (`MobileCLIP` / `SigLIP`) into a tiny `32×32` INT8 student CNN (`~300–500 KB`) that maps any icon crop directly onto a **64-dimensional L2-normalized semantic embedding vector** aligned with CLIP text space. Ship a precomputed **`32 KB` quantized concept dictionary** (`500 concepts × 64 int8 bytes`) on chip—requiring **zero on-device text encoder**!

- **Upsides:**
  - **Open-vocabulary semantics at microcontroller scale:** Matches 500+ built-in UI concepts on ESP32 via a `64-byte` dot product (`<20 µs` for all 500 concepts!), *and* supports arbitrary new natural-language queries from a host/planner by sending a single `64-byte` query vector over serial/Wi-Fi without flashing new firmware!
  - **Synonym & zero-shot generalization:** Because the 64-dim space is distilled from CLIP/SigLIP, visually similar metaphors (e.g., `"trash can"` / `"delete"` / `"remove"`, or unseen icon styles) land in the same angular neighborhood.
  - **Direct VisualMemory unification:** The same 64-dim semantic embedding complements `VisualMemory`'s pixel NCC patch descriptor, enabling style-invariant icon recall across light/dark themes.
- **Downsides:** Requires an offline synthetic SVG + real-UI distillation pipeline (`1–2` days of data generation + PyTorch QAT training + INT8 export) before shipping weights; 64-dim capacity cannot memorize thousands of obscure brand logos by name (best paired with OCR/Persistent Memory for brand favicons).

### Path 5: Full Open-Vocabulary Vision-Language Encoder (`MobileCLIP-S0` / `SigLIP`)

Run a full pretrained vision-language dual encoder (`MobileCLIP-S0`, `TinyCLIP`, or `SigLIP-B/16`, `~45–80 MB` quantized) locally via ONNX Runtime (`ort` + DirectML).

- **Upsides:** Strong zero-shot open-vocabulary recognition across arbitrary natural-language descriptions, brand logos, and complex visual metaphors right out of the box (`~8–15 ms` batched on PC GPU); zero custom training needed.
- **Downsides:** `45–80 MB` model weights + large intermediate `224×224` activation tensors **exceed ESP32-S3 Flash and PSRAM limits by 5–10×**; adds ~60 MB to repo/distribution size; `224×224` upsampling of `16×16` screen icons wastes FLOPs unless fine-tuned on low-res UI crops.

### Path 6: Set-of-Marks VLM (`sight-tier2` + Ollama) + Persistent On-Disk `VisualMemory`

Keep `/observe` lazy; when `/query` asks for an unknown target, render a padded context crop with numbered `[1]..[16]` Set-of-Marks badges (`sight-tier2`), ask a local VLM (`Ollama` `qwen2.5vl:3b` / `gemma3` / `minicpm-v` or OpenAI-compatible endpoint) to pick the matching mark **with full surrounding toolbar/dialog context**, and persist the winning `32×32` patch into on-disk `models/icon_memory.json` (plus allow 1-click user teaching via `POST /memory/teach`).

- **Upsides:** Highest disambiguation accuracy on novel, ambiguous, or domain-specific web UIs because the VLM sees **neighboring controls and layout context**, not an isolated `16×16` crop; **"learn once, know forever"**—the first query takes `~300–1,200 ms` on VLM, and every future query (even across server restarts!) hits Persistent Icon Memory in **`<1 ms`**; zero ML training pipeline required to ship today.
- **Downsides:** First-miss resolution requires a local Ollama/VLM server (unavailable on standalone offline ESP32 without a host); pixel/color NCC memory is appearance-specific (light-mode vs. dark-mode variants are stored as separate patches).

### Side-by-Side Comparison: ESP32-S3 vs. PC

| Path | Flash / Disk Size | RAM / Arena | PC Latency (15 icons) | ESP32-S3 Latency (15 icons) | Vocabulary | Camera / Glare Robustness | Training Needed |
|---|---|---|---|---|---|---|---|
| **1. `16×16` Templates + Priors (`icons.rs`)** | `~8 KB` code | `<4 KB` | `<0.1 ms` | `~0.5–1.5 ms` | ~20 fixed OS/nav glyphs | Medium (polarity-invariant, blur-sensitive) | None |
| **2. Runtime Raster → SVG (`Potrace`/`VTracer`)** | `~80 KB` code + SVG DB | `~256 KB+` | `~15–50 ms` | `~300–900 ms` | Fragile even on known SVGs | **Poor** (breaks on AA, blur, JPEG) | None (broken at runtime) |
| **3. Closed-Set `32×32` INT8 CNN** | `~150–250 KB` | `~40 KB` | `<1 ms` | `~60–180 ms` (`~15–40 ms` early-exit) | 150–300 fixed classes | **High** (trained w/ blur/glare augs) | Offline SVG CNN training |
| **4. Distilled Micro-Embedding CNN (`64-dim`) ⭐** | `~300–500 KB` + `32 KB` dict | `~64 KB` | `<1.5 ms` | `~90–220 ms` (`~20–50 ms` ROI/early-exit) | **500+ on-chip + infinite via 64B host vec** | **High** (aug-trained + spatial cond.) | Offline CLIP-to-INT8 distillation |
| **5. Full Open-Vocab CLIP (`MobileCLIP-S0`)** | `~45–80 MB` | `~120 MB+` | `~8–15 ms` (GPU) | **Impossible** (exceeds PSRAM/Flash) | Open vocabulary | High | None (pretrained) |
| **6. Set-of-Marks VLM + Persistent `VisualMemory`** | `0 KB` core + JSON cache | `<128 KB` cache | **Hit: `<1 ms`** / Miss: `~0.3–1.2 s` | Cache hit `<2 ms`; VLM requires host | **Open vocabulary + layout context** | **Very High** (VLM + learned patch) | None (ships immediately) |

---

## 3. What We Shipped First (Fastest Path to Launch)

To deliver maximum real-world accuracy **immediately** with zero dataset/training lag—while preserving forward compatibility with ESP32—we shipped a **four-layer hybrid stack** combining **Lazy Observation + Path 1 + Path 6**:

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│ 1. Lazy Observation (`GET /sessions/{id}/observe` + Live HUD)                │
│    • OmniParser v2 localizes all icons; PP-OCRv4 labels text-bearing items   │
│    • Layer 1 `icons.rs` (`no_std`) labels high-confidence OS/browser glyphs  │
│    • Remaining icons stay `ElementRole::Icon, label: None`                   │
│    • Response & HUD footer report `unknown_icon_count` (0 wasted VLM calls)  │
└──────────────────────────────────────┬───────────────────────────────────────┘
                                       │ Agent or user asks for a target (`POST /query`)
                                       ▼
┌──────────────────────────────────────────────────────────────────────────────┐
│ 2. Dual-Tier Visual Memory (`T0Memory` Session + `models/icon_memory.json`)  │
│    • Session `VisualMemory` resolves same-screen repeats in <1 ms            │
│      (auto-cleared on `Push` test-image switch to prevent cross-screen leak) │
│    • Persistent on-disk `icon_memory.json` matches learned icons across      │
│      restarts & screens under strict guards (`NCC >= 0.90 && color >= 0.88`) │
└──────────────────────────────────────┬───────────────────────────────────────┘
                                       │ Cache miss & Tier 1 still ambiguous/unlabeled
                                       ▼
┌──────────────────────────────────────────────────────────────────────────────┐
│ 3. Auto-Detected Ollama Tier 2 Set-of-Marks + 1-Click HUD Teaching           │
│    • Startup 500 ms probe of `127.0.0.1:11434/api/tags` auto-enables local   │
│      Ollama vision models (`qwen2.5vl`, `llava`, `minicpm-v`, `gemma3`, etc.)│
│    • `sight-tier2` renders [1]..[16] Set-of-Marks context crop → VLM Ground  │
│    • Resolved icon (or 1-click HUD Hover Inspector `POST /memory/teach`)     │
│      saves directly to `models/icon_memory.json` → <1 ms forever after!      │
└──────────────────────────────────────────────────────────────────────────────┘
```

### Why This Was the Right First Release

1. **Zero training bottleneck:** Works today on real `2560×1080` dark-mode desktops, mobile screenshots, and `50 MP` angled camera photos (`40/40` benchmark queries passing).
2. **Surgical precision fixes in Layer 1 (`icons.rs` & `fallback.rs`):**
   - Aspect-aware ink-density threshold (`>= 0.010` when `ink_aspect >= 2.5`) accurately captures `1 px`-thin horizontal `Minimize` (`-`) dashes without admitting blank noise boxes.
   - Taskbar (`y > 0.90 * H`) and mobile status-bar (`y < 0.04 * H`) exclusion zones prevent app icons and signal bars from receiving false navigation priors.
   - Resolution-proportional max icon dimension (`(max(W, H) * 0.12).clamp(120.0, 320.0)`) ensures large kiosk/tablet icons on high-res camera photos (`Camera_hard.jpg`) are classified alongside `16 px` desktop icons.
3. **Human + VLM flywheel:** Every Tier 2 VLM resolution and every 1-click `"Teach Icon Name"` action in the HUD Hover Inspector permanently enriches `models/icon_memory.json` via `VisualMemory::export_entries` / `import_entries` (`no_std`-compatible serde structs).
4. **Identical API contract for embedded migration:** External agents already interact through `/observe` (`unknown_icon_count`) and `/query`. Dropping in Path #4 later upgrades recall transparently without breaking a single API route or `sight-core` type.

---

## 4. Best Long-Term Option & Implementation Blueprint: Path #4 (Distilled Micro-Embedding CNN)

For universal open-web icon understanding across **both PC and standalone ESP32-S3**, **Path #4 (Distilled `32×32` INT8 Micro-Embedding CNN + `32 KB` Concept Dictionary)** is the clear architectural winner. It combines the tiny footprint of a microcontroller CNN with the open-vocabulary generalization of CLIP—eliminating the on-device text encoder completely.

### Step-by-Step Implementation Blueprint

#### Step A: Synthetic Multi-Domain SVG Data Engine (`tools/icon-distill/render_dataset.py`)
1. **Curate open-licensed SVG sources (`15,000+` unique icons):**
   - General UI packs: **Lucide**, **Material Symbols** (outlined/rounded/sharp, weights `200–700`), **Heroicons**, **Tabler Icons**, **Phosphor**, **Fluent UI System Icons**, **Codicons**.
   - Brand & app glyphs: **SimpleIcons** (browser, devtool, SaaS, media logos).
2. **Attach rich natural-language synsets per icon:** Combine filename slugs, official icon tags/aliases (e.g., `trash-2` → `["trash", "delete", "remove", "bin", "discard"]`), and UI role metadata.
3. **Render domain-randomized `32×32` training crops (`20–40` variants per SVG = `~400k` crops):**
   - **UI styling:** Rasterize at `12, 16, 20, 24, 32, 48 px` before resampling to `32×32`; vary foreground/background contrast, dark/light/tinted themes, button borders, circular pills, notification dots, disabled alpha (`0.35–1.0`), and `±3 px` detector bounding-box jitter.
   - **Physical camera domain:** Apply random 4-point homography tilt (`±18°`), LCD pixel-grid/subpixel overlays, Gaussian & directional motion blur, Poisson-Gaussian sensor noise, specular glare gradients, white-balance shifts, and JPEG quality (`45–95`) compression.

#### Step B: Teacher Embedding Precomputation & `64-dim` Subspace Compression
1. Run **`SigLIP-B/16`** or **`MobileCLIP-S0`** offline once over:
   - Clean high-res (`224×224`) icon renders ($v_i^{\text{clean}} \in \mathbb{R}^D$), and
   - Canonical text prompts (`"a UI icon for {concept}"`, `"button icon: {alias}"`, $t_c \in \mathbb{R}^D$).
2. Fit a **joint whitening + orthogonal projection matrix** $P \in \mathbb{R}^{64 \times D}$ (refined jointly during student training) that compresses $D \in \{512, 768\} \to 64$ dimensions with L2 normalization ($\|\hat{z}\|_2 = 1$), verifying that top-1 recall over a 1,000-concept validation set remains `>97%` of full $D$-dim teacher recall.

#### Step C: Student Network Architecture (`~300 KB` INT8) & Distillation Loss
1. **Inputs:**
   - `32×32×3` RGB uint8 crop normalized to `int8` `[-128, 127]`.
   - **4-scalar spatial context vector** `(cx / W, cy / H, w / W, h / H)` concatenated right after Global Average Pooling so the network can disambiguate identical shapes by screen location (e.g., top-right `×` = `Close Window` vs. inside-textbox `×` = `Clear Input`) while still working at `(0.5, 0.5, 0.05, 0.05)` when unconditioned.
2. **Backbone (`MicroIconNet-64`):**
   - Stem: `Conv3×3(3 → 24, stride=1)` + `BN` + `ReLU6` (`32×32×24`)
   - Stage 1: `DWConv3×3 + PWConv(24 → 32, stride=2)` (`16×16×32`)
   - Stage 2: `2 × InvertedResidual(32 → 64, expand=2, stride=2)` (`8×8×64`)
   - Stage 3: `2 × InvertedResidual(64 → 128, expand=2, stride=2)` (`4×4×128`)
   - Head: `PWConv(128 → 192)` → `GlobalAvgPool` (`192`) → concat `4` spatial scalars (`196`) → `Linear(196 → 64)` → `L2Normalize`.
   - **Total parameters:** `~285k` params = **`~290 KB` symmetric per-channel INT8 weights**, peak activation arena **`<48 KB` SRAM** (ping-pong two-buffer schedule).
3. **Training Objective (Quantization-Aware Training from Epoch 5):**
   $$\mathcal{L} = \underbrace{1 - \langle z_{\text{student}}, z_{\text{teacher}}^{\text{img}} \rangle}_{\text{Cosine Image Distillation}} + \lambda_1 \underbrace{\mathcal{L}_{\text{InfoNCE}}(z_{\text{student}}, z_{\text{teacher}}^{\text{text}}, \tau=0.07)}_{\text{Cross-Modal Text Alignment}} + \lambda_2 \underbrace{\mathcal{L}_{\text{margin}}(z_{\text{student}}, z_{\text{hard-neg}})}_{\text{Geometric Hard-Negative Separation}}$$
   Explicitly mine geometric confusers (`Minimize -` vs `Remove`, `Close ×` vs `Add +`, `Back ←` vs `Undo ↶`, `ChevronDown` vs `Download`) into every mini-batch.

#### Step D: `32 KB` Quantized Concept Dictionary & Dynamic Host Query Streaming
1. Quantize each L2-normalized `64-dim` `f32` embedding to symmetric `i8` (`q_k = round(127.0 * z_k)`).
2. Export `models/icon_concepts_500.bin`:
   - `500` canonical UI concepts × `64` `i8` bytes = **`32,000 bytes` (`31.25 KB`)** + `~6 KB` compact UTF-8 concept label table.
   - Scoring one icon against all 500 concepts is a single `500 × 64` `i8` dot-product loop (`32,000` MACs): **`<1 µs` on x86_64 AVX2** and **`<20 µs` on ESP32-S3 PIE 128-bit SIMD**.
3. **Open-vocabulary extension on ESP32 without reflashing:** When a host planner queries a novel phrase (e.g., `"deploy rocket"` or `"kubernetes pod"`), the host computes the 64-byte `i8` text embedding once and includes those `64 bytes` in `QueryRequest`—giving a `$4` microcontroller open-vocabulary icon search!

#### Step E: Drop-In `#![no_std]` Integration in `crates/sight-core`
1. Add `crates/sight-core/src/micro_embed.rs` (`#![no_std]` + `alloc`):
   - Zero-dependency pure-Rust INT8 `conv2d` / `dwconv2d` / `linear` evaluator (`<400` lines of Rust), with optional `#[cfg(target_arch = "xtensa")]` `ESP-DL` SIMD acceleration on ESP32-S3 and `ort` / AVX2 acceleration on PC.
2. **Unified Runtime Cascade:**
   - **Step 0 (`<0.5 ms`):** Check `T0Memory` + `icon_memory.json` (exact learned patches).
   - **Step 1 (`<1.5 ms` PC / `~30 ms` ESP32):** Run `MicroIconNet-64` on candidate icon boxes inside dirty ROIs; match `64-byte` embeddings against the `32 KB` 500-concept dictionary (or streamed `64-byte` query vector). If calibrated cosine score `>= 0.82` and top-1/top-2 margin `>= 0.08`, return `Found` immediately!
   - **Step 2 (PC fallback only, rare `<2%` of queries):** Escalate genuinely ambiguous or novel compound metaphors to `sight-tier2` Set-of-Marks VLM and cache the result in `icon_memory.json`.
