# UI-vision efficiency ideas catalog

**Research snapshot: 27 November 2026.** This is a broad, source-linked catalog of ideas for making computer-use agents more efficient. It draws on GUI-agent surveys, research papers, benchmark studies, and implementation guidance. It cannot literally include every idea ever published or posted online; the aim is to collect the main design families, useful variants, and even plausible but unproven experiments in one expandable document.

Here, "efficient" means the total resources needed to **complete a task correctly**: model and tool cost, latency, vision/text tokens, action count, retries, and human intervention. A shortcut that lowers token count but increases wrong clicks may be a net loss.

Evidence labels:

- **Measured:** evaluated quantitatively in a paper, benchmark, or technical report; results remain specific to that setup.
- **Published design:** a method is described, but the result is not necessarily a controlled production comparison.
- **Practice:** engineering guidance from tool or platform documentation.
- **Idea:** a plausible experiment without strong evidence that it generalizes.

## 1. Choose the cheapest interaction surface that can safely do the job

| Idea | How to use it | Efficiency benefit | Failure mode / caveat | Evidence |
|---|---|---|---|---|
| Prefer a task API or application API over UI when allowed | If the requested outcome is data retrieval or a supported app operation, call the documented API instead of clicking through screens | Fewer observations and actions; deterministic inputs/results | Not appropriate when the task requires testing the UI, reproducing a user's visual workflow, or respecting an interaction-only boundary; APIs can have different permissions/semantics | Published design; see [CoAct-1](https://arxiv.org/abs/2508.03923) |
| Use code/CLI for structured subproblems and GUI for visual ones | Route file manipulation, calculations, and data transformations to code; keep GUI for visual verification and interface-only operations | Avoids long low-level click sequences for operations better expressed as structured data | Shell/code may be disallowed, nonportable, or less faithful to the UI; incorrect routing can alter unintended data | Measured/design; [CoAct-1](https://arxiv.org/abs/2508.03923), [Hybrid Computer Use](https://arxiv.org/abs/2610.41432) |
| Use browser DOM or accessibility actions when valid | Find controls by role, accessible name, text, or current element reference, then interact through browser automation | Avoids pixel localization and can return compact observations | Missing names, custom rendering, canvas, stale nodes, or hidden elements undermine the route | Published design; [BrowserGym](https://arxiv.org/abs/2412.05467), [Playwright ARIA snapshots](https://playwright.dev/docs/aria-snapshots) |
| Use OS accessibility/UI automation APIs | Query native control roles, names, bounds, and actions via platform accessibility APIs | Replaces visual guessing with structured native targets | Platform-specific coverage; applications may expose incomplete or incorrect trees | Published design; [OSWorld](https://arxiv.org/abs/2404.07972) documents multiple platform accessibility interfaces |
| Give each task a channel-selection policy | Start with the narrowest reliable source; request pixels, OCR, or another tree only when needed | Avoids paying for every modality at every step | Router errors or excessive checks can offset savings; confidence needs calibration | Published design; [Efficient GUI Agents survey](https://arxiv.org/abs/2609.02309) |

## 2. Make observations smaller and more relevant

### Structured observations

1. **Retrieve only relevant accessibility-tree lines.** Search by task terms, roles, and recent interaction context; pass the matching subtree rather than the entire page. [FocusAgent](https://arxiv.org/abs/2510.03204) reports reducing AX-tree observation size by over 50% while maintaining comparable performance on its web benchmarks. A retriever that reads the entire tree and then sends a pruned tree can erase the token savings.
2. **Filter by role, state, visibility, and actionable status.** Omit hidden nodes, decorative text, and irrelevant attributes; retain labels, bounds, disabled/selected state, and relationships that explain the task.
3. **Scope snapshots to the relevant region.** Inspect a dialog, form, menu, or current subtree rather than serializing the whole document.
4. **Use candidate lists and stable IDs.** Give the model a bounded set of relevant elements with ephemeral references; ask it to select one instead of generating arbitrary selectors or coordinates.
5. **Use text search before full tree traversal.** Locate a likely control by label or accessible name and fetch surrounding structure only when needed.
6. **Prune page history dynamically.** Keep the goal, constraints, current state, and relevant recent actions; drop unrelated old page content. BrowserGym's [DynamicPrompting](https://arxiv.org/abs/2412.05467) explores shrinking observations to a token budget.
7. **Keep a compact task-state ledger.** Store completed steps, current page/state, constraints, and expected next transition instead of replaying the full transcript. Use a summary that can be checked against the live UI.
8. **Separate durable knowledge from live references.** Store reusable instructions and learned app behavior, but never treat an old element ID or coordinate as live after a state change.

### Visual observations

9. **Downscale full-screen screenshots for coarse understanding.** Use a low-cost overview to determine layout and likely region, then zoom only where precision matters. Always track the image-to-display coordinate transform.
10. **Crop to a region of interest.** Focus the model on the relevant dialog, toolbar, table, or candidate group rather than repeatedly sending an entire desktop.
11. **Use global-to-local, coarse-to-fine search.** First propose a region, then crop/enlarge it, then localize the control. [ScreenSeekeR](https://arxiv.org/abs/2504.07981), [GUI-Lens](https://arxiv.org/abs/2608.03270), and [GUI-Eyes](https://arxiv.org/abs/2601.09770) explore progressive/active visual perception. A wrong initial crop can discard the target.
12. **Zoom only when uncertain.** Use disagreement among candidate locations, low confidence calibrated on held-out data, small target size, or dense layout as a trigger. [UI-Zoomer](https://arxiv.org/abs/2604.14113) studies uncertainty-driven zoom rather than zooming every screenshot.
13. **Add OCR and coordinate references.** OCR can expose text and clickable candidate bounds to a VLM, making fine localization more manageable. It can miss text, merge adjacent labels, or include non-clickable text.
14. **Detect interactive regions before reasoning.** A detector can return boxes and likely actionability; the planner chooses among these proposals. Treat detector output as a candidate list, not truth.
15. **Caption icons locally but preserve screen context.** Short icon descriptions help, but cropping an icon too tightly can hide its function from nearby labels and layout.
16. **Use Set-of-Mark (SoM) overlays.** Label candidate boxes with IDs; ask the model to return the ID, then map it back to bounds. This can prevent coordinate slips but can clutter screens or overwhelm a weak detector.
17. **Use spatial neighborhoods as context.** Pair element text/roles with nearby rendered controls, grouping, and geometry. [Dual-View Visual Contextualization](https://arxiv.org/abs/2402.04476) evaluates this for web element ranking.
18. **Train a specialist GUI grounder.** Map instruction + screenshot to a point/box using GUI-specific examples; keep task planning separate if that lets each stage be evaluated independently.
19. **Use multi-scale vision encoders or high-resolution branches.** Reserve fine visual detail for small icons/text while keeping a coarse global representation for layout. This can cost more compute than selective crops if applied to every screen.
20. **Remove redundant whitespace/patches.** UI-aware token selection can reduce processing while preserving screen structure. [ShowUI](https://arxiv.org/abs/2411.17465) reports a 33% reduction in redundant visual tokens during training with its UI-guided selection method; training results do not guarantee inference savings in another stack.

## 3. Reuse temporal information instead of paying to re-see everything

21. **Send a fresh screenshot only at meaningful state boundaries.** Examples: after navigation, a dialog, a submit, a scroll that changes the target, or an unexpected result. Do not recapture after an action that provably leaves state unchanged.
22. **Use event-driven observation.** Wait for navigation, a DOM mutation, a dialog, an accessibility event, or a known app-ready condition rather than sleeping a fixed number of seconds.
23. **Use adaptive waiting.** A lightweight watcher can detect when an interface is ready and return the latest screen. [WAITLENS](https://arxiv.org/abs/2610.32482) studies screenshot-based readiness prediction instead of fixed waits.
24. **Use a proactive low-cost screen watcher for dynamic UIs.** Detect when the screen changes enough to invalidate an action, interrupt a stale plan, or wake the planner when an animation settles. [NIGHTWATCH](https://arxiv.org/abs/2611.28947) reports lower wasted/non-reasoning time while preserving success in its tested environments. A pixel-only diff is not enough: benign refreshes and meaningful target movement must be distinguished.
25. **Compare before/after screenshots locally.** Use pixel or perceptual diff to identify changed areas and send only those crops to the model. This is cheaper than two full-image analyses but can miss semantic changes with small visual differences.
26. **Compress screenshot history by temporal redundancy.** Preserve the first image and only new/changed visual patches from later frames. [ReVision](https://aclanthology.org/2026.findings-emnlp.2180/) reports 46% average token reduction with a 3% success improvement over its no-drop baseline across its evaluated tasks. Patch dropping needs training/validation so relevant changed regions are not discarded.
27. **Keep a short image window, not the whole raw trajectory.** Summarize older state as text/events and retain only recent images needed for current grounding.
28. **Track freshness explicitly.** Bind coordinates, element references, viewport size, and relevant state version to the observation that created them; invalidate them after scrolling, resizing, navigation, or layout change.
29. **Use a cheap pre-action stale-target guard.** Compare the candidate's local region or semantic state to the current screen before a delayed/high-impact action. Only replan if the target or its context moved.

## 4. Reduce repeated model, token, and tool overhead

30. **Route easy steps to a small model and hard steps to a strong model.** Use a cheap difficulty estimate or small-model confidence probe, then escalate when the target is ambiguous, high-risk, or out of distribution. [Adaptive VLM Routing](https://arxiv.org/abs/2603.12823) reports projected cost savings up to 78% while remaining within 2 percentage points of its all-large-model baseline; this is specific to its methods and benchmark.
31. **Use a local OCR/detector before a hosted VLM.** Let fast local models handle text extraction and candidate boxes; call the larger model for intent matching or unresolved ambiguity.
32. **Cache stable prompt prefixes.** Keep system guidance, tool schemas, and stable task context in an unchanged prefix where the model API supports prompt caching. Avoid needlessly rewriting the shared prefix every turn. See [OpenAI prompt caching](https://developers.openai.com/api/docs/guides/prompt-caching).
33. **Use compact tool definitions and load tools only when relevant.** Large tool schemas consume context even when unused. Avoid presenting unrelated actions to the model.
34. **Prune stale conversational history in batches.** Keep the recent state and a compact summary; prompt caching may favor stable-prefix strategies, so measure the tradeoff rather than deleting one message on every call.
35. **Avoid asking a large model to narrate every screen.** Request structured target candidates, state changes, or a concise decision when that is enough.
36. **Use bounded retries and deterministic checks first.** A fast state predicate, element visibility check, or expected text match may resolve a postcondition without another multimodal reasoning pass.
37. **Parallelize independent work only.** OCR, screenshot capture, or environment readiness checks can sometimes run concurrently; UI actions that depend on the result of earlier actions generally cannot be safely parallelized.
38. **Stream or reuse model sessions where supported.** Reuse conversation state and cached prefixes instead of resending unchanged task instructions and tool declarations.
39. **Quantize, distill, or deploy a smaller specialized model.** Smaller visual models can reduce inference latency/cost, but must be evaluated on screen sizes and app categories where their grounding quality may degrade.
40. **Use token/latency budgets per task.** Stop or switch strategy when the expected cost of more reasoning exceeds the value; include retries and failures in the budget.

## 5. Reduce unnecessary actions

41. **Prefer keyboard navigation and shortcuts for small or hard-to-hit controls.** Tab/Shift-Tab, Enter, Escape, menu shortcuts, and direct text entry can replace multiple coordinate clicks when focus order is reliable. [AWS computer-use guidance](https://docs.aws.amazon.com/appstream2/latest/developerguide/agent-access-best-practices.html) recommends keyboard shortcuts for small targets and scrolling.
42. **Batch deterministic action sequences.** If the next several actions are safe and the layout will not change, execute them in order and return one observation at the meaningful boundary. Stop at the first failure and reobserve. Batching saves round trips but increases stale-state risk.
43. **Batch only across stable substeps.** A batch should end on the screen the model must reason about. Do not batch through dialogs, destructive actions, unexpected navigation, or approval gates without checks.
44. **Use high-level actions instead of primitive clicks.** "Fill this form", "select this menu item", or a reusable routine can compress action planning, if its preconditions and outcome are checked.
45. **Compile repeated workflows into reusable skills or scripts.** Learn a successful sequence and invoke it again with parameters rather than rediscovering it every time. [SkillWeaver](https://arxiv.org/abs/2504.07079) synthesizes browser skills as reusable APIs; [PolySkill](https://arxiv.org/abs/2510.15863) separates abstract skill intent from site-specific implementations.
46. **Use state-machine memory for known apps.** Record UI states, available operations, and transitions; synthesize a program for a known task and fall back to reactive control when an expected transition fails. [ActionEngine](https://arxiv.org/abs/2602.20502) reports large reductions in calls, latency, and cost for tested WebArena workflows.
47. **Reuse procedures with preconditions and recovery branches.** A macro should check the current screen, identify its target, and verify results; fixed-coordinate replay is not a robust skill.
48. **Keep apps in a consistent layout when the environment is controllable.** Maximize the window, set a stable zoom/resolution, and avoid moving the target UI. This reduces scrolling and coordinate changes. Do not assume a user-facing agent can alter the user's preferred environment.
49. **Avoid idle fixed sleeps.** Use readiness signals, limited polling, or a watcher; return to the planner when the UI is actually ready.
50. **Detect repeated/no-progress actions.** If state is unchanged after an action, do not repeat it blindly; inspect focus, enabled state, errors, or target freshness.
51. **Use backtracking and rollback where possible.** Keep reversible steps reversible, track checkpoints, and return to the last known-good state rather than cascading after an early error.
52. **Use an independent verifier for costly steps.** Verify a saved file, submitted value, or changed record using a cheap observable state before continuing; verification costs a step but can prevent expensive full-task failures.

## 6. Improve the model and its training data

53. **Pretrain or fine-tune on GUI grounding examples.** Train on screenshot/instruction/target-coordinate or target-box triples, with a mix of web, desktop, and mobile interfaces. [SeeClick](https://arxiv.org/abs/2401.10935), [OS-Atlas](https://arxiv.org/abs/2410.23218), and [JEDI](https://arxiv.org/abs/2505.13227) explore large-scale GUI grounding data and specialization.
54. **Train action and perception jointly where useful.** A native vision-language-action model can learn screen-to-action mappings; retain separate evaluators for grounding versus task planning.
55. **Collect trajectories from actual execution, not only static screenshots.** Include initial state, action, resulting state, and outcome so training teaches consequences and recovery.
56. **Generate synthetic tasks/screens from application state.** Sample UI states, labels, layouts, and tasks; automatically create grounding annotations where rendering/tool instrumentation gives reliable boxes.
57. **Use data flywheels and self-exploration carefully.** Explore apps to collect trajectories, filter invalid transitions, deduplicate near-identical screens, and verify task outcomes before training on them. [UI-TARS-2](https://arxiv.org/abs/2509.02544) and [UI-Oceanus](https://arxiv.org/abs/2604.02345) describe scalable data-generation/training approaches.
58. **Train on near-misses and failed actions.** Keep examples where a plausible wrong target was selected, a click was stale, or an action had no effect. Use preference learning or corrected trajectories to penalize the actual failure, not just reward successful final traces.
59. **Use step-level and outcome-level rewards together.** Dense local feedback helps grounding; task completion rewards preserve the overall goal. Poorly designed rewards can encourage shortcut actions that look locally correct but violate constraints.
60. **Balance text, icon, layout, and manipulation data.** A model trained mostly on text labels may still fail on unlabeled icons, spatial relationships, and fine motor interaction.
61. **Train uncertainty and abstention, not only point accuracy.** Teach the agent when multiple targets are plausible and when another observation or human is required.
62. **Use held-out apps and layout variants.** Randomized themes, sizes, scroll positions, and dynamic content help expose overfitting to familiar pixels.

## 7. Change the planning architecture

63. **Split perception, planning, grounding, acting, and verification into testable roles.** Specialization can identify whether the bottleneck is understanding the task, choosing the target, or executing input.
64. **Use a hierarchical planner.** Convert the request into milestones, then reason locally at each transition instead of planning every coordinate for the entire workflow up front.
65. **Plan only a short horizon.** Execute a few actions, inspect the resulting state, and replan; avoid long brittle coordinate scripts on dynamic screens.
66. **Use a world model to predict action outcomes.** Predict which actions open a dialog or change a value, then select an action with a useful expected effect. This is promising for planning but model errors can compound; validate predictions against the real UI. See [Computer-Using World Model](https://arxiv.org/abs/2602.17365).
67. **Separate reusable workflow logic from site-specific implementations.** Keep the intent ("search catalog") stable while binding it to the current site's controls.
68. **Route between GUI and programmatic agents.** Use GUI for visual evidence and app-specific interactions; use a code executor for structured manipulations where permitted. [CoAct-1](https://arxiv.org/abs/2508.03923) and [Hybrid Computer Use](https://arxiv.org/abs/2610.41432) study this.
69. **Use multi-agent designs only when work is genuinely separable.** A planner, visual grounder, and executor can be parallelized or specialized, but coordination and duplicated context often cost more than one agent.
70. **Use an "easy path" for routine decisions.** A small deterministic policy can handle scrolling, waiting, standard fields, or simple button activation; send novel or ambiguous cases to the larger planner.
71. **Compile known workflows into deterministic plans, with a reactive patcher.** The efficient path runs without repeated LLM reasoning; unexpected state triggers fallback, diagnosis, and an update to the reusable workflow.

## 8. Unusual, weak, or speculative ideas worth testing

These are deliberately included because the goal is to collect ideas, not to imply endorsement.

72. **Ask two or more models to vote on the target.** Could reduce random grounding errors; doubles or multiplies model work and correlated models may agree on the same mistake.
73. **Sample several coordinate predictions from one model and use consensus.** Cheap compared with multiple providers in some setups; can still be confidently wrong and sampling may add latency.
74. **Ask a model to describe the screenshot in natural language before acting.** May make layout easier to discuss; adds a call and introduces a lossy paraphrase between image and action.
75. **Use OCR-only control.** Excellent for text-heavy forms and menus; fails on icons, unlabeled controls, styling/state, and similar duplicate labels.
76. **Use color/edge/template matching for standard controls.** Very fast and deterministic on fixed layouts; brittle to themes, scaling, anti-aliasing, and localization.
77. **Use fixed coordinates or replayed mouse paths.** Extremely cheap in a controlled kiosk or frozen application; usually the most fragile choice under layout, window, or content changes.
78. **Capture a screenshot after every primitive action.** Simple and safe for debugging; can dominate latency and input cost when the UI state did not materially change.
79. **Never capture screenshots; rely entirely on tree/DOM.** Efficient when semantics are complete; impossible to solve visual-only tasks and blind to rendered context not represented in the tree.
80. **Always send all screenshots and all history.** Preserves context but can exhaust context and compute on repeated content. Use temporal pruning or a bounded image window instead.
81. **Drop all previous screenshots after each turn.** Saves context, but loses useful visual history and may destroy prompt-cache reuse; keep the minimum useful history and test the cache tradeoff.
82. **Use video instead of still screenshots.** Can reveal animation and transient state; costs many more frames/tokens and can add irrelevant temporal noise. Sample frames only when motion matters.
83. **Use audio/UI sound as extra state.** Could detect notification or task completion; adds complexity/noise on visually sufficient tasks. [OmniGUI](https://arxiv.org/abs/2605.18758) finds task-irrelevant environmental modalities can interfere in its evaluated setting.
84. **Make the application adapt its UI for the agent.** App owners can expose accessible names, stable test IDs, semantic APIs, automation affordances, or agent-specific layouts. This can be very effective in owned software, but is unavailable for arbitrary third-party apps and must not hide state from users.
85. **Ask the user whenever confidence is low.** Safer than guessing on ambiguous, high-impact actions; inefficient if confidence is poorly calibrated or questions are asked for routine reversible steps.
86. **Take a second screenshot immediately before every click.** Reduces stale-target risk in rapidly changing UIs; wasteful in stable interfaces. Trigger it based on freshness, action risk, and detected change.
87. **Use change heatmaps to crop the model's next observation.** Good for detecting dialogs or altered regions; can miss a target that did not change but is newly relevant.
88. **Use a visual hash to skip identical screens.** Very cheap for exact repeats; harmless animations and cursor movement defeat naïve hashes, while small important changes can be missed by perceptual hashing.
89. **Explore an app ahead of time and build a map of screens.** Useful for stable internal applications; costly to build and maintain for arbitrary dynamic websites.
90. **Use a fixed "standard desktop" resolution/layout.** Can reduce coordinate variability in controlled deployments; inappropriate when the agent must adapt to users' actual displays.
91. **Give the model a giant image atlas of every possible control.** Might help a narrow app; wastes context and can increase confusion when visual designs are similar.
92. **Use generative image editing to simplify a screenshot before perception.** Could magnify/reduce clutter; risks altering or hallucinating the target. Never execute against a modified image unless its coordinate mapping and target fidelity are verified against the original.

## Suggested practical stack

For a new system, a reasonable first experiment—not a universal answer—is:

1. **Select the execution channel:** supported API/code when allowed, semantic tree for valid controls, visual path for the rest.
2. **Use cheap observations first:** filtered AX/DOM or a low-cost screenshot overview with OCR/region proposals.
3. **Escalate only on uncertainty:** obtain a crop, high-resolution view, specialist grounder, or larger VLM when candidates are ambiguous or visually grounded.
4. **Bind targets to fresh state:** keep viewport, observation version, semantic ref, and coordinate transforms together.
5. **Batch only safe actions:** use keyboard shortcuts or reusable routines when preconditions hold; stop the batch at state changes that need reasoning.
6. **Verify outcomes cheaply:** use a semantic predicate or local state check; use a new screenshot if the cheap check cannot establish success.
7. **Reuse learned work:** prompt caching, compact state summaries, well-tested skills, and app-state graphs for repeated tasks.
8. **Measure end-to-end:** track task success, wrong-target rate, actions, tool calls, model tokens, latency, retries, and cost per successful task.

This combines selective reading, global-to-local visual computation, recoverable memory, verification-aware control, and hybrid execution—the recurring themes identified in the [Efficient GUI Agents systems survey](https://arxiv.org/abs/2609.02309).

## Reading list

- [GUI Agents: A Survey](https://aclanthology.org/2025.findings-acl.1158/)
- [Efficient GUI Agents: A Systems Survey of Observation, Memory, Action, and Runtime Optimization](https://arxiv.org/abs/2609.02309)
- [FocusAgent: Simple Yet Effective Ways of Trimming the Large Context of Web Agents](https://arxiv.org/abs/2510.03204)
- [ShowUI: One Vision-Language-Action Model for GUI Visual Agent](https://arxiv.org/abs/2411.17465)
- [ReVision: Scaling Computer-Use Agents via Temporal Visual Redundancy Reduction](https://aclanthology.org/2026.findings-emnlp.2180/)
- [GUI-Lens: Enabling Precise GUI Grounding for Off-the-Shelf VLMs via Coarse-to-Fine Cropping](https://arxiv.org/abs/2608.03270)
- [GUI-Eyes: Tool-Augmented Perception for Visual Grounding in GUI Agents](https://arxiv.org/abs/2601.09770)
- [UI-Zoomer: Uncertainty-Driven Adaptive Zoom-In for GUI Grounding](https://arxiv.org/abs/2604.14113)
- [Adaptive VLM Routing for Computer Use Agents](https://arxiv.org/abs/2603.12823)
- [Don't Sleep, Keep Watch: Proactive Perception for Computer-Use Agents](https://arxiv.org/abs/2611.28947)
- [WAITLENS: Temporal VLM-Based Adaptive Waiting for Industrial GUI Testing Agents](https://arxiv.org/abs/2610.32482)
- [ActionEngine: From Reactive to Programmatic Web Agents via State Machine Memory](https://arxiv.org/abs/2602.20502)
- [SkillWeaver: Web Agents can Self-Improve by Discovering and Honing Skills](https://arxiv.org/abs/2504.07079)
- [PolySkill: Learning Generalizable Skills Through Polymorphic Abstraction](https://arxiv.org/abs/2510.15863)
- [CoAct-1: Computer-using Multi-Agent System with Coding Actions](https://arxiv.org/abs/2508.03923)
- [Computer-Using World Model](https://arxiv.org/abs/2602.17365)
- [OpenAI prompt caching](https://developers.openai.com/api/docs/guides/prompt-caching)
- [AWS computer-use best practices](https://docs.aws.amazon.com/appstream2/latest/developerguide/agent-access-best-practices.html)
