//! Cross-runtime consistency checks and 1:1 sanity evaluation (`vultus_core::template::compare`).

use std::collections::BTreeMap;

use vultus_core::model::BoundingBox;
use vultus_core::template::{Template, compare};

use crate::blazeface::{DetectedFace, bbox_iou};
use crate::preprocess::Point2f;

/// Minimum required `IoU` between bounding boxes produced by two runtimes on the same image.
pub const MIN_CROSS_RUNTIME_IOU: f32 = 0.95;
/// Maximum allowed Euclidean distance (in original frame pixels) between corresponding keypoints.
pub const MAX_KEYPOINT_DIST_PX: f32 = 2.0;
/// Minimum required cosine similarity between embeddings produced by two runtimes on the same image.
pub const MIN_EMBEDDING_COSINE: f32 = 0.999;

/// Per-identity summary of the 1:1 sanity matrix check.
#[derive(Debug, Clone, PartialEq)]
pub struct IdentitySanitySummary {
    /// Identity identifier (e.g. `"id01"`).
    pub identity: String,
    /// Cosine similarity between the two genuine sessions of this identity.
    pub genuine_similarity: f32,
    /// Maximum cosine similarity against any impostor image.
    pub max_impostor_similarity: f32,
    /// Margin `genuine_similarity - max_impostor_similarity`.
    pub margin: f32,
    /// Whether `genuine_similarity > max_impostor_similarity`.
    pub passed: bool,
}

/// Complete 1:1 similarity matrix and per-identity sanity verdicts.
#[derive(Debug, Clone, PartialEq)]
pub struct SanityReport {
    /// Ordered fixture names corresponding to matrix rows/columns.
    pub fixture_names: Vec<String>,
    /// Row-major `N x N` cosine similarity matrix computed via [`vultus_core::template::compare`].
    pub matrix: Vec<Vec<f32>>,
    /// Per-identity summaries for every identity having `>= 2` samples.
    pub identities: Vec<IdentitySanitySummary>,
}

/// Verifies that `faces` contains exactly one face and all 6 keypoints lie inside its bounding box.
///
/// # Errors
///
/// Returns an explanatory error string if face count != 1 or any keypoint lies outside the box.
pub fn check_single_face_with_keypoints_inside<'a>(
    fixture_name: &str,
    faces: &'a [DetectedFace],
) -> Result<&'a DetectedFace, String> {
    if faces.len() != 1 {
        return Err(format!(
            "fixture `{fixture_name}`: esperado exatamente 1 rosto, detectado {}",
            faces.len()
        ));
    }
    let face = faces
        .first()
        .ok_or_else(|| format!("fixture `{fixture_name}`: lista vazia"))?;
    let b = face.detection.bbox();
    let x1 = b.x();
    let y1 = b.y();
    let x2 = x1 + b.width();
    let y2 = y1 + b.height();

    for (k_idx, kp) in face.keypoints.iter().enumerate() {
        if kp.x < x1 || kp.x > x2 || kp.y < y1 || kp.y > y2 {
            return Err(format!(
                "fixture `{fixture_name}`: keypoint #{k_idx} ({:.2}, {:.2}) fora da caixa [{x1:.2}, {y1:.2}, {x2:.2}, {y2:.2}]",
                kp.x, kp.y
            ));
        }
    }
    Ok(face)
}

/// Verifies that the `IoU` between `a` and `b` is at least `min_iou`.
///
/// # Errors
///
/// Returns an explanatory error string if `iou < min_iou`.
pub fn check_bbox_iou(
    fixture_name: &str,
    a: BoundingBox,
    b: BoundingBox,
    min_iou: f32,
) -> Result<f32, String> {
    let iou = bbox_iou(a, b);
    if !iou.is_finite() || iou < min_iou {
        return Err(format!(
            "fixture `{fixture_name}`: IoU entre runtimes ({iou:.6}) < mínimo ({min_iou:.4})"
        ));
    }
    Ok(iou)
}

/// Verifies that every pair of corresponding keypoints is within `max_dist_px` Euclidean pixels.
///
/// # Errors
///
/// Returns an explanatory error string if any keypoint distance exceeds `max_dist_px`.
pub fn check_keypoints_distance(
    fixture_name: &str,
    a: &[Point2f; 6],
    b: &[Point2f; 6],
    max_dist_px: f32,
) -> Result<f32, String> {
    let mut max_d = 0.0_f32;
    for (idx, (pa, pb)) in a.iter().zip(b.iter()).enumerate() {
        let dx = pa.x - pb.x;
        let dy = pa.y - pb.y;
        let d = dx.hypot(dy);
        if !d.is_finite() || d > max_dist_px {
            return Err(format!(
                "fixture `{fixture_name}`: distância do keypoint #{idx} ({d:.3} px) > limite ({max_dist_px:.3} px)"
            ));
        }
        if d > max_d {
            max_d = d;
        }
    }
    Ok(max_d)
}

/// Verifies cosine similarity between two embeddings is at least `min_cosine`.
///
/// # Errors
///
/// Returns an explanatory error string if dimensions differ, norm is zero, or cosine `< min_cosine`.
pub fn check_embedding_cosine(
    fixture_name: &str,
    a: &[f32],
    b: &[f32],
    min_cosine: f32,
) -> Result<f32, String> {
    let cos = cosine_similarity(a, b)?;
    if !cos.is_finite() || cos < min_cosine {
        return Err(format!(
            "fixture `{fixture_name}`: cosseno entre embeddings ({cos:.6}) < mínimo ({min_cosine:.6})"
        ));
    }
    Ok(cos)
}

/// Computes raw cosine similarity between two non-zero slices.
///
/// # Errors
///
/// Returns an error if slices are empty, differ in length, contain non-finite values, or have zero norm.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> Result<f32, String> {
    if a.is_empty() || a.len() != b.len() {
        return Err(format!(
            "dimensões incompatíveis para cosseno: {} vs {}",
            a.len(),
            b.len()
        ));
    }
    let mut dot = 0.0_f64;
    let mut na = 0.0_f64;
    let mut nb = 0.0_f64;
    for (&x, &y) in a.iter().zip(b.iter()) {
        if !x.is_finite() || !y.is_finite() {
            return Err("embedding contém NaN ou infinito".to_owned());
        }
        let xf = f64::from(x);
        let yf = f64::from(y);
        dot += xf * yf;
        na += xf * xf;
        nb += yf * yf;
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom <= 0.0 || !denom.is_finite() {
        return Err("embedding com norma nula".to_owned());
    }
    #[allow(clippy::cast_possible_truncation)]
    Ok((dot / denom).clamp(-1.0, 1.0) as f32)
}

/// Computes the `N x N` similarity matrix using [`vultus_core::template::compare`] and verifies that
/// every genuine pair strictly exceeds all impostor comparisons of that identity.
///
/// # Errors
///
/// Returns an error if `compare` fails or any identity fails `genuine > max_impostor`.
pub fn check_1to1_sanity(items: &[(&str, &str, &Template)]) -> Result<SanityReport, String> {
    let n = items.len();
    let mut matrix = vec![vec![0.0_f32; n]; n];
    let mut by_identity: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut fixture_names = Vec::with_capacity(n);

    for (i, (fname, ident, tpl_i)) in items.iter().enumerate() {
        fixture_names.push((*fname).to_owned());
        by_identity.entry(*ident).or_default().push(i);
        for (j, (_, _, tpl_j)) in items.iter().enumerate() {
            let sim =
                compare(tpl_i, tpl_j).map_err(|e| format!("compare({fname}, {j}) falhou: {e}"))?;
            if let Some(row) = matrix.get_mut(i)
                && let Some(cell) = row.get_mut(j)
            {
                *cell = sim.value();
            }
        }
    }

    let mut identities = Vec::new();
    let mut failures = Vec::new();

    for (ident, indices) in by_identity {
        if indices.len() < 2 {
            continue;
        }
        let mut min_genuine = f32::INFINITY;
        for (a_pos, &idx_a) in indices.iter().enumerate() {
            for &idx_b in indices.iter().skip(a_pos + 1) {
                let s = matrix
                    .get(idx_a)
                    .and_then(|r| r.get(idx_b))
                    .copied()
                    .unwrap_or(0.0);
                if s < min_genuine {
                    min_genuine = s;
                }
            }
        }

        let mut max_impostor = f32::NEG_INFINITY;
        for &idx_a in &indices {
            for (idx_other, (_, other_ident, _)) in items.iter().enumerate() {
                if *other_ident == ident {
                    continue;
                }
                let s = matrix
                    .get(idx_a)
                    .and_then(|r| r.get(idx_other))
                    .copied()
                    .unwrap_or(0.0);
                if s > max_impostor {
                    max_impostor = s;
                }
            }
        }

        let passed = min_genuine > max_impostor;
        if !passed {
            failures.push(format!(
                "identidade `{ident}`: genuíno ({min_genuine:.4}) <= maior impostor ({max_impostor:.4})"
            ));
        }

        identities.push(IdentitySanitySummary {
            identity: ident.to_owned(),
            genuine_similarity: min_genuine,
            max_impostor_similarity: max_impostor,
            margin: min_genuine - max_impostor,
            passed,
        });
    }

    if !failures.is_empty() {
        return Err(format!("falha na sanidade 1:1: {}", failures.join("; ")));
    }

    Ok(SanityReport {
        fixture_names,
        matrix,
        identities,
    })
}

#[cfg(test)]
mod tests {
    use vultus_core::frame::{FrameRef, PixelFormat, Rotation};
    use vultus_core::model::{BoundingBox, FaceDetection, ModelId};
    use vultus_core::signals::{QualityAssessment, QualityGate, Score, SignalOrigin};
    use vultus_core::template::{AcceptedCapture, Template};

    use super::{
        MAX_KEYPOINT_DIST_PX, MIN_CROSS_RUNTIME_IOU, MIN_EMBEDDING_COSINE, check_1to1_sanity,
        check_bbox_iou, check_embedding_cosine, check_keypoints_distance,
        check_single_face_with_keypoints_inside,
    };
    use crate::blazeface::DetectedFace;
    use crate::preprocess::Point2f;

    #[test]
    fn negative_consistency_checks_reject_injected_faults() {
        let model_id = ModelId::new("test", "1.0.0").unwrap();
        let origin = SignalOrigin::Model(model_id.clone());
        let bbox = BoundingBox::new(10.0, 10.0, 100.0, 100.0).unwrap();
        let kps = [
            Point2f::new(30.0, 40.0),
            Point2f::new(70.0, 40.0),
            Point2f::new(50.0, 60.0),
            Point2f::new(50.0, 80.0),
            Point2f::new(20.0, 55.0),
            Point2f::new(80.0, 55.0),
        ];

        // 1. Keypoint outside bounding box fails check_single_face_with_keypoints_inside
        let mut bad_kps = kps;
        bad_kps[0].x = 5.0;
        let bad_face = DetectedFace {
            detection: FaceDetection::new(bbox, Score::new(0.9).unwrap(), origin),
            keypoints: bad_kps,
        };
        assert!(check_single_face_with_keypoints_inside("neg", &[bad_face]).is_err());

        // 2. Shifted bbox (20%) fails check_bbox_iou (>= 0.95)
        let shifted = BoundingBox::new(30.0, 30.0, 100.0, 100.0).unwrap();
        assert!(check_bbox_iou("neg", bbox, shifted, MIN_CROSS_RUNTIME_IOU).is_err());

        // 3. 3.0 px keypoint shift fails check_keypoints_distance (<= 2.0 px)
        let mut shifted_kps = kps;
        shifted_kps[2].x += 3.0;
        assert!(check_keypoints_distance("neg", &kps, &shifted_kps, MAX_KEYPOINT_DIST_PX).is_err());

        // 4. Channel/dimension mismatch fails check_embedding_cosine (>= 0.999)
        let e1 = vec![1.0_f32, 0.2, -0.3, 0.4];
        let e2 = vec![-0.3_f32, 0.2, 1.0, 0.4];
        assert!(check_embedding_cosine("neg", &e1, &e2, MIN_EMBEDDING_COSINE).is_err());

        // 5. Inverted 1:1 similarity fails check_1to1_sanity
        let buf = [0_u8; 4 * 4 * 3];
        let frame =
            FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &buf, Rotation::Deg0, 1).unwrap();
        let gate = QualityGate::new(Score::new(0.5).unwrap());
        let cap = AcceptedCapture::try_new(
            QualityAssessment::new(Score::new(0.9).unwrap(), vec![], SignalOrigin::Heuristic),
            &frame,
            &gate,
        )
        .unwrap();
        let t_a1 = Template::from_accepted_capture(&cap, model_id.clone(), vec![1.0, 0.0]).unwrap();
        let t_a2 = Template::from_accepted_capture(&cap, model_id.clone(), vec![0.0, 1.0]).unwrap();
        let t_imp = Template::from_accepted_capture(&cap, model_id, vec![0.9, 0.4]).unwrap();
        assert!(
            check_1to1_sanity(&[
                ("a1", "id01", &t_a1),
                ("a2", "id01", &t_a2),
                ("imp", "id02", &t_imp)
            ])
            .is_err()
        );
    }
}
