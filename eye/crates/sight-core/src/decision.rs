use alloc::string::String;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

use crate::contracts::{BoundingBox, FrameHealth, TierLevel};
use crate::math::{expf, sigmoid};

pub const FEATURE_DIM: usize = 16;
pub const HIDDEN_DIM: usize = 24;
pub const OUTPUT_DIM: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DecisionFeatures {
    pub changed_tile_ratio: f32,
    pub motion_blur_score: f32,
    pub occlusion_score: f32,
    pub glare_dark_ratio: f32,
    pub memory_ncc_score: f32,
    pub classical_edge_density: f32,
    pub aspect_ratio_compat: f32,
    pub color_similarity: f32,
    pub spatial_prior_proximity: f32,
    pub tier1_detector_score: f32,
    pub tier1_ocr_match_score: f32,
    pub label_association_score: f32,
    pub hit_margin_score: f32,
    pub top1_top2_margin: f32,
    pub competing_candidates_norm: f32,
    pub crop_resolution_adequacy: f32,
}

impl Default for DecisionFeatures {
    fn default() -> Self {
        Self {
            changed_tile_ratio: 0.0,
            motion_blur_score: 0.0,
            occlusion_score: 0.0,
            glare_dark_ratio: 0.0,
            memory_ncc_score: 0.0,
            classical_edge_density: 0.0,
            aspect_ratio_compat: 0.5,
            color_similarity: 0.0,
            spatial_prior_proximity: 0.5,
            tier1_detector_score: 0.0,
            tier1_ocr_match_score: 0.0,
            label_association_score: 0.0,
            hit_margin_score: 0.5,
            top1_top2_margin: 0.0,
            competing_candidates_norm: 0.0,
            crop_resolution_adequacy: 1.0,
        }
    }
}

impl DecisionFeatures {
    pub fn to_array(&self) -> [f32; FEATURE_DIM] {
        [
            self.changed_tile_ratio.clamp(0.0, 1.0),
            self.motion_blur_score.clamp(0.0, 1.0),
            self.occlusion_score.clamp(0.0, 1.0),
            self.glare_dark_ratio.clamp(0.0, 1.0),
            self.memory_ncc_score.clamp(0.0, 1.0),
            self.classical_edge_density.clamp(0.0, 1.0),
            self.aspect_ratio_compat.clamp(0.0, 1.0),
            self.color_similarity.clamp(0.0, 1.0),
            self.spatial_prior_proximity.clamp(0.0, 1.0),
            self.tier1_detector_score.clamp(0.0, 1.0),
            self.tier1_ocr_match_score.clamp(0.0, 1.0),
            self.label_association_score.clamp(0.0, 1.0),
            self.hit_margin_score.clamp(0.0, 1.0),
            self.top1_top2_margin.clamp(0.0, 1.0),
            self.competing_candidates_norm.clamp(0.0, 1.0),
            self.crop_resolution_adequacy.clamp(0.0, 1.0),
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RouteAction {
    ReturnImmediate,
    EscalateTier1Roi(Vec<BoundingBox>),
    EscalateTier2Vlm(Vec<BoundingBox>),
    DeferFrameUnstable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionContext {
    pub health: FrameHealth,
    pub target_bounds: Option<BoundingBox>,
    pub candidate_rois: Vec<BoundingBox>,
    pub current_tier: TierLevel,
    pub min_confidence: f32,
    pub max_tier: u8,
    pub top1_top2_margin: f32,
    pub competing_above_threshold: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionOutput {
    pub confidence: f32,
    pub action: RouteAction,
    pub class_probs: [f32; OUTPUT_DIM],
    pub reason: String,
}

/// Compact 2-layer Tiny MLP (16 -> 24 -> 5, 2,132 bytes of f32 weights, < 4 KB)
/// combined with deterministic safety rules for confidence-gated tier escalation.
#[derive(Debug, Clone)]
pub struct DecisionRouter {
    w1: [[f32; FEATURE_DIM]; HIDDEN_DIM],
    b1: [f32; HIDDEN_DIM],
    w2: [[f32; HIDDEN_DIM]; OUTPUT_DIM],
    b2: [f32; OUTPUT_DIM],
}

impl Default for DecisionRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl DecisionRouter {
    pub fn weight_bytes() -> usize {
        let f32_size = core::mem::size_of::<f32>();
        (HIDDEN_DIM * FEATURE_DIM + HIDDEN_DIM + OUTPUT_DIM * HIDDEN_DIM + OUTPUT_DIM) * f32_size
    }

    pub fn new() -> Self {
        let mut w1 = [[0.0_f32; FEATURE_DIM]; HIDDEN_DIM];
        let mut b1 = [0.0_f32; HIDDEN_DIM];
        let mut w2 = [[0.0_f32; HIDDEN_DIM]; OUTPUT_DIM];
        let b2 = [-1.10, 0.35, -0.15, -1.60, 0.20];

        // Hidden units 0..3: Frame stability detectors.
        w1[0][1] = -2.2;
        w1[0][2] = -2.5;
        w1[0][3] = -1.8;
        b1[0] = 1.1;

        w1[1][0] = -0.8;
        w1[1][1] = -1.6;
        w1[1][2] = -1.6;
        b1[1] = 0.9;

        w1[2][1] = 2.8; // motion blur active
        b1[2] = -0.35;

        w1[3][2] = 3.2; // occlusion active
        w1[3][3] = 2.2; // glare/dark active
        b1[3] = -0.30;

        // Hidden units 4..7: Tier 0 Visual Memory + classical geometry match detectors.
        w1[4][4] = 2.6; // memory_ncc
        w1[4][7] = 1.4; // color_similarity
        w1[4][8] = 0.6; // spatial prior
        b1[4] = -1.55;

        w1[5][4] = 1.8;
        w1[5][5] = 0.9; // classical edge density
        w1[5][6] = 0.8; // aspect ratio compat
        w1[5][15] = 0.6; // crop resolution
        b1[5] = -1.25;

        w1[6][4] = 1.2; // mid-confidence T0 candidate (triggers T1 verification)
        w1[6][5] = 1.1;
        w1[6][9] = -1.8;
        w1[6][10] = -1.8;
        b1[6] = -0.35;

        w1[7][4] = -2.0; // cold start (no memory, no T1 yet)
        w1[7][9] = -1.8;
        w1[7][10] = -1.8;
        b1[7] = 1.15;

        // Hidden units 8..11: Tier 1 semantic (ONNX detector + Mobile OCR) match detectors.
        w1[8][9] = 1.8; // tier1_detector
        w1[8][10] = 2.4; // tier1_ocr
        w1[8][11] = 1.1; // label_association
        w1[8][12] = 0.7; // hit_margin
        b1[8] = -1.65;

        w1[9][10] = 2.8; // strong OCR match alone
        w1[9][12] = 0.8;
        w1[9][15] = 0.5;
        b1[9] = -1.45;

        w1[10][9] = 2.2; // strong detector + visual memory reinforcement
        w1[10][4] = 1.6;
        w1[10][12] = 0.6;
        b1[10] = -1.50;

        w1[11][9] = 1.0; // uncertain T1 candidate (needs T2 VLM)
        w1[11][10] = -1.4;
        w1[11][4] = -0.8;
        b1[11] = -0.15;

        // Hidden units 12..15: Margin & unambiguity gates.
        w1[12][13] = 2.6; // strong top1-top2 margin
        w1[12][14] = -1.5; // low competing candidates
        b1[12] = -0.25;

        w1[13][13] = -2.4; // ambiguous twin candidates (tiny margin + multiple competitors)
        w1[13][14] = 2.2;
        b1[13] = -0.10;

        w1[14][15] = 1.8; // adequate crop resolution
        w1[14][12] = 1.2; // safe hit margin
        b1[14] = -0.80;

        w1[15][15] = -2.0; // tiny/unreadable crop
        b1[15] = 0.70;

        // Hidden units 16..19: Combined cross-tier evidence confidence boosters.
        w1[16][4] = 1.6;
        w1[16][7] = 1.0;
        w1[16][13] = 1.4;
        b1[16] = -1.20;

        w1[17][9] = 1.2;
        w1[17][10] = 1.6;
        w1[17][13] = 1.4;
        b1[17] = -1.30;

        w1[18][4] = 0.8;
        w1[18][10] = 0.8;
        w1[18][14] = 1.8; // high score but ambiguous twins
        w1[18][13] = -2.0;
        b1[18] = -0.60;

        w1[19][5] = 1.4; // classical box present without semantic confirmation
        w1[19][6] = 0.8;
        w1[19][10] = -1.6;
        w1[19][4] = -1.2;
        b1[19] = -0.45;

        // Hidden units 20..23: Missing evidence / not-observed detectors.
        w1[20][4] = -2.0;
        w1[20][5] = -1.5;
        w1[20][9] = -2.0;
        w1[20][10] = -2.0;
        b1[20] = 1.40;

        w1[21][1] = 1.5;
        w1[21][2] = 2.0;
        w1[21][0] = 1.0;
        b1[21] = -0.75;

        w1[22][7] = 1.2;
        w1[22][8] = 1.0;
        w1[22][12] = 0.8;
        b1[22] = -0.90;

        w1[23][11] = 1.4;
        w1[23][13] = 1.2;
        w1[23][15] = 0.8;
        b1[23] = -1.00;

        // Output class 0: ReturnImmediate
        w2[0][0] = 0.90;
        w2[0][4] = 1.85;
        w2[0][5] = 1.10;
        w2[0][8] = 1.95;
        w2[0][9] = 1.75;
        w2[0][10] = 1.65;
        w2[0][12] = 1.35;
        w2[0][13] = -2.40;
        w2[0][14] = 0.85;
        w2[0][16] = 1.30;
        w2[0][17] = 1.40;
        w2[0][18] = -1.80;
        w2[0][20] = -2.10;
        w2[0][2] = -2.80;
        w2[0][3] = -3.00;
        w2[0][22] = 0.65;
        w2[0][23] = 0.70;

        // Output class 1: EscalateTier1Roi
        w2[1][0] = 0.50;
        w2[1][6] = 1.75;
        w2[1][7] = 1.60;
        w2[1][13] = 1.10;
        w2[1][19] = 1.45;
        w2[1][4] = -1.10;
        w2[1][8] = -1.60;
        w2[1][9] = -1.40;
        w2[1][2] = -2.00;
        w2[1][3] = -2.00;

        // Output class 2: EscalateTier2Vlm
        w2[2][0] = 0.40;
        w2[2][11] = 1.55;
        w2[2][13] = 1.85;
        w2[2][15] = 0.90;
        w2[2][18] = 1.95;
        w2[2][4] = -0.80;
        w2[2][8] = -1.20;
        w2[2][2] = -2.00;
        w2[2][3] = -2.00;

        // Output class 3: DeferFrameUnstable
        w2[3][2] = 3.20;
        w2[3][3] = 3.40;
        w2[3][21] = 2.10;
        w2[3][0] = -1.50;

        // Output class 4: NotObserved
        w2[4][20] = 2.15;
        w2[4][7] = 0.85;
        w2[4][4] = -1.50;
        w2[4][8] = -1.60;
        w2[4][9] = -1.50;
        w2[4][10] = -1.40;

        Self { w1, b1, w2, b2 }
    }

    pub fn forward_mlp(&self, features: &DecisionFeatures) -> (f32, [f32; OUTPUT_DIM]) {
        let x = features.to_array();
        let mut hidden = [0.0_f32; HIDDEN_DIM];
        for ((h_out, weights), &bias) in hidden
            .iter_mut()
            .zip(self.w1.iter())
            .zip(self.b1.iter())
        {
            let mut sum = bias;
            for (&w, &xi) in weights.iter().zip(x.iter()) {
                sum += w * xi;
            }
            *h_out = sum.max(0.0); // ReLU
        }

        let mut logits = self.b2;
        for (logit, weights) in logits.iter_mut().zip(self.w2.iter()) {
            let mut sum = *logit;
            for (&w, &hv) in weights.iter().zip(hidden.iter()) {
                sum += w * hv;
            }
            *logit = sum;
        }

        let max_logit = logits
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        let mut exps = [0.0_f32; OUTPUT_DIM];
        let mut exp_sum = 0.0_f32;
        for (e_out, &logit) in exps.iter_mut().zip(logits.iter()) {
            let e = expf((logit - max_logit).clamp(-40.0, 0.0));
            *e_out = e;
            exp_sum += e;
        }

        let mut probs = [0.0_f32; OUTPUT_DIM];
        let inv = if exp_sum > 0.0 { 1.0 / exp_sum } else { 0.2 };
        for (p_out, &e) in probs.iter_mut().zip(exps.iter()) {
            *p_out = e * inv;
        }

        // Calibrated target confidence combines ReturnImmediate logit & softmax probability.
        let raw_conf_logit = logits[0] - 0.55 * logits[4] - 0.90 * logits[3] - 0.45 * logits[2];
        let sig_conf = sigmoid(raw_conf_logit * 0.55);
        let calibrated = (0.55 * probs[0] + 0.45 * sig_conf).clamp(0.0, 1.0);
        (calibrated, probs)
    }

    pub fn evaluate(
        &self,
        features: &DecisionFeatures,
        ctx: &DecisionContext,
    ) -> DecisionOutput {
        let (mlp_conf, probs) = self.forward_mlp(features);

        // Hard safety rule 1: Frame instability / occlusion overlapping target or >25% frame.
        match &ctx.health {
            FrameHealth::MotionBlur { .. } => {
                return DecisionOutput {
                    confidence: (mlp_conf * 0.25).min(0.25),
                    action: RouteAction::DeferFrameUnstable,
                    class_probs: probs,
                    reason: String::from("frame exhibits motion blur"),
                };
            }
            FrameHealth::GlareOrDark { .. } => {
                return DecisionOutput {
                    confidence: (mlp_conf * 0.2).min(0.2),
                    action: RouteAction::DeferFrameUnstable,
                    class_probs: probs,
                    reason: String::from("frame is clipped by glare or darkness"),
                };
            }
            FrameHealth::Occluded { coverage, region } => {
                let overlaps_target = ctx
                    .target_bounds
                    .map(|tb| tb.intersection(region).is_some())
                    .unwrap_or(true);
                if *coverage > 0.25 || overlaps_target {
                    return DecisionOutput {
                        confidence: (mlp_conf * 0.2).min(0.2),
                        action: RouteAction::DeferFrameUnstable,
                        class_probs: probs,
                        reason: String::from("frame or target region is occluded"),
                    };
                }
            }
            FrameHealth::Clear => {}
        }

        // Hard safety rule 2: Ambiguous competing candidates (e.g., twin icons) cannot return immediate Found.
        let exact_clear = features.tier1_ocr_match_score >= 0.99
            && ctx.top1_top2_margin >= 0.085
            && ctx.competing_above_threshold <= 2;
        let is_ambiguous =
            ctx.competing_above_threshold >= 2 && ctx.top1_top2_margin < 0.12 && !exact_clear;
        if is_ambiguous {
            let capped_conf = mlp_conf.min((ctx.min_confidence - 0.05).max(0.45));
            return self.escalate_next(
                capped_conf,
                probs,
                ctx,
                "ambiguous competing candidates with narrow score margin",
            );
        }

        let effective_conf = if features.tier1_ocr_match_score >= 0.92
            && (ctx.competing_above_threshold <= 1 || exact_clear)
        {
            mlp_conf.max(0.74)
        } else {
            mlp_conf
        };

        // Fast path: calibrated confidence meets caller threshold and frame is clear & unambiguous.
        let min_conf = ctx.min_confidence.clamp(0.0, 1.0);
        if effective_conf >= min_conf && probs[3] < 0.45 {
            return DecisionOutput {
                confidence: effective_conf,
                action: RouteAction::ReturnImmediate,
                class_probs: probs,
                reason: String::from("confidence threshold met with unambiguous margin"),
            };
        }

        self.escalate_next(
            effective_conf,
            probs,
            ctx,
            "confidence below threshold; escalating to higher perception tier",
        )
    }

    fn escalate_next(
        &self,
        confidence: f32,
        probs: [f32; OUTPUT_DIM],
        ctx: &DecisionContext,
        reason: &str,
    ) -> DecisionOutput {
        let current_num = ctx.current_tier.tier_number();
        let rois = ctx.candidate_rois.clone();

        if current_num < 1 && ctx.max_tier >= 1 {
            DecisionOutput {
                confidence,
                action: RouteAction::EscalateTier1Roi(rois),
                class_probs: probs,
                reason: String::from(reason),
            }
        } else if current_num < 2 && ctx.max_tier >= 2 {
            DecisionOutput {
                confidence,
                action: RouteAction::EscalateTier2Vlm(rois),
                class_probs: probs,
                reason: String::from(reason),
            }
        } else {
            DecisionOutput {
                confidence,
                action: RouteAction::ReturnImmediate,
                class_probs: probs,
                reason: String::from("max tier reached; returning best available observation"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn tiny_mlp_weights_stay_under_4kb() {
        assert!(
            DecisionRouter::weight_bytes() < 4096,
            "expected < 4 KB weights, got {} bytes",
            DecisionRouter::weight_bytes()
        );
    }

    #[test]
    fn high_confidence_t0_memory_hit_returns_immediate() {
        let router = DecisionRouter::new();
        let target_box = BoundingBox::new(40.0, 40.0, 32.0, 32.0).unwrap();
        let features = DecisionFeatures {
            memory_ncc_score: 0.96,
            classical_edge_density: 0.72,
            aspect_ratio_compat: 0.95,
            color_similarity: 0.94,
            spatial_prior_proximity: 0.92,
            hit_margin_score: 0.90,
            top1_top2_margin: 0.65,
            competing_candidates_norm: 0.0,
            crop_resolution_adequacy: 1.0,
            ..DecisionFeatures::default()
        };
        let ctx = DecisionContext {
            health: FrameHealth::Clear,
            target_bounds: Some(target_box),
            candidate_rois: vec![target_box],
            current_tier: TierLevel::T0Memory,
            min_confidence: 0.80,
            max_tier: 2,
            top1_top2_margin: 0.65,
            competing_above_threshold: 1,
        };

        let out = router.evaluate(&features, &ctx);
        assert_eq!(out.action, RouteAction::ReturnImmediate);
        assert!(out.confidence >= 0.80, "expected >= 0.80, got {}", out.confidence);
    }

    #[test]
    fn ambiguous_twin_icons_escalate_instead_of_returning_immediate() {
        let router = DecisionRouter::new();
        let box_a = BoundingBox::new(20.0, 20.0, 32.0, 32.0).unwrap();
        let box_b = BoundingBox::new(120.0, 20.0, 32.0, 32.0).unwrap();
        let features = DecisionFeatures {
            memory_ncc_score: 0.94,
            color_similarity: 0.92,
            top1_top2_margin: 0.02,
            competing_candidates_norm: 0.5,
            crop_resolution_adequacy: 1.0,
            ..DecisionFeatures::default()
        };

        let ctx_t0 = DecisionContext {
            health: FrameHealth::Clear,
            target_bounds: Some(box_a),
            candidate_rois: vec![box_a, box_b],
            current_tier: TierLevel::T0Memory,
            min_confidence: 0.80,
            max_tier: 2,
            top1_top2_margin: 0.02,
            competing_above_threshold: 2,
        };
        let out_t0 = router.evaluate(&features, &ctx_t0);
        assert!(matches!(out_t0.action, RouteAction::EscalateTier1Roi(ref rois) if rois.len() == 2));

        let ctx_t1 = DecisionContext {
            current_tier: TierLevel::T1Onnx,
            ..ctx_t0
        };
        let out_t1 = router.evaluate(&features, &ctx_t1);
        assert!(matches!(out_t1.action, RouteAction::EscalateTier2Vlm(ref rois) if rois.len() == 2));
    }

    #[test]
    fn occluded_frame_always_defers() {
        let router = DecisionRouter::new();
        let target_box = BoundingBox::new(50.0, 50.0, 40.0, 40.0).unwrap();
        let occ_region = BoundingBox::new(0.0, 0.0, 200.0, 200.0).unwrap();
        let features = DecisionFeatures {
            occlusion_score: 0.45,
            memory_ncc_score: 0.95,
            color_similarity: 0.95,
            top1_top2_margin: 0.8,
            ..DecisionFeatures::default()
        };
        let ctx = DecisionContext {
            health: FrameHealth::Occluded {
                coverage: 0.45,
                region: occ_region,
            },
            target_bounds: Some(target_box),
            candidate_rois: vec![target_box],
            current_tier: TierLevel::T0Memory,
            min_confidence: 0.70,
            max_tier: 2,
            top1_top2_margin: 0.8,
            competing_above_threshold: 1,
        };

        let out = router.evaluate(&features, &ctx);
        assert_eq!(out.action, RouteAction::DeferFrameUnstable);
        assert!(out.confidence <= 0.25);
    }
}
