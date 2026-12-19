//! Shared runtime-independent image preprocessing (letterbox, bilinear/area resize,
//! orientation normalization, channel order, and tensor normalization) for all supported
//! [`FrameRef`] pixel formats (`REQ-MOD-001`, `REQ-CAP-002`).

use vultus_core::frame::FrameRef;
use vultus_core::model::{BoundingBox, InferenceError, InferenceErrorKind, ModelId};

use crate::yuv::{OrientationTransform, PlaneAccessor};

/// 2D point in pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point2f {
    /// Horizontal X coordinate in pixels.
    pub x: f32,
    /// Vertical Y coordinate in pixels.
    pub y: f32,
}

impl Point2f {
    /// Creates a new [`Point2f`].
    #[must_use]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// Output channel order expected by an inference model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelOrder {
    /// Red, Green, Blue (e.g. `BlazeFace`).
    Rgb,
    /// Blue, Green, Red (e.g. `OpenCV` `SFace`).
    Bgr,
}

/// Input value normalization applied to `[0, 255]` pixel channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Normalization {
    /// Maps `[0, 255]` to `[-1.0, 1.0]` via `(v - 127.5) / 127.5`.
    MinusOneToOne,
    /// Keeps raw float `[0.0, 255.0]` (used by `SFace` whose ONNX graph normalizes internally).
    RawZeroTo255,
}

/// Aspect-preserving letterbox mapping between original [`FrameRef`] coordinates and a square
/// or rectangular target tensor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LetterboxTransform {
    frame_width: u32,
    frame_height: u32,
    target_width: u32,
    target_height: u32,
    scale_x: f32,
    scale_y: f32,
    pad_x: f32,
    pad_y: f32,
    resized_width: u32,
    resized_height: u32,
}

impl LetterboxTransform {
    /// Computes the aspect-preserving letterbox geometry from `frame_width × frame_height` into
    /// `target_width × target_height`.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceErrorKind::InvalidInput`] if any dimension is zero.
    pub fn new(
        frame_width: u32,
        frame_height: u32,
        target_width: u32,
        target_height: u32,
        model_id: &ModelId,
    ) -> Result<Self, InferenceError> {
        if frame_width == 0 || frame_height == 0 || target_width == 0 || target_height == 0 {
            return Err(InferenceError::new(
                InferenceErrorKind::InvalidInput,
                model_id.clone(),
                "dimensões de frame e tensor devem ser maiores que zero",
            ));
        }
        let fw = u32_to_f32(frame_width);
        let fh = u32_to_f32(frame_height);
        let tw = u32_to_f32(target_width);
        let th = u32_to_f32(target_height);

        let scale = (tw / fw).min(th / fh);
        let rw = round_pos_u32((fw * scale).max(1.0)).min(target_width);
        let rh = round_pos_u32((fh * scale).max(1.0)).min(target_height);

        let pad_x = u32_to_f32(target_width - rw) * 0.5;
        let pad_y = u32_to_f32(target_height - rh) * 0.5;
        let scale_x = u32_to_f32(rw) / fw;
        let scale_y = u32_to_f32(rh) / fh;

        Ok(Self {
            frame_width,
            frame_height,
            target_width,
            target_height,
            scale_x,
            scale_y,
            pad_x,
            pad_y,
            resized_width: rw,
            resized_height: rh,
        })
    }

    /// Maps a point in tensor pixel coordinates back to the original [`FrameRef`] pixel space.
    #[must_use]
    pub fn tensor_to_frame(&self, tx: f32, ty: f32) -> Point2f {
        Point2f::new(
            (tx - self.pad_x) / self.scale_x,
            (ty - self.pad_y) / self.scale_y,
        )
    }

    /// Maps a point in original [`FrameRef`] pixel space into tensor pixel coordinates.
    #[must_use]
    pub fn frame_to_tensor(&self, fx: f32, fy: f32) -> Point2f {
        Point2f::new(
            fx * self.scale_x + self.pad_x,
            fy * self.scale_y + self.pad_y,
        )
    }

    /// Returns original frame `(width, height)`.
    #[must_use]
    pub const fn frame_dimensions(&self) -> (u32, u32) {
        (self.frame_width, self.frame_height)
    }

    /// Returns target tensor `(width, height)`.
    #[must_use]
    pub const fn target_dimensions(&self) -> (u32, u32) {
        (self.target_width, self.target_height)
    }

    /// Returns `(pad_x, pad_y)` offset in tensor pixels.
    #[must_use]
    pub const fn padding(&self) -> (f32, f32) {
        (self.pad_x, self.pad_y)
    }

    /// Returns `(resized_width, resized_height)` inside the target tensor.
    #[must_use]
    pub const fn resized_dimensions(&self) -> (u32, u32) {
        (self.resized_width, self.resized_height)
    }
}

/// Normalizes and converts `[R, G, B]` into `[C0, C1, C2]` according to `order` and `norm`.
#[must_use]
pub(crate) fn format_channels(rgb: [f32; 3], order: ChannelOrder, norm: Normalization) -> [f32; 3] {
    let ordered = match order {
        ChannelOrder::Rgb => rgb,
        ChannelOrder::Bgr => [rgb[2], rgb[1], rgb[0]],
    };
    match norm {
        Normalization::MinusOneToOne => [
            (ordered[0] - 127.5) / 127.5,
            (ordered[1] - 127.5) / 127.5,
            (ordered[2] - 127.5) / 127.5,
        ],
        Normalization::RawZeroTo255 => ordered,
    }
}

/// Preprocesses `frame` with aspect-preserving letterbox into NCHW `[1, 3, target_h, target_w]`,
/// writing into a reusable buffer (zero allocations in steady state).
///
/// Supports `Rgb8`, `Bgra8`, `Nv21`, `Nv12`, `I420`, and `Yuv420888` across all 8
/// `(Rotation, mirrored)` orientations. Automatically applies an exact area/box pre-filter
/// when the downscale factor exceeds `2.0`.
///
/// # Errors
///
/// Returns [`InferenceErrorKind::InvalidInput`] if `frame` layout or dimensions are invalid.
pub fn preprocess_letterbox_nchw_into(
    frame: &FrameRef<'_>,
    target_width: u32,
    target_height: u32,
    order: ChannelOrder,
    norm: Normalization,
    model_id: &ModelId,
    out_nchw: &mut Vec<f32>,
) -> Result<LetterboxTransform, InferenceError> {
    preprocess_letterbox_nchw_with_filter(
        frame,
        target_width,
        target_height,
        order,
        norm,
        true,
        model_id,
        out_nchw,
    )
}

/// Preprocesses `frame` with aspect-preserving letterbox into a reusable `out_nchw` buffer,
/// allowing explicit control over the `> 2x` area/box downscale pre-filter (used to benchmark
/// aliasing and pre-filter overhead).
///
/// # Errors
///
/// Returns [`InferenceErrorKind::InvalidInput`] if `frame` layout or dimensions are invalid.
#[allow(clippy::too_many_arguments)]
pub fn preprocess_letterbox_nchw_with_filter(
    frame: &FrameRef<'_>,
    target_width: u32,
    target_height: u32,
    order: ChannelOrder,
    norm: Normalization,
    area_prefilter: bool,
    model_id: &ModelId,
    out_nchw: &mut Vec<f32>,
) -> Result<LetterboxTransform, InferenceError> {
    let orient = OrientationTransform::from_frame(frame, model_id)?;
    let accessor = PlaneAccessor::from_frame(frame, model_id)?;
    let (uw, uh) = orient.upright_dimensions();
    let tf = LetterboxTransform::new(uw, uh, target_width, target_height, model_id)?;

    let tw = usize::try_from(target_width).map_err(|_| {
        InferenceError::new(
            InferenceErrorKind::InvalidInput,
            model_id.clone(),
            "largura alvo excede usize",
        )
    })?;
    let th = usize::try_from(target_height).map_err(|_| {
        InferenceError::new(
            InferenceErrorKind::InvalidInput,
            model_id.clone(),
            "altura alvo excede usize",
        )
    })?;
    let plane_len = tw.saturating_mul(th);
    let total_len = plane_len.saturating_mul(3);
    let fill = match norm {
        Normalization::MinusOneToOne => -1.0_f32,
        Normalization::RawZeroTo255 => 0.0_f32,
    };
    out_nchw.resize(total_len, fill);
    out_nchw.fill(fill);

    let left_pad_px = floor_nonneg_usize(tf.pad_x);
    let top_pad_px = floor_nonneg_usize(tf.pad_y);
    let rw = usize::try_from(tf.resized_width).unwrap_or(0);
    let rh = usize::try_from(tf.resized_height).unwrap_or(0);
    let max_col = usize::try_from(uw - 1).unwrap_or(0);
    let max_row = usize::try_from(uh - 1).unwrap_or(0);
    let limit_x = u32_to_f32(uw - 1);
    let limit_y = u32_to_f32(uh - 1);

    let use_box = area_prefilter && ((1.0 / tf.scale_x) > 2.0 || (1.0 / tf.scale_y) > 2.0);

    for ry in 0..rh {
        let target_y = top_pad_px.saturating_add(ry);
        if target_y >= th {
            break;
        }
        let sample_y = ((usize_to_f32(ry) + 0.5) / tf.scale_y - 0.5).clamp(0.0, limit_y);
        let uy0 = floor_nonneg_usize(usize_to_f32(ry) / tf.scale_y).min(max_row);
        let uy1 = floor_nonneg_usize((usize_to_f32(ry + 1) / tf.scale_y - 1e-4).max(0.0))
            .max(uy0)
            .min(max_row);

        for rx in 0..rw {
            let target_x = left_pad_px.saturating_add(rx);
            if target_x >= tw {
                break;
            }
            let rgb = if use_box {
                let ux0 = floor_nonneg_usize(usize_to_f32(rx) / tf.scale_x).min(max_col);
                let ux1 = floor_nonneg_usize((usize_to_f32(rx + 1) / tf.scale_x - 1e-4).max(0.0))
                    .max(ux0)
                    .min(max_col);
                accessor.sample_upright_box_rgb(&orient, ux0, uy0, ux1, uy1)
            } else {
                let sample_x = ((usize_to_f32(rx) + 0.5) / tf.scale_x - 0.5).clamp(0.0, limit_x);
                accessor.sample_upright_bilinear_rgb(&orient, sample_x, sample_y)
            };
            let ch = format_channels(rgb, order, norm);
            let pix = target_y.saturating_mul(tw).saturating_add(target_x);
            if let Some(dst) = out_nchw.get_mut(pix) {
                *dst = ch[0];
            }
            if let Some(dst) = out_nchw.get_mut(plane_len.saturating_add(pix)) {
                *dst = ch[1];
            }
            if let Some(dst) = out_nchw.get_mut(plane_len.saturating_mul(2).saturating_add(pix)) {
                *dst = ch[2];
            }
        }
    }

    Ok(tf)
}

/// Preprocesses `frame` with aspect-preserving letterbox into NCHW `[1, 3, target_h, target_w]`.
///
/// # Errors
///
/// Returns [`InferenceErrorKind::InvalidInput`] if `frame` layout is unsupported or dimensions are zero.
pub fn preprocess_letterbox_nchw(
    frame: &FrameRef<'_>,
    target_width: u32,
    target_height: u32,
    order: ChannelOrder,
    norm: Normalization,
    model_id: &ModelId,
) -> Result<(Vec<f32>, LetterboxTransform), InferenceError> {
    let mut out = Vec::new();
    let tf = preprocess_letterbox_nchw_into(
        frame,
        target_width,
        target_height,
        order,
        norm,
        model_id,
        &mut out,
    )?;
    Ok((out, tf))
}

/// Crops an optional [`BoundingBox`] (in upright real-scene coordinates) from `frame` and resizes
/// into a reusable NCHW `[1, 3, target_h, target_w]` buffer.
///
/// # Errors
///
/// Returns [`InferenceErrorKind::InvalidInput`] if `frame` is unsupported or dimensions are zero.
#[allow(clippy::too_many_arguments)]
pub fn preprocess_crop_nchw_into(
    frame: &FrameRef<'_>,
    crop: Option<&BoundingBox>,
    target_width: u32,
    target_height: u32,
    order: ChannelOrder,
    norm: Normalization,
    model_id: &ModelId,
    out_nchw: &mut Vec<f32>,
) -> Result<(), InferenceError> {
    if target_width == 0 || target_height == 0 {
        return Err(InferenceError::new(
            InferenceErrorKind::InvalidInput,
            model_id.clone(),
            "dimensões alvo devem ser maiores que zero",
        ));
    }
    let orient = OrientationTransform::from_frame(frame, model_id)?;
    let accessor = PlaneAccessor::from_frame(frame, model_id)?;
    let (uw, uh) = orient.upright_dimensions();

    let (crop_x, crop_y, crop_w, crop_h) = match crop {
        Some(b) => (b.x(), b.y(), b.width(), b.height()),
        None => (0.0, 0.0, u32_to_f32(uw), u32_to_f32(uh)),
    };

    let tw = usize::try_from(target_width).unwrap_or(0);
    let th = usize::try_from(target_height).unwrap_or(0);
    let plane_len = tw.saturating_mul(th);
    let total_len = plane_len.saturating_mul(3);
    out_nchw.resize(total_len, 0.0_f32);

    let limit_x = u32_to_f32(uw - 1);
    let limit_y = u32_to_f32(uh - 1);

    for ty in 0..th {
        let sample_y =
            crop_y + ((usize_to_f32(ty) + 0.5) / u32_to_f32(target_height)) * crop_h - 0.5;
        let row_pos = sample_y.clamp(0.0, limit_y);
        for tx in 0..tw {
            let sample_x =
                crop_x + ((usize_to_f32(tx) + 0.5) / u32_to_f32(target_width)) * crop_w - 0.5;
            let col_pos = sample_x.clamp(0.0, limit_x);
            let rgb = accessor.sample_upright_bilinear_rgb(&orient, col_pos, row_pos);
            let ch = format_channels(rgb, order, norm);
            let pix = ty.saturating_mul(tw).saturating_add(tx);
            if let Some(dst) = out_nchw.get_mut(pix) {
                *dst = ch[0];
            }
            if let Some(dst) = out_nchw.get_mut(plane_len.saturating_add(pix)) {
                *dst = ch[1];
            }
            if let Some(dst) = out_nchw.get_mut(plane_len.saturating_mul(2).saturating_add(pix)) {
                *dst = ch[2];
            }
        }
    }

    Ok(())
}

/// Crops an optional [`BoundingBox`] from `frame` and resizes bilinearly into NCHW `[1, 3, target_h, target_w]`.
///
/// # Errors
///
/// Returns [`InferenceErrorKind::InvalidInput`] if `frame` is unsupported or dimensions are zero.
pub fn preprocess_crop_nchw(
    frame: &FrameRef<'_>,
    crop: Option<&BoundingBox>,
    target_width: u32,
    target_height: u32,
    order: ChannelOrder,
    norm: Normalization,
    model_id: &ModelId,
) -> Result<Vec<f32>, InferenceError> {
    let mut out = Vec::new();
    preprocess_crop_nchw_into(
        frame,
        crop,
        target_width,
        target_height,
        order,
        norm,
        model_id,
        &mut out,
    )?;
    Ok(out)
}

#[allow(clippy::cast_precision_loss)]
pub(crate) fn u32_to_f32(v: u32) -> f32 {
    v as f32
}

#[allow(clippy::cast_precision_loss)]
pub(crate) fn usize_to_f32(v: usize) -> f32 {
    v as f32
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) fn round_pos_u32(v: f32) -> u32 {
    v.max(0.0).round() as u32
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) fn floor_nonneg_usize(v: f32) -> usize {
    v.max(0.0).floor() as usize
}

#[cfg(test)]
mod tests {
    use vultus_core::frame::{FrameRef, PixelFormat, Rotation};
    use vultus_core::model::ModelId;

    use super::{
        ChannelOrder, LetterboxTransform, Normalization, preprocess_crop_nchw,
        preprocess_letterbox_nchw,
    };

    #[test]
    fn letterbox_maps_non_square_coords_back_to_original_frame() {
        let model_id = ModelId::new("blazeface", "1.0.0").unwrap();
        // 640x480 -> 128x128: scale = 0.2, resized = 128x96, pad = (0, 16)
        let tf_land = LetterboxTransform::new(640, 480, 128, 128, &model_id).unwrap();
        assert_eq!(tf_land.resized_dimensions(), (128, 96));
        assert_eq!(tf_land.padding(), (0.0, 16.0));

        // Known frame point (320.0, 240.0) -> tensor (64.0, 64.0) -> back to (320.0, 240.0)
        let t_pt = tf_land.frame_to_tensor(320.0, 240.0);
        assert!((t_pt.x - 64.0).abs() <= 1e-4);
        assert!((t_pt.y - 64.0).abs() <= 1e-4);

        let f_pt = tf_land.tensor_to_frame(64.0, 64.0);
        assert!((f_pt.x - 320.0).abs() <= 1e-4);
        assert!((f_pt.y - 240.0).abs() <= 1e-4);

        // Top-left active corner in tensor (0.0, 16.0) -> frame (0.0, 0.0)
        let tl = tf_land.tensor_to_frame(0.0, 16.0);
        assert!(tl.x.abs() <= 1e-4);
        assert!(tl.y.abs() <= 1e-4);

        // Portrait 480x640 -> 128x128: scale = 0.2, resized = 96x128, pad = (16, 0)
        let tf_port = LetterboxTransform::new(480, 640, 128, 128, &model_id).unwrap();
        assert_eq!(tf_port.resized_dimensions(), (96, 128));
        assert_eq!(tf_port.padding(), (16.0, 0.0));
        let back = tf_port.tensor_to_frame(64.0, 100.0);
        assert!((back.x - 240.0).abs() <= 1e-4);
        assert!((back.y - 500.0).abs() <= 1e-4);
    }

    #[test]
    fn bgra_to_bgr_and_rgb_channel_order_and_normalization() {
        let model_id = ModelId::new("test", "1.0.0").unwrap();
        // 2x2 BGRA frame with uniform color: B=10, G=127.5->128, R=255, A=255
        let mut bgra = Vec::with_capacity(16);
        for _ in 0..4 {
            bgra.extend_from_slice(&[0_u8, 128_u8, 255_u8, 255_u8]);
        }
        let frame =
            FrameRef::from_contiguous(2, 2, PixelFormat::Bgra8, &bgra, Rotation::Deg0, 1).unwrap();

        let (rgb_nchw, _) = preprocess_letterbox_nchw(
            &frame,
            2,
            2,
            ChannelOrder::Rgb,
            Normalization::MinusOneToOne,
            &model_id,
        )
        .unwrap();
        // Plane 0 = R (255 -> +1.0), Plane 2 = B (0 -> -1.0)
        assert!((rgb_nchw.first().copied().unwrap() - 1.0).abs() < 1e-4);
        assert!((rgb_nchw.get(8).copied().unwrap() + 1.0).abs() < 1e-4);

        let bgr_nchw = preprocess_crop_nchw(
            &frame,
            None,
            2,
            2,
            ChannelOrder::Bgr,
            Normalization::RawZeroTo255,
            &model_id,
        )
        .unwrap();
        // Plane 0 = B (0.0), Plane 1 = G (128.0), Plane 2 = R (255.0)
        assert!((bgr_nchw.first().copied().unwrap() - 0.0).abs() < 1e-4);
        assert!((bgr_nchw.get(4).copied().unwrap() - 128.0).abs() < 1e-4);
        assert!((bgr_nchw.get(8).copied().unwrap() - 255.0).abs() < 1e-4);
    }
}
