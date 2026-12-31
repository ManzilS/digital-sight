use sight_core::{
    apply_spatial_icon_priors, classify_icon_crop, detect_dropdown_chevron, find_menu_signs,
    fuzzy_match_score, BoundingBox, ClassicalProposer, ElementPart, ElementRole, ElementState,
    PartKind, Proposal, QueryRequest, RawFrameView, TierLevel, UiElement,
};

use crate::detector::RawDetection;
use crate::icon_names::{name_icon, IconName};
use crate::ocr::{
    compact_alnum, deduplicate_text_spans, sort_reading_order, split_merged_horizontal_spans,
    GlyphOcr, OnnxOcrEngine, TextSpan,
};
use crate::rects::{drawn_as, find_control_rects, split_at_line, ControlRect, Drawn};
use crate::tickbox::read_tick_box;

const MAX_OUTPUT_ELEMENTS: usize = 512;

#[derive(Debug, Clone, Copy)]
struct HsvSignature {
    dominant_hue: u8, // 0=red, 1=yellow, 2=green, 3=cyan, 4=blue, 5=magenta
    saturated_buckets: u8,
    mean_saturation: f32,
    mean_value: f32,
}

impl HsvSignature {
    fn is_multicolor_icon(&self) -> bool {
        self.saturated_buckets >= 3 && self.mean_saturation >= 0.35
    }

    fn is_red_badge(&self) -> bool {
        self.dominant_hue == 0 && self.saturated_buckets <= 2 && self.mean_saturation >= 0.45
    }

    fn is_green_accent(&self) -> bool {
        self.dominant_hue == 2 && self.saturated_buckets <= 2 && self.mean_saturation >= 0.35
    }
}

/// Lowest recognizer confidence for reading a small unlabeled control's inside (see above).
// Letters need more: icons' own shapes read as "C", "F" or "n" at up to ~0.85. Digits on
// icons were never read above ~0.6 in the replays (2026-12-22).
const INNER_READ_MIN_CONF: f32 = 0.90;
const INNER_READ_MIN_CONF_DIGITS: f32 = 0.70;
/// Best confidence needed when two crops of a control read the same digits.
const AGREED_DIGIT_MIN_CONF: f32 = 0.45;
/// Lowest confidence for words read from a control's own box.
const OWN_BOX_READ_MIN_CONF: f32 = 0.80;

pub(crate) fn analyze_structural_and_fuse(
    frame: RawFrameView<'_>,
    rois: &[BoundingBox],
    onnx_detections: Vec<RawDetection>,
    onnx_ocr: Option<&OnnxOcrEngine>,
    query: Option<&QueryRequest>,
    precomputed_spans: Option<Vec<TextSpan>>,
) -> Vec<UiElement> {
    let search_rois: Vec<BoundingBox> = if rois.is_empty() {
        BoundingBox::new(0.0, 0.0, frame.width as f32, frame.height as f32)
            .into_iter()
            .collect()
    } else {
        rois.iter()
            .filter_map(|r| r.clamp_to_frame(frame.width, frame.height))
            .collect()
    };

    let has_onnx_dets = !onnx_detections.is_empty();
    let mut controls: Vec<(BoundingBox, ElementRole, f32, HsvSignature)> = Vec::new();

    for det in onnx_detections {
        let hsv = analyze_hsv(frame, det.bounds);
        let role = if det.single_class_model {
            refine_single_class_role(det.bounds, det.role, &hsv)
        } else {
            det.role
        };
        controls.push((det.bounds, role, det.confidence, hsv));
    }

    // Only run heuristic Sobel ClassicalProposer when ONNX UI detector returned no detections
    // (offline/no-model mode), avoiding Sobel edge clutter on real desktop/browser screenshots.
    if !has_onnx_dets {
        let proposer = ClassicalProposer::default();
        let classical: Vec<Proposal> = proposer.propose(frame, Some(&search_rois));
        for prop in classical {
            if controls
                .iter()
                .any(|(b, _, _, _)| b.iou(&prop.bounds) > 0.60)
            {
                continue;
            }
            let hsv = analyze_hsv(frame, prop.bounds);
            let refined_role = refine_role_with_hsv(&prop, &hsv);
            let base_conf =
                (0.45 + 0.30 * prop.edge_density + 0.20 * prop.contrast).clamp(0.30, 0.85);
            controls.push((prop.bounds, refined_role, base_conf, hsv));
        }
    }

    // Collect and deduplicate text spans across all search ROIs (including 2D tile overlap twins).
    // When ONNX OCR is loaded, NEVER fall back to 5x7 GlyphOcr (prevents noisy glyph hallucinations on icons/images).
    let roi_spans = match precomputed_spans {
        Some(spans) => spans,
        None => collect_text_spans(frame, &search_rois, onnx_ocr),
    };
    // Which controls are drawn as a box of their own (bounds taken from its pixels).
    let mut boxed = vec![false; controls.len()];
    let mut rects: Vec<ControlRect> = Vec::new();
    // Drawn boxes to type in, known by what is (not) in them.
    let mut fields: Vec<(BoundingBox, ElementRole)> = Vec::new();
    if has_onnx_dets {
        rects = find_control_rects(frame)
            .into_iter()
            .filter(|r| {
                let (cx, cy) = r.bounds.center();
                search_rois.iter().any(|roi| roi.contains(cx, cy))
            })
            .collect();
        // both parts must be known for what they are, or the outline stays whole
        rects = rects
            .into_iter()
            .flat_map(|r| match split_at_line(frame, &r) {
                Some(parts) if parts.iter().all(|p| drawn_as(frame, p).is_some()) => parts.to_vec(),
                _ => vec![r],
            })
            .collect();
        fields = rects
            .iter()
            .filter(|r| has_neutral_border(frame, r.bounds))
            .filter_map(|r| {
                let role = match drawn_as(frame, r)? {
                    Drawn::Field => ElementRole::TextBox,
                    Drawn::List => ElementRole::Dropdown,
                };
                Some((r.bounds, role))
            })
            .collect();
        boxed = snap_to_rects(frame, &mut controls, &rects, &roi_spans, &fields);
    }
    let icon_boxes: Vec<BoundingBox> = controls
        .iter()
        .filter(|(_, role, _, _)| *role == ElementRole::Icon)
        .map(|(b, _, _, _)| *b)
        .collect();
    let roi_spans = split_merged_horizontal_spans(frame, roi_spans, &icon_boxes);

    // Assign each text span (in top-to-bottom reading order) to:
    // 1) The SMALLEST enclosing genuine control (skipping tight text-only boxes that merely wrap an
    //    under-icon caption so "CHROME" fuses onto the Icon above rather than becoming a TextBox!), OR
    // 2) The closest Icon directly above the span — including 2-line stacked centered captions
    //    (gap <= 14 px below line 1, e.g. "Visual Studio" + "Code" -> "Visual Studio Code"), OR
    // 3) A small favicon/sidebar Icon immediately to the left on the same row.
    let mut control_spans: Vec<Vec<(BoundingBox, String, f32)>> = vec![Vec::new(); controls.len()];
    let mut suppressed_controls = vec![false; controls.len()];
    let mut attached_span_indices = vec![false; roi_spans.len()];
    let switches: Vec<(BoundingBox, bool, String, BoundingBox)> = roi_spans
        .iter()
        .filter(|sp| {
            let words = sp.text.split_whitespace().count();
            (1..=5).contains(&words) && (8.0..=32.0).contains(&sp.bounds.height)
        })
        .filter_map(|sp| {
            find_switch_beside(frame, sp.bounds).map(|(b, on)| (b, on, sp.text.clone(), sp.bounds))
        })
        .collect();
    // A tall "Button" of three or more lines with a switch in it is a section of a form: as a
    // button it took every caption inside into one long name.
    for (c_idx, (b, role, _, _)) in controls.iter().enumerate() {
        suppressed_controls[c_idx] = *role == ElementRole::Button
            && b.height > 72.0
            && switches
                .iter()
                .any(|(sb, ..)| b.contains(sb.right(), sb.center().1))
            && roi_spans
                .iter()
                .filter(|sp| span_inside_control(&sp.bounds, b))
                .count()
                >= 3;
    }

    for (s_idx, span) in roi_spans.iter().enumerate() {
        let has_icon_above =
            controls
                .iter()
                .enumerate()
                .any(|(c_idx, (c_bounds, c_role, _, _))| {
                    *c_role == ElementRole::Icon
                        && !(boxed[c_idx] && holds_text(&control_spans[c_idx], c_bounds))
                        && (caption_below_icon_distance(&span.bounds, &span.text, c_bounds)
                            .is_some()
                            || stacked_caption_line_distance(
                                &span.bounds,
                                &span.text,
                                c_bounds,
                                &control_spans[c_idx],
                            )
                            .is_some())
                });

        // 1. Smallest enclosing non-Container control (unless it's just a tight glyph wrapper for an icon caption).
        let mut best_enclosing: Option<(usize, f32)> = None;
        for (c_idx, (c_bounds, c_role, _, _)) in controls.iter().enumerate() {
            if suppressed_controls[c_idx] || *c_role == ElementRole::Container {
                continue;
            }
            if has_icon_above
                && *c_role != ElementRole::Icon
                && (c_bounds.area() <= span.bounds.area() * 2.2
                    || c_bounds.iou(&span.bounds) >= 0.40)
            {
                continue;
            }
            // Small Icon boxes (<= 64x64) must never steal wide/long overlapping prose spans.
            if *c_role == ElementRole::Icon
                && c_bounds.width <= 64.0
                && c_bounds.height <= 64.0
                && (span.bounds.width > c_bounds.width * 1.4 || span.text.len() > 24)
            {
                continue;
            }
            if span_fits_control(&span.bounds, c_bounds) {
                let area = c_bounds.area();
                if best_enclosing.map(|(_, ba)| area < ba).unwrap_or(true) {
                    best_enclosing = Some((c_idx, area));
                }
            }
        }
        if let Some((c_idx, _)) = best_enclosing {
            control_spans[c_idx].push((span.bounds, span.text.clone(), span.confidence));
            attached_span_indices[s_idx] = true;
            continue;
        }

        // 2. Caption directly beneath an Icon (single-line or 2-line stacked continuation).
        let mut best_icon_above: Option<(usize, f32)> = None;
        for (c_idx, (c_bounds, c_role, _, _)) in controls.iter().enumerate() {
            if suppressed_controls[c_idx]
                || *c_role != ElementRole::Icon
                // a date chip "25" with "Start time" under it is not a picture and its caption
                || (boxed[c_idx] && holds_text(&control_spans[c_idx], c_bounds))
            {
                continue;
            }
            let direct = caption_below_icon_distance(&span.bounds, &span.text, c_bounds);
            let stacked = stacked_caption_line_distance(
                &span.bounds,
                &span.text,
                c_bounds,
                &control_spans[c_idx],
            );
            let dist_opt = match (direct, stacked) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            if let Some(dist) = dist_opt {
                if best_icon_above.map(|(_, bd)| dist < bd).unwrap_or(true) {
                    best_icon_above = Some((c_idx, dist));
                }
            }
        }
        if let Some((icon_idx, _)) = best_icon_above {
            control_spans[icon_idx].push((span.bounds, span.text.clone(), span.confidence));
            attached_span_indices[s_idx] = true;
            // Suppress any standalone non-Icon proposal that merely wraps this fused caption!
            for (other_idx, (o_bounds, o_role, _, _)) in controls.iter().enumerate() {
                if other_idx != icon_idx
                    && *o_role != ElementRole::Icon
                    && *o_role != ElementRole::Container
                    && o_bounds.area() <= span.bounds.area() * 2.5
                    && (o_bounds.iou(&span.bounds) >= 0.40
                        || containment_ratio(&span.bounds, o_bounds) >= 0.70
                        || containment_ratio(o_bounds, &span.bounds) >= 0.70)
                {
                    suppressed_controls[other_idx] = true;
                }
            }
            continue;
        }

        // 3. Label immediately to the right of a small favicon/sidebar Icon on the same row.
        let mut best_icon_left: Option<(usize, f32)> = None;
        for (c_idx, (c_bounds, c_role, _, _)) in controls.iter().enumerate() {
            if suppressed_controls[c_idx]
                || *c_role != ElementRole::Icon
                || c_bounds.width > 36.0
                || c_bounds.height > 36.0
                || is_bullet(frame, *c_bounds)
            {
                continue;
            }
            if let Some(gap) = label_right_of_icon_gap(&span.bounds, c_bounds) {
                if best_icon_left.map(|(_, bg)| gap < bg).unwrap_or(true) {
                    best_icon_left = Some((c_idx, gap));
                }
            }
        }
        if let Some((c_idx, _)) = best_icon_left {
            if control_spans[c_idx].is_empty() {
                control_spans[c_idx].push((span.bounds, span.text.clone(), span.confidence));
                attached_span_indices[s_idx] = true;
            }
        }
    }

    // Small controls the text detector left blank: read their inside directly. Single glyphs
    // ("4" on a party-size chip) are often too small for the text detector, which
    // left chips 3-7 of a 1-8 row unnamed. Only a short, confident alphanumeric read counts, so
    // pictures inside icons don't turn into words.
    if let Some(ocr) = onnx_ocr {
        let mut idxs = Vec::new();
        let mut boxes = Vec::new();
        for (c_idx, (b, role, _, _)) in controls.iter().enumerate() {
            if suppressed_controls[c_idx]
                || control_spans[c_idx]
                    .iter()
                    .any(|(sb, _, _)| span_inside_control(sb, b))
                || !matches!(role, ElementRole::Icon | ElementRole::Button)
                || !(14.0..=64.0).contains(&b.width)
                || !(14.0..=64.0).contains(&b.height)
                || b.width > b.height * 2.0
                || b.height > b.width * 2.0
            {
                continue;
            }
            let inset_x = b.width * 0.25;
            let inset_y = b.height * 0.2;
            if let Ok(inner) = BoundingBox::new(
                b.x + inset_x,
                b.y + inset_y,
                b.width - 2.0 * inset_x,
                b.height - 2.0 * inset_y,
            ) {
                idxs.push(c_idx);
                boxes.push(inner);
            }
        }
        let res = ocr.recognize_boxes(frame, &boxes);
        if let Ok(spans) = res {
            for span in spans {
                let Some(k) = boxes
                    .iter()
                    .position(|b| span_inside_control(&span.bounds, b))
                else {
                    continue;
                };
                // The recognizer tends to read the control's own border as a trailing "-".
                let text = span.text.trim_matches(|c: char| !c.is_alphanumeric());
                let n = text.chars().count();
                let digits = n > 0 && text.chars().all(|c| c.is_ascii_digit());
                let min_conf = if digits {
                    INNER_READ_MIN_CONF_DIGITS
                } else {
                    INNER_READ_MIN_CONF
                };
                let spans_k = &mut control_spans[idxs[k]];
                if (1..=4).contains(&n)
                    && text.chars().all(char::is_alphanumeric)
                    && span.confidence >= min_conf
                {
                    // A caption attached from outside (the "Date" line under a row of chips)
                    // gives way to a number read inside the control; a word read does not.
                    if spans_k.is_empty() || digits {
                        spans_k.clear();
                        spans_k.push((boxes[k], text.to_string(), span.confidence));
                    }
                }
            }
        }
        // Single digits the first crop left unsure ("4" on a restaurant chip read below 0.70):
        // read three other crops and take a digit string that two of them agree on.
        let unread = |spans: &[(BoundingBox, String, f32)], b: &BoundingBox| {
            !spans.iter().any(|(sb, _, _)| span_inside_control(sb, b))
        };
        let mut again: Vec<(usize, BoundingBox)> = Vec::new();
        for &c_idx in &idxs {
            let b = controls[c_idx].0;
            if !unread(&control_spans[c_idx], &b) {
                continue;
            }
            for (fx, fy) in [(0.30, 0.12), (0.20, 0.20), (0.33, 0.25)] {
                let (ix, iy) = (b.width * fx, b.height * fy);
                if let Ok(v) =
                    BoundingBox::new(b.x + ix, b.y + iy, b.width - 2.0 * ix, b.height - 2.0 * iy)
                {
                    again.push((c_idx, v));
                }
            }
        }
        let mut votes: std::collections::BTreeMap<usize, Vec<(String, f32)>> = Default::default();
        for (c_idx, view) in &again {
            let read = ocr.recognize_boxes(frame, std::slice::from_ref(view));
            for span in read.into_iter().flatten() {
                let text = span.text.trim_matches(|c: char| !c.is_alphanumeric());
                if (1..=3).contains(&text.len()) && text.chars().all(|c| c.is_ascii_digit()) {
                    votes
                        .entry(*c_idx)
                        .or_default()
                        .push((text.to_string(), span.confidence));
                }
            }
        }
        for (c_idx, reads) in votes {
            let agreed = reads.iter().find(|(t, _)| {
                let same: Vec<f32> = reads.iter().filter(|r| r.0 == *t).map(|r| r.1).collect();
                same.len() >= 2 && same.iter().copied().fold(0.0, f32::max) >= AGREED_DIGIT_MIN_CONF
            });
            if let Some((text, conf)) = agreed {
                control_spans[c_idx].clear();
                control_spans[c_idx].push((controls[c_idx].0, text.clone(), *conf));
            }
        }

        // A number anywhere in an empty box, not only in its middle: a month view writes the day
        // in the corner of its cell. Two crops round the ink itself must read the same digits.
        let mut views: Vec<(usize, BoundingBox)> = Vec::new();
        for (c_idx, (b, role, _, _)) in controls.iter().enumerate() {
            if suppressed_controls[c_idx]
                || !unread(&control_spans[c_idx], b)
                || !matches!(role, ElementRole::Icon | ElementRole::Button)
                || !(20.0..=220.0).contains(&b.width)
                || !(20.0..=110.0).contains(&b.height)
            {
                continue;
            }
            let Some(ink) = first_ink_line(frame, *b) else {
                continue;
            };
            for (px, py) in [(3.0, 2.0), (5.0, 4.0)] {
                if let Ok(v) = BoundingBox::new(
                    ink.x - px,
                    ink.y - py,
                    ink.width + 2.0 * px,
                    ink.height + 2.0 * py,
                ) {
                    views.push((c_idx, v));
                }
            }
        }
        let mut reads: std::collections::BTreeMap<usize, Vec<(String, f32, BoundingBox)>> =
            Default::default();
        for (c_idx, view) in &views {
            for span in ocr
                .recognize_boxes(frame, std::slice::from_ref(view))
                .into_iter()
                .flatten()
            {
                let text = span.text.trim_matches(|c: char| !c.is_alphanumeric());
                if (1..=3).contains(&text.len()) && text.chars().all(|c| c.is_ascii_digit()) {
                    reads.entry(*c_idx).or_default().push((
                        text.to_string(),
                        span.confidence,
                        *view,
                    ));
                }
            }
        }
        for (c_idx, r) in reads {
            if r.len() == 2 && r[0].0 == r[1].0 && r[0].1.max(r[1].1) >= INNER_READ_MIN_CONF_DIGITS
            {
                control_spans[c_idx].clear();
                control_spans[c_idx].push((r[0].2, r[0].0.clone(), r[0].1.max(r[1].1)));
            }
        }

        // Text links and buttons that got no words: the text detector boxes a nav bar or a byline
        // as one line, which fits none of the controls on it. Read each control's own box.
        // Without this they were named after the icon their letters resembled ("Communities"
        // and "Donate" on openstreetmap.org both read "More").
        let mut word_idx = Vec::new();
        let mut word_boxes = Vec::new();
        for (c_idx, (b, role, _, _)) in controls.iter().enumerate() {
            if suppressed_controls[c_idx]
                || !unread(&control_spans[c_idx], b)
                || matches!(role, ElementRole::Container | ElementRole::Toggle)
                || !(18.0..=420.0).contains(&b.width)
                || !(10.0..=56.0).contains(&b.height)
                || b.width < b.height * 1.1
            {
                continue;
            }
            let ix = (b.width * 0.04).clamp(1.0, 6.0);
            let iy = if b.height > 28.0 { b.height * 0.2 } else { 1.0 };
            if let Ok(inner) =
                BoundingBox::new(b.x + ix, b.y + iy, b.width - 2.0 * ix, b.height - 2.0 * iy)
            {
                word_idx.push(c_idx);
                word_boxes.push(inner);
            }
        }
        if let Ok(spans) = ocr.recognize_boxes(frame, &word_boxes) {
            for span in spans {
                let Some(k) = word_boxes
                    .iter()
                    .position(|b| span_inside_control(&span.bounds, b))
                else {
                    continue;
                };
                let text = span.text.trim_matches(|c: char| {
                    c.is_whitespace() || matches!(c, '|' | '-' | '_' | '.' | ',' | ':' | '\'')
                });
                let alnum = text.chars().filter(|c| c.is_alphanumeric()).count();
                if alnum >= 2
                    && alnum * 10 >= text.chars().filter(|c| !c.is_whitespace()).count() * 6
                    && span.confidence >= OWN_BOX_READ_MIN_CONF
                {
                    let spans_k = &mut control_spans[word_idx[k]];
                    spans_k.clear();
                    spans_k.push((word_boxes[k], text.to_string(), span.confidence));
                }
            }
        }

        // What the recognizer leaves blank may be a stepper's "+" or "-" (the store quantity
        // buttons read as two unnamed icons around "1"): recognise those two from their shape.
        for (k, &c_idx) in idxs.iter().enumerate() {
            let inner = boxes[k];
            if control_spans[c_idx]
                .iter()
                .any(|(sb, _, _)| span_inside_control(sb, &inner))
            {
                continue;
            }
            if let Some(sign) = plus_or_minus_glyph(frame, inner) {
                control_spans[c_idx].clear();
                control_spans[c_idx].push((inner, sign.to_string(), 0.80));
            }
        }
    }

    let mut elements: Vec<UiElement> = Vec::with_capacity(controls.len() + roi_spans.len());

    for (idx, (((bounds, mut role, base_conf, hsv), mut attached), is_suppressed)) in controls
        .into_iter()
        .zip(control_spans)
        .zip(suppressed_controls)
        .enumerate()
    {
        if is_suppressed {
            continue;
        }
        let mut label: Option<String> = None;
        let mut label_conf = 0.0_f32;
        // Text that sits outside the control's box (a caption under an icon, a label beside
        // it) is kept as its own part, so an agent can aim at the text (e.g. to rename).
        let mut text_part: Option<(BoundingBox, String)> = None;

        // Punctuation-only spans (".", ".::.") are OCR noise, not text: treat the control as
        // unlabeled so it still gets its own interior read below. A lone "+" or "-" here came
        // from `plus_or_minus_glyph` and stays.
        if !attached
            .iter()
            .any(|(_, t, _)| t.chars().any(char::is_alphanumeric) || t == "+" || t == "-")
        {
            attached.clear();
        }

        if !attached.is_empty() {
            // Drop punctuation-only noise spans (e.g. "." from an icon center dot) whenever real
            // alphanumeric text is present, and drop 1-char interior icon noise when a multi-char
            // caption exists outside/below the Icon.
            let has_alnum = attached
                .iter()
                .any(|(_, t, _)| t.chars().any(char::is_alphanumeric));
            if has_alnum {
                attached.retain(|(_, t, _)| t.chars().any(char::is_alphanumeric));
            }
            if role == ElementRole::Icon {
                let has_external_caption = attached.iter().any(|(b, t, _)| {
                    !span_inside_control(b, &bounds) && compact_alnum(t).len() >= 2
                });
                if has_external_caption {
                    attached.retain(|(b, t, _)| {
                        !span_inside_control(b, &bounds) || compact_alnum(t).len() >= 2
                    });
                }
            }

            sort_reading_order(&mut attached, |a| a.0);

            // If a wide control contains multiple horizontally separated text spans on the same row
            // (gap >= span_h * 1.2, e.g. navbar "Donate  Create account  Log in"), emit each span
            // as an individual clickable Button instead of concatenating them into one blob.
            if attached.len() >= 2 && bounds.width > bounds.height * 2.0 {
                let has_wide_horiz_split = attached.windows(2).any(|w| {
                    let a = w[0].0;
                    let b = w[1].0;
                    let same_row =
                        (a.center().1 - b.center().1).abs() <= a.height.min(b.height) * 0.6;
                    let h_gap = b.x - a.right();
                    same_row && h_gap >= a.height.min(b.height) * 1.2
                });
                if has_wide_horiz_split {
                    for (sub_i, (s_bounds, s_text, s_conf)) in attached.into_iter().enumerate() {
                        let s_hsv = analyze_hsv(frame, s_bounds);
                        let conf = score_element(
                            ElementRole::Button,
                            Some(&s_text),
                            s_conf,
                            base_conf,
                            &s_hsv,
                            query,
                        );
                        let safe_point = s_bounds
                            .safe_interior_point(1.5)
                            .or_else(|| s_bounds.safe_interior_point(0.0));
                        let elem = UiElement {
                            id: format!("t1:{idx}:{sub_i}"),
                            role: ElementRole::Button,
                            label: Some(s_text),
                            bounds: s_bounds,
                            safe_point,
                            calibrated: None,
                            confidence: conf,
                            provenance: TierLevel::T1Onnx,
                            state: Some(estimate_button_state(frame, s_bounds, &s_hsv)),
                            parts: Vec::new(),
                            group: None,
                            region: None,
                        };
                        if elem.validate().is_ok() {
                            elements.push(elem);
                        }
                    }
                    continue;
                }
            }

            let joined = attached
                .iter()
                .map(|(_, t, _)| t.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let avg_conf =
                attached.iter().map(|(_, _, c)| *c).sum::<f32>() / (attached.len() as f32);
            if !joined.is_empty() {
                label = Some(joined);
                label_conf = avg_conf;
            }
            // Icons always get a Text part: the detector often draws one box around a desktop
            // shortcut's picture and its caption together, so "outside the box" isn't enough.
            let outside: Vec<&(BoundingBox, String, f32)> = attached
                .iter()
                .filter(|(b, _, _)| !span_inside_control(b, &bounds))
                .collect();
            let text_spans: Vec<&(BoundingBox, String, f32)> = if !outside.is_empty() {
                outside
            } else if role == ElementRole::Icon {
                attached.iter().collect()
            } else {
                Vec::new()
            };
            if let Some(first) = text_spans.first() {
                let area = text_spans
                    .iter()
                    .skip(1)
                    .fold(first.0, |acc, (b, _, _)| acc.union(b));
                let text = text_spans
                    .iter()
                    .map(|(_, t, _)| t.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                text_part = Some((area, text));
            }
        } else if onnx_ocr.is_none() {
            // In offline 5x7 fallback mode, also probe interior button crop directly (with 4px border inset).
            let inner_spans = GlyphOcr::recognize_region(frame, bounds);
            if let Some(best_inner) = inner_spans
                .into_iter()
                .max_by(|a, b| a.confidence.total_cmp(&b.confidence))
            {
                if !best_inner.text.is_empty() {
                    label = Some(best_inner.text);
                    label_conf = best_inner.confidence;
                }
            }
        }

        let mut elem_state: Option<ElementState> = None;
        let mut checkbox_sub_box: Option<BoundingBox> = None;

        // Detect small square checkboxes and circular radio buttons (10..=32px) before generic icon classification.
        // A label that can't be the box's own text doesn't rule it out: OCR reads an empty box
        // as "0", or a padded crop borrows the caption beside it ("Desk lamp" on a 24 px box).
        // Seen on returns `2026-12-22_0510` t1: both item checkboxes were Icons, so the model
        // never ticked one and "Submit" stayed blocked.
        // A labeled box needs text right beside it, as every checkbox has: without that check
        // the window's Maximize square (OCR "0") and a title-bar icon became checkboxes.
        let text_right_of = |b: &BoundingBox| {
            let cy = b.center().1;
            roi_spans.iter().any(|sp| {
                let gap = sp.bounds.x - b.right();
                (-2.0..=28.0).contains(&gap)
                    && (sp.bounds.center().1 - cy).abs() <= b.height.max(sp.bounds.height) * 0.75
                    && sp.text.chars().filter(|c| c.is_alphanumeric()).count() >= 2
            })
        };
        let label_is_borrowed_or_noise = label.as_deref().is_none_or(|l| {
            let n = l.trim().chars().count();
            (n <= 2 || n as f32 * 5.0 > bounds.width)
                && (text_right_of(&bounds) || caption_left_of(&roi_spans, bounds).is_some())
        });
        // Its caption: the attached text to the right of the box, if any.
        let caption_right: Option<String> = {
            let words: Vec<&str> = attached
                .iter()
                .filter(|(b, _, _)| {
                    b.x >= bounds.x + bounds.width * 0.5 && !span_inside_control(b, &bounds)
                })
                .map(|(_, t, _)| t.as_str())
                .collect();
            (!words.is_empty()).then(|| words.join(" "))
        };
        if label_is_borrowed_or_noise
            && matches!(role, ElementRole::Icon | ElementRole::Button)
            && bounds.width <= 32.0
            && bounds.height <= 32.0
        {
            if let Some((w_role, on)) = tick_box_state(frame, bounds) {
                role = w_role;
                // its caption, else none: a caption beside it is paired further down
                label = caption_right.clone();
                elem_state = Some(ElementState {
                    enabled: true,
                    checked: Some(on),
                });
            }
        } else if !attached.is_empty()
            && bounds.width >= bounds.height * 2.5
            && (14.0..=40.0).contains(&bounds.height)
            && !matches!(role, ElementRole::Container)
        {
            if let Ok(cb_box) = BoundingBox::new(bounds.x, bounds.y, bounds.height, bounds.height) {
                let detected_widget = tick_box_state(frame, cb_box);
                if let Some((w_role, is_checked)) = detected_widget {
                    role = w_role;
                    elem_state = Some(ElementState {
                        enabled: true,
                        checked: Some(is_checked),
                    });
                    checkbox_sub_box = Some(cb_box);
                    if let Some(ref lbl) = label {
                        let cleaned = strip_leading_widget_glyph_noise(lbl);
                        if !cleaned.is_empty() {
                            label = Some(cleaned);
                        }
                    }
                    if text_part.is_none() {
                        let first_b = attached[0].0;
                        let area = attached
                            .iter()
                            .skip(1)
                            .fold(first_b, |acc, (b, _, _)| acc.union(b));
                        let txt = label.clone().unwrap_or_default();
                        text_part = Some((area, txt));
                    }
                }
            }
        }

        // Layer 1 pure-Rust polarity-invariant common icon recognition for unlabeled icons/small buttons.
        let max_icon_dim = ((frame.width.max(frame.height) as f32) * 0.12).clamp(120.0, 320.0);
        // OCR often reads an icon's own glyph as a letter or two ("X" for a close icon, "I"
        // for a hamburger, "C" for refresh). Keep multi-char symbol labels like "C++" or "C#" intact.
        let glyph_read_as_text = !attached.is_empty()
            && attached
                .iter()
                .all(|(b, _, _)| span_inside_control(b, &bounds))
            && label.as_deref().is_some_and(|l| {
                let trimmed = l.trim();
                trimmed.chars().count() <= 2
                    && compact_alnum(trimmed).chars().count() <= 2
                    // no icon looks like "18": the picked day of a calendar became "Close"
                    && !(trimmed.len() == 2 && trimmed.chars().all(|c| c.is_ascii_digit()))
            });
        if (label.is_none() || glyph_read_as_text)
            && matches!(role, ElementRole::Icon | ElementRole::Button)
            && bounds.width.max(bounds.height) <= max_icon_dim
            && bounds.width.min(bounds.height) >= 10.0
            // a box shaped like a word is a word the OCR missed, not a "More" or "Minimize" icon
            && bounds.width <= bounds.height * 2.0
        {
            let by_rules = || {
                classify_icon_crop(frame, bounds)
                    .filter(|m| m.confidence >= 0.76)
                    .map(|m| (m.label, m.confidence))
            };
            let named = match name_icon(frame, bounds) {
                IconName::Known(name, conf) => Some((name, conf)),
                IconName::NoneOfThese => None,
                // The rules take a bag for "Maximize" and a magnifier in a ring for "Settings"; the
                // buttons of a window get their names from their place, later on.
                IconName::Unsure => {
                    by_rules().filter(|(name, _)| !matches!(*name, "Maximize" | "Settings"))
                }
            };
            if let Some((icon_label, icon_conf)) = named {
                // A small square icon sitting immediately left of a text span is a form checkbox,
                // never a window Maximize/Minimize control.
                let is_form_adjacent_win_ctrl = matches!(icon_label, "Maximize" | "Minimize")
                    && bounds.width <= 28.0
                    && bounds.height <= 28.0
                    && roi_spans.iter().any(|sp| {
                        let gap = sp.bounds.x - bounds.right();
                        (-2.0..=18.0).contains(&gap)
                            && (sp.bounds.center().1 - bounds.center().1).abs()
                                <= bounds.height.max(sp.bounds.height) * 0.7
                    });
                if !is_form_adjacent_win_ctrl {
                    label = Some(icon_label.to_string());
                    label_conf = icon_conf;
                    if glyph_read_as_text {
                        // The "text" was the glyph itself, not a caption.
                        text_part = None;
                    }
                }
            }
        }

        // Refine Button vs TextBox vs Icon roles:
        // - Filled colored rectangles (sat >= 0.22) or centered-text compact bordered buttons are Button, not TextBox.
        // - Wide white input fields (>= 200px, low sat, high value) stay TextBox even with placeholder text.
        // - Plain horizontal text links (aspect >= 2.2) with a text label are Button, not Icon.
        let wide_white_input =
            bounds.width >= 200.0 && hsv.mean_saturation < 0.12 && hsv.mean_value > 0.85;
        // Saturation only means "colored" on a lit surface: a dark-theme input such as
        // rgb(22,33,58) has HSV saturation 0.62 at value 0.23. Without the value floor every
        // text field on a dark page read as a Button (returns order number, calendar title).
        let filled_colored = hsv.mean_saturation >= 0.22 && hsv.mean_value >= 0.40;
        // Horizontal centre and width of all the text attached to the box, taken together (a
        // caption is often read as two spans: "No thanks," + "continue to cancel").
        let caption_span = if attached.is_empty() {
            None
        } else {
            let l = attached
                .iter()
                .map(|(b, _, _)| b.x)
                .fold(f32::MAX, f32::min);
            let r = attached
                .iter()
                .map(|(b, _, _)| b.right())
                .fold(f32::MIN, f32::max);
            Some(((l + r) / 2.0, r - l))
        };
        // A line of coloured letters that fills its box is a link: on a white page a wide one
        // looked like an empty white field (the result titles of php.net).
        let bare_link = caption_span.is_some_and(|(_, w)| w >= bounds.width * 0.85)
            && attached
                .iter()
                .all(|(b, _, _)| bounds.height <= b.height * 1.8)
            && paper_and_ink(frame, bounds, None).is_some_and(|(_, ink)| {
                ink[0].max(ink[1]).max(ink[2]) - ink[0].min(ink[1]).min(ink[2]) > 60.0
            });
        if role == ElementRole::TextBox
            && (filled_colored
                || bare_link
                || (!wide_white_input && !has_field_border(frame, bounds))
                // A centred caption is a button's, also on a wide white box (the light-theme
                // "No thanks, continue to cancel" read TextBox): there the padding must be equal on
                // both sides, as a field's text starts at its left.
                || (label.is_some()
                    && caption_span.is_some_and(|(cx, w)| {
                        let off = (cx - bounds.center().0).abs();
                        let left_pad = cx - w / 2.0 - bounds.x;
                        if wide_white_input {
                            // Equal padding both sides (within 8 px or 8%), not touching the edge.
                            left_pad >= 6.0 && off * 2.0 <= (bounds.width * 0.08).max(8.0)
                        } else {
                            off <= bounds.width * 0.18
                        }
                    })))
        {
            role = ElementRole::Button;
        }
        // A tall white or bordered box with its text in the top-left corner is a multi-line
        // field (a message box showing "Write your reply"); a button centres its caption. The
        // detector called mail_reply's message box a Button, the state read made it
        // "[disabled]", and the model never typed into it (run 2026-12-22_0648 t2).
        if role == ElementRole::Button
            && bounds.width >= 200.0
            && (60.0..=360.0).contains(&bounds.height)
            && !filled_colored
            && (wide_white_input || has_field_border(frame, bounds))
            && !attached.is_empty()
            && attached.iter().all(|(b, _, _)| {
                (2.0..=28.0).contains(&(b.x - bounds.x))
                    && b.y - bounds.y <= 28.0
                    && b.bottom() <= bounds.y + bounds.height * 0.5
            })
        {
            role = ElementRole::TextBox;
        }
        // An outline that is empty, or has words at its left and room behind them: the small boxes of
        // a calculator and the search fields of two shops were Buttons, and nothing was typed there.
        let drawn = fields
            .iter()
            .find(|(f, _)| f.iou(&bounds) >= 0.8)
            .map(|(_, r)| *r);
        if drawn == Some(ElementRole::Dropdown) && role != ElementRole::Container {
            role = ElementRole::Dropdown;
        }
        if matches!(
            role,
            ElementRole::Button | ElementRole::Icon | ElementRole::Toggle
        ) && (drawn == Some(ElementRole::TextBox)
            // how many: a number alone in a small outline that is wider than high
            || label.as_deref().is_some_and(|l| {
                l.len() == 1 && l.bytes().all(|b| b.is_ascii_digit())
            }) && rects.iter().any(|r| {
                !r.filled
                    && r.bounds.iou(&bounds) >= 0.8
                    && (34.0..=120.0).contains(&r.bounds.width)
                    && r.bounds.height <= 44.0
                    && r.bounds.width >= r.bounds.height * 1.4
                    && has_neutral_border(frame, r.bounds)
            }))
        {
            role = ElementRole::TextBox;
        }
        if role == ElementRole::Icon && label.is_some() && bounds.width >= bounds.height * 2.2 {
            role = ElementRole::Button;
        }
        // Detect closed <select> / combo-box dropdowns via right-edge downward chevron or "Select ..." label.
        // A select left-aligns its value; a button centres its caption. A centred caption that
        // reaches the right-hand strip ("Find order") is letters, not a chevron.
        let centred_caption = attached.iter().any(|(b, _, _)| {
            b.width >= bounds.width * 0.30
                && (b.center().0 - bounds.center().0).abs() <= bounds.width * 0.12
        });
        if matches!(role, ElementRole::TextBox | ElementRole::Button)
            && bounds.width >= 80.0
            && (22.0..=58.0).contains(&bounds.height)
            && ((!centred_caption && detect_dropdown_chevron(frame, bounds))
                || label.as_deref().is_some_and(|l| {
                    let t = l.trim();
                    let lower = t.to_ascii_lowercase();
                    t.ends_with('▾')
                        || t.ends_with('⌄')
                        // "Choose a color and a size." under a form is a message, not a list
                        || (!t.ends_with('.')
                            && (lower.starts_with("select ") || lower.starts_with("choose ")))
                }))
        {
            role = ElementRole::Dropdown;
        }

        if elem_state.is_none()
            && matches!(
                role,
                ElementRole::Button | ElementRole::Toggle | ElementRole::Dropdown
            )
        {
            let mut state = estimate_button_state(frame, bounds, &hsv);
            // Only its words can look greyed out: a list with no value yet was called disabled, and
            // models scrolled past it in search of the real one.
            state.enabled |= role == ElementRole::Dropdown && attached.is_empty();
            elem_state = Some(state);
        }

        let safe_point = checkbox_sub_box
            .and_then(|cb| {
                cb.safe_interior_point(1.0)
                    .or_else(|| cb.safe_interior_point(0.5))
            })
            .or_else(|| {
                bounds
                    .safe_interior_point(2.0)
                    .or_else(|| bounds.safe_interior_point(0.5))
            });
        let conf = score_element(role, label.as_deref(), label_conf, base_conf, &hsv, query);

        let has_checked = elem_state.as_ref().and_then(|s| s.checked).is_some();
        if label.is_none()
            && !has_checked
            && base_conf < 0.35
            && interior_channel_spread(frame, bounds) < 12
        {
            continue;
        }

        let parts = match (checkbox_sub_box, text_part) {
            (Some(cb_box), Some((text_bounds, text))) => {
                vec![
                    ElementPart::new(PartKind::Control, None, cb_box),
                    ElementPart::new(PartKind::Text, Some(text), text_bounds),
                ]
            }
            (_, Some((text_bounds, text))) => {
                let main_kind = if role == ElementRole::Icon {
                    PartKind::Icon
                } else {
                    PartKind::Control
                };
                // When the caption sits in the lower part of the same box, the picture is the
                // part above it.
                let above = text_bounds.y - bounds.y;
                let main_bounds = if bounds.contains(
                    text_bounds.x + text_bounds.width / 2.0,
                    text_bounds.y + text_bounds.height / 2.0,
                ) && above >= bounds.height * 0.3
                {
                    BoundingBox::new(bounds.x, bounds.y, bounds.width, above).unwrap_or(bounds)
                } else {
                    bounds
                };
                vec![
                    ElementPart::new(main_kind, None, main_bounds),
                    ElementPart::new(PartKind::Text, Some(text), text_bounds),
                ]
            }
            (_, None) => Vec::new(),
        };
        let elem = UiElement {
            id: format!("t1:{idx}"),
            role,
            label,
            bounds,
            safe_point,
            calibrated: None,
            confidence: conf,
            provenance: TierLevel::T1Onnx,
            state: elem_state,
            parts,
            group: None,
            region: None,
        };
        if elem.validate().is_ok() {
            elements.push(elem);
        }
    }

    // Switches (pill + round knob) next to a short caption. The single-class detector folds them
    // into the surrounding row ("Automatically reply ... Automatic reply ..."), so an agent
    // could not find or click them. Found from pixels beside each caption instead.
    type SmallBox = (usize, BoundingBox, ElementRole, bool, String, BoundingBox);
    let is_line = |sp: &TextSpan| {
        let words = sp.text.split_whitespace().count();
        (1..=14).contains(&words) && (8.0..=32.0).contains(&sp.bounds.height)
    };
    // Several choices side by side ("[] Tuesday [] Wednesday") are read as one line of text: each
    // box in it is a control of its own, with the words beside it.
    let mut small_boxes: Vec<SmallBox> = Vec::new();
    let mut shared_lines: Vec<usize> = Vec::new();
    for (s_idx, sp) in roi_spans.iter().enumerate().filter(|(_, sp)| is_line(sp)) {
        if let Some((choices, text_left)) = choices_in_line(frame, sp.bounds, &sp.text) {
            if text_left {
                shared_lines.push(s_idx);
            }
            small_boxes.extend(
                choices
                    .into_iter()
                    .map(|(b, role, on, name, tb)| (s_idx, b, role, on, name, tb)),
            );
        }
    }
    let split_lines: Vec<usize> = small_boxes.iter().map(|b| b.0).collect();
    let single_boxes: Vec<SmallBox> = roi_spans
        .iter()
        .enumerate()
        .filter(|(i, sp)| is_line(sp) && !split_lines.contains(i))
        .filter_map(|(s_idx, sp)| {
            let name = strip_leading_widget_glyph_noise(&sp.text);
            // "O Medium": the line often starts at the box itself, whether or not its glyph was
            // read as a letter, so also look inside the head of the line.
            let mut starts = vec![sp.bounds.x];
            starts.extend(first_gap_in_line(frame, sp.bounds));
            // The browser's own circle stands 3 px before its words.
            if name.chars().any(char::is_lowercase) {
                starts.extend(
                    boxes_in_line(frame, sp.bounds)
                        .first()
                        .filter(|(b, _, _)| b.x <= sp.bounds.x + 8.0)
                        .map(|(b, _, _)| b.right() + 1.0),
                );
            }
            starts
                .into_iter()
                .find_map(|from| find_box_beside(frame, from, sp.bounds))
                // "O L" read off the box alone is not its caption
                .filter(|(b, _, _)| sp.bounds.right() >= b.right() + 12.0)
                .map(|(b, role, on)| {
                    // "OUSB-C cable": the box read as a letter, joined to the first word.
                    let mut cs = name.chars();
                    let glued = b.right() > sp.bounds.x + 6.0
                        && matches!(cs.next(), Some('O' | '0' | 'o'))
                        && cs.next().is_some_and(char::is_uppercase);
                    let name = if glued { name[1..].to_string() } else { name };
                    (s_idx, b, role, on, name, sp.bounds)
                })
        })
        .collect();
    small_boxes.extend(single_boxes);
    // "O Female": the detector drew one box round a choice and its words, and the words were read
    // from that box, so no line of text led to the circle in it.
    for e in elements.iter_mut() {
        let b = e.bounds;
        let Some(text) = e.label.as_deref().filter(|l| starts_with_box_glyph(l)) else {
            continue;
        };
        if !matches!(
            e.role,
            ElementRole::Button
                | ElementRole::TextBox
                | ElementRole::Icon
                | ElementRole::Checkbox
                | ElementRole::Radio
        ) || !(16.0..=44.0).contains(&b.height)
            || b.width < 36.0
            || has_field_border(frame, b)
        {
            continue;
        }
        let Ok(line) = BoundingBox::new(b.x + 2.0, b.center().1 - 7.0, b.width - 4.0, 14.0) else {
            continue;
        };
        let boxes = boxes_in_line(frame, line);
        if let [(at, role, on)] = boxes[..] {
            if at.x <= b.x + 16.0 && b.right() >= at.right() + 12.0 {
                let name = text.trim_start().trim_start_matches(['O', '0', 'o']);
                e.label = Some(name.trim_start().to_string());
                e.role = role;
                e.bounds = at;
                e.safe_point = at.safe_interior_point(1.0);
                e.parts = Vec::new();
                e.state = Some(ElementState {
                    enabled: true,
                    checked: Some(on),
                });
            }
        }
    }
    for (k, (s_idx, b, role, on, name, text_bounds)) in small_boxes.into_iter().enumerate() {
        let (bx, by) = b.center();
        // The detector's own box for it stays when it already reads as the same control.
        if elements.iter().any(|e| {
            e.bounds.contains(bx, by)
                && (e.role == ElementRole::Toggle
                    || (e.role == role
                        // one drawn round box and caption reads the tick as letters ("J- Aria")
                        && e.bounds.width <= e.bounds.height * 2.0
                        && e.label.as_deref().is_some_and(|l| {
                            compact_alnum(l).len() >= compact_alnum(&name).len().min(3)
                        })
                        && e.state.and_then(|s| s.checked) == Some(on)))
        }) {
            continue;
        }
        // Anything else drawn from this box or its line is the same control read less well: a
        // Button "Aria wireless headphones" over a ticked box hid that it was ticked, and the
        // next click unticked it (returns, every run up to 2026-12-22_1249).
        elements.retain(|e| {
            let over_box = e.bounds.contains(bx, by);
            let line = e
                .bounds
                .contains(text_bounds.center().0, text_bounds.center().1)
                && (e.bounds.x - b.x).abs() <= 30.0;
            // the same control drawn round its words as well ("ODark")
            if over_box
                && e.role == role
                && matches!(role, ElementRole::Checkbox | ElementRole::Radio)
                && e.bounds.height <= text_bounds.height.max(b.height) * 2.2
            {
                return false;
            }
            !((over_box || line)
                && e.bounds.height <= text_bounds.height.max(b.height) * 2.2
                && e.bounds.x >= b.x - 16.0
                && e.bounds.right() <= text_bounds.right().max(b.right()) + 90.0
                && matches!(
                    e.role,
                    ElementRole::Button
                        | ElementRole::TextBox
                        | ElementRole::Icon
                        | ElementRole::Checkbox
                        | ElementRole::Radio
                ))
        });
        attached_span_indices[s_idx] = !shared_lines.contains(&s_idx);
        let elem = UiElement {
            id: format!("t1:box{k}"),
            role,
            label: Some(name.clone()),
            bounds: b,
            safe_point: b.safe_interior_point(1.0),
            calibrated: None,
            confidence: 0.92,
            provenance: TierLevel::T1Onnx,
            state: Some(ElementState {
                enabled: true,
                checked: Some(on),
            }),
            parts: vec![
                ElementPart::new(PartKind::Control, None, b),
                ElementPart::new(PartKind::Text, Some(name), text_bounds),
            ],
            group: None,
            region: None,
        };
        if elem.validate().is_ok() {
            elements.push(elem);
        }
    }
    // Emit remaining unattached text spans as TextLabel elements.
    let mut next_id = elements.len();
    let text_lines: Vec<(BoundingBox, String)> = roi_spans
        .iter()
        .map(|sp| (sp.bounds, sp.text.clone()))
        .collect();
    let colon_lines: Vec<TextSpan> = roi_spans
        .iter()
        .filter(|sp| sp.text.contains(':'))
        .cloned()
        .collect();
    for (s_idx, span) in roi_spans.into_iter().enumerate() {
        if attached_span_indices[s_idx] || span.text.is_empty() {
            continue;
        }
        // A text field the detector missed: its placeholder would otherwise read as plain text,
        // and an agent would never type into it.
        let words = span.text.split_whitespace().count();
        let field = if (1..=4).contains(&words) && (8.0..=32.0).contains(&span.bounds.height) {
            find_field_around(frame, span.bounds)
        } else {
            None
        };
        if let Some(fb) = field {
            let elem = UiElement {
                id: format!("t1:{next_id}"),
                role: ElementRole::TextBox,
                label: Some(span.text),
                bounds: fb,
                safe_point: fb
                    .safe_interior_point(2.0)
                    .or_else(|| fb.safe_interior_point(0.0)),
                calibrated: None,
                confidence: span.confidence.clamp(0.3, 0.9),
                provenance: TierLevel::T1Onnx,
                state: Some(ElementState {
                    enabled: true,
                    checked: None,
                }),
                parts: Vec::new(),
                group: None,
                region: None,
            };
            if elem.validate().is_ok() {
                elements.push(elem);
                next_id += 1;
            }
            continue;
        }
        let hsv = analyze_hsv(frame, span.bounds);
        let conf = score_element(
            ElementRole::TextLabel,
            Some(&span.text),
            span.confidence,
            span.confidence,
            &hsv,
            query,
        );
        let safe_point = span
            .bounds
            .safe_interior_point(1.0)
            .or_else(|| span.bounds.safe_interior_point(0.0));
        let elem = UiElement {
            id: format!("t1:{next_id}"),
            role: ElementRole::TextLabel,
            label: Some(span.text),
            bounds: span.bounds,
            safe_point,
            calibrated: None,
            confidence: conf,
            provenance: TierLevel::T1Onnx,
            state: None,
            parts: Vec::new(),
            group: None,
            region: None,
        };
        if elem.validate().is_ok() {
            elements.push(elem);
            next_id += 1;
        }
    }

    for (bounds, on, text, text_bounds) in switches {
        if let Some(e) = elements.iter_mut().find(|e| {
            matches!(
                e.role,
                ElementRole::Toggle | ElementRole::Checkbox | ElementRole::Radio
            ) && e.bounds.iou(&bounds) > 0.3
        }) {
            // The detector's own box for it has no name, and a coloured track gave no state: a
            // switch just turned on came back as a nameless one, and the model clicked it off
            // again (auto_reply `2026-12-22_1803` t3).
            if e.role == ElementRole::Toggle {
                if e.state.and_then(|s| s.checked).is_none() {
                    e.state = Some(ElementState {
                        enabled: true,
                        checked: Some(on),
                    });
                }
                if e.label.is_none() {
                    e.label = Some(text.clone());
                    e.parts = vec![
                        ElementPart::new(PartKind::Control, None, e.bounds),
                        ElementPart::new(PartKind::Text, Some(text), text_bounds),
                    ];
                }
            }
            continue;
        }
        let elem = UiElement {
            id: format!("t1:{next_id}"),
            role: ElementRole::Toggle,
            label: Some(text.clone()),
            bounds,
            safe_point: bounds.safe_interior_point(1.0),
            calibrated: None,
            confidence: 0.80,
            provenance: TierLevel::T1Onnx,
            state: Some(ElementState {
                enabled: true,
                checked: Some(on),
            }),
            parts: vec![
                ElementPart::new(PartKind::Control, None, bounds),
                ElementPart::new(PartKind::Text, Some(text), text_bounds),
            ],
            group: None,
            region: None,
        };
        if elem.validate().is_ok() {
            elements.push(elem);
            next_id += 1;
        }
    }

    // Label-to-Control association:
    // (1) Above (v_gap in 2..=42, x_diff <= 36) for TextBox/Dropdown/Slider.
    // (2) Same-row Left -> Control on Right (h_gap in 2..=340, no intervening element center) onto
    //     unlabeled TextBox, Toggle, Dropdown, Slider, or small unlabeled rectangular Button.
    // (3) Same-row Checkbox/Radio on Left -> Label on Right (h_gap in -2..=28).
    let text_labels: Vec<(usize, BoundingBox, String, f32)> = elements
        .iter()
        .enumerate()
        .filter(|(_, e)| e.role == ElementRole::TextLabel)
        .filter_map(|(i, e)| {
            e.label
                .as_ref()
                .filter(|l| !l.trim().is_empty())
                .map(|l| (i, e.bounds, l.clone(), e.confidence))
        })
        .collect();
    // A checkbox's caption can also come out as its own Button (the detector boxes the text):
    // returns `2026-12-22_0510` t1 had Button "Aria wired earbuds" beside an unnamed box.
    let button_captions: Vec<(usize, BoundingBox, String, f32)> = elements
        .iter()
        .enumerate()
        .filter(|(_, e)| e.role == ElementRole::Button && e.bounds.height <= 40.0)
        .filter_map(|(i, e)| {
            e.label
                .as_ref()
                .filter(|l| !l.trim().is_empty())
                .map(|l| (i, e.bounds, l.clone(), e.confidence))
        })
        .collect();
    let elem_centers: Vec<(usize, f32, f32)> = elements
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let (cx, cy) = e.bounds.center();
            (i, cx, cy)
        })
        .collect();
    let mut suppressed_labels = vec![false; elements.len()];

    for (el_idx, el) in elements.iter_mut().enumerate() {
        if el.label.is_some() {
            continue;
        }
        let is_above_target = matches!(
            el.role,
            ElementRole::TextBox | ElementRole::Dropdown | ElementRole::Slider
        );
        let is_small_unlabeled_btn =
            el.role == ElementRole::Button && el.bounds.width <= 180.0 && el.bounds.height <= 48.0;
        let is_right_control_target = matches!(
            el.role,
            ElementRole::TextBox
                | ElementRole::Toggle
                | ElementRole::Dropdown
                | ElementRole::Slider
        ) || is_small_unlabeled_btn;
        let is_checkbox_or_radio = matches!(el.role, ElementRole::Checkbox | ElementRole::Radio);

        if !is_above_target && !is_right_control_target && !is_checkbox_or_radio {
            continue;
        }

        let (_, el_cy) = el.bounds.center();
        let mut best: Option<(f32, usize, BoundingBox, &str, f32, bool)> = None;

        let candidates = text_labels
            .iter()
            .chain(button_captions.iter().filter(|_| is_checkbox_or_radio));
        for (l_idx, lb, ltext, lconf) in candidates {
            if suppressed_labels[*l_idx] {
                continue;
            }
            let (_, lb_cy) = lb.center();
            let same_row = (lb_cy - el_cy).abs() <= lb.height.max(el.bounds.height) * 0.75;

            if is_above_target {
                let v_gap = el.bounds.y - lb.bottom();
                let x_diff = (el.bounds.x - lb.x).abs();
                // From -4: detector boxes are a few px loose, and a caption 1 px above its field
                // ("Full name") otherwise lost to the line above it (the flight summary).
                if (-4.0..=42.0).contains(&v_gap) && x_diff <= 36.0 {
                    let dist = v_gap.max(0.0) + x_diff * 0.5;
                    if best.is_none_or(|(bd, ..)| dist < bd) {
                        best = Some((dist, *l_idx, *lb, ltext.as_str(), *lconf, false));
                    }
                }
            }

            if same_row && is_right_control_target {
                let h_gap = el.bounds.x - lb.right();
                let max_h_gap = if el.role == ElementRole::Button {
                    90.0
                } else {
                    340.0
                };
                // From -8: both boxes are drawn a few px loose, so "Customer name:" overlaps
                // the field right after it.
                if (-8.0..=max_h_gap).contains(&h_gap) {
                    let row_tol = lb.height.max(el.bounds.height) * 0.75;
                    let has_intervening = elem_centers.iter().any(|&(other_i, ocx, ocy)| {
                        other_i != el_idx
                            && other_i != *l_idx
                            && (ocy - el_cy).abs() <= row_tol
                            && ocx > lb.right()
                            && ocx < el.bounds.x.max(lb.right())
                    });
                    if !has_intervening {
                        let dist = h_gap + (lb_cy - el_cy).abs() * 0.5;
                        if best.is_none_or(|(bd, ..)| dist < bd) {
                            best = Some((dist, *l_idx, *lb, ltext.as_str(), *lconf, true));
                        }
                    }
                }
            }

            if same_row && is_checkbox_or_radio {
                let h_gap = lb.x - el.bounds.right();
                // The text line often starts at the box itself, not after it.
                let line_holds_box = lb.x >= el.bounds.x - 8.0
                    && lb.x <= el.bounds.right()
                    && lb.right() >= el.bounds.right() + 10.0;
                if (-2.0..=28.0).contains(&h_gap) || line_holds_box {
                    let dist = h_gap.max(0.0) + (lb_cy - el_cy).abs() * 0.5;
                    if best.is_none_or(|(bd, ..)| dist < bd) {
                        best = Some((dist, *l_idx, *lb, ltext.as_str(), *lconf, true));
                    }
                }
            }
        }

        if let Some((_, l_idx, lb, ltext, lconf, add_parts_and_suppress)) = best {
            el.label = Some(if is_checkbox_or_radio {
                strip_leading_widget_glyph_noise(ltext)
            } else {
                ltext.to_string()
            });
            el.confidence = el.confidence.max(lconf * 0.95);
            if add_parts_and_suppress {
                suppressed_labels[l_idx] = true;
                if el.parts.is_empty() {
                    el.parts = vec![
                        ElementPart::new(PartKind::Control, None, el.bounds),
                        ElementPart::new(PartKind::Text, Some(ltext.to_string()), lb),
                    ];
                }
            }
        }
    }

    // Suppress inner TextBox/TextLabel boxes (>= 80% contained) inside a larger Button/Toggle/Dropdown,
    // promoting the inner text onto the outer control when it has no label or a lower-score one.
    let mut suppressed = suppressed_labels;
    let mut promotions: Vec<(usize, String, f32)> = Vec::new();
    for (i, inner) in elements.iter().enumerate() {
        if !matches!(inner.role, ElementRole::TextBox | ElementRole::TextLabel) {
            continue;
        }
        for (j, outer) in elements.iter().enumerate() {
            if i == j
                || !matches!(
                    outer.role,
                    ElementRole::Button | ElementRole::Toggle | ElementRole::Dropdown
                )
                || outer.bounds.area() < inner.bounds.area() * 1.5
                || containment_ratio(&inner.bounds, &outer.bounds) < 0.80
            {
                continue;
            }
            suppressed[i] = true;
            if let Some(text) = &inner.label {
                if outer.label.is_none() || outer.confidence < inner.confidence {
                    promotions.push((j, text.clone(), inner.confidence));
                }
            }
            break;
        }
    }
    for (j, text, conf) in promotions {
        if let Some(outer) = elements.get_mut(j) {
            if outer.label.is_none() || outer.confidence < conf {
                outer.label = Some(text);
                outer.confidence = outer.confidence.max(conf);
            }
        }
    }
    // A nameless checkbox or radio inside a named one is that one, boxed twice.
    for i in 0..elements.len() {
        let inner = &elements[i];
        if inner.label.is_none()
            && matches!(inner.role, ElementRole::Checkbox | ElementRole::Radio)
            && elements.iter().enumerate().any(|(j, o)| {
                j != i
                    && o.role == inner.role
                    && o.label.is_some()
                    && (containment_ratio(&inner.bounds, &o.bounds) >= 0.70
                        || containment_ratio(&o.bounds, &inner.bounds) >= 0.70)
            })
        {
            suppressed[i] = true;
        }
    }
    let mut keep_iter = suppressed.into_iter();
    elements.retain(|_| !keep_iter.next().unwrap_or(false));

    let role_hint = query.and_then(|q| q.role_hint);
    elements.sort_by(|a, b| {
        b.confidence
            .total_cmp(&a.confidence)
            .then_with(|| (role_hint == Some(b.role)).cmp(&(role_hint == Some(a.role))))
            .then_with(|| role_priority(b.role).cmp(&role_priority(a.role)))
            .then_with(|| b.bounds.area().total_cmp(&a.bounds.area()))
    });

    // Deduplicate overlapping/same-control duplicates while preserving small interactive icons
    // nested inside wide search bars/toolbars (where outer.area() > inner.area() * 4.0 and roles differ).
    let mut deduped: Vec<UiElement> = Vec::with_capacity(elements.len());
    for mut cand in elements {
        let mut drop_cand = false;
        let mut kept_idx = 0usize;
        let mut i = 0usize;
        while i < deduped.len() {
            let kept = &deduped[i];
            let iou = kept.bounds.iou(&cand.bounds);
            let same_label =
                labels_equivalent_or_contained(kept.label.as_deref(), cand.label.as_deref());

            if iou >= 0.55 {
                drop_cand = true;
                kept_idx = i;
                break;
            }

            // One link on a longer line of text ("comments" on a nav bar, an author in a byline)
            // repeats part of the line's words but is a control of its own: keep both.
            if link_on_line(&cand, kept) || link_on_line(kept, &cand) {
                i += 1;
                continue;
            }

            // A box in a longer line ("Search on: O Package names") has some of the line's words and is
            // no copy of it.
            let choice_in_line = |tick: &UiElement, line: &UiElement| {
                matches!(tick.role, ElementRole::Checkbox | ElementRole::Radio)
                    && line.role == ElementRole::TextLabel
                    && line.bounds.width >= tick.bounds.width * 2.5
            };
            if choice_in_line(&cand, kept) || choice_in_line(kept, &cand) {
                i += 1;
                continue;
            }

            // The magnifier in a search field is named "Search" like the field: the field was dropped
            // for it (wikipedia.org), and nothing was left to type into.
            let sign_in_field = |icon: &UiElement, field: &UiElement| {
                icon.role == ElementRole::Icon
                    && field.role == ElementRole::TextBox
                    && icon.bounds.width <= field.bounds.width * 0.3
            };
            if sign_in_field(kept, &cand) || sign_in_field(&cand, kept) {
                i += 1;
                continue;
            }

            // Suppress overlap-band TextLabel/TextBox twins with equal/contained normalized text.
            let max_cont = containment_ratio(&cand.bounds, &kept.bounds)
                .max(containment_ratio(&kept.bounds, &cand.bounds));
            if same_label && (iou >= 0.30 || max_cont >= 0.65) {
                drop_cand = true;
                kept_idx = i;
                break;
            }

            // Suppress sub-icon fragments >= 80% inside a larger Icon (area >= 2x).
            if kept.role == ElementRole::Icon
                && cand.role == ElementRole::Icon
                && kept.bounds.area() >= cand.bounds.area() * 2.0
                && containment_ratio(&cand.bounds, &kept.bounds) >= 0.80
            {
                drop_cand = true;
                kept_idx = i;
                break;
            }
            if cand.role == ElementRole::Icon
                && kept.role == ElementRole::Icon
                && cand.bounds.area() >= kept.bounds.area() * 2.0
                && containment_ratio(&kept.bounds, &cand.bounds) >= 0.80
            {
                cand.confidence = cand.confidence.max(kept.confidence);
                let removed = deduped.remove(i);
                if cand.parts.is_empty() {
                    cand.parts = removed.parts;
                }
                continue;
            }

            let kept_wraps_cand = kept.role != ElementRole::Container
                && containment_ratio(&cand.bounds, &kept.bounds) >= 0.75
                && (same_label
                    || cand.role == ElementRole::TextLabel
                    || (cand.label.is_none() && kept.bounds.area() <= cand.bounds.area() * 3.5));
            if kept_wraps_cand {
                drop_cand = true;
                kept_idx = i;
                break;
            }

            let cand_wraps_kept = cand.role != ElementRole::Container
                && containment_ratio(&kept.bounds, &cand.bounds) >= 0.75
                && (same_label
                    || kept.role == ElementRole::TextLabel
                    || (kept.label.is_none() && cand.bounds.area() <= kept.bounds.area() * 3.5));
            if cand_wraps_kept {
                cand.confidence = cand.confidence.max(kept.confidence);
                let removed = deduped.remove(i);
                if cand.parts.is_empty() {
                    cand.parts = removed.parts;
                }
                continue;
            }

            // A second icon is no caption: the page's menu sign, under the browser's own, was dropped.
            if kept.role == ElementRole::Icon
                && cand.role != ElementRole::Icon
                && same_label
                && caption_below_icon_distance(
                    &cand.bounds,
                    cand.label.as_deref().unwrap_or(""),
                    &kept.bounds,
                )
                .is_some()
            {
                drop_cand = true;
                kept_idx = i;
                break;
            }
            if cand.role == ElementRole::Icon
                && kept.role != ElementRole::Icon
                && same_label
                && caption_below_icon_distance(
                    &kept.bounds,
                    kept.label.as_deref().unwrap_or(""),
                    &cand.bounds,
                )
                .is_some()
            {
                cand.confidence = cand.confidence.max(kept.confidence);
                let removed = deduped.remove(i);
                if cand.parts.is_empty() {
                    cand.parts = removed.parts;
                }
                continue;
            }

            i += 1;
        }
        // An unnamed box over a switch, checkbox or radio that was read from its pixels says
        // nothing itself: it becomes that control. The confident nameless Icon used to win, and
        // mail's "Automatic reply" switch vanished (seed 2, in every run).
        let covers_known_control = drop_cand
            && deduped[kept_idx].label.is_none()
            && matches!(
                deduped[kept_idx].role,
                ElementRole::Icon | ElementRole::Button
            )
            && matches!(
                cand.role,
                ElementRole::Toggle | ElementRole::Checkbox | ElementRole::Radio
            )
            && cand.label.is_some()
            && deduped[kept_idx].bounds.iou(&cand.bounds) >= 0.45;
        if covers_known_control {
            cand.confidence = cand.confidence.max(deduped[kept_idx].confidence);
            deduped[kept_idx] = cand;
        } else if !drop_cand {
            deduped.push(cand);
        } else if deduped[kept_idx].parts.is_empty() && !cand.parts.is_empty() {
            deduped[kept_idx].parts = cand.parts;
        }
    }

    // Apply spatial context priors (window-chrome trio, nav cluster, search-in-textbox, Home+Menu)
    // after deduplication without clobbering existing OCR text labels.
    apply_spatial_icon_priors(&mut deduped, frame);
    // "Soccer: []": the words with the colon name the box after them. Only now: with the same name as
    // the line it stands in, the box was dropped as a second copy of that line.
    for e in deduped.iter_mut() {
        if e.label.is_none() && matches!(e.role, ElementRole::Checkbox | ElementRole::Radio) {
            e.label = caption_left_of(&colon_lines, e.bounds);
        }
    }
    mark_selected_in_group(&mut deduped, frame, &rects);
    mark_selected_box_in_row(&mut deduped, &rects);
    level_roles_in_lists(&mut deduped, &text_lines, &rects);
    trim_wide_list_items(&mut deduped, &text_lines);
    aim_at_words(&mut deduped, &text_lines);
    drop_plain_words(&mut deduped, frame, &rects);
    crate::links::add_links(&mut deduped, frame, &text_lines, &rects);
    if let Some(ocr) = onnx_ocr {
        complete_letter_grid(&mut deduped, frame, |b| {
            ocr.recognize_boxes(frame, std::slice::from_ref(&b))
                .ok()?
                .into_iter()
                .next()
                .map(|s| (s.text, s.confidence))
        });
    }
    for (n, b) in find_menu_signs(frame).into_iter().enumerate() {
        let (cx, cy) = b.center();
        // Anything of a button's size over it already stands for it.
        if deduped.iter().any(|e| {
            e.role != ElementRole::Container
                && e.bounds.contains(cx, cy)
                && e.bounds.width <= 220.0
                && e.bounds.height <= 80.0
        }) {
            continue;
        }
        deduped.push(UiElement {
            id: format!("t1:menu{n}"),
            role: ElementRole::Icon,
            label: Some("Menu".to_string()),
            bounds: b,
            safe_point: b.safe_interior_point(1.0),
            calibrated: None,
            confidence: 0.80,
            provenance: TierLevel::T0Classical,
            state: None,
            parts: Vec::new(),
            group: None,
            region: None,
        });
    }

    deduped.sort_by(|a, b| {
        b.confidence
            .total_cmp(&a.confidence)
            .then_with(|| (role_hint == Some(b.role)).cmp(&(role_hint == Some(a.role))))
            .then_with(|| role_priority(b.role).cmp(&role_priority(a.role)))
            .then_with(|| b.bounds.area().total_cmp(&a.bounds.area()))
    });
    deduped.truncate(MAX_OUTPUT_ELEMENTS);

    deduped
}

/// The one capital letter a label consists of, stray marks aside ("A-").
fn lone_capital(label: Option<&str>) -> Option<char> {
    let mut letters = label?.chars().filter(|c| c.is_alphanumeric());
    let c = letters.next()?;
    (letters.next().is_none() && c.is_uppercase()).then_some(c)
}

/// Where values lie close together: the mean of each run whose steps are at most `tol`, and its size.
fn clusters(mut v: Vec<f32>, tol: f32) -> Vec<(f32, usize)> {
    v.sort_by(f32::total_cmp);
    let mut out: Vec<(f32, usize)> = Vec::new();
    for x in v {
        match out.last_mut() {
            Some((mean, n)) if x - *mean <= tol => {
                *mean = (*mean * *n as f32 + x) / (*n as f32 + 1.0);
                *n += 1;
            }
            _ => out.push((x, 1)),
        }
    }
    out
}

/// Fills in an index of single letters laid out in columns. The detectors find some of its
/// letters and miss others ("P" on mathworld.wolfram.com/letters, so the entry could not be
/// reached), and box others across two columns. The letters found give the columns and rows; each
/// cell without a letter is read, and a box across columns is cut back to its letter.
fn complete_letter_grid(
    elements: &mut Vec<UiElement>,
    frame: RawFrameView<'_>,
    read: impl Fn(BoundingBox) -> Option<(String, f32)>,
) {
    const SMALL: f32 = 48.0;
    let small = |b: &BoundingBox| b.width <= SMALL && b.height <= SMALL;
    let found: Vec<(BoundingBox, char)> = elements
        .iter()
        .filter_map(|e| lone_capital(e.label.as_deref()).map(|c| (e.bounds, c)))
        .filter(|(b, _)| b.height <= SMALL)
        .collect();
    let distinct: std::collections::BTreeSet<char> = found.iter().map(|f| f.1).collect();
    if distinct.len() < 6 {
        return;
    }
    let xs = found
        .iter()
        .filter(|(b, _)| small(b))
        .map(|(b, _)| b.center().0);
    let columns: Vec<f32> = clusters(xs.collect(), 10.0)
        .into_iter()
        .filter(|c| c.1 >= 2)
        .map(|c| c.0)
        .collect();
    if columns.len() < 2 || columns.windows(2).any(|w| w[1] - w[0] < SMALL) {
        return;
    }
    let near = |x: f32| columns.iter().any(|c| (c - x).abs() <= 10.0);
    let ys = elements
        .iter()
        .filter(|e| {
            let letter = lone_capital(e.label.as_deref()).is_some();
            (letter && e.bounds.height <= SMALL)
                || (e.label.is_none() && small(&e.bounds) && near(e.bounds.center().0))
        })
        .map(|e| e.bounds.center().1);
    let rows: Vec<f32> = clusters(ys.collect(), 7.0).iter().map(|r| r.0).collect();
    if rows.len() < 3 || rows.windows(2).any(|w| w[1] - w[0] < 14.0) {
        return;
    }
    let half = rows
        .windows(2)
        .map(|w| (w[1] - w[0]) / 2.0)
        .fold(17.0, f32::min);

    let mut cells: Vec<(BoundingBox, char, f32)> = Vec::new();
    for &y in &rows {
        for &x in &columns {
            let Some(ink) = BoundingBox::new(x - 17.0, y - half, 34.0, half * 2.0)
                .ok()
                .and_then(|b| first_ink_line(frame, b))
            else {
                continue;
            };
            let mut reads = Vec::new();
            for (px, py) in [(3.0, 2.0), (5.0, 4.0)] {
                if let Ok(v) = BoundingBox::new(
                    ink.x - px,
                    ink.y - py,
                    ink.width + 2.0 * px,
                    ink.height + 2.0 * py,
                ) {
                    reads.extend(read(v));
                }
            }
            let known = found
                .iter()
                .find(|(b, _)| small(b) && b.contains(x, y))
                .map(|f| f.1);
            // Among capitals an upright stroke is an I and a ring is an O.
            let as_capital = |t: &str| match t.trim_matches(|c: char| ".-_ ".contains(c)) {
                "l" | "1" | "|" | "I" => Some('I'),
                "0" | "o" | "O" => Some('O'),
                t => lone_capital(Some(&t.to_uppercase())).filter(|c| c.is_alphabetic()),
            };
            let agreed = match reads.as_slice() {
                [a, b] if as_capital(&a.0) == as_capital(&b.0) => as_capital(&a.0),
                _ => None,
            };
            let conf = reads.iter().map(|r| r.1).fold(0.0, f32::max);
            // A lone upright stroke is too little for the reader.
            let stroke = (ink.width <= ink.height * 0.3).then_some('I');
            // What two crops of the letter itself say goes before the name it had: "T" was "U".
            if let Some(c) = agreed.filter(|_| conf >= 0.50).or(stroke).or(known) {
                cells.push((ink, c, conf.clamp(0.5, 0.95)));
            }
        }
    }

    let columns_in = |b: &BoundingBox| {
        columns
            .iter()
            .filter(|c| b.x < **c && **c < b.right())
            .count()
    };
    let in_rows = |b: &BoundingBox| rows.iter().any(|y| (y - b.center().1).abs() <= 7.0);
    // Out go the boxes the cells replace: on one letter, or across columns with nothing else on them.
    elements.retain(|e| {
        let b = &e.bounds;
        let bare = e
            .label
            .as_deref()
            .is_none_or(|l| l.chars().filter(|c| c.is_alphanumeric()).count() <= 1);
        let replaced = cells.iter().any(|(ink, _, _)| {
            let (x, y) = ink.center();
            b.contains(x, y) && (small(b) || columns_in(b) >= 2)
        });
        !(bare && b.height <= SMALL && in_rows(b) && replaced)
    });
    for (n, (ink, c, conf)) in cells.into_iter().enumerate() {
        let Some(b) = BoundingBox::new(ink.x - 3.0, ink.y - 3.0, ink.width + 6.0, ink.height + 6.0)
            .ok()
            .and_then(|b| b.clamp_to_frame(frame.width, frame.height))
        else {
            continue;
        };
        elements.push(UiElement {
            id: format!("t1:letter{n}"),
            role: ElementRole::Button,
            label: Some(c.to_string()),
            bounds: b,
            safe_point: b.safe_interior_point(1.0),
            calibrated: None,
            confidence: conf,
            provenance: TierLevel::T1Onnx,
            state: None,
            parts: Vec::new(),
            group: None,
            region: None,
        });
    }
}

/// The first line of ink in a box: the bounds of its topmost small marks that do not touch the
/// box's edge. `None` when that line is not the size of a short number.
fn first_ink_line(frame: RawFrameView<'_>, b: BoundingBox) -> Option<BoundingBox> {
    let b = b.clamp_to_frame(frame.width, frame.height)?;
    let (x0, y0) = (b.x as usize + 2, b.y as usize + 2);
    let (w, h) = (
        (b.width as usize).checked_sub(4)?,
        (b.height as usize).checked_sub(4)?,
    );
    if w < 8 || h < 8 {
        return None;
    }
    let px: Vec<i32> = (0..w * h)
        .map(|i| {
            let [r, g, b, _] = frame.rgba_at((x0 + i % w) as u32, (y0 + i / w) as u32);
            (299 * r as i32 + 587 * g as i32 + 114 * b as i32) / 1000
        })
        .collect();
    let mut sorted = px.clone();
    sorted.sort_unstable();
    let bg = sorted[sorted.len() / 2];
    let mut seen = vec![false; w * h];
    let mut marks: Vec<[usize; 4]> = Vec::new();
    for start in 0..w * h {
        if seen[start] || (px[start] - bg).abs() < 45 {
            continue;
        }
        let mut m = [start % w, start / w, start % w, start / w];
        let mut todo = vec![start];
        seen[start] = true;
        while let Some(i) = todo.pop() {
            let (x, y) = (i % w, i / w);
            m = [m[0].min(x), m[1].min(y), m[2].max(x), m[3].max(y)];
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let j = ny * w + nx;
                    if !seen[j] && (px[j] - bg).abs() >= 45 {
                        seen[j] = true;
                        todo.push(j);
                    }
                }
            }
        }
        let edge = m[0] == 0 || m[1] == 0 || m[2] == w - 1 || m[3] == h - 1;
        if !edge && m[3] - m[1] >= 5 {
            marks.push(m);
        }
    }
    let top = *marks.iter().min_by_key(|m| m[1])?;
    let line = marks
        .iter()
        .filter(|m| m[1] <= top[3] && m[3] >= top[1])
        .fold(top, |a, m| {
            [
                a[0].min(m[0]),
                a[1].min(m[1]),
                a[2].max(m[2]),
                a[3].max(m[3]),
            ]
        });
    let (lw, lh) = (line[2] - line[0] + 1, line[3] - line[1] + 1);
    if !(7..=26).contains(&lh) || lw > lh * 3 {
        return None;
    }
    BoundingBox::new(
        (x0 + line[0]) as f32,
        (y0 + line[1]) as f32,
        lw as f32,
        lh as f32,
    )
    .ok()
}

/// A control much wider than its own words is clicked on the words, not in its empty middle: the box of
/// "Get FreeBSD" in the menu of freebsd.org took the whole band, and only the words are the link.
fn aim_at_words(elements: &mut [UiElement], lines: &[(BoundingBox, String)]) {
    for e in elements.iter_mut() {
        if !matches!(e.role, ElementRole::Button | ElementRole::TextLabel) || e.bounds.height > 80.0
        {
            continue;
        }
        let b = e.bounds;
        let mut own = lines.iter().map(|(l, _)| l).filter(|l| {
            let (x, y) = l.center();
            b.contains(x, y)
        });
        let (Some(line), None) = (own.next(), own.next()) else {
            continue; // none, or several of which any may be meant
        };
        let off = (line.center().0 - b.center().0).abs();
        if line.width >= 12.0 && line.width <= b.width * 0.7 && off > line.width / 2.0 {
            e.safe_point = line.safe_interior_point(1.0);
        }
    }
}

/// One item of an open list whose box runs far past the others' shared right edge is cut back to
/// it. The detector gave "12:30 PM" twice the width of its list, so its centre lay beside the list
/// and a scroll aimed at it moved nothing (calendar seed 8, 14 scrolls).
fn trim_wide_list_items(elements: &mut [UiElement], lines: &[(BoundingBox, String)]) {
    let item = |e: &UiElement| {
        matches!(e.role, ElementRole::Button | ElementRole::TextLabel) && e.bounds.height <= 60.0
    };
    let mut cuts = Vec::new();
    for (i, e) in elements.iter().enumerate() {
        if !item(e) {
            continue;
        }
        let b = e.bounds;
        let mut rights: Vec<f32> = elements
            .iter()
            .enumerate()
            .filter(|(j, o)| {
                *j != i
                    && item(o)
                    && (o.bounds.x - b.x).abs() <= 8.0
                    && (o.bounds.height - b.height).abs() <= 8.0
                    && (o.bounds.center().1 - b.center().1).abs() <= b.height * 5.0
                    && (o.bounds.center().1 - b.center().1).abs() >= b.height * 0.7
            })
            .map(|(_, o)| o.bounds.right())
            .collect();
        rights.sort_by(f32::total_cmp);
        if rights.len() < 3 {
            continue;
        }
        let edge = rights[rights.len() / 2];
        let agree = rights.iter().filter(|r| (*r - edge).abs() <= 8.0).count();
        // Its own words end before the edge; words past it are of the page behind the list
        // ("ncel" of a covered Cancel button in "7:30 AM ncel").
        let (own, behind): (Vec<_>, Vec<_>) = lines
            .iter()
            .filter(|(l, _)| b.contains(l.center().0, l.center().1))
            .partition(|(l, _)| l.right() <= edge);
        if agree >= 3
            && agree * 3 >= rights.len() * 2
            && b.right() > edge + 30.0
            && !own.is_empty()
            && behind.iter().all(|(l, _)| l.x >= edge - 14.0)
        {
            let name = (own.len() == 1 && !behind.is_empty()).then(|| own[0].1.clone());
            cuts.push((i, edge, name));
        }
    }
    for (i, edge, name) in cuts {
        if name.is_some() {
            elements[i].label = name;
        }
        let b = elements[i].bounds;
        if let Ok(nb) = BoundingBox::new(b.x, b.y, edge - b.x, b.height) {
            elements[i].bounds = nb;
        }
    }
}

/// Fill colour of a chip: the median luma and saturation of points just inside its edge,
/// where the background shows and its centred text does not.
fn chip_fill(frame: RawFrameView<'_>, bounds: BoundingBox) -> Option<(i32, i32)> {
    let inset = (bounds.width.min(bounds.height) * 0.15).max(3.0);
    let (x0, y0) = (bounds.x + inset, bounds.y + inset);
    let (x1, y1) = (bounds.right() - inset, bounds.bottom() - inset);
    if x1 <= x0
        || y1 <= y0
        || x1 >= frame.width as f32
        || y1 >= frame.height as f32
        || x0 < 0.0
        || y0 < 0.0
    {
        return None;
    }
    let mut lumas = Vec::new();
    let mut sats = Vec::new();
    for i in 0..=8 {
        let t = i as f32 / 8.0;
        for (x, y) in [
            (x0 + (x1 - x0) * t, y0),
            (x0 + (x1 - x0) * t, y1),
            (x0, y0 + (y1 - y0) * t),
            (x1, y0 + (y1 - y0) * t),
        ] {
            let [r, g, b, _] = frame.rgba_at(x as u32, y as u32);
            let (r, g, b) = (r as i32, g as i32, b as i32);
            lumas.push((299 * r + 587 * g + 114 * b) / 1000);
            sats.push(r.max(g).max(b) - r.min(g).min(b));
        }
    }
    lumas.sort_unstable();
    sats.sort_unstable();
    Some((lumas[lumas.len() / 2], sats[sats.len() / 2]))
}

/// In a set of four or more same-size chips with short labels (a date picker, a row of
/// tabs or a segmented control), the one filled in a clearly different colour is the
/// selected one: mark it `checked`. The model kept clicking an already chosen date
/// (calendar run 2026-12-22_0648, t3) because nothing said it was chosen.
fn mark_selected_in_group(
    elements: &mut [UiElement],
    frame: RawFrameView<'_>,
    rects: &[ControlRect],
) {
    let chip = |e: &UiElement| {
        matches!(
            e.role,
            ElementRole::Icon | ElementRole::Button | ElementRole::Toggle
        ) && e.state.and_then(|s| s.checked).is_none()
            && e.label
                .as_deref()
                .is_some_and(|l| !l.is_empty() && l.chars().count() <= 32)
            && (14.0..=64.0).contains(&e.bounds.height)
            && (14.0..=320.0).contains(&e.bounds.width)
    };
    let short = |e: &UiElement| e.label.as_deref().is_some_and(|l| l.chars().count() <= 14);
    let idx: Vec<usize> = (0..elements.len())
        .filter(|&i| chip(&elements[i]))
        .collect();
    let fills: Vec<Option<(i32, i32)>> = elements
        .iter()
        .enumerate()
        .map(|(i, e)| {
            if idx.contains(&i) {
                // A drawn box knows its inside; on a pill's exact box the sampled points fall
                // outside its round ends.
                match rects.iter().find(|r| r.bounds.iou(&e.bounds) >= 0.85) {
                    Some(r) => {
                        let [a, b, c] = r.inside.map(i32::from);
                        let sat = a.max(b).max(c) - a.min(b).min(c);
                        Some(((299 * a + 587 * b + 114 * c) / 1000, sat))
                    }
                    None => chip_fill(frame, e.bounds),
                }
            } else {
                None
            }
        })
        .collect();
    // Text pills of different widths ("Wrong item sent", "Defective or damaged": returns
    // 2026-12-22_0827 t2, clicked 15 more times once chosen) are a group when they sit side by
    // side: same height, same row, at most 24 px apart, chained.
    let pill_row = |i: usize| -> Vec<usize> {
        let mut group = vec![i];
        let mut k = 0;
        while k < group.len() {
            let bk = elements[group[k]].bounds;
            for &j in &idx {
                let bj = elements[j].bounds;
                if !group.contains(&j)
                    && (bj.height - bk.height).abs() <= 4.0
                    && (bj.y - bk.y).abs() <= 4.0
                    && (bj.x - bk.right()).max(bk.x - bj.right()) <= 24.0
                {
                    group.push(j);
                }
            }
            k += 1;
        }
        group
    };
    let mut picked = Vec::new();
    for &i in &idx {
        let Some(fi) = fills[i] else { continue };
        let bi = elements[i].bounds;
        // Look-alikes in the same row or column as this chip.
        let mut peers: Vec<(i32, i32)> = idx
            .iter()
            .filter(|&&j| j != i && short(&elements[i]) && short(&elements[j]))
            .filter(|&&j| {
                let bj = elements[j].bounds;
                (bj.width - bi.width).abs() <= 6.0
                    && (bj.height - bi.height).abs() <= 6.0
                    && ((bj.y - bi.y).abs() <= 4.0 || (bj.x - bi.x).abs() <= 4.0)
            })
            .filter_map(|&j| fills[j])
            .collect();
        // Two look-alikes are enough for a coloured pill when something else continues the
        // row: its fourth pill is sometimes read as plain text (returns `2026-12-22_0954` t5).
        // Three buttons with nothing beside them stay ambiguous (Back / Cancel / Save).
        let mut need = 3;
        if peers.len() < 3 {
            let group = pill_row(i);
            peers = group
                .iter()
                .filter(|&&j| j != i)
                .filter_map(|&j| fills[j])
                .collect();
            let cy = bi.y + bi.height / 2.0;
            let continued = (0..elements.len()).any(|k| {
                let bk = elements[k].bounds;
                !group.contains(&k)
                    && bk.height <= bi.height + 4.0
                    && (bk.y + bk.height / 2.0 - cy).abs() <= 6.0
                    && group.iter().any(|&g| {
                        let bg = elements[g].bounds;
                        (bk.x - bg.right()).max(bg.x - bk.right()) <= 30.0
                    })
            });
            if fi.1 > 60 && continued {
                need = 2;
            }
        }
        if peers.len() < need {
            continue;
        }
        let mut ls: Vec<i32> = peers.iter().map(|f| f.0).collect();
        ls.sort_unstable();
        let med = ls[ls.len() / 2];
        let peers_flat = peers.iter().all(|f| (f.0 - med).abs() <= 25);
        let odd = (fi.0 - med).abs() > 60 || fi.1 > 60 && (fi.0 - med).abs() > 30;
        if peers_flat && odd {
            picked.push(i);
        }
    }
    for i in picked {
        elements[i].state = Some(ElementState {
            enabled: true,
            checked: Some(true),
        });
    }
}

/// Gives the items of one list one role. In a column of bare text lines (no box drawn round
/// them) the detector boxed some and not others, so one email of an inbox read as a Button, the
/// next as plain text and a third as a text field, which steers a model to the first. The columns
/// are built from the text lines: the detector's boxes for them are loose.
fn level_roles_in_lists(
    elements: &mut Vec<UiElement>,
    lines: &[(BoundingBox, String)],
    rects: &[ControlRect],
) {
    let mut lines: Vec<&(BoundingBox, String)> = lines
        .iter()
        .filter(|(b, t)| {
            (8.0..=36.0).contains(&b.height)
                && t.chars().filter(|c| c.is_alphanumeric()).count() >= 2
                && !rects.iter().any(|r| {
                    r.bounds.height <= 60.0 && r.bounds.contains(b.center().0, b.center().1)
                })
        })
        .collect();
    lines.sort_by(|a, b| a.0.center().1.total_cmp(&b.0.center().1));
    let mut used = vec![false; lines.len()];
    let mut dropped = vec![false; elements.len()];
    for k in 0..lines.len() {
        if used[k] {
            continue;
        }
        let mut run = vec![k];
        let mut pitch: Option<f32> = None;
        for i in k + 1..lines.len() {
            let (a, b) = (&lines[run[run.len() - 1]].0, &lines[i].0);
            if used[i] || (a.x - b.x).abs() > 5.0 || (a.height - b.height).abs() > 8.0 {
                continue;
            }
            let step = b.center().1 - a.center().1;
            // closer lines are a paragraph, not a list
            if step < a.height.max(b.height) * 1.7 {
                continue;
            }
            if step > 120.0 || pitch.is_some_and(|p| (p - step).abs() > 5.0) {
                break;
            }
            pitch.get_or_insert(step);
            run.push(i);
        }
        if run.len() < 3 {
            continue;
        }
        for &i in &run {
            used[i] = true;
        }
        // The element of each line: named by it alone, and no taller than one item.
        let max_h = pitch.unwrap_or(0.0) * 1.2;
        let mut items: Vec<(usize, usize)> = Vec::new();
        for &l in &run {
            let (cx, cy) = lines[l].0.center();
            for (e_idx, e) in elements.iter().enumerate() {
                if matches!(
                    e.role,
                    ElementRole::Button | ElementRole::TextLabel | ElementRole::TextBox
                ) && e.bounds.height <= max_h
                    && e.bounds.contains(cx, cy)
                    && !rects.iter().any(|r| r.bounds.iou(&e.bounds) > 0.7)
                {
                    items.push((l, e_idx));
                }
            }
        }
        // A text field has a border; one "found" on a line of a list is the list's own divider.
        for &(l, e_idx) in &items {
            if elements[e_idx].role != ElementRole::TextBox {
                continue;
            }
            if items
                .iter()
                .any(|&(o, i)| o == l && i != e_idx && elements[i].role != ElementRole::TextBox)
            {
                dropped[e_idx] = true;
            } else {
                elements[e_idx].role = ElementRole::TextLabel;
                elements[e_idx].label = Some(lines[l].1.clone());
                elements[e_idx].parts.clear();
            }
        }
        items.retain(|&(_, i)| !dropped[i]);
        let buttons = items
            .iter()
            .filter(|&&(_, i)| elements[i].role == ElementRole::Button)
            .count();
        let role = if buttons * 3 >= items.len().max(1) {
            ElementRole::Button
        } else {
            ElementRole::TextLabel
        };
        for (_, i) in items {
            if elements[i].role != role {
                elements[i].role = role;
                elements[i].state = (role == ElementRole::Button).then_some(ElementState {
                    enabled: true,
                    checked: None,
                });
            }
        }
    }
    let mut gone = dropped.into_iter();
    elements.retain(|_| !gone.next().unwrap_or(false));
}

/// In a row of three or more drawn boxes of one height (tabs, sort chips, a taskbar), the one
/// whose inside has another colour is the chosen one. Exact boxes make a small difference safe to
/// read: a dark taskbar's active app is only 23 brighter than the others. Rows with an action
/// ("Back", "Cancel", "Save") are left alone: there the odd one out is the main button.
fn mark_selected_box_in_row(elements: &mut [UiElement], rects: &[ControlRect]) {
    const ACTIONS: [&str; 24] = [
        "save", "send", "submit", "cancel", "back", "delete", "ok", "next", "continue", "confirm",
        "add", "edit", "reply", "archive", "remove", "close", "apply", "search", "sign", "log",
        "accept", "reject", "download", "create",
    ];
    let boxes: Vec<(usize, &ControlRect)> = elements
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            matches!(
                e.role,
                ElementRole::Button | ElementRole::Icon | ElementRole::Toggle
            ) && e
                .label
                .as_deref()
                .is_some_and(|l| (1..=32).contains(&l.chars().count()))
                && (18.0..=64.0).contains(&e.bounds.height)
                && e.bounds.width <= 320.0
        })
        .filter_map(|(i, e)| {
            let r = rects.iter().find(|r| r.bounds.iou(&e.bounds) >= 0.85)?;
            Some((i, r))
        })
        .collect();
    let far = |a: [u8; 3], b: [u8; 3]| (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap_or(0);
    let mut done = vec![false; elements.len()];
    let mut picked = Vec::new();
    for &(i, _) in &boxes {
        if done[i] {
            continue;
        }
        let mut row: Vec<(usize, &ControlRect)> = Vec::new();
        let mut queue = vec![i];
        done[i] = true;
        while let Some(k) = queue.pop() {
            let Some(&(_, rk)) = boxes.iter().find(|(j, _)| *j == k) else {
                continue;
            };
            row.push((k, rk));
            for &(j, rj) in &boxes {
                let (a, b) = (rk.bounds, rj.bounds);
                if !done[j]
                    && (a.y - b.y).abs() <= 2.0
                    && (a.height - b.height).abs() <= 2.0
                    && (b.x - a.right()).max(a.x - b.right()) <= 24.0
                {
                    done[j] = true;
                    queue.push(j);
                }
            }
        }
        let action = row.iter().any(|(k, _)| {
            elements[*k].label.as_deref().is_some_and(|l| {
                let first = l.split_whitespace().next().unwrap_or("").to_lowercase();
                ACTIONS.contains(&first.as_str())
            })
        });
        let known = row
            .iter()
            .any(|(k, _)| elements[*k].state.and_then(|s| s.checked).is_some());
        if row.len() < 3 || action || known {
            continue;
        }
        let odd: Vec<usize> = row
            .iter()
            .filter(|(k, r)| {
                let others: Vec<_> = row.iter().filter(|(j, _)| j != k).collect();
                others.iter().all(|(_, o)| {
                    far(o.inside, others[0].1.inside) <= 6 && far(o.inside, r.inside) >= 14
                })
            })
            .map(|(k, _)| *k)
            .collect();
        if let [one] = odd[..] {
            picked.push(one);
        }
    }
    for i in picked {
        elements[i].state = Some(ElementState {
            enabled: true,
            checked: Some(true),
        });
    }
}

/// The search regions `analyze_structural_and_fuse` reads text from.
pub(crate) fn search_regions(frame: RawFrameView<'_>, rois: &[BoundingBox]) -> Vec<BoundingBox> {
    if rois.is_empty() {
        BoundingBox::new(0.0, 0.0, frame.width as f32, frame.height as f32)
            .into_iter()
            .collect()
    } else {
        rois.iter()
            .filter_map(|r| r.clamp_to_frame(frame.width, frame.height))
            .collect()
    }
}

/// Reads and deduplicates text in every search region. Independent of the UI detector, so the
/// caller can run it at the same time as detection.
pub(crate) fn collect_text_spans(
    frame: RawFrameView<'_>,
    search_rois: &[BoundingBox],
    onnx_ocr: Option<&OnnxOcrEngine>,
) -> Vec<TextSpan> {
    let mut roi_spans: Vec<TextSpan> = Vec::new();
    for &roi in search_rois {
        let spans = match onnx_ocr {
            Some(engine) => engine.detect_and_recognize(frame, roi).unwrap_or_default(),
            None => GlyphOcr::recognize_region(frame, roi),
        };
        roi_spans.extend(spans);
    }
    deduplicate_text_spans(roi_spans, frame.width, frame.height)
}

/// True when some of the control's text was read inside its box.
fn holds_text(spans: &[(BoundingBox, String, f32)], bounds: &BoundingBox) -> bool {
    spans.iter().any(|(b, t, _)| {
        span_inside_control(b, bounds) && t.chars().any(|c| c.is_ascii_alphanumeric())
    })
}

/// Fits the detector's controls to the boxes drawn on screen (see `rects.rs`):
/// - a control over a drawn box takes that box's exact bounds, and others on it go;
/// - a control that covers part of the box and cuts through its text is a fragment, and goes;
/// - a box nothing was detected on becomes a field or a button when its text says which.
///
/// Returns, for each control, whether it is a drawn box.
fn snap_to_rects(
    frame: RawFrameView<'_>,
    controls: &mut Vec<(BoundingBox, ElementRole, f32, HsvSignature)>,
    rects: &[ControlRect],
    spans: &[TextSpan],
    fields: &[(BoundingBox, ElementRole)],
) -> Vec<bool> {
    let n = controls.len();
    let mut boxed = vec![false; n];
    let mut gone = vec![false; n];
    // The drawn box each control matches best.
    let owner_of: Vec<Option<usize>> = controls
        .iter()
        .map(|(b, role, _, _)| {
            if *role == ElementRole::Container {
                return None;
            }
            rects
                .iter()
                .enumerate()
                .map(|(i, r)| (i, r.bounds.iou(b)))
                .filter(|(_, iou)| *iou >= 0.5)
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        })
        .collect();
    let mut added = Vec::new();
    for (ri, r) in rects.iter().enumerate() {
        let rb = r.bounds;
        let texts: Vec<&TextSpan> = spans
            .iter()
            .filter(|s| span_inside_control(&s.bounds, &rb))
            .collect();
        // Nothing but a line of words is in the box for a message. What the detector saw in it (a
        // container over half of it, a button in its lower half) would take the place of the field.
        if r.for_message() && texts.len() <= 1 {
            for c in 0..n {
                let b = controls[c].0;
                if owner_of[c] != Some(ri)
                    && (containment_ratio(&b, &rb) >= 0.75 || b.iou(&rb) >= 0.5)
                {
                    gone[c] = true;
                }
            }
        }
        // The detector boxed a field together with the name before it: the name is read as text and
        // names the field, which stands for itself.
        let field_role = fields.iter().find(|(f, _)| *f == rb).map(|(_, r)| *r);
        let is_field = field_role.is_some();
        if is_field {
            for c in 0..n {
                let b = controls[c].0;
                // What is in it is its own words, or a sign at its end.
                if owner_of[c] != Some(ri)
                    && (controls[c].1 != ElementRole::Icon
                        || field_role == Some(ElementRole::Dropdown))
                    && containment_ratio(&b, &rb) >= 0.75
                {
                    gone[c] = true;
                }
                if owner_of[c].is_none()
                    && controls[c].1 != ElementRole::Container
                    && containment_ratio(&rb, &b) >= 0.9
                    && b.height <= rb.height * 2.0
                    && b.width <= rb.width * 3.0 + 120.0
                {
                    gone[c] = true;
                }
            }
        }
        // Only a button-sized box is one control. A site's header bar is a filled box too, and
        // its links all cut its one line of text (Hacker News lost six of them).
        let one_control =
            rb.width <= 420.0 && texts.len() == 1 && texts[0].text.split_whitespace().count() <= 6;
        let cuts_text = |b: &BoundingBox| {
            one_control
                && texts.iter().any(|s| {
                    [b.x, b.right()]
                        .iter()
                        .any(|&x| s.bounds.x < x - 4.0 && s.bounds.right() > x + 4.0)
                })
        };
        // A search bar can hold a field, a list and a button side by side in one outline
        // (wikipedia.org): those are controls of their own, and the outline is none.
        let members: Vec<&BoundingBox> = (0..n)
            .filter(|&c| {
                !gone[c]
                    && controls[c].1 != ElementRole::Container
                    && containment_ratio(&controls[c].0, &rb) >= 0.75
                    && controls[c].0.height >= rb.height * 0.55
                    && controls[c].0.width >= 18.0
                    && !cuts_text(&controls[c].0)
            })
            .map(|c| &controls[c].0)
            .collect();
        let side_by_side = members.iter().any(|a| {
            a.width >= rb.width * 0.25
                && a.width <= rb.width * 0.92
                && members
                    .iter()
                    .any(|b| b.x >= a.right() - 6.0 || a.x >= b.right() - 6.0)
        });
        if side_by_side {
            continue;
        }
        let mut owner: Option<usize> = None;
        let mut fragment_conf = 0.0_f32;
        for c in 0..n {
            if gone[c] || controls[c].1 == ElementRole::Container {
                continue;
            }
            let b = controls[c].0;
            if owner_of[c] == Some(ri) {
                match owner {
                    Some(o) if controls[o].2 >= controls[c].2 => gone[c] = true,
                    prev => {
                        if let Some(o) = prev {
                            gone[o] = true;
                        }
                        owner = Some(c);
                    }
                }
            } else if owner_of[c].is_none()
                && containment_ratio(&b, &rb) >= 0.75
                && b.height >= rb.height * 0.55
                && cuts_text(&b)
            {
                gone[c] = true;
                fragment_conf = fragment_conf.max(controls[c].2);
            }
        }
        if let Some(o) = owner {
            controls[o].0 = rb;
            controls[o].3 = analyze_hsv(frame, rb);
            if r.for_message() {
                controls[o].1 = ElementRole::TextBox;
            }
            // Its outline is there, however unsure the detector was: three of seven boxes of a form
            // (openlibrary.org) were left out for it.
            if is_field {
                controls[o].2 = controls[o].2.max(0.50);
            }
            boxed[o] = true;
            continue;
        }
        let inside = (0..n)
            .filter(|&c| !gone[c] && containment_ratio(&controls[c].0, &rb) >= 0.75)
            .count();
        if is_field {
            added.push((
                rb,
                field_role.unwrap_or(ElementRole::TextBox),
                fragment_conf.max(0.50),
                analyze_hsv(frame, rb),
            ));
            continue;
        }
        if !((20.0..=58.0).contains(&rb.height) || r.for_message()) || texts.len() > 1 || inside > 1
        {
            continue;
        }
        let role = match texts.first() {
            Some(s) => {
                let words = s.text.split_whitespace().count();
                let left = s.bounds.x - rb.x;
                let right = rb.right() - s.bounds.right();
                if words <= 6
                    && !r.for_message()
                    && (left - right).abs() <= (rb.width * 0.1).max(10.0)
                    && left >= 3.0
                {
                    Some(ElementRole::Button)
                } else if (words <= 6 || r.for_message())
                    && !r.filled
                    && rb.width >= 100.0
                    && (2.0..=44.0).contains(&left)
                    && (r.for_message() || has_neutral_border(frame, rb))
                {
                    Some(ElementRole::TextBox)
                } else {
                    None
                }
            }
            None if !r.filled
                && inside == 0
                && rb.width >= 100.0
                && (r.for_message() || has_neutral_border(frame, rb)) =>
            {
                Some(ElementRole::TextBox)
            }
            None => None,
        };
        if let Some(role) = role {
            added.push((rb, role, fragment_conf.max(0.50), analyze_hsv(frame, rb)));
        }
    }
    // A control that begins or ends in the middle of a word ("rar" of "City Library") is the
    // detector cutting one name in two: it stands for the whole name. At a gap between words it is
    // left alone: links on one line ("Privacy policy", "Disclaimers") are often read as one text.
    for c in 0..n {
        if gone[c] || boxed[c] || !matches!(controls[c].1, ElementRole::Button | ElementRole::Icon)
        {
            continue;
        }
        let b = controls[c].0;
        let cut = spans.iter().find(|s| {
            let sb = s.bounds;
            s.text.split_whitespace().count() <= 3
                && (sb.center().1 - b.center().1).abs() <= sb.height * 0.5
                && b.height <= sb.height * 1.8
                && b.width < sb.width * 0.85
                && b.x >= sb.x - 6.0
                && b.right() <= sb.right() + 8.0
                && [b.x, b.right()]
                    .iter()
                    .any(|&x| x > sb.x + 8.0 && x < sb.right() - 8.0 && !gap_near(frame, sb, x))
        });
        let Some(s) = cut else { continue };
        let already = (0..n)
            .any(|o| o != c && !gone[o] && containment_ratio(&s.bounds, &controls[o].0) >= 0.8);
        if already {
            gone[c] = true;
        } else {
            controls[c].0 = s.bounds;
            controls[c].1 = ElementRole::Button;
            controls[c].3 = analyze_hsv(frame, s.bounds);
        }
    }
    let mut keep = gone.iter().map(|g| !g);
    controls.retain(|_| keep.next().unwrap_or(true));
    let mut keep = gone.iter().map(|g| !g);
    boxed.retain(|_| keep.next().unwrap_or(true));
    boxed.extend(added.iter().map(|_| true));
    controls.extend(added);
    boxed
}

/// False for the strong green, amber or red outline of a status banner ("Contact saved."); a
/// field's border is grey, slate or, with focus, blue.
fn has_neutral_border(frame: RawFrameView<'_>, b: BoundingBox) -> bool {
    let y = (b.center().1 as u32).min(frame.height - 1);
    let [r, g, bl, _] = frame.rgba_at((b.x as u32).min(frame.width - 1), y);
    let (mx, mn) = (r.max(g).max(bl), r.min(g).min(bl));
    mx < 102 || (mx - mn) as f32 / (mx as f32) < 0.65 || bl == mx
}

/// True when the line of text has a gap as wide as one between words within 9 px of `x`.
fn gap_near(frame: RawFrameView<'_>, line: BoundingBox, x: f32) -> bool {
    let (y0, y1) = (line.y as i32, line.bottom() as i32);
    let at = |x: i32, y: i32| {
        let x = x.clamp(0, frame.width as i32 - 1) as u32;
        let y = y.clamp(0, frame.height as i32 - 1) as u32;
        frame.luma_at(x, y)
    };
    let mut run = 0;
    for xx in x as i32 - 9..=x as i32 + 9 {
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for y in y0..=y1 {
            let v = at(xx, y);
            (lo, hi) = (lo.min(v), hi.max(v));
        }
        run = if hi - lo <= 24.0 { run + 1 } else { 0 };
        if run >= 3 {
            return true;
        }
    }
    false
}

/// Where the text goes on after the first glyph of a line, when a gap of 4 px or more follows
/// it: the caption's start in a line that begins at its own checkbox or radio.
fn first_gap_in_line(frame: RawFrameView<'_>, sp: BoundingBox) -> Option<f32> {
    let luma = |x: i32, y: i32| -> i32 {
        let x = x.clamp(0, frame.width as i32 - 1) as u32;
        let y = y.clamp(0, frame.height as i32 - 1) as u32;
        let [r, g, b, _] = frame.rgba_at(x, y);
        (299 * r as i32 + 587 * g as i32 + 114 * b as i32) / 1000
    };
    let (y0, y1) = (sp.y as i32, sp.bottom() as i32);
    let x0 = sp.x as i32;
    let mut above: Vec<i32> = (x0..sp.right() as i32).map(|x| luma(x, y0 - 1)).collect();
    if above.is_empty() {
        return None;
    }
    above.sort_unstable();
    let bg = above[above.len() / 2];
    let blank = |x: i32| (y0..=y1).all(|y| (luma(x, y) - bg).abs() <= 24);
    let mut run = 0;
    for x in x0 + 9..=x0 + (sp.height * 2.2) as i32 {
        if blank(x) {
            run += 1;
        } else if run >= 4 {
            return Some(x as f32);
        } else {
            run = 0;
        }
    }
    None
}

/// Strips leading OCR noise when a radio circle (`○`) or checkbox square (`□`) at the left
/// edge of a widget box was read as `"O "`, `"0 "`, `"o "`, or `"O c "` before the real label.
fn strip_leading_widget_glyph_noise(label: &str) -> String {
    let mut s = label.trim();
    for prefix in ["O c ", "0 c ", "O ", "0 ", "o ", "[] ", "[ ] "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            let trimmed = rest.trim();
            if trimmed.len() >= 2 {
                s = trimmed;
                break;
            }
        }
    }
    s.to_string()
}

/// True when a line or edge runs across most of the box near its top and its bottom and down
/// its left side: the drawn border of a text field. A sidebar link or a tab title is the same wide strip with no
/// such lines (sampled flat at 34 on the dark test pages, where the field border is a 60 line).
fn has_field_border(frame: RawFrameView<'_>, bounds: BoundingBox) -> bool {
    let luma = |x: u32, y: u32| -> i32 {
        let [r, g, b, _] = frame.rgba_at(x, y);
        (299 * r as i32 + 587 * g as i32 + 114 * b as i32) / 1000
    };
    let x0 = (bounds.x + bounds.width * 0.15).max(0.0) as u32;
    let x1 = ((bounds.x + bounds.width * 0.85) as u32).min(frame.width.saturating_sub(1));
    if x1 <= x0 + 12 || frame.height < 8 {
        return false;
    }
    let row_is_rule = |y: u32| -> bool {
        let mut n = 0u32;
        let mut hits = 0u32;
        let mut x = x0;
        while x <= x1 {
            let c = luma(x, y);
            if (c - luma(x, y - 2)).abs() > 12 || (c - luma(x, y + 2)).abs() > 12 {
                hits += 1;
            }
            n += 1;
            x += 3;
        }
        n > 0 && hits * 10 >= n * 7
    };
    let band_has_rule = |edge: f32| -> bool {
        let lo = (edge - 7.0).max(2.0) as u32;
        let hi = ((edge + 7.0) as u32).min(frame.height - 3);
        (lo..=hi).any(row_is_rule)
    };
    // A table row has the same lines above and below each cell; a field also closes its left
    // side. (Only the left: the detector's right edge often stops short of a wide field.)
    let y0 = (bounds.y + bounds.height * 0.15).max(0.0) as u32;
    let y1 = ((bounds.y + bounds.height * 0.85) as u32).min(frame.height.saturating_sub(1));
    let col_is_rule = |x: u32| -> bool {
        let mut n = 0u32;
        let mut hits = 0u32;
        for y in y0..=y1 {
            let c = luma(x, y);
            if (c - luma(x - 2, y)).abs() > 12 || (c - luma(x + 2, y)).abs() > 12 {
                hits += 1;
            }
            n += 1;
        }
        n > 0 && hits * 10 >= n * 8
    };
    let lo = (bounds.x - 7.0).max(2.0) as u32;
    let hi = ((bounds.x + 7.0) as u32).min(frame.width.saturating_sub(3));
    let left_side = y1 > y0 && (lo..=hi).any(col_is_rule);
    left_side && band_has_rule(bounds.y) && band_has_rule(bounds.bottom())
}

/// The closed box of a text field around a stray caption (its placeholder or typed text) that
/// the detector missed. Measured on the Northwind Returns order field: a 1-px border 25 luma
/// above the page, 676x38 px, placeholder 10 px in from the left. Walks out from the text to the
/// nearest rule on each side; all four must be there, close to the text on the left, top and
/// bottom, and the box must be field-sized with room to type beyond the text.
fn find_field_around(frame: RawFrameView<'_>, span: BoundingBox) -> Option<BoundingBox> {
    let (fw, fh) = (frame.width as i32, frame.height as i32);
    if fw < 16 || fh < 16 {
        return None;
    }
    let luma = |x: i32, y: i32| -> i32 {
        let [r, g, b, _] = frame.rgba_at(x.clamp(0, fw - 1) as u32, y.clamp(0, fh - 1) as u32);
        (299 * r as i32 + 587 * g as i32 + 114 * b as i32) / 1000
    };
    let col_is_rule = |x: i32, y0: i32, y1: i32| -> bool {
        let (mut n, mut hits) = (0, 0);
        for y in y0..=y1 {
            let c = luma(x, y);
            if (c - luma(x - 2, y)).abs() > 12 && (c - luma(x + 2, y)).abs() > 12 {
                hits += 1;
            }
            n += 1;
        }
        n > 0 && hits * 100 >= n * 85
    };
    let row_is_rule = |y: i32, x0: i32, x1: i32| -> bool {
        let (mut n, mut hits) = (0, 0);
        let mut x = x0;
        while x <= x1 {
            let c = luma(x, y);
            if (c - luma(x, y - 2)).abs() > 12 && (c - luma(x, y + 2)).abs() > 12 {
                hits += 1;
            }
            n += 1;
            x += 2;
        }
        n > 0 && hits * 100 >= n * 85
    };
    let (sx0, sy0) = (span.x as i32, span.y as i32);
    let (sx1, sy1) = (span.right() as i32, span.bottom() as i32);
    let left = (sx0 - 30..=sx0 - 2)
        .rev()
        .find(|&x| x >= 2 && col_is_rule(x, sy0 - 2, sy1 + 2))?;
    let top = (sy0 - 20..=sy0 - 2)
        .rev()
        .find(|&y| y >= 2 && row_is_rule(y, left + 4, sx1))?;
    let bottom = (sy1 + 2..=sy1 + 20).find(|&y| y < fh - 2 && row_is_rule(y, left + 4, sx1))?;
    let right =
        (sx1 + 4..=(sx1 + 1100).min(fw - 3)).find(|&x| col_is_rule(x, top + 3, bottom - 3))?;
    let (w, h) = (right - left, bottom - top);
    // Field-sized, room to type past the text, and closed along its whole top and bottom.
    if !(20..=64).contains(&h) || w < (span.width as i32) + 40 || w > 1100 {
        return None;
    }
    if !row_is_rule(top, left + 4, right - 4) || !row_is_rule(bottom, left + 4, right - 4) {
        return None;
    }
    // Its sides stop at its corners. A row in a bordered list has the list's own sides running
    // on above and below it (mail and contact lists read as stacks of fields without this).
    let side_runs_on = |x: i32| {
        (top - 14 >= 2 && col_is_rule(x, top - 14, top - 5))
            || (bottom + 14 < fh - 2 && col_is_rule(x, bottom + 5, bottom + 14))
    };
    if side_runs_on(left) || side_runs_on(right) {
        return None;
    }
    // A status banner ("Contact saved.", "Conversation archived.") is a closed box too, but its
    // border is a strong green, amber or red; a field's is grey or slate (h 220, s 0.45 on the
    // returns page), or blue when it has focus.
    let my = ((top + bottom) / 2).clamp(0, fh - 1) as u32;
    let status_border = (left - 1..=left + 1).any(|x| {
        let [r, g, b, _] = frame.rgba_at(x.clamp(0, fw - 1) as u32, my);
        let (mx, mn) = (r.max(g).max(b) as f32, r.min(g).min(b) as f32);
        if mx < 102.0 || (mx - mn) / mx < 0.65 {
            return false;
        }
        let d = mx - mn;
        let (r, g, b) = (r as f32, g as f32, b as f32);
        let hue = if mx == r {
            (60.0 * ((g - b) / d)).rem_euclid(360.0)
        } else if mx == g {
            60.0 * ((b - r) / d) + 120.0
        } else {
            60.0 * ((r - g) / d) + 240.0
        };
        !(190.0..=260.0).contains(&hue)
    });
    if status_border {
        return None;
    }
    Some(BoundingBox {
        x: left as f32,
        y: top as f32,
        width: w as f32,
        height: h as f32,
    })
}

/// A switch (rounded track with a round knob at one end) just left or right of a caption.
/// Returns its box and whether it is on (knob at the right). Measured on the test mail page:
/// dark theme page 38, track 63, knob 255; light theme page 255, track 218, knob 255 (the
/// same as the page, so the knob is only its ring); 42x24 px, 10 px from "Automatic reply".
/// Checkbox or radio in a detector box, which is a few px loose or tight around it.
fn tick_box_state(frame: RawFrameView<'_>, b: BoundingBox) -> Option<(ElementRole, bool)> {
    [0.0_f32, 2.0, 4.0, -2.0].into_iter().find_map(|m| {
        let view =
            BoundingBox::new(b.x - m, b.y - m, b.width + 2.0 * m, b.height + 2.0 * m).ok()?;
        read_tick_box(frame, view.clamp_to_frame(frame.width, frame.height)?)
    })
}

/// A checkbox or radio button just left of a caption, found from its pixels: a lone near-square
/// shape of 11-26 px within 26 px of `from`, on the page colour. The detector misses the plain
/// native ones on dark pages, and an agent then has nothing to click.
fn find_box_beside(
    frame: RawFrameView<'_>,
    from: f32,
    caption: BoundingBox,
) -> Option<(BoundingBox, ElementRole, bool)> {
    // The rows of a plain form can stand 19 px apart, where the next row's box shows 12 px up or
    // down. Looking less far takes icons and large letters for boxes, so there only the browser's
    // own size counts.
    find_box_within(frame, from, caption, 12, 26)
        .or_else(|| find_box_within(frame, from, caption, 8, 14))
}

fn find_box_within(
    frame: RawFrameView<'_>,
    from: f32,
    caption: BoundingBox,
    reach: i32,
    largest: i32,
) -> Option<(BoundingBox, ElementRole, bool)> {
    let luma = |x: i32, y: i32| -> i32 {
        let x = x.clamp(0, frame.width as i32 - 1) as u32;
        let y = y.clamp(0, frame.height as i32 - 1) as u32;
        let [r, g, b, _] = frame.rgba_at(x, y);
        (299 * r as i32 + 587 * g as i32 + 114 * b as i32) / 1000
    };
    let cy = caption.center().1.round() as i32;
    let start = from as i32 - 3;
    let bg = luma(start, cy);
    let differs = |x: i32, y: i32| (luma(x, y) - bg).abs() > 24;
    let col_hit = |x: i32| (cy - reach..=cy + reach).any(|y| differs(x, y));
    if col_hit(start) {
        return None;
    }
    let mut right = start;
    while !col_hit(right) {
        right -= 1;
        if start - right > 26 || right <= 3 {
            return None;
        }
    }
    let mut left = right;
    while left > 3 && right - left <= 27 && col_hit(left - 1) {
        left -= 1;
    }
    // Clear page on the far side too: a letter or an icon strip goes on.
    if left < 4 || (1..=3).any(|d| col_hit(left - d)) {
        return None;
    }
    let row_hit = |y: i32| (left..=right).any(|x| differs(x, y));
    let mut top = (cy - reach..=cy + reach).find(|&y| row_hit(y))?;
    while top > cy - 26 && row_hit(top - 1) {
        top -= 1;
    }
    let mut bottom = (cy - reach..=cy + reach).rev().find(|&y| row_hit(y))?;
    while bottom < cy + 26 && row_hit(bottom + 1) {
        bottom += 1;
    }
    let (w, h) = (right - left + 1, bottom - top + 1);
    if !(11..=largest).contains(&w) || !(11..=largest).contains(&h) || (w - h).abs() > 2 {
        return None;
    }
    let grown = |m: i32| {
        BoundingBox::new(
            (left - m) as f32,
            (top - m) as f32,
            (w + 2 * m) as f32,
            (h + 2 * m) as f32,
        )
        .ok()
    };
    let b = grown(3)?;
    [grown(2)?, b]
        .into_iter()
        .find_map(|view| read_tick_box(frame, view))
        .map(|(role, on)| (b, role, on))
}

/// "Soccer:" for a box that stands just after it. What follows the colon in the same line of text
/// is the box itself, read as a sign.
fn caption_left_of(spans: &[TextSpan], b: BoundingBox) -> Option<String> {
    let cy = b.center().1;
    spans
        .iter()
        .filter(|sp| (sp.bounds.center().1 - cy).abs() <= 7.0 && sp.bounds.x < b.x - 12.0)
        .filter(|sp| (-24.0..=24.0).contains(&(b.x - sp.bounds.right())))
        .find_map(|sp| {
            let (name, rest) = sp.text.rsplit_once(':')?;
            let read = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).count();
            (read(name) >= 2 && rest.trim().chars().count() <= 2).then(|| name.trim().to_string())
        })
}

/// "O Female", "OFemale": a drawn circle or square read as the first letter of its words.
fn starts_with_box_glyph(label: &str) -> bool {
    let cs: Vec<char> = label.trim_start().chars().collect();
    // "OPEN" is a word: the letters after the first one of the caption have to be small.
    let first = if cs.get(1) == Some(&' ') { 2 } else { 1 };
    matches!(cs.first(), Some('O' | '0' | 'o'))
        && cs.get(first).is_some_and(|c| c.is_uppercase())
        && cs.get(first + 1).is_some_and(|c| c.is_lowercase())
}

/// Every checkbox or radio button drawn inside a line of text, left to right.
fn boxes_in_line(
    frame: RawFrameView<'_>,
    line: BoundingBox,
) -> Vec<(BoundingBox, ElementRole, bool)> {
    let luma = |x: i32, y: i32| -> i32 {
        let x = x.clamp(0, frame.width as i32 - 1) as u32;
        let y = y.clamp(0, frame.height as i32 - 1) as u32;
        let [r, g, b, _] = frame.rgba_at(x, y);
        (299 * r as i32 + 587 * g as i32 + 114 * b as i32) / 1000
    };
    let cy = line.center().1.round() as i32;
    let (x0, x1) = (line.x as i32 - 4, line.right() as i32 + 4);
    let mut above: Vec<i32> = (x0..x1).map(|x| luma(x, line.y as i32 - 1)).collect();
    if above.is_empty() {
        return Vec::new();
    }
    above.sort_unstable();
    let bg = above[above.len() / 2];
    let blank = |x: i32| (cy - 8..=cy + 8).all(|y| (luma(x, y) - bg).abs() <= 24);
    let mut found = Vec::new();
    let mut from = None;
    for x in x0..=x1 {
        match (blank(x), from) {
            (false, None) => from = Some(x),
            (true, Some(l)) => {
                if (11..=26).contains(&(x - l)) && blank(x + 1) {
                    // `find_box_beside` starts 3 px left of where it is told the words begin
                    found.extend(find_box_beside(frame, (x + 3) as f32, line));
                }
                from = None;
            }
            _ => {}
        }
    }
    found
}

/// A line that holds several choices: each box with the words that belong to it and their place,
/// and whether other words stand in the line too. `None` for a line with fewer than two boxes, or
/// when a box would get no words.
#[allow(clippy::type_complexity)]
fn choices_in_line(
    frame: RawFrameView<'_>,
    line: BoundingBox,
    text: &str,
) -> Option<(
    Vec<(BoundingBox, ElementRole, bool, String, BoundingBox)>,
    bool,
)> {
    // The letter o of a large title is a ring too ("DemoWeb Shop"): a word with one inside or in
    // front leaves the line alone when its letters are as large as a box.
    let has_round_letter = |w: &str| {
        w.trim_start_matches(['O', '0']).contains(['o', 'O'])
            || (w.starts_with(['O', '0']) && w.chars().nth(1).is_some_and(char::is_lowercase))
    };
    if line.height >= 24.0 && text.split_whitespace().any(has_round_letter) {
        return None;
    }
    let boxes = boxes_in_line(frame, line);
    // One box alone: only when it was read as a sign between words ("Search on: O Package names").
    let between = |t: &str| {
        let w: Vec<&str> = t.split_whitespace().collect();
        w.len() > 2
            && w[1..w.len() - 1]
                .iter()
                .any(|w| matches!(*w, "O" | "0" | "o"))
    };
    if boxes.is_empty() || (boxes.len() == 1 && !between(text)) {
        return None;
    }
    // A box that was read as a letter or a sign is not a word.
    let is_glyph = |w: &str| {
        w.chars().count() == 1
            && !w
                .chars()
                .all(|c| c.is_alphanumeric() && !"O0oDyJ".contains(c))
    };
    let words: Vec<&str> = text.split_whitespace().filter(|w| !is_glyph(w)).collect();
    // The stretches of the line between the boxes: before the first, after each.
    let mut parts = vec![(line.x, boxes[0].0.x)];
    for (i, b) in boxes.iter().enumerate() {
        let end = boxes.get(i + 1).map_or(line.right(), |n| n.0.x);
        parts.push((b.0.right(), end));
    }
    let width = |p: &(f32, f32)| (p.1 - p.0).max(0.0);
    let total: f32 = parts.iter().map(width).sum();
    let chars: usize = words.iter().map(|w| w.chars().count() + 1).sum();
    if total < 1.0 || chars == 0 {
        return None;
    }
    // Each word goes to the stretch its middle falls into, by its share of the letters.
    let mut named: Vec<Vec<&str>> = vec![Vec::new(); parts.len()];
    let mut read = 0usize;
    for w in &words {
        let n = w.chars().count() + 1;
        let mut at = (read as f32 + n as f32 / 2.0) / chars as f32 * total;
        read += n;
        let mut k = 0;
        while k + 1 < parts.len() && at > width(&parts[k]) {
            at -= width(&parts[k]);
            k += 1;
        }
        named[k].push(w);
    }
    // Words stand after their box, except in a line that begins with words and ends with a box.
    let after = !named[parts.len() - 1].is_empty();
    let shift = usize::from(after);
    let mut out = Vec::new();
    for (i, (b, role, on)) in boxes.iter().enumerate() {
        let name = named[i + shift].join(" ");
        if name.chars().filter(|c| c.is_alphanumeric()).count() == 0 {
            return None;
        }
        let (l, r) = parts[i + shift];
        let place = BoundingBox::new(l, line.y, (r - l).max(1.0), line.height).ok()?;
        out.push((*b, *role, *on, name, place));
    }
    Some((out, after && !named[0].is_empty()))
}

fn find_switch_beside(
    frame: RawFrameView<'_>,
    caption: BoundingBox,
) -> Option<(BoundingBox, bool)> {
    let luma = |x: i32, y: i32| -> i32 {
        let x = x.clamp(0, frame.width as i32 - 1) as u32;
        let y = y.clamp(0, frame.height as i32 - 1) as u32;
        let [r, g, b, _] = frame.rgba_at(x, y);
        (299 * r as i32 + 587 * g as i32 + 114 * b as i32) / 1000
    };
    let cy = caption.center().1.round() as i32;
    let try_side = |dir: i32| -> Option<(BoundingBox, bool)> {
        // Start in the gap between caption and switch; that pixel is the page colour.
        let start = if dir < 0 {
            caption.x as i32 - 3
        } else {
            caption.right() as i32 + 3
        };
        let bg = luma(start, cy);
        let differs = |x: i32, y: i32| (luma(x, y) - bg).abs() > 10;
        // Rows within 14 px of the caption's middle where column x is not page colour.
        let col_hits = |x: i32| (cy - 14..=cy + 14).filter(|&y| differs(x, y)).count() as i32;
        // Walk outwards to the first column holding non-page pixels, within 24 px.
        let mut x = start;
        let mut steps = 0;
        while col_hits(x) < 3 {
            x += dir;
            steps += 1;
            if steps > 24 || x <= 1 || x >= frame.width as i32 - 2 {
                return None;
            }
        }
        let near = x;
        // Then on to where whole columns are page colour again for 3 px.
        let mut far = x;
        let mut gap = 0;
        let mut len = 0;
        while len < 90 {
            x += dir;
            len += 1;
            if x <= 1 || x >= frame.width as i32 - 2 {
                return None;
            }
            if col_hits(x) > 0 {
                far = x;
                gap = 0;
            } else {
                gap += 1;
                if gap > 2 {
                    break;
                }
            }
        }
        let (xl, xr) = if dir < 0 { (far, near) } else { (near, far) };
        let w = xr - xl + 1;
        if !(26..=72).contains(&w) {
            return None;
        }
        // Height: the band of rows around the middle that hold a non-page pixel in [xl, xr].
        let row_hit = |y: i32| (xl..=xr).any(|x| differs(x, y));
        let (mut top, mut bot) = (cy, cy);
        while top > cy - 24 && row_hit(top - 1) {
            top -= 1;
        }
        while bot < cy + 24 && row_hit(bot + 1) {
            bot += 1;
        }
        let h = bot - top + 1;
        if !(12..=36).contains(&h) || top <= cy - 24 || bot >= cy + 24 {
            return None;
        }
        let aspect = w as f32 / h as f32;
        if !(1.4..=2.7).contains(&aspect) {
            return None;
        }
        // Rounded ends: the outermost columns cover fewer rows than the height.
        let cover = |x: i32| (top..=bot).filter(|&y| differs(x, y)).count() as i32;
        if cover(xl + 1) * 4 > h * 3 || cover(xr - 1) * 4 > h * 3 {
            return None;
        }
        // The knob is the lighter end: compare the quarter points of the middle row.
        let mid_y = (top + bot) / 2;
        let q1 = luma(xl + w / 4, mid_y);
        let q3 = luma(xr - w / 4, mid_y);
        if (q1 - q3).abs() < 25 {
            return None;
        }
        let on = q3 > q1;
        let b = BoundingBox::new(xl as f32, top as f32, w as f32, h as f32).ok()?;
        Some((b, on))
    };
    try_side(-1).or_else(|| try_side(1))
}

/// "+" or "-" when the box holds only that sign: a short centred bar, or a cross with empty
/// corners. Measured on the store stepper: a 5x2 px bar and an 8x8 px cross, luma 35 page.
fn plus_or_minus_glyph(frame: RawFrameView<'_>, inner: BoundingBox) -> Option<&'static str> {
    let x0 = inner.x.max(0.0) as u32;
    let y0 = inner.y.max(0.0) as u32;
    let x1 = (inner.right() as u32).min(frame.width);
    let y1 = (inner.bottom() as u32).min(frame.height);
    if x1 < x0 + 6 || y1 < y0 + 6 {
        return None;
    }
    let luma = |x: u32, y: u32| -> i32 {
        let [r, g, b, _] = frame.rgba_at(x, y);
        (299 * r as i32 + 587 * g as i32 + 114 * b as i32) / 1000
    };
    let mut edge: Vec<i32> = (x0..x1)
        .flat_map(|x| [luma(x, y0), luma(x, y1 - 1)])
        .chain((y0..y1).flat_map(|y| [luma(x0, y), luma(x1 - 1, y)]))
        .collect();
    edge.sort_unstable();
    let bg = edge[edge.len() / 2];
    let ink: Vec<(u32, u32)> = (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .filter(|&(x, y)| (luma(x, y) - bg).abs() > 50)
        .collect();
    if ink.len() < 4 {
        return None;
    }
    let (ix0, ix1) = (
        ink.iter().map(|p| p.0).min()?,
        ink.iter().map(|p| p.0).max()?,
    );
    let (iy0, iy1) = (
        ink.iter().map(|p| p.1).min()?,
        ink.iter().map(|p| p.1).max()?,
    );
    let (bw, bh) = (ix1 - ix0 + 1, iy1 - iy0 + 1);
    // The sign sits near the middle and is small next to the box.
    let (cx, cy) = inner.center();
    let (gx, gy) = ((ix0 + ix1) as f32 / 2.0, (iy0 + iy1) as f32 / 2.0);
    if (gx - cx).abs() > inner.width * 0.3
        || (gy - cy).abs() > inner.height * 0.3
        || bw as f32 > inner.width * 0.8
        || bh as f32 > inner.height * 0.8
    {
        return None;
    }
    let fill = ink.len() as f32 / (bw * bh) as f32;
    if bh <= 3 && bw >= 4 && bw >= bh * 2 && fill >= 0.6 {
        return Some("-");
    }
    let aspect = bw as f32 / bh as f32;
    if bw >= 5 && bh >= 5 && (0.6..=1.6).contains(&aspect) && fill <= 0.6 {
        let has = |x: u32, y: u32| ink.contains(&(x, y));
        let my = (iy0 + iy1) / 2;
        let mx = (ix0 + ix1) / 2;
        let row = (ix0..=ix1)
            .filter(|&x| has(x, my) || has(x, my + 1) || has(x, my.saturating_sub(1)))
            .count() as u32;
        let col = (iy0..=iy1)
            .filter(|&y| has(mx, y) || has(mx + 1, y) || has(mx.saturating_sub(1), y))
            .count() as u32;
        let (qw, qh) = ((bw / 4).max(1), (bh / 4).max(1));
        let corner_ink = ink
            .iter()
            .filter(|&&(x, y)| (x < ix0 + qw || x > ix1 - qw) && (y < iy0 + qh || y > iy1 - qh))
            .count();
        if row * 10 >= bw * 7 && col * 10 >= bh * 7 && corner_ink == 0 {
            return Some("+");
        }
    }
    None
}

fn refine_single_class_role(
    bounds: BoundingBox,
    initial: ElementRole,
    hsv: &HsvSignature,
) -> ElementRole {
    let aspect = bounds.width / bounds.height.max(1.0);
    if bounds.width >= 340.0 && bounds.height >= 160.0 {
        ElementRole::Container
    } else if (0.60..=1.60).contains(&aspect) && bounds.width <= 120.0 && bounds.height <= 120.0 {
        ElementRole::Icon
    } else if hsv.is_green_accent() && (1.5..=2.8).contains(&aspect) && bounds.height <= 42.0 {
        ElementRole::Toggle
    } else if aspect >= 4.0 && bounds.height <= 64.0 && bounds.width >= 180.0 {
        ElementRole::TextBox
    } else {
        initial
    }
}

fn role_priority(role: ElementRole) -> u8 {
    match role {
        ElementRole::Button
        | ElementRole::Icon
        | ElementRole::TextBox
        | ElementRole::Toggle
        | ElementRole::Checkbox
        | ElementRole::Radio
        | ElementRole::Dropdown
        | ElementRole::Slider => 3,
        ElementRole::TextLabel => 2,
        ElementRole::Container => 1,
        ElementRole::Unknown => 0,
    }
}

fn estimate_button_state(
    frame: RawFrameView<'_>,
    bounds: BoundingBox,
    hsv: &HsvSignature,
) -> ElementState {
    let x0 = (bounds.x as u32).min(frame.width.saturating_sub(1));
    let y0 = (bounds.y as u32).min(frame.height.saturating_sub(1));
    let x1 = (bounds.right() as u32).min(frame.width);
    let y1 = (bounds.bottom() as u32).min(frame.height);
    let step_x = ((x1.saturating_sub(x0)) / 10).max(1);
    let step_y = ((y1.saturating_sub(y0)) / 10).max(1);

    let mut min_l = 1.0_f32;
    let mut max_l = 0.0_f32;
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let [r, g, b, _] = frame.rgba_at(x, y);
            let luma = (0.299 * (r as f32) + 0.587 * (g as f32) + 0.114 * (b as f32)) / 255.0;
            min_l = min_l.min(luma);
            max_l = max_l.max(luma);
            x += step_x;
        }
        y += step_y;
    }
    let contrast = (max_l - min_l).max(0.0);
    ElementState {
        enabled: contrast >= 0.16 || hsv.mean_saturation >= 0.14,
        checked: None,
    }
}

fn containment_ratio(inner: &BoundingBox, outer: &BoundingBox) -> f32 {
    let inner_area = inner.area();
    if inner_area <= 0.0 {
        return 0.0;
    }
    inner
        .intersection(outer)
        .map(|inter| (inter.area() / inner_area).clamp(0.0, 1.0))
        .unwrap_or(0.0)
}

fn score_element(
    role: ElementRole,
    label: Option<&str>,
    label_conf: f32,
    base_conf: f32,
    hsv: &HsvSignature,
    query: Option<&QueryRequest>,
) -> f32 {
    let Some(q) = query else {
        return if label.is_some() {
            (0.55 * base_conf + 0.45 * label_conf).clamp(0.0, 1.0)
        } else {
            base_conf.clamp(0.0, 1.0)
        };
    };

    let role_bonus = match q.role_hint {
        Some(hint) if hint == role => 0.12,
        Some(_) => -0.08,
        None => 0.0,
    };

    if let Some(text) = label {
        let match_score = fuzzy_match_score(&q.target, text);
        let combined = if match_score >= 0.75 {
            0.65 * match_score + 0.20 * label_conf + 0.15 * base_conf + role_bonus
        } else {
            0.50 * match_score + 0.10 * base_conf + role_bonus
        };
        return combined.clamp(0.0, 1.0);
    }

    let q_lower = q.target.to_ascii_lowercase();
    let visual_hint = if hsv.is_multicolor_icon()
        && role == ElementRole::Icon
        && (q_lower.contains("chrome") || q_lower.contains("browser") || q_lower.contains("icon"))
    {
        0.78
    } else if hsv.is_red_badge()
        && (q_lower.contains("close") || q_lower.contains("delete") || q_lower.contains("cancel"))
    {
        0.70
    } else if hsv.is_green_accent()
        && (q_lower.contains("toggle") || q_lower.contains("enable") || q_lower.contains("confirm"))
    {
        0.68
    } else {
        0.18 * base_conf
    };

    (visual_hint + role_bonus).clamp(0.0, 1.0)
}

fn refine_role_with_hsv(prop: &Proposal, hsv: &HsvSignature) -> ElementRole {
    if hsv.is_multicolor_icon() && prop.bounds.width <= 128.0 && prop.bounds.height <= 128.0 {
        return ElementRole::Icon;
    }
    if hsv.is_green_accent()
        && (1.5..=2.8).contains(&prop.aspect_ratio)
        && prop.bounds.height <= 40.0
    {
        return ElementRole::Toggle;
    }
    if prop.aspect_ratio >= 2.8
        && prop.bounds.height <= 54.0
        && hsv.mean_value > 0.82
        && hsv.mean_saturation < 0.12
    {
        return ElementRole::TextBox;
    }
    prop.estimated_role
}

/// A text span belongs to a control only if it actually fits it. Testing just the span's
/// center lets a long OCR line ("new | past | comments | ... | submit") attach to whatever
/// small control sits under its middle, which then reports the whole line at its own box.
fn span_fits_control(span: &BoundingBox, control: &BoundingBox) -> bool {
    span_inside_control(span, control)
        && (span.width <= control.width * 1.25 + 8.0 || containment_ratio(span, control) >= 0.60)
}

fn span_inside_control(span: &BoundingBox, control: &BoundingBox) -> bool {
    let (cx, cy) = span.center();
    control.contains(cx, cy)
}

/// True when `link` is a labeled Button or Icon that covers only a part of the text line `line`.
fn link_on_line(link: &UiElement, line: &UiElement) -> bool {
    matches!(link.role, ElementRole::Button | ElementRole::Icon)
        && line.role == ElementRole::TextLabel
        && link.label.is_some()
        && line.bounds.width >= link.bounds.width * 1.4
        && line.bounds.height <= link.bounds.height * 1.6
        && (link.bounds.center().1 - line.bounds.center().1).abs() <= line.bounds.height * 0.6
}

/// The median colour of a region and the mean of the tenth of its pixels that differ most from it:
/// background and ink of a piece of text. Columns inside `skip` are left out.
fn paper_and_ink(
    frame: RawFrameView<'_>,
    b: BoundingBox,
    skip: Option<BoundingBox>,
) -> Option<([f32; 3], [f32; 3])> {
    let (x0, x1) = (b.x.max(0.0) as u32, (b.right() as u32).min(frame.width));
    let (y0, y1) = (b.y.max(0.0) as u32, (b.bottom() as u32).min(frame.height));
    let mut px: Vec<[f32; 3]> = Vec::new();
    for x in x0..x1 {
        if skip.is_some_and(|s| (s.x - 3.0..=s.right() + 3.0).contains(&(x as f32))) {
            continue;
        }
        for y in y0..y1 {
            let [r, g, bl, _] = frame.rgba_at(x, y);
            px.push([r as f32, g as f32, bl as f32]);
        }
    }
    if px.len() < 40 {
        return None;
    }
    let mut paper = [0.0; 3];
    for (c, p) in paper.iter_mut().enumerate() {
        let mut v: Vec<f32> = px.iter().map(|q| q[c]).collect();
        v.sort_by(f32::total_cmp);
        *p = v[v.len() / 2];
    }
    px.sort_by(|a, b| colour_gap(b, &paper).total_cmp(&colour_gap(a, &paper)));
    let n = (px.len() / 10).max(4);
    let mut ink = [0.0; 3];
    for q in &px[..n] {
        for c in 0..3 {
            ink[c] += q[c] / n as f32;
        }
    }
    Some((paper, ink))
}

fn colour_gap(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    (0..3).map(|c| (a[c] - b[c]).powi(2)).sum::<f32>().sqrt()
}

/// True when `word` is a word of the sentence `line` and nothing sets it apart: the same ink on
/// the same paper, no underline, no box, no wide gap beside it. A link inside a sentence differs
/// in one of these.
fn is_plain_word(
    frame: RawFrameView<'_>,
    word: BoundingBox,
    line: BoundingBox,
    text: &str,
    rects: &[ControlRect],
) -> bool {
    // a sentence, not a menu or a byline: those read the same, but each piece is a link
    let small = [
        "the", "a", "an", "is", "are", "was", "of", "to", "on", "in", "at", "with", "for", "and",
        "this", "it", "its", "you", "your", "we", "our", "if", "be", "or",
    ];
    if text
        .split_whitespace()
        .filter(|w| small.contains(&w.to_lowercase().as_str()))
        .count()
        < 2
        || text.contains(['|', '·', '•', '›', '»', '/', '>'])
        || line.width < word.width * 1.4
        || word.height > line.height * 1.6
        || line.height > word.height * 1.8
        || (word.center().1 - line.center().1).abs() > line.height * 0.4
        || containment_ratio(&word, &line) < 0.7
        || rects.iter().any(|r| r.bounds.iou(&word) >= 0.5)
    {
        return false;
    }
    let (Some((paper, ink)), Some((line_paper, line_ink))) = (
        paper_and_ink(frame, word, None),
        paper_and_ink(frame, line, Some(word)),
    ) else {
        return false;
    };
    if colour_gap(&paper, &line_paper) > 10.0 || colour_gap(&ink, &line_ink) > 60.0 {
        return false;
    }
    // a line that is all links: ink with a colour of its own
    let spread = |c: [f32; 3]| c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]);
    if spread(ink) > 48.0 {
        return false;
    }
    let inked = |x: f32, y: f32| {
        let x = (x.max(0.0) as u32).min(frame.width - 1);
        let y = (y.max(0.0) as u32).min(frame.height - 1);
        let [r, g, b, _] = frame.rgba_at(x, y);
        colour_gap(&[r as f32, g as f32, b as f32], &line_paper) > 40.0
    };
    let mut y = word.center().1 + word.height * 0.15;
    while y <= word.bottom().max(line.bottom()) + 3.0 {
        let on = (0..word.width as u32)
            .filter(|dx| inked(word.x + *dx as f32, y))
            .count();
        if on as f32 >= word.width * 0.85 {
            return false; // underlined
        }
        y += 1.0;
    }
    // items of a menu read as one line stand further apart than words do
    let wide = (line.height * 0.6).max(8.0) as u32;
    for (edge, way) in [(word.x, -1.0), (word.right(), 1.0)] {
        let mut run = 0;
        for k in 0..(line.height * 1.6) as u32 {
            let x = edge + way * (k as f32 - 5.0);
            if x <= line.x || x >= line.right() {
                break;
            }
            let blank = (line.y as u32..line.bottom() as u32).all(|y| !inked(x, y as f32));
            run = if blank { run + 1 } else { 0 };
            if run >= wide {
                return false;
            }
        }
    }
    true
}

/// The detector boxes single words of a sentence, and each became a button of its own: "552890"
/// out of "Your order NW-552890 is on its way" was typed as the order number.
fn drop_plain_words(elements: &mut Vec<UiElement>, frame: RawFrameView<'_>, rects: &[ControlRect]) {
    let plain: Vec<bool> = elements
        .iter()
        .enumerate()
        .map(|(i, w)| {
            matches!(w.role, ElementRole::Button | ElementRole::Icon)
                && elements.iter().enumerate().any(|(j, l)| {
                    j != i
                        && l.role != ElementRole::Container
                        && l.label
                            .as_deref()
                            .is_some_and(|t| is_plain_word(frame, w.bounds, l.bounds, t, rects))
                })
        })
        .collect();
    let mut plain = plain.into_iter();
    elements.retain(|_| !plain.next().unwrap_or(false));
}

fn labels_equivalent_or_contained(a: Option<&str>, b: Option<&str>) -> bool {
    let (Some(sa), Some(sb)) = (a, b) else {
        return false;
    };
    if sa == sb {
        return true;
    }
    let na = compact_alnum(sa);
    let nb = compact_alnum(sb);
    !na.is_empty()
        && (na == nb || (na.len() >= 3 && nb.contains(&na)) || (nb.len() >= 3 && na.contains(&nb)))
}

fn stacked_caption_line_distance(
    span: &BoundingBox,
    text: &str,
    icon: &BoundingBox,
    existing_lines: &[(BoundingBox, String, f32)],
) -> Option<f32> {
    if text.len() > 32 || span.width > (icon.width * 2.4).max(110.0) {
        return None;
    }
    let last_line = &existing_lines.last()?.0;
    let gap = span.y - last_line.bottom();
    if !(-4.0..=14.0).contains(&gap) {
        return None;
    }
    let (scx, _) = span.center();
    let (icx, _) = icon.center();
    let horiz_offset = (scx - icx).abs();
    let horiz_tol = caption_offset(icon)
        .max(if icon.width < 32.0 {
            0.0
        } else {
            last_line.width * 0.55
        })
        .min(110.0);
    if horiz_offset <= horiz_tol {
        Some(gap.abs() + horiz_offset * 0.5)
    } else {
        None
    }
}

/// How far from the middle of an icon the middle of its caption may be. The heading "j" of an index,
/// read as an icon, took the link "json" of the row under it: a caption stands centred under a
/// small icon, a list starts at its left edge.
fn caption_offset(icon: &BoundingBox) -> f32 {
    if icon.width < 32.0 {
        (icon.width * 0.3).max(6.0)
    } else {
        icon.width * 0.75
    }
}

fn caption_below_icon_distance(span: &BoundingBox, text: &str, icon: &BoundingBox) -> Option<f32> {
    if text.len() > 32 || span.width > (icon.width * 2.4).max(110.0) {
        return None;
    }
    let max_gap = (icon.height * 0.35).clamp(4.0, 22.0);
    let vertical_gap = span.y - icon.bottom();
    if !(0.0..=max_gap).contains(&vertical_gap) {
        return None;
    }
    let (scx, _) = span.center();
    let (icx, _) = icon.center();
    let horiz_offset = (scx - icx).abs();
    if horiz_offset <= caption_offset(icon) {
        Some(vertical_gap + horiz_offset * 0.5)
    } else {
        None
    }
}

/// The dot of a list, not a sign: at most 8 px of ink in the middle of the box. It took the name of
/// the link after it ("json" on docs.python.org), and a click on a dot does nothing.
fn is_bullet(frame: RawFrameView<'_>, b: BoundingBox) -> bool {
    let (x0, y0) = (b.x.max(0.0) as u32, b.y.max(0.0) as u32);
    let (x1, y1) = (
        (b.right() as u32).min(frame.width),
        (b.bottom() as u32).min(frame.height),
    );
    if x1 < x0 + 8 || y1 < y0 + 8 {
        return false;
    }
    let luma = |x: u32, y: u32| -> i32 {
        let [r, g, b, _] = frame.rgba_at(x, y);
        (299 * r as i32 + 587 * g as i32 + 114 * b as i32) / 1000
    };
    let mut all: Vec<i32> = (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .map(|(x, y)| luma(x, y))
        .collect();
    all.sort_unstable();
    let page = all[all.len() / 2];
    let ink: Vec<(u32, u32)> = (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .filter(|&(x, y)| (luma(x, y) - page).abs() > 60)
        .collect();
    let (Some(l), Some(r), Some(t), Some(d)) = (
        ink.iter().map(|p| p.0).min(),
        ink.iter().map(|p| p.0).max(),
        ink.iter().map(|p| p.1).min(),
        ink.iter().map(|p| p.1).max(),
    ) else {
        return false;
    };
    let (w, h) = (r - l + 1, d - t + 1);
    w <= 8 && h <= 8 && w.abs_diff(h) <= 1 && ink.len() as u32 * 10 >= w * h * 6
}

fn label_right_of_icon_gap(span: &BoundingBox, icon: &BoundingBox) -> Option<f32> {
    let horiz_gap = span.x - icon.right();
    if !(-4.0..=24.0).contains(&horiz_gap) || span.width > 260.0 {
        return None;
    }
    let (_, scy) = span.center();
    let (_, icy) = icon.center();
    if (scy - icy).abs() <= icon.height.max(span.height) * 0.65 {
        Some(horiz_gap.abs() + (scy - icy).abs())
    } else {
        None
    }
}

fn interior_channel_spread(frame: RawFrameView<'_>, bounds: BoundingBox) -> u8 {
    let x0 = ((bounds.x + 2.0) as u32).min(frame.width.saturating_sub(1));
    let y0 = ((bounds.y + 2.0) as u32).min(frame.height.saturating_sub(1));
    let x1 = ((bounds.right() - 2.0) as u32).clamp(x0 + 1, frame.width);
    let y1 = ((bounds.bottom() - 2.0) as u32).clamp(y0 + 1, frame.height);
    let step_x = ((x1 - x0) / 10).max(1);
    let step_y = ((y1 - y0) / 10).max(1);
    let mut min_c = [255u8; 3];
    let mut max_c = [0u8; 3];
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let p = frame.rgba_at(x, y);
            for c in 0..3 {
                min_c[c] = min_c[c].min(p[c]);
                max_c[c] = max_c[c].max(p[c]);
            }
            x += step_x;
        }
        y += step_y;
    }
    (0..3)
        .map(|c| max_c[c].saturating_sub(min_c[c]))
        .max()
        .unwrap_or(0)
}

fn analyze_hsv(frame: RawFrameView<'_>, bounds: BoundingBox) -> HsvSignature {
    let x0 = (bounds.x as u32).min(frame.width - 1);
    let y0 = (bounds.y as u32).min(frame.height - 1);
    let x1 = (bounds.right() as u32).min(frame.width);
    let y1 = (bounds.bottom() as u32).min(frame.height);
    let step_x = ((x1 - x0) / 12).max(1);
    let step_y = ((y1 - y0) / 12).max(1);

    let mut buckets = [0u32; 6];
    let mut sat_sum = 0.0_f32;
    let mut val_sum = 0.0_f32;
    let mut count = 0u32;

    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let [r8, g8, b8, _] = frame.rgba_at(x, y);
            let r = (r8 as f32) / 255.0;
            let g = (g8 as f32) / 255.0;
            let b = (b8 as f32) / 255.0;
            let max_c = r.max(g).max(b);
            let min_c = r.min(g).min(b);
            let delta = max_c - min_c;
            let sat = if max_c > 1e-4 { delta / max_c } else { 0.0 };

            sat_sum += sat;
            val_sum += max_c;
            count += 1;

            if sat >= 0.30 && max_c >= 0.20 && delta > 1e-4 {
                let mut hue = if (max_c - r).abs() < 1e-5 {
                    60.0 * (((g - b) / delta) % 6.0)
                } else if (max_c - g).abs() < 1e-5 {
                    60.0 * ((b - r) / delta + 2.0)
                } else {
                    60.0 * ((r - g) / delta + 4.0)
                };
                if hue < 0.0 {
                    hue += 360.0;
                }
                let bucket = match hue as u32 {
                    0..=29 | 330..=360 => 0,
                    30..=89 => 1,
                    90..=149 => 2,
                    150..=209 => 3,
                    210..=269 => 4,
                    _ => 5,
                };
                buckets[bucket] += 1;
            }
            x += step_x;
        }
        y += step_y;
    }

    let min_bucket_hits = (count / 16).max(2);
    let mut saturated_buckets = 0u8;
    let mut dominant_hue = 0u8;
    let mut dominant_hits = 0u32;
    for (i, &hits) in buckets.iter().enumerate() {
        if hits >= min_bucket_hits {
            saturated_buckets += 1;
        }
        if hits > dominant_hits {
            dominant_hits = hits;
            dominant_hue = i as u8;
        }
    }

    let denom = count.max(1) as f32;
    HsvSignature {
        dominant_hue,
        saturated_buckets,
        mean_saturation: sat_sum / denom,
        mean_value: val_sum / denom,
    }
}

#[cfg(test)]
mod field_border_tests {
    use super::*;

    fn dark_page(w: u32, h: u32) -> Vec<u8> {
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..w * h {
            px.extend_from_slice(&[22, 33, 58, 255]);
        }
        px
    }

    fn hline(px: &mut [u8], w: u32, y: u32, x0: u32, x1: u32) {
        for x in x0..x1 {
            let i = ((y * w + x) * 4) as usize;
            px[i..i + 3].copy_from_slice(&[55, 65, 90]);
        }
    }

    fn bx(x: f32, y: f32, width: f32, height: f32) -> BoundingBox {
        BoundingBox {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_dark_text_field_has_its_border_and_a_table_row_or_flat_strip_does_not() {
        let (w, h) = (400u32, 200u32);
        let mut px = dark_page(w, h);
        // Field 40..360 x 20..60: a 1-px border on top, bottom and left.
        hline(&mut px, w, 20, 40, 360);
        hline(&mut px, w, 59, 40, 360);
        for y in 20..60 {
            let i = ((y * w + 40) * 4) as usize;
            px[i..i + 3].copy_from_slice(&[55, 65, 90]);
        }
        // A table row: lines above and below across the page, nothing down the side.
        hline(&mut px, w, 80, 0, w);
        hline(&mut px, w, 119, 0, w);
        let frame = RawFrameView::new(w, h, &px).unwrap();
        assert!(has_field_border(frame, bx(38.0, 18.0, 300.0, 44.0)));
        assert!(!has_field_border(frame, bx(38.0, 78.0, 300.0, 44.0)));
        assert!(!has_field_border(frame, bx(38.0, 140.0, 300.0, 40.0)));
    }

    fn vline(px: &mut [u8], w: u32, x: u32, y0: u32, y1: u32) {
        for y in y0..y1 {
            let i = ((y * w + x) * 4) as usize;
            px[i..i + 3].copy_from_slice(&[55, 65, 90]);
        }
    }

    #[test]
    fn finds_a_missed_field_around_its_placeholder_but_not_a_row_or_a_card() {
        let (w, h) = (600u32, 300u32);
        let mut px = dark_page(w, h);
        // Field 20..520 x 30..68 (like the returns order field), placeholder at 30..110 x 41..57.
        hline(&mut px, w, 30, 20, 521);
        hline(&mut px, w, 68, 20, 521);
        vline(&mut px, w, 20, 30, 69);
        vline(&mut px, w, 520, 30, 69);
        // A table row: lines above and below, nothing down the sides.
        hline(&mut px, w, 100, 0, w);
        hline(&mut px, w, 138, 0, w);
        // A card far taller than a field.
        hline(&mut px, w, 160, 20, 521);
        hline(&mut px, w, 290, 20, 521);
        vline(&mut px, w, 20, 160, 291);
        vline(&mut px, w, 520, 160, 291);
        let frame = RawFrameView::new(w, h, &px).unwrap();
        let fb = find_field_around(frame, bx(30.0, 41.0, 80.0, 16.0)).expect("field");
        assert!(
            (fb.x - 20.0).abs() <= 2.0 && (fb.right() - 520.0).abs() <= 2.0,
            "{fb:?}"
        );
        assert!(
            (fb.y - 30.0).abs() <= 2.0 && (fb.bottom() - 68.0).abs() <= 2.0,
            "{fb:?}"
        );
        assert!(find_field_around(frame, bx(30.0, 111.0, 80.0, 16.0)).is_none());
        assert!(find_field_around(frame, bx(30.0, 200.0, 80.0, 16.0)).is_none());
    }

    #[test]
    fn a_row_of_a_bordered_list_is_not_a_field() {
        let (w, h) = (600u32, 300u32);
        let mut px = dark_page(w, h);
        // A list 20..520 wide, rows 40 px tall from y=40 to y=240, sides running the full height.
        vline(&mut px, w, 20, 40, 241);
        vline(&mut px, w, 520, 40, 241);
        for y in (40..=240).step_by(40) {
            hline(&mut px, w, y, 20, 521);
        }
        let frame = RawFrameView::new(w, h, &px).unwrap();
        assert!(find_field_around(frame, bx(30.0, 92.0, 90.0, 16.0)).is_none());
        assert!(find_field_around(frame, bx(30.0, 132.0, 90.0, 16.0)).is_none());
    }

    #[test]
    fn a_green_status_banner_is_not_a_field() {
        let (w, h) = (600u32, 120u32);
        let mut px = dark_page(w, h);
        let green = [22u8, 125, 80];
        for x in 20..521u32 {
            for y in [30u32, 70] {
                let i = ((y * w + x) * 4) as usize;
                px[i..i + 3].copy_from_slice(&green);
            }
        }
        for y in 30..71u32 {
            for x in [20u32, 520] {
                let i = ((y * w + x) * 4) as usize;
                px[i..i + 3].copy_from_slice(&green);
            }
        }
        let frame = RawFrameView::new(w, h, &px).unwrap();
        assert!(find_field_around(frame, bx(30.0, 42.0, 110.0, 16.0)).is_none());
    }
}

#[cfg(test)]
mod switch_tests {
    use super::*;

    /// A 42x24 capsule at (x0, y0) with a radius-9 knob at the left or right end.
    fn page_with_switch(page: u8, track: u8, knob: u8, on: bool) -> (Vec<u8>, BoundingBox) {
        let (w, h) = (300u32, 80u32);
        let (x0, y0) = (40.0f32, 28.0f32);
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let seg_x = fx.clamp(x0 + 12.0, x0 + 30.0);
                let in_track = ((fx - seg_x).powi(2) + (fy - (y0 + 12.0)).powi(2)).sqrt() <= 12.0;
                let kx = if on { x0 + 30.0 } else { x0 + 12.0 };
                let in_knob = ((fx - kx).powi(2) + (fy - (y0 + 12.0)).powi(2)).sqrt() <= 9.0;
                let v = if in_knob {
                    knob
                } else if in_track {
                    track
                } else {
                    page
                };
                px.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let caption = BoundingBox {
            x: x0 + 52.0,
            y: y0 + 4.0,
            width: 110.0,
            height: 16.0,
        };
        (px, caption)
    }

    #[test]
    fn finds_a_switch_beside_its_caption_and_reads_on_or_off_in_both_themes() {
        for (page, track, knob) in [(38u8, 63u8, 255u8), (255, 218, 255)] {
            for on in [false, true] {
                let (px, caption) = page_with_switch(page, track, knob, on);
                let frame = RawFrameView::new(300, 80, &px).unwrap();
                let (b, read_on) =
                    find_switch_beside(frame, caption).expect("switch beside caption");
                assert_eq!(read_on, on, "page {page} on {on}");
                assert!(
                    (b.x - 40.0).abs() <= 2.0 && (b.width - 42.0).abs() <= 3.0,
                    "{b:?}"
                );
            }
        }
    }

    #[test]
    fn a_square_button_beside_a_caption_is_not_a_switch() {
        let (w, h) = (300u32, 80u32);
        let mut px = vec![38u8; (w * h * 4) as usize];
        for y in 28..52u32 {
            for x in 40..82u32 {
                let i = ((y * w + x) * 4) as usize;
                px[i..i + 3].copy_from_slice(&[90, 90, 90]);
            }
        }
        let frame = RawFrameView::new(w, h, &px).unwrap();
        let caption = BoundingBox {
            x: 92.0,
            y: 32.0,
            width: 110.0,
            height: 16.0,
        };
        assert!(find_switch_beside(frame, caption).is_none());
    }

    /// A 14 px rounded square of `fill` on a dark page, with an optional dark tick inside, and
    /// the 24x21 detector box around it.
    fn page_with_filled_box(fill: [u8; 3], tick: bool) -> (Vec<u8>, BoundingBox) {
        let (w, h) = (60u32, 40u32);
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let (ix, iy) = (x as i32 - 20, y as i32 - 12); // square at 20..34, 12..26
                let inside = (0..14).contains(&ix) && (0..14).contains(&iy);
                let corner = (ix == 0 || ix == 13) && (iy == 0 || iy == 13);
                let mark = tick && (4..10).contains(&ix) && (5..9).contains(&iy);
                let c = if inside && !corner {
                    if mark {
                        [20, 20, 30]
                    } else {
                        fill
                    }
                } else {
                    [17, 24, 39]
                };
                px.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        let b = BoundingBox {
            x: 15.0,
            y: 8.0,
            width: 24.0,
            height: 21.0,
        };
        (px, b)
    }

    #[test]
    fn a_solid_light_square_is_an_unchecked_checkbox_and_a_ticked_one_is_checked() {
        let (px, b) = page_with_filled_box([235, 235, 235], false);
        let frame = RawFrameView::new(60, 40, &px).unwrap();
        assert_eq!(
            read_tick_box(frame, b),
            Some((ElementRole::Checkbox, false))
        );
        let (px, b) = page_with_filled_box([120, 170, 250], true);
        let frame = RawFrameView::new(60, 40, &px).unwrap();
        assert_eq!(read_tick_box(frame, b), Some((ElementRole::Checkbox, true)));
    }

    #[test]
    fn a_plain_colour_swatch_is_not_a_checkbox() {
        let (px, b) = page_with_filled_box([200, 40, 40], false);
        let frame = RawFrameView::new(60, 40, &px).unwrap();
        assert_eq!(read_tick_box(frame, b), None);
    }
}

#[cfg(test)]
mod sign_glyph_tests {
    use super::*;

    fn box_with(ink: &[(u32, u32)]) -> Vec<u8> {
        let mut px = vec![35u8; 40 * 40 * 4];
        for &(x, y) in ink {
            let i = ((y * 40 + x) * 4) as usize;
            px[i..i + 3].copy_from_slice(&[230, 230, 230]);
        }
        px
    }

    #[test]
    fn reads_a_stepper_plus_and_minus_but_not_a_letter_or_a_box() {
        let inner = BoundingBox {
            x: 8.0,
            y: 8.0,
            width: 24.0,
            height: 24.0,
        };
        let minus: Vec<(u32, u32)> = (17..23).flat_map(|x| [(x, 19), (x, 20)]).collect();
        let plus: Vec<(u32, u32)> = (16..24)
            .flat_map(|i| [(i, 19), (i, 20), (19, i), (20, i)])
            .collect();
        // An "L": the corner is inked, so not a plus.
        let ell: Vec<(u32, u32)> = (16..24).flat_map(|i| [(16, i), (i, 23)]).collect();
        let square: Vec<(u32, u32)> = (16..24)
            .flat_map(|x| (16..24).map(move |y| (x, y)))
            .collect();
        for (ink, want) in [
            (minus, Some("-")),
            (plus, Some("+")),
            (ell, None),
            (square, None),
        ] {
            let px = box_with(&ink);
            let frame = RawFrameView::new(40, 40, &px).unwrap();
            assert_eq!(plus_or_minus_glyph(frame, inner), want);
        }
    }
}

#[cfg(test)]
mod selected_chip_tests {
    use super::*;

    /// Seven 38x34 bordered chips in a row on a white page; chip `pick` (if any) filled `fill`.
    fn row_of_chips(pick: Option<usize>, fill: [u8; 3]) -> (Vec<u8>, Vec<UiElement>) {
        let (w, h) = (340u32, 60u32);
        let mut px = vec![255u8; (w * h * 4) as usize];
        let mut els = Vec::new();
        for c in 0..7usize {
            let (cx, cy) = (8 + c as u32 * 46, 12u32);
            for y in cy..cy + 34 {
                for x in cx..cx + 38 {
                    let edge = x == cx || x == cx + 37 || y == cy || y == cy + 33;
                    let col = if edge {
                        [200, 200, 200]
                    } else if Some(c) == pick {
                        fill
                    } else {
                        [255, 255, 255]
                    };
                    let o = ((y * w + x) * 4) as usize;
                    px[o..o + 3].copy_from_slice(&col);
                }
            }
            els.push(UiElement {
                id: format!("e{c}"),
                role: ElementRole::Icon,
                label: Some(format!("{}", c + 15)),
                bounds: BoundingBox {
                    x: cx as f32,
                    y: cy as f32,
                    width: 38.0,
                    height: 34.0,
                },
                safe_point: None,
                calibrated: None,
                confidence: 0.9,
                provenance: TierLevel::T1Onnx,
                state: None,
                parts: Vec::new(),
                group: None,
                region: None,
            });
        }
        (px, els)
    }

    fn checked(els: &[UiElement]) -> Vec<usize> {
        (0..els.len())
            .filter(|&i| els[i].state.and_then(|s| s.checked) == Some(true))
            .collect()
    }

    #[test]
    fn the_one_filled_chip_in_a_row_is_marked_selected() {
        let (px, mut els) = row_of_chips(Some(3), [21, 128, 61]);
        let frame = RawFrameView::new(340, 60, &px).unwrap();
        mark_selected_in_group(&mut els, frame, &[]);
        assert_eq!(checked(&els), vec![3]);
    }

    #[test]
    fn a_row_of_plain_chips_has_nothing_selected() {
        let (px, mut els) = row_of_chips(None, [0, 0, 0]);
        let frame = RawFrameView::new(340, 60, &px).unwrap();
        mark_selected_in_group(&mut els, frame, &[]);
        assert!(checked(&els).is_empty());
        let (px, mut els) = row_of_chips(Some(2), [21, 128, 61]);
        let frame = RawFrameView::new(340, 60, &px).unwrap();
        els.truncate(3); // too few to tell a selection from a coloured button
        mark_selected_in_group(&mut els, frame, &[]);
        assert!(checked(&els).is_empty());
    }

    #[test]
    fn the_filled_pill_in_a_row_of_text_pills_is_marked_selected() {
        // Widths differ and labels are long, as on the returns page's reason row.
        let (px, mut els) = row_of_chips(Some(3), [29, 78, 216]);
        let widths = [30.0, 36.0, 32.0, 38.0, 31.0, 35.0, 33.0];
        for (e, w) in els.iter_mut().zip(widths) {
            e.bounds.width = w;
            e.label = Some(format!("Reason number {}", e.id));
        }
        let frame = RawFrameView::new(340, 60, &px).unwrap();
        mark_selected_in_group(&mut els, frame, &[]);
        assert_eq!(checked(&els), vec![3]);
    }

    #[test]
    fn three_pills_and_a_text_label_continuing_the_row_still_mark_the_filled_one() {
        let (px, mut els) = row_of_chips(Some(1), [29, 78, 216]);
        els.truncate(4);
        els[3].role = ElementRole::TextLabel; // the fourth pill, read as plain text
        let frame = RawFrameView::new(340, 60, &px).unwrap();
        mark_selected_in_group(&mut els, frame, &[]);
        assert_eq!(checked(&els), vec![1]);
    }

    /// White 13 px box or ring on a page, 10 px left of a caption starting at x = 50.
    fn page_with_box(page: u8, round: bool, thick: f32) -> Vec<u8> {
        let mut px = vec![page; 160 * 40 * 4];
        for y in 0..40i32 {
            for x in 0..160i32 {
                let (dx, dy) = ((x - 33) as f32, (y - 20) as f32);
                let d = if round {
                    (dx * dx + dy * dy).sqrt()
                } else {
                    dx.abs().max(dy.abs())
                };
                let on = d <= 7.0 && d > 7.0 - thick;
                let o = ((y * 160 + x) * 4) as usize;
                let v = if on { 255 - page } else { page };
                px[o..o + 3].copy_from_slice(&[v, v, v]);
                px[o + 3] = 255;
            }
        }
        px
    }

    #[test]
    fn a_box_or_radio_beside_a_caption_is_found_from_its_pixels() {
        let caption = BoundingBox::new(50.0, 12.0, 90.0, 16.0).unwrap();
        for (round, thick, role, on) in [
            (false, 1.5, ElementRole::Checkbox, false),
            (true, 1.5, ElementRole::Radio, false),
            (true, 4.5, ElementRole::Radio, true), // Wikipedia's chosen radio: a thick ring
        ] {
            let px = page_with_box(250, round, thick);
            let frame = RawFrameView::new(160, 40, &px).unwrap();
            let got = find_box_beside(frame, caption.x, caption).map(|(_, r, c)| (r, c));
            assert_eq!(got, Some((role, on)), "round {round} thick {thick}");
        }
        let blank = vec![250u8; 160 * 40 * 4];
        let frame = RawFrameView::new(160, 40, &blank).unwrap();
        assert!(find_box_beside(frame, caption.x, caption).is_none());
    }

    #[test]
    fn choices_side_by_side_are_each_found_with_their_words() {
        // Dark bars stand for the words; 13 px squares for the boxes, 3 px before or after them.
        let draw = |boxes: &[i32], words: &[(i32, i32)]| {
            let mut px = vec![255u8; 400 * 40 * 4];
            let mut dot = |x: i32, y: i32| {
                let o = ((y * 400 + x) * 4) as usize;
                px[o..o + 3].copy_from_slice(&[90, 90, 90]);
            };
            for &l in boxes {
                for k in 0..13 {
                    for (x, y) in [(l + k, 14), (l + k, 26), (l, 14 + k), (l + 12, 14 + k)] {
                        dot(x, y);
                    }
                }
            }
            for &(l, r) in words {
                for x in (l..r).filter(|x| x % 4 != 0) {
                    (16..25).for_each(|y| dot(x, y));
                }
            }
            px
        };
        let line = BoundingBox::new(20.0, 13.0, 260.0, 15.0).unwrap();
        let names = |px: &[u8], text: &str| {
            let frame = RawFrameView::new(400, 40, px).unwrap();
            choices_in_line(frame, line, text)
                .map(|(c, _)| c.into_iter().map(|c| c.3).collect::<Vec<_>>())
        };
        let px = draw(&[20, 110, 200], &[(37, 90), (127, 180), (217, 280)]);
        assert_eq!(
            names(&px, "O Tuesday Monday Thursday").unwrap(),
            ["Tuesday", "Monday", "Thursday"]
        );
        // words first, box last
        let px = draw(&[77, 167, 257], &[(20, 73), (110, 163), (200, 253)]);
        assert_eq!(
            names(&px, "Tuesday Monday Friday").unwrap(),
            ["Tuesday", "Monday", "Friday"]
        );
        // a plain line of words
        assert!(names(&draw(&[], &[(20, 280)]), "Tuesday Monday Friday").is_none());
    }

    #[test]
    fn words_with_a_colon_name_the_box_after_them() {
        let line = |text: &str| {
            vec![TextSpan {
                text: text.to_string(),
                bounds: BoundingBox::new(20.0, 10.0, 80.0, 15.0).unwrap(),
                confidence: 0.9,
            }]
        };
        let after = BoundingBox::new(96.0, 9.0, 19.0, 19.0).unwrap();
        for text in ["Soccer:", "Soccer: -"] {
            assert_eq!(
                caption_left_of(&line(text), after).as_deref(),
                Some("Soccer"),
                "{text}"
            );
        }
        assert!(caption_left_of(&line("Soccer"), after).is_none());
        assert!(caption_left_of(&line("Sport: soccer"), after).is_none());
        let far = BoundingBox::new(200.0, 9.0, 19.0, 19.0).unwrap();
        assert!(caption_left_of(&line("Soccer:"), far).is_none());
    }

    #[test]
    fn a_circle_read_as_a_letter_is_told_from_a_word() {
        for l in ["O Female", "OFemale", "0 Yes"] {
            assert!(starts_with_box_glyph(l), "{l}");
        }
        for l in ["Other", "Open", "OPEN", "O P E N", "OK", "o", "Female", "0"] {
            assert!(!starts_with_box_glyph(l), "{l}");
        }
    }
}

#[cfg(test)]
mod list_role_tests {
    use super::*;

    fn el(role: ElementRole, label: &str, b: [f32; 4]) -> UiElement {
        UiElement {
            id: label.to_string(),
            role,
            label: Some(label.to_string()),
            bounds: BoundingBox::new(b[0], b[1], b[2], b[3]).unwrap(),
            safe_point: None,
            calibrated: None,
            confidence: 0.8,
            provenance: TierLevel::T1Onnx,
            state: None,
            parts: Vec::new(),
            group: None,
            region: None,
        }
    }

    fn line(label: &str, y: f32) -> (BoundingBox, String) {
        (
            BoundingBox::new(380.0, y, 150.0, 16.0).unwrap(),
            label.to_string(),
        )
    }

    #[test]
    fn emails_of_one_inbox_get_one_role() {
        let lines = [
            line("Package update", 100.0),
            line("Your order has shipped", 141.0),
            line("Notes from Monday", 182.0),
        ];
        let mut els = vec![
            el(
                ElementRole::Button,
                "Package update",
                [365.0, 87.0, 440.0, 42.0],
            ),
            el(
                ElementRole::TextLabel,
                "Your order has shipped",
                [380.0, 141.0, 150.0, 16.0],
            ),
            // the row's own dividers taken for a field, named after the line above it
            el(
                ElementRole::TextBox,
                "Your order has shipped",
                [375.0, 170.0, 600.0, 42.0],
            ),
        ];
        level_roles_in_lists(&mut els, &lines, &[]);
        assert!(els.iter().all(|e| e.role == ElementRole::Button));
        assert_eq!(els[2].label.as_deref(), Some("Notes from Monday"));
    }

    #[test]
    fn a_paragraph_keeps_its_link() {
        let lines = [
            line("one two", 100.0),
            line("three four", 122.0),
            line("five six", 144.0),
        ];
        let mut els = vec![
            el(
                ElementRole::TextLabel,
                "one two",
                [380.0, 100.0, 150.0, 16.0],
            ),
            el(
                ElementRole::Button,
                "three four",
                [380.0, 122.0, 150.0, 16.0],
            ),
            el(
                ElementRole::TextLabel,
                "five six",
                [380.0, 144.0, 150.0, 16.0],
            ),
        ];
        level_roles_in_lists(&mut els, &lines, &[]);
        assert_eq!(els[0].role, ElementRole::TextLabel);
        assert_eq!(els[1].role, ElementRole::Button);
    }

    #[test]
    fn a_plain_word_of_a_sentence_is_no_button_but_a_link_is() {
        let text = "Your order is on its way";
        let (line, word) = ([10.0, 10.0, 280.0, 14.0], [100.0, 10.0, 60.0, 14.0]);
        let left = |ink: [u8; 3], underline: bool, text: &str| {
            let mut px = [255_u8; 4].repeat(300 * 40);
            for x in (12..288_u32).filter(|x| x % 6 < 3) {
                for y in 12..22_u32 {
                    let i = ((y * 300 + x) * 4) as usize;
                    let inside = (100..160).contains(&x);
                    px[i..i + 3].copy_from_slice(if inside { &ink } else { &[30, 30, 30] });
                }
            }
            if underline {
                for x in 100..160_usize {
                    let i = (24 * 300 + x) * 4;
                    px[i..i + 3].copy_from_slice(&ink);
                }
            }
            let mut els = vec![
                el(ElementRole::TextLabel, text, line),
                el(ElementRole::Button, "order", word),
            ];
            drop_plain_words(&mut els, RawFrameView::new(300, 40, &px).unwrap(), &[]);
            els.len()
        };
        assert_eq!(left([30, 30, 30], false, text), 1);
        assert_eq!(left([20, 80, 220], false, text), 2);
        assert_eq!(left([30, 30, 30], true, text), 2);
        assert_eq!(left([30, 30, 30], false, "Home Order Prices About"), 2);
    }

    #[test]
    fn a_list_item_wider_than_its_list_is_cut_back() {
        let at = |y: f32, w: f32| [268.0, y, w, 35.0];
        let mut els = vec![
            el(ElementRole::Button, "11:00 AM", at(523.0, 148.0)),
            el(ElementRole::Button, "11:30 AM", at(556.0, 149.0)),
            el(ElementRole::Button, "12:30 PM", at(622.0, 276.0)),
            el(ElementRole::Button, "1:00 PM", at(656.0, 146.0)),
            el(ElementRole::Button, "1:30 PM", at(688.0, 143.0)),
        ];
        let lines = [(
            BoundingBox::new(280.0, 632.0, 60.0, 16.0).unwrap(),
            "12:30 PM".to_string(),
        )];
        trim_wide_list_items(&mut els, &lines);
        assert!((els[2].bounds.right() - 416.0).abs() <= 2.0);
        assert_eq!(els[1].bounds.width, 149.0);
    }

    #[test]
    fn a_wide_box_is_clicked_on_its_words() {
        let mut els = vec![
            el(
                ElementRole::Button,
                "Get FreeBSD",
                [7.0, 260.0, 256.0, 48.0],
            ),
            el(ElementRole::Button, "Donate", [40.0, 575.0, 1100.0, 48.0]),
        ];
        let lines = [
            (
                BoundingBox::new(38.0, 279.0, 81.0, 16.0).unwrap(),
                "Get FreeBSD".to_string(),
            ),
            (
                BoundingBox::new(560.0, 590.0, 60.0, 16.0).unwrap(),
                "Donate".to_string(),
            ),
        ];
        let middle = els[1].safe_point;
        aim_at_words(&mut els, &lines);
        let p = els[0].safe_point.unwrap();
        assert!((38.0..=119.0).contains(&p.x) && (279.0..=295.0).contains(&p.y));
        assert_eq!(els[1].safe_point.map(|p| p.x), middle.map(|p| p.x));
    }

    #[test]
    fn missing_letters_of_an_index_are_filled_in_and_wide_boxes_are_cut_back() {
        let (w, h) = (400u32, 200u32);
        let mut px: Vec<u8> = [20, 20, 20, 255].repeat((w * h) as usize);
        let at = |c: usize, r: usize| (50 + 200 * c as u32, 40 + 40 * r as u32);
        for c in 0..2 {
            for r in 0..4 {
                let (x, y) = at(c, r);
                for d in 0..10 {
                    for x in x - 4..x + 4 {
                        let i = (((y - 5 + d) * w + x) * 4) as usize;
                        px[i..i + 3].fill(230);
                    }
                }
            }
        }
        let view = RawFrameView::new(w, h, &px).unwrap();
        let lone = |l: &str, c: usize, r: usize| {
            let (x, y) = at(c, r);
            el(
                ElementRole::Button,
                l,
                [x as f32 - 8.0, y as f32 - 8.0, 16.0, 16.0],
            )
        };
        // A and E..: column 0 is A B C D, column 1 is E F G H; D and G are missed, B spans both
        let mut els = vec![
            lone("A", 0, 0),
            el(ElementRole::Button, "B", [40.0, 64.0, 220.0, 32.0]),
            lone("C", 0, 2),
            lone("E", 1, 0),
            lone("F", 1, 1),
            lone("H", 1, 3),
        ];
        let read = |b: BoundingBox| {
            let (x, y) = b.center();
            let c = usize::from(x > 150.0) * 4 + ((y - 20.0) / 40.0) as usize;
            Some((["A", "B", "C", "D", "E", "F", "G", "H"][c].to_string(), 0.9))
        };
        complete_letter_grid(&mut els, view, read);
        let mut got: Vec<&str> = els.iter().filter_map(|e| e.label.as_deref()).collect();
        got.sort_unstable();
        assert_eq!(got, ["A", "B", "C", "D", "E", "F", "G", "H"]);
        assert!(els.iter().all(|e| e.bounds.width < 40.0));

        // five letters are no index
        let mut few = vec![
            lone("A", 0, 0),
            lone("C", 0, 2),
            lone("E", 1, 0),
            lone("F", 1, 1),
        ];
        complete_letter_grid(&mut few, view, read);
        assert_eq!(few.len(), 4);
    }

    #[test]
    fn the_number_in_a_cells_corner_is_found_and_its_border_is_not() {
        let (w, h) = (140_u32, 80_u32);
        let mut px = [30_u8, 30, 30, 255].repeat((w * h) as usize);
        let mut fill = |x: u32, y: u32, fw: u32, fh: u32| {
            for i in (y..y + fh).flat_map(|yy| (x..x + fw).map(move |xx| (yy * w + xx) * 4)) {
                px[i as usize..i as usize + 3].copy_from_slice(&[230, 230, 230]);
            }
        };
        fill(10, 10, 120, 1);
        fill(10, 10, 1, 60);
        fill(18, 18, 3, 11);
        fill(24, 18, 6, 11);
        let view = RawFrameView::new(w, h, &px).unwrap();
        let ink = first_ink_line(view, BoundingBox::new(8.0, 8.0, 124.0, 64.0).unwrap()).unwrap();
        assert_eq!(
            (ink.x, ink.y, ink.width, ink.height),
            (18.0, 18.0, 12.0, 11.0)
        );
    }

    #[test]
    fn a_row_under_a_heading_letter_is_no_caption() {
        let at = |x, y, w, h| BoundingBox::new(x, y, w, h).unwrap();
        let (j, json) = (at(342.0, 399.0, 23.0, 26.0), at(335.0, 431.0, 59.0, 19.0));
        let own = [(at(349.0, 404.0, 17.0, 16.0), "j".to_string(), 0.9)];
        assert!(caption_below_icon_distance(&json, "json", &j).is_none());
        assert!(stacked_caption_line_distance(&json, "json", &j, &own).is_none());
        let centred = at(326.0, 431.0, 55.0, 14.0);
        assert!(caption_below_icon_distance(&centred, "Home", &j).is_some());
    }

    #[test]
    fn a_list_dot_is_a_bullet_and_a_sign_is_not() {
        let draw = |size: u32| {
            let mut frame = sight_core::RawFrame::solid(40, 40, [34, 34, 34, 255], 1);
            for y in 0..size {
                for x in 0..size {
                    let off = (((20 - size / 2 + y) * 40 + 20 - size / 2 + x) * 4) as usize;
                    frame.rgba[off..off + 3].copy_from_slice(&[230, 230, 230]);
                }
            }
            frame
        };
        let b = BoundingBox::new(11.0, 10.0, 18.0, 21.0).unwrap();
        assert!(is_bullet(draw(5).as_view(), b));
        assert!(!is_bullet(draw(14).as_view(), b));
    }
}
