//! Borrowed frame descriptors and stride/buffer validation (`REQ-CAP-002`).

use crate::error::{Error, ErrorCode};

/// Supported camera frame pixel layouts (`REQ-CAP-002`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PixelFormat {
    /// Semi-planar YUV 4:2:0 with interleaved `VU` chroma plane (Android Camera2/CameraX).
    Nv21,
    /// Semi-planar YUV 4:2:0 with interleaved `UV` chroma plane (iOS `CVPixelBuffer` `420v`/`420f`).
    Nv12,
    /// Planar YUV 4:2:0 (`Y`, `U`, `V` separate planes).
    I420,
    /// Generic 3-plane YUV 4:2:0 with per-plane row strides and chroma pixel strides
    /// (`1` or `2`), matching Android `ImageFormat.YUV_420_888`.
    Yuv420888,
    /// Packed 24-bit RGB (`R`, `G`, `B`).
    Rgb8,
    /// Packed 32-bit BGRA (`B`, `G`, `R`, `A`, common on iOS `CVPixelBuffer`).
    Bgra8,
}

/// YUV color value range used for BT.601 conversion to RGB (`REQ-CAP-002`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum YuvRange {
    /// Full 8-bit JFIF range (`Y, U, V in [0, 255]`; default on Android Camera2/CameraX).
    #[default]
    Full,
    /// Studio / video limited range (`Y in [16, 235]`, `U, V in [16, 240]`, ITU-R BT.601-7).
    Limited,
}

/// Frame orientation metadata: clockwise rotation to upright and buffer horizontal mirroring
/// (`REQ-CAP-002`).
///
/// Order of normalization from sensor buffer to upright real-scene coordinates:
/// 1. Rotate clockwise by `rotation` (`0°`, `90°`, `180°`, or `270°`) to make the frame upright.
/// 2. If `mirrored` is `true` (meaning the input buffer content is horizontally flipped relative
///    to the real scene, e.g. iOS `AVCaptureConnection.isVideoMirrored = true`), un-flip horizontally
///    in upright space so inference always observes the un-mirrored real scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FrameOrientation {
    /// Clockwise rotation degrees applied to bring sensor pixels upright.
    pub rotation: Rotation,
    /// Whether the input buffer content is horizontally mirrored relative to the real scene.
    pub mirrored: bool,
}

impl FrameOrientation {
    /// Creates a new [`FrameOrientation`].
    #[must_use]
    pub const fn new(rotation: Rotation, mirrored: bool) -> Self {
        Self { rotation, mirrored }
    }
}

/// Clockwise rotation degrees applied to normalize sensor orientation (`REQ-CAP-002`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Rotation {
    /// 0 degrees (upright).
    #[default]
    Deg0,
    /// 90 degrees clockwise.
    Deg90,
    /// 180 degrees clockwise.
    Deg180,
    /// 270 degrees clockwise.
    Deg270,
}

impl Rotation {
    /// Returns the rotation angle in degrees (`0`, `90`, `180`, or `270`).
    #[must_use]
    pub const fn degrees(self) -> u16 {
        match self {
            Self::Deg0 => 0,
            Self::Deg90 => 90,
            Self::Deg180 => 180,
            Self::Deg270 => 270,
        }
    }

    /// Parses a rotation angle in degrees (`0`, `90`, `180`, or `270`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidFrame`] if `degrees` is not one of `0`, `90`, `180`, `270`.
    pub fn from_degrees(degrees: u16) -> Result<Self, Error> {
        match degrees {
            0 => Ok(Self::Deg0),
            90 => Ok(Self::Deg90),
            180 => Ok(Self::Deg180),
            270 => Ok(Self::Deg270),
            _ => Err(Error::new(
                ErrorCode::InvalidFrame,
                format!("rotação inválida: {degrees}° (esperado 0, 90, 180 ou 270)"),
            )),
        }
    }
}

/// Zero-copy borrowed plane buffers with per-plane row strides (`REQ-CAP-002`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramePlanes<'a> {
    /// Single packed plane (`Rgb8` or `Bgra8`).
    Packed {
        /// Borrowed pixel buffer.
        data: &'a [u8],
        /// Bytes between consecutive rows (`>= width * bytes_per_pixel`).
        row_stride: usize,
    },
    /// Semi-planar YUV 4:2:0 (`Nv21`).
    SemiPlanar {
        /// Luma (`Y`) plane.
        y: &'a [u8],
        /// Stride in bytes for `y` (`>= width`).
        y_stride: usize,
        /// Interleaved chroma (`VU`) plane.
        uv: &'a [u8],
        /// Stride in bytes for `uv` (`>= width`).
        uv_stride: usize,
    },
    /// Planar YUV 4:2:0 (`I420`).
    Planar {
        /// Luma (`Y`) plane.
        y: &'a [u8],
        /// Stride in bytes for `y` (`>= width`).
        y_stride: usize,
        /// `U` chroma plane.
        u: &'a [u8],
        /// Stride in bytes for `u` (`>= width / 2`).
        u_stride: usize,
        /// `V` chroma plane.
        v: &'a [u8],
        /// Stride in bytes for `v` (`>= width / 2`).
        v_stride: usize,
    },
    /// Generic 3-plane YUV 4:2:0 with per-plane row strides and chroma pixel strides (`Yuv420888`).
    ///
    /// Matches Android `ImageFormat.YUV_420_888`: `Y` has implicit `pixel_stride = 1`, while
    /// `U` and `V` support `pixel_stride` of `1` (planar) or `2` (interleaved/overlapping).
    Yuv420 {
        /// Luma (`Y`) plane (`pixel_stride = 1`).
        y: &'a [u8],
        /// Stride in bytes for `y` (`>= width`).
        y_stride: usize,
        /// `U` (`Cb`) chroma plane.
        u: &'a [u8],
        /// Stride in bytes between consecutive `U` rows.
        u_stride: usize,
        /// Distance in bytes between consecutive `U` samples in the same row (`1` or `2`).
        u_pixel_stride: usize,
        /// `V` (`Cr`) chroma plane.
        v: &'a [u8],
        /// Stride in bytes between consecutive `V` rows.
        v_stride: usize,
        /// Distance in bytes between consecutive `V` samples in the same row (`1` or `2`).
        v_pixel_stride: usize,
    },
}

/// Validated zero-copy reference to a single camera frame (`REQ-CAP-002`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRef<'a> {
    width: u32,
    height: u32,
    format: PixelFormat,
    planes: FramePlanes<'a>,
    rotation: Rotation,
    mirrored: bool,
    yuv_range: YuvRange,
    timestamp_ns: u64,
}

impl<'a> FrameRef<'a> {
    /// Constructs a validated [`FrameRef`] from explicit plane slices and strides.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidFrame`] if dimensions are zero, odd for YUV 4:2:0,
    /// `planes` does not match `format`, strides are smaller than row bytes, or plane slices
    /// are shorter than required.
    pub fn from_planes(
        width: u32,
        height: u32,
        format: PixelFormat,
        planes: FramePlanes<'a>,
        rotation: Rotation,
        timestamp_ns: u64,
    ) -> Result<Self, Error> {
        let (w, h) = validate_dimensions(width, height, format)?;

        match (format, &planes) {
            (PixelFormat::Rgb8, FramePlanes::Packed { data, row_stride }) => {
                let row_bytes = w.checked_mul(3).ok_or_else(|| {
                    Error::new(ErrorCode::InvalidFrame, "overflow ao calcular row_bytes")
                })?;
                validate_plane(data.len(), row_bytes, h, *row_stride, "rgb8")?;
            }
            (PixelFormat::Bgra8, FramePlanes::Packed { data, row_stride }) => {
                let row_bytes = w.checked_mul(4).ok_or_else(|| {
                    Error::new(ErrorCode::InvalidFrame, "overflow ao calcular row_bytes")
                })?;
                validate_plane(data.len(), row_bytes, h, *row_stride, "bgra8")?;
            }
            (
                PixelFormat::Nv21 | PixelFormat::Nv12,
                FramePlanes::SemiPlanar {
                    y,
                    y_stride,
                    uv,
                    uv_stride,
                },
            ) => {
                validate_plane(y.len(), w, h, *y_stride, "semi_planar.y")?;
                validate_plane(uv.len(), w, h / 2, *uv_stride, "semi_planar.uv")?;
            }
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
            ) => {
                let cw = w / 2;
                let ch = h / 2;
                validate_plane(y.len(), w, h, *y_stride, "i420.y")?;
                validate_plane(u.len(), cw, ch, *u_stride, "i420.u")?;
                validate_plane(v.len(), cw, ch, *v_stride, "i420.v")?;
            }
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
            ) => {
                let cw = w / 2;
                let ch = h / 2;
                validate_plane(y.len(), w, h, *y_stride, "yuv420_888.y")?;
                validate_strided_plane(
                    u.len(),
                    cw,
                    ch,
                    *u_stride,
                    *u_pixel_stride,
                    "yuv420_888.u",
                )?;
                validate_strided_plane(
                    v.len(),
                    cw,
                    ch,
                    *v_stride,
                    *v_pixel_stride,
                    "yuv420_888.v",
                )?;
            }
            _ => {
                return Err(Error::new(
                    ErrorCode::InvalidFrame,
                    "layout de planos incompatível com o PixelFormat informado",
                ));
            }
        }

        Ok(Self {
            width,
            height,
            format,
            planes,
            rotation,
            mirrored: false,
            yuv_range: YuvRange::Full,
            timestamp_ns,
        })
    }

    /// Constructs a validated [`FrameRef`] from a tightly packed contiguous buffer.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidFrame`] if dimensions are invalid or `data` is smaller
    /// than the tightly packed size for `format`.
    pub fn from_contiguous(
        width: u32,
        height: u32,
        format: PixelFormat,
        data: &'a [u8],
        rotation: Rotation,
        timestamp_ns: u64,
    ) -> Result<Self, Error> {
        let (width_px, height_px) = validate_dimensions(width, height, format)?;

        let planes = match format {
            PixelFormat::Rgb8 => {
                let row_stride = width_px.checked_mul(3).ok_or_else(|| {
                    Error::new(ErrorCode::InvalidFrame, "overflow em stride Rgb8")
                })?;
                FramePlanes::Packed { data, row_stride }
            }
            PixelFormat::Bgra8 => {
                let row_stride = width_px.checked_mul(4).ok_or_else(|| {
                    Error::new(ErrorCode::InvalidFrame, "overflow em stride Bgra8")
                })?;
                FramePlanes::Packed { data, row_stride }
            }
            PixelFormat::Nv21 | PixelFormat::Nv12 => {
                let y_len = width_px.checked_mul(height_px).ok_or_else(|| {
                    Error::new(ErrorCode::InvalidFrame, "overflow em plano Y semi-planar")
                })?;
                let (y_plane, uv_plane) = data.split_at_checked(y_len).ok_or_else(|| {
                    Error::new(
                        ErrorCode::InvalidFrame,
                        "buffer semi-planar menor que o tamanho do plano Y",
                    )
                })?;
                FramePlanes::SemiPlanar {
                    y: y_plane,
                    y_stride: width_px,
                    uv: uv_plane,
                    uv_stride: width_px,
                }
            }
            PixelFormat::I420 => {
                let y_len = width_px.checked_mul(height_px).ok_or_else(|| {
                    Error::new(ErrorCode::InvalidFrame, "overflow em plano Y de I420")
                })?;
                let chroma_len = (width_px / 2).checked_mul(height_px / 2).ok_or_else(|| {
                    Error::new(ErrorCode::InvalidFrame, "overflow em planos UV de I420")
                })?;
                let (y_plane, rest) = data.split_at_checked(y_len).ok_or_else(|| {
                    Error::new(
                        ErrorCode::InvalidFrame,
                        "buffer I420 menor que o tamanho do plano Y",
                    )
                })?;
                let (u_plane, v_plane) = rest.split_at_checked(chroma_len).ok_or_else(|| {
                    Error::new(
                        ErrorCode::InvalidFrame,
                        "buffer I420 menor que o tamanho do plano U",
                    )
                })?;
                FramePlanes::Planar {
                    y: y_plane,
                    y_stride: width_px,
                    u: u_plane,
                    u_stride: width_px / 2,
                    v: v_plane,
                    v_stride: width_px / 2,
                }
            }
            PixelFormat::Yuv420888 => {
                let y_len = width_px.checked_mul(height_px).ok_or_else(|| {
                    Error::new(ErrorCode::InvalidFrame, "overflow em plano Y de Yuv420888")
                })?;
                let chroma_len = (width_px / 2).checked_mul(height_px / 2).ok_or_else(|| {
                    Error::new(
                        ErrorCode::InvalidFrame,
                        "overflow em planos UV de Yuv420888",
                    )
                })?;
                let (y_plane, rest) = data.split_at_checked(y_len).ok_or_else(|| {
                    Error::new(
                        ErrorCode::InvalidFrame,
                        "buffer Yuv420888 menor que o tamanho do plano Y",
                    )
                })?;
                let (u_plane, v_plane) = rest.split_at_checked(chroma_len).ok_or_else(|| {
                    Error::new(
                        ErrorCode::InvalidFrame,
                        "buffer Yuv420888 menor que o tamanho do plano U",
                    )
                })?;
                FramePlanes::Yuv420 {
                    y: y_plane,
                    y_stride: width_px,
                    u: u_plane,
                    u_stride: width_px / 2,
                    u_pixel_stride: 1,
                    v: v_plane,
                    v_stride: width_px / 2,
                    v_pixel_stride: 1,
                }
            }
        };

        Self::from_planes(width, height, format, planes, rotation, timestamp_ns)
    }

    /// Marks whether the input buffer content is horizontally mirrored relative to the real scene.
    #[must_use]
    pub const fn with_mirrored(mut self, mirrored: bool) -> Self {
        self.mirrored = mirrored;
        self
    }

    /// Sets both rotation and horizontal mirror flag from a [`FrameOrientation`].
    #[must_use]
    pub const fn with_orientation(mut self, orientation: FrameOrientation) -> Self {
        self.rotation = orientation.rotation;
        self.mirrored = orientation.mirrored;
        self
    }

    /// Sets the [`YuvRange`] used when converting YUV 4:2:0 planes to RGB.
    #[must_use]
    pub const fn with_yuv_range(mut self, yuv_range: YuvRange) -> Self {
        self.yuv_range = yuv_range;
        self
    }

    /// Returns frame width in pixels (in sensor buffer orientation).
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Returns frame height in pixels (in sensor buffer orientation).
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Returns upright frame dimensions `(width, height)` after applying [`Rotation`].
    #[must_use]
    pub const fn upright_dimensions(&self) -> (u32, u32) {
        match self.rotation {
            Rotation::Deg0 | Rotation::Deg180 => (self.width, self.height),
            Rotation::Deg90 | Rotation::Deg270 => (self.height, self.width),
        }
    }

    /// Returns frame pixel format.
    #[must_use]
    pub const fn format(&self) -> PixelFormat {
        self.format
    }

    /// Returns clockwise sensor rotation.
    #[must_use]
    pub const fn rotation(&self) -> Rotation {
        self.rotation
    }

    /// Returns `true` if the input buffer content is horizontally mirrored relative to the real scene.
    #[must_use]
    pub const fn is_mirrored(&self) -> bool {
        self.mirrored
    }

    /// Returns combined [`FrameOrientation`] (`rotation` + `mirrored`).
    #[must_use]
    pub const fn orientation(&self) -> FrameOrientation {
        FrameOrientation {
            rotation: self.rotation,
            mirrored: self.mirrored,
        }
    }

    /// Returns the YUV color range configured for this frame (`YuvRange::Full` by default).
    #[must_use]
    pub const fn yuv_range(&self) -> YuvRange {
        self.yuv_range
    }

    /// Returns monotonic frame timestamp in nanoseconds.
    #[must_use]
    pub const fn timestamp_ns(&self) -> u64 {
        self.timestamp_ns
    }

    /// Returns validated plane references.
    #[must_use]
    pub const fn planes(&self) -> &FramePlanes<'a> {
        &self.planes
    }
}

fn validate_dimensions(
    width: u32,
    height: u32,
    format: PixelFormat,
) -> Result<(usize, usize), Error> {
    if width == 0 || height == 0 {
        return Err(Error::new(
            ErrorCode::InvalidFrame,
            "largura e altura do frame devem ser maiores que zero",
        ));
    }

    if matches!(
        format,
        PixelFormat::Nv21 | PixelFormat::Nv12 | PixelFormat::I420 | PixelFormat::Yuv420888
    ) && (!width.is_multiple_of(2) || !height.is_multiple_of(2))
    {
        return Err(Error::new(
            ErrorCode::InvalidFrame,
            "formatos YUV 4:2:0 exigem largura e altura pares",
        ));
    }

    let w = usize::try_from(width).map_err(|_| {
        Error::new(
            ErrorCode::InvalidFrame,
            "largura excede limite da arquitetura",
        )
    })?;
    let h = usize::try_from(height).map_err(|_| {
        Error::new(
            ErrorCode::InvalidFrame,
            "altura excede limite da arquitetura",
        )
    })?;

    Ok((w, h))
}

fn validate_plane(
    data_len: usize,
    row_bytes: usize,
    rows: usize,
    row_stride: usize,
    plane_name: &str,
) -> Result<(), Error> {
    if row_stride < row_bytes {
        return Err(Error::new(
            ErrorCode::InvalidFrame,
            format!("stride insuficiente no plano {plane_name}: {row_stride} < {row_bytes}"),
        ));
    }

    let min_len = rows
        .checked_sub(1)
        .and_then(|r| r.checked_mul(row_stride))
        .and_then(|prefix| prefix.checked_add(row_bytes))
        .ok_or_else(|| {
            Error::new(
                ErrorCode::InvalidFrame,
                format!("overflow ao validar tamanho do plano {plane_name}"),
            )
        })?;

    if data_len < min_len {
        return Err(Error::new(
            ErrorCode::InvalidFrame,
            format!("buffer curto no plano {plane_name}: {data_len} < {min_len}"),
        ));
    }

    Ok(())
}

fn validate_strided_plane(
    data_len: usize,
    samples_per_row: usize,
    rows: usize,
    row_stride: usize,
    pixel_stride: usize,
    plane_name: &str,
) -> Result<(), Error> {
    if pixel_stride != 1 && pixel_stride != 2 {
        return Err(Error::new(
            ErrorCode::InvalidFrame,
            format!(
                "pixel_stride inválido no plano {plane_name}: {pixel_stride} (esperado 1 ou 2)"
            ),
        ));
    }

    let row_span = samples_per_row
        .checked_sub(1)
        .and_then(|c| c.checked_mul(pixel_stride))
        .and_then(|s| s.checked_add(1))
        .ok_or_else(|| {
            Error::new(
                ErrorCode::InvalidFrame,
                format!("overflow ao calcular span da linha no plano {plane_name}"),
            )
        })?;

    validate_plane(data_len, row_span, rows, row_stride, plane_name)
}

#[cfg(test)]
mod tests {
    use super::{FrameOrientation, FramePlanes, FrameRef, PixelFormat, Rotation, YuvRange};
    use crate::error::ErrorCode;

    #[test]
    fn validates_all_supported_formats() {
        let rgb = vec![0_u8; 4 * 4 * 3];
        let f_rgb =
            FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &rgb, Rotation::Deg0, 10).unwrap();
        assert_eq!(f_rgb.width(), 4);
        assert_eq!(f_rgb.format(), PixelFormat::Rgb8);
        assert!(!f_rgb.is_mirrored());
        assert_eq!(f_rgb.yuv_range(), YuvRange::Full);
        assert_eq!(f_rgb.upright_dimensions(), (4, 4));

        let bgra = vec![0_u8; 4 * 4 * 4];
        assert!(
            FrameRef::from_contiguous(4, 4, PixelFormat::Bgra8, &bgra, Rotation::Deg90, 20).is_ok()
        );

        let nv21 = vec![0_u8; 4 * 4 + (4 * 4) / 2];
        assert!(
            FrameRef::from_contiguous(4, 4, PixelFormat::Nv21, &nv21, Rotation::Deg180, 30).is_ok()
        );

        let nv12 = vec![0_u8; 4 * 4 + (4 * 4) / 2];
        assert!(
            FrameRef::from_contiguous(4, 4, PixelFormat::Nv12, &nv12, Rotation::Deg90, 35).is_ok()
        );

        let i420 = vec![0_u8; 4 * 4 + 2 * ((4 / 2) * (4 / 2))];
        assert!(
            FrameRef::from_contiguous(4, 4, PixelFormat::I420, &i420, Rotation::Deg270, 40).is_ok()
        );

        assert!(
            FrameRef::from_contiguous(4, 4, PixelFormat::Yuv420888, &i420, Rotation::Deg0, 50)
                .is_ok()
        );
    }

    #[test]
    fn accepts_overlapping_android_yuv_420_888_without_copy() {
        // 6x4 frame: y_stride=8, uv_stride=8, pixel_stride=2, overlapping VU buffer.
        // cw = 3, ch = 2, row_span = (3 - 1)*2 + 1 = 5 bytes; min_len = 1*8 + 5 = 13 bytes.
        let y = [128_u8; 4 * 8];
        let uv_shared = [90_u8; 2 * 8]; // 16 bytes
        let u_view = uv_shared.get(1..14).unwrap(); // len 13 (starts at index 1, ends at last U sample!)
        let v_view = uv_shared.get(0..13).unwrap(); // len 13 (starts at index 0, ends at last V sample!)

        let frame = FrameRef::from_planes(
            6,
            4,
            PixelFormat::Yuv420888,
            FramePlanes::Yuv420 {
                y: &y,
                y_stride: 8,
                u: u_view,
                u_stride: 8,
                u_pixel_stride: 2,
                v: v_view,
                v_stride: 8,
                v_pixel_stride: 2,
            },
            Rotation::Deg90,
            99,
        )
        .unwrap()
        .with_orientation(FrameOrientation::new(Rotation::Deg90, true))
        .with_yuv_range(YuvRange::Limited);

        assert_eq!(frame.upright_dimensions(), (4, 6));
        assert!(frame.is_mirrored());
        assert_eq!(frame.yuv_range(), YuvRange::Limited);
        assert_eq!(
            frame.orientation(),
            FrameOrientation::new(Rotation::Deg90, true)
        );
    }

    #[test]
    fn rejects_invalid_frames_without_panicking() {
        let buf = vec![0_u8; 100];

        let zero = FrameRef::from_contiguous(0, 4, PixelFormat::Rgb8, &buf, Rotation::Deg0, 0);
        assert_eq!(zero.unwrap_err().code(), ErrorCode::InvalidFrame);

        let odd_yuv = FrameRef::from_contiguous(3, 4, PixelFormat::Nv21, &buf, Rotation::Deg0, 0);
        assert_eq!(odd_yuv.unwrap_err().code(), ErrorCode::InvalidFrame);

        let bad_stride = FrameRef::from_planes(
            4,
            4,
            PixelFormat::Rgb8,
            FramePlanes::Packed {
                data: &buf,
                row_stride: 11,
            },
            Rotation::Deg0,
            0,
        );
        assert_eq!(bad_stride.unwrap_err().code(), ErrorCode::InvalidFrame);

        let bad_pixel_stride = FrameRef::from_planes(
            4,
            4,
            PixelFormat::Yuv420888,
            FramePlanes::Yuv420 {
                y: &buf,
                y_stride: 4,
                u: &buf,
                u_stride: 4,
                u_pixel_stride: 3,
                v: &buf,
                v_stride: 4,
                v_pixel_stride: 2,
            },
            Rotation::Deg0,
            0,
        );
        assert_eq!(
            bad_pixel_stride.unwrap_err().code(),
            ErrorCode::InvalidFrame
        );

        let short_yuv_u = FrameRef::from_planes(
            6,
            4,
            PixelFormat::Yuv420888,
            FramePlanes::Yuv420 {
                y: &buf,
                y_stride: 6,
                u: buf.get(..12).unwrap(), // needs 1*6 + (3-1)*2 + 1 = 11; let's test stride=8 -> needs 13
                u_stride: 8,
                u_pixel_stride: 2,
                v: &buf,
                v_stride: 8,
                v_pixel_stride: 2,
            },
            Rotation::Deg0,
            0,
        );
        assert_eq!(short_yuv_u.unwrap_err().code(), ErrorCode::InvalidFrame);

        let short = FrameRef::from_contiguous(
            4,
            4,
            PixelFormat::Bgra8,
            buf.get(..10).unwrap(),
            Rotation::Deg0,
            0,
        );
        assert_eq!(short.unwrap_err().code(), ErrorCode::InvalidFrame);

        let mismatch = FrameRef::from_planes(
            4,
            4,
            PixelFormat::Nv21,
            FramePlanes::Packed {
                data: &buf,
                row_stride: 12,
            },
            Rotation::Deg0,
            0,
        );
        assert_eq!(mismatch.unwrap_err().code(), ErrorCode::InvalidFrame);

        assert_eq!(
            Rotation::from_degrees(45).unwrap_err().code(),
            ErrorCode::InvalidFrame
        );
        assert_eq!(Rotation::Deg180.degrees(), 180);
    }
}
