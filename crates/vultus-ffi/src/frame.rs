//! Safe frame descriptor validation and mapping to `vultus_core::frame::FrameRef` (`REQ-CAP-002`).

use vultus_core::error::ErrorCode;
use vultus_core::frame::{
    FrameOrientation, FramePlanes, FrameRef, PixelFormat, Rotation, YuvRange,
};

use crate::error::FfiError;

/// Pixel format codes shared across C ABI and Android JNI (`REQ-CAP-002`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum PixelFormatCode {
    /// Semi-planar YUV 4:2:0 (`VU` interleaved).
    Nv21 = 0,
    /// Semi-planar YUV 4:2:0 (`UV` interleaved).
    Nv12 = 1,
    /// Planar YUV 4:2:0 (`Y`, `U`, `V` contiguous).
    I420 = 2,
    /// Android `ImageFormat.YUV_420_888`.
    Yuv420888 = 3,
    /// Packed 24-bit RGB.
    Rgb8 = 4,
    /// Packed 32-bit BGRA.
    Bgra8 = 5,
}

impl PixelFormatCode {
    /// Decodes a raw integer pixel format code.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidFrame`] if `raw` does not match a known layout.
    pub fn from_u32(raw: u32) -> Result<Self, FfiError> {
        match raw {
            0 => Ok(Self::Nv21),
            1 => Ok(Self::Nv12),
            2 => Ok(Self::I420),
            3 => Ok(Self::Yuv420888),
            4 => Ok(Self::Rgb8),
            5 => Ok(Self::Bgra8),
            _ => Err(FfiError::new(
                ErrorCode::InvalidFrame,
                format!("formato de pixel inválido: {raw}"),
            )),
        }
    }

    /// Converts to [`PixelFormat`].
    #[must_use]
    pub const fn to_core(self) -> PixelFormat {
        match self {
            Self::Nv21 => PixelFormat::Nv21,
            Self::Nv12 => PixelFormat::Nv12,
            Self::I420 => PixelFormat::I420,
            Self::Yuv420888 => PixelFormat::Yuv420888,
            Self::Rgb8 => PixelFormat::Rgb8,
            Self::Bgra8 => PixelFormat::Bgra8,
        }
    }
}

/// YUV color range codes shared across C ABI and Android JNI (`REQ-CAP-002`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum YuvRangeCode {
    /// Full JFIF `[0, 255]` range.
    Full = 0,
    /// Video/studio BT.601 limited range.
    Limited = 1,
}

impl YuvRangeCode {
    /// Decodes a raw integer YUV range code.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidFrame`] if `raw` is not `0` (`Full`) or `1` (`Limited`).
    pub fn from_u32(raw: u32) -> Result<Self, FfiError> {
        match raw {
            0 => Ok(Self::Full),
            1 => Ok(Self::Limited),
            _ => Err(FfiError::new(
                ErrorCode::InvalidFrame,
                format!("faixa YUV inválida: {raw}"),
            )),
        }
    }

    /// Converts to [`YuvRange`].
    #[must_use]
    pub const fn to_core(self) -> YuvRange {
        match self {
            Self::Full => YuvRange::Full,
            Self::Limited => YuvRange::Limited,
        }
    }
}

/// Borrowed plane slices and layout metadata validated before entering `vultus-infer` (`REQ-CAP-002`).
pub struct FrameInput<'a> {
    /// Frame width in sensor coordinates.
    pub width: u32,
    /// Frame height in sensor coordinates.
    pub height: u32,
    /// Pixel format code.
    pub pixel_format: u32,
    /// YUV range code.
    pub yuv_range: u32,
    /// Clockwise rotation degrees (`0`, `90`, `180`, `270`).
    pub rotation_degrees: u16,
    /// Whether the sensor buffer is horizontally mirrored relative to the real scene.
    pub mirrored: bool,
    /// Capture timestamp in nanoseconds.
    pub timestamp_ns: u64,
    /// Primary plane (`Y` for YUV formats, packed buffer for `Rgb8`/`Bgra8`).
    pub y_plane: &'a [u8],
    /// Row stride in bytes for `y_plane`.
    pub y_stride: usize,
    /// Secondary plane (`U` for planar/YUV420, interleaved `UV`/`VU` for semi-planar).
    pub u_plane: &'a [u8],
    /// Row stride in bytes for `u_plane`.
    pub u_stride: usize,
    /// Pixel stride in bytes for `u_plane` (used by `Yuv420888`).
    pub u_pixel_stride: usize,
    /// Tertiary plane (`V` for `I420`/`Yuv420888`).
    pub v_plane: &'a [u8],
    /// Row stride in bytes for `v_plane`.
    pub v_stride: usize,
    /// Pixel stride in bytes for `v_plane` (used by `Yuv420888`).
    pub v_pixel_stride: usize,
}

/// Validates and builds a zero-copy borrowed [`FrameRef`] (`REQ-CAP-002`).
///
/// # Errors
///
/// Returns [`ErrorCode::InvalidFrame`] if any format, rotation, stride, dimension, or buffer
/// length invariant fails.
pub fn build_frame_ref<'a>(input: &FrameInput<'a>) -> Result<FrameRef<'a>, FfiError> {
    let format = PixelFormatCode::from_u32(input.pixel_format)?.to_core();
    let range = YuvRangeCode::from_u32(input.yuv_range)?.to_core();
    let rotation = Rotation::from_degrees(input.rotation_degrees).map_err(FfiError::from)?;

    let planes = match format {
        PixelFormat::Rgb8 | PixelFormat::Bgra8 => FramePlanes::Packed {
            data: input.y_plane,
            row_stride: input.y_stride,
        },
        PixelFormat::Nv21 | PixelFormat::Nv12 => FramePlanes::SemiPlanar {
            y: input.y_plane,
            y_stride: input.y_stride,
            uv: input.u_plane,
            uv_stride: input.u_stride,
        },
        PixelFormat::I420 => FramePlanes::Planar {
            y: input.y_plane,
            y_stride: input.y_stride,
            u: input.u_plane,
            u_stride: input.u_stride,
            v: input.v_plane,
            v_stride: input.v_stride,
        },
        PixelFormat::Yuv420888 => FramePlanes::Yuv420 {
            y: input.y_plane,
            y_stride: input.y_stride,
            u: input.u_plane,
            u_stride: input.u_stride,
            u_pixel_stride: input.u_pixel_stride,
            v: input.v_plane,
            v_stride: input.v_stride,
            v_pixel_stride: input.v_pixel_stride,
        },
        _ => {
            return Err(FfiError::new(
                ErrorCode::InvalidFrame,
                "formato de pixel não suportado",
            ));
        }
    };

    let frame = FrameRef::from_planes(
        input.width,
        input.height,
        format,
        planes,
        rotation,
        input.timestamp_ns,
    )
    .map_err(FfiError::from)?
    .with_orientation(FrameOrientation::new(rotation, input.mirrored))
    .with_yuv_range(range);

    Ok(frame)
}
