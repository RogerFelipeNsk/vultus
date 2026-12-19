//! Typed error mapping across the FFI boundary (`REQ-CAP-009`).

use core::fmt;

use vultus_core::error::{Error, ErrorCode};
use vultus_core::model::InferenceError;

/// Structured error returned across C ABI and JNI boundaries without panicking (`REQ-CAP-009`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfiError {
    code: ErrorCode,
    message: String,
}

impl FfiError {
    /// Creates a new [`FfiError`] from a core [`ErrorCode`] and contextual message.
    #[must_use]
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Stable core [`ErrorCode`].
    #[must_use]
    pub const fn code(&self) -> ErrorCode {
        self.code
    }

    /// Stable numeric identifier (`REQ-CAP-009`).
    #[must_use]
    pub const fn numeric_code(&self) -> u32 {
        self.code.numeric_code()
    }

    /// Stable string identifier (`REQ-CAP-009`).
    #[must_use]
    pub const fn code_str(&self) -> &'static str {
        self.code.as_str()
    }

    /// Diagnostic message (never contains raw biometric data).
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Safe user-facing guidance hint when appropriate (`REQ-CAP-009`).
    #[must_use]
    pub const fn actionable_hint(&self) -> Option<&'static str> {
        self.code.actionable_hint()
    }
}

impl fmt::Display for FfiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for FfiError {}

impl From<Error> for FfiError {
    fn from(err: Error) -> Self {
        Self {
            code: err.code(),
            message: err.message().to_owned(),
        }
    }
}

impl From<InferenceError> for FfiError {
    fn from(err: InferenceError) -> Self {
        Self::from(Error::from(err))
    }
}
