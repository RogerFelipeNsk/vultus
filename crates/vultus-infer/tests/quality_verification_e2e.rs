//! Offline `PoC` end-to-end tests for facial quality assessment (`ediffiqa-tiny-2024jun`),
//! quality-gated capture before extraction (`QualityGate` + `AcceptedCapture` + `Template::extract`),
//! and ephemeral 1:1 verification (`InMemoryEnrollmentStore` + `compare` + `VerificationOutcome`).
//!
//! Real-model tests are marked `#[ignore]` so `cargo xtask ci` stays portable without `yellow`
//! weights; run `cargo xtask e2e` to execute them with strict `0 ignored` verification.

#![cfg(feature = "rt-tract")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use vultus_core::assurance::AssuranceLevel;
use vultus_core::capture::CaptureIssue;
use vultus_core::error::ErrorCode;
use vultus_core::frame::{FrameRef, PixelFormat, Rotation};
use vultus_core::model::{
    BoundingBox, FaceDetection, FaceEmbedder, InferenceError, InferenceErrorKind, ModelDescriptor,
    ModelId, ModelTask,
};
use vultus_core::policy::{
    DecisionPolicy, InconclusiveAction, PolicyId, RejectionReason, ThresholdPolicy,
};
use vultus_core::signals::{
    DeviceRiskAssessment, LivenessAssessment, LivenessMode, QualityAssessment, QualityGate, Score,
    SignalOrigin, VerificationSignals,
};
use vultus_core::template::{AcceptedCapture, Template};
use vultus_core::verification::{EvidencePolicy, SessionId, VerificationOutcome};
use vultus_infer::ThreadConfig;
use vultus_infer::align::align_face_112x112_normalized;
use vultus_infer::blazeface::{BlazeFaceScratch, DetectedFace};
use vultus_infer::pipeline::{
    CaptureRejection, ComparisonMatchResult, InMemoryEnrollmentStore, KeypointFaceDetector,
    KeypointFaceEmbedder, KeypointQualityAssessor, OpaqueSubjectId, StoreError,
    evaluate_capture_and_extract,
};
use vultus_infer::preprocess::{ChannelOrder, Normalization, Point2f};
use vultus_infer::quality::{
    DEFAULT_POC_MIN_QUALITY, EDIFFIQA_INPUT_SIZE, EDIFFIQA_MODEL_NAME, EDIFFIQA_MODEL_VERSION,
    interpret_ediffiqa_output,
};
use vultus_infer::tract_rt::{
    TractBlazeFaceDetector, TractEdiffiqaQualityAssessor, TractSfaceEmbedder,
};
use vultus_infer::yuv::FrameScratch;

#[cfg(feature = "rt-ort")]
use vultus_infer::ort_rt::OrtEdiffiqaQualityAssessor;

#[derive(Deserialize)]
struct Manifest {
    artifact: Vec<Artifact>,
    #[cfg(feature = "rt-ort")]
    #[serde(default)]
    runtime_artifact: Vec<RuntimeArtifact>,
}

#[derive(Deserialize)]
struct Artifact {
    id: String,
    url: Option<String>,
    output_filename: Option<String>,
    sha256: String,
}

#[cfg(feature = "rt-ort")]
#[derive(Deserialize)]
struct RuntimeArtifact {
    id: String,
    dylib_relpath: String,
}

#[derive(Deserialize)]
struct Provenance {
    fixture: Vec<Fixture>,
}

#[derive(Deserialize)]
struct Fixture {
    file: String,
    identity: String,
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn cache_root(root: &Path) -> PathBuf {
    std::env::var_os("VULTUS_MODELS_CACHE_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| root.join("models/cache"), PathBuf::from)
}

fn parse_sha256(hex: &str) -> [u8; 32] {
    let mut out = [0_u8; 32];
    let (chunks, _) = hex.as_bytes().as_chunks::<2>();
    for (i, pair) in chunks.iter().enumerate() {
        let s = std::str::from_utf8(pair).unwrap();
        out[i] = u8::from_str_radix(s, 16).unwrap();
    }
    out
}

fn resolve_artifact(manifest: &Manifest, root: &Path, id: &str) -> (PathBuf, [u8; 32]) {
    let art = manifest.artifact.iter().find(|a| a.id == id).unwrap();
    let filename = art
        .output_filename
        .as_deref()
        .or_else(|| art.url.as_deref().and_then(|u| u.rsplit('/').next()))
        .unwrap();
    let path = cache_root(root).join(&art.id).join(filename);
    (path, parse_sha256(&art.sha256))
}

#[cfg(feature = "rt-ort")]
fn resolve_ort_dylib(manifest: &Manifest, root: &Path) -> PathBuf {
    let rt = manifest
        .runtime_artifact
        .iter()
        .find(|r| r.id == "onnxruntime-macos-arm64")
        .unwrap();
    cache_root(root)
        .join("runtimes")
        .join(&rt.id)
        .join("unpacked")
        .join(&rt.dylib_relpath)
}

fn load_rgb_fixture(path: &Path) -> (u32, u32, Vec<u8>) {
    let img = image::open(path).unwrap().to_rgb8();
    let (w, h) = img.dimensions();
    (w, h, img.into_raw())
}

struct CountingKeypointEmbedder<'a, E: KeypointFaceEmbedder> {
    inner: &'a E,
    calls: AtomicUsize,
}

impl<'a, E: KeypointFaceEmbedder> CountingKeypointEmbedder<'a, E> {
    fn new(inner: &'a E) -> Self {
        Self {
            inner,
            calls: AtomicUsize::new(0),
        }
    }

    fn count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn reset(&self) {
        self.calls.store(0, Ordering::SeqCst);
    }
}

impl<E: KeypointFaceEmbedder> KeypointFaceEmbedder for CountingKeypointEmbedder<'_, E> {
    fn descriptor(&self) -> &ModelDescriptor {
        self.inner.descriptor()
    }

    fn embed_face_with_keypoints(
        &self,
        frame: &FrameRef<'_>,
        keypoints: &[Point2f; 6],
        frame_scratch: &mut FrameScratch,
    ) -> Result<Vec<f32>, InferenceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner
            .embed_face_with_keypoints(frame, keypoints, frame_scratch)
    }
}

struct LoadedModels {
    det: TractBlazeFaceDetector,
    qual: TractEdiffiqaQualityAssessor,
    emb: TractSfaceEmbedder,
    qual_id: ModelId,
}

fn load_tract_models(root: &Path, manifest: &Manifest) -> LoadedModels {
    let (bf_path, bf_sha) = resolve_artifact(manifest, root, "blazeface-short-range-onnx");
    let (qf_path, qf_sha) = resolve_artifact(manifest, root, "ediffiqa-tiny-2024jun-onnx");
    let (sf_path, sf_sha) = resolve_artifact(manifest, root, "sface-2021dec-onnx");

    let bf_id = ModelId::new("blazeface-short-range", "v1").unwrap();
    let qual_id = ModelId::new(EDIFFIQA_MODEL_NAME, EDIFFIQA_MODEL_VERSION).unwrap();
    let sf_id = ModelId::new("sface-2021dec", "2021dec").unwrap();

    let bf_desc = ModelDescriptor::new(bf_id, ModelTask::FaceDetection, bf_sha, 128, 128).unwrap();
    let q_desc = ModelDescriptor::new(
        qual_id.clone(),
        ModelTask::QualityAssessment,
        qf_sha,
        EDIFFIQA_INPUT_SIZE,
        EDIFFIQA_INPUT_SIZE,
    )
    .unwrap();
    let sf_desc = ModelDescriptor::new(sf_id, ModelTask::FaceEmbedding, sf_sha, 112, 112).unwrap();

    let det = TractBlazeFaceDetector::load(&bf_path, bf_desc, ThreadConfig::SingleThread).unwrap();
    let qual =
        TractEdiffiqaQualityAssessor::load(&qf_path, q_desc, ThreadConfig::SingleThread).unwrap();
    let emb = TractSfaceEmbedder::load(&sf_path, sf_desc, ThreadConfig::SingleThread).unwrap();

    LoadedModels {
        det,
        qual,
        emb,
        qual_id,
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn non_finite_and_boundary_quality_never_calls_embedder() {
    struct SingleFaceMockDetector {
        model_id: ModelId,
    }
    impl KeypointFaceDetector for SingleFaceMockDetector {
        fn detect_faces_with_keypoints(
            &self,
            _frame: &FrameRef<'_>,
            _frame_scratch: &mut FrameScratch,
            _bf_scratch: &mut BlazeFaceScratch,
        ) -> Result<Vec<DetectedFace>, InferenceError> {
            Ok(vec![DetectedFace {
                detection: FaceDetection::new(
                    BoundingBox::new(10.0, 10.0, 80.0, 80.0).unwrap(),
                    Score::new(0.99).unwrap(),
                    SignalOrigin::Model(self.model_id.clone()),
                ),
                keypoints: [
                    Point2f::new(35.0, 40.0),
                    Point2f::new(65.0, 40.0),
                    Point2f::new(50.0, 55.0),
                    Point2f::new(50.0, 72.0),
                    Point2f::new(22.0, 50.0),
                    Point2f::new(78.0, 50.0),
                ],
            }])
        }
    }

    struct FixedRawQualityAssessor {
        desc: ModelDescriptor,
        raw_scalar: f32,
    }
    impl KeypointQualityAssessor for FixedRawQualityAssessor {
        fn descriptor(&self) -> &ModelDescriptor {
            &self.desc
        }
        fn assess_face_quality(
            &self,
            _frame: &FrameRef<'_>,
            _keypoints: &[Point2f; 6],
            _frame_scratch: &mut FrameScratch,
        ) -> Result<QualityAssessment, InferenceError> {
            let score = interpret_ediffiqa_output(&[self.raw_scalar], self.desc.id())?;
            Ok(QualityAssessment::new(
                score,
                vec![],
                SignalOrigin::Model(self.desc.id().clone()),
            ))
        }
    }

    struct MockCountingEmbedder {
        desc: ModelDescriptor,
        calls: AtomicUsize,
    }
    impl KeypointFaceEmbedder for MockCountingEmbedder {
        fn descriptor(&self) -> &ModelDescriptor {
            &self.desc
        }
        fn embed_face_with_keypoints(
            &self,
            _frame: &FrameRef<'_>,
            _keypoints: &[Point2f; 6],
            _frame_scratch: &mut FrameScratch,
        ) -> Result<Vec<f32>, InferenceError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(vec![0.6, 0.8])
        }
    }

    let det = SingleFaceMockDetector {
        model_id: ModelId::new("mock-det", "1.0.0").unwrap(),
    };
    let q_id = ModelId::new(EDIFFIQA_MODEL_NAME, EDIFFIQA_MODEL_VERSION).unwrap();
    let q_desc =
        ModelDescriptor::new(q_id, ModelTask::QualityAssessment, [2; 32], 112, 112).unwrap();
    let e_desc = ModelDescriptor::new(
        ModelId::new("mock-emb", "1.0.0").unwrap(),
        ModelTask::FaceEmbedding,
        [3; 32],
        112,
        112,
    )
    .unwrap();
    let emb = MockCountingEmbedder {
        desc: e_desc,
        calls: AtomicUsize::new(0),
    };

    let buf = vec![128_u8; 100 * 100 * 3];
    let frame =
        FrameRef::from_contiguous(100, 100, PixelFormat::Rgb8, &buf, Rotation::Deg0, 1).unwrap();
    let gate = QualityGate::new(Score::new(0.70).unwrap());

    // 1. Non-finite scores (NaN, +Inf, -Inf) fail with InferenceFailed, no hint leak, 0 embed calls
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let qa = FixedRawQualityAssessor {
            desc: q_desc.clone(),
            raw_scalar: bad,
        };
        let rej = evaluate_capture_and_extract(&det, &qa, &emb, &frame, &gate).unwrap_err();
        assert_eq!(rej.error_code(), ErrorCode::InferenceFailed);
        assert!(rej.actionable_hint().is_none());
        assert_eq!(emb.calls.load(Ordering::SeqCst), 0);
    }

    // 2. Just below gate boundary (0.6999 < 0.70) rejects with QualityBelowGate, 0 embed calls
    let below = FixedRawQualityAssessor {
        desc: q_desc.clone(),
        raw_scalar: 0.6999,
    };
    let rej_below = evaluate_capture_and_extract(&det, &below, &emb, &frame, &gate).unwrap_err();
    assert!(matches!(
        rej_below,
        CaptureRejection::QualityBelowGate { .. }
    ));
    assert_eq!(rej_below.error_code(), ErrorCode::CaptureQualityFailed);
    assert!(rej_below.actionable_hint().is_some());
    assert_eq!(emb.calls.load(Ordering::SeqCst), 0);

    // 3. Exact gate boundary (0.70 >= 0.70) passes and calls embedder exactly once
    let exact = FixedRawQualityAssessor {
        desc: q_desc,
        raw_scalar: 0.70,
    };
    let ok = evaluate_capture_and_extract(&det, &exact, &emb, &frame, &gate).unwrap();
    assert_eq!(emb.calls.load(Ordering::SeqCst), 1);
    assert_eq!(ok.quality.score().value(), 0.70);
}

#[test]
fn frame_mismatch_blocks_extract_before_embedder_call() {
    struct PanicFreeCountingEmbedder {
        desc: ModelDescriptor,
        calls: AtomicUsize,
    }
    impl FaceEmbedder for PanicFreeCountingEmbedder {
        fn descriptor(&self) -> &ModelDescriptor {
            &self.desc
        }
        fn embed(
            &self,
            _frame: &FrameRef<'_>,
            _face: Option<&FaceDetection>,
        ) -> Result<Vec<f32>, InferenceError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(vec![1.0, 0.0])
        }
    }

    let buf = [0_u8; 4 * 4 * 3];
    let frame_a =
        FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &buf, Rotation::Deg0, 10).unwrap();
    let frame_b =
        FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &buf, Rotation::Deg0, 11).unwrap();
    let gate = QualityGate::new(Score::new(0.70).unwrap());
    let cap_a = AcceptedCapture::try_new(
        QualityAssessment::new(Score::new(0.9).unwrap(), vec![], SignalOrigin::Heuristic),
        &frame_a,
        &gate,
    )
    .unwrap();

    let desc = ModelDescriptor::new(
        ModelId::new("counting", "1.0.0").unwrap(),
        ModelTask::FaceEmbedding,
        [4; 32],
        112,
        112,
    )
    .unwrap();
    let embedder = PanicFreeCountingEmbedder {
        desc,
        calls: AtomicUsize::new(0),
    };

    let err = Template::extract(&cap_a, &embedder, &frame_b, None).unwrap_err();
    assert_eq!(err.code(), ErrorCode::FrameMismatch);
    assert_eq!(embedder.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn store_rejects_model_mismatch_and_invalid_binary_preserving_enrollment() {
    let buf = [0_u8; 4 * 4 * 3];
    let frame =
        FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &buf, Rotation::Deg0, 1).unwrap();
    let gate = QualityGate::new(Score::new(0.70).unwrap());
    let cap = AcceptedCapture::try_new(
        QualityAssessment::new(Score::new(0.9).unwrap(), vec![], SignalOrigin::Heuristic),
        &frame,
        &gate,
    )
    .unwrap();

    let tpl_v1 = Template::from_accepted_capture(
        &cap,
        ModelId::new("sface-2021dec", "2021dec").unwrap(),
        vec![0.6, 0.8],
    )
    .unwrap();
    let tpl_other = Template::from_accepted_capture(
        &cap,
        ModelId::new("other-embedder", "2.0.0").unwrap(),
        vec![0.6, 0.8],
    )
    .unwrap();

    let enc_v1 = tpl_v1.encode().unwrap();
    // Binary corruption and trailing bytes are rejected by the core decoder. The store's
    // preservation behavior is covered by its private unit test; no public helper can insert
    // encoded templates while bypassing the quality-gated enrollment path.
    assert_eq!(
        Template::decode(&[0; 10]).unwrap_err().code(),
        ErrorCode::TemplateFormatError
    );
    let mut with_trailing = enc_v1.clone();
    with_trailing.push(0xAA);
    assert_eq!(
        Template::decode(&with_trailing).unwrap_err().code(),
        ErrorCode::TemplateFormatError
    );

    // ModelMismatch when comparing incompatible templates
    let decoded_a = Template::decode(&enc_v1).unwrap();
    assert_eq!(
        vultus_core::template::compare(&decoded_a, &tpl_other)
            .unwrap_err()
            .code(),
        ErrorCode::ModelMismatch
    );
}

#[test]
#[ignore = "requer modelos em cache (`cargo xtask fetch-models && cargo xtask fetch-fixtures && cargo xtask convert-models` ou `cargo xtask e2e`)"]
#[allow(clippy::too_many_lines)]
fn ac1_model_integrity_missing_tampered_and_independent_reference() {
    let root = repo_root();
    let manifest: Manifest =
        toml::from_str(&fs::read_to_string(root.join("models/manifest.toml")).unwrap()).unwrap();
    let (qf_path, qf_sha) = resolve_artifact(&manifest, &root, "ediffiqa-tiny-2024jun-onnx");

    let q_id = ModelId::new(EDIFFIQA_MODEL_NAME, EDIFFIQA_MODEL_VERSION).unwrap();
    let q_desc = ModelDescriptor::new(
        q_id.clone(),
        ModelTask::QualityAssessment,
        qf_sha,
        EDIFFIQA_INPUT_SIZE,
        EDIFFIQA_INPUT_SIZE,
    )
    .unwrap();

    // 1. Missing model file -> ModelNotLoaded
    let missing_path = std::env::temp_dir().join("vultus-missing-ediffiqa-model.onnx");
    let _ = fs::remove_file(&missing_path);
    let err_missing = TractEdiffiqaQualityAssessor::load(
        &missing_path,
        q_desc.clone(),
        ThreadConfig::SingleThread,
    )
    .err()
    .unwrap();
    assert_eq!(err_missing.kind(), InferenceErrorKind::ModelNotLoaded);

    // 2. Single-byte tampered model file -> IntegrityCheckFailed
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp_path = std::env::temp_dir().join(format!("vultus-tamper-ediffiqa-{nanos}.onnx"));
    let mut bytes = fs::read(&qf_path).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0x5A;
    fs::write(&tmp_path, &bytes).unwrap();
    let err_tampered =
        TractEdiffiqaQualityAssessor::load(&tmp_path, q_desc.clone(), ThreadConfig::SingleThread)
            .err()
            .unwrap();
    assert_eq!(
        err_tampered.kind(),
        InferenceErrorKind::IntegrityCheckFailed
    );
    let _ = fs::remove_file(&tmp_path);

    // 3. Real tract model vs documented OpenCV Zoo `cv2.dnn` zero-tensor reference (`0.1614017`)
    let models = load_tract_models(&root, &manifest);
    let zeros = vec![0.0_f32; 3 * 112 * 112];
    let tract_zeros = models.qual.infer_raw(&zeros).unwrap();
    assert!(
        (tract_zeros - 0.161_402).abs() <= 1e-5,
        "divergência contra referência OpenCV Zoo `cv2.dnn` em tensor zero: {tract_zeros}"
    );

    // 4. Cross-runtime independent verification against `libonnxruntime 1.31.1` (`rt-ort`) across
    // zero tensor + all 10 aligned fixtures (`tol <= 1e-3`, accounting for ORT 1.31.1 ARM64 `Erf`/conv
    // fusion offset: observed 8.91e-4 on zeros and <= 4.36e-4 across all 10 fixtures).
    #[cfg(feature = "rt-ort")]
    {
        let dylib_path = resolve_ort_dylib(&manifest, &root);
        let ort_qual = OrtEdiffiqaQualityAssessor::load(
            &qf_path,
            &dylib_path,
            q_desc,
            ThreadConfig::SingleThread,
        )
        .unwrap();
        let ort_zeros = ort_qual.infer_raw(&zeros).unwrap();
        let mut diffs = vec![format!(
            "zeros: tract={tract_zeros:.7} ort={ort_zeros:.7} diff={:.7}",
            (tract_zeros - ort_zeros).abs()
        )];
        let prov: Provenance = toml::from_str(
            &fs::read_to_string(root.join("bench/fixtures/faces/PROVENANCE.toml")).unwrap(),
        )
        .unwrap();
        let mut max_diff = (tract_zeros - ort_zeros).abs();
        for (idx, fix) in prov.fixture.iter().enumerate() {
            let img_path = root.join("bench/fixtures/faces").join(&fix.file);
            let (w, h, rgb) = load_rgb_fixture(&img_path);
            let frame = FrameRef::from_contiguous(
                w,
                h,
                PixelFormat::Rgb8,
                &rgb,
                Rotation::Deg0,
                u64::try_from(idx + 1).unwrap(),
            )
            .unwrap();
            let faces = models.det.detect_with_keypoints(&frame).unwrap();
            assert_eq!(faces.len(), 1);
            let aligned = align_face_112x112_normalized(
                &frame,
                &faces[0].keypoints,
                ChannelOrder::Rgb,
                Normalization::MinusOneToOne,
                &q_id,
            )
            .unwrap();
            let t_raw = models.qual.infer_raw(&aligned).unwrap();
            let o_raw = ort_qual.infer_raw(&aligned).unwrap();
            let diff = (t_raw - o_raw).abs();
            max_diff = max_diff.max(diff);
            diffs.push(format!(
                "{}: tract={t_raw:.7} ort={o_raw:.7} diff={diff:.7}",
                fix.file
            ));
        }
        assert!(
            max_diff <= 1e-3,
            "max_diff={max_diff:.7} excedeu tolerância 1e-3\n{}",
            diffs.join("\n")
        );
    }

    // Also keep align_face_112x112_normalized referenced when rt-ort is disabled
    #[cfg(not(feature = "rt-ort"))]
    {
        let img_path = root.join("bench/fixtures/faces/id01_a.jpg");
        let (w, h, rgb) = load_rgb_fixture(&img_path);
        let frame =
            FrameRef::from_contiguous(w, h, PixelFormat::Rgb8, &rgb, Rotation::Deg0, 1).unwrap();
        let faces = models.det.detect_with_keypoints(&frame).unwrap();
        let aligned = align_face_112x112_normalized(
            &frame,
            &faces[0].keypoints,
            ChannelOrder::Rgb,
            Normalization::MinusOneToOne,
            &q_id,
        )
        .unwrap();
        let t_raw = models.qual.infer_raw(&aligned).unwrap();
        assert!((0.0..=1.0).contains(&t_raw));
    }
}

#[test]
#[ignore = "requer modelos em cache (`cargo xtask fetch-models && cargo xtask fetch-fixtures && cargo xtask convert-models` ou `cargo xtask e2e`)"]
#[allow(clippy::too_many_lines)]
fn ac2_capture_gate_blocks_extractor_on_no_face_multiple_faces_and_quality_rejections() {
    let root = repo_root();
    let manifest: Manifest =
        toml::from_str(&fs::read_to_string(root.join("models/manifest.toml")).unwrap()).unwrap();
    let models = load_tract_models(&root, &manifest);
    let counting = CountingKeypointEmbedder::new(&models.emb);
    let gate = QualityGate::new(Score::new(DEFAULT_POC_MIN_QUALITY).unwrap());

    // 1. No face (uniform gray frame)
    let empty_buf = vec![120_u8; 256 * 256 * 3];
    let empty_frame =
        FrameRef::from_contiguous(256, 256, PixelFormat::Rgb8, &empty_buf, Rotation::Deg0, 1)
            .unwrap();
    let rej_empty =
        evaluate_capture_and_extract(&models.det, &models.qual, &counting, &empty_frame, &gate)
            .unwrap_err();
    assert_eq!(rej_empty, CaptureRejection::NoFaceDetected);
    assert_eq!(
        rej_empty.capture_issue(),
        Some(CaptureIssue::FaceOutOfFrame)
    );
    assert!(rej_empty.actionable_hint().is_some());
    assert_eq!(counting.count(), 0);

    // 2. Multiple faces (two distinct portraits composed side-by-side in RAM)
    let img1 = image::open(root.join("bench/fixtures/faces/id01_a.jpg"))
        .unwrap()
        .to_rgb8();
    let img2 = image::open(root.join("bench/fixtures/faces/id02_a.jpg"))
        .unwrap()
        .to_rgb8();
    let canvas_w = img1.width() + img2.width() + 32;
    let canvas_h = img1.height().max(img2.height());
    let mut multi = image::RgbImage::from_pixel(canvas_w, canvas_h, image::Rgb([30, 30, 30]));
    image::imageops::overlay(&mut multi, &img1, 0, 0);
    image::imageops::overlay(&mut multi, &img2, i64::from(img1.width() + 32), 0);
    let multi_raw = multi.into_raw();
    let multi_frame = FrameRef::from_contiguous(
        canvas_w,
        canvas_h,
        PixelFormat::Rgb8,
        &multi_raw,
        Rotation::Deg0,
        2,
    )
    .unwrap();
    let rej_multi =
        evaluate_capture_and_extract(&models.det, &models.qual, &counting, &multi_frame, &gate)
            .unwrap_err();
    assert!(matches!(
        rej_multi,
        CaptureRejection::MultipleFacesDetected(n) if n >= 2
    ));
    assert_eq!(rej_multi.capture_issue(), Some(CaptureIssue::MultipleFaces));
    assert!(rej_multi.actionable_hint().is_some());
    assert_eq!(counting.count(), 0);

    // 3. Degraded in memory (strong Gaussian blur on id01_a -> detected as 1 face, rejected by quality!)
    let blurred = image::imageops::blur(&img1, 8.0);
    let (bw, bh) = blurred.dimensions();
    let blur_raw = blurred.into_raw();
    let blur_frame =
        FrameRef::from_contiguous(bw, bh, PixelFormat::Rgb8, &blur_raw, Rotation::Deg0, 3).unwrap();
    let rej_blur =
        evaluate_capture_and_extract(&models.det, &models.qual, &counting, &blur_frame, &gate)
            .unwrap_err();
    assert!(
        matches!(rej_blur, CaptureRejection::QualityBelowGate { score, .. } if score.value() < DEFAULT_POC_MIN_QUALITY),
        "blur deveria reprovar na qualidade após detecção, obtido {rej_blur:?}"
    );
    assert_ne!(rej_blur, CaptureRejection::NoFaceDetected);
    assert_eq!(rej_blur.capture_issue(), None);
    assert!(rej_blur.actionable_hint().is_some());
    assert_eq!(counting.count(), 0);

    // 4. Severe darkening in memory (0.15x luminance)
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let dark_raw: Vec<u8> = img1
        .as_raw()
        .iter()
        .map(|&b| (f32::from(b) * 0.15).round().clamp(0.0, 255.0) as u8)
        .collect();
    let dark_frame = FrameRef::from_contiguous(
        img1.width(),
        img1.height(),
        PixelFormat::Rgb8,
        &dark_raw,
        Rotation::Deg0,
        4,
    )
    .unwrap();
    let rej_dark =
        evaluate_capture_and_extract(&models.det, &models.qual, &counting, &dark_frame, &gate)
            .unwrap_err();
    assert!(matches!(
        rej_dark,
        CaptureRejection::QualityBelowGate { .. }
    ));
    assert_eq!(counting.count(), 0);

    // 5. Real fixture rejected by quality after detection: id04_a.jpg (~0.6799 < 0.70)
    let (w4, h4, rgb4) = load_rgb_fixture(&root.join("bench/fixtures/faces/id04_a.jpg"));
    let frame4 =
        FrameRef::from_contiguous(w4, h4, PixelFormat::Rgb8, &rgb4, Rotation::Deg0, 5).unwrap();
    let rej_id04 =
        evaluate_capture_and_extract(&models.det, &models.qual, &counting, &frame4, &gate)
            .unwrap_err();
    assert!(
        matches!(rej_id04, CaptureRejection::QualityBelowGate { score, .. } if score.value() < DEFAULT_POC_MIN_QUALITY),
        "id04_a.jpg deveria reprovar no gate experimental 0.70 após detecção, obtido {rej_id04:?}"
    );
    assert_eq!(counting.count(), 0);

    // 6. Valid capture (id01_a.jpg) succeeds, attaches real SignalOrigin, and calls embedder once
    let (w1, h1, rgb1) = load_rgb_fixture(&root.join("bench/fixtures/faces/id01_a.jpg"));
    let frame1 =
        FrameRef::from_contiguous(w1, h1, PixelFormat::Rgb8, &rgb1, Rotation::Deg0, 6).unwrap();
    let ok =
        evaluate_capture_and_extract(&models.det, &models.qual, &counting, &frame1, &gate).unwrap();
    assert_eq!(counting.count(), 1);
    assert_eq!(ok.quality.origin(), &SignalOrigin::Model(models.qual_id));
    assert!(ok.quality.score().value() >= DEFAULT_POC_MIN_QUALITY);

    // Also verify invalid frame construction fails cleanly before any inference
    assert_eq!(
        FrameRef::from_contiguous(0, 10, PixelFormat::Rgb8, &rgb1, Rotation::Deg0, 7)
            .unwrap_err()
            .code(),
        ErrorCode::InvalidFrame
    );
    counting.reset();
}

#[test]
#[ignore = "requer modelos em cache (`cargo xtask fetch-models && cargo xtask fetch-fixtures && cargo xtask convert-models` ou `cargo xtask e2e`)"]
#[allow(clippy::too_many_lines, clippy::similar_names)]
fn ac3_enrollment_1to1_verification_and_missing_signal_restriction() {
    let root = repo_root();
    let manifest: Manifest =
        toml::from_str(&fs::read_to_string(root.join("models/manifest.toml")).unwrap()).unwrap();
    let models = load_tract_models(&root, &manifest);

    let policy_id = PolicyId::new("poc-quality-1to1", "0.1.0").unwrap();
    let policy = ThresholdPolicy::placeholder_defaults(policy_id.clone());
    let gate = policy.approval_floor().quality();

    let (w1a, h1a, rgb1a) = load_rgb_fixture(&root.join("bench/fixtures/faces/id01_a.jpg"));
    let f1a =
        FrameRef::from_contiguous(w1a, h1a, PixelFormat::Rgb8, &rgb1a, Rotation::Deg0, 1).unwrap();
    let (w1b, h1b, rgb1b) = load_rgb_fixture(&root.join("bench/fixtures/faces/id01_b.jpg"));
    let f1b =
        FrameRef::from_contiguous(w1b, h1b, PixelFormat::Rgb8, &rgb1b, Rotation::Deg0, 2).unwrap();
    let (w2a, h2a, rgb2a) = load_rgb_fixture(&root.join("bench/fixtures/faces/id02_a.jpg"));
    let f2a =
        FrameRef::from_contiguous(w2a, h2a, PixelFormat::Rgb8, &rgb2a, Rotation::Deg0, 3).unwrap();

    let mut store = InMemoryEnrollmentStore::new();
    let subj_1 = OpaqueSubjectId::new("opaque-id01").unwrap();
    let subj_2 = OpaqueSubjectId::new("opaque-id02").unwrap();
    let subj_unknown = OpaqueSubjectId::new("opaque-unknown").unwrap();

    let enroll_q = store
        .enroll(
            subj_1.clone(),
            &models.det,
            &models.qual,
            &models.emb,
            &f1a,
            &gate,
        )
        .unwrap();
    assert!(enroll_q.score().value() >= DEFAULT_POC_MIN_QUALITY);

    // Silent overwrite refused
    let overwrite_err = store
        .enroll(
            subj_1.clone(),
            &models.det,
            &models.qual,
            &models.emb,
            &f1b,
            &gate,
        )
        .unwrap_err();
    assert_eq!(overwrite_err, StoreError::AlreadyEnrolled(subj_1.clone()));

    // Enroll second subject
    store
        .enroll(subj_2, &models.det, &models.qual, &models.emb, &f2a, &gate)
        .unwrap();

    // Unknown identity fails immediately with 0 comparisons (no 1:N search)
    let before_cmp = store.comparisons_executed();
    let unknown_err = store
        .verify_1to1(
            subj_unknown.clone(),
            &models.det,
            &models.qual,
            &models.emb,
            &f1b,
            &policy,
            SessionId::new("sess-unknown").unwrap(),
            &EvidencePolicy::default(),
        )
        .unwrap_err();
    assert_eq!(unknown_err, StoreError::UnknownIdentity(subj_unknown));
    assert_eq!(store.comparisons_executed(), before_cmp);

    // Genuine distinct capture (id01_b vs id01_a): Match on biometric comparison,
    // NEVER Approved when PAD & device_risk are absent!
    let rep_gen = store
        .verify_1to1(
            subj_1.clone(),
            &models.det,
            &models.qual,
            &models.emb,
            &f1b,
            &policy,
            SessionId::new("sess-gen").unwrap(),
            &EvidencePolicy {
                include_quality: true,
                include_similarity: true,
                include_liveness: true,
                include_device_risk: true,
            },
        )
        .unwrap();
    assert_eq!(rep_gen.comparison, ComparisonMatchResult::Match);
    assert!(rep_gen.similarity.similarity().value() >= 0.60);
    assert!(!rep_gen.liveness_present);
    assert!(!rep_gen.device_risk_present);
    assert_eq!(
        rep_gen.outcome.assurance(),
        AssuranceLevel::OfflineUnattested
    );
    assert!(rep_gen.outcome.assurance().is_low_guarantee());
    assert!(!rep_gen.outcome.decision().is_approved());
    assert_eq!(
        rep_gen.outcome.decision().inconclusive_action(),
        Some(InconclusiveAction::RequireAdditionalStep)
    );
    let ev = rep_gen.outcome.evidence().unwrap();
    assert!(ev.quality.is_some());
    assert!(ev.similarity.is_some());
    assert!(ev.liveness.is_none());
    assert!(ev.device_risk.is_none());

    // Under strict policy requiring liveness and device_risk, missing signals -> Rejected(MissingRequiredSignal)
    let mut strict_cfg = policy.config().clone();
    strict_cfg.policy_id = policy_id;
    strict_cfg.require_liveness = true;
    strict_cfg.require_device_risk = true;
    let strict_policy = ThresholdPolicy::new(strict_cfg).unwrap();
    let rep_gen_strict = store
        .verify_1to1(
            subj_1.clone(),
            &models.det,
            &models.qual,
            &models.emb,
            &f1b,
            &strict_policy,
            SessionId::new("sess-gen-strict").unwrap(),
            &EvidencePolicy::default(),
        )
        .unwrap();
    assert_eq!(rep_gen_strict.comparison, ComparisonMatchResult::Match);
    assert_eq!(
        rep_gen_strict.outcome.decision().rejection_reason(),
        Some(RejectionReason::MissingRequiredSignal)
    );

    // Impostor capture (id02_a vs opaque-id01) -> NonMatch
    let rep_imp = store
        .verify_1to1(
            subj_1.clone(),
            &models.det,
            &models.qual,
            &models.emb,
            &f2a,
            &policy,
            SessionId::new("sess-imp").unwrap(),
            &EvidencePolicy::default(),
        )
        .unwrap();
    assert_eq!(rep_imp.comparison, ComparisonMatchResult::NonMatch);
    assert!(rep_imp.similarity.similarity().value() < 0.45);
    assert!(!rep_imp.outcome.decision().is_approved());

    // Failure followed by retry preserves enrollment intact
    let (w4, h4, rgb4) = load_rgb_fixture(&root.join("bench/fixtures/faces/id04_a.jpg"));
    let f4 =
        FrameRef::from_contiguous(w4, h4, PixelFormat::Rgb8, &rgb4, Rotation::Deg0, 4).unwrap();
    let fail_try = store
        .verify_1to1(
            subj_1.clone(),
            &models.det,
            &models.qual,
            &models.emb,
            &f4,
            &policy,
            SessionId::new("sess-fail").unwrap(),
            &EvidencePolicy::default(),
        )
        .unwrap_err();
    assert!(matches!(fail_try, StoreError::CaptureRejected(_)));

    let retry_ok = store
        .verify_1to1(
            subj_1.clone(),
            &models.det,
            &models.qual,
            &models.emb,
            &f1b,
            &policy,
            SessionId::new("sess-retry").unwrap(),
            &EvidencePolicy::default(),
        )
        .unwrap();
    assert_eq!(retry_ok.comparison, ComparisonMatchResult::Match);

    // ISOLATED SIMULATION TEST: explicit simulated Liveness + DeviceRisk enable Approved on genuine,
    // while impostor is Rejected(SimilarityBelowThreshold)
    let sim_live = LivenessAssessment::new(
        LivenessMode::Passive,
        Score::new(0.95).unwrap(),
        SignalOrigin::Heuristic,
    );
    let sim_risk =
        DeviceRiskAssessment::new(Score::new(0.05).unwrap(), vec![], SignalOrigin::Platform);
    let sim_genuine_signals = VerificationSignals::new(
        rep_gen.quality.clone(),
        Some(rep_gen.similarity.clone()),
        Some(sim_live.clone()),
        Some(sim_risk.clone()),
    );
    let simulated_genuine = VerificationOutcome::evaluate(
        &strict_policy,
        &sim_genuine_signals,
        AssuranceLevel::OfflineUnattested,
        SessionId::new("sess-sim-ok").unwrap(),
        &EvidencePolicy::default(),
    );
    assert!(simulated_genuine.decision().is_approved());

    let sim_impostor_signals = VerificationSignals::new(
        rep_imp.quality.clone(),
        Some(rep_imp.similarity.clone()),
        Some(sim_live),
        Some(sim_risk),
    );
    let simulated_impostor = VerificationOutcome::evaluate(
        &strict_policy,
        &sim_impostor_signals,
        AssuranceLevel::OfflineUnattested,
        SessionId::new("sess-sim-imp").unwrap(),
        &EvidencePolicy::default(),
    );
    assert_eq!(
        simulated_impostor.decision().rejection_reason(),
        Some(RejectionReason::SimilarityBelowThreshold)
    );

    // Safe diagnostic string checks (no VLTT header or pixel/embedding dumps)
    let store_dbg = format!("{store:?}");
    let rep_dbg = format!("{rep_gen:?}");
    assert!(!store_dbg.contains("VLTT"));
    assert!(!rep_dbg.contains("VLTT"));
}

#[test]
#[ignore = "requer modelos em cache (`cargo xtask fetch-models && cargo xtask fetch-fixtures && cargo xtask convert-models` ou `cargo xtask e2e`)"]
#[allow(clippy::too_many_lines, clippy::print_stdout)]
fn ac4_full_provenance_matrix_and_boundary_regression() {
    let root = repo_root();
    let manifest: Manifest =
        toml::from_str(&fs::read_to_string(root.join("models/manifest.toml")).unwrap()).unwrap();
    let prov: Provenance = toml::from_str(
        &fs::read_to_string(root.join("bench/fixtures/faces/PROVENANCE.toml")).unwrap(),
    )
    .unwrap();
    let models = load_tract_models(&root, &manifest);
    let policy =
        ThresholdPolicy::placeholder_defaults(PolicyId::new("poc-matrix", "0.1.0").unwrap());
    let gate = policy.approval_floor().quality();

    let mut attempts = 0_usize;
    let mut detection_rejections = 0_usize;
    let mut quality_rejections = 0_usize;
    let mut accepted_fixtures: Vec<(String, String, u32, u32, Vec<u8>, f32)> = Vec::new();
    let mut store = InMemoryEnrollmentStore::new();
    let mut enrolled_by_identity: BTreeMap<String, OpaqueSubjectId> = BTreeMap::new();

    println!(
        "\n=== Matriz de qualidade e cadastro (gate={DEFAULT_POC_MIN_QUALITY:.2}, release) ==="
    );
    println!(
        "{:<12} | {:<6} | {:>9} | status",
        "fixture", "ident", "qualidade"
    );
    println!("{:-<12}-+-{:-<6}-+-{:-<9}-+-{:-<28}", "", "", "", "");

    for (idx, fix) in prov.fixture.iter().enumerate() {
        attempts += 1;
        let (w, h, rgb) = load_rgb_fixture(&root.join("bench/fixtures/faces").join(&fix.file));
        let frame = FrameRef::from_contiguous(
            w,
            h,
            PixelFormat::Rgb8,
            &rgb,
            Rotation::Deg0,
            u64::try_from(idx + 1).unwrap(),
        )
        .unwrap();

        let subject_id = OpaqueSubjectId::new(format!("subj-{}", fix.identity)).unwrap();
        let res = if enrolled_by_identity.contains_key(&fix.identity) {
            evaluate_capture_and_extract(&models.det, &models.qual, &models.emb, &frame, &gate)
                .map(|ex| ex.quality)
        } else {
            match store.enroll(
                subject_id.clone(),
                &models.det,
                &models.qual,
                &models.emb,
                &frame,
                &gate,
            ) {
                Ok(q) => {
                    enrolled_by_identity.insert(fix.identity.clone(), subject_id);
                    Ok(q)
                }
                Err(StoreError::CaptureRejected(rej)) => Err(rej),
                Err(other) => {
                    assert_eq!(format!("{other}"), "", "erro inesperado em {}", fix.file);
                    continue;
                }
            }
        };

        match res {
            Ok(q) => {
                println!(
                    "{:<12} | {:<6} | {:>9.4} | aceita",
                    fix.file,
                    fix.identity,
                    q.score().value()
                );
                accepted_fixtures.push((
                    fix.file.clone(),
                    fix.identity.clone(),
                    w,
                    h,
                    rgb,
                    q.score().value(),
                ));
            }
            Err(CaptureRejection::NoFaceDetected | CaptureRejection::MultipleFacesDetected(_)) => {
                detection_rejections += 1;
                println!(
                    "{:<12} | {:<6} | {:>9} | recusada (detecção)",
                    fix.file, fix.identity, "-"
                );
            }
            Err(CaptureRejection::QualityBelowGate { score, .. }) => {
                quality_rejections += 1;
                println!(
                    "{:<12} | {:<6} | {:>9.4} | recusada (qualidade < {DEFAULT_POC_MIN_QUALITY:.2})",
                    fix.file,
                    fix.identity,
                    score.value()
                );
            }
            Err(other) => {
                assert_eq!(format!("{other}"), "", "falha inesperada em {}", fix.file);
            }
        }
    }

    assert_eq!(attempts, 10);
    assert_eq!(detection_rejections, 0);
    assert_eq!(quality_rejections, 1);
    assert_eq!(accepted_fixtures.len(), 9);
    assert_eq!(store.len(), 6);

    let mut genuine_matches = 0_usize;
    let mut genuine_non_matches = 0_usize;
    let mut impostor_matches = 0_usize;
    let mut impostor_non_matches = 0_usize;
    let mut min_genuine_sim = f32::INFINITY;
    let mut max_impostor_sim = f32::NEG_INFINITY;
    let mut id01_b_sim = None;
    let mut detect_us = Vec::new();
    let mut quality_us = Vec::new();
    let mut embed_us = Vec::new();
    let mut compare_us = Vec::new();
    let mut policy_us = Vec::new();
    let mut total_us = Vec::new();

    for (probe_idx, (file, ident, w, h, rgb, _q)) in accepted_fixtures.iter().enumerate() {
        let frame = FrameRef::from_contiguous(
            *w,
            *h,
            PixelFormat::Rgb8,
            rgb,
            Rotation::Deg0,
            u64::try_from(100 + probe_idx).unwrap(),
        )
        .unwrap();

        for (enrolled_ident, enrolled_subj) in &enrolled_by_identity {
            // Skip self-same-image comparison (id0X_a vs id0X_a) as genuine proof!
            let is_enrollment_image = file.ends_with("_a.jpg");
            if enrolled_ident == ident && is_enrollment_image {
                continue;
            }

            let rep = store
                .verify_1to1(
                    enrolled_subj.clone(),
                    &models.det,
                    &models.qual,
                    &models.emb,
                    &frame,
                    &policy,
                    SessionId::new(format!("mat-{file}-{enrolled_ident}")).unwrap(),
                    &EvidencePolicy::default(),
                )
                .unwrap();
            let sim = rep.similarity.similarity().value();
            assert!(!rep.outcome.decision().is_approved());
            detect_us.push(rep.timings_us.detect_us);
            quality_us.push(rep.timings_us.quality_us);
            embed_us.push(rep.timings_us.align_and_embed_us);
            compare_us.push(rep.timings_us.compare_us);
            policy_us.push(rep.timings_us.policy_us);
            total_us.push(rep.timings_us.total_us);

            if enrolled_ident == ident {
                min_genuine_sim = min_genuine_sim.min(sim);
                println!(
                    "  [genuino] {file} vs {enrolled_ident}: similarity={sim:.4}, decision={:?}",
                    rep.outcome.decision()
                );
                if file == "id01_b.jpg" {
                    id01_b_sim = Some(sim);
                }
                match rep.comparison {
                    ComparisonMatchResult::Match => genuine_matches += 1,
                    ComparisonMatchResult::InconclusiveBand | ComparisonMatchResult::NonMatch => {
                        genuine_non_matches += 1;
                    }
                }
            } else {
                max_impostor_sim = max_impostor_sim.max(sim);
                match rep.comparison {
                    ComparisonMatchResult::Match => impostor_matches += 1,
                    ComparisonMatchResult::InconclusiveBand | ComparisonMatchResult::NonMatch => {
                        impostor_non_matches += 1;
                    }
                }
            }
        }
    }

    assert_eq!(genuine_matches, 3);
    assert_eq!(genuine_non_matches, 0);
    assert_eq!(impostor_matches, 0);
    assert!(impostor_non_matches >= 45);
    assert!(min_genuine_sim >= 0.60);
    assert!(max_impostor_sim < 0.45);
    assert_eq!(accepted_fixtures.len(), 9);

    // Exact similarity gate boundary test on real id01_b similarity
    let observed_sim = id01_b_sim.unwrap();
    let (_, _, w1b, h1b, rgb1b, _) = accepted_fixtures
        .iter()
        .find(|(f, ..)| f == "id01_b.jpg")
        .unwrap();
    let f1b = FrameRef::from_contiguous(*w1b, *h1b, PixelFormat::Rgb8, rgb1b, Rotation::Deg0, 999)
        .unwrap();
    let mut cfg_just_above = policy.config().clone();
    cfg_just_above.min_similarity = Score::new((observed_sim + 1e-4).clamp(0.01, 1.0))
        .map(|s| vultus_core::signals::Similarity::new(s.value()).unwrap())
        .unwrap();
    cfg_just_above.inconclusive_similarity_floor = None;
    let strict_sim_policy = ThresholdPolicy::new(cfg_just_above).unwrap();
    let rep_boundary = store
        .verify_1to1(
            OpaqueSubjectId::new("subj-id01").unwrap(),
            &models.det,
            &models.qual,
            &models.emb,
            &f1b,
            &strict_sim_policy,
            SessionId::new("sim-boundary").unwrap(),
            &EvidencePolicy::default(),
        )
        .unwrap();
    assert_eq!(rep_boundary.comparison, ComparisonMatchResult::NonMatch);

    let print_stage = |label: &str, samples: &mut Vec<u64>| {
        samples.sort_unstable();
        let n = samples.len();
        let p50 = samples.get(n / 2).copied().unwrap_or(0);
        let p95 = samples
            .get((n.saturating_sub(1) * 95) / 100)
            .copied()
            .unwrap_or(0);
        #[allow(clippy::cast_precision_loss)]
        let mean_ms = (samples.iter().map(|&v| v as f64).sum::<f64>() / (n.max(1) as f64)) / 1000.0;
        #[allow(clippy::cast_precision_loss)]
        let p50_ms = (p50 as f64) / 1000.0;
        #[allow(clippy::cast_precision_loss)]
        let p95_ms = (p95 as f64) / 1000.0;
        println!(
            "  {label:<12}: p50={p50_ms:>6.3} ms | p95={p95_ms:>6.3} ms | mean={mean_ms:>6.3} ms (n={n})"
        );
    };

    println!(
        "\n=== Resumo agregado 1:1 (release tract) ===\n\
         tentativas={attempts}, det_recusas={detection_rejections}, qual_recusas={quality_rejections}, \
         aceitas={}, genuinos_match={genuine_matches}/{}, impostores_nao_match={impostor_non_matches}/{}, \
         min_gen={min_genuine_sim:.4}, max_imp={max_impostor_sim:.4}, aprovacoes_sem_pad_risco=0",
        accepted_fixtures.len(),
        genuine_matches + genuine_non_matches,
        impostor_matches + impostor_non_matches
    );
    print_stage("detect", &mut detect_us);
    print_stage("quality", &mut quality_us);
    print_stage("align+embed", &mut embed_us);
    print_stage("compare_1to1", &mut compare_us);
    print_stage("policy", &mut policy_us);
    print_stage("total_verify", &mut total_us);
}

#[allow(clippy::similar_names, clippy::too_many_lines)]
#[test]
#[ignore = "requer modelos em cache (`cargo xtask fetch-models && cargo xtask fetch-fixtures && cargo xtask convert-models` ou `cargo xtask e2e`)"]
fn ac5_repository_service_reproduces_legacy_store_on_real_models() {
    use vultus_core::storage::{InMemoryTemplateRepository, StorageError};
    use vultus_infer::storage::{RepositoryEnrollmentService, RepositoryError};

    let root = repo_root();
    let manifest: Manifest =
        toml::from_str(&fs::read_to_string(root.join("models/manifest.toml")).unwrap()).unwrap();
    let models = load_tract_models(&root, &manifest);
    let policy = ThresholdPolicy::placeholder_defaults(PolicyId::new("t17-repo", "0.1.0").unwrap());
    let gate = policy.approval_floor().quality();

    let load = |name: &str, ts: u64| {
        let (w, h, rgb) = load_rgb_fixture(&root.join(format!("bench/fixtures/faces/{name}.jpg")));
        (w, h, rgb, ts)
    };
    let (w1a, h1a, rgb1a, t1a) = load("id01_a", 1);
    let (w1b, h1b, rgb1b, t1b) = load("id01_b", 2);
    let (w2a, h2a, rgb2a, t2a) = load("id02_a", 3);
    let f1a = FrameRef::from_contiguous(w1a, h1a, PixelFormat::Rgb8, &rgb1a, Rotation::Deg0, t1a)
        .unwrap();
    let f1b = FrameRef::from_contiguous(w1b, h1b, PixelFormat::Rgb8, &rgb1b, Rotation::Deg0, t1b)
        .unwrap();
    let f2a = FrameRef::from_contiguous(w2a, h2a, PixelFormat::Rgb8, &rgb2a, Rotation::Deg0, t2a)
        .unwrap();

    let evidence = EvidencePolicy::default();
    let subj_1 = OpaqueSubjectId::new("opaque-id01").unwrap();
    let subj_2 = OpaqueSubjectId::new("opaque-id02").unwrap();

    // Legacy T10 store (unchanged API) as the independent reference.
    let mut legacy = InMemoryEnrollmentStore::new();
    legacy
        .enroll(
            subj_1.clone(),
            &models.det,
            &models.qual,
            &models.emb,
            &f1a,
            &gate,
        )
        .unwrap();
    let legacy_genuine = legacy
        .verify_1to1(
            subj_1.clone(),
            &models.det,
            &models.qual,
            &models.emb,
            &f1b,
            &policy,
            SessionId::new("legacy-gen").unwrap(),
            &evidence,
        )
        .unwrap();

    let service = RepositoryEnrollmentService::new(InMemoryTemplateRepository::new());
    service
        .enroll(&subj_1, &models.det, &models.qual, &models.emb, &f1a, &gate)
        .unwrap();
    service
        .enroll(&subj_2, &models.det, &models.qual, &models.emb, &f2a, &gate)
        .unwrap();
    assert_eq!(
        service
            .enroll(&subj_1, &models.det, &models.qual, &models.emb, &f1b, &gate)
            .unwrap_err(),
        RepositoryError::Storage(StorageError::AlreadyExists)
    );
    let genuine = service
        .verify_1to1(
            &subj_1,
            &models.det,
            &models.qual,
            &models.emb,
            &f1b,
            &policy,
            SessionId::new("repo-gen").unwrap(),
            &evidence,
        )
        .unwrap();
    assert_eq!(genuine.comparison, ComparisonMatchResult::Match);
    assert_eq!(genuine.comparison, legacy_genuine.comparison);
    assert_eq!(
        genuine.similarity.similarity().value().to_bits(),
        legacy_genuine.similarity.similarity().value().to_bits(),
        "repository service must reproduce the T10 similarity bit for bit"
    );
    assert!(!genuine.outcome.decision().is_approved());
    assert_eq!(
        genuine.outcome.assurance(),
        AssuranceLevel::OfflineUnattested
    );

    // Impostor probe (id02) against identity 1, and deletion isolation.
    let impostor = service
        .verify_1to1(
            &subj_1,
            &models.det,
            &models.qual,
            &models.emb,
            &f2a,
            &policy,
            SessionId::new("repo-imp").unwrap(),
            &evidence,
        )
        .unwrap();
    assert_eq!(impostor.comparison, ComparisonMatchResult::NonMatch);
    assert!(!impostor.outcome.decision().is_approved());

    assert_eq!(service.delete_subject(&subj_1).unwrap().removed(), 1);
    assert_eq!(
        service
            .verify_1to1(
                &subj_1,
                &models.det,
                &models.qual,
                &models.emb,
                &f1b,
                &policy,
                SessionId::new("repo-gone").unwrap(),
                &evidence,
            )
            .unwrap_err(),
        RepositoryError::Storage(StorageError::NotFound)
    );
    let still_b = service
        .verify_1to1(
            &subj_2,
            &models.det,
            &models.qual,
            &models.emb,
            &f2a,
            &policy,
            SessionId::new("repo-b").unwrap(),
            &evidence,
        )
        .unwrap();
    assert_eq!(still_b.comparison, ComparisonMatchResult::Match);
}
