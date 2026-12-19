//! Contract tests for the replaceable template repository (`REQ-TPL-001`, `REQ-TPL-002`,
//! `REQ-TPL-004`, `REQ-VER-002`, `REQ-VER-005`, `REQ-LCY-001`, `REQ-LCY-002`, `ADR-0005`).
//!
//! The same generic contract suite runs against the reference implementation and against an
//! independent test adapter, proving that the contract is replaceable. Synthetic data only.

#![allow(missing_docs, clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier, RwLock};
use std::thread;

use vultus_core::frame::{FrameRef, PixelFormat, Rotation};
use vultus_core::model::ModelId;
use vultus_core::signals::{QualityAssessment, QualityGate, Score, SignalOrigin};
use vultus_core::storage::{
    DeletionReceipt, InMemoryTemplateRepository, MAX_BATCH_TEMPLATES, MAX_SUBJECT_KEY_BYTES,
    StorageError, SubjectKey, TemplateBatch, TemplateRepository, TemplateSet, read_checked,
};
use vultus_core::template::{AcceptedCapture, Template};

const SENTINEL_SUBJECT: &str = "sentinel-subject-q7x9";
const SENTINEL_MODEL: &str = "sentinel-model-k3m5";
const SENTINEL_A: f32 = 0.313_37;
const SENTINEL_B: f32 = 0.424_24;

fn tpl(model: &str, version: &str, embedding: Vec<f32>) -> Template {
    let buf = [0_u8; 4 * 4 * 3];
    let frame =
        FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &buf, Rotation::Deg0, 1).expect("frame");
    let gate = QualityGate::new(Score::new(0.5).expect("score"));
    let quality = QualityAssessment::new(
        Score::new(0.9).expect("score"),
        vec![],
        SignalOrigin::Heuristic,
    );
    let cap = AcceptedCapture::try_new(quality, &frame, &gate).expect("capture");
    Template::from_accepted_capture(
        &cap,
        ModelId::new(model, version).expect("model"),
        embedding,
    )
    .expect("template")
}

fn t(seed: f32) -> Template {
    tpl("stub", "1.0.0", vec![seed, 1.0 - seed / 2.0])
}

fn key(s: &str) -> SubjectKey {
    SubjectKey::new(s).expect("key")
}

fn batch(n: usize, seed: f32) -> TemplateBatch {
    TemplateBatch::new((0..n).map(|_| t(seed)).collect()).expect("batch")
}

// --- independent adapter used to prove replaceability and to inject faults/corruption ---------

#[derive(Default)]
struct MapRepository {
    inner: RwLock<HashMap<String, Vec<Template>>>,
    fail_read: AtomicBool,
    fail_write: AtomicBool,
    fail_delete: AtomicBool,
    /// Returns every record labelled with this fixed (wrong) key when set.
    relabel_to: RwLock<Option<SubjectKey>>,
    /// Returns an empty record instead of the stored one when set.
    corrupt_empty: AtomicBool,
}

impl TemplateRepository for MapRepository {
    fn create_exclusive(&self, s: &SubjectKey, b: TemplateBatch) -> Result<(), StorageError> {
        if self.fail_write.load(Ordering::SeqCst) {
            return Err(StorageError::WriteFailed);
        }
        let mut m = self.inner.write().map_err(|_| StorageError::WriteFailed)?;
        if m.contains_key(s.as_str()) {
            return Err(StorageError::AlreadyExists);
        }
        m.insert(s.as_str().to_owned(), b.into_templates());
        Ok(())
    }

    fn read(&self, s: &SubjectKey) -> Result<TemplateSet, StorageError> {
        if self.fail_read.load(Ordering::SeqCst) {
            return Err(StorageError::ReadFailed);
        }
        let m = self.inner.read().map_err(|_| StorageError::ReadFailed)?;
        let v = m.get(s.as_str()).ok_or(StorageError::NotFound)?.clone();
        let label = self
            .relabel_to
            .read()
            .map_err(|_| StorageError::ReadFailed)?
            .clone()
            .unwrap_or_else(|| s.clone());
        let v = if self.corrupt_empty.load(Ordering::SeqCst) {
            vec![]
        } else {
            v
        };
        TemplateSet::new(label, v)
    }

    fn delete_all(&self, s: &SubjectKey) -> Result<DeletionReceipt, StorageError> {
        if self.fail_delete.load(Ordering::SeqCst) {
            return Err(StorageError::DeleteFailed);
        }
        let mut m = self.inner.write().map_err(|_| StorageError::DeleteFailed)?;
        let v = m.remove(s.as_str()).ok_or(StorageError::NotFound)?;
        Ok(DeletionReceipt::new(v.len()))
    }
}

// --- generic contract suite --------------------------------------------------------------------

fn contract_isolation_and_duplicates<R: TemplateRepository + ?Sized>(repo: &R) {
    let (a, b) = (key("subject-a"), key("subject-b"));
    repo.create_exclusive(&a, batch(1, 0.2)).expect("create a");
    repo.create_exclusive(&b, batch(3, 0.8)).expect("create b");

    let ra = read_checked(repo, &a).expect("read a");
    let rb = read_checked(repo, &b).expect("read b");
    assert_eq!(ra.len(), 1);
    assert_eq!(rb.len(), 3);
    assert_eq!(
        ra.templates().first().map(Template::embedding),
        Some(&[0.2, 0.9][..])
    );
    assert_eq!(
        rb.templates().first().map(Template::embedding),
        Some(&[0.8, 0.6][..])
    );

    // Duplicate creation (any content) is refused and the original is untouched.
    assert_eq!(
        repo.create_exclusive(&a, batch(2, 0.9)),
        Err(StorageError::AlreadyExists)
    );
    let ra2 = read_checked(repo, &a).expect("read a again");
    assert_eq!(ra2, ra, "duplicate must not alter existing record");

    // Repeated reads are stable.
    assert_eq!(read_checked(repo, &b).expect("read b again"), rb);

    // Absent identity: typed error, no fallback to any other identity.
    assert_eq!(
        read_checked(repo, &key("subject-c")).err(),
        Some(StorageError::NotFound)
    );
}

fn contract_delete<R: TemplateRepository>(repo: &R) {
    let (a, b) = (key("subject-a"), key("subject-b"));
    repo.create_exclusive(&a, batch(3, 0.2)).expect("create a");
    repo.create_exclusive(&b, batch(2, 0.8)).expect("create b");
    let before_b = read_checked(repo, &b).expect("b");

    let receipt = repo.delete_all(&a).expect("delete a");
    assert_eq!(receipt.removed(), 3);
    assert_eq!(read_checked(repo, &a).err(), Some(StorageError::NotFound));
    assert_eq!(read_checked(repo, &b).expect("b after"), before_b);

    // Repeated deletion: NotFound and no other record changes.
    assert_eq!(repo.delete_all(&a).err(), Some(StorageError::NotFound));
    assert_eq!(read_checked(repo, &b).expect("b after 2"), before_b);

    // Deleting does not authorize anything; creating again is an explicit new operation.
    repo.create_exclusive(&a, batch(1, 0.5)).expect("recreate");
    assert_eq!(read_checked(repo, &a).expect("a").len(), 1);
}

fn contract_empty_instances_are_independent<R: TemplateRepository + Default>() {
    let first = R::default();
    first
        .create_exclusive(&key("subject-a"), batch(1, 0.2))
        .expect("create");
    let second = R::default();
    assert_eq!(
        read_checked(&second, &key("subject-a")).err(),
        Some(StorageError::NotFound)
    );
}

#[test]
fn reference_repository_satisfies_contract() {
    contract_isolation_and_duplicates(&InMemoryTemplateRepository::new());
    contract_delete(&InMemoryTemplateRepository::new());
    contract_empty_instances_are_independent::<InMemoryTemplateRepository>();
}

#[test]
fn independent_adapter_satisfies_same_contract() {
    contract_isolation_and_duplicates(&MapRepository::default());
    contract_delete(&MapRepository::default());
    contract_empty_instances_are_independent::<MapRepository>();
}

#[test]
fn contract_works_through_trait_object() {
    let repos: Vec<Box<dyn TemplateRepository>> = vec![
        Box::new(InMemoryTemplateRepository::new()),
        Box::new(MapRepository::default()),
    ];
    for repo in &repos {
        contract_isolation_and_duplicates(repo.as_ref());
    }
}

// --- identity validation -----------------------------------------------------------------------

#[test]
fn invalid_identities_are_rejected_and_boundaries_accepted() {
    for bad in [
        "",
        " ",
        "a b",
        "a/b",
        "a\n",
        "ação",
        "x@y",
        &"a".repeat(MAX_SUBJECT_KEY_BYTES + 1),
    ] {
        assert_eq!(
            SubjectKey::new(bad).err(),
            Some(StorageError::InvalidIdentity),
            "{bad:?}"
        );
    }
    assert!(SubjectKey::new("a").is_ok());
    assert!(SubjectKey::new("a".repeat(MAX_SUBJECT_KEY_BYTES)).is_ok());
    assert!(SubjectKey::new("Az09._:-").is_ok());
}

// --- batch validation --------------------------------------------------------------------------

#[test]
fn batch_boundaries_and_compatibility() {
    assert_eq!(
        TemplateBatch::new(vec![]).err(),
        Some(StorageError::EmptyBatch)
    );
    assert!(TemplateBatch::new((0..MAX_BATCH_TEMPLATES).map(|_| t(0.2)).collect()).is_ok());
    assert_eq!(
        TemplateBatch::new((0..=MAX_BATCH_TEMPLATES).map(|_| t(0.2)).collect()).err(),
        Some(StorageError::BatchTooLarge)
    );
    assert_eq!(
        TemplateBatch::new(vec![t(0.2), tpl("other", "1.0.0", vec![0.2, 0.9])]).err(),
        Some(StorageError::IncompatibleModel)
    );
    assert_eq!(
        TemplateBatch::new(vec![t(0.2), tpl("stub", "2.0.0", vec![0.2, 0.9])]).err(),
        Some(StorageError::IncompatibleModel),
        "same name, other version"
    );
    assert_eq!(
        TemplateBatch::new(vec![t(0.2), tpl("stub", "1.0.0", vec![0.2, 0.9, 0.1])]).err(),
        Some(StorageError::IncompatibleDimension)
    );
}

#[test]
fn invalid_batch_has_no_effect_on_repository() {
    let repo = InMemoryTemplateRepository::new();
    let a = key("subject-a");
    // The batch cannot even be built, so there is nothing to submit.
    assert!(TemplateBatch::new(vec![t(0.2), tpl("other", "1", vec![0.2, 0.9])]).is_err());
    assert_eq!(repo.read(&a).err(), Some(StorageError::NotFound));
}

// --- adapter faults and corruption -------------------------------------------------------------

#[test]
fn write_failure_leaves_no_partial_state() {
    let repo = MapRepository::default();
    let a = key("subject-a");
    repo.fail_write.store(true, Ordering::SeqCst);
    assert_eq!(
        repo.create_exclusive(&a, batch(3, 0.2)),
        Err(StorageError::WriteFailed)
    );
    repo.fail_write.store(false, Ordering::SeqCst);
    assert_eq!(repo.read(&a).err(), Some(StorageError::NotFound));
    repo.create_exclusive(&a, batch(3, 0.2)).expect("retry");
}

#[test]
fn read_and_delete_failures_are_typed_and_preserve_data() {
    let repo = MapRepository::default();
    let a = key("subject-a");
    repo.create_exclusive(&a, batch(2, 0.2)).expect("create");
    repo.fail_read.store(true, Ordering::SeqCst);
    assert_eq!(
        read_checked(&repo, &a).err(),
        Some(StorageError::ReadFailed)
    );
    repo.fail_read.store(false, Ordering::SeqCst);
    repo.fail_delete.store(true, Ordering::SeqCst);
    assert_eq!(repo.delete_all(&a).err(), Some(StorageError::DeleteFailed));
    repo.fail_delete.store(false, Ordering::SeqCst);
    assert_eq!(read_checked(&repo, &a).expect("intact").len(), 2);
}

#[test]
fn swapped_valid_records_are_detected_by_label_check() {
    let repo = MapRepository::default();
    let (a, b) = (key("subject-a"), key("subject-b"));
    repo.create_exclusive(&a, batch(1, 0.2)).expect("a");
    repo.create_exclusive(&b, batch(1, 0.8)).expect("b");
    *repo.relabel_to.write().expect("lock") = Some(b.clone());
    assert_eq!(
        read_checked(&repo, &a).err(),
        Some(StorageError::SubjectMismatch)
    );
}

#[test]
fn corrupt_sets_are_rejected() {
    let repo = MapRepository::default();
    let a = key("subject-a");
    repo.create_exclusive(&a, batch(1, 0.2)).expect("a");
    repo.corrupt_empty.store(true, Ordering::SeqCst);
    assert_eq!(
        read_checked(&repo, &a).err(),
        Some(StorageError::CorruptRecord)
    );

    assert_eq!(
        TemplateSet::new(a.clone(), vec![]).err(),
        Some(StorageError::CorruptRecord)
    );
    assert_eq!(
        TemplateSet::new(a.clone(), vec![t(0.2), tpl("other", "1", vec![0.2, 0.9])]).err(),
        Some(StorageError::CorruptRecord)
    );
    assert_eq!(
        TemplateSet::new(a.clone(), vec![t(0.2), tpl("stub", "1.0.0", vec![0.2])]).err(),
        Some(StorageError::CorruptRecord)
    );
    assert_eq!(
        TemplateSet::new(a, (0..=MAX_BATCH_TEMPLATES).map(|_| t(0.2)).collect()).err(),
        Some(StorageError::CorruptRecord)
    );
}

// --- concurrency -------------------------------------------------------------------------------

fn exclusive_under_concurrency<R: TemplateRepository + 'static>(repo: R) {
    const THREADS: usize = 16;
    let repo = Arc::new(repo);
    let barrier = Arc::new(Barrier::new(THREADS));
    let handles: Vec<_> = (0..THREADS)
        .map(|i| {
            let repo = Arc::clone(&repo);
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                let seed = 0.1 + 0.05 * f32::from(u8::try_from(i).expect("small"));
                barrier.wait();
                repo.create_exclusive(&key("subject-a"), batch(2, seed))
            })
        })
        .collect();
    let results: Vec<_> = handles
        .into_iter()
        .map(|h| h.join().expect("join"))
        .collect();
    assert_eq!(
        results.iter().filter(|r| r.is_ok()).count(),
        1,
        "exactly one winner"
    );
    assert!(
        results
            .iter()
            .filter(|r| r.is_err())
            .all(|r| *r == Err(StorageError::AlreadyExists))
    );
    let stored = read_checked(repo.as_ref(), &key("subject-a")).expect("stored");
    assert_eq!(stored.len(), 2, "winner batch stored whole");
}

#[test]
fn concurrent_creation_is_exclusive() {
    for _ in 0..20 {
        exclusive_under_concurrency(InMemoryTemplateRepository::new());
        exclusive_under_concurrency(MapRepository::default());
    }
}

// --- privacy -----------------------------------------------------------------------------------

#[test]
fn debug_display_and_errors_never_leak_sentinels() {
    let sentinel_tpl = tpl(SENTINEL_MODEL, "9.9.9", vec![SENTINEL_A, SENTINEL_B]);
    let k = key(SENTINEL_SUBJECT);
    let b = TemplateBatch::new(vec![sentinel_tpl.clone()]).expect("batch");
    let repo = InMemoryTemplateRepository::new();
    repo.create_exclusive(&k, b.clone()).expect("create");
    let set = repo.read(&k).expect("read");
    let receipt = repo.delete_all(&k).expect("delete");

    let errors = [
        StorageError::InvalidIdentity,
        StorageError::EmptyBatch,
        StorageError::BatchTooLarge,
        StorageError::IncompatibleModel,
        StorageError::IncompatibleDimension,
        StorageError::IncompatibleFormat,
        StorageError::AlreadyExists,
        StorageError::NotFound,
        StorageError::CorruptRecord,
        StorageError::SubjectMismatch,
        StorageError::ReadFailed,
        StorageError::WriteFailed,
        StorageError::DeleteFailed,
    ];
    let mut rendered = vec![
        format!("{k:?}"),
        format!("{b:?}"),
        format!("{set:?}"),
        format!("{receipt:?}"),
        format!("{repo:?}"),
        format!("{:#?}", repo.read(&k)),
        format!("{:?}", SubjectKey::new("bad id")),
    ];
    for e in errors {
        rendered.push(format!("{e}"));
        rendered.push(format!("{e:?}"));
        assert!(std::error::Error::source(&e).is_none());
    }
    // Chained: an adapter error boxed as dyn Error and walked through its sources.
    let boxed: Box<dyn std::error::Error> = Box::new(StorageError::SubjectMismatch);
    let mut cur: Option<&dyn std::error::Error> = Some(boxed.as_ref());
    while let Some(e) = cur {
        rendered.push(e.to_string());
        cur = e.source();
    }

    let embedding_digits = ["0.31337", "0.42424", "0.313", "0.424"];
    for text in &rendered {
        assert!(!text.contains(SENTINEL_SUBJECT), "{text}");
        for d in embedding_digits {
            assert!(!text.contains(d), "{text}");
        }
    }
    // Model id and dimension are non-identifying metadata and are the only content shown by
    // batch/set Debug; errors, keys, receipts and the repository never mention the model.
    assert!(format!("{b:?}").contains(SENTINEL_MODEL));
    for text in rendered
        .iter()
        .filter(|t| !t.starts_with("TemplateBatch") && !t.starts_with("TemplateSet"))
    {
        assert!(
            !text.contains(SENTINEL_MODEL) || text.contains("Ok("),
            "{text}"
        );
    }
}

#[test]
fn template_and_session_debug_are_redacted() {
    use vultus_core::verification::SessionId;
    let template = t(SENTINEL_A);
    let text = format!("{template:?} {:#?}", vec![template.clone()]);
    for d in ["0.31337", "0.313", "0.84", "0.8433"] {
        assert!(!text.contains(d), "{text}");
    }
    assert!(text.contains("dimension"), "{text}");
    // Behaviour and accessors are unchanged.
    assert_eq!(template.embedding().len(), template.dimension());
    let session = SessionId::new("sentinel-session-r6p1").expect("session");
    assert!(!format!("{session:?}").contains("sentinel-session-r6p1"));
    assert_eq!(session.as_str(), "sentinel-session-r6p1");
}
