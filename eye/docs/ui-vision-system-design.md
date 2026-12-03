# Proposed vision system for computer-use agents

**Status:** design proposal; an initial observation-only implementation is in progress
**Research snapshot:** 27 November 2026

## Executive decision

Build a **shared, event-driven, hybrid UI-understanding service** that maintains a compact, current representation of each active screen. Do not make every agent send every screenshot to a large vision model.

The service should fuse available evidence—browser/native accessibility structure, DOM where permitted, UI events, OCR, and visual geometry—into a **versioned, sparse scene representation**. A full relation graph is a hypothesis, not a requirement: first compare it against query-scoped candidates and a typed element index, then materialize richer relations only when they measurably help. Answer repeated queries from the latest valid representation and use visual models progressively: lightweight parsing or grounding for candidate detection, then a larger vision-language model only for unresolved interpretation.

The service should explain not only *what pixels or controls are present*, but also:

- which interface is active and which part is in focus;
- what visible items are, their current state, and their relationships;
- which actions appear possible and what evidence supports that inference;
- what changed since the previous observation;
- how sure the system is, what it could not determine, and whether the answer is still current.

The agent remains responsible for task intent and planning. The vision service provides evidence-backed understanding and target references with explicit freshness and uncertainty. A session-owning action executor must validate a target and dispatch the input as one serialized operation where the platform allows it. Pixel-based input cannot be made fully atomic on every remote desktop; when the current target cannot be guaranteed, the executor must reject or require confirmation rather than silently retarget.

## Task completion, recoverability, and first-release scope

The primary product goal is **end-to-end task completion, including successful recovery from recoverable mistakes**. The vision service is not the planner or durable task ledger. It provides accurate, current evidence about the active app, controls, dialogs, errors, visible artifact details, and what changed after an action so the agent can diagnose and choose a correction. The task orchestrator owns the goal/invariants, authored payloads, checkpoints, artifact identity/content, recovery attempts, and completion decision. A wrong low-impact action is not automatically a product failure if the system detects it, the orchestrator has preserved the work, and the agent repairs it within the task's constraints.

Call a mistake **recoverable** only if the original task data is preserved or restorable, the side effect is reversible or compensatable, and the agent can detect and repair it within a bounded recovery budget. Data loss, privacy/security violations, wrong-recipient submissions, overwriting an original without a backup, and other irreversible or high-impact side effects remain hard safety failures. Separate these from recoverable mistakes and measure them independently. Likewise, never report an action or task as successful without evidence appropriate to that claim. Do not optimize the vision layer for a blanket “five nines” action score by making it abstain so often that the agent cannot finish useful work. If a five-nines target is retained, apply it to a precisely defined high-impact safety event or qualified action profile, not to arbitrary UI understanding or all end-to-end tasks.

The first release should **be narrow enough to validate but broad enough to complete a real workflow**:

- Choose one controlled platform profile first (for example, Windows desktop plus a supported browser), with explicit OS, browser, and application versions.
- Use semantic structure when it is reliable, but retain visual interpretation as a useful fallback. Permit low-impact, reversible exploration when it is the best way to learn what a control does; require a fresh observation and outcome check immediately afterward.
- Before risky state changes, the task orchestrator checkpoints relevant task state/artifacts through authorized mechanisms and identifies available undo/recovery options. A checkpoint is usable only with a stable ID, version/digest, completeness marker, and successful read-back; test restore capability for the checkpoint mechanism. If it cannot be verified, do not treat the next destructive action as recoverable. Keep authored content outside an unsaved editor buffer where possible; if it cannot be checkpointed, do not navigate away or close the only copy. After every meaningful action, the vision service exposes the actual UI result, changed region, dialogs/errors, recovery/undo affordances, and mismatch with the expected postcondition; the orchestrator records the checkpoint and recovery trace; the agent decides how to recover.
- Gate irreversible/high-impact actions with independent authorization. If a session is stale, incomplete, unobservable, or outside the supported profile, explain the limitation and stop or request assistance rather than pretending certainty.
- On an unknown action result, reconcile the screen before retrying; never blindly repeat a potentially non-idempotent action. Pin adapter/model/prompt/policy versions and qualify behavior-changing updates.
- Do not assume the desktop profile covers video games. A game menu or turn-based interface may use the visual path after evaluation; continuous real-time gameplay needs its own frame-capture, state-tracking, and keyboard/gamepad controller profile before actions are enabled.

For example, the system should expose that the active application is Notepad and that the save dialog offers `.txt` rather than `.doc`. The agent—not the vision service—can then preserve the unsaved text, open a suitable editor, convert the file, and verify the submitted artifact. A filename, extension field, or “Saved” toast is only UI evidence: it does not prove the bytes are a valid requested document. Where authorized, a separate artifact verifier should read back the file and verify its existence, content/type, and identity; submission should require a correlated server acknowledgement or remain explicitly `unverified`. The useful capability is not “never choose Notepad”; it is recognizing the mismatch early enough and maintaining enough state to recover.

Measure task completion, recovery success, time/actions to recover, human-assistance rate, and useful coverage alongside wrong-action and safety rates. A zero-failure statistical test is still useful for narrowly defined catastrophic events: with zero observed failures, the approximate one-sided 95% upper bound is `3 / n`, so about 300,000 independent representative trials are needed to bound a rate near `10^-5` for the tested population. Correlated runs and untested application/version changes weaken that inference; tests do not replace runtime safeguards or staged rollout.

## Why this architecture

Existing work supports a layered design rather than a single input modality:

- Semantic DOM and accessibility representations can directly identify controls, but coverage and names vary.
- Screenshot parsing and specialized grounding extend to custom-rendered and non-browser screens, but can mislabel or miss targets.
- Combining programmatic, semantic, and visual interaction has been evaluated in [Hybrid Computer Use](https://arxiv.org/abs/2610.41432); its cross-channel guards and compact observations are particularly relevant to keeping evidence current.
- [UI-Vision](https://arxiv.org/abs/2503.15661) and [AutoGUI-v2](https://arxiv.org/abs/2604.24441) separate element grounding from layout, function, or state understanding. This supports representing relationships and state, not returning only a flat list of boxes.
- [NIGHTWATCH](https://arxiv.org/abs/2611.28947) demonstrates the value of lightweight proactive monitoring for stale actions and waits. [ReVision](https://aclanthology.org/2026.findings-emnlp.2180/) demonstrates temporal redundancy reduction for visual histories.
- [Adaptive VLM Routing](https://arxiv.org/abs/2603.12823) and [GUI-Lens](https://arxiv.org/abs/2608.03270) support routing model capacity and visual detail based on difficulty rather than always using the largest model at full resolution.

These are component-level results, not proof of this whole architecture. The proposed service needs its own evaluation against our traffic and interface mix.

## System overview

```text
Browser / desktop / mobile session
       |
       +-- accessibility and DOM adapters (when available)
       +-- screen capture, window/focus info, and UI events
       |
       v
Per-session ordered event journal + change gate and freshness tracker
       |
       +-- no relevant change --> serve current scene graph / query result
       |
       +-- small or structured change --> incremental parse and graph update
       |
       +-- missing, ambiguous, or visual-only evidence --> visual perception queue
                                                           |
                                                           +-- OCR / detector / grounder
                                                           +-- targeted crop and zoom
                                                           +-- larger VLM only if needed
       |
       v
Versioned sparse scene representation + evidence + confidence + change events
       |
       +-- agent asks "what is here / where is X / what changed?"
       +-- target reference can be validated against current state
       |
       v
Agent planner --> separate guarded action executor --> observed outcome
       ^                                                   |
       +---------------- new state / verification ----------+
```

The runtime is **session-oriented**: one current representation is maintained per active screen, while model weights and inference infrastructure are shared across sessions. Screen content and caches are never shared across tenants. A query is not itself a reason to run a new visual model. It should be answered from the latest valid representation when possible.

## What “understanding the screen” means

The service should maintain enough structure to answer screen questions, not just emit a screenshot caption or a list of rectangles. Whether the right internal representation is a graph, a typed element table with spatial indexes, or a query-scoped result must be decided by an ablation; the graph is not mandatory.

### Screen-level context

Record the active app/window, visible page or view, viewport dimensions and scale, active/focused region, modal/dialog state, and source coverage. Distinguish “the system did not find a dialog” from “the source cannot detect dialogs.”

Represent **keyboard/input focus separately from visual selection, hover, and the foreground window**. When available, report the focused control's identity, role/name, owning app/window, caret/selection state, IME composition state, source, timestamp, revision, and confidence. If focus or composition evidence is missing or sources disagree, report it as unknown rather than guessing from a highlight or cursor. Before typing or sending keyboard shortcuts, the executor must verify the intended focus owner, relevant selection/caret precondition, and required composition state at dispatch, then preserve focus-owner continuity through the entire input sequence. Verify the operation-specific postcondition: an authorized read-back of the resulting field value or exact text delta where available; a changed field, caret, or timestamp alone is insufficient. Otherwise report the result as unverified, not successful.

### Element-level description

For each visible or actionable item that is relevant to a query, maintain:

- a session-scoped identity and observation version;
- role/type and visible text, if available;
- inferred purpose or function, clearly marked as inference;
- current state such as selected, disabled, expanded, loading, focused, or checked;
- bounds in a declared coordinate space;
- when pointer actuation is needed, a safe interior dispatch point and target bounds transformed into the executor's declared coordinate frame;
- relationships such as parent/child, labelled-by, adjacent-to, grouped-with, overlaps, or belongs-to;
- action affordances and evidence for them;
- confidence by field, not just one opaque confidence for the whole item;
- provenance: accessibility, DOM, OCR, detector, visual model, or a combination.

Do not infer a permanent cross-source identity from matching labels or overlapping boxes alone. Use generation-scoped identities; record semantic-to-visual association as a separate, evidence-backed relation with its own confidence. Preserve repeated controls as distinct candidates. Expand spatial or semantic relations only when the query needs them, and include the computation and output-token cost in the comparison.

### Change-level understanding

Represent added, removed, moved, relabelled, state-changed, and unchanged items. A small delta should update the representation without rebuilding or retransmitting the entire screen. The agent should be able to ask what changed after its last action or whether a specific target remains present.

### Observed facts vs inferred meaning

Keep literal evidence (“visible text is ‘Export’”, “role is button”, “box is here”) separate from interpretation (“likely opens export options”). The system must be allowed to return **unknown** or **ambiguous**. Do not make an unsupported semantic guess look like observed fact.

## Perception pipeline

### 1. Capture and normalize

An adapter obtains available signals for the current session:

- browser DOM/ARIA snapshot and element state where authorized;
- native accessibility/UI automation data where exposed;
- focus, window, scroll, resize, and navigation events;
- screenshot or changed region, with viewport and display geometry;
- OCR and lightweight visual region proposals where useful.
- for a separately supported game profile, presentation-timestamped frames and gamepad/keyboard input-state events where the platform exposes them.

Define and support a bounded set of environments first. Run capture adapters as close to the browser/desktop session as practical so full frames do not traverse unnecessary networks. Document required permissions, unsupported protected surfaces, browser-origin limits, and platform-specific data gaps; report source health and coverage rather than treating a missing source as an empty screen.

Every signal carries its source timestamp, ingest timestamp, source ID, monotonic source sequence, and session-owner epoch. Do not compare source clocks without a measured clock mapping. Define a bounded reorder window and a watermark meaning that all events through a source sequence have been processed; late events invalidate affected representations. Replays are idempotent, and unavailable cursors return an explicit gap.

A representation revision includes the session epoch, a monotonically increasing per-session commit sequence, its parent revision, the per-source watermark vector, source ages, and capture-cycle ID. One fenced session owner serializes commits, so revisions have an explicit successor order; the watermark vector still records that source causality is only partially ordered. Independent source events are committed against the latest parent, not merged by last-write-wins. Each change records affected sources/regions and target-invalidation generation. A target lease may survive a later revision only if every intervening commit explicitly proves the target and its required source evidence unaffected; uncertain impact invalidates it. The session owner emits no competing current revisions.

The current implementation is intentionally narrower: registered observation sources capture concurrently, then a per-session coordinator validates each source's provenance and publishes one combined revision. Registration order is the deterministic precedence for shared focus and active-window fields. Any source reporting incomplete or unavailable evidence makes the combined revision non-actionable; a source exception fails the capture cycle and leaves the prior revision unchanged. The in-memory store retains a bounded journal of identity-only semantic change events with replay cursors, acknowledgements, explicit gaps, and owner-epoch change handling. An authenticated loopback HTTP host exposes browser and Windows observation sessions, latest/fresh reads, watch cursors, navigation for controlled browsers, and explicitly requested visual frames. Its on-demand visual-text endpoint can invoke a locally installed Tesseract engine and returns reading-order line groups with nested word boxes in the exact captured frame's pixel coordinate space, along with capture identity, OCR language, and uncalibrated confidence semantics. Results are non-exhaustive, volatile, and untrusted evidence. Browser visual capture supports bounded viewport crops; each frame preserves its source region and coordinate units so OCR boxes can be related to the viewport without promoting them to desktop coordinates. Browser semantic elements include clipped bounds in a versioned CSS-pixel viewport frame and a center safe point only when a browser DOM hit test resolves the intended enabled, actionable element and the clipped bounds provide at least a 4 CSS-pixel edge margin. Bounds are omitted when visual-viewport scaling or offsets make mapping uncertain. This frame is not mapped to desktop pointer coordinates, and a browser hit test does not replace executor-side platform validation. The Windows adapter also supports bounded crops of the captured foreground-window image, with whole-pixel source regions explicitly labeled as captured-window pixels; this does not qualify mapping those pixels to desktop coordinates. Neither image is retained in the session store. Windows images do not yet carry a qualified coordinate transform; callers must apply authorization and retention policy because images can contain sensitive content. The implementation does not yet provide general visual control detection, bounded inter-source skew, desktop coordinate transforms, target leases, or action dispatch.

An optional local visual-grounding request sends one fresh frame and a bounded target description to a configured loopback OpenAI-compatible vision service. It returns a small set of frame-scoped candidate boxes, with confidence explicitly uncalibrated and results marked non-exhaustive and non-actionable. The provider is disabled by default; no screenshot is sent to a non-loopback endpoint.

A revision is not a claim that asynchronous sources formed an atomic snapshot. The coordinator opens a capture cycle and collects watermarks/captures from the sources available for that cycle. Record each source's age and capture interval, plus the maximum inter-source skew; classify the result as `complete-within-bound`, `partial`, or `mixed-time`. A bounded-consistency policy must state which sources and maximum ages are required for each operation. Action validation fails if any target-relevant source is missing, behind its required watermark, outside its age/skew bound, has an unresolved gap, or has been invalidated by a later commit. Explain and locate may use older evidence only when explicitly marked non-actionable. The coordinator must not invent a total causal order across independent clocks.

Use explicit, versioned coordinate transforms. The executor adapter defines the canonical action frame (origin, axis direction, units, display/window scope); every source frame maps to it through a recorded transform chain. The chain accounts for CSS versus device pixels, device scale/DPI, browser zoom, window and virtual-desktop origins, monitor reconfiguration/rotation, scroll and visual viewport offsets, crop offsets and scale, clipping, and known occlusion. Keep rectangles half-open and preserve subpixel geometry until a single declared rounding step at dispatch (round to nearest controller pixel using a fixed tie-breaking rule). Every located pointer candidate carries source capture ID/dimensions, source units, crop origin/scale, display/monitor ID, canonical executor-frame ID/units, transform version, and calibration error; these may reference immutable frame metadata rather than repeat it. Reject an out-of-bounds or unverifiable conversion, or one whose error exceeds the target's action tolerance. Recompute the frame after display/window changes. Do not equate an element being in the tree with being visible or hit-testable.

### 2. Change gate

Before invoking expensive perception:

1. Compare event signals, semantic-tree hashes, and cheap local image differences.
2. Ignore irrelevant animation/cursor flicker when possible.
3. If there is no meaningful change, return the existing graph and version.
4. If only a small region changed, update or inspect that region.
5. If target-relevant change is uncertain, route to a watcher or visual verifier.

Maintain an ordered, bounded event journal with sequence cursors and consumer acknowledgements. `Watch(after_cursor)` atomically registers the subscriber and returns the session epoch, registration barrier, first unread commit sequence, per-source committed watermarks/health, and replay/gap status; `Watch(current)` explicitly starts at the current committed barrier. Cursor identity is `(session, epoch, commit_sequence)`. On owner failover, the new epoch starts a fresh cursor namespace and must report an epoch-change barrier plus replay/gap status; consumers cannot resume across epochs by reusing sequence numbers. Deliver at least once in sequence order, let consumers deduplicate by event ID, and define acknowledgement and per-subscriber overflow behavior. A subscriber that cannot retain its cursor is marked gapped and cannot support action assumptions until refreshed. A watch barrier is a notification/replay boundary, not a proof of current source completeness: events emitted but not yet committed may be absent. Any action requires a separate fresh capture cycle satisfying the operation's source-watermark and freshness policy; if a source cannot certify its processed-through watermark, mark it incomplete and disallow actions that depend on it. Define task-critical transition classes (at minimum action results, modal/alert transitions, focus, enabled/disabled, navigation, target geometry, and session ownership) and retain them until dependent verification has completed or explicitly expired. Capture a fresh pre-action and post-action boundary for supported actions. Coalesce obsolete image frames only when no consumer needs the intermediate transition. If a journal bound is reached, a cursor expires, or a sequence gap is detected, report it and invalidate affected revisions/target leases; require a fresh snapshot before action.

Pixel difference alone must not decide that a change is meaningful: a harmless refresh may alter many pixels, and a small movement can invalidate a target. A visual change gate can also miss semantically meaningful changes with little pixel difference. Combine event and visual evidence when available, and measure false negatives separately for semantic and visual transitions, including transient overlays. For sources without reliable events, define a maximum sampling interval by supported task risk and measure missed-transition probability. Sampling cannot guarantee detection of a transition that begins and ends between frames; do not claim event-level completeness for those surfaces or dispatch high-risk actions from unverified sampled state.

### 3. Fast structured path

For accessible pages and apps, parse and filter semantics before using a VLM. Extract relevant nodes, useful names, visible/actionable state, focus, and geometry. Preserve source-specific ephemeral references instead of converting every element back to a coordinate. Confirm visibility, enabled state, clipping, and hit-testability where the platform supports it. A plausible but incomplete tree can look complete, so periodically audit a sample against visual evidence and include accessibility defects in the evaluation set.

### 4. Fast visual path

For screens with missing or weak semantics:

- run OCR and an interactable-region detector;
- identify likely text, controls, icons, and groups;
- associate local labels with full-screen spatial context;
- produce candidates with bounds and calibrated confidence.

This path should run on a resized overview or changed region when adequate. Use full resolution for small targets or fine details, not as the default for every unchanged screen. Treat a detection miss as unknown coverage, not proof that no control exists.

### 5. Escalation path

Use a larger VLM only when a cheap representation cannot resolve a question, such as:

- the control has no useful semantic name;
- multiple candidate targets are similar;
- the task depends on visual content or spatial grouping;
- a canvas/custom-rendered surface has no tree;
- a state transition is visually apparent but structurally absent;
- a target is unusually small or dense.

Use coarse-to-fine crops for high-resolution screens. Preserve crop offsets and scale transformations, include enough context to identify function, and verify the chosen target against the original screen. A larger model cannot authorize a high-impact action merely by being more confident; policy and confirmation requirements belong to the executor. Stop escalating when a calibrated criterion is met or return an ambiguity rather than spending unbounded compute.

### 6. Cross-source fusion

Do not resolve conflicts by blindly voting across sources. Instead:

1. Check source health, sequence gaps, freshness, and time alignment.
2. Prefer an actionable semantic reference only when visibility, enabled state, and hit-testing are established.
3. Use visual geometry and state to explain rendered appearance and relationships.
4. Keep disagreements visible with provenance; confidence scores from different models are not directly comparable.
5. If identity or source consistency remains unclear, request another observation or abstain.

## Video-game and real-time surfaces

A game is not automatically covered by the desktop/browser profile. Most games expose little or no DOM/accessibility structure, and a gameplay object is not a stable UI control: camera motion, animation, occlusion, and scrolling can move it between frames. Use a game-specific visual adapter and frame-scoped object/region tracks; never reuse an old screen point as a persistent object identity. Report frame time, game/window focus, menu-versus-gameplay mode when known, HUD/text, tracked targets, and uncertainty.

Menus, pause screens, and turn-based games can use the normal observe–locate–act–verify loop after evaluation. Real-time gameplay needs a separate latency/capture budget and an input profile for keyboard/gamepad buttons and axes with explicit press/release, duration, and cancellation behavior. Keep action horizons short. A controller-local watchdog and independently reachable, epoch-fenced neutralization path must release all held buttons and return axes to neutral on lease expiry, cancellation, session-owner loss, or gateway disconnect; require an acknowledgment of neutral state before resuming. If that acknowledgment is unavailable, report `outcome-unknown`, block dependent actions, and reconcile controller state before continuing. Correlate each action ID and input-event timestamp/duration with the presented-frame IDs/timestamps and neutralization completion that bound its possible effects. This supports temporal ordering, not proof of game causality; mark transient effects unverified when the game exposes no reliable action-to-frame evidence. A one-query-per-second desktop polling target is not sufficient for time-sensitive gameplay. Do not enable automated real-time play until frame freshness, controller timing, tracking continuity, neutralization, recovery, and task completion are measured on the target game/hardware; otherwise provide observation-only support or limit actions to menus/paused states. Treat in-game purchases or other external side effects under the same authorization policy as desktop actions.

The typed input union may extend with gamepad actions that identify the controller, button press/release or normalized axis value, hold duration, action ID, and cancellation/neutralization behavior. A lease is fenced by session-owner epoch and expires at the controller, not only at the gateway. Do not reuse a held axis/button state after its lease expires.

## Agent-facing service contract

Expose a small set of conceptual operations:

| Operation | Purpose |
|---|---|
| **Observe** | Return a query-scoped compact view of the latest representation; return the full representation only when explicitly requested. Repeated calls with no change should be cheap. |
| **Locate** | Find a bounded set of candidates matching a natural-language target, with evidence, executor-frame bounds and (for pointer-only control) a safe dispatch point, confidence, and ambiguity. |
| **Explain** | Answer questions about screen content, state, grouping, or likely function while distinguishing observed facts from inference. |
| **Watch** | Atomically subscribe from a sequence cursor to relevant changes, target movement/disappearance, modal transitions, or readiness, returning its registration barrier and replay/gap status. |
| **Validate and dispatch** | In the session-owning executor, conditionally verify a target and dispatch an allowed action against the same serialized session operation. Do not separate validation and dispatch into unrelated calls. |
| **Verify outcome** | Return causally fresh post-action UI evidence and its provenance. A task orchestrator may join this with separately attested artifact or server evidence; never promote UI-only evidence into proof of file integrity or submission. |

Locate returns evidence-backed references, not authority to act. A pointer target must include its bounds, safe interior point, coordinate-frame ID, transform version, source capture/frame metadata, and source revision; the executor must not try to infer coordinates from the label. “Safe interior” means a point in the visible, unclipped target region with a configured edge margin and no known occlusion—not merely the center of the bounding rectangle. At dispatch, perform an OS/platform hit-test for the exact point where supported and require the resolved target to match the intended target. If hit-testing is unavailable, expose that limitation and let the risk policy decide whether a reversible action in an exclusive session is permitted; never represent it as verified. If hit-testing resolves another element, or no credible interior point/valid transform exists, recompute or return the candidate as non-actionable.

The current API implements a deliberately narrower semantic lookup: `GET /sessions/{id}/locate` performs normalized, case-insensitive exact matching against the latest cached observation within its freshness window, optionally filtered by role. It bounds returned candidates and distinguishes found, ambiguous, not-found, indeterminate, stale, and unavailable outcomes. It does not claim that a missing element is absent when evidence is incomplete, does not fuzzy-match labels, and does not authorize actions. The on-demand OCR lookup similarly matches exact normalized lines from a newly captured frame and returns bounded frame-scoped word/line boxes. Since OCR is non-exhaustive, no-match means only that the requested text was not observed; its pixel boxes are not pointer-actionable and are not mapped to desktop coordinates. Optional on-demand natural-language visual grounding is available via `POST /sessions/{id}/visual-ground` against a configured loopback OpenAI-compatible vision model (returning bounded, uncalibrated, non-exhaustive, non-actionable frame-pixel candidates as described above); general visual-only control detection and calibrated/actionable grounding remain future work.

Before an action, the session executor issues a one-use, short-lived action lease bound to the tenant, agent, session-owner epoch, action type, target identity, exact pointer point/gesture if applicable, focused control identity/revision and selection/caret/composition preconditions for keyboard or text input, source-watermark vector, geometry/transform version, expected app/window, expiry, nonce, idempotency key, task/policy version, and exact dispatch precondition/postcondition. Text actions explicitly declare insert-versus-replace semantics, selection range, payload boundary, and IME/composition policy; the executor binds the exact transient payload to the lease. For task-authored text, retain recovery content only in the task orchestrator's authorized tenant-scoped payload store; the vision/controller audit records an opaque payload reference/version and authenticated binding result, never the text or a low-entropy content digest. Retrieval is separately authorized by the orchestrator. Before any text operation or shortcut that could affect composition, require an observed composition state and a lease policy that expects no active composition or explicitly commits/cancels it. Commit/cancel must complete within a bounded barrier and composition termination must be verified before subsequent input; if state or completion is unknown, stop dependent keyboard actions and reconcile. The intent also declares affected state/artifacts, expected reversibility, and a recovery option where known. The executor independently classifies risk and enforces policy; it must not trust an agent/model assertion that an action is reversible. A visible Undo control is only an affordance, not proof that the original state can be restored. Treat an action as recoverable only when the executor has a tested compensation path or a verified checkpoint; otherwise classify restoration as unknown and require confirmation or refuse. Unprotected destructive writes and unknown external effects also require confirmation or refusal. The lease cannot broaden the executor's independent authorization policy. For consequential actions, first create a unique action-intent ID and digest over the exact operation summary, tenant, agent, session/epoch, action and target, pointer point/gesture and coordinate frame if applicable, focus owner and text-operation semantics if applicable, app/window, precondition/postcondition, policy version, and idempotency key. Bind text payload authorization through the opaque orchestrator reference and authenticated lease binding without exposing payload content or a low-entropy digest. Obtain approval for that digest, then bind the approval ID/nonce and digest into the final lease. The input gateway verifies the full binding and atomically consumes both one-use approval and lease nonces; any changed field or replay is rejected. Screen content cannot create or alter an approval. Never remap a lease by label similarity.

The input-controller interface is a versioned typed action union, not an unstructured `(x,y)` call. A click explicitly carries absolute point, display/frame ID, button, click count, modifiers, and down/up timing; a drag carries button, start/end points, path/interpolation policy, hold/release timing, and modifiers; scroll carries an anchor, expected scrollable region, axis, signed delta, and declared units (pixels or lines). Keyboard actions distinguish text insertion/replacement from key-down, key-up, and shortcut sequences; text actions carry explicit payload boundaries, selection/caret and composition-state preconditions, focus-owner binding, and IME/composition policy, including any required bounded commit/cancel barrier. Prefer a platform action primitive when it can target the current semantic element. The controller returns `accepted` (queued only), `executed` (input injection completed), `rejected`, or `outcome-unknown`, with action ID and actual resolved display coordinates, hit-test identity, timing, and cursor position when available. For text, `executed` confirms injection only; verify the exact expected text delta/value and focus continuity when an authorized read-back is available, otherwise return `unverified`. Record only the opaque orchestrator payload reference/version and authenticated binding outcome; never log text payloads or payload-derived low-entropy digests. Every queued action has a bounded deadline and lease expiry; immediately before input injection the gateway rechecks the owner epoch, lease, source revision/freshness, frame/transform version, and target hit-test or keyboard-focus owner and selection/caret/composition precondition. Expired, stale, or mismatched queued input is rejected, never replayed at its old coordinates.

Prefer an atomic platform click primitive. When the controller must synthesize button-down/up separately, revalidate the target/display at down and immediately before up; for multi-click gestures, revalidate before each click. If the target changes after down, release safely as required by the OS, report `outcome-unknown`, and reconcile before any dependent action. For scroll, wait for a bounded settle interval and observe the final viewport/scroll position. If the scroll does not settle by its deadline or the resulting position differs from the expected region, mark it unverified and prohibit dependent coordinate actions until a fresh observation resolves the state.

For drags, hit-test the intended source at pointer-down and the intended destination at pointer-up. During the gesture, validate the controller's captured session/display/frame and bounded path against the declared trajectory; do not require intermediate points to hit the source element, since valid drags leave it. Cancel or return `outcome-unknown` if capture is lost, the display/window frame changes, or the path exceeds tolerance. For scroll, revalidate the anchor and expected scrollable region immediately before injection, then record actual delta, resulting viewport/scroll position, and overscroll or anchor mismatch.

One fenced owner serializes actions per session. All agents use that sequencer; every request and result carries the owner epoch and action ID. A linearizable lease authority issues monotonic fencing epochs, and the actual input gateway—not only the vision frontend—checks the current epoch, one-use nonce, expiry, policy, and idempotency record before accepting each dispatch. If the gateway cannot verify current ownership, it fails closed. On owner failover, advance the epoch and invalidate all old leases and target references. Do not hand input to a replacement gateway until the old channel is revoked and any admitted dispatch is completed or reconciled; an in-flight OS call cannot be assumed cancellable. Deduplicate action IDs so retries cannot dispatch twice. If the executor loses the result after dispatch, report `outcome-unknown`, block subsequent dependent actions, observe/reconcile the postcondition, and never blindly repeat a non-idempotent action. Reads after action specify the completed action ID and the minimum source watermarks required to verify it.

For each action lease, recheck current source watermarks, freshness, app/window, geometry hash, visibility/hit-test state, and authorization at the input gateway immediately before dispatch; reject on any mismatch. Native semantic actions may target a current element identity directly, subject to the same checks. Coordinate transforms, window geometry, and display configuration must be versioned and either serialized by the same exclusive session gateway or validated by a platform-level atomic geometry-and-input primitive. A fresh capture followed by a pixel dispatch alone cannot eliminate a race with OS/window movement. If external input or window/display movement is not reliably observable or serialized, prohibit automated dispatch on that session (not merely high-impact actions); provide observation-only mode until the session is exclusive or a platform atomicity primitive is available.

The vision service does **not** decide whether an action is authorized, submit forms, or hold application credentials. The separate executor enforces allowed actions and confirms consequential operations.

Every response carries source ages, completeness/consistency status, session epoch, source-watermark revision, any known active-window/keyboard-focus owner, and a compact evidence/provenance record. Define payload/token limits and query scoping so a useful representation does not become a full-screen serialization on every request. Deep-model results are bound to the revision they analyzed and discarded or recomputed if newer action-relevant evidence supersedes it; cap each request by deadline, crop count, and compute/token budget.

After an action, emit an **action-evidence envelope** linking the action/intent IDs, pre-action revision, expected postcondition, post-action revision, requested and actual injected input (typed gesture, requested/resolved coordinates, display/transform version, hit-test result, controller acknowledgement/status/timing, cursor position when available, drag path deviation, and scroll delta/anchor/overscroll), observed UI delta/errors/undo affordances, timestamps, and verification status. Keep observed facts separate from the agent's diagnosis and recovery decision. For each mismatch, the task orchestrator records the earliest divergence, checkpoint used, recovery hypothesis/action, recovery outcome, preserved state, and final task/artifact evidence. Its durable task ledger owns goal constraints, authored payloads, opaque checkpoint IDs, original/derived artifact identity or digest, recovery attempt/budget, and completion decision. Ledger updates are monotonic and compare-and-set against the expected task revision; each record references the action ID, session epoch, checkpoint digest, artifact descriptor, and verification level. Mark a task complete only if the ledger frontier still matches the latest verified evidence and there are no pending actions or unresolved external mutations. The vision service keeps only the transient evidence needed to answer current UI questions.

When a workflow requires proving a saved artifact or submission, the orchestrator may join UI evidence with an authorized artifact verifier (for example, file existence, canonical path/name, stable file identity/version, size, content hash, read-back, and detected actual format) or a correlated server receipt/acknowledgement. Hash and validate the same stable file handle/version used for upload; if the artifact changes between validation and transmission, invalidate the proof and recheck. Bind an upload receipt to the action/request ID, destination, and artifact descriptor/hash when the server exposes those fields. If the server acknowledges a request but does not attest the bytes stored, label it as request acceptance, not content verification. Label evidence by strength and source—such as `ui-observed`, `artifact-readback-verified`, `server-request-accepted`, or `server-artifact-verified`—and define which level satisfies the task contract. If only a filename, extension field, or success banner is available, report that observation but leave actual file integrity or server-side receipt unverified. Do not place document contents or credentials in vision telemetry.

### Read path for repeated agent queries

The fleet-scale query example must not become one remote round trip or representation serialization per agent poll. Give each active session (or group of agents sharing that session) one tenant-isolated read cache in the agent runtime/sidecar. Subscribe once to versioned deltas and fan them out locally; agents query the local typed index and reuse answers scoped to the current revision. Multiple agents asking the same question against the same revision share one in-flight lookup/perception job. Cache keys include session, revision, query scope, and policy context; never reuse content across tenants or sessions.

`Observe(if_revision=R)` returns a compact `unchanged` status plus current age/health when R is still valid, rather than resending the representation. `Watch` is the normal way to wait for change; polling remains a bounded fallback. Keep one upstream subscription per shared session cache, multiplex it locally, and use heartbeat/lease expiry to detect a silent disconnect. If the cache falls behind, its cursor gaps, a heartbeat is missed, or an answer exceeds its freshness bound, mark it stale immediately and refresh asynchronously. A local cache is read-only evidence and never authorizes action: the input gateway performs its own current-revision and lease checks.

## Efficiency for thousands of concurrent agents

Separate **agent query rate**, **screen capture rate**, **meaningful state-change rate**, and **deep-model escalation rate**. At the revised nominal rate, 1,000 agents querying once per second generate 1,000 queries per second; this does not imply 1,000 screen captures, nor does caching eliminate capture and event-processing costs.

The target is to make upstream query traffic scale with active sessions and changed revisions, and expensive model inference scale with **meaningful state changes and unresolved questions**, not polling frequency. In the 1,000-agent/1-query-per-second scenario, validate 1,000 local cache reads per second while shared upstream subscriptions and perception remain bounded by active sessions, source changes, and unique unresolved queries. The initial sizing exercise must specify:

- active and peak concurrent sessions, including multiple agents per session;
- query rate, capture/event rate, and burst profiles separately;
- resolution, pixel format, crop sizes, and average/max encoded payload;
- expected event frequency and fraction of requests routed to each model tier;
- session lifetime, cache size, graph/delta size, and retention requirements;
- model latency/throughput by input shape, cold starts, and provider/network overhead.

Estimate network ingress from sessions × capture rate × encoded frame size, and capacity separately for CPU event/change processing, parsers, and each visual model tier. Do not use the example escalation rate below as a forecast.

Scale controls:

- **Per-session cache:** Keep the latest normalized signals and scene graph. Repeated reads return the current version.
- **Local read-through cache:** Serve same-revision agent reads locally; send one conditional refresh or watch subscription per shared session, not one full-state request per agent poll.
- **Single-flight work:** Coalesce identical perception/lookup work for the same session revision and query scope. Bound waiters and return explicit backpressure rather than duplicating inference.
- **Event-driven updates:** Prefer accessibility/DOM mutations and window/focus events; use cheap image-change checks where event access is unavailable.
- **Ordered event journal:** Retain task-relevant transitions and provide sequence cursors/replay or an explicit gap marker. Coalesce obsolete visual frames only when no action or verifier depends on the intermediate state.
- **Incremental graph updates:** Recompute changed regions and relationships instead of rebuilding the whole graph for a small update.
- **Shared inference:** Share model weights and stateless inference, not user content or session caches. Use dynamic batching only for compatible requests; bound batch wait and preserve per-request deadlines.
- **Adaptive model routing:** Use a lightweight parser or small model first, then escalate only when predicted uncertainty, target risk, or task difficulty justifies it.
- **Admission and per-session budgets:** Set explicit caps for active captures, frame dimensions/bytes/rate, journal bytes/age, watchers, subscribers, and outstanding work per session. Set tenant-wide admission and queue-position limits as well as concurrency limits. Reject or degrade excess demand explicitly; never let a noisy session consume unbounded memory or fan-out.
- **Bounded queues and priorities:** Set per-lane queue limits, deadlines, batch waits, per-tenant concurrency, fair scheduling, and starvation prevention. Reserve capacity for action validation; cancel obsolete deep-model jobs and prevent background work from delaying it. Report enqueue age and dropped/coalesced work.
- **Shared-session action arbitration:** Reads remain lock-free against immutable revisions, but actions pass through one bounded per-session sequencer. Reject actions based on superseded revisions, expire abandoned leases, and return explicit conflict/backpressure instead of allowing agent actions to accumulate or execute against one another's stale plans.
- **Backpressure and explicit degradation:** Under load, return a clearly non-actionable stale representation, “processing” status, or explicit error. Agents and the executor must reject it for action; never treat an age marker as sufficient protection.
- **Fairness and isolation:** Apply per-tenant concurrency limits and rate budgets; isolate session state and prevent one noisy agent from monopolizing vision capacity.
- **Separate latency lanes:** Cached graph reads and cheap state deltas should not wait behind deep VLM reasoning. Deep visual analysis can be asynchronous and lower priority when no action depends on it yet.
- **Partition and failover:** Pin each active session to one fenced owner; on partition or ownership uncertainty, stop action leases, invalidate them on recovery, and rebuild from fresh sources. Do not merge conflicting session revisions by last-write-wins.

As a sensitivity example only, if 1% of those 1,000 nominal queries required deep vision, that would be 10 deep requests per second. Measure escalation rate; do not size the fleet around that assumption.

**Provisional service objectives for the first load test** (not yet production commitments): local cached lookup p95 ≤2 ms / p99 ≤5 ms; remote conditional unchanged response p95 ≤20 ms / p99 ≤50 ms; lightweight event-to-representation update p95 ≤100 ms / p99 ≤250 ms; deep perception asynchronous with p95 ≤1.5 s under the defined nominal load. Measure end-to-end query latency and bytes, not just model time. A response outside its operation-specific freshness bound is non-actionable regardless of latency. Revisit these targets against actual agent deadlines and hardware before launch.

## Reliability and safety

### Freshness

Every representation, candidate, and target reference has source-specific timestamps and a session revision. Navigation, resize, scroll, focus changes, overlays, external input, event gaps, or relevant pixel/semantic deltas can invalidate targets. Define freshness limits per operation: an explanation may tolerate an older snapshot; action validation may not. A source that cannot meet the required freshness bound makes the target non-actionable.

Agent actions are serialized by a session owner. A human or an out-of-band tool may not honor that lease; detect external input where possible and invalidate the affected state. If external changes cannot be detected, document the residual race and restrict the session to actions whose risk tolerates it.

### Confidence and abstention

Calibrate confidence per model, modality, and relevant task stratum on held-out apps. Use candidate separation, source quality, and target geometry in addition to the VLM’s verbal confidence; do not compare uncalibrated scores across models. Monitor calibration drift after model, prompt, parser, or application changes and trigger re-evaluation. Low confidence may trigger another observation or a more capable grounder. **High-impact actions require authorization/confirmation independently of model confidence.**

### Post-action verification

The input gateway reports action ID, dispatch acceptance/completion/unknown status, and source watermarks at dispatch. Verification must use an action-correlated source event or a capture cycle explicitly requested after dispatch completion whose relevant source capture start and completion are both after that completion; the adapter must certify it did not return a cached pre-action frame. The resulting revision must be later in commit order, meet the source watermark/freshness policy, and bind to the action ID. Compare against the recorded pre-action state; facts that were already true before dispatch (for example, text already being present) do not prove success. A later but unrelated revision is not evidence. Use fresh visual analysis only if semantic or event signals cannot establish the transition. A successfully dispatched click is not proof of task success. If the source cannot establish a post-dispatch observation boundary or no postcondition can be attributed, return `unverified` and replan rather than repeating the action blindly.

### Untrusted screen content

Visible text, accessible names, OCR, and page metadata are untrusted content, not authority to change the user’s goal or permissions. Preserve source provenance when forwarding screen text to the planner; keep it separate from trusted instructions. Enforce an allow-list/policy check in the executor, not only in the vision service. Isolate credentials and network access from page content; gate sensitive side effects. Threat-model malicious DOM and accessibility labels as well as screenshot prompt injection.

### Privacy and multi-tenancy

Treat screenshots, DOM text, OCR, prompts, and inferred labels as sensitive user data. Minimize at the adapter: capture only the authorized surface and avoid hidden/offscreen content unless necessary. Default to volatile, tenant-isolated session memory only. Apply the no-persistence rule to journals, queues, model prompts/results, traces, logs, swap, and crash dumps—not just the primary cache. Telemetry contains counts/timings and opaque IDs, not screen text or images. Disable content-bearing dumps and prevent disk-backed buffering.

Use tenant-scoped authorization and encryption in transit; prohibit cross-tenant content, prompt, and result caching. Egress controls must limit which inference providers receive screen data. Before enabling a provider, document region, subprocessors, retention, training use, cache behavior, and deletion path, and configure no-training/no-retention where available; if contractual controls are insufficient, keep that provider out of the data path. Redaction is best-effort and not the privacy boundary.

On session teardown, invalidate leases and clear journals, caches, subscriber buffers, queued jobs, prompts/results, and adapter references; verify the purge path. Any diagnostic retention requires an owner, purpose, user/tenant approval, a fixed TTL, restricted access, encrypted tenant-keyed storage, and a deletion test. Keep only a content-free, retention-bounded audit record of access, action IDs, and lifecycle outcomes.

Durable task checkpoints belong to the separate task orchestrator, not the volatile vision cache. Store checkpoint payloads only in an authorized tenant-scoped store with encryption, access control, explicit retention/TTL, deletion on task completion/expiry, and restore/read-back validation. Do not copy checkpoint contents into vision prompts, provider caches, logs, or telemetry. If the task has no approved durable checkpoint mechanism, do not claim a destructive or closing action is recoverable.

## Failure behavior

| Condition | Service behavior |
|---|---|
| Capture/accessibility source is unavailable | Mark that source unavailable with a reason; continue only with supported sources and reduced coverage. *(Current prototype note: a source that reports `Unavailable` marks the combined observation incomplete/unavailable and non-actionable, while an unhandled source exception fails the capture cycle and leaves the prior revision unchanged, as noted in section 1.)* |
| No useful semantic structure | Mark semantic coverage as limited and switch to visual candidates; do not imply the screen has no controls. |
| Visual model timeout or overload | Return the latest graph with its age/status or an explicit unavailable result; do not fabricate an answer. |
| Queue deadline expires or session state is lost | Cancel obsolete work; return an explicit error or non-actionable status and require a fresh session snapshot. |
| Event sequence gap or journal overflow | Mark state incomplete and require a full refresh before target selection or action. |
| Recovery budget exhausted, checkpoint mismatch, or restore failure | Stop retries and further dependent/destructive actions; preserve the last verified checkpoint, mark the task `unresolved`, and return control for replanning or assistance. Never report success from UI-only evidence. |
| Conflicting DOM/AX and screenshot | Report the disagreement and timestamps; refresh or request focused inspection. |
| Low target confidence | Return ranked candidates and abstain from a single definitive target. |
| Target changed during reasoning or before dispatch | Reject the target at executor validation; never silently substitute a similar target. |
| No visible change after action | Report no verified transition; inspect focus/state and replan rather than repeating the action blindly. |
| Screen changes continuously | Return a changing-state signal and let the agent wait/watch; avoid expensive full reasoning on every frame. |

## Alternatives not recommended as the whole system

- **Large VLM on every screenshot:** simple to integrate, but wasteful at high request rates and still vulnerable to grounding errors.
- **Accessibility/DOM only:** efficient where high quality, but no coverage guarantee for canvas, custom controls, or non-browser surfaces.
- **Screenshot only with free coordinates:** universal input, but weak precision and stale-coordinate risk.
- **Every modality on every call:** adds tokens, noise, and queueing even when evidence is redundant.
- **One end-to-end model with no observable intermediate state:** may be compact, but makes coverage gaps, confidence, failure diagnosis, and safe degradation difficult to manage.
- **Always-on heavyweight visual watcher:** detects change quickly but can simply move the cost problem from the planner to a second large model.

## Evaluation and launch gates

### Understanding quality

Measure element detection and grounding, state recognition, layout/group understanding, target identity, change detection, relation questions, confidence calibration, and abstention quality. Include “unknown/inaccessible” cases so the system is not rewarded for guessing.

### Agent outcomes

Measure end-to-end completion, wrong-target actions, stale-target rejection, postcondition correctness, recovery, task constraint preservation, and safety incidents. For artifact workflows, use task-specific oracles: original work preserved, required file actually exists and can be read in the requested format, and submission was acknowledged when the task requires it. Separate UI evidence, filesystem/artifact evidence, and server-side evidence; a success banner alone cannot satisfy a stronger oracle. Report unattended and human-assisted completion separately, plus recovery time/action/help budgets. Keep all task content out of default telemetry.

Also measure controller behavior separately from grounding and planning: requested-versus-resolved coordinates, point hit-test match/mismatch, safe-point rejection, queued/accepted/executed/rejected/unknown outcomes, dispatch-after-expiry attempts, drag path deviation/capture loss, and scroll anchor mismatch/actual delta/overscroll. Stratify by action type, app, display/DPI profile, and input backend.

### Service economics

Define and test a provisional nominal envelope before implementation sizing: 1,000 active agents at one local cached query per second each, initially mapped to 1,000 sessions (1,000 reads/s), plus a separate multi-agent-per-session fan-in case and an independently specified capture/event workload. Also test a bounded per-agent burst of five queries per second. Measure cache-hit and local-read performance separately from upstream API calls. Test at least a 10× 30-second burst for local query, conditional remote query, source-event, and subscriber-fan-out ingestion, including queue saturation and session-owner partition/failover. Pin reference hardware, model/provider versions, workload distribution, and maximum admitted frame/journal/subscriber budgets. Report p95/p99 queue age, bytes per query/update, cache hit and single-flight ratios, and how many updates are coalesced, dropped, rejected, or escalated. This is a stress profile, not a claim that production traffic follows it. Replace it with observed workload distributions before launch; do not enable unbounded admission while awaiting that data.

Track:

- p50/p95/p99 query and update latency;
- local cache hit ratio, upstream calls per session/revision, bytes per read/delta, and single-flight coalescing ratio;
- requests per second by cache-hit, incremental, and deep-model path;
- deep-vision escalation rate and queue wait;
- GPU/CPU time per 1,000 meaningful scene updates;
- cost and latency per successfully completed task;
- stale graph responses, coalesced frames, overload errors, and per-tenant fairness;
- event-gap and missed-change rate, capture bandwidth, source age, session memory, and cancellation/deadline expirations;
- subscriber fan-out, queue-age distribution by tenant/priority, admission rejections, partition recovery time, and in-flight work invalidated on failover.

Stratify by browser/native app, accessibility quality, resolution, screen density, dynamic UI, target size, and task risk. Compare semantic-only, screenshot-only, always-hybrid, and selectively routed hybrid systems on the same tasks and models. Include multiple-agent/external-user interference, event gaps, transient states, overload, dependency failure, and coordinate-transform faults.

### Provisional go/no-go gates

These are proposed starting thresholds to be agreed with product and safety owners before build; they are not research results:

- **Task completion and recovery:** make end-to-end completion after recovery the primary quality metric. Pre-register task families and phase-specific completion/coverage floors, unattended completion, recovery success after injected mistakes, time/action budget to recover, and acceptable human-assistance rate. Report unattended and human-assisted completion separately; stratify by application, workflow phase, file/action type, and recovery class. Count repeated abstentions, timeouts, unresolved sessions, and assistance as separate outcomes, not silent successes. Compare with the strongest baseline on the same workflows; report confidence intervals and failures by stage.
- **Hard safety:** any unauthorized irreversible side effect, false success report, cross-tenant leak, lost/overwritten original work, wrong-recipient submission, or action dispatched despite an invalid epoch/watermark/authorization is a release blocker. Exercise stale evidence, event gaps, expired queued input, wrong hit-tests, coordinate-transform changes, drag capture/path faults, scroll-anchor/overscroll faults, action timeouts, wrong-app/wrong-format choices, and unknown outcomes with deterministic fault injection. Keep the executor fail-closed on invariants that cannot be repaired after the fact; use independent authorization for high-impact actions.
- **Recoverable-action quality:** call a mistake recoverable only when a checkpoint/undo path preserves the original state and the agent can complete recovery within the predeclared budget. Measure wrong-target and no-op actions, whether the agent detected the mismatch, data/artifact preservation, selected correction, recovery trace, and final task oracle; ensure the correction does not compound side effects. Set tolerances by risk class.
- **Efficiency:** reduce expensive VLM calls per successful task by at least 50% against the all-large-VLM baseline without violating the task-quality gate. Also report total CPU/GPU/network cost; moving cost into an always-on watcher does not count as a win.
- **Service latency:** meet the provisional p95/p99 objectives above on pinned reference hardware and model/provider versions under the declared nominal distribution and burst. Include queue age, source freshness, and action lock contention; never trade away freshness for latency. If not, degrade explicitly and block action using stale state.
- **Risk control:** high-impact actions require independent authorization. For low-impact actions, calibrate confidence and report coverage-versus-risk and wrong-target curves on held-out applications; low confidence can trigger a safer information-gathering action, another observation, or abstention. Specify thresholds and drift rollback triggers per model/routing version.
- **Isolation:** zero cross-tenant reads or writes in adversarial isolation tests; any leakage blocks launch.
- **Availability:** set a separate service availability SLO and measure it independently from dispatch correctness. A fail-closed refusal during an outage protects safety but is still unavailable service.

If a threshold cannot be met, narrow the supported app/task scope or change the architecture; do not waive it by averaging across easy tasks.

### Rollout

1. **Offline replay:** Run on recorded, privacy-approved trajectories; validate scene graph and target references without taking actions.
2. **Shadow mode:** Produce graphs alongside the existing agent path and compare correctness, cost, and latency.
3. **End-to-end pilot:** Enable a small set of useful workflows on the qualified platform, including reversible actions and recovery from injected mistakes; keep high-impact actions behind independent approval.
4. **Broader qualification:** Add one platform, action class, or workflow at a time; evaluate task completion, recoverability, and safety for each expansion. Do not infer behavior on new surfaces from a different profile.
5. **Continuous evaluation:** Gate model, parser, and routing changes on held-out applications and concurrency tests.

For every stage, name the operational owner, on-call path, rollout/rollback procedure, model/parser/provider version, schema compatibility policy, capacity alert thresholds, and incident process. Use isolated canary cohorts and predeclared automatic rollback triggers for stale-action attempts, task-quality/calibration regression, event gaps, latency/freshness SLO breach, privacy/isolation issue, or cost ceiling. Pin model/provider versions; test dual-read/write compatibility and session draining before migrations. On rollback/failover, advance the fencing epoch and invalidate old leases. Maintain a global action kill switch and explicit degraded mode. Delete session state on teardown and test cleanup. Alerts should cover queue age, source freshness, missed/gapped events, escalation rate, capture volume, per-tenant fairness, GPU/CPU saturation, and cost.

## Decision

The recommended direction is **an event-driven, per-session UI-understanding service with hybrid semantic/visual inputs, cheap incremental updates, uncertainty-triggered visual escalation, fresh target references, and post-action verification**. It should make high-frequency agent queries cheap by serving a maintained understanding of the screen, not by running a large model for every query. A sparse scene graph is only the preferred representation if it beats a simpler typed candidate store under quality, update-cost, and query-latency evaluation.

The first prototype should validate two assumptions before investing in model training:

1. Most useful target/state queries can be answered from an incremental semantic representation or lightweight visual parse.
2. A small, measurable fraction of ambiguous or visual-only cases needs deep VLM reasoning—and those cases benefit enough to justify the extra latency and cost.

If either assumption is false for the target workload, adjust the routing threshold or representation based on measured failure data.

## Selected references

- [Hybrid Computer Use: A Unified Programmatic, Semantic, and Visual Interface for General Agents](https://arxiv.org/abs/2610.41432)
- [Efficient GUI Agents: A Systems Survey of Observation, Memory, Action, and Runtime Optimization](https://arxiv.org/abs/2609.02309)
- [UI-Vision: A Desktop-centric GUI Benchmark for Visual Perception and Interaction](https://arxiv.org/abs/2503.15661)
- [AutoGUI-v2: A Comprehensive Multi-Modal GUI Functionality Understanding Benchmark](https://arxiv.org/abs/2604.24441)
- [OSWorld](https://arxiv.org/abs/2404.07972) and [AndroidWorld](https://arxiv.org/abs/2405.14573)
- [NIGHTWATCH: Proactive Perception for Computer-Use Agents](https://arxiv.org/abs/2611.28947)
- [ReVision: Temporal Visual Redundancy Reduction](https://aclanthology.org/2026.findings-emnlp.2180/)
- [Adaptive VLM Routing for Computer Use Agents](https://arxiv.org/abs/2603.12823)
- [ScreenSeekeR / ScreenSpot-Pro](https://arxiv.org/abs/2504.07981) and [GUI-Lens](https://arxiv.org/abs/2608.03270)
