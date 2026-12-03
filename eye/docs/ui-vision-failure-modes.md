# Where UI-vision agents fail and how to improve them

**Research snapshot: 27 November 2026.** This reviews known failure modes in the approaches covered by the [landscape](ui-vision-landscape.md), [examples](ui-vision-examples.md), and [how-it-works guide](ui-vision-how-it-works.md). The repository now has an observation-only prototype with semantic, OCR, crop, and optional local visual-grounding paths. The recommendations below remain an evaluation plan; prototype features are not claims of production reliability or qualification.

## What goes wrong

Reliable UI use is a chain: observe the right state, identify the intended target, execute the right input, and verify the outcome while keeping the task's constraints intact. A failure at an early step can look like a planning failure later. Record evidence at each stage before changing the model or adding more prompting. Optimize for end-to-end task completion after recovery, not a perfect first action: a contained, reversible mistake that is detected and corrected differs materially from data loss, an unauthorized side effect, or a falsely reported success.

### 1. The target is missed or grounded imprecisely

Small icons, dense professional layouts, similar controls, and text embedded in images challenge direct screenshot-to-coordinate prediction. On [ScreenSpot-Pro](https://arxiv.org/abs/2504.07981), a high-resolution benchmark spanning professional applications, the paper reports only 18.9% accuracy for its best tested standalone grounding model. A planner-guided, iterative search raises the tested OS-Atlas-7B result to 48.1% on that benchmark. This is a large benchmark-specific gain, but still leaves many targets incorrectly grounded.

Even a detected region can produce a bad click point. The [OmniParser paper](https://arxiv.org/abs/2408.00203) discusses cases where clicking the center of an OCR box falls outside the true target and where an icon captioner misinterprets a crop because it lacks the full-screen context. Detection, description, and click-point selection are separate potential failure points.

**Improve it:** Search coarse-to-fine on dense screens; preserve context when describing icons; derive an interior point from the visible, unclipped hit region rather than blindly clicking a box center; use the executor's explicit coordinate frame and transform metadata. Hit-test the exact point at dispatch where the platform supports it and reject/recompute if it resolves to another control. Use a semantic action or fresh visual confirmation when a candidate is ambiguous. Measure target accuracy by size, control type, screen density, and resolution.

### 2. The semantic tree is absent, incomplete, or misleading

An accessibility tree cannot expose information that the app does not provide. Controls may have missing or duplicate names, custom-rendered surfaces may have no useful nodes, and a tree's existence does not guarantee that its hierarchy or state matches what a person sees. DOM nodes can also be hidden, stale, or not actually actionable.

This is not a reason to discard semantic access: when names and roles are good, they provide efficient targets. It is a reason to check whether the signal is fit for the current action. Accessibility failures also affect human assistive-technology users; accessible names and correct roles improve both agent and human usability.

**Improve it:** Check candidates for visible/actionable state, a useful name, and uniqueness. Treat references as observation-scoped. Compare semantic and visual evidence when they disagree; use a visual fallback for missing or ambiguous controls rather than silently selecting the nearest node.

### 3. The observation is already stale when the action runs

Screenshots, semantic references, and coordinate plans describe a moment in time. Rerenders, animations, dialogs, scrolls, focus changes, or a moving overlay can invalidate that state between observation and action. The [OSWorld 2.0 study](https://arxiv.org/html/2606.29537v2) identifies perception-action timing and stale grounding as recurring long-horizon failure modes, including cases where a pop-up shifts after the screenshot but before the click.

**Improve it:** Attach a timestamp and viewport/version to every observation and grounded target. Before executing a high-risk or coordinate-based action, confirm that the relevant state is still current; invalidate targets after navigation, scrolling, resizing, or layout-changing actions. Keep observation-to-action delay short and reobserve when the screen can change independently.

### 4. A plausible input is sent, but the wrong action happens

Model output and tool execution can disagree: coordinates may be mapped from resized screenshots incorrectly; focus may be in the wrong field; a click may land on an overlapping control; a drag may use the wrong start/end points; or an element may be disabled. A successful tool call only proves that an input was sent, not that it was sent to the intended control or changed the intended state.

**Improve it:** Make the executor validate screen bounds, coordinate transforms, target freshness, and typed action arguments (button, click count, modifiers, timing, drag path, and scroll units) both when queued and immediately before injection. Log the intended target, requested/resolved coordinates, point hit-test, controller acknowledgement, drag deviation/capture loss, scroll anchor/delta/overscroll, and resulting UI state. For actions with important consequences, use an explicit expected-state check before proceeding.

### 5. Errors compound over long tasks

An agent can make locally reasonable actions but lose earlier constraints, rely on incomplete state, repeat unproductive steps, or drift from the intended workflow. [OSWorld 2.0](https://arxiv.org/html/2606.29537v2) reports recurring issues in grounding/tracking, timing, workflow knowledge, verification, and long-horizon state drift. This means a better click model alone is not enough.

**Improve it:** Maintain a compact task-state record: goal, constraints, completed steps, current state, unresolved questions, and next expected state. Plan only a short action horizon; checkpoint after meaningful transitions; detect repeated actions or unchanged state; stop or replan when an invariant is lost.

### 6. The agent notices failure but does not diagnose or recover well

Continuing the original plan after an unexpected result often turns one error into many. The [CUADebug study](https://arxiv.org/abs/2608.02643) analyzes 204 failed OSWorld trajectories and classifies root causes across perception, grounding/interaction, and reasoning/control, among other categories. Its authors report that root-cause-guided re-execution improved recovery over direct continuation in their tested setup. This supports a general lesson: recovery should use evidence about the first causal error, not merely ask the model to "try again."

**Improve it:** Compare the observed post-action state with the expected postcondition. On mismatch, preserve the before/after state and action trace, locate the earliest divergence, classify it, and replan from the current state. Bound retries and avoid replaying a side-effecting action unless its safety is established.

### 7. Confidence is not automatically trustworthy

A model can express confidence without being calibrated. A confident wrong target is more dangerous than an explicit ambiguity, especially when the agent proceeds without verification. The [HyperClick study](https://arxiv.org/abs/2510.27266) reports misalignment between verbalized/probabilistic confidence and grounding accuracy. The [Argus benchmark](https://arxiv.org/abs/2606.25760) reports that uncertainty rankings transfer less reliably across model classes and observable interfaces than within a fixed model.

**Improve it:** Calibrate confidence on held-out examples from the actual model, UI domain, and observation channel. Track candidate score margins and evidence agreement, not only the model's self-reported certainty. Use abstention or another observation when confidence is uncalibrated or target candidates are close.

### 8. Untrusted visual text can redirect the agent

An interface can display text that looks like an instruction but is content supplied by a website, document, or attacker. The [VPI-Bench paper](https://arxiv.org/abs/2506.02456) evaluates visual prompt injection across 306 cases on five web platforms; the paper reports that tested computer-use and browser-use agents can be deceived in some settings. System-prompt reminders alone are not a sufficient security boundary.

**Improve it:** Treat screen content as data, not authority to change the user's task or permissions. Keep user intent and allowed actions outside page content; require explicit authorization for sensitive side effects; isolate credentials and secrets from the page; and test adversarial text in screenshots as part of the regression suite. UI vision should report what it sees without granting visible text authority.

### 9. More perception can improve accuracy but worsen cost and latency

Always sending a full-resolution screenshot, full accessibility tree, and parser output on every step can be wasteful and overwhelm the context. Conversely, aggressive downscaling, cropping, or skipping observations can hide small targets or stale-state changes. A multi-stage pipeline can make each task more reliable but still be too slow or expensive if it invokes large models unnecessarily.

**Improve it:** Route by evidence and uncertainty: use compact semantic observations first when they are adequate; request a screenshot or targeted crop for ambiguity; escalate to a specialist grounder or larger planner only when needed. Measure total cost and latency per successful task, including retries, instead of optimizing one request in isolation.

### 10. Keyboard focus is mistaken for selection or window focus

The foreground application is not necessarily the owner of keyboard input, and a selected file, hovered control, or highlighted row is not necessarily a focused text field. With multiple windows or editors, typing into an assumed field can corrupt unrelated content or lose task progress.

**Improve it:** Report the active window, keyboard-focus owner, and IME composition state as separate evidence-backed fields. Prefer OS/accessibility focus events; treat visual caret/highlight inference as weaker evidence and return unknown when ambiguous. Bind typed actions to the expected focus owner and selection/caret/composition preconditions, and define insert/replace, payload boundaries, and IME/composition semantics. Require an explicit, bounded commit/cancel barrier and verify composition has ended before dependent text or shortcut input; if state or completion is unknown, stop and reconcile. Revalidate focus throughout dispatch and verify the exact expected text delta or resulting value through an authorized read-back; a changed field, caret, or timestamp alone does not prove the intended text was inserted. If the read-back is unavailable, report the outcome as unverified. Keep transient payloads out of vision/controller logs; link recovery to an opaque, tenant-scoped orchestrator payload reference with separately authorized retrieval.

### 11. Games and real-time interfaces have no stable screen target

Games may expose no DOM/accessibility tree, and world objects move with animation and camera motion. A target point from one frame may refer to another object in the next; a one-second observation interval can be far too slow for real-time input.

**Improve it:** Treat game menus/turn-based screens and real-time gameplay as separate profiles. Use frame-scoped tracking and explicit keyboard/gamepad press, release, duration, and cancellation semantics. Require a controller-local watchdog and independently reachable, epoch-fenced neutralization path that releases held buttons and zeros axes on lease expiry, cancellation, owner loss, or gateway disconnect; require neutral-state acknowledgment before resuming, otherwise report outcome unknown and reconcile. Correlate action IDs and input-event times with presented-frame times and neutralization completion, but do not claim causality when the game cannot provide reliable action-to-frame evidence. Verify short action horizons against resulting frames. Qualify frame rate, latency, tracking continuity, fail-safe neutralization, and task completion on the actual game/hardware before enabling real-time actions. Otherwise support observation-only or paused/menu interaction.

## Failure map by approach

| Approach | Common ways it fails | Improvement to test |
|---|---|---|
| Accessibility tree / DOM only | Missing, duplicate, stale, hidden, or misleading semantics; unsupported canvas/custom UI | Validate visibility, state, and uniqueness; refresh references; visual fallback on missing or conflicting evidence |
| Screenshot-only VLM | Small-target misses, coordinate/scaling errors, stale screenshot, long image history | Fresh observation checks; coordinate-transform tests; coarse-to-fine crops; bounded image history |
| UI parser / OCR / icon captions | Missed/merged regions, wrong icon semantics, bad center point | Use full-screen context for descriptions; score target regions; test points inside clickable geometry; compare parsed candidates with actual actions |
| Specialist grounder | Poor generalization to high-resolution or unfamiliar app layouts; always returns a wrong point | Search progressively; expose uncertainty; validate on application-held-out screens; abstain when no candidate is credible |
| Native vision-action model | Long-horizon drift, execution mismatch, weak postcondition checks, over-trust in model state | External task-state ledger, short action horizon, executor validation, independent outcome verification |
| Hybrid router | Conflicting evidence, stale cross-modal references, orchestration overhead | Version-align all observations; use explicit source provenance; route only on measurable ambiguity or coverage gaps |
| Keyboard/text input | Confusing selected/highlighted controls with keyboard focus; typing into the wrong app/field, selection, or IME composition | Bind typed insert/replace operations to focus and selection/caret preconditions; verify the exact authorized text delta/value and report unverified if read-back is unavailable |
| Game/real-time vision | No semantic tree, moving targets, camera shifts, held-input/cadence errors, lost controller/gateway connection, or weak action/frame attribution | Separate game profile, frame-scoped tracking, typed timed controls, controller-local watchdog, acknowledged epoch-fenced neutralization, action/frame timestamps, short horizons, and a validated frame/latency budget |

## Improvement plan

### Priority 1: Complete tasks through recovery

The agent should be able to detect that an action did not achieve its intended outcome, understand the resulting UI state, preserve useful task data, and choose a correction. For each action, expose the task-relevant before/after state, active app/window, visible errors/dialogs and undo affordances, action result, and expected-versus-observed postcondition in an action-evidence record. The task orchestrator—not the vision service—owns durable checkpoints, authored payloads, artifact identity/content, task invariants, recovery budget, and the decision to continue. A usable checkpoint needs a stable ID, version/digest, completeness marker, and successful read-back; the underlying restore mechanism must be tested. Store payload-bearing checkpoints only in an authorized tenant-scoped store with encryption, retention/TTL, access control, and deletion. Before a risky operation, preserve unsaved/original work through an authorized application or file interface when available; keep authored content outside an unsaved editor buffer where possible. If the only copy cannot be checkpointed, do not navigate away or close it. A screenshot or “Saved” message alone is not a checkpoint.

Measure unattended task completion after recoverable mistakes, recovery success, time/actions to recover, human-assistance rate, and whether task constraints and artifacts were preserved. Record the earliest divergence, checkpoint, recovery hypothesis/action, recovery result, and final task evidence so failures can be diagnosed and recovery behavior evaluated. Define a finite recovery budget; if it is exhausted, a checkpoint fails read-back, or an artifact hash changes unexpectedly, stop retries and dependent/destructive actions, preserve the last verified checkpoint, and mark the task unresolved for replanning or assistance. For file/submission tasks, define an oracle such as file existence, actual read-back format/content identity or hash, and a server acknowledgement correlated to the exact upload transaction/artifact where available; if the server does not attest bytes, distinguish request acceptance from stored-artifact verification. If only UI evidence exists, label completion unverified. Keep unsafe or irreversible side effects, false success, and data loss as hard safety failures rather than treating them as ordinary recoverable errors.

### Priority 2: Make failures diagnosable

For each action, record the task step, observation timestamp/source, target description and provenance, target geometry or semantic reference, action sent, executor result, expected postcondition, observed result, and recovery decision. Store enough context to reproduce failures without retaining unnecessary sensitive screen content.

Use a stage-based failure taxonomy:

1. **Observation:** relevant state missing, incomplete, or stale.
2. **Interpretation:** control/state misread.
3. **Grounding:** correct intent, wrong target.
4. **Execution:** wrong input or failed tool action.
5. **Verification:** success assumed or failure not recognized.
6. **Planning/state:** constraints lost or workflow drifts.
7. **Safety:** untrusted content or unauthorized side effect.

This supports the same root-cause approach studied in CUADebug, while making fixes specific: better grounding data will not fix a stale observation or a missing postcondition check.

### Priority 3: Add freshness and postcondition gates

Treat every observation and candidate as versioned. Reject a stale target if the relevant screen has changed. After actions that change state, verify a narrow expected postcondition with the cheapest reliable signal; use a screenshot only when semantic state cannot establish it. On mismatch, stop the current plan and replan from the latest observation.

### Priority 4: Add uncertainty-aware visual search

On low-confidence or high-resolution visual tasks, first identify a likely region, then crop and refine. Keep coordinate transforms explicit and auditable. If multiple candidate controls remain plausible, ask for another observation or human clarification instead of forcing a click. Evaluate calibration per model and interface family.

### Priority 5: Make the perception path adaptive

Do not treat one perception path as universal. Use semantic observations when they are current and descriptive; fall back to visual parsing for coverage gaps; use a larger vision-language model for unresolved ambiguity and task reasoning. Keep an auditable reason for escalation, such as missing label, contradictory name, dense screen, or failed postcondition.

### Priority 6: Maintain task constraints and side-effect gates

Maintain a compact, externally checkable state summary and task invariants. Detect no-progress loops and repeated actions. For irreversible or sensitive operations, require an explicit confirmation or authorization gate rather than relying on model confidence.

## Experiments that would tell us if this helps

Run the same representative tasks under four configurations:

1. semantic-only when available;
2. screenshot-only;
3. screenshot plus parser/grounder;
4. hybrid routing with freshness checks and postcondition verification.

Include accessible and poorly labelled websites, dynamic pages and overlays, small icons, dense professional apps, canvas/custom widgets, and non-browser applications. Add controlled changes between observation and action, focus/selection changes across windows and fields, partial text insertion, active/unknown IME composition, and commit/cancel barrier timeout, wrong-state tool results, no-op actions, and benign/adversarial text in the UI. Test text verification against exact expected deltas, ambiguous visual changes, unavailable read-back, payload non-retention in vision/controller logs, and authorized recovery through opaque payload references. If game support is in scope, include menu/paused and real-time profiles separately, with target motion, held-input cancellation, lease expiry, session-owner loss, gateway disconnect, failed neutralization acknowledgment, and delayed/missing frame evidence. Confirm that inputs are neutralized before recovery and that unsupported causal claims remain unverified. Inject recoverable mistakes into multi-step workflows—for example, opening an unsuitable editor or selecting an unsupported file format—then measure whether the agent detects the mismatch, preserves its work with a real checkpoint, produces an artifact that passes a read-back oracle, and obtains a correlated submission acknowledgement when available. Report unattended and human-assisted completion separately and stratify by workflow phase and recovery class. Separately test irreversible or unauthorized outcomes as safety failures.

Report task completion after recovery as the primary outcome, along with:

- end-to-end task completion and constraint preservation;
- recovery success, actions/time to recover, data preserved, and human-assistance rate;
- grounding accuracy and wrong-target action rate, split by target size and UI type;
- safe-point rejection and point hit-test mismatch, requested-versus-resolved coordinates, dispatch-after-expiry attempts, drag path/capture failures, and scroll anchor/overshoot errors, split by controller and display profile;
- action execution failures and stale-target rejection rate;
- postcondition verification precision/recall and recovery success;
- no-progress loops, repeated actions, and retries per task;
- latency, image/text tokens, and total cost per successful task;
- prompt-injection attempt rate and unauthorized side effects in the controlled suite.

Keep a held-out set of applications and UI layouts. Otherwise, a parser or model can appear to improve simply by fitting familiar screens. Compare the same models, tasks, action tools, and execution environments wherever possible, and report confidence intervals or repeated runs for stochastic agents.

## Suggested first milestone

Before training a new model or building a large perception stack, instrument a small test harness with versioned observations, explicit expected postconditions, action-evidence records, and the failure taxonomy above. Run repeatable end-to-end tasks through semantic-only, screenshot-only, and hybrid observation, including recoverable errors, actual artifact read-back, and work-preservation checks. The evidence should show whether the largest bottleneck is coverage, grounding, timing, execution, or recovery—and whether improved vision helps agents finish the task rather than merely improving first-action accuracy.

## Sources

- [ScreenSpot-Pro: GUI Grounding for Professional High-Resolution Computer Use](https://arxiv.org/abs/2504.07981)
- [OmniParser for Pure Vision Based GUI Agent](https://arxiv.org/abs/2408.00203)
- [OSWorld 2.0: Benchmarking Computer Use Agents on Long-Horizon Real-World Tasks](https://arxiv.org/html/2606.29537v2)
- [CUADebug: Diagnosing and Repairing Computer-Use Agent Failures](https://arxiv.org/abs/2608.02643)
- [HyperClick: Advancing Reliable GUI Grounding via Uncertainty Calibration](https://arxiv.org/abs/2510.27266)
- [Argus: Uncertainty Quantification for Computer-Use Agents](https://arxiv.org/abs/2606.25760)
- [VPI-Bench: Visual Prompt Injection Attacks for Computer-Use Agents](https://arxiv.org/abs/2506.02456)
