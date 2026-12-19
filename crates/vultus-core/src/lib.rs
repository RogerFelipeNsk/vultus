//! Core library for the Vultus facial capture, quality, liveness, and 1:1 verification SDK
//! (`REQ-PLT-001`, `REQ-BCK-001`).

#![forbid(unsafe_code)]
#![deny(
    clippy::indexing_slicing,
    clippy::float_cmp_const,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]

pub mod assurance;
pub mod auto_capture;
pub mod capture;
pub mod error;
pub mod frame;
pub mod model;
pub mod policy;
pub mod signals;
pub mod storage;
pub mod template;
pub mod verification;

/// Returns the current crate version of `vultus-core`.
///
/// # Examples
///
/// ```
/// assert_eq!(vultus_core::version(), "0.0.0");
/// ```
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn version_matches_pkg_version() {
        assert_eq!(version(), env!("CARGO_PKG_VERSION"));
    }
}
