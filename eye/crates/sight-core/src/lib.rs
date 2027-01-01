#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

pub(crate) mod math {
    #[inline]
    pub fn sqrtf(x: f32) -> f32 {
        libm::sqrtf(x)
    }

    #[inline]
    pub fn fabsf(x: f32) -> f32 {
        libm::fabsf(x)
    }

    #[inline]
    pub fn expf(x: f32) -> f32 {
        libm::expf(x)
    }

    #[inline]
    pub fn floorf(x: f32) -> f32 {
        libm::floorf(x)
    }

    #[inline]
    pub fn ceilf(x: f32) -> f32 {
        libm::ceilf(x)
    }

    #[inline]
    pub fn sqrt(x: f64) -> f64 {
        libm::sqrt(x)
    }

    #[inline]
    pub fn fabs(x: f64) -> f64 {
        libm::fabs(x)
    }

    #[inline]
    pub fn sigmoid(x: f32) -> f32 {
        if x >= 0.0 {
            1.0 / (1.0 + expf(-x))
        } else {
            let e = expf(x);
            e / (1.0 + e)
        }
    }
}

pub mod calibration;
pub mod contracts;
pub mod decision;
mod front;
pub mod icons;
pub mod journal;
pub mod layout;
pub mod memory;
pub mod panels;
pub mod regions;
pub mod text_format;
pub mod textlines;
pub mod tier0;

pub use calibration::Homography3x3;
pub use contracts::{
    BoundingBox, CalibratedTarget, CoordinateSpace, CoreError, ElementGroup, ElementPart,
    ElementRole, ElementState, FrameHealth, GroupKind, ObservationEnvelope, PartKind, QueryRequest,
    QueryResult, QueryStatus, RawFrame, RawFrameView, Region, RegionKind, SafePoint,
    SessionRevision, TierLevel, UiElement,
};
pub use decision::{
    DecisionContext, DecisionFeatures, DecisionOutput, DecisionRouter, RouteAction,
};
pub use icons::{
    apply_spatial_icon_priors, classify_icon_crop, detect_checkbox, detect_dropdown_chevron,
    detect_radio, find_menu_signs, CommonIcon, IconMatch,
};
pub use journal::{
    Cursor, DiffChange, DiffEvent, DiffJournal, ReadResult, ReadStatus, ReplayBatch, ReplayStatus,
    SessionStore,
};
pub use memory::{
    label_agrees, MemoryEntry, MemoryMatch, VisualMemory, VisualPatch, MIN_MATCH_NCC,
};
pub use regions::detect_dark_scrim_card;
pub use text_format::format_observation_text;
pub use textlines::{find_text_lines, find_text_lines_with, TextLineConfig, TextLineStats};
pub use tier0::{
    fuzzy_match_score, query_names_labeled_control, ClassicalProposer, Proposal, TileDiffConfig,
    TileDiffGate, TileDiffReport,
};
