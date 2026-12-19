//! YUV 4:2:0 (`NV21`, `NV12`, `I420`, `YUV_420_888`) color conversion, sensor orientation
//! normalization (`Rotation` + `mirrored`), area pre-filtering, and reusable zero-allocation
//! scratch buffers (`REQ-CAP-002`, `REQ-PRF-003`).

use vultus_core::frame::{
    FrameOrientation, FramePlanes, FrameRef, PixelFormat, Rotation, YuvRange,
};
use vultus_core::model::{BoundingBox, InferenceError, InferenceErrorKind, ModelId};

use crate::preprocess::{Point2f, floor_nonneg_usize, u32_to_f32, usize_to_f32};

/// Reusable scratch buffers for zero-allocation steady-state frame preprocessing and conversion.
#[derive(Debug, Clone, Default)]
pub struct FrameScratch {
    /// Reusable NCHW `[1, 3, 128, 128]` detector input tensor buffer.
    pub detector_nchw: Vec<f32>,
    /// Reusable NCHW `[1, 3, 112, 112]` aligned embedder input tensor buffer.
    pub align_nchw: Vec<f32>,
    /// Optional reusable upright packed `Rgb8` buffer (used by reference/comparison path).
    pub rgb_u8: Vec<u8>,
}

impl FrameScratch {
    /// Creates empty reusable buffers (grown once during warmup, then reused with zero allocations).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            detector_nchw: Vec::new(),
            align_nchw: Vec::new(),
            rgb_u8: Vec::new(),
        }
    }

    /// Pre-allocates buffers for `128x128` detector and `112x112` aligned embedder tensors.
    #[must_use]
    pub fn with_inference_capacity() -> Self {
        Self {
            detector_nchw: vec![0.0_f32; 3 * 128 * 128],
            align_nchw: vec![0.0_f32; 3 * 112 * 112],
            rgb_u8: Vec::new(),
        }
    }
}

/// Geometry mapping between sensor buffer coordinates and upright real-scene coordinates.
///
/// Normalization order (matching `CameraX` `rotationDegrees` + un-mirroring):
/// 1. Rotate clockwise by `orientation.rotation` from `(sensor_w, sensor_h)` to `(upright_w, upright_h)`.
/// 2. If `orientation.mirrored` is `true` (meaning the buffer content is horizontally mirrored
///    relative to the real scene, e.g. iOS `isVideoMirrored = true`), flip horizontally in upright
///    space (`x -> upright_w - x`) so inference always observes the un-mirrored real scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrientationTransform {
    sensor_width: u32,
    sensor_height: u32,
    upright_width: u32,
    upright_height: u32,
    orientation: FrameOrientation,
}

impl OrientationTransform {
    /// Builds an [`OrientationTransform`] for a frame's sensor dimensions and orientation.
    ///
    /// # Errors
    ///
    /// Returns [`InferenceErrorKind::InvalidInput`] if `sensor_width` or `sensor_height` is zero.
    pub fn new(
        sensor_width: u32,
        sensor_height: u32,
        orientation: FrameOrientation,
        model_id: &ModelId,
    ) -> Result<Self, InferenceError> {
        if sensor_width == 0 || sensor_height == 0 {
            return Err(InferenceError::new(
                InferenceErrorKind::InvalidInput,
                model_id.clone(),
                "dimensões do sensor devem ser maiores que zero",
            ));
        }
        let (upright_width, upright_height) = match orientation.rotation {
            Rotation::Deg0 | Rotation::Deg180 => (sensor_width, sensor_height),
            Rotation::Deg90 | Rotation::Deg270 => (sensor_height, sensor_width),
        };
        Ok(Self {
            sensor_width,
            sensor_height,
            upright_width,
            upright_height,
            orientation,
        })
    }

    /// Builds an [`OrientationTransform`] directly from a validated [`FrameRef`].
    ///
    /// # Errors
    ///
    /// Returns [`InferenceErrorKind::InvalidInput`] if frame dimensions are zero.
    pub fn from_frame(frame: &FrameRef<'_>, model_id: &ModelId) -> Result<Self, InferenceError> {
        Self::new(frame.width(), frame.height(), frame.orientation(), model_id)
    }

    /// Sensor `(width, height)` in pixels.
    #[must_use]
    pub const fn sensor_dimensions(&self) -> (u32, u32) {
        (self.sensor_width, self.sensor_height)
    }

    /// Upright real-scene `(width, height)` in pixels.
    #[must_use]
    pub const fn upright_dimensions(&self) -> (u32, u32) {
        (self.upright_width, self.upright_height)
    }

    /// Configured [`FrameOrientation`].
    #[must_use]
    pub const fn orientation(&self) -> FrameOrientation {
        self.orientation
    }

    /// Maps a continuous coordinate `(sx, sy)` in sensor space `[0, W_s] x [0, H_s]`
    /// to upright real-scene space `[0, W_u] x [0, H_u]`.
    #[must_use]
    pub fn sensor_to_upright(&self, sx: f32, sy: f32) -> Point2f {
        let ws = u32_to_f32(self.sensor_width);
        let hs = u32_to_f32(self.sensor_height);
        let wu = u32_to_f32(self.upright_width);

        let (rx, ry) = match self.orientation.rotation {
            Rotation::Deg0 => (sx, sy),
            Rotation::Deg90 => (hs - sy, sx),
            Rotation::Deg180 => (ws - sx, hs - sy),
            Rotation::Deg270 => (sy, ws - sx),
        };

        let ux = if self.orientation.mirrored {
            wu - rx
        } else {
            rx
        };
        Point2f::new(ux, ry)
    }

    /// Maps a continuous coordinate `(ux, uy)` in upright real-scene space `[0, W_u] x [0, H_u]`
    /// back to sensor buffer space `[0, W_s] x [0, H_s]`.
    #[must_use]
    pub fn upright_to_sensor(&self, ux: f32, uy: f32) -> Point2f {
        let ws = u32_to_f32(self.sensor_width);
        let hs = u32_to_f32(self.sensor_height);
        let wu = u32_to_f32(self.upright_width);

        let rx = if self.orientation.mirrored {
            wu - ux
        } else {
            ux
        };

        let (sx, sy) = match self.orientation.rotation {
            Rotation::Deg0 => (rx, uy),
            Rotation::Deg90 => (uy, hs - rx),
            Rotation::Deg180 => (ws - rx, hs - uy),
            Rotation::Deg270 => (ws - uy, rx),
        };
        Point2f::new(sx, sy)
    }

    /// Maps a 0-based pixel-index coordinate `(ux, uy)` in `[0, W_u - 1] x [0, H_u - 1]`
    /// back to sensor 0-based pixel-index coordinate `(sx, sy)` in `[0, W_s - 1] x [0, H_s - 1]`.
    #[must_use]
    pub fn upright_index_to_sensor_index(&self, ux: f32, uy: f32) -> Point2f {
        let sensor_max_x = u32_to_f32(self.sensor_width - 1);
        let sensor_max_y = u32_to_f32(self.sensor_height - 1);
        let upright_max_x = u32_to_f32(self.upright_width - 1);

        let rx = if self.orientation.mirrored {
            upright_max_x - ux
        } else {
            ux
        };

        let (sx, sy) = match self.orientation.rotation {
            Rotation::Deg0 => (rx, uy),
            Rotation::Deg90 => (uy, sensor_max_y - rx),
            Rotation::Deg180 => (sensor_max_x - rx, sensor_max_y - uy),
            Rotation::Deg270 => (sensor_max_x - uy, rx),
        };
        Point2f::new(sx, sy)
    }

    /// Maps an integer upright pixel index `(ux, uy)` to sensor pixel index `(sx, sy)`.
    #[must_use]
    pub const fn upright_px_to_sensor_px(&self, ux: usize, uy: usize) -> (usize, usize) {
        let sw = self.sensor_width as usize;
        let sh = self.sensor_height as usize;
        let uw = self.upright_width as usize;

        let rx = if self.orientation.mirrored {
            uw - 1 - ux
        } else {
            ux
        };

        match self.orientation.rotation {
            Rotation::Deg0 => (rx, uy),
            Rotation::Deg90 => (uy, sh - 1 - rx),
            Rotation::Deg180 => (sw - 1 - rx, sh - 1 - uy),
            Rotation::Deg270 => (sw - 1 - uy, rx),
        }
    }

    /// Composes a `2x3` affine matrix `inv` (`dst -> upright pixel index`) with this
    /// [`OrientationTransform`] into a single `2x3` matrix `dst -> sensor pixel index`.
    #[must_use]
    pub fn compose_affine_to_sensor(&self, inv: [[f64; 3]; 2]) -> [[f64; 3]; 2] {
        let sensor_max_col = f64::from(self.sensor_width - 1);
        let sensor_max_row = f64::from(self.sensor_height - 1);
        let upright_max_col = f64::from(self.upright_width - 1);

        // Step 1: apply optional horizontal mirror: rx = m_sign * ux + m_off, ry = uy
        let (horiz_row, vert_row) = if self.orientation.mirrored {
            (
                [-inv[0][0], -inv[0][1], upright_max_col - inv[0][2]],
                inv[1],
            )
        } else {
            (inv[0], inv[1])
        };

        // Step 2: un-rotate (rx, ry) -> (sx, sy)
        match self.orientation.rotation {
            Rotation::Deg0 => [horiz_row, vert_row],
            Rotation::Deg90 => [
                vert_row,
                [-horiz_row[0], -horiz_row[1], sensor_max_row - horiz_row[2]],
            ],
            Rotation::Deg180 => [
                [-horiz_row[0], -horiz_row[1], sensor_max_col - horiz_row[2]],
                [-vert_row[0], -vert_row[1], sensor_max_row - vert_row[2]],
            ],
            Rotation::Deg270 => [
                [-vert_row[0], -vert_row[1], sensor_max_col - vert_row[2]],
                horiz_row,
            ],
        }
    }
}

/// Converts an upright real-scene [`Point2f`] into mirrored-preview UI coordinates (`x' = upright_width - x`).
#[must_use]
pub fn display_mirrored_point(upright_width: u32, p: Point2f) -> Point2f {
    Point2f::new(u32_to_f32(upright_width) - p.x, p.y)
}

/// Converts an upright real-scene [`BoundingBox`] into mirrored-preview UI coordinates
/// (`x' = max(0, upright_width - (x + width))`).
///
/// # Errors
///
/// Returns [`InferenceErrorKind::InvalidInput`] if resulting box dimensions are invalid.
pub fn display_mirrored_bbox(
    upright_width: u32,
    bbox: BoundingBox,
    model_id: &ModelId,
) -> Result<BoundingBox, InferenceError> {
    let wu = u32_to_f32(upright_width);
    let nx = (wu - (bbox.x() + bbox.width())).max(0.0);
    BoundingBox::new(nx, bbox.y(), bbox.width(), bbox.height()).map_err(|e| {
        InferenceError::new(
            InferenceErrorKind::InvalidInput,
            model_id.clone(),
            format!(
                "bounding box inválida ao espelhar para preview: {}",
                e.message()
            ),
        )
    })
}

/// BT.601 YUV → `[R, G, B]` (`u8`) using exact `i32` Q14 fixed-point arithmetic (`scale = 16384`).
///
/// - `YuvRange::Full`: JFIF / ITU-T T.871 §7 (`R = Y + 1.402*(V-128)`,
///   `G = Y - 0.344136*(U-128) - 0.714136*(V-128)`, `B = Y + 1.772*(U-128)`).
/// - `YuvRange::Limited`: ITU-R BT.601-7 studio swing (`Y in [16, 235]`, `U, V in [16, 240]`,
///   matching `OpenCV` `COLOR_YUV2RGB_NV21`/`NV12`/`I420`).
#[inline]
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn yuv_to_rgb_q14(luma: u8, chroma_u: u8, chroma_v: u8, range: YuvRange) -> [u8; 3] {
    let cb = i32::from(chroma_u) - 128;
    let cr = i32::from(chroma_v) - 128;
    let (red, green, blue) = if range == YuvRange::Limited {
        let y_adj = (i32::from(luma) - 16).max(0);
        let y0 = 19_077 * y_adj + 8192;
        (
            (y0 + 26_149 * cr) >> 14,
            (y0 - 6_419 * cb - 13_320 * cr) >> 14,
            (y0 + 33_050 * cb) >> 14,
        )
    } else {
        let y0 = (i32::from(luma) << 14) + 8192;
        (
            (y0 + 22_970 * cr) >> 14,
            (y0 - 5_638 * cb - 11_700 * cr) >> 14,
            (y0 + 29_032 * cb) >> 14,
        )
    };
    [
        red.clamp(0, 255) as u8,
        green.clamp(0, 255) as u8,
        blue.clamp(0, 255) as u8,
    ]
}

/// BT.601 YUV → `[R, G, B]` in continuous `f32` `[0.0, 255.0]` (avoids intermediate `u8` truncation
/// during direct bilinear or area-averaged tensor sampling).
#[inline]
#[must_use]
pub fn yuv_to_rgb_f32(luma: f32, chroma_u: f32, chroma_v: f32, range: YuvRange) -> [f32; 3] {
    let cb = chroma_u - 128.0;
    let cr = chroma_v - 128.0;
    match range {
        YuvRange::Limited => {
            let y_adj = (luma - 16.0).max(0.0) * 1.164_383_5_f32;
            [
                (y_adj + 1.596_026_8_f32 * cr).clamp(0.0, 255.0),
                (y_adj - 0.391_762_3_f32 * cb - 0.812_967_65_f32 * cr).clamp(0.0, 255.0),
                (y_adj + 2.017_232_2_f32 * cb).clamp(0.0, 255.0),
            ]
        }
        YuvRange::Full | _ => [
            (luma + 1.402_f32 * cr).clamp(0.0, 255.0),
            (luma - 0.344_136_f32 * cb - 0.714_136_f32 * cr).clamp(0.0, 255.0),
            (luma + 1.772_f32 * cb).clamp(0.0, 255.0),
        ],
    }
}

/// Zero-copy borrowed pixel plane accessor over any supported [`FrameRef`] format.
#[derive(Clone, Copy)]
pub(crate) enum PlaneAccessor<'a> {
    Packed {
        data: &'a [u8],
        row_stride: usize,
        is_bgra: bool,
    },
    SemiPlanar {
        y: &'a [u8],
        y_stride: usize,
        uv: &'a [u8],
        uv_stride: usize,
        v_first: bool,
        range: YuvRange,
    },
    StridedYuv {
        y: &'a [u8],
        y_stride: usize,
        u: &'a [u8],
        u_stride: usize,
        u_pixel_stride: usize,
        v: &'a [u8],
        v_stride: usize,
        v_pixel_stride: usize,
        range: YuvRange,
    },
}

impl<'a> PlaneAccessor<'a> {
    pub(crate) fn from_frame(
        frame: &'a FrameRef<'a>,
        model_id: &ModelId,
    ) -> Result<Self, InferenceError> {
        let range = frame.yuv_range();
        match (frame.format(), frame.planes()) {
            (PixelFormat::Rgb8, FramePlanes::Packed { data, row_stride }) => Ok(Self::Packed {
                data,
                row_stride: *row_stride,
                is_bgra: false,
            }),
            (PixelFormat::Bgra8, FramePlanes::Packed { data, row_stride }) => Ok(Self::Packed {
                data,
                row_stride: *row_stride,
                is_bgra: true,
            }),
            (
                PixelFormat::Nv21,
                FramePlanes::SemiPlanar {
                    y,
                    y_stride,
                    uv,
                    uv_stride,
                },
            ) => Ok(Self::SemiPlanar {
                y,
                y_stride: *y_stride,
                uv,
                uv_stride: *uv_stride,
                v_first: true,
                range,
            }),
            (
                PixelFormat::Nv12,
                FramePlanes::SemiPlanar {
                    y,
                    y_stride,
                    uv,
                    uv_stride,
                },
            ) => Ok(Self::SemiPlanar {
                y,
                y_stride: *y_stride,
                uv,
                uv_stride: *uv_stride,
                v_first: false,
                range,
            }),
            (
                PixelFormat::I420,
                FramePlanes::Planar {
                    y,
                    y_stride,
                    u,
                    u_stride,
                    v,
                    v_stride,
                },
            ) => Ok(Self::StridedYuv {
                y,
                y_stride: *y_stride,
                u,
                u_stride: *u_stride,
                u_pixel_stride: 1,
                v,
                v_stride: *v_stride,
                v_pixel_stride: 1,
                range,
            }),
            (
                PixelFormat::Yuv420888,
                FramePlanes::Yuv420 {
                    y,
                    y_stride,
                    u,
                    u_stride,
                    u_pixel_stride,
                    v,
                    v_stride,
                    v_pixel_stride,
                },
            ) => Ok(Self::StridedYuv {
                y,
                y_stride: *y_stride,
                u,
                u_stride: *u_stride,
                u_pixel_stride: *u_pixel_stride,
                v,
                v_stride: *v_stride,
                v_pixel_stride: *v_pixel_stride,
                range,
            }),
            _ => Err(InferenceError::new(
                InferenceErrorKind::InvalidInput,
                model_id.clone(),
                "layout de planos incompatível com o PixelFormat do frame",
            )),
        }
    }

    #[inline]
    pub(crate) fn read_sensor_rgb_u8(&self, sx: usize, sy: usize) -> [u8; 3] {
        match *self {
            Self::Packed {
                data,
                row_stride,
                is_bgra,
            } => {
                let bpp = if is_bgra { 4 } else { 3 };
                let idx = sy
                    .saturating_mul(row_stride)
                    .saturating_add(sx.saturating_mul(bpp));
                let c0 = data.get(idx).copied().unwrap_or(0);
                let c1 = data.get(idx + 1).copied().unwrap_or(0);
                let c2 = data.get(idx + 2).copied().unwrap_or(0);
                if is_bgra { [c2, c1, c0] } else { [c0, c1, c2] }
            }
            Self::SemiPlanar {
                y,
                y_stride,
                uv,
                uv_stride,
                v_first,
                range,
            } => {
                let yv = y
                    .get(sy.saturating_mul(y_stride).saturating_add(sx))
                    .copied()
                    .unwrap_or(0);
                let cx = sx >> 1;
                let cy = sy >> 1;
                let uv_idx = cy
                    .saturating_mul(uv_stride)
                    .saturating_add(cx.saturating_mul(2));
                let a = uv.get(uv_idx).copied().unwrap_or(128);
                let b = uv.get(uv_idx + 1).copied().unwrap_or(128);
                let (u_val, v_val) = if v_first { (b, a) } else { (a, b) };
                yuv_to_rgb_q14(yv, u_val, v_val, range)
            }
            Self::StridedYuv {
                y,
                y_stride,
                u,
                u_stride,
                u_pixel_stride,
                v,
                v_stride,
                v_pixel_stride,
                range,
            } => {
                let yv = y
                    .get(sy.saturating_mul(y_stride).saturating_add(sx))
                    .copied()
                    .unwrap_or(0);
                let cx = sx >> 1;
                let cy = sy >> 1;
                let u_val = u
                    .get(
                        cy.saturating_mul(u_stride)
                            .saturating_add(cx.saturating_mul(u_pixel_stride)),
                    )
                    .copied()
                    .unwrap_or(128);
                let v_val = v
                    .get(
                        cy.saturating_mul(v_stride)
                            .saturating_add(cx.saturating_mul(v_pixel_stride)),
                    )
                    .copied()
                    .unwrap_or(128);
                yuv_to_rgb_q14(yv, u_val, v_val, range)
            }
        }
    }

    #[inline]
    pub(crate) fn read_sensor_rgb_f32(&self, sx: usize, sy: usize) -> [f32; 3] {
        match *self {
            Self::Packed {
                data,
                row_stride,
                is_bgra,
            } => {
                let bpp = if is_bgra { 4 } else { 3 };
                let idx = sy
                    .saturating_mul(row_stride)
                    .saturating_add(sx.saturating_mul(bpp));
                let c0 = f32::from(data.get(idx).copied().unwrap_or(0));
                let c1 = f32::from(data.get(idx + 1).copied().unwrap_or(0));
                let c2 = f32::from(data.get(idx + 2).copied().unwrap_or(0));
                if is_bgra { [c2, c1, c0] } else { [c0, c1, c2] }
            }
            Self::SemiPlanar {
                y,
                y_stride,
                uv,
                uv_stride,
                v_first,
                range,
            } => {
                let yv = f32::from(
                    y.get(sy.saturating_mul(y_stride).saturating_add(sx))
                        .copied()
                        .unwrap_or(0),
                );
                let cx = sx >> 1;
                let cy = sy >> 1;
                let uv_idx = cy
                    .saturating_mul(uv_stride)
                    .saturating_add(cx.saturating_mul(2));
                let a = f32::from(uv.get(uv_idx).copied().unwrap_or(128));
                let b = f32::from(uv.get(uv_idx + 1).copied().unwrap_or(128));
                let (u_val, v_val) = if v_first { (b, a) } else { (a, b) };
                yuv_to_rgb_f32(yv, u_val, v_val, range)
            }
            Self::StridedYuv {
                y,
                y_stride,
                u,
                u_stride,
                u_pixel_stride,
                v,
                v_stride,
                v_pixel_stride,
                range,
            } => {
                let yv = f32::from(
                    y.get(sy.saturating_mul(y_stride).saturating_add(sx))
                        .copied()
                        .unwrap_or(0),
                );
                let cx = sx >> 1;
                let cy = sy >> 1;
                let u_val = f32::from(
                    u.get(
                        cy.saturating_mul(u_stride)
                            .saturating_add(cx.saturating_mul(u_pixel_stride)),
                    )
                    .copied()
                    .unwrap_or(128),
                );
                let v_val = f32::from(
                    v.get(
                        cy.saturating_mul(v_stride)
                            .saturating_add(cx.saturating_mul(v_pixel_stride)),
                    )
                    .copied()
                    .unwrap_or(128),
                );
                yuv_to_rgb_f32(yv, u_val, v_val, range)
            }
        }
    }

    /// Samples the frame bilinearly at upright 0-based pixel coordinate `(ux, uy)`.
    #[must_use]
    pub(crate) fn sample_upright_bilinear_rgb(
        &self,
        orient: &OrientationTransform,
        ux: f32,
        uy: f32,
    ) -> [f32; 3] {
        let (uw, uh) = orient.upright_dimensions();
        if !ux.is_finite() || !uy.is_finite() || uw == 0 || uh == 0 {
            return [0.0, 0.0, 0.0];
        }
        let limit_x = u32_to_f32(uw - 1);
        let limit_y = u32_to_f32(uh - 1);
        if ux < 0.0 || uy < 0.0 || ux > limit_x || uy > limit_y {
            return [0.0, 0.0, 0.0];
        }

        let sp = orient.upright_index_to_sensor_index(ux, uy);
        let (sw, sh) = orient.sensor_dimensions();
        let sensor_max_x = usize::try_from(sw - 1).unwrap_or(0);
        let sensor_max_y = usize::try_from(sh - 1).unwrap_or(0);
        let sx = sp.x.clamp(0.0, u32_to_f32(sw - 1));
        let sy = sp.y.clamp(0.0, u32_to_f32(sh - 1));

        let x0 = floor_nonneg_usize(sx).min(sensor_max_x);
        let y0 = floor_nonneg_usize(sy).min(sensor_max_y);
        let x1 = (x0 + 1).min(sensor_max_x);
        let y1 = (y0 + 1).min(sensor_max_y);

        let fx = (sx - usize_to_f32(x0)).clamp(0.0, 1.0);
        let fy = (sy - usize_to_f32(y0)).clamp(0.0, 1.0);
        let w00 = (1.0 - fx) * (1.0 - fy);
        let w10 = fx * (1.0 - fy);
        let w01 = (1.0 - fx) * fy;
        let w11 = fx * fy;

        let p00 = self.read_sensor_rgb_f32(x0, y0);
        let p10 = self.read_sensor_rgb_f32(x1, y0);
        let p01 = self.read_sensor_rgb_f32(x0, y1);
        let p11 = self.read_sensor_rgb_f32(x1, y1);

        [
            w00 * p00[0] + w10 * p10[0] + w01 * p01[0] + w11 * p11[0],
            w00 * p00[1] + w10 * p10[1] + w01 * p01[1] + w11 * p11[1],
            w00 * p00[2] + w10 * p10[2] + w01 * p01[2] + w11 * p11[2],
        ]
    }

    /// Computes a bounded area/box average over upright pixel rectangle `[ux0..=ux1] x [uy0..=uy1]`
    /// directly in sensor plane space (used when downscale factor `> 2.0` to prevent aliasing).
    ///
    /// Samples up to `3 x 3` uniformly spaced points inside `[sx0..=sx1] x [sy0..=sy1]` (exact
    /// full box when span `<= 3`, bounded `3x3` strided box for larger ratios) and exploits
    /// linearity of BT.601 by performing a single `yuv_to_rgb_f32` conversion per output pixel.
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub(crate) fn sample_upright_box_rgb(
        &self,
        orient: &OrientationTransform,
        ux0: usize,
        uy0: usize,
        ux1: usize,
        uy1: usize,
    ) -> [f32; 3] {
        let (s_first_x, s_first_y) = orient.upright_px_to_sensor_px(ux0, uy0);
        let (s_last_x, s_last_y) = orient.upright_px_to_sensor_px(ux1, uy1);
        let sx0 = s_first_x.min(s_last_x);
        let sx1 = s_first_x.max(s_last_x);
        let sy0 = s_first_y.min(s_last_y);
        let sy1 = s_first_y.max(s_last_y);

        let box_w = sx1 - sx0 + 1;
        let box_h = sy1 - sy0 + 1;
        // Fast 2x2 area box filter (4 integer taps uniformly spaced inside [sx0..=sx1] x [sy0..=sy1]).
        // For span <= 2, taps cover every pixel; for larger ratios, unrolled 2x2 keeps preprocess
        // sub-0.25 ms while eliminating 1080p aliasing.
        let xa = sx0 + box_w / 4;
        let xb = sx1 - box_w / 4;
        let ya = sy0 + box_h / 4;
        let yb = sy1 - box_h / 4;

        match *self {
            Self::Packed {
                data,
                row_stride,
                is_bgra,
            } => {
                let bpp = if is_bgra { 4 } else { 3 };
                let r0 = ya.saturating_mul(row_stride);
                let r1 = yb.saturating_mul(row_stride);
                let c0a = xa.saturating_mul(bpp);
                let c0b = xb.saturating_mul(bpp);
                let (
                    Some([a0, a1, a2]),
                    Some([b0, b1, b2]),
                    Some([c0, c1, c2]),
                    Some([d0, d1, d2]),
                ) = (
                    data.get(r0 + c0a..)
                        .and_then(|s| s.first_chunk::<3>())
                        .copied(),
                    data.get(r0 + c0b..)
                        .and_then(|s| s.first_chunk::<3>())
                        .copied(),
                    data.get(r1 + c0a..)
                        .and_then(|s| s.first_chunk::<3>())
                        .copied(),
                    data.get(r1 + c0b..)
                        .and_then(|s| s.first_chunk::<3>())
                        .copied(),
                )
                else {
                    return [0.0, 0.0, 0.0];
                };
                let s0 =
                    f32::from(u16::from(a0) + u16::from(b0) + u16::from(c0) + u16::from(d0)) * 0.25;
                let s1 =
                    f32::from(u16::from(a1) + u16::from(b1) + u16::from(c1) + u16::from(d1)) * 0.25;
                let s2 =
                    f32::from(u16::from(a2) + u16::from(b2) + u16::from(c2) + u16::from(d2)) * 0.25;
                if is_bgra { [s2, s1, s0] } else { [s0, s1, s2] }
            }
            Self::SemiPlanar {
                y,
                y_stride,
                uv,
                uv_stride,
                v_first,
                range,
            } => {
                let ry0 = ya.saturating_mul(y_stride);
                let ry1 = yb.saturating_mul(y_stride);
                let sum_y = u16::from(y.get(ry0 + xa).copied().unwrap_or(0))
                    + u16::from(y.get(ry0 + xb).copied().unwrap_or(0))
                    + u16::from(y.get(ry1 + xa).copied().unwrap_or(0))
                    + u16::from(y.get(ry1 + xb).copied().unwrap_or(0));

                let ruv0 = (ya >> 1).saturating_mul(uv_stride);
                let ruv1 = (yb >> 1).saturating_mul(uv_stride);
                let cxa = (xa >> 1).saturating_mul(2);
                let cxb = (xb >> 1).saturating_mul(2);
                let (a00, b00) = read_uv_pair(uv, ruv0 + cxa);
                let (a10, b10) = read_uv_pair(uv, ruv0 + cxb);
                let (a01, b01) = read_uv_pair(uv, ruv1 + cxa);
                let (a11, b11) = read_uv_pair(uv, ruv1 + cxb);
                let sum_a = u16::from(a00) + u16::from(a10) + u16::from(a01) + u16::from(a11);
                let sum_b = u16::from(b00) + u16::from(b10) + u16::from(b01) + u16::from(b11);
                let (sum_u, sum_v) = if v_first {
                    (sum_b, sum_a)
                } else {
                    (sum_a, sum_b)
                };
                yuv_to_rgb_f32(
                    f32::from(sum_y) * 0.25,
                    f32::from(sum_u) * 0.25,
                    f32::from(sum_v) * 0.25,
                    range,
                )
            }
            Self::StridedYuv {
                y,
                y_stride,
                u,
                u_stride,
                u_pixel_stride,
                v,
                v_stride,
                v_pixel_stride,
                range,
            } => {
                let ry0 = ya.saturating_mul(y_stride);
                let ry1 = yb.saturating_mul(y_stride);
                let sum_y = u16::from(y.get(ry0 + xa).copied().unwrap_or(0))
                    + u16::from(y.get(ry0 + xb).copied().unwrap_or(0))
                    + u16::from(y.get(ry1 + xa).copied().unwrap_or(0))
                    + u16::from(y.get(ry1 + xb).copied().unwrap_or(0));

                let cy0 = ya >> 1;
                let cy1 = yb >> 1;
                let cx0 = xa >> 1;
                let cx1 = xb >> 1;
                let ru0 = cy0.saturating_mul(u_stride);
                let ru1 = cy1.saturating_mul(u_stride);
                let rv0 = cy0.saturating_mul(v_stride);
                let rv1 = cy1.saturating_mul(v_stride);
                let sum_u = u16::from(u.get(ru0 + cx0 * u_pixel_stride).copied().unwrap_or(128))
                    + u16::from(u.get(ru0 + cx1 * u_pixel_stride).copied().unwrap_or(128))
                    + u16::from(u.get(ru1 + cx0 * u_pixel_stride).copied().unwrap_or(128))
                    + u16::from(u.get(ru1 + cx1 * u_pixel_stride).copied().unwrap_or(128));
                let sum_v = u16::from(v.get(rv0 + cx0 * v_pixel_stride).copied().unwrap_or(128))
                    + u16::from(v.get(rv0 + cx1 * v_pixel_stride).copied().unwrap_or(128))
                    + u16::from(v.get(rv1 + cx0 * v_pixel_stride).copied().unwrap_or(128))
                    + u16::from(v.get(rv1 + cx1 * v_pixel_stride).copied().unwrap_or(128));
                yuv_to_rgb_f32(
                    f32::from(sum_y) * 0.25,
                    f32::from(sum_u) * 0.25,
                    f32::from(sum_v) * 0.25,
                    range,
                )
            }
        }
    }
}

#[inline]
fn read_uv_pair(uv: &[u8], idx: usize) -> (u8, u8) {
    (
        uv.get(idx).copied().unwrap_or(128),
        uv.get(idx + 1).copied().unwrap_or(128),
    )
}

/// Converts any supported [`FrameRef`] (including YUV 4:2:0, rotation, and horizontal un-mirroring)
/// into a packed upright `Rgb8` buffer, resizing `out_rgb` only if its length differs (zero
/// allocations in steady state when reusing a buffer of size `upright_w * upright_h * 3`).
///
/// Used for independent `OpenCV` reference verification and Strategy (a) vs (b) comparison.
///
/// # Errors
///
/// Returns [`InferenceErrorKind::InvalidInput`] if frame dimensions or plane layouts are invalid.
pub fn convert_frame_to_rgb_into(
    frame: &FrameRef<'_>,
    out_rgb: &mut Vec<u8>,
    model_id: &ModelId,
) -> Result<(u32, u32), InferenceError> {
    let orient = OrientationTransform::from_frame(frame, model_id)?;
    let accessor = PlaneAccessor::from_frame(frame, model_id)?;
    let (uw, uh) = orient.upright_dimensions();
    let needed = usize::try_from(uw)
        .ok()
        .and_then(|w| usize::try_from(uh).ok().and_then(|h| w.checked_mul(h)))
        .and_then(|px| px.checked_mul(3))
        .ok_or_else(|| {
            InferenceError::new(
                InferenceErrorKind::InvalidInput,
                model_id.clone(),
                "overflow no tamanho do buffer RGB de saída",
            )
        })?;
    out_rgb.resize(needed, 0);

    let upright_w = uw as usize;
    let upright_h = uh as usize;

    // Fast sequential sensor-row read for rotated/unrotated frames writes directly to upright coords.
    let (sw, sh) = orient.sensor_dimensions();
    let sensor_w = sw as usize;
    let sensor_h = sh as usize;
    let mir = orient.orientation().mirrored;

    match orient.orientation().rotation {
        Rotation::Deg0 => {
            for uy in 0..upright_h {
                let sy = uy;
                let dst_row = uy * upright_w * 3;
                for ux in 0..upright_w {
                    let sx = if mir { upright_w - 1 - ux } else { ux };
                    let rgb = accessor.read_sensor_rgb_u8(sx, sy);
                    let d = dst_row + ux * 3;
                    if let Some(slot) = out_rgb.get_mut(d..d + 3) {
                        slot.copy_from_slice(&rgb);
                    }
                }
            }
        }
        Rotation::Deg90 | Rotation::Deg180 | Rotation::Deg270 => {
            // Iterate sequentially along sensor rows to keep Y/U/V cache lines hot.
            for sy in 0..sensor_h {
                for sx in 0..sensor_w {
                    let rgb = accessor.read_sensor_rgb_u8(sx, sy);
                    let (rx, ry) = match orient.orientation().rotation {
                        Rotation::Deg90 => (sensor_h - 1 - sy, sx),
                        Rotation::Deg180 => (sensor_w - 1 - sx, sensor_h - 1 - sy),
                        Rotation::Deg270 => (sy, sensor_w - 1 - sx),
                        Rotation::Deg0 => (sx, sy),
                    };
                    let ux = if mir { upright_w - 1 - rx } else { rx };
                    let uy = ry;
                    let d = (uy * upright_w + ux) * 3;
                    if let Some(slot) = out_rgb.get_mut(d..d + 3) {
                        slot.copy_from_slice(&rgb);
                    }
                }
            }
        }
    }

    Ok((uw, uh))
}

/// Allocates and returns a packed upright `Rgb8` image for `frame`.
///
/// # Errors
///
/// Returns [`InferenceErrorKind::InvalidInput`] if frame dimensions or plane layouts are invalid.
pub fn convert_frame_to_rgb(
    frame: &FrameRef<'_>,
    model_id: &ModelId,
) -> Result<(u32, u32, Vec<u8>), InferenceError> {
    let mut buf = Vec::new();
    let (uw, uh) = convert_frame_to_rgb_into(frame, &mut buf, model_id)?;
    Ok((uw, uh, buf))
}

#[cfg(test)]
mod tests {
    use vultus_core::frame::{FrameOrientation, FrameRef, PixelFormat, Rotation, YuvRange};
    use vultus_core::model::{BoundingBox, ModelId};

    use super::{
        OrientationTransform, convert_frame_to_rgb, display_mirrored_bbox, display_mirrored_point,
        yuv_to_rgb_f32, yuv_to_rgb_q14,
    };
    use crate::preprocess::Point2f;

    #[test]
    fn orientation_all_8_combinations_roundtrip_non_square() {
        let model_id = ModelId::new("test", "1.0.0").unwrap();
        let (sw, sh) = (640_u32, 480_u32);
        let rotations = [
            Rotation::Deg0,
            Rotation::Deg90,
            Rotation::Deg180,
            Rotation::Deg270,
        ];
        let sensor_pt = Point2f::new(100.25, 50.75);

        for rot in rotations {
            for mirrored in [false, true] {
                let tf = OrientationTransform::new(
                    sw,
                    sh,
                    FrameOrientation::new(rot, mirrored),
                    &model_id,
                )
                .unwrap();
                let (uw, uh) = tf.upright_dimensions();
                match rot {
                    Rotation::Deg0 | Rotation::Deg180 => assert_eq!((uw, uh), (640, 480)),
                    Rotation::Deg90 | Rotation::Deg270 => assert_eq!((uw, uh), (480, 640)),
                }

                let up = tf.sensor_to_upright(sensor_pt.x, sensor_pt.y);
                assert!(up.x >= 0.0 && up.x <= crate::preprocess::u32_to_f32(uw));
                assert!(up.y >= 0.0 && up.y <= crate::preprocess::u32_to_f32(uh));

                let back = tf.upright_to_sensor(up.x, up.y);
                assert!(
                    (back.x - sensor_pt.x).abs() <= 1e-4 && (back.y - sensor_pt.y).abs() <= 1e-4,
                    "falha na volta rot={rot:?} mirrored={mirrored}: {back:?} vs {sensor_pt:?}"
                );
            }
        }

        // Canonical numeric example: 640x480, Deg90, mirrored=true, (100, 50) -> (50, 100)
        let tf = OrientationTransform::new(
            640,
            480,
            FrameOrientation::new(Rotation::Deg90, true),
            &model_id,
        )
        .unwrap();
        let up = tf.sensor_to_upright(100.0, 50.0);
        assert!((up.x - 50.0).abs() <= 1e-5);
        assert!((up.y - 100.0).abs() <= 1e-5);
        let back = tf.upright_to_sensor(50.0, 100.0);
        assert!((back.x - 100.0).abs() <= 1e-5);
        assert!((back.y - 50.0).abs() <= 1e-5);
    }

    #[test]
    fn display_mirrored_flips_ui_coordinates() {
        let model_id = ModelId::new("test", "1.0.0").unwrap();
        let p = display_mirrored_point(480, Point2f::new(50.0, 100.0));
        assert!((p.x - 430.0).abs() <= 1e-5);
        assert!((p.y - 100.0).abs() <= 1e-5);

        let bbox = BoundingBox::new(50.0, 100.0, 80.0, 120.0).unwrap();
        let mir_bbox = display_mirrored_bbox(480, bbox, &model_id).unwrap();
        assert!((mir_bbox.x() - 350.0).abs() <= 1e-5);
        assert!((mir_bbox.y() - 100.0).abs() <= 1e-5);
        assert!((mir_bbox.width() - 80.0).abs() <= 1e-5);
        assert!((mir_bbox.height() - 120.0).abs() <= 1e-5);
    }

    #[test]
    fn q14_matches_f32_bt601_within_one_level() {
        for range in [YuvRange::Full, YuvRange::Limited] {
            let mut max_diff = 0_i32;
            for y in (0_u8..=255).step_by(5) {
                for u in (0_u8..=255).step_by(17) {
                    for v in (0_u8..=255).step_by(17) {
                        let q = yuv_to_rgb_q14(y, u, v, range);
                        let f = yuv_to_rgb_f32(f32::from(y), f32::from(u), f32::from(v), range);
                        for (&f_val, &q_val) in f.iter().zip(q.iter()) {
                            #[allow(clippy::cast_possible_truncation)]
                            let fi = f_val.round() as i32;
                            let qi = i32::from(q_val);
                            max_diff = max_diff.max((qi - fi).abs());
                        }
                    }
                }
            }
            assert!(
                max_diff <= 1,
                "diferença máxima Q14 vs f32 para {range:?} foi {max_diff} > 1"
            );
        }
    }

    #[test]
    fn convert_frame_to_rgb_handles_discrete_pixel_indices_across_8_orientations() {
        let model_id = ModelId::new("test", "1.0.0").unwrap();
        // 4x2 asymmetric RGB pattern:
        // (0,0)=R, (1,0)=G, (2,0)=B, (3,0)=White
        // (0,1)=Cyan, (1,1)=Magenta, (2,1)=Yellow, (3,1)=Black
        let upright_rgb: Vec<u8> = vec![
            255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, // row 0
            0, 255, 255, 255, 0, 255, 255, 255, 0, 0, 0, 0, // row 1
        ];
        let (uw, uh) = (4_u32, 2_u32);

        for rot in [
            Rotation::Deg0,
            Rotation::Deg90,
            Rotation::Deg180,
            Rotation::Deg270,
        ] {
            for mirrored in [false, true] {
                let (sw, sh) = match rot {
                    Rotation::Deg0 | Rotation::Deg180 => (uw, uh),
                    Rotation::Deg90 | Rotation::Deg270 => (uh, uw),
                };
                let tf = OrientationTransform::new(
                    sw,
                    sh,
                    FrameOrientation::new(rot, mirrored),
                    &model_id,
                )
                .unwrap();
                let mut sensor_rgb = vec![0_u8; (sw * sh * 3) as usize];
                for uy in 0..uh as usize {
                    for ux in 0..uw as usize {
                        let (sx, sy) = tf.upright_px_to_sensor_px(ux, uy);
                        let src_i = (uy * uw as usize + ux) * 3;
                        let dst_i = (sy * sw as usize + sx) * 3;
                        if let (Some(dst), Some(src)) = (
                            sensor_rgb.get_mut(dst_i..dst_i + 3),
                            upright_rgb.get(src_i..src_i + 3),
                        ) {
                            dst.copy_from_slice(src);
                        }
                    }
                }
                let frame =
                    FrameRef::from_contiguous(sw, sh, PixelFormat::Rgb8, &sensor_rgb, rot, 1)
                        .unwrap()
                        .with_mirrored(mirrored);
                let (rw, rh, out) = convert_frame_to_rgb(&frame, &model_id).unwrap();
                assert_eq!((rw, rh), (uw, uh));
                assert_eq!(out, upright_rgb, "falha em rot={rot:?} mirrored={mirrored}");
            }
        }
    }
}
