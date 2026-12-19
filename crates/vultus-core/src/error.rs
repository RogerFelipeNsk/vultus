//! Stable core error types and actionable error codes (`REQ-CAP-009`).

use core::fmt;

/// Stable error codes emitted by `vultus-core` (`REQ-CAP-009`, `REQ-TPL-004`, `REQ-MOD-001`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    /// Frame dimensions, pixel format, strides, or buffer lengths are invalid (`REQ-CAP-002`).
    InvalidFrame,
    /// Extraction was attempted with a frame different from the approved capture (`REQ-ENR-002`).
    FrameMismatch,
    /// Capture quality failed the configured gate (`REQ-ENR-002`, `REQ-CAP-009`).
    CaptureQualityFailed,
    /// Capture session exhausted maximum allowed attempts (`REQ-CAP-007`).
    CaptureAttemptsExceeded,
    /// Capture session reached its global timeout (`REQ-CAP-008`, `REQ-CAP-009`).
    CaptureTimeout,
    /// Capture session transition or timestamp order is invalid (`REQ-CAP-006`).
    InvalidCaptureState,
    /// A signal value was NaN, infinite, or outside its valid domain (`REQ-VER-003`).
    InvalidSignalValue,
    /// Templates were produced by different models or model versions (`REQ-TPL-004`).
    ModelMismatch,
    /// Templates have incompatible embedding dimensions (`REQ-TPL-004`).
    DimensionMismatch,
    /// Template metadata or embedding invariants are invalid (`REQ-TPL-004`).
    InvalidTemplate,
    /// Binary template encoding or decoding failed validation (`REQ-TPL-004`).
    TemplateFormatError,
    /// Embedding vector has zero L2 norm and cannot be compared by cosine similarity.
    ZeroNormEmbedding,
    /// Model inference or integrity validation failed (`REQ-MOD-001`, `REQ-MOD-007`).
    InferenceFailed,
    /// Policy configuration parameters are invalid (`REQ-POL-002`).
    InvalidPolicyConfig,
}

impl ErrorCode {
    /// Returns the stable string identifier for this error code (`REQ-CAP-009`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidFrame => "VLT_INVALID_FRAME",
            Self::FrameMismatch => "VLT_FRAME_MISMATCH",
            Self::CaptureQualityFailed => "VLT_CAPTURE_QUALITY_FAILED",
            Self::CaptureAttemptsExceeded => "VLT_CAPTURE_ATTEMPTS_EXCEEDED",
            Self::CaptureTimeout => "VLT_CAPTURE_TIMEOUT",
            Self::InvalidCaptureState => "VLT_INVALID_CAPTURE_STATE",
            Self::InvalidSignalValue => "VLT_INVALID_SIGNAL_VALUE",
            Self::ModelMismatch => "VLT_MODEL_MISMATCH",
            Self::DimensionMismatch => "VLT_DIMENSION_MISMATCH",
            Self::InvalidTemplate => "VLT_INVALID_TEMPLATE",
            Self::TemplateFormatError => "VLT_TEMPLATE_FORMAT_ERROR",
            Self::ZeroNormEmbedding => "VLT_ZERO_NORM_EMBEDDING",
            Self::InferenceFailed => "VLT_INFERENCE_FAILED",
            Self::InvalidPolicyConfig => "VLT_INVALID_POLICY_CONFIG",
        }
    }

    /// Returns the stable numeric identifier for this error code (`REQ-CAP-009`).
    #[must_use]
    pub const fn numeric_code(self) -> u32 {
        match self {
            Self::InvalidFrame => 1001,
            Self::FrameMismatch => 1002,
            Self::CaptureQualityFailed => 2001,
            Self::CaptureAttemptsExceeded => 2002,
            Self::CaptureTimeout => 2003,
            Self::InvalidCaptureState => 2004,
            Self::InvalidSignalValue => 3001,
            Self::ModelMismatch => 4001,
            Self::DimensionMismatch => 4002,
            Self::InvalidTemplate => 4003,
            Self::TemplateFormatError => 4004,
            Self::ZeroNormEmbedding => 4005,
            Self::InferenceFailed => 5001,
            Self::InvalidPolicyConfig => 6001,
        }
    }

    /// Returns an actionable user-facing guidance hint when safe to expose (`REQ-CAP-009`).
    ///
    /// Antifraud, model, and internal format errors return `None` so callers do not leak
    /// internal security controls.
    #[must_use]
    pub const fn actionable_hint(self) -> Option<&'static str> {
        match self {
            Self::InvalidFrame => {
                Some("Verifique dimensões, formato de pixel e stride do frame enviado.")
            }
            Self::FrameMismatch => {
                Some("Extraia o template usando o mesmo frame aprovado na captura.")
            }
            Self::CaptureQualityFailed => {
                Some("Ajuste enquadramento, iluminação e estabilidade e tente novamente.")
            }
            Self::CaptureAttemptsExceeded => {
                Some("Limite de tentativas atingido; reinicie a sessão de captura.")
            }
            Self::CaptureTimeout => {
                Some("Tempo limite da sessão atingido; reinicie a captura em ambiente iluminado.")
            }
            Self::InvalidCaptureState
            | Self::InvalidSignalValue
            | Self::ModelMismatch
            | Self::DimensionMismatch
            | Self::InvalidTemplate
            | Self::TemplateFormatError
            | Self::ZeroNormEmbedding
            | Self::InferenceFailed
            | Self::InvalidPolicyConfig => None,
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.as_str(), self.numeric_code())
    }
}

/// Core error returned across public APIs without panicking (`REQ-CAP-009`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    code: ErrorCode,
    message: String,
}

impl Error {
    /// Creates a new core error with a stable [`ErrorCode`] and contextual message.
    #[must_use]
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Returns the stable error code.
    #[must_use]
    pub const fn code(&self) -> ErrorCode {
        self.code
    }

    /// Returns the diagnostic message associated with this error.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Returns an actionable guidance hint when safe for end-user presentation (`REQ-CAP-009`).
    #[must_use]
    pub const fn actionable_hint(&self) -> Option<&'static str> {
        self.code.actionable_hint()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::{Error, ErrorCode};

    #[test]
    fn error_codes_are_distinct_and_formatted() {
        let codes = [
            ErrorCode::InvalidFrame,
            ErrorCode::FrameMismatch,
            ErrorCode::CaptureQualityFailed,
            ErrorCode::CaptureAttemptsExceeded,
            ErrorCode::CaptureTimeout,
            ErrorCode::InvalidCaptureState,
            ErrorCode::InvalidSignalValue,
            ErrorCode::ModelMismatch,
            ErrorCode::DimensionMismatch,
            ErrorCode::InvalidTemplate,
            ErrorCode::TemplateFormatError,
            ErrorCode::ZeroNormEmbedding,
            ErrorCode::InferenceFailed,
            ErrorCode::InvalidPolicyConfig,
        ];

        for (i, left) in codes.iter().enumerate() {
            for (j, right) in codes.iter().enumerate() {
                if i != j {
                    assert_ne!(left.numeric_code(), right.numeric_code());
                    assert_ne!(left.as_str(), right.as_str());
                }
            }
        }

        assert!(ErrorCode::CaptureQualityFailed.actionable_hint().is_some());
        assert!(ErrorCode::CaptureTimeout.actionable_hint().is_some());
        assert!(ErrorCode::ModelMismatch.actionable_hint().is_none());

        let err = Error::new(ErrorCode::InvalidFrame, "bad stride");
        assert_eq!(err.code(), ErrorCode::InvalidFrame);
        assert_eq!(err.message(), "bad stride");
        assert!(err.to_string().contains("VLT_INVALID_FRAME"));
    }
}
