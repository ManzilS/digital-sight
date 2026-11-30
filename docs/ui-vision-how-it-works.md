# How leading UI-vision approaches work

**Research snapshot: 27 November 2026.** This document explains the mechanisms behind the examples in the [shortlist](ui-vision-examples.md) and how they fit together into a reliable agent.

## 1. Semantic browser observation: ARIA snapshots and references

### Observation

A browser automation layer inspects the current page and serializes accessible nodes as a tree: roles (button, textbox, link), accessible names, values, and hierarchy. An agent sees a compact representation such as a named button nested in a dialog, rather than needing to infer its target from a full-screen image.

### Grounding and action

The agent picks a node by its current role/name or a reference assigned during the snapshot. The browser automation runtime resolves that node and performs an action such as click or fill. This avoids estimating screen coordinates for a semantic control.

### Refresh and failure handling

The page can rerender, navigate, open a dialog, or change which elements are actionable. References should be treated as short-lived; take a fresh snapshot after changes that can invalidate the observed page state. If a target is missing or ambiguous, inspect a smaller subtree, use a screenshot, or fall back to another observation path.

### When it fits

Use this path when browser roles and accessible names correctly describe the live controls. It is usually the most direct route for forms, links, buttons, and menus on well-structured pages. It is not a substitute for vision on canvas, custom-rendered widgets, or non-browser applications.

See [Playwright's ARIA snapshot guide](https://playwright.dev/docs/aria-snapshots) and [Playwright MCP snapshot guide](https://playwright.dev/mcp/snapshots).

## 2. Screenshot-first action loop: computer-use APIs and native agents

### Basic loop

1. Capture the current screen and send it with the task and available action schema.
2. The model interprets the visible state and returns an action: click/coordinate, keypress, text, scroll, drag, wait, or request another observation.
3. A client-side executor validates and performs the action in the browser or desktop environment.
4. Capture a new state after the action and return it to the model.
5. Continue until the goal is verified or the agent stops.

The [OpenAI computer-use guide](https://developers.openai.com/api/docs/guides/tools-computer-use) and [Anthropic computer-use guide](https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool) describe this general shape. [UI-TARS](https://arxiv.org/abs/2501.12326) is a research example of a model purpose-trained to perceive screenshots and produce GUI interactions.

### Why it is general

The observation is the rendered screen, so the agent does not need a page DOM or control labels. This reaches across browsers, desktop applications, and custom UIs when the environment can capture and control them.

### Reliability requirements

- Coordinates must be mapped correctly if image size differs from the display size.
- The executor should constrain actions to the intended screen/session and enforce any required safety policy.
- The model must receive fresh state after transitions; do not continue a stale coordinate plan after a window or layout changes.
- The loop needs success checks. A successful click call does not prove that the correct action happened.
- Long histories need image retention/compaction policy. Repeated high-resolution screenshots can dominate cost and context.

### Efficiency options

Capture only when the screen may have changed; send a crop for a localized ambiguity; use image resizing only when coordinate scaling is well-defined; retain recent observations rather than the entire image history; and use cheap state checks for routine transitions. Each optimization should be measured because aggressive downscaling or sparse observation can hurt target localization or miss a failed action.

## 3. Visual parsing: OmniParser-style candidate regions

### Parse

The parser consumes a screenshot and produces a list of likely interactive regions. An interactable-region detector proposes boxes; an icon-captioning model can associate an icon with a short semantic description. The resulting candidates can be represented as label + bounding box + confidence.

### Select and execute

The planner matches the user's instruction to one candidate. The executor maps a candidate's box to a click point (often its center) or another supported interaction. The next observation verifies whether the intended state change occurred.

This is the core design in [OmniParser](https://www.microsoft.com/en-us/research/articles/omniparser-for-pure-vision-based-gui-agent/): a structured screen representation is built from pixels without requiring the source HTML or Android view hierarchy.

### Trade-offs

The parser narrows the grounding problem from "guess any pixel" to "choose a plausible visible control." It can fail when detection omits a control, combines overlapping controls, or assigns an incorrect icon description. Keep both the original screenshot and candidate geometry available so uncertainty can be resolved instead of blindly trusting a caption.

## 4. Specialist grounding: instruction to point or box

A grounding model receives an image and a phrase such as "open the export menu," then predicts a point, bounding box, or ranked region. The caller converts that output into an action. Unlike a full GUI agent, a grounder need not plan the whole task or decide what action the task requires.

[SeeClick](https://arxiv.org/abs/2401.10935) studies GUI grounding with pretraining and the ScreenSpot benchmark. [ScreenSpot-Pro](https://arxiv.org/abs/2504.07981) shows why professional high-resolution UIs are especially challenging: targets can be small relative to the full image and span varied applications and operating systems.

For small targets or dense screens, use a coarse-to-fine pattern: identify a relevant region, crop/zoom it, localize within the crop, then transform coordinates back into screen space. [ScreenSpot-Pro's ScreenSeekeR method](https://arxiv.org/abs/2504.07981) is one research example of iterative visual search improving grounding on that benchmark. Preserve offsets and scale factors explicitly; a coordinate transform error can turn a correct prediction into a wrong click.

## 5. Set-of-Mark (SoM): visual candidates with explicit IDs

Set-of-Mark takes a screenshot, detects candidate regions, and draws a distinct visible marker and ID on each. The model reasons over the annotated image and returns an ID instead of free-form coordinates. The runtime maps that ID back to the corresponding detected box.

This makes selection a finite-choice problem and can reduce coordinate slips. AndroidWorld describes using Set-of-Mark images alongside screenshot and accessibility observations in its agent evaluation ([paper](https://arxiv.org/abs/2405.14573)). Marker overlays can clutter dense screens, and the system still depends on good candidate detection and ID-to-box mapping.

## 6. UI-aware visual efficiency: ShowUI

[ShowUI](https://arxiv.org/abs/2411.17465) represents a screenshot using UI regions and their relationships, then uses that structure to guide visual-token selection. The goal is to avoid spending equal attention on redundant visual patches while preserving information relevant to interaction. Its paper also describes streaming vision-language-action sequences, combining observations and action history during training.

This is an architectural idea, not a drop-in guarantee that any agent will use fewer inference tokens. Actual savings depend on the backbone, image encoder, resolution, batching, and serving setup. Compare total latency and cost per completed task, not only the number of selected patches or training speed reported in a paper.

## A practical hybrid pipeline

```text
User goal
   |
   v
Observe current state
   |-- browser/native semantic tree available and useful? -- yes --> compact semantic candidates
   |                                                            |
   no                                                           v
   |                                                   resolve target + act
   v                                                            |
Screenshot --> parser/grounder --> candidates -----------------+
   |                                                            |
   +-- ambiguity or visual context needed --> crop/vision model -+
                                                                |
                                                                v
                                                     execute bounded action
                                                                |
                                                                v
                                               verify postcondition on fresh state
                                                  | success       | uncertain/fail
                                                  v               v
                                                  done       re-observe/recover
```

The semantic and visual branches should be available according to capability, not a brittle assumption that every website has a good DOM or every desktop app has a usable accessibility tree.

### Recommended contracts between components

- **Observation:** timestamped state, source type, viewport dimensions, and relevant tree/screenshot content.
- **Candidate:** human-readable description, source, bounds or semantic reference, confidence, and observation/version ID.
- **Action:** explicit target candidate, action type, arguments, and guardrails. Reject stale references and invalid/out-of-bounds coordinates.
- **Expected result:** a checkable postcondition, such as a dialog appearing, a value changing, or navigation completing.
- **Outcome:** confirmed success, recoverable failure, or unresolved ambiguity. Do not equate "input sent" with "task succeeded."

## How to compare the approaches

Run the same task set through semantic-only, screenshot-only, parser/grounder, and hybrid configurations. Use a mix of accessible and inaccessible websites, dynamic pages, canvas/custom widgets, and real desktop/mobile apps. For every run, collect:

- end-to-end task completion and postcondition correctness;
- element-grounding accuracy and wrong-target action rate;
- recovery success after a stale target or unexpected state;
- image/vision tokens, text tokens, wall-clock latency, and cost per successful task;
- failures separated by perception, grounding, action execution, and verification.

Use grounding suites such as [ScreenSpot-Pro](https://arxiv.org/abs/2504.07981) alongside executable suites such as [OSWorld](https://arxiv.org/abs/2404.07972), [AndroidWorld](https://arxiv.org/abs/2405.14573), and [WebArena](https://arxiv.org/abs/2307.13854). A single successful click, locator test, or grounding score is not sufficient evidence of reliable computer use.
