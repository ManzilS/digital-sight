# UI vision landscape for computer-use agents

**Research snapshot: 27 November 2026.** This is a technical landscape, not a claim that one model or interface works everywhere. Published benchmark scores are tied to the benchmark, model version, prompting, action space, and evaluation setup used by each paper.

## The problem

A computer-use agent needs to turn a user's intent into an action on the *current* interface, then establish whether the action had the intended effect. This involves several capabilities that are often conflated:

1. **Perception:** What is present, and how is the interface organized?
2. **Grounding:** Which visible or semantic element corresponds to the user's words?
3. **Action:** What input should be sent, and to which target?
4. **Verification:** Did the state change as expected?

A system can reason well about the task and still fail at locating a small or ambiguous control. The [UI-Vision benchmark](https://arxiv.org/abs/2503.15661) separates element grounding, layout grounding, and action prediction; its results emphasize that strong action reasoning alone does not solve visual grounding. This distinction matters when diagnosing reliability: "the model chose the wrong action" and "the model chose the right action on the wrong control" need different fixes.

## The main perception approaches

| Approach | What the agent receives | Strengths | Failure modes |
|---|---|---|---|
| Accessibility tree / semantic UI tree | Roles, accessible names, values, hierarchy, and sometimes bounds | Compact; meaningful labels and roles can make target selection and interaction direct | Missing or inaccurate labels, custom-rendered controls, canvas, some remote/virtualized interfaces, and platform-specific API coverage |
| Browser DOM / locator interface | HTML elements, roles, text, attributes, and actions through browser automation | Rich and efficient on instrumentable web pages; actions can target elements rather than screen coordinates | DOM is not the whole rendered UI; hidden/offscreen/stale nodes, overlays, custom controls, and inaccessible or non-browser surfaces can mislead |
| Screenshot to general vision-language model | Pixels plus a task; commonly an action or coordinate response | Works across apps and operating systems without requiring app instrumentation; sees visual layout and styling | High-resolution visual input and repeated observation can cost time/tokens; coordinate grounding is brittle; small icons, dense layouts, and scaling are difficult |
| Screenshot plus UI parser / grounding model | Pixels parsed into candidate regions, labels, or target coordinates | Retains coverage of visually rendered interfaces while making target selection more structured | Adds a model or preprocessing stage; misses/incorrect regions remain possible; detected region labels may be semantically wrong |
| Combined semantic and visual observations | A compact tree plus screenshots/crops or visual candidate regions | Lets each channel compensate for the other's gaps; supports selective fallback | More orchestration and validation; naïvely sending every representation every step can erase efficiency gains |

These are not mutually exclusive product categories. A practical agent can use a DOM or accessibility tree as a fast source of candidates and actions, while using pixels to resolve ambiguity, find unlabelled controls, or handle non-DOM surfaces.

### Accessibility and DOM are useful, not universal

Accessibility interfaces expose a machine-readable account of controls designed primarily for assistive technology. Browser automation can also inspect the DOM and provide role- and text-based locators. Both are substantially more actionable than raw pixels when the app exposes reliable semantics.

Their limitation is coverage, not that they are inherently fragile. Some custom interfaces do not provide useful semantics; canvas and remote desktop surfaces may expose little or no target structure; and a semantic tree can describe an element without explaining its visual grouping or state. Web content can also change between observations. [Playwright's ARIA snapshots](https://playwright.dev/docs/aria-snapshots) are a structured representation of the current accessibility tree, not a promise that the tree is complete or that a saved snapshot is a durable locator. Treat IDs/references as observation-scoped and refresh them after relevant state changes.

### Screenshots are general, but not free

Screenshot-driven agents have broad reach because they operate on what a person can see, even when the app provides no useful semantic interface. They can interpret layout and visual state that a tree omits. They still need to ground an intent to a precise region and translate the region into an action coordinate.

Cost depends on the model, image resolution, image-token accounting, history retention, and number of observe/act cycles. For example, [Anthropic's computer-use documentation](https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool) explicitly describes screenshot/zoom image costs and the effect of image history. The claim that screenshots are "ridiculously expensive" is therefore plausible for repeated, full-resolution, multi-step loops, but is not a universal fixed ratio. Measure actual end-to-end cost and latency against the alternative on the same tasks.

### Parsing and specialized grounding

Visual parsers find likely interactive regions and may attach labels or descriptions. A general model can then choose among explicit candidates instead of estimating a coordinate from an unstructured screen. A specialist grounder can instead map an instruction directly to a point or bounding box. Some systems annotate candidate regions with numbered markers (often called Set-of-Mark) so the model selects an ID and a tool maps it back to pixels.

This adds structure without requiring the app to expose a DOM or accessibility tree. It does not magically make screenshots irrelevant: the parser still sees pixels, and models must cope with missed controls, overlapping regions, icon ambiguity, and changing layouts. [OmniParser](https://www.microsoft.com/en-us/research/articles/omniparser-for-pure-vision-based-gui-agent/) combines interactable-region detection with icon-description generation to turn screenshots into structured candidates.

### Native vision-action models

Vision-language-action (VLA) GUI models jointly interpret screens and produce actions, often trained on demonstrations or grounding data. They can learn GUI-specific conventions and directly predict coordinates or action sequences. [UI-TARS](https://arxiv.org/abs/2501.12326) is an example of a screenshot-first native GUI agent; [ShowUI](https://arxiv.org/abs/2411.17465) explores UI-guided visual token selection and interleaved vision-language-action training.

An integrated model can reduce glue code, but does not remove the need for precise grounding, safe action execution, fresh observations, or outcome checks. Reported performance is benchmark-specific. For example, strong scores on one mobile or desktop suite should not be read as a general guarantee across arbitrary software.

## What the evidence says

- **Grounding is a distinct bottleneck.** [SeeClick](https://arxiv.org/abs/2401.10935) introduced ScreenSpot as a cross-platform visual-grounding benchmark and studies specialized grounding pretraining. [ScreenSpot-Pro](https://arxiv.org/abs/2504.07981) focuses on expert-labelled, high-resolution professional applications; its paper reports that the best tested base model reached 18.9% accuracy on that dataset. Those figures show task difficulty, not the expected success rate of an entire agent.
- **Parsing can improve visual grounding.** Microsoft's [OmniParser report](https://www.microsoft.com/en-us/research/articles/omniparser-for-pure-vision-based-gui-agent/) reports improvements on its selected ScreenSpot, Mind2Web, Android-in-the-Wild, and WindowsAgentArena evaluations. It is an encouraging visual-only parsing example, not independent evidence that its parser is optimal for every interface.
- **End-to-end interaction remains hard.** [OSWorld](https://arxiv.org/abs/2404.07972) evaluates open-ended tasks in real desktop applications and supports screenshots, accessibility trees, and other observations. [AndroidWorld](https://arxiv.org/abs/2405.14573) provides dynamically generated tasks across Android apps and uses both screenshots and a UI tree. Their setup demonstrates the value of multi-channel observations and execution-based task evaluation.
- **Benchmarks test different things.** [WebArena](https://arxiv.org/abs/2307.13854) measures long-horizon browser tasks; [BrowserGym](https://arxiv.org/abs/2412.05467) unifies web-agent tasks and interfaces. [ScreenSpot-Pro](https://arxiv.org/abs/2504.07981) evaluates element grounding, not whether an agent completes a workflow safely. No single result answers "is this UI vision reliable?"

## Recommended direction

Build a **hybrid, observation-driven perception and action layer**, rather than committing to screenshots, DOM, or accessibility alone:

1. **Collect the cheapest useful signals first.** On browsers, prefer current role/name/value structure and robust semantic actions where available. On native apps, request the platform's UI tree when it is useful and exposed.
2. **Use visual understanding when it adds information.** Trigger a screenshot or targeted crop for missing semantics, ambiguous candidates, visual grouping/state, custom controls, canvas, or unsupported apps. For fully visual surfaces, use a parser or specialist grounder to propose candidate regions before asking a larger model to reason over the full screen.
3. **Ground actions to fresh observations.** Resolve targets against the current tree or current screen; do not assume selectors, coordinates, or element IDs survive navigation, scrolling, rerendering, zoom, or resize.
4. **Close the loop.** After a meaningful action, inspect the smallest useful state signal and verify a predicted postcondition. If it is absent or contradictory, re-observe and recover rather than continuing on an assumed state.
5. **Make uncertainty explicit.** Track confidence and provenance (semantic target, detector region, or model-predicted coordinate). Ask for clarification or stop before high-impact actions when target identity or effect is uncertain.
6. **Optimize measured outcomes.** Evaluate completion rate, grounding accuracy, wrong-target rate, recovery rate, latency, image tokens, and total cost per successful task. Compare on a representative mix of dynamic web pages, inaccessible/custom UIs, dense desktop apps, and mobile interfaces.

This approach preserves vision's cross-application reach while avoiding a full-image model call as the default for every observation. It also treats UI perception as a runtime capability with verification, not a one-time screenshot interpretation.

## Reading list

- [UI-Vision: A Desktop-centric GUI Benchmark for Visual Perception and Interaction](https://arxiv.org/abs/2503.15661)
- [OSWorld: Benchmarking Multimodal Agents for Open-Ended Tasks in Real Computer Environments](https://arxiv.org/abs/2404.07972)
- [AndroidWorld: A Dynamic Benchmarking Environment for Autonomous Agents](https://arxiv.org/abs/2405.14573)
- [BrowserGym: The BrowserGym Ecosystem for Web Agent Research](https://arxiv.org/abs/2412.05467)
- [Playwright ARIA snapshots](https://playwright.dev/docs/aria-snapshots)
- [OpenAI computer use](https://developers.openai.com/api/docs/guides/tools-computer-use)
- [Anthropic computer use](https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool)
