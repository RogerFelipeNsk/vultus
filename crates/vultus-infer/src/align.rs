//! Similarity alignment (Umeyama 2D) to `OpenCV` `SFace`/`ArcFace` `112x112` reference template.
//!
//! Reference destination landmarks (`112x112`) follow `OpenCV`'s `FaceRecognizerSF::alignCrop`
//! (`modules/objdetect/src/face_recognize.cpp`):
//! - Left eye (viewer's left, `BlazeFace` keypoint 0): `(38.2946, 51.6963)`
//! - Right eye (viewer's right, `BlazeFace` keypoint 1): `(73.5318, 51.5014)`
//! - Nose tip (`BlazeFace` keypoint 2): `(56.0252, 71.7366)`
//! - Mouth center (`BlazeFace` keypoint 3, midpoint of `OpenCV` mouth corners `(41.5493, 92.3655)` and
//!   `(70.7299, 92.2041)`): `(56.1396, 92.2848)`.

use vultus_core::frame::FrameRef;
use vultus_core::model::{InferenceError, InferenceErrorKind, ModelId};

use crate::preprocess::{ChannelOrder, Normalization, Point2f, format_channels, usize_to_f32};
use crate::yuv::{OrientationTransform, PlaneAccessor};

/// `SFace` aligned input size (`112x112`).
pub const SFACE_INPUT_SIZE: u32 = 112;

/// Canonical 4-point destination coordinates on the `112x112` `SFace` canvas.
pub const SFACE_TEMPLATE_112: [Point2f; 4] = [
    Point2f::new(38.2946, 51.6963),
    Point2f::new(73.5318, 51.5014),
    Point2f::new(56.0252, 71.7366),
    Point2f::new(56.1396, 92.2848),
];

/// 2D similarity transformation `[s*R | t]` mapping source image pixels to `112x112` aligned canvas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimilarityTransform {
    /// Row-major `2x3` affine matrix `[[a, b, tx], [c, d, ty]]`.
    pub matrix: [[f32; 3]; 2],
}

impl SimilarityTransform {
    /// Applies the forward transform to a source [`Point2f`].
    #[must_use]
    pub fn apply(&self, p: Point2f) -> Point2f {
        let m = self.matrix;
        Point2f::new(
            m[0][0] * p.x + m[0][1] * p.y + m[0][2],
            m[1][0] * p.x + m[1][1] * p.y + m[1][2],
        )
    }

    /// Computes the inverse affine transform (destination -> source) for backward warping.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceErrorKind::InvalidInput`] if the linear part is singular.
    pub fn inverse(&self, model_id: &ModelId) -> Result<[[f64; 3]; 2], InferenceError> {
        let a = f64::from(self.matrix[0][0]);
        let b = f64::from(self.matrix[0][1]);
        let tx = f64::from(self.matrix[0][2]);
        let c = f64::from(self.matrix[1][0]);
        let d = f64::from(self.matrix[1][1]);
        let ty = f64::from(self.matrix[1][2]);

        let det = a * d - b * c;
        if !det.is_finite() || det.abs() < 1e-12 {
            return Err(InferenceError::new(
                InferenceErrorKind::InvalidInput,
                model_id.clone(),
                "matriz de transformação de similaridade singular",
            ));
        }

        let inv_det = 1.0 / det;
        let ia = d * inv_det;
        let ib = -b * inv_det;
        let ic = -c * inv_det;
        let id = a * inv_det;
        let itx = -(ia * tx + ib * ty);
        let ity = -(ic * tx + id * ty);

        Ok([[ia, ib, itx], [ic, id, ity]])
    }
}

/// Estimates the optimal 2D similarity transform (`src -> dst`) via Umeyama's closed-form SVD method.
///
/// # Errors
///
/// Returns [`InferenceErrorKind::InvalidInput`] if slices differ in length, have fewer than 2 points,
/// contain non-finite coordinates, or collapse to zero variance.
pub fn estimate_similarity_umeyama(
    src: &[Point2f],
    dst: &[Point2f],
    model_id: &ModelId,
) -> Result<SimilarityTransform, InferenceError> {
    if src.len() != dst.len() || src.len() < 2 {
        return Err(InferenceError::new(
            InferenceErrorKind::InvalidInput,
            model_id.clone(),
            "Umeyama requer >= 2 pares de pontos de mesmo tamanho",
        ));
    }

    let n = usize_to_f64(src.len());
    let (mut sum_src_x, mut sum_src_y, mut sum_dst_x, mut sum_dst_y) =
        (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
    for (s, d) in src.iter().zip(dst.iter()) {
        if !s.x.is_finite() || !s.y.is_finite() || !d.x.is_finite() || !d.y.is_finite() {
            return Err(InferenceError::new(
                InferenceErrorKind::InvalidInput,
                model_id.clone(),
                "coordenadas de alinhamento devem ser finitas",
            ));
        }
        sum_src_x += f64::from(s.x);
        sum_src_y += f64::from(s.y);
        sum_dst_x += f64::from(d.x);
        sum_dst_y += f64::from(d.y);
    }

    let mean_src_x = sum_src_x / n;
    let mean_src_y = sum_src_y / n;
    let mean_dst_x = sum_dst_x / n;
    let mean_dst_y = sum_dst_y / n;

    // Covariance cov = (1/n) * sum(dst_c * src_c^T), src_var = (1/n) * sum(||src_c||^2).
    let mut src_var = 0.0_f64;
    let mut c00 = 0.0_f64;
    let mut c01 = 0.0_f64;
    let mut c10 = 0.0_f64;
    let mut c11 = 0.0_f64;

    for (s, d) in src.iter().zip(dst.iter()) {
        let scx = f64::from(s.x) - mean_src_x;
        let scy = f64::from(s.y) - mean_src_y;
        let dcx = f64::from(d.x) - mean_dst_x;
        let dcy = f64::from(d.y) - mean_dst_y;
        src_var += scx * scx + scy * scy;
        c00 += dcx * scx;
        c01 += dcx * scy;
        c10 += dcy * scx;
        c11 += dcy * scy;
    }

    src_var /= n;
    if !src_var.is_finite() || src_var < 1e-12 {
        return Err(InferenceError::new(
            InferenceErrorKind::InvalidInput,
            model_id.clone(),
            "variância nula nos pontos de origem para Umeyama",
        ));
    }

    c00 /= n;
    c01 /= n;
    c10 /= n;
    c11 /= n;

    let (u, s_vals, vt) = svd_2x2([[c00, c01], [c10, c11]]);
    let det_u = u[0][0] * u[1][1] - u[0][1] * u[1][0];
    let det_vt = vt[0][0] * vt[1][1] - vt[0][1] * vt[1][0];
    let d1 = if det_u * det_vt < 0.0 {
        -1.0_f64
    } else {
        1.0_f64
    };

    // R = U * diag(1, d1) * Vt
    let r00 = u[0][0] * vt[0][0] + d1 * u[0][1] * vt[1][0];
    let r01 = u[0][0] * vt[0][1] + d1 * u[0][1] * vt[1][1];
    let r10 = u[1][0] * vt[0][0] + d1 * u[1][1] * vt[1][0];
    let r11 = u[1][0] * vt[0][1] + d1 * u[1][1] * vt[1][1];

    let scale = (s_vals[0] + d1 * s_vals[1]) / src_var;
    let m00 = scale * r00;
    let m01 = scale * r01;
    let m10 = scale * r10;
    let m11 = scale * r11;
    let tx = mean_dst_x - (m00 * mean_src_x + m01 * mean_src_y);
    let ty = mean_dst_y - (m10 * mean_src_x + m11 * mean_src_y);

    Ok(SimilarityTransform {
        matrix: [
            [f64_to_f32(m00), f64_to_f32(m01), f64_to_f32(tx)],
            [f64_to_f32(m10), f64_to_f32(m11), f64_to_f32(ty)],
        ],
    })
}

/// Aligns `frame` to `112x112` using `BlazeFace`'s first 4 keypoints (`right_eye, left_eye, nose, mouth`),
/// returning BGR NCHW `[1, 3, 112, 112]` in `[0.0, 255.0]` ready for `SFace`.
///
/// # Errors
///
/// Returns [`InferenceErrorKind::InvalidInput`] if `frame` format/rotation is unsupported or
/// keypoints are degenerate.
pub fn align_face_112x112(
    frame: &FrameRef<'_>,
    keypoints: &[Point2f; 6],
    model_id: &ModelId,
) -> Result<Vec<f32>, InferenceError> {
    align_face_112x112_with_order(frame, keypoints, ChannelOrder::Bgr, model_id)
}

/// Aligns `frame` to `112x112` with an explicit [`ChannelOrder`] (allows negative tests to inject RGB
/// instead of BGR) into a caller-provided reusable buffer (zero allocations in steady state).
///
/// Supports `Rgb8`, `Bgra8`, `Nv21`, `Nv12`, `I420`, and `Yuv420888` across all 8 orientations,
/// reading `keypoints` in upright real-scene coordinates and sampling directly from the sensor planes.
///
/// # Errors
///
/// Returns [`InferenceErrorKind::InvalidInput`] if `frame` layout is unsupported or keypoints are degenerate.
pub fn align_face_112x112_into(
    frame: &FrameRef<'_>,
    keypoints: &[Point2f; 6],
    channel_order: ChannelOrder,
    model_id: &ModelId,
    out_nchw: &mut Vec<f32>,
) -> Result<(), InferenceError> {
    align_face_112x112_normalized_into(
        frame,
        keypoints,
        channel_order,
        Normalization::RawZeroTo255,
        model_id,
        out_nchw,
    )
}

/// Aligns `frame` to `112x112` with explicit [`ChannelOrder`] and [`Normalization`] into a
/// caller-provided reusable buffer (zero allocations in steady state).
///
/// Supports `Rgb8`, `Bgra8`, `Nv21`, `Nv12`, `I420`, and `Yuv420888` across all 8 orientations,
/// reading `keypoints` in upright real-scene coordinates and sampling directly from the sensor planes.
///
/// # Errors
///
/// Returns [`InferenceErrorKind::InvalidInput`] if `frame` layout is unsupported or keypoints are degenerate.
pub fn align_face_112x112_normalized_into(
    frame: &FrameRef<'_>,
    keypoints: &[Point2f; 6],
    channel_order: ChannelOrder,
    norm: Normalization,
    model_id: &ModelId,
    out_nchw: &mut Vec<f32>,
) -> Result<(), InferenceError> {
    let orient = OrientationTransform::from_frame(frame, model_id)?;
    let accessor = PlaneAccessor::from_frame(frame, model_id)?;
    let src_4 = [keypoints[0], keypoints[1], keypoints[2], keypoints[3]];
    let tf = estimate_similarity_umeyama(&src_4, &SFACE_TEMPLATE_112, model_id)?;
    let inv_upright = tf.inverse(model_id)?;
    let inv = orient.compose_affine_to_sensor(inv_upright);

    let size = usize::try_from(SFACE_INPUT_SIZE).unwrap_or(112);
    let plane_len = size.saturating_mul(size);
    let total_len = plane_len.saturating_mul(3);
    out_nchw.resize(total_len, 0.0_f32);

    let (sw, sh) = orient.sensor_dimensions();
    let max_col = usize::try_from(sw - 1).unwrap_or(0);
    let max_row = usize::try_from(sh - 1).unwrap_or(0);
    let bound_x = f64::from(sw - 1);
    let bound_y = f64::from(sh - 1);

    let (ch_p0, ch_p1) = out_nchw.split_at_mut(plane_len);
    let (ch_p1, ch_p2) = ch_p1.split_at_mut(plane_len);

    for dy in 0..size {
        let dy_f = f64::from(usize_to_f32(dy));
        let row_off = dy.saturating_mul(size);
        let base_col = inv[0][1] * dy_f + inv[0][2];
        let base_row = inv[1][1] * dy_f + inv[1][2];

        for dx in 0..size {
            let dst_x = f64::from(usize_to_f32(dx));
            let sx = base_col + inv[0][0] * dst_x;
            let sy = base_row + inv[1][0] * dst_x;

            let rgb = if !sx.is_finite()
                || !sy.is_finite()
                || sx < 0.0
                || sy < 0.0
                || sx > bound_x
                || sy > bound_y
            {
                [0.0_f32, 0.0_f32, 0.0_f32]
            } else {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let x0 = (sx.floor() as usize).min(max_col);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let y0 = (sy.floor() as usize).min(max_row);
                let x1 = (x0 + 1).min(max_col);
                let y1 = (y0 + 1).min(max_row);
                let fx = f64_to_f32(sx) - usize_to_f32(x0);
                let fy = f64_to_f32(sy) - usize_to_f32(y0);
                let w00 = (1.0 - fx) * (1.0 - fy);
                let w10 = fx * (1.0 - fy);
                let w01 = (1.0 - fx) * fy;
                let w11 = fx * fy;

                let p00 = accessor.read_sensor_rgb_f32(x0, y0);
                let p10 = accessor.read_sensor_rgb_f32(x1, y0);
                let p01 = accessor.read_sensor_rgb_f32(x0, y1);
                let p11 = accessor.read_sensor_rgb_f32(x1, y1);
                [
                    w00 * p00[0] + w10 * p10[0] + w01 * p01[0] + w11 * p11[0],
                    w00 * p00[1] + w10 * p10[1] + w01 * p01[1] + w11 * p11[1],
                    w00 * p00[2] + w10 * p10[2] + w01 * p01[2] + w11 * p11[2],
                ]
            };

            let pix = row_off.saturating_add(dx);
            let ch = format_channels(rgb, channel_order, norm);
            if let Some(d0) = ch_p0.get_mut(pix) {
                *d0 = ch[0];
            }
            if let Some(d1) = ch_p1.get_mut(pix) {
                *d1 = ch[1];
            }
            if let Some(d2) = ch_p2.get_mut(pix) {
                *d2 = ch[2];
            }
        }
    }

    Ok(())
}

/// Aligns `frame` to `112x112` with an explicit [`ChannelOrder`] and [`Normalization`].
///
/// # Errors
///
/// Returns [`InferenceErrorKind::InvalidInput`] if `frame` format/rotation is unsupported or
/// keypoints are degenerate.
pub fn align_face_112x112_normalized(
    frame: &FrameRef<'_>,
    keypoints: &[Point2f; 6],
    channel_order: ChannelOrder,
    norm: Normalization,
    model_id: &ModelId,
) -> Result<Vec<f32>, InferenceError> {
    let mut out = Vec::new();
    align_face_112x112_normalized_into(frame, keypoints, channel_order, norm, model_id, &mut out)?;
    Ok(out)
}

/// Aligns `frame` to `112x112` with an explicit [`ChannelOrder`] (allows negative tests to inject RGB
/// instead of BGR).
///
/// # Errors
///
/// Returns [`InferenceErrorKind::InvalidInput`] if `frame` format/rotation is unsupported or
/// keypoints are degenerate.
pub fn align_face_112x112_with_order(
    frame: &FrameRef<'_>,
    keypoints: &[Point2f; 6],
    channel_order: ChannelOrder,
    model_id: &ModelId,
) -> Result<Vec<f32>, InferenceError> {
    let mut out = Vec::new();
    align_face_112x112_into(frame, keypoints, channel_order, model_id, &mut out)?;
    Ok(out)
}

/// Closed-form 2x2 SVD returning `(U, [s0, s1], Vt)` with `s0 >= s1 >= 0`.
fn svd_2x2(mat: [[f64; 2]; 2]) -> ([[f64; 2]; 2], [f64; 2], [[f64; 2]; 2]) {
    // Symmetric matrix M^T * M = [[gram00, gram01], [gram01, gram11]]
    let gram00 = mat[0][0] * mat[0][0] + mat[1][0] * mat[1][0];
    let gram01 = mat[0][0] * mat[0][1] + mat[1][0] * mat[1][1];
    let gram11 = mat[0][1] * mat[0][1] + mat[1][1] * mat[1][1];

    let theta = if gram01.abs() < 1e-18 && (gram00 - gram11).abs() < 1e-18 {
        0.0
    } else {
        0.5 * (2.0 * gram01).atan2(gram00 - gram11)
    };
    let (sin_t, cos_t) = theta.sin_cos();
    let v = [[cos_t, -sin_t], [sin_t, cos_t]];

    // B = M * V
    let b00 = mat[0][0] * v[0][0] + mat[0][1] * v[1][0];
    let b10 = mat[1][0] * v[0][0] + mat[1][1] * v[1][0];
    let b01 = mat[0][0] * v[0][1] + mat[0][1] * v[1][1];
    let b11 = mat[1][0] * v[0][1] + mat[1][1] * v[1][1];

    let mut s0 = (b00 * b00 + b10 * b10).sqrt();
    let mut s1 = (b01 * b01 + b11 * b11).sqrt();

    let mut u = if s0 >= s1 {
        let u0 = if s0 > 1e-15 {
            [b00 / s0, b10 / s0]
        } else {
            [1.0, 0.0]
        };
        let u1 = if s1 > 1e-15 {
            [b01 / s1, b11 / s1]
        } else {
            [-u0[1], u0[0]]
        };
        (
            [[u0[0], u1[0]], [u0[1], u1[1]]],
            [s0, s1],
            [[v[0][0], v[1][0]], [v[0][1], v[1][1]]],
        )
    } else {
        core::mem::swap(&mut s0, &mut s1);
        let u0 = if s0 > 1e-15 {
            [b01 / s0, b11 / s0]
        } else {
            [1.0, 0.0]
        };
        let u1 = if s1 > 1e-15 {
            [b00 / s1, b10 / s1]
        } else {
            [-u0[1], u0[0]]
        };
        (
            [[u0[0], u1[0]], [u0[1], u1[1]]],
            [s0, s1],
            [[v[0][1], v[1][1]], [v[0][0], v[1][0]]],
        )
    };

    // Ensure orthogonality if second singular value is near zero.
    if u.1[1] <= 1e-15 {
        u.0[0][1] = -u.0[1][0];
        u.0[1][1] = u.0[0][0];
    }

    u
}

#[allow(clippy::cast_precision_loss)]
fn usize_to_f64(v: usize) -> f64 {
    v as f64
}

#[allow(clippy::cast_possible_truncation)]
fn f64_to_f32(v: f64) -> f32 {
    v as f32
}

#[cfg(test)]
mod tests {
    use vultus_core::model::ModelId;

    use super::{SFACE_TEMPLATE_112, estimate_similarity_umeyama};
    use crate::preprocess::Point2f;

    #[test]
    fn umeyama_recovers_known_similarity_transform() {
        let model_id = ModelId::new("sface", "1.0.0").unwrap();
        let angle = 0.35_f32;
        let scale = 2.25_f32;
        let tx = 41.5_f32;
        let ty = -18.0_f32;
        let (sin_a, cos_a) = angle.sin_cos();

        let src = SFACE_TEMPLATE_112;
        let mut dst = [Point2f::new(0.0, 0.0); 4];
        for (slot, p) in dst.iter_mut().zip(src.iter()) {
            *slot = Point2f::new(
                scale * (cos_a * p.x - sin_a * p.y) + tx,
                scale * (sin_a * p.x + cos_a * p.y) + ty,
            );
        }

        let tf = estimate_similarity_umeyama(&src, &dst, &model_id).unwrap();
        for (s, expected) in src.iter().zip(dst.iter()) {
            let mapped = tf.apply(*s);
            assert!((mapped.x - expected.x).abs() < 1e-3);
            assert!((mapped.y - expected.y).abs() < 1e-3);
        }

        let inv = tf.inverse(&model_id).unwrap();
        for (s, d) in src.iter().zip(dst.iter()) {
            let rx = inv[0][0] * f64::from(d.x) + inv[0][1] * f64::from(d.y) + inv[0][2];
            let ry = inv[1][0] * f64::from(d.x) + inv[1][1] * f64::from(d.y) + inv[1][2];
            assert!((rx - f64::from(s.x)).abs() < 1e-3);
            assert!((ry - f64::from(s.y)).abs() < 1e-3);
        }
    }

    #[test]
    fn normalized_alignment_maps_rgb_into_minus_one_to_one_nchw() {
        use super::align_face_112x112_normalized;
        use crate::preprocess::{ChannelOrder, Normalization};
        use vultus_core::frame::{FrameRef, PixelFormat, Rotation};

        let model_id = ModelId::new("ediffiqa-tiny-2024jun", "jun2024").unwrap();
        let mut rgb = Vec::with_capacity(112 * 112 * 3);
        for _ in 0..(112 * 112) {
            rgb.extend_from_slice(&[255_u8, 0_u8, 127_u8]);
        }
        let frame = FrameRef::from_contiguous(112, 112, PixelFormat::Rgb8, &rgb, Rotation::Deg0, 1)
            .unwrap();
        let kps = [
            SFACE_TEMPLATE_112[0],
            SFACE_TEMPLATE_112[1],
            SFACE_TEMPLATE_112[2],
            SFACE_TEMPLATE_112[3],
            Point2f::new(20.0, 60.0),
            Point2f::new(92.0, 60.0),
        ];

        let out = align_face_112x112_normalized(
            &frame,
            &kps,
            ChannelOrder::Rgb,
            Normalization::MinusOneToOne,
            &model_id,
        )
        .unwrap();
        assert_eq!(out.len(), 3 * 112 * 112);
        let plane = 112 * 112;
        let center = 56 * 112 + 56;
        assert!((out.get(center).copied().unwrap() - 1.0).abs() < 1e-4);
        assert!((out.get(plane + center).copied().unwrap() + 1.0).abs() < 1e-4);
        assert!(
            (out.get(2 * plane + center).copied().unwrap() - ((127.0 - 127.5) / 127.5)).abs()
                < 1e-3
        );
    }
}
