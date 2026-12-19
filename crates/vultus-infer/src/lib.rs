//! Inference backends, preprocessing, `BlazeFace` decoding, Umeyama alignment, and
//! cross-runtime consistency checks behind the `vultus-core` model-layer traits
//! (`REQ-MOD-001`, `REQ-MOD-007`).

#![forbid(unsafe_code)]
#![deny(
    clippy::indexing_slicing,
    clippy::float_cmp_const,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]

pub mod align;
pub mod blazeface;
pub mod consistency;
pub mod loader;
pub mod pipeline;
pub mod preprocess;
pub mod quality;
pub mod storage;
pub mod yuv;

#[cfg(feature = "rt-ort")]
pub mod ort_rt;

#[cfg(feature = "rt-tract")]
pub mod tract_rt;

/// Threading policy requested when instantiating an inference session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThreadConfig {
    /// Deterministic single-threaded intra-op execution.
    SingleThread,
    /// Runtime's default thread configuration.
    Default,
}

impl ThreadConfig {
    /// Returns a stable identifier string used in benchmark reports.
    #[must_use]
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::SingleThread => "1_thread",
            Self::Default => "default_threads",
        }
    }
}
