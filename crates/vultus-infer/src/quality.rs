//! Facial quality assessment output interpretation and `PoC` defaults (`REQ-ENR-002`, `REQ-POL-004`).
//!
//! References `OpenCV Zoo eDifFIQA(T)` (`ediffiqa-tiny-2024jun`, `jun2024`, `CC-BY-4.0`;
//! Žiga Babnik, Peter Peer, Vitomir Štruc, IEEE TBIOM 2024), trained with regression targets
//! clamped to `[0.0, 1.0]` (`loss.py`) over `VGGFace2` (`usage = "internal-poc"`, `ADR-0010`).

use vultus_core::model::{InferenceError, InferenceErrorKind, ModelId};
use vultus_core::signals::Score;

/// Expected aligned input width/height for `eDifFIQA(T)` (`112x112`).
pub const EDIFFIQA_INPUT_SIZE: u32 = 112;

/// Canonical `ModelId` name for `OpenCV Zoo eDifFIQA(T)`.
pub const EDIFFIQA_MODEL_NAME: &str = "ediffiqa-tiny-2024jun";

/// Canonical `ModelId` version for `ediffiqa_tiny_jun2024.onnx`.
pub const EDIFFIQA_MODEL_VERSION: &str = "jun2024";

/// Experimental `PoC` quality gate floor matching `ThresholdPolicy::placeholder_defaults` (`REQ-POL-004`).
///
/// This is an uncalibrated placeholder for `PoC` plumbing only and MUST NOT be treated as a
/// production threshold before empirical calibration (T13).
pub const DEFAULT_POC_MIN_QUALITY: f32 = 0.70;

/// Interprets raw scalar output `[1, 1]` from `eDifFIQA(T)` into a validated [`Score`]
/// (`REQ-ENR-002`, `REQ-VER-003`).
///
/// Non-finite outputs (`NaN`, `+inf`, `-inf`) are always rejected with
/// [`InferenceErrorKind::RuntimeFailure`] and never converted into a valid [`Score`].
/// Because the model ends with an unconstrained linear `Gemm` layer trained against `[0.0, 1.0]`
/// regression targets, finite outputs outside `[0.0, 1.0]` are clamped to `[0.0, 1.0]`.
///
/// # Errors
///
/// Returns [`InferenceErrorKind::RuntimeFailure`] if `raw.len() != 1` or the scalar is non-finite.
pub fn interpret_ediffiqa_output(raw: &[f32], model_id: &ModelId) -> Result<Score, InferenceError> {
    let (score, _, _) = interpret_ediffiqa_output_detailed(raw, model_id)?;
    Ok(score)
}

/// Interprets raw `eDifFIQA(T)` output returning `(score, raw_scalar, was_clamped)`.
///
/// Rejects wrong tensor lengths or non-finite values with [`InferenceErrorKind::RuntimeFailure`].
/// Finite values outside `[0.0, 1.0]` are clamped and flagged via `was_clamped = true`.
///
/// # Errors
///
/// Returns [`InferenceErrorKind::RuntimeFailure`] if `raw.len() != 1` or the scalar is non-finite.
pub fn interpret_ediffiqa_output_detailed(
    raw: &[f32],
    model_id: &ModelId,
) -> Result<(Score, f32, bool), InferenceError> {
    if raw.len() != 1 {
        return Err(InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id.clone(),
            format!(
                "saída de eDifFIQA(T) deve ter exatamente 1 escalar, recebido {}",
                raw.len()
            ),
        ));
    }

    let scalar = raw.first().copied().unwrap_or(f32::NAN);
    if !scalar.is_finite() {
        return Err(InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id.clone(),
            format!("score de qualidade não finito emitido por {model_id}: {scalar}"),
        ));
    }

    let clamped = scalar.clamp(0.0, 1.0);
    let was_clamped = !(0.0..=1.0).contains(&scalar);
    let score = Score::new(clamped).map_err(|e| {
        InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id.clone(),
            format!("falha ao construir Score de qualidade: {}", e.message()),
        )
    })?;

    Ok((score, scalar, was_clamped))
}

#[cfg(test)]
mod tests {
    use vultus_core::model::{InferenceErrorKind, ModelId};

    use super::{interpret_ediffiqa_output, interpret_ediffiqa_output_detailed};

    #[test]
    fn rejects_non_finite_and_invalid_lengths_while_clamping_finite_overshoot() {
        let model_id = ModelId::new("ediffiqa-tiny-2024jun", "jun2024").unwrap();

        let (s_ok, raw_ok, clamped_ok) =
            interpret_ediffiqa_output_detailed(&[0.8125], &model_id).unwrap();
        assert!((s_ok.value() - 0.8125).abs() < 1e-6);
        assert!((raw_ok - 0.8125).abs() < 1e-6);
        assert!(!clamped_ok);

        let (s_low, raw_low, clamped_low) =
            interpret_ediffiqa_output_detailed(&[-0.05], &model_id).unwrap();
        assert!(s_low.value().abs() < 1e-6);
        assert!((raw_low + 0.05).abs() < 1e-6);
        assert!(clamped_low);

        let (s_high, raw_high, clamped_high) =
            interpret_ediffiqa_output_detailed(&[1.04], &model_id).unwrap();
        assert!((s_high.value() - 1.0).abs() < 1e-6);
        assert!((raw_high - 1.04).abs() < 1e-6);
        assert!(clamped_high);

        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let err = interpret_ediffiqa_output(&[bad], &model_id).unwrap_err();
            assert_eq!(err.kind(), InferenceErrorKind::RuntimeFailure);
        }

        assert_eq!(
            interpret_ediffiqa_output(&[], &model_id)
                .unwrap_err()
                .kind(),
            InferenceErrorKind::RuntimeFailure
        );
        assert_eq!(
            interpret_ediffiqa_output(&[0.5, 0.6], &model_id)
                .unwrap_err()
                .kind(),
            InferenceErrorKind::RuntimeFailure
        );
    }
}
