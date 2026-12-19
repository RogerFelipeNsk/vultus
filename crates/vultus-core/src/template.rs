//! Versioned biometric templates, quality-gated capture proof, and 1:1 comparison
//! (`REQ-TPL-004`, `REQ-TPL-005`, `REQ-ENR-002`, `REQ-PRV-003`).
//!
//! No type in this module retains raw camera frames or selfie images (`REQ-TPL-005`, ADR-0005 D2),
//! and no API performs 1:N search over template collections (`REQ-VER-005`).

use core::fmt;

use crate::error::{Error, ErrorCode};
use crate::frame::{FrameRef, PixelFormat};
use crate::model::{FaceDetection, FaceEmbedder, ModelId};
use crate::signals::{QualityAssessment, QualityGate, Similarity};

/// Magic header identifying serialized Vultus templates (`b"VLTT"`).
const TEMPLATE_MAGIC: [u8; 4] = *b"VLTT";
/// Binary element type marker for IEEE-754 `f32` little-endian embeddings.
const ELEMENT_TYPE_F32_LE: u8 = 0x01;
/// Maximum allowed UTF-8 byte length for `model_name` or `model_version` in v1.
const MAX_MODEL_STR_BYTES: usize = 255;

/// Binary template format version 1 (`REQ-TPL-004`).
pub const TEMPLATE_FORMAT_VERSION_V1: u16 = 1;
/// Maximum supported embedding vector dimension (`REQ-TPL-004`).
pub const MAX_EMBEDDING_DIM: u32 = 4096;

/// Proof that a specific frame passed a [`QualityGate`] for enrollment or extraction (`REQ-ENR-002`).
///
/// Stores only frame identity metadata (`timestamp_ns`, dimensions, pixel format) and the
/// [`QualityAssessment`]; never retains pixel buffers or selfie images (`REQ-TPL-005`).
///
/// # Type safety (`REQ-ENR-002`)
///
/// `AcceptedCapture` cannot be instantiated directly without passing [`AcceptedCapture::try_new`]:
///
/// ```compile_fail
/// use vultus_core::frame::PixelFormat;
/// use vultus_core::signals::{QualityAssessment, Score, SignalOrigin};
/// use vultus_core::template::AcceptedCapture;
///
/// let quality = QualityAssessment::new(Score::new(0.9).unwrap(), vec![], SignalOrigin::Heuristic);
/// let _forged = AcceptedCapture {
///     quality,
///     timestamp_ns: 1,
///     width: 64,
///     height: 64,
///     format: PixelFormat::Rgb8,
/// };
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct AcceptedCapture {
    quality: QualityAssessment,
    timestamp_ns: u64,
    width: u32,
    height: u32,
    format: PixelFormat,
}

impl AcceptedCapture {
    /// Validates `quality` against `gate` and binds the proof to `frame` identity (`REQ-ENR-002`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::CaptureQualityFailed`] if `gate.is_satisfied(&quality)` is `false`.
    pub fn try_new(
        quality: QualityAssessment,
        frame: &FrameRef<'_>,
        gate: &QualityGate,
    ) -> Result<Self, Error> {
        if !gate.is_satisfied(&quality) {
            return Err(Error::new(
                ErrorCode::CaptureQualityFailed,
                "captura reprovada no gate de qualidade; template não pode ser gerado",
            ));
        }

        Ok(Self {
            quality,
            timestamp_ns: frame.timestamp_ns(),
            width: frame.width(),
            height: frame.height(),
            format: frame.format(),
        })
    }

    /// Returns the approved quality assessment.
    #[must_use]
    pub const fn quality(&self) -> &QualityAssessment {
        &self.quality
    }

    /// Returns the monotonic timestamp of the approved frame.
    #[must_use]
    pub const fn timestamp_ns(&self) -> u64 {
        self.timestamp_ns
    }

    /// Returns the `(width, height)` dimensions of the approved frame.
    #[must_use]
    pub const fn frame_dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Returns the pixel format of the approved frame.
    #[must_use]
    pub const fn frame_format(&self) -> PixelFormat {
        self.format
    }
}

/// Versioned facial biometric template bound to its extractor [`ModelId`] (`REQ-TPL-004`,
/// `REQ-TPL-005`, `REQ-PRV-003`).
///
/// Contains only the format version, extractor model identifier, and embedding vector — never
/// stores original image/selfie bytes (`REQ-TPL-005`).
///
/// # Type safety (`REQ-ENR-002`)
///
/// Enrollment templates cannot be constructed directly without an [`AcceptedCapture`]:
///
/// ```compile_fail
/// use vultus_core::model::ModelId;
/// use vultus_core::template::Template;
///
/// let model = ModelId::new("stub", "1.0.0").unwrap();
/// let _forged = Template {
///     format_version: 1,
///     model,
///     embedding: vec![1.0, 0.0],
/// };
/// ```
#[derive(Clone, PartialEq)]
pub struct Template {
    format_version: u16,
    model: ModelId,
    embedding: Vec<f32>,
}

/// Redacted `Debug`: shows format version, model and dimension, never the embedding values.
impl fmt::Debug for Template {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Template")
            .field("format_version", &self.format_version)
            .field("model", &self.model)
            .field("dimension", &self.embedding.len())
            .finish_non_exhaustive()
    }
}

impl Template {
    /// Creates an enrollment [`Template`] from an [`AcceptedCapture`], extractor [`ModelId`], and
    /// embedding vector (`REQ-ENR-002`, `REQ-TPL-004`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidTemplate`] if the embedding is empty, exceeds
    /// [`MAX_EMBEDDING_DIM`], or contains non-finite values, or [`ErrorCode::ZeroNormEmbedding`] if
    /// the embedding has zero L2 norm.
    pub fn from_accepted_capture(
        _capture: &AcceptedCapture,
        model: ModelId,
        embedding: Vec<f32>,
    ) -> Result<Self, Error> {
        validate_embedding(&embedding)?;
        Ok(Self {
            format_version: TEMPLATE_FORMAT_VERSION_V1,
            model,
            embedding,
        })
    }

    /// Extracts a [`Template`] using `embedder` on the exact `frame` bound to `capture`
    /// (`REQ-ENR-002`, `REQ-TPL-004`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::FrameMismatch`] if `frame` does not match the frame identity recorded
    /// in `capture`, [`ErrorCode::InferenceFailed`] if `embedder` fails, or
    /// [`ErrorCode::InvalidTemplate`] / [`ErrorCode::ZeroNormEmbedding`] if the returned vector is
    /// invalid.
    pub fn extract(
        capture: &AcceptedCapture,
        embedder: &dyn FaceEmbedder,
        frame: &FrameRef<'_>,
        face: Option<&FaceDetection>,
    ) -> Result<Self, Error> {
        if frame.timestamp_ns() != capture.timestamp_ns()
            || frame.width() != capture.width
            || frame.height() != capture.height
            || frame.format() != capture.format
        {
            return Err(Error::new(
                ErrorCode::FrameMismatch,
                "frame fornecido para extração diverge da captura aprovada",
            ));
        }

        let embedding = embedder.embed(frame, face)?;
        Self::from_accepted_capture(capture, embedder.descriptor().id().clone(), embedding)
    }

    /// Encodes this template into the canonical versioned v1 binary representation
    /// (`docs/specs/template-format.md`, `REQ-TPL-004`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::TemplateFormatError`] if `format_version` is unsupported or field
    /// lengths exceed format limits.
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        if self.format_version != TEMPLATE_FORMAT_VERSION_V1 {
            return Err(Error::new(
                ErrorCode::TemplateFormatError,
                format!("versão de template não suportada: {}", self.format_version),
            ));
        }
        validate_embedding(&self.embedding)?;

        let name_bytes = self.model.name().as_bytes();
        let ver_bytes = self.model.version().as_bytes();
        let name_len = u16::try_from(name_bytes.len())
            .map_err(|_| Error::new(ErrorCode::TemplateFormatError, "nome do modelo excede u16"))?;
        let ver_len = u16::try_from(ver_bytes.len()).map_err(|_| {
            Error::new(
                ErrorCode::TemplateFormatError,
                "versão do modelo excede u16",
            )
        })?;
        let dim = u32::try_from(self.embedding.len())
            .map_err(|_| Error::new(ErrorCode::TemplateFormatError, "dimensão excede u32"))?;

        let total_len = 15usize
            .checked_add(name_bytes.len())
            .and_then(|n| n.checked_add(ver_bytes.len()))
            .and_then(|n| n.checked_add(self.embedding.len().saturating_mul(4)))
            .ok_or_else(|| Error::new(ErrorCode::TemplateFormatError, "overflow no tamanho"))?;

        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(&TEMPLATE_MAGIC);
        out.extend_from_slice(&self.format_version.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&ver_len.to_le_bytes());
        out.extend_from_slice(ver_bytes);
        out.push(ELEMENT_TYPE_F32_LE);
        out.extend_from_slice(&dim.to_le_bytes());
        for &val in &self.embedding {
            out.extend_from_slice(&val.to_le_bytes());
        }

        Ok(out)
    }

    /// Decodes a binary template strictly validating header, lengths, dimension bounds, and
    /// finite embedding values before allocating (`docs/specs/template-format.md`, `REQ-TPL-004`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::TemplateFormatError`] (or [`ErrorCode::ZeroNormEmbedding`] /
    /// [`ErrorCode::InvalidTemplate`]) on malformed, truncated, trailing, or unsupported data.
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut cursor = bytes;

        let magic = take_bytes(&mut cursor, 4, "magic")?;
        if magic != TEMPLATE_MAGIC {
            return Err(Error::new(
                ErrorCode::TemplateFormatError,
                "magic inválido no cabeçalho do template",
            ));
        }

        let format_version = read_u16_le(&mut cursor, "format_version")?;
        if format_version != TEMPLATE_FORMAT_VERSION_V1 {
            return Err(Error::new(
                ErrorCode::TemplateFormatError,
                format!("versão de formato desconhecida: {format_version}"),
            ));
        }

        let name_len = usize::from(read_u16_le(&mut cursor, "model_name_len")?);
        if name_len == 0 || name_len > MAX_MODEL_STR_BYTES {
            return Err(Error::new(
                ErrorCode::TemplateFormatError,
                format!("comprimento inválido de model_name: {name_len}"),
            ));
        }
        let name_bytes = take_bytes(&mut cursor, name_len, "model_name")?;
        let name = core::str::from_utf8(name_bytes).map_err(|_| {
            Error::new(
                ErrorCode::TemplateFormatError,
                "model_name não é UTF-8 válido",
            )
        })?;

        let ver_len = usize::from(read_u16_le(&mut cursor, "model_version_len")?);
        if ver_len == 0 || ver_len > MAX_MODEL_STR_BYTES {
            return Err(Error::new(
                ErrorCode::TemplateFormatError,
                format!("comprimento inválido de model_version: {ver_len}"),
            ));
        }
        let ver_bytes = take_bytes(&mut cursor, ver_len, "model_version")?;
        let version = core::str::from_utf8(ver_bytes).map_err(|_| {
            Error::new(
                ErrorCode::TemplateFormatError,
                "model_version não é UTF-8 válido",
            )
        })?;

        let model = ModelId::new(name, version)
            .map_err(|e| Error::new(ErrorCode::TemplateFormatError, e.message()))?;

        let elem_type = take_bytes(&mut cursor, 1, "element_type")?;
        if elem_type != [ELEMENT_TYPE_F32_LE] {
            return Err(Error::new(
                ErrorCode::TemplateFormatError,
                "tipo de elemento desconhecido no template",
            ));
        }

        let dim = read_u32_le(&mut cursor, "dimension")?;
        if dim == 0 || dim > MAX_EMBEDDING_DIM {
            return Err(Error::new(
                ErrorCode::TemplateFormatError,
                format!("dimensão fora do intervalo permitido [1, {MAX_EMBEDDING_DIM}]: {dim}"),
            ));
        }

        let dim_usize = usize::try_from(dim).map_err(|_| {
            Error::new(
                ErrorCode::TemplateFormatError,
                "dimensão excede capacidade da arquitetura",
            )
        })?;
        let payload_len = dim_usize.checked_mul(4).ok_or_else(|| {
            Error::new(
                ErrorCode::TemplateFormatError,
                "overflow ao calcular tamanho do embedding",
            )
        })?;

        let emb_bytes = take_bytes(&mut cursor, payload_len, "embedding")?;
        if !cursor.is_empty() {
            return Err(Error::new(
                ErrorCode::TemplateFormatError,
                format!(
                    "dados extras após o fim do template ({} bytes)",
                    cursor.len()
                ),
            ));
        }

        let mut embedding = Vec::with_capacity(dim_usize);
        let (chunks, _) = emb_bytes.as_chunks::<4>();
        for &arr in chunks {
            embedding.push(f32::from_le_bytes(arr));
        }

        validate_embedding(&embedding)
            .map_err(|e| Error::new(ErrorCode::TemplateFormatError, e.message()))?;

        Ok(Self {
            format_version,
            model,
            embedding,
        })
    }

    /// Returns the binary format version of this template.
    #[must_use]
    pub const fn format_version(&self) -> u16 {
        self.format_version
    }

    /// Returns the extractor [`ModelId`] bound to this template (`REQ-TPL-004`).
    #[must_use]
    pub const fn model(&self) -> &ModelId {
        &self.model
    }

    /// Returns the embedding vector dimension.
    #[must_use]
    pub fn dimension(&self) -> usize {
        self.embedding.len()
    }

    /// Returns the embedding slice.
    #[must_use]
    pub fn embedding(&self) -> &[f32] {
        &self.embedding
    }
}

/// Compares two templates 1:1 via cosine similarity (`REQ-TPL-004`, `REQ-VER-001`, `REQ-VER-005`).
///
/// # Errors
///
/// Returns [`ErrorCode::ModelMismatch`] if `enrolled.model() != probe.model()`,
/// [`ErrorCode::DimensionMismatch`] if embedding dimensions differ, or
/// [`ErrorCode::ZeroNormEmbedding`] / [`ErrorCode::InvalidTemplate`] if embeddings are invalid.
pub fn compare(enrolled: &Template, probe: &Template) -> Result<Similarity, Error> {
    if enrolled.model() != probe.model() {
        return Err(Error::new(
            ErrorCode::ModelMismatch,
            format!(
                "incompatibilidade de modelos na comparação: {} vs {}",
                enrolled.model(),
                probe.model()
            ),
        ));
    }

    if enrolled.dimension() != probe.dimension() {
        return Err(Error::new(
            ErrorCode::DimensionMismatch,
            format!(
                "incompatibilidade de dimensão: {} vs {}",
                enrolled.dimension(),
                probe.dimension()
            ),
        ));
    }

    let scale_a = max_abs(enrolled.embedding());
    let scale_b = max_abs(probe.embedding());
    if !scale_a.is_finite() || !scale_b.is_finite() || scale_a <= 0.0 || scale_b <= 0.0 {
        return Err(Error::new(
            ErrorCode::ZeroNormEmbedding,
            "não é possível comparar embedding com norma zero ou não finito",
        ));
    }

    let mut dot = 0.0_f32;
    let mut left_norm_sq = 0.0_f32;
    let mut right_norm_sq = 0.0_f32;

    for (&left, &right) in enrolled.embedding().iter().zip(probe.embedding().iter()) {
        if !left.is_finite() || !right.is_finite() {
            return Err(Error::new(
                ErrorCode::InvalidTemplate,
                "embedding contém valor não finito",
            ));
        }
        let unit_left = left / scale_a;
        let unit_right = right / scale_b;
        dot = unit_left.mul_add(unit_right, dot);
        left_norm_sq = unit_left.mul_add(unit_left, left_norm_sq);
        right_norm_sq = unit_right.mul_add(unit_right, right_norm_sq);
    }

    let denom = left_norm_sq.sqrt() * right_norm_sq.sqrt();
    if !denom.is_finite() || denom <= 0.0 {
        return Err(Error::new(
            ErrorCode::ZeroNormEmbedding,
            "norma do embedding inválida na comparação",
        ));
    }

    let raw = dot / denom;
    if !raw.is_finite() {
        return Err(Error::new(
            ErrorCode::InvalidSignalValue,
            "similaridade calculada não é finita",
        ));
    }

    // Tolerate tiny floating-point rounding drift around [-1.0, 1.0].
    let clamped = if (-1.000_1..=1.000_1).contains(&raw) {
        raw.clamp(-1.0, 1.0)
    } else {
        raw
    };

    Similarity::new(clamped)
}

fn max_abs(slice: &[f32]) -> f32 {
    let mut m = 0.0_f32;
    for &x in slice {
        let ax = x.abs();
        if ax > m {
            m = ax;
        }
    }
    m
}

fn validate_embedding(embedding: &[f32]) -> Result<(), Error> {
    if embedding.is_empty() {
        return Err(Error::new(
            ErrorCode::InvalidTemplate,
            "embedding não pode ser vazio",
        ));
    }
    if embedding.len() > MAX_EMBEDDING_DIM as usize {
        return Err(Error::new(
            ErrorCode::InvalidTemplate,
            format!("dimensão do embedding excede o teto {MAX_EMBEDDING_DIM}"),
        ));
    }
    for &v in embedding {
        if !v.is_finite() {
            return Err(Error::new(
                ErrorCode::InvalidTemplate,
                "embedding contém NaN ou infinito",
            ));
        }
    }
    let scale = max_abs(embedding);
    if !scale.is_finite() || scale <= 0.0 {
        return Err(Error::new(
            ErrorCode::ZeroNormEmbedding,
            "embedding com norma L2 igual a zero não é permitido",
        ));
    }
    Ok(())
}

fn take_bytes<'a>(cursor: &mut &'a [u8], len: usize, field: &str) -> Result<&'a [u8], Error> {
    let (head, tail) = cursor.split_at_checked(len).ok_or_else(|| {
        Error::new(
            ErrorCode::TemplateFormatError,
            format!("template truncado ao ler `{field}` (esperado {len} bytes)"),
        )
    })?;
    *cursor = tail;
    Ok(head)
}

fn read_u16_le(cursor: &mut &[u8], field: &str) -> Result<u16, Error> {
    let bytes = take_bytes(cursor, 2, field)?;
    let arr: [u8; 2] = bytes.try_into().map_err(|_| {
        Error::new(
            ErrorCode::TemplateFormatError,
            format!("tamanho inválido ao ler `{field}`"),
        )
    })?;
    Ok(u16::from_le_bytes(arr))
}

fn read_u32_le(cursor: &mut &[u8], field: &str) -> Result<u32, Error> {
    let bytes = take_bytes(cursor, 4, field)?;
    let arr: [u8; 4] = bytes.try_into().map_err(|_| {
        Error::new(
            ErrorCode::TemplateFormatError,
            format!("tamanho inválido ao ler `{field}`"),
        )
    })?;
    Ok(u32::from_le_bytes(arr))
}

#[cfg(test)]
mod tests {
    use super::{AcceptedCapture, MAX_EMBEDDING_DIM, Template, compare};
    use crate::capture::CaptureIssue;
    use crate::error::ErrorCode;
    use crate::frame::{FrameRef, PixelFormat, Rotation};
    use crate::model::{
        FaceDetection, FaceEmbedder, InferenceError, ModelDescriptor, ModelId, ModelTask,
    };
    use crate::signals::{QualityAssessment, QualityGate, Score, SignalOrigin};

    fn dummy_frame(ts: u64) -> FrameRef<'static> {
        static BUF: [u8; 4 * 4 * 3] = [0_u8; 4 * 4 * 3];
        FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &BUF, Rotation::Deg0, ts).unwrap()
    }

    fn approved_capture(frame: &FrameRef<'_>) -> AcceptedCapture {
        let gate = QualityGate::new(Score::new(0.7).unwrap());
        let qa = QualityAssessment::new(Score::new(0.9).unwrap(), vec![], SignalOrigin::Heuristic);
        AcceptedCapture::try_new(qa, frame, &gate).unwrap()
    }

    struct StubEmbedder {
        desc: ModelDescriptor,
        vec: Vec<f32>,
    }

    impl FaceEmbedder for StubEmbedder {
        fn descriptor(&self) -> &ModelDescriptor {
            &self.desc
        }

        fn embed(
            &self,
            _frame: &FrameRef<'_>,
            _face: Option<&FaceDetection>,
        ) -> Result<Vec<f32>, InferenceError> {
            Ok(self.vec.clone())
        }
    }

    #[test]
    fn accepted_capture_rejects_low_score_or_issues() {
        let frame = dummy_frame(100);
        let gate = QualityGate::new(Score::new(0.8).unwrap());

        let low =
            QualityAssessment::new(Score::new(0.79).unwrap(), vec![], SignalOrigin::Heuristic);
        assert_eq!(
            AcceptedCapture::try_new(low, &frame, &gate)
                .unwrap_err()
                .code(),
            ErrorCode::CaptureQualityFailed
        );

        let with_issue = QualityAssessment::new(
            Score::new(0.95).unwrap(),
            vec![CaptureIssue::GlareOrOcclusion],
            SignalOrigin::Heuristic,
        );
        assert_eq!(
            AcceptedCapture::try_new(with_issue, &frame, &gate)
                .unwrap_err()
                .code(),
            ErrorCode::CaptureQualityFailed
        );
    }

    #[test]
    fn extract_rejects_mismatched_frame() {
        let frame_ok = dummy_frame(100);
        let frame_other = dummy_frame(200);
        let capture = approved_capture(&frame_ok);
        let model = ModelId::new("stub", "1.0.0").unwrap();
        let embedder = StubEmbedder {
            desc: ModelDescriptor::new(model, ModelTask::FaceEmbedding, [1; 32], 112, 112).unwrap(),
            vec: vec![1.0, 0.0],
        };

        let err = Template::extract(&capture, &embedder, &frame_other, None).unwrap_err();
        assert_eq!(err.code(), ErrorCode::FrameMismatch);

        assert!(Template::extract(&capture, &embedder, &frame_ok, None).is_ok());
    }

    #[test]
    fn compare_rejects_model_or_dimension_mismatch() {
        let frame = dummy_frame(1);
        let cap = approved_capture(&frame);
        let m1 = ModelId::new("m1", "1.0.0").unwrap();
        let m2 = ModelId::new("m1", "2.0.0").unwrap();

        let t1 = Template::from_accepted_capture(&cap, m1.clone(), vec![1.0, 0.0]).unwrap();
        let t2 = Template::from_accepted_capture(&cap, m2, vec![1.0, 0.0]).unwrap();
        let t3 = Template::from_accepted_capture(&cap, m1, vec![1.0, 0.0, 0.0]).unwrap();

        assert_eq!(
            compare(&t1, &t2).unwrap_err().code(),
            ErrorCode::ModelMismatch
        );
        assert_eq!(
            compare(&t1, &t3).unwrap_err().code(),
            ErrorCode::DimensionMismatch
        );
    }

    #[test]
    fn decode_rejects_all_malformed_variants() {
        let frame = dummy_frame(1);
        let cap = approved_capture(&frame);
        let model = ModelId::new("vultus-stub-embedder", "1.0.0").unwrap();
        let tpl = Template::from_accepted_capture(&cap, model, vec![0.5, -0.5, 0.5, 0.5]).unwrap();
        let valid = tpl.encode().unwrap();

        // 1. Wrong magic
        let mut bad_magic = valid.clone();
        *bad_magic.get_mut(0).unwrap() = b'X';
        assert_eq!(
            Template::decode(&bad_magic).unwrap_err().code(),
            ErrorCode::TemplateFormatError
        );

        // 2. Unknown version
        let mut bad_ver = valid.clone();
        *bad_ver.get_mut(4).unwrap() = 2;
        assert_eq!(
            Template::decode(&bad_ver).unwrap_err().code(),
            ErrorCode::TemplateFormatError
        );

        // 3. Inconsistent string length (exceeds remaining bytes)
        let mut bad_len = valid.clone();
        *bad_len.get_mut(6).unwrap() = 200;
        assert_eq!(
            Template::decode(&bad_len).unwrap_err().code(),
            ErrorCode::TemplateFormatError
        );

        // 4. Truncated data
        assert_eq!(
            Template::decode(valid.get(..valid.len() - 1).unwrap())
                .unwrap_err()
                .code(),
            ErrorCode::TemplateFormatError
        );

        // 5. Trailing bytes
        let mut trailing = valid.clone();
        trailing.push(0xFF);
        assert_eq!(
            Template::decode(&trailing).unwrap_err().code(),
            ErrorCode::TemplateFormatError
        );

        // 6. Zero dimension and above MAX_EMBEDDING_DIM
        let dim_offset = 4 + 2 + 2 + "vultus-stub-embedder".len() + 2 + "1.0.0".len() + 1;
        let mut zero_dim = valid.clone();
        zero_dim
            .get_mut(dim_offset..dim_offset + 4)
            .unwrap()
            .copy_from_slice(&0_u32.to_le_bytes());
        assert_eq!(
            Template::decode(&zero_dim).unwrap_err().code(),
            ErrorCode::TemplateFormatError
        );

        let mut huge_dim = valid.clone();
        huge_dim
            .get_mut(dim_offset..dim_offset + 4)
            .unwrap()
            .copy_from_slice(&(MAX_EMBEDDING_DIM + 1).to_le_bytes());
        assert_eq!(
            Template::decode(&huge_dim).unwrap_err().code(),
            ErrorCode::TemplateFormatError
        );

        // 7. Non-finite float (NaN)
        let emb_offset = dim_offset + 4;
        let mut nan_emb = valid.clone();
        nan_emb
            .get_mut(emb_offset..emb_offset + 4)
            .unwrap()
            .copy_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(
            Template::decode(&nan_emb).unwrap_err().code(),
            ErrorCode::TemplateFormatError
        );

        // 8. Zero-norm embedding
        let mut zero_emb = valid;
        for b in zero_emb.get_mut(emb_offset..).unwrap() {
            *b = 0;
        }
        assert_eq!(
            Template::decode(&zero_emb).unwrap_err().code(),
            ErrorCode::TemplateFormatError
        );
    }
}
