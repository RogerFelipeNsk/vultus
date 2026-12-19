//! **Test-only** JNI exports (`com.vultus.storagetest.Harness`) compiled only with the
//! `android-storage-harness` Cargo feature. They act as the Rust consumer of the persistent
//! repository, with synthetic templates and synthetic detector/quality/embedder stand-ins, so the
//! JVM host test and the AVD instrumentation exercise Rust ↔ JNI ↔ Kotlin ↔ key store for real.
//!
//! None of this code, no fixture generator and no symbol of this module may reach the shipped
//! AAR (`cargo xtask android` checks the symbols and the strings). Results only contain numeric
//! codes and counts: no identifiers, vectors or bytes.

use std::sync::{Arc, Barrier};
use std::thread;

use jni::errors::Error as JniError;
use jni::objects::{JLongArray, JObject, JString};
use jni::{Env, EnvUnowned};
use vultus_core::frame::{FrameRef, PixelFormat, Rotation};
use vultus_core::model::{
    BoundingBox, FaceDetection, InferenceError, ModelDescriptor, ModelId, ModelTask,
};
use vultus_core::policy::{DecisionPolicy, PolicyId, ThresholdPolicy};
use vultus_core::signals::{QualityAssessment, QualityGate, Score, SignalOrigin};
use vultus_core::storage::{StorageError, SubjectKey, TemplateBatch, TemplateRepository};
use vultus_core::template::{AcceptedCapture, Template};
use vultus_core::verification::{EvidencePolicy, SessionId};
use vultus_infer::blazeface::{BlazeFaceScratch, DetectedFace};
use vultus_infer::pipeline::{
    ComparisonMatchResult, KeypointFaceDetector, KeypointFaceEmbedder, KeypointQualityAssessor,
    OpaqueSubjectId,
};
use vultus_infer::preprocess::Point2f;
use vultus_infer::storage::{RepositoryEnrollmentService, RepositoryError};
use vultus_infer::yuv::FrameScratch;

use crate::android_storage::{AndroidKeystoreRepository, VaultFailure};

const FAIL_HANDLE: i64 = 20;
const FAIL_ARG: i64 = 21;

const fn storage_code(err: StorageError) -> i64 {
    match err {
        StorageError::AlreadyExists => 1,
        StorageError::NotFound => 2,
        StorageError::CorruptRecord => 3,
        StorageError::ReadFailed => 4,
        StorageError::WriteFailed => 5,
        StorageError::DeleteFailed => 6,
        StorageError::InvalidIdentity => 7,
        _ => 9,
    }
}

const fn vault_code(f: VaultFailure) -> i64 {
    f.code() as i64
}

fn repo(handle: i64) -> Option<AndroidKeystoreRepository> {
    AndroidKeystoreRepository::from_handle(handle).ok()
}

fn key(subject: &str) -> Option<SubjectKey> {
    SubjectKey::new(subject).ok()
}

fn synth_template(seed: i32, index: usize) -> Option<Template> {
    let buf = [0_u8; 48];
    let frame = FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &buf, Rotation::Deg0, 1).ok()?;
    let gate = QualityGate::new(Score::new(0.5).ok()?);
    let quality = QualityAssessment::new(Score::new(0.9).ok()?, vec![], SignalOrigin::Heuristic);
    let cap = AcceptedCapture::try_new(quality, &frame, &gate).ok()?;
    let idx = f32::from(u16::try_from(index).ok()?);
    let angle = (f32::from(i16::try_from(seed).ok()?) * 0.7) + idx * 0.01;
    Template::from_accepted_capture(
        &cap,
        ModelId::new("synthetic-embedder", "1.0.0").ok()?,
        vec![angle.cos(), angle.sin()],
    )
    .ok()
}

fn synth_batch(seed: i32, count: usize) -> Option<TemplateBatch> {
    let templates: Option<Vec<Template>> = (0..count).map(|i| synth_template(seed, i)).collect();
    TemplateBatch::new(templates?).ok()
}

fn fingerprint(templates: &[Template]) -> i64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for t in templates {
        for v in t.embedding() {
            for b in v.to_bits().to_le_bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
    }
    i64::from_ne_bytes(h.to_ne_bytes()) & 0x7fff_ffff
}

fn to_array<'l>(env: &mut Env<'l>, v: &[i64]) -> Result<JLongArray<'l>, JniError> {
    let arr = env.new_long_array(v.len())?;
    arr.set_region(env, 0, v)?;
    Ok(arr)
}

fn read_string(env: &Env<'_>, s: &JString<'_>) -> Option<String> {
    s.try_to_string(env).ok()
}

fn create_status(handle: i64, subject: &str, seed: i32, count: usize) -> Vec<i64> {
    let (Some(repository), Some(subject_key), Some(batch)) =
        (repo(handle), key(subject), synth_batch(seed, count))
    else {
        return vec![FAIL_HANDLE, 0, 0];
    };
    match repository.create_exclusive_detailed(&subject_key, &batch) {
        Ok(()) => vec![0, 0, i64::try_from(count).unwrap_or(0)],
        Err((err, failure)) => vec![storage_code(err), vault_code(failure), 0],
    }
}

fn read_status(handle: i64, subject: &str) -> Vec<i64> {
    let (Some(repository), Some(subject_key)) = (repo(handle), key(subject)) else {
        return vec![FAIL_HANDLE, 0, 0, 0, 0];
    };
    match repository.read_detailed(&subject_key) {
        Ok(set) => vec![
            0,
            0,
            i64::try_from(set.len()).unwrap_or(0),
            i64::try_from(set.dimension().unwrap_or(0)).unwrap_or(0),
            fingerprint(set.templates()),
        ],
        Err((err, failure)) => vec![storage_code(err), vault_code(failure), 0, 0, 0],
    }
}

fn delete_status(handle: i64, subject: &str) -> Vec<i64> {
    let (Some(repository), Some(subject_key)) = (repo(handle), key(subject)) else {
        return vec![FAIL_HANDLE, 0, 0];
    };
    match repository.delete_all_detailed(&subject_key) {
        Ok(receipt) => vec![0, 0, i64::try_from(receipt.removed()).unwrap_or(0)],
        Err((err, failure)) => vec![storage_code(err), vault_code(failure), 0],
    }
}

fn concurrent_status(handle: i64, subject: &str, threads: usize, count: usize) -> Vec<i64> {
    if repo(handle).is_none() || key(subject).is_none() {
        return vec![FAIL_HANDLE, 0, 0];
    }
    let barrier = Arc::new(Barrier::new(threads));
    let handles: Vec<_> = (0..threads)
        .map(|i| {
            let barrier = Arc::clone(&barrier);
            let subject = subject.to_owned();
            thread::spawn(move || {
                // One repository per thread over the same handle (same vault), attached threads.
                let seed = i32::try_from(i).unwrap_or(0) + 1;
                let r = repo(handle)?;
                let k = key(&subject)?;
                let b = synth_batch(seed, count)?;
                barrier.wait();
                Some(r.create_exclusive(&k, b))
            })
        })
        .collect();
    let (mut wins, mut dup, mut other) = (0_i64, 0_i64, 0_i64);
    for h in handles {
        match h.join() {
            Ok(Some(Ok(()))) => wins += 1,
            Ok(Some(Err(StorageError::AlreadyExists))) => dup += 1,
            _ => other += 1,
        }
    }
    vec![0, 0, wins, dup, other]
}

// --- synthetic models for the Rust consumer ------------------------------------------------------

struct Det(ModelId);
fn fail(model: &ModelId) -> InferenceError {
    InferenceError::new(
        vultus_core::model::InferenceErrorKind::RuntimeFailure,
        model.clone(),
        "synthetic",
    )
}

impl KeypointFaceDetector for Det {
    fn detect_faces_with_keypoints(
        &self,
        _: &FrameRef<'_>,
        _: &mut FrameScratch,
        _: &mut BlazeFaceScratch,
    ) -> Result<Vec<DetectedFace>, InferenceError> {
        let bbox = BoundingBox::new(1.0, 1.0, 8.0, 8.0).map_err(|_| fail(&self.0))?;
        let score = Score::new(0.99).map_err(|_| fail(&self.0))?;
        let p = |x, y| Point2f { x, y };
        Ok(vec![DetectedFace {
            detection: FaceDetection::new(bbox, score, SignalOrigin::Heuristic),
            keypoints: [
                p(3., 3.),
                p(6., 3.),
                p(4., 5.),
                p(4., 7.),
                p(2., 4.),
                p(7., 4.),
            ],
        }])
    }
}

struct Qual(ModelDescriptor);
impl KeypointQualityAssessor for Qual {
    fn descriptor(&self) -> &ModelDescriptor {
        &self.0
    }
    fn assess_face_quality(
        &self,
        _: &FrameRef<'_>,
        _: &[Point2f; 6],
        _: &mut FrameScratch,
    ) -> Result<QualityAssessment, InferenceError> {
        let score = Score::new(0.95).map_err(|_| fail(self.0.id()))?;
        Ok(QualityAssessment::new(
            score,
            vec![],
            SignalOrigin::Heuristic,
        ))
    }
}

struct Emb(ModelDescriptor);
impl KeypointFaceEmbedder for Emb {
    fn descriptor(&self) -> &ModelDescriptor {
        &self.0
    }
    fn embed_face_with_keypoints(
        &self,
        f: &FrameRef<'_>,
        _: &[Point2f; 6],
        _: &mut FrameScratch,
    ) -> Result<Vec<f32>, InferenceError> {
        let ts = f.timestamp_ns();
        let person = f32::from(u16::try_from(ts / 100).map_err(|_| fail(self.0.id()))?);
        let var = f32::from(u16::try_from(ts % 100).map_err(|_| fail(self.0.id()))?);
        let angle = person * 1.2 + var * 0.01;
        Ok(vec![angle.cos(), angle.sin()])
    }
}

fn desc(name: &str, task: ModelTask) -> Option<ModelDescriptor> {
    ModelDescriptor::new(ModelId::new(name, "1.0.0").ok()?, task, [0; 32], 112, 112).ok()
}

const PIXELS: [u8; 48] = [0; 48];

fn frame(ts: u64) -> Option<FrameRef<'static>> {
    FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &PIXELS, Rotation::Deg0, ts).ok()
}

fn service_enroll(handle: i64, subject: &str, ts: u64) -> Vec<i64> {
    let (Some(r), Some(q), Some(e), Some(f)) = (
        repo(handle),
        desc("synthetic-quality", ModelTask::QualityAssessment),
        desc("synthetic-embedder", ModelTask::FaceEmbedding),
        frame(ts),
    ) else {
        return vec![FAIL_HANDLE, 0];
    };
    let Ok(id) = OpaqueSubjectId::new(subject) else {
        return vec![FAIL_ARG, 0];
    };
    let Ok(policy_id) = PolicyId::new("t18", "0.1.0") else {
        return vec![FAIL_ARG, 0];
    };
    let policy = ThresholdPolicy::placeholder_defaults(policy_id);
    let gate = policy.approval_floor().quality();
    let Ok(det_id) = ModelId::new("synthetic-detector", "1.0.0") else {
        return vec![FAIL_ARG, 0, 0, 0, 0];
    };
    let svc = RepositoryEnrollmentService::new(r);
    match svc.enroll(&id, &Det(det_id.clone()), &Qual(q), &Emb(e), &f, &gate) {
        Ok(_) => vec![0, 0],
        Err(RepositoryError::Storage(se)) => vec![storage_code(se), 0],
        Err(_) => vec![30, 0],
    }
}

/// `[status, comparison(0 match,1 inconclusive,2 non-match), approved(0/1), assurance_ok(0/1),
/// similarity*1000]`.
fn service_verify(handle: i64, subject: &str, ts: u64) -> Vec<i64> {
    let (Some(r), Some(q), Some(e), Some(f)) = (
        repo(handle),
        desc("synthetic-quality", ModelTask::QualityAssessment),
        desc("synthetic-embedder", ModelTask::FaceEmbedding),
        frame(ts),
    ) else {
        return vec![FAIL_HANDLE, 0, 0, 0, 0];
    };
    let (Ok(id), Ok(policy_id), Ok(session)) = (
        OpaqueSubjectId::new(subject),
        PolicyId::new("t18", "0.1.0"),
        SessionId::new("t18-session"),
    ) else {
        return vec![FAIL_ARG, 0, 0, 0, 0];
    };
    let policy = ThresholdPolicy::placeholder_defaults(policy_id);
    let Ok(det_id) = ModelId::new("synthetic-detector", "1.0.0") else {
        return vec![FAIL_ARG, 0, 0, 0, 0];
    };
    let svc = RepositoryEnrollmentService::new(r);
    match svc.verify_1to1(
        &id,
        &Det(det_id.clone()),
        &Qual(q),
        &Emb(e),
        &f,
        &policy,
        session,
        &EvidencePolicy::default(),
    ) {
        Ok(rep) => {
            let cmp = match rep.comparison {
                ComparisonMatchResult::Match => 0,
                ComparisonMatchResult::InconclusiveBand => 1,
                ComparisonMatchResult::NonMatch => 2,
            };
            let sim = (f64::from(rep.similarity.similarity().value()) * 1000.0).round();
            #[allow(clippy::cast_possible_truncation)]
            let sim_i = sim as i64;
            vec![
                0,
                cmp,
                i64::from(rep.outcome.decision().is_approved()),
                i64::from(
                    rep.outcome.assurance()
                        == vultus_core::assurance::AssuranceLevel::OfflineUnattested,
                ),
                sim_i,
            ]
        }
        Err(RepositoryError::Storage(se)) => vec![storage_code(se), 0, 0, 0, 0],
        Err(_) => vec![30, 0, 0, 0, 0],
    }
}

macro_rules! export {
    ($name:ident, ($($arg:ident : $ty:ty),*), $body:expr) => {
        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        #[doc = "Test-only harness export."]
        pub extern "system" fn $name<'local>(
            mut unowned_env: EnvUnowned<'local>,
            _this: JObject<'local>,
            $($arg: $ty),*
        ) -> JLongArray<'local> {
            unowned_env
                .with_env(|env| -> Result<JLongArray<'local>, JniError> {
                    let values: Vec<i64> = $body(env);
                    to_array(env, &values)
                })
                .resolve::<crate::android_storage::QuietPolicy>()
        }
    };
}

export!(
    Java_com_vultus_storagetest_Harness_nativeCreate,
    (handle: i64, subject: JString<'local>, seed: i32, count: i32),
    |env: &mut Env<'_>| match (read_string(env, &subject), usize::try_from(count)) {
        (Some(s), Ok(c)) => create_status(handle, &s, seed, c),
        _ => vec![FAIL_ARG, 0, 0],
    }
);

export!(
    Java_com_vultus_storagetest_Harness_nativeRead,
    (handle: i64, subject: JString<'local>),
    |env: &mut Env<'_>| match read_string(env, &subject) {
        Some(s) => read_status(handle, &s),
        None => vec![FAIL_ARG, 0, 0, 0, 0],
    }
);

export!(
    Java_com_vultus_storagetest_Harness_nativeDelete,
    (handle: i64, subject: JString<'local>),
    |env: &mut Env<'_>| match read_string(env, &subject) {
        Some(s) => delete_status(handle, &s),
        None => vec![FAIL_ARG, 0, 0],
    }
);

export!(
    Java_com_vultus_storagetest_Harness_nativeConcurrentCreate,
    (handle: i64, subject: JString<'local>, threads: i32, count: i32),
    |env: &mut Env<'_>| match (
        read_string(env, &subject),
        usize::try_from(threads),
        usize::try_from(count)
    ) {
        (Some(s), Ok(t), Ok(c)) if t > 0 => concurrent_status(handle, &s, t, c),
        _ => vec![FAIL_ARG, 0, 0, 0, 0],
    }
);

export!(
    Java_com_vultus_storagetest_Harness_nativeServiceEnroll,
    (handle: i64, subject: JString<'local>, timestamp: i64),
    |env: &mut Env<'_>| match (read_string(env, &subject), u64::try_from(timestamp)) {
        (Some(s), Ok(ts)) => service_enroll(handle, &s, ts),
        _ => vec![FAIL_ARG, 0],
    }
);

export!(
    Java_com_vultus_storagetest_Harness_nativeServiceVerify,
    (handle: i64, subject: JString<'local>, timestamp: i64),
    |env: &mut Env<'_>| match (read_string(env, &subject), u64::try_from(timestamp)) {
        (Some(s), Ok(ts)) => service_verify(handle, &s, ts),
        _ => vec![FAIL_ARG, 0, 0, 0, 0],
    }
);
