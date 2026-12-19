//! `MediaPipe` `BlazeFace` Short-Range anchor generation, box/keypoint decoding, and weighted NMS.
//!
//! Anchor parameters match `MediaPipe`'s official `SsdAnchorsCalculatorOptions` for
//! `face_detection_short_range` (`num_layers = 4`, `min_scale = 0.1484375`, `max_scale = 0.75`,
//! `input_size = 128x128`, `strides = [8, 16, 16, 16]`, `anchor_offset = 0.5`,
//! `aspect_ratios = [1.0]`, `interpolated_scale_aspect_ratio = 1.0`, `fixed_anchor_size = true`),
//! yielding 896 anchors (`16x16x2 + 8x8x6`).

use vultus_core::model::{BoundingBox, FaceDetection, InferenceError, InferenceErrorKind, ModelId};
use vultus_core::signals::{Score, SignalOrigin};

use crate::preprocess::{LetterboxTransform, Point2f, u32_to_f32, usize_to_f32};

/// Expected input width/height for `BlazeFace` Short-Range.
pub const BLAZEFACE_INPUT_SIZE: u32 = 128;
/// Total number of anchors in `BlazeFace` Short-Range (`512 + 384 = 896`).
pub const BLAZEFACE_NUM_ANCHORS: usize = 896;
/// Default detection confidence threshold after sigmoid.
pub const DEFAULT_SCORE_THRESHOLD: f32 = 0.5;
/// Default weighted NMS `IoU` suppression threshold.
pub const DEFAULT_IOU_THRESHOLD: f32 = 0.3;

const STRIDES: [u32; 4] = [8, 16, 16, 16];
const ANCHOR_OFFSET: f32 = 0.5;

/// Normalized center coordinates of an SSD anchor in `[0.0, 1.0]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    /// Normalized X center.
    pub x_center: f32,
    /// Normalized Y center.
    pub y_center: f32,
}

/// Face detection paired with `BlazeFace`'s 6 facial keypoints in original frame pixel coordinates:
/// `[right_eye (viewer left), left_eye (viewer right), nose_tip, mouth_center, right_ear, left_ear]`.
#[derive(Debug, Clone, PartialEq)]
pub struct DetectedFace {
    /// Core [`FaceDetection`] (bounding box in frame pixel coordinates + confidence + origin).
    pub detection: FaceDetection,
    /// Six facial keypoints in original frame pixel coordinates.
    pub keypoints: [Point2f; 6],
}

/// Generates the 896 normalized anchors for `MediaPipe` `BlazeFace` Short-Range.
#[must_use]
pub fn generate_short_range_anchors() -> Vec<Anchor> {
    let mut anchors = Vec::with_capacity(BLAZEFACE_NUM_ANCHORS);
    let mut layer_idx = 0;

    while let Some(&stride) = STRIDES.get(layer_idx) {
        let mut last_same = layer_idx;
        while STRIDES.get(last_same).copied() == Some(stride) {
            last_same += 1;
        }
        // Each feature-map cell gets 2 anchors per layer (aspect ratio 1.0 + interpolated scale).
        let anchors_per_cell = (last_same - layer_idx) * 2;
        let grid = BLAZEFACE_INPUT_SIZE / stride;
        let grid_f = u32_to_f32(grid);

        for gy in 0..grid {
            let yc = (u32_to_f32(gy) + ANCHOR_OFFSET) / grid_f;
            for gx in 0..grid {
                let xc = (u32_to_f32(gx) + ANCHOR_OFFSET) / grid_f;
                for _ in 0..anchors_per_cell {
                    anchors.push(Anchor {
                        x_center: xc,
                        y_center: yc,
                    });
                }
            }
        }

        layer_idx = last_same;
    }

    anchors
}

/// Reusable scratch buffers for [`decode_and_nms_with_scratch`].
#[derive(Debug, Clone, Default)]
pub struct BlazeFaceScratch {
    candidates: Vec<RawCandidate>,
    remaining: Vec<RawCandidate>,
    overlapping: Vec<RawCandidate>,
    next_remaining: Vec<RawCandidate>,
}

impl BlazeFaceScratch {
    /// Creates an empty [`BlazeFaceScratch`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            candidates: Vec::new(),
            remaining: Vec::new(),
            overlapping: Vec::new(),
            next_remaining: Vec::new(),
        }
    }
}

/// Decodes `BlazeFace` `regressors` (`[1, 896, 16]`) and `classificators` (`[1, 896, 1]`),
/// maps coordinates back to the upright frame via `transform`, and applies weighted NMS.
///
/// # Errors
///
/// Returns [`InferenceErrorKind::RuntimeFailure`] if tensor lengths do not match 896 anchors or
/// [`InferenceErrorKind::InvalidInput`] if produced coordinates are invalid.
pub fn decode_and_nms(
    regressors: &[f32],
    classificators: &[f32],
    anchors: &[Anchor],
    transform: &LetterboxTransform,
    model_id: &ModelId,
    score_threshold: f32,
    iou_threshold: f32,
) -> Result<Vec<DetectedFace>, InferenceError> {
    let mut scratch = BlazeFaceScratch::new();
    decode_and_nms_with_scratch(
        regressors,
        classificators,
        anchors,
        transform,
        model_id,
        score_threshold,
        iou_threshold,
        &mut scratch,
    )
}

/// Same as [`decode_and_nms`], reusing internal candidate buffers across calls.
///
/// # Errors
///
/// Returns [`InferenceErrorKind::RuntimeFailure`] if tensor lengths do not match 896 anchors or
/// [`InferenceErrorKind::InvalidInput`] if produced coordinates are invalid.
#[allow(clippy::too_many_arguments)]
pub fn decode_and_nms_with_scratch(
    regressors: &[f32],
    classificators: &[f32],
    anchors: &[Anchor],
    transform: &LetterboxTransform,
    model_id: &ModelId,
    score_threshold: f32,
    iou_threshold: f32,
    scratch: &mut BlazeFaceScratch,
) -> Result<Vec<DetectedFace>, InferenceError> {
    if anchors.len() != BLAZEFACE_NUM_ANCHORS
        || regressors.len() != BLAZEFACE_NUM_ANCHORS * 16
        || classificators.len() != BLAZEFACE_NUM_ANCHORS
    {
        return Err(InferenceError::new(
            InferenceErrorKind::RuntimeFailure,
            model_id.clone(),
            format!(
                "saídas BlazeFace com formato inesperado: reg={}, cls={}, anchors={}",
                regressors.len(),
                classificators.len(),
                anchors.len()
            ),
        ));
    }

    let input_size = u32_to_f32(BLAZEFACE_INPUT_SIZE);
    let (frame_w, frame_h) = transform.frame_dimensions();
    let max_w = u32_to_f32(frame_w);
    let max_h = u32_to_f32(frame_h);

    scratch.candidates.clear();

    for (idx, anchor) in anchors.iter().enumerate() {
        let raw_score = classificators
            .get(idx)
            .copied()
            .unwrap_or(f32::NEG_INFINITY);
        let score = sigmoid_clamped(raw_score);
        if score < score_threshold {
            continue;
        }

        let base = idx.saturating_mul(16);
        let reg = regressors.get(base..base + 16).ok_or_else(|| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                "fatia de regressors fora dos limites",
            )
        })?;

        let box_horiz_center =
            (reg.first().copied().unwrap_or(0.0) / input_size + anchor.x_center) * input_size;
        let box_vert_center =
            (reg.get(1).copied().unwrap_or(0.0) / input_size + anchor.y_center) * input_size;
        let width_t = reg.get(2).copied().unwrap_or(0.0);
        let height_t = reg.get(3).copied().unwrap_or(0.0);

        if !width_t.is_finite() || !height_t.is_finite() || width_t <= 0.0 || height_t <= 0.0 {
            continue;
        }

        let tl = transform.tensor_to_frame(
            box_horiz_center - width_t * 0.5,
            box_vert_center - height_t * 0.5,
        );
        let br = transform.tensor_to_frame(
            box_horiz_center + width_t * 0.5,
            box_vert_center + height_t * 0.5,
        );

        let x1 = tl.x.clamp(0.0, max_w);
        let y1 = tl.y.clamp(0.0, max_h);
        let x2 = br.x.clamp(0.0, max_w);
        let y2 = br.y.clamp(0.0, max_h);
        if x2 <= x1 || y2 <= y1 {
            continue;
        }

        let mut keypoints = [Point2f::new(0.0, 0.0); 6];
        for (k, kp_slot) in keypoints.iter_mut().enumerate() {
            let landmark_col = (reg.get(4 + k * 2).copied().unwrap_or(0.0) / input_size
                + anchor.x_center)
                * input_size;
            let landmark_row = (reg.get(4 + k * 2 + 1).copied().unwrap_or(0.0) / input_size
                + anchor.y_center)
                * input_size;
            *kp_slot = transform.tensor_to_frame(landmark_col, landmark_row);
        }

        scratch.candidates.push(RawCandidate {
            x1,
            y1,
            x2,
            y2,
            score,
            keypoints,
        });
    }

    weighted_nms(scratch, model_id, iou_threshold)
}

#[derive(Debug, Clone, Copy)]
struct RawCandidate {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    score: f32,
    keypoints: [Point2f; 6],
}

fn weighted_nms(
    scratch: &mut BlazeFaceScratch,
    model_id: &ModelId,
    iou_threshold: f32,
) -> Result<Vec<DetectedFace>, InferenceError> {
    scratch
        .candidates
        .sort_by(|a, b| b.score.total_cmp(&a.score));

    let origin = SignalOrigin::Model(model_id.clone());
    let mut kept = Vec::new();
    scratch.remaining.clear();
    scratch.remaining.extend(scratch.candidates.iter().copied());

    while let Some(best) = scratch.remaining.first().copied() {
        scratch.overlapping.clear();
        scratch.next_remaining.clear();

        for &cand in &scratch.remaining {
            if rect_iou(best, cand) > iou_threshold {
                scratch.overlapping.push(cand);
            } else {
                scratch.next_remaining.push(cand);
            }
        }
        core::mem::swap(&mut scratch.remaining, &mut scratch.next_remaining);

        let blended = blend_weighted(&scratch.overlapping);
        let bbox = BoundingBox::new(
            blended.x1,
            blended.y1,
            (blended.x2 - blended.x1).max(1e-3),
            (blended.y2 - blended.y1).max(1e-3),
        )
        .map_err(|e| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                format!("bounding box decodificada inválida: {}", e.message()),
            )
        })?;
        let confidence = Score::new(blended.score.clamp(0.0, 1.0)).map_err(|e| {
            InferenceError::new(
                InferenceErrorKind::RuntimeFailure,
                model_id.clone(),
                format!("score inválido após NMS: {}", e.message()),
            )
        })?;

        kept.push(DetectedFace {
            detection: FaceDetection::new(bbox, confidence, origin.clone()),
            keypoints: blended.keypoints,
        });
    }

    let _ = usize_to_f32(kept.len());
    Ok(kept)
}

fn blend_weighted(group: &[RawCandidate]) -> RawCandidate {
    let mut total_w = 0.0_f32;
    let mut x1 = 0.0_f32;
    let mut y1 = 0.0_f32;
    let mut x2 = 0.0_f32;
    let mut y2 = 0.0_f32;
    let mut kps = [Point2f::new(0.0, 0.0); 6];
    let mut best_score = 0.0_f32;

    for c in group {
        let w = c.score.max(1e-6);
        total_w += w;
        x1 += c.x1 * w;
        y1 += c.y1 * w;
        x2 += c.x2 * w;
        y2 += c.y2 * w;
        if c.score > best_score {
            best_score = c.score;
        }
        for (dst, src) in kps.iter_mut().zip(c.keypoints.iter()) {
            dst.x += src.x * w;
            dst.y += src.y * w;
        }
    }

    let inv = if total_w > 0.0 { 1.0 / total_w } else { 1.0 };
    for dst in &mut kps {
        dst.x *= inv;
        dst.y *= inv;
    }

    RawCandidate {
        x1: x1 * inv,
        y1: y1 * inv,
        x2: x2 * inv,
        y2: y2 * inv,
        score: best_score,
        keypoints: kps,
    }
}

fn rect_iou(a: RawCandidate, b: RawCandidate) -> f32 {
    let ix1 = a.x1.max(b.x1);
    let iy1 = a.y1.max(b.y1);
    let ix2 = a.x2.min(b.x2);
    let iy2 = a.y2.min(b.y2);
    let iw = (ix2 - ix1).max(0.0);
    let ih = (iy2 - iy1).max(0.0);
    let inter = iw * ih;
    let area_a = (a.x2 - a.x1).max(0.0) * (a.y2 - a.y1).max(0.0);
    let area_b = (b.x2 - b.x1).max(0.0) * (b.y2 - b.y1).max(0.0);
    let union = area_a + area_b - inter;
    if union <= 0.0 { 0.0 } else { inter / union }
}

/// Computes Intersection over Union (`IoU`) between two [`BoundingBox`] values.
#[must_use]
pub fn bbox_iou(a: BoundingBox, b: BoundingBox) -> f32 {
    let ca = RawCandidate {
        x1: a.x(),
        y1: a.y(),
        x2: a.x() + a.width(),
        y2: a.y() + a.height(),
        score: 1.0,
        keypoints: [Point2f::new(0.0, 0.0); 6],
    };
    let cb = RawCandidate {
        x1: b.x(),
        y1: b.y(),
        x2: b.x() + b.width(),
        y2: b.y() + b.height(),
        score: 1.0,
        keypoints: [Point2f::new(0.0, 0.0); 6],
    };
    rect_iou(ca, cb)
}

fn sigmoid_clamped(x: f32) -> f32 {
    let c = x.clamp(-80.0, 80.0);
    1.0 / (1.0 + (-c).exp())
}

#[cfg(test)]
mod tests {
    use vultus_core::model::ModelId;

    use super::{
        Anchor, BLAZEFACE_NUM_ANCHORS, DEFAULT_IOU_THRESHOLD, DEFAULT_SCORE_THRESHOLD,
        decode_and_nms, generate_short_range_anchors,
    };
    use crate::preprocess::LetterboxTransform;

    #[test]
    fn generates_expected_896_short_range_anchors() {
        let anchors = generate_short_range_anchors();
        assert_eq!(anchors.len(), BLAZEFACE_NUM_ANCHORS);
        let first = anchors.first().copied().unwrap();
        let last = anchors.last().copied().unwrap();
        assert!((first.x_center - 0.03125).abs() < 1e-6);
        assert!((first.y_center - 0.03125).abs() < 1e-6);
        assert!((last.x_center - 0.9375).abs() < 1e-6);
        assert!((last.y_center - 0.9375).abs() < 1e-6);
        // First 512 anchors belong to 16x16x2 (stride 8), next 384 to 8x8x6 (stride 16).
        let stride16_first = anchors.get(512).copied().unwrap();
        assert!((stride16_first.x_center - 0.0625).abs() < 1e-6);
        assert!((stride16_first.y_center - 0.0625).abs() < 1e-6);
    }

    #[test]
    fn weighted_nms_merges_overlapping_detections() {
        let model_id = ModelId::new("blazeface", "1.0.0").unwrap();
        let tf = LetterboxTransform::new(128, 128, 128, 128, &model_id).unwrap();
        let anchors = generate_short_range_anchors();

        let mut regressors = vec![0.0_f32; BLAZEFACE_NUM_ANCHORS * 16];
        let mut classificators = vec![-20.0_f32; BLAZEFACE_NUM_ANCHORS];

        // Put two overlapping boxes around anchor 0 (center ~4,4) and anchor 2 (center ~12,4)
        for &(idx, logit, dx) in &[(0_usize, 4.0_f32, 60.0_f32), (2_usize, 2.0_f32, 54.0_f32)] {
            let a: Anchor = anchors.get(idx).copied().unwrap();
            let cx_target = 64.0_f32;
            let cy_target = 64.0_f32;
            let base = idx * 16;
            *regressors.get_mut(base).unwrap() = cx_target - a.x_center * 128.0;
            *regressors.get_mut(base + 1).unwrap() = cy_target - a.y_center * 128.0;
            *regressors.get_mut(base + 2).unwrap() = dx;
            *regressors.get_mut(base + 3).unwrap() = 60.0;
            *classificators.get_mut(idx).unwrap() = logit;
        }

        let faces = decode_and_nms(
            &regressors,
            &classificators,
            &anchors,
            &tf,
            &model_id,
            DEFAULT_SCORE_THRESHOLD,
            DEFAULT_IOU_THRESHOLD,
        )
        .unwrap();
        assert_eq!(faces.len(), 1);
        let box0 = faces.first().unwrap().detection.bbox();
        // Weighted blend width must sit strictly between 54 and 60
        assert!(box0.width() > 54.0 && box0.width() < 60.0);
    }
}
