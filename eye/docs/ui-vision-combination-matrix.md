# UI perception combinations: what works, what fails, and when

**Research snapshot: 27 November 2026.** This compares combinations of UI observations and grounding techniques that have been evaluated in papers. It is not a universal leaderboard: scores differ by task suite, model, action interface, and evaluation metric. The useful question is which combination fits a task and which evidence supports that choice.

## Executive ranking

| Rank | Combination | Best fit | Evidence summary |
|---|---|---|---|
| **1 — strongest general pattern** | Current semantic candidates (DOM/accessibility) + visual/spatial context + targetable semantic actions + post-action verification | Web pages with usable structure; controls whose spatial grouping or visual state matters | SeeAct finds HTML-text choice grounding stronger than image-annotation-only grounding; Dual-VCR improves element recall by using screenshot spatial neighbors and HTML context. |
| **2 — strongest for visual-only/high-resolution UIs** | Screenshot + UI parser/OCR or specialist grounder + iterative region crops + verification | Native apps, custom controls, dense/professional screens, missing DOM/AX | OmniParser improves over screenshot-only and some HTML baselines on its tested tasks; ScreenSeekeR raises ScreenSpot-Pro grounding from 18.9% to 48.1% for a tested model. |
| **3 — good when the semantic tree is excellent** | Accessibility/DOM tree + stable element references + fresh-state checks | Forms and conventional browser/native controls with correct roles, names, and state | Can be compact and direct; OSWorld baselines show tree-only scores vary considerably with model and task. |
| **4 — useful for visually grounded content** | Screenshot + Set-of-Mark (SoM) labels or region IDs + task-relevant candidate text | Image matching, visual tasks, finite candidate selection | VisualWebArena reports gains on hard visual tasks; AndroidWorld shows SoM is not a consistent win across task suites. |
| **5 — broad reach, weak default** | Screenshot only + free-form coordinate prediction | Uninstrumented interfaces when no other signal exists | Works across app types in principle, but older OSWorld screenshot-only baselines were low and precise localization is a known weakness. |
| **Worst default** | Every available signal on every step, without checking relevance, freshness, or conflicts | No task category as an always-on strategy | It increases context and orchestration costs; unrelated modalities can interfere, and redundant/unfocused overlays can reduce accuracy. |

**Bottom line:** The best-supported design is not "always combine everything." It is **choose the smallest reliable observation set for the current interface, add visual context when semantics are ambiguous or incomplete, ground to a fresh target, then verify the result**.

## Evidence-backed comparison matrix

| Combination | What was tried and what worked | Where/how it failed | Assessment |
|---|---|---|---|
| **Screenshot + DOM/HTML candidate text** | In [SeeAct](https://arxiv.org/abs/2401.01614), the model generates an action description and selects among textual HTML candidates. The paper finds textual-choice grounding best among the tested strategies and reports it outperforming image-annotation grounding by up to 30% on its settings. | It still trails oracle grounding substantially; the authors report a 20–25 percentage-point whole-task gap to oracle. In one analysis the model can describe the right target but map that description to the wrong visual ID/box. HTML candidate generation can also omit the true target. | **Strong for structured web tasks**, especially when candidate labels are descriptive. Keep visual evidence for layout and use a current semantic action reference rather than trusting a generated coordinate. |
| **DOM/HTML + screenshot-derived spatial neighbors** | [Dual-View Visual Contextualization](https://arxiv.org/abs/2402.04476) augments HTML elements with their rendered boxes and nearby visual/textual context. On Mind2Web, screenshot-neighbor text raises Recall@1 from 25.4% to 37.3% and Recall@10 from 73.5% to 79.3% over the paper's MindActRank baseline; combining visual and textual neighbor features performs best in its element-ranking comparison. | Layout neighbors are useful only if box geometry and page state match the DOM snapshot. The method is web-specific and element ranking is not the same as finishing a long workflow. | **Best-supported web grounding combination** when the page is instrumentable. It uses pixels to enrich, not replace, semantic structure. |
| **Screenshot + parsed regions + local labels/semantics** | [OmniParser](https://arxiv.org/abs/2408.00203) detects interactable regions, extracts text, and describes icons. It improves GPT-4V over image-only baselines on its ScreenSpot experiments. On Mind2Web step-level evaluation, it beats the compared GPT-4V + textual HTML candidate baseline on Cross-Domain and Cross-Website by 5.2 and 4.1 points, but is 0.8 points lower on Cross-Task. | OCR can miss or over-expand a label; clicking the box center can fall outside the true target; icon descriptions can be wrong when the captioner lacks full-screen context. Results are mainly grounding/step-level, not proof of long-horizon task success. | **Strong visual-only fallback** and useful when HTML is absent, but parser outputs must remain candidates, not ground truth. Preserve full-screen context and verify the actual action. |
| **Screenshot + SoM region IDs** | [VisualWebArena](https://arxiv.org/abs/2401.13649) reports that GPT-4V + SoM reaches 12.4% success on its hard visually grounded subset, versus 8.0% for caption-augmented and 4.8% for text-only agents. The SoM approach also does better on exact-image-match tasks in the paper. | Absolute task success remains low. IDs depend on correct candidate boxes and can add clutter; visually relevant image content may not be represented by the underlying DOM or caption. | **Useful for visual choice among detected candidates**, especially image matching; not a universal replacement for semantic actions. |
| **Screenshot + accessibility tree / SoM** | [AndroidWorld](https://arxiv.org/abs/2405.14573) evaluates M3A and a SoM variant. With GPT-4 Turbo, the reported AndroidWorld task success is 30.6% for M3A and 25.4% for the SoM variant; on MobileMiniWoB++, it is 59.7% and 67.7%, respectively. | The same overlay changes direction across the two suites. It can help a task that needs visual context while adding noise or not helping a task already well served by the tree. | **Task-dependent**, not inherently better than a11y alone. Enable visual annotation where the task requires spatial/image evidence and test the routing rule. |
| **Accessibility tree only** | OSWorld supports accessibility-tree observations. Its baseline paper reports a wide range, 2.37–12.24%, across tested LLM/model configurations; the stronger text models can use the structure without processing screenshots. | Missing accessible names, custom-rendered surfaces, canvas, image interpretation, and spatial relationships absent from the tree. The score range also indicates that the model/action setup matters, not just the observation. | **Efficient when semantics are complete**, weak as the only channel on visual or poorly labelled interfaces. |
| **Screenshot only + coordinate actions** | OSWorld's early screenshot-only baselines report 5.26–5.80% task success for the tested VLM agents; the paper identifies grounding and operational knowledge as major challenges. | Free-coordinate selection is brittle on small targets and dense layouts; screenshot history and repeated full-screen inference cost context and latency. This is an older baseline and should not be read as a current frontier-model ceiling. | **Worst simple baseline for general desktop tasks** in the cited OSWorld comparison, but still the universal-coverage fallback when no structured signal exists. |
| **Screenshot + coarse-to-fine crop/grounding** | [ScreenSeekeR](https://arxiv.org/abs/2504.07981) progressively narrows a screenshot using planner knowledge; it raises OS-Atlas-7B from 18.9% to 48.1% on ScreenSpot-Pro without additional training. [GUI-Lens](https://arxiv.org/abs/2608.03270) reports consistent grounding gains from OCR/detector-guided, VLM-selected crops; its efficiency configuration trades latency and model invocations for accuracy. | Extra rounds add latency and cost; bad first-region selection can send the search down the wrong path; coordinate transforms between crops and original screen must be correct. | **Best visual grounding option for dense/high-res screens**, with a crop budget, uncertainty threshold, and verified coordinate mapping. |
| **Screenshot + UI-grounding-specialist training** | [JEDI/OSWorld-G](https://arxiv.org/abs/2505.13227) reports that stronger grounding training improves an agent configuration on OSWorld from roughly 5% to 27%, as well as improving its grounding benchmarks. | Better grounding does not solve all planning, execution, or long-horizon failures; the reported gain is tied to the trained model and evaluation setup. | **Strong model-development path** if enough representative data and evaluation capacity exist; not a substitute for runtime state checks. |
| **All available modalities on every step** | More evidence can help when each channel contributes task-relevant information. For example, GUI frameworks may offer screenshots, AX/DOM, OCR, and action feedback. | More input is not automatically more useful. In the adjacent [OmniGUI audio/video ablation](https://arxiv.org/abs/2605.18758), adding environmental audio/video to visually sufficient tasks reduced one model's exact-match score from 49.9% to 40.8%; removing those channels was useful when they were irrelevant. This is not a direct test of DOM/AX fusion, but it illustrates modality interference. | **Worst operating policy** if unconditional. Route by task need, deduplicate evidence, synchronize sources, and measure cost/accuracy. |

## Best combinations by interface

### Conventional websites with accessible controls

**Recommended:** DOM/ARIA candidates + visual/spatial context where it disambiguates + stable semantic element action + postcondition check.

Why: HTML supplies role, name, and a deterministic target; screenshot geometry can add grouping, proximity, and visual state. SeeAct and Dual-VCR provide direct evidence for text-plus-visual context improving target choice. If both channels disagree, refresh the page snapshot and reject stale element references rather than averaging them.

### Visually dense desktop and professional applications

**Recommended:** Screenshot + detector/OCR candidates + hierarchical crop/search + action verification. Add an accessibility tree only when it has reliable labels and state.

Why: ScreenSpot-Pro shows how hard direct grounding is at high resolution, and ScreenSeekeR/GUI-Lens demonstrate the value of progressively narrowing the image. Keep the candidate parser and final locator separable so a good region proposal cannot silently mask a bad final click.

### Native mobile applications

**Recommended:** UI tree as a compact base, with screenshot/SoM when the task depends on visual content, layout, or unlabeled icons.

Why: AndroidWorld's ablation shows that the screenshot/SoM addition can help one task suite and hurt another. Route by task characteristics and measure both task success and unnecessary perception cost; do not make marked screenshots mandatory.

### Canvas, remote desktop, and poorly instrumented custom interfaces

**Recommended:** Screenshot + visual parser/grounder + coarse-to-fine crops + fresh-state and postcondition checks.

Why: The DOM/accessibility route may not contain the target. Here screenshots are necessary; structure should be added by a parser or trained grounder rather than assuming a text tree exists.

## Which combinations are worst?

### 1. Raw screenshot + unconstrained free-coordinate prediction + no verification

This leaves localization, coordinate scaling, target freshness, and success detection to a single model response. It performed poorly in early OSWorld baselines and remains especially risky for tiny targets, dense interfaces, or moving UI elements. It should be retained only as a baseline or fallback, not treated as the whole vision architecture.

### 2. Accessibility/DOM-only on a visual-only interface

If the target is canvas-drawn, absent from the tree, mislabeled, or represented only by image pixels, no amount of semantic prompting can recover information that was never observed. Use a coverage check and a visual fallback.

### 3. SoM overlay on every screenshot

The AndroidWorld results do not support this as a universal improvement: its measured effect changes sign across AndroidWorld and MobileMiniWoB++. Candidate markers are most useful when target choice is visual and detector boxes are trustworthy; otherwise they add clutter and another detection dependency.

### 4. Every signal, every step

Always sending the full screenshot, full DOM/AX tree, OCR output, parser candidates, and action history wastes budget and can create contradictory/noisy evidence. Add a channel only when it contributes relevant information, and expire observations when the UI changes.

## A fair comparison protocol

To find the best combination for our target workloads, compare these modes on the **same tasks, agent model, action executor, and environment**:

1. DOM/AX only;
2. screenshot only;
3. DOM/AX + screenshot;
4. screenshot + parser/OCR/SoM;
5. DOM/AX + visual candidate context, with selective crop fallback;
6. the hybrid mode plus freshness checks and postcondition verification.

Stratify results by accessible-label quality, target size, screen density, dynamic movement, visual-content dependence, and app type. Report task success, target accuracy, wrong-target actions, recovery, latency, vision/text tokens, and **cost per successfully completed task**. A grounding improvement on ScreenSpot-Pro does not establish improved long-horizon task success; a web task win does not establish desktop coverage.

## Sources

- [SeeAct: GPT-4V(ision) is a Generalist Web Agent, if Grounded](https://arxiv.org/abs/2401.01614)
- [Dual-View Visual Contextualization for Web Navigation](https://arxiv.org/abs/2402.04476)
- [OmniParser for Pure Vision Based GUI Agent](https://arxiv.org/abs/2408.00203)
- [VisualWebArena: Evaluating Multimodal Agents on Realistic Visually Grounded Web Tasks](https://arxiv.org/abs/2401.13649)
- [AndroidWorld: A Dynamic Benchmarking Environment for Autonomous Agents](https://arxiv.org/abs/2405.14573)
- [OSWorld: Benchmarking Multimodal Agents for Open-Ended Tasks in Real Computer Environments](https://arxiv.org/abs/2404.07972)
- [ScreenSpot-Pro: GUI Grounding for Professional High-Resolution Computer Use](https://arxiv.org/abs/2504.07981)
- [GUI-Lens: Enabling Precise GUI Grounding for Off-the-Shelf VLMs via Coarse-to-Fine Cropping](https://arxiv.org/abs/2608.03270)
- [Scaling Computer-Use Grounding via User Interface Decomposition and Synthesis](https://arxiv.org/abs/2505.13227)
- [OmniGUI: Benchmarking GUI Agents in Omni-Modal Smartphone Environments](https://arxiv.org/abs/2605.18758)
