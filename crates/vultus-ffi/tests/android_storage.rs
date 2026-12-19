//! Host tests of the persistent Android repository (envelope, AAD, limits, failure mapping, T17
//! contract, Rust consumer) over a **test-only vault model**.
//!
//! `ModelVault` imitates the AEAD *semantics* (a keyed tag over `aad ‖ iv ‖ ciphertext`, the
//! provider generating the IV, exclusive commit, compare-and-delete). It is not cryptography and
//! is never shipped: real AES-256-GCM through `AndroidKeyStore`/JCE is exercised by the JVM/JNI
//! host test and by the instrumentation on the AVD. Synthetic data only.
#![allow(missing_docs, clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;

use vultus_core::frame::{FrameRef, PixelFormat, Rotation};
use vultus_core::model::ModelId;
use vultus_core::signals::{QualityAssessment, QualityGate, Score, SignalOrigin};
use vultus_core::storage::{
    MAX_BATCH_TEMPLATES, StorageError, SubjectKey, TemplateBatch, TemplateRepository,
};
use vultus_core::template::{AcceptedCapture, Template};
use vultus_ffi::android_storage::{
    AndroidKeystoreRepository, ENVELOPE_MAGIC, IV_LEN, MAX_ENVELOPE_BYTES, MAX_HEADER_BYTES,
    MAX_PLAINTEXT_BYTES, MAX_TEMPLATE_BYTES, TAG_LEN, VaultBackend, VaultFailure, build_aad,
    build_envelope, parse_envelope,
};

const SCOPE: &[u8] = b"scope-a";
const SENTINEL_SUBJECT: &str = "sentinel-subj-t18x";

// --- test-only vault model ---------------------------------------------------------------------

#[derive(Default)]
struct ModelVault {
    scope: Vec<u8>,
    files: Mutex<HashMap<Vec<u8>, Vec<u8>>>,
    counter: AtomicU64,
    key_lost: AtomicBool,
    fail_seal: AtomicBool,
    fail_commit: AtomicBool,
    fail_load: AtomicBool,
    /// Replaces the stored file by a different valid one right before `delete_if_unchanged`.
    swap_before_delete: Mutex<Option<Vec<u8>>>,
    delete_changed_calls: AtomicU64,
}

fn tag_for(aad: &[u8], iv: &[u8], body: &[u8]) -> [u8; TAG_LEN] {
    let mut out = [0_u8; TAG_LEN];
    for (i, chunk) in out.chunks_mut(8).enumerate() {
        let mut h = DefaultHasher::new();
        (i, aad, iv, body).hash(&mut h);
        chunk.copy_from_slice(&h.finish().to_be_bytes());
    }
    out
}

impl ModelVault {
    fn new(scope: &[u8]) -> Arc<Self> {
        Arc::new(Self {
            scope: scope.to_vec(),
            ..Self::default()
        })
    }

    fn file_count(&self) -> usize {
        self.files.lock().expect("lock").len()
    }

    fn raw(&self, subject: &str) -> Option<Vec<u8>> {
        self.files
            .lock()
            .expect("lock")
            .get(subject.as_bytes())
            .cloned()
    }

    fn put_raw(&self, subject: &str, bytes: Vec<u8>) {
        self.files
            .lock()
            .expect("lock")
            .insert(subject.as_bytes().to_vec(), bytes);
    }

    fn check_key(&self) -> Result<(), VaultFailure> {
        if self.key_lost.load(Ordering::SeqCst) {
            Err(VaultFailure::KeyLost)
        } else {
            Ok(())
        }
    }
}

impl VaultBackend for ModelVault {
    fn scope(&self) -> Result<Vec<u8>, VaultFailure> {
        Ok(self.scope.clone())
    }

    fn seal(&self, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, VaultFailure> {
        self.check_key()?;
        if self.fail_seal.load(Ordering::SeqCst) {
            return Err(VaultFailure::KeyUnavailable);
        }
        let n = self.counter.fetch_add(1, Ordering::SeqCst);
        let mut iv = [0_u8; IV_LEN];
        iv[4..].copy_from_slice(&n.to_be_bytes());
        let body: Vec<u8> = plaintext.iter().map(|b| b ^ 0x5A).collect();
        let tag = tag_for(aad, &iv, &body);
        let mut out = iv.to_vec();
        out.extend_from_slice(&body);
        out.extend_from_slice(&tag);
        Ok(out)
    }

    fn open(&self, aad: &[u8], iv: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, VaultFailure> {
        self.check_key()?;
        let split = ciphertext
            .len()
            .checked_sub(TAG_LEN)
            .ok_or(VaultFailure::AuthFailed)?;
        let (body, tag) = ciphertext.split_at(split);
        if tag != tag_for(aad, iv, body) {
            return Err(VaultFailure::AuthFailed);
        }
        Ok(body.iter().map(|b| b ^ 0x5A).collect())
    }

    fn commit_exclusive(&self, subject: &[u8], file: &[u8]) -> Result<(), VaultFailure> {
        self.check_key()?;
        if self.fail_commit.load(Ordering::SeqCst) {
            return Err(VaultFailure::Io);
        }
        let mut files = self.files.lock().map_err(|_| VaultFailure::Io)?;
        if files.contains_key(subject) {
            return Err(VaultFailure::AlreadyExists);
        }
        files.insert(subject.to_vec(), file.to_vec());
        Ok(())
    }

    fn load(&self, subject: &[u8], max_len: usize) -> Result<Vec<u8>, VaultFailure> {
        self.check_key()?;
        if self.fail_load.load(Ordering::SeqCst) {
            return Err(VaultFailure::Io);
        }
        let files = self.files.lock().map_err(|_| VaultFailure::Io)?;
        let f = files.get(subject).ok_or(VaultFailure::NotFound)?;
        if f.len() > max_len {
            return Err(VaultFailure::TooLarge);
        }
        Ok(f.clone())
    }

    fn delete_if_unchanged(&self, subject: &[u8], file: &[u8]) -> Result<(), VaultFailure> {
        self.check_key()?;
        if let Some(replacement) = self.swap_before_delete.lock().expect("lock").take() {
            self.files
                .lock()
                .expect("lock")
                .insert(subject.to_vec(), replacement);
        }
        let mut files = self.files.lock().map_err(|_| VaultFailure::Io)?;
        match files.get(subject) {
            None => Err(VaultFailure::NotFound),
            Some(cur) if cur == file => {
                files.remove(subject);
                Ok(())
            }
            Some(_) => {
                self.delete_changed_calls.fetch_add(1, Ordering::SeqCst);
                Err(VaultFailure::Changed)
            }
        }
    }
}

// --- helpers -----------------------------------------------------------------------------------

fn tpl(model: &str, version: &str, embedding: Vec<f32>) -> Template {
    let buf = [0_u8; 48];
    let frame =
        FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &buf, Rotation::Deg0, 1).unwrap();
    let gate = QualityGate::new(Score::new(0.5).unwrap());
    let q = QualityAssessment::new(Score::new(0.9).unwrap(), vec![], SignalOrigin::Heuristic);
    let cap = AcceptedCapture::try_new(q, &frame, &gate).unwrap();
    Template::from_accepted_capture(&cap, ModelId::new(model, version).unwrap(), embedding).unwrap()
}

fn t(seed: f32) -> Template {
    tpl("stub", "1.0.0", vec![seed, 1.0 - seed / 2.0])
}

fn key(s: &str) -> SubjectKey {
    SubjectKey::new(s).unwrap()
}

fn batch(n: usize, seed: f32) -> TemplateBatch {
    TemplateBatch::new((0..n).map(|_| t(seed)).collect()).unwrap()
}

fn repo(vault: &Arc<ModelVault>) -> AndroidKeystoreRepository {
    AndroidKeystoreRepository::from_backend(Arc::clone(vault) as Arc<dyn VaultBackend>).unwrap()
}

fn fresh() -> (Arc<ModelVault>, AndroidKeystoreRepository) {
    let v = ModelVault::new(SCOPE);
    let r = repo(&v);
    (v, r)
}

// --- independent references --------------------------------------------------------------------

/// Computed outside the code under test (Python `struct`), identical in the Kotlin test.
const GOLDEN_AAD_HEX: &str = "0000000b564c542d54504c2d4141440000000f74656d706c6174652d7265636f7264000100010000000773636f70652d61000000097375626a6563742d61000000047374756200000005312e302e300000000201";
const GOLDEN_ENVELOPE_HEX: &str = "564c54450001000100000004737475620005312e302e3000000002010c000102030405060708090a0b00000014aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn hex(b: &[u8]) -> String {
    use std::fmt::Write as _;
    b.iter().fold(String::new(), |mut acc, x| {
        let _ = write!(acc, "{x:02x}");
        acc
    })
}

#[test]
fn aad_and_envelope_match_independent_golden_vectors() {
    let aad = build_aad(b"scope-a", b"subject-a", b"stub", b"1.0.0", 2, 1);
    assert_eq!(hex(&aad), GOLDEN_AAD_HEX);

    let iv: Vec<u8> = (0..12).collect();
    let ct = vec![0xAA_u8; 20];
    let env = build_envelope(b"stub", b"1.0.0", 2, 1, &iv, &ct).unwrap();
    assert_eq!(hex(&env), GOLDEN_ENVELOPE_HEX);
    let parsed = parse_envelope(&env).unwrap();
    assert_eq!(
        (parsed.model_name, parsed.model_version),
        (&b"stub"[..], &b"1.0.0"[..])
    );
    assert_eq!((parsed.dimension, parsed.count), (2, 1));
    assert_eq!((parsed.iv, parsed.ciphertext), (&iv[..], &ct[..]));
}

#[test]
fn aad_is_unambiguous_across_field_boundaries() {
    // Moving bytes between adjacent fields must change the encoding.
    let a = build_aad(b"ab", b"c", b"stub", b"1", 2, 1);
    let b = build_aad(b"a", b"bc", b"stub", b"1", 2, 1);
    let c = build_aad(b"ab", b"c", b"stu", b"b1", 2, 1);
    assert_ne!(a, b);
    assert_ne!(a, c);
    // Every context element changes the AAD.
    let base = build_aad(b"s", b"x", b"m", b"1", 2, 1);
    for other in [
        build_aad(b"t", b"x", b"m", b"1", 2, 1),
        build_aad(b"s", b"y", b"m", b"1", 2, 1),
        build_aad(b"s", b"x", b"n", b"1", 2, 1),
        build_aad(b"s", b"x", b"m", b"2", 2, 1),
        build_aad(b"s", b"x", b"m", b"1", 3, 1),
        build_aad(b"s", b"x", b"m", b"1", 2, 2),
    ] {
        assert_ne!(base, other);
    }
}

#[test]
fn limits_are_consistent_with_the_template_format() {
    assert_eq!(MAX_TEMPLATE_BYTES, 15 + 255 + 255 + 4 * 4096);
    assert_eq!(
        MAX_PLAINTEXT_BYTES,
        MAX_BATCH_TEMPLATES * (4 + MAX_TEMPLATE_BYTES)
    );
    assert_eq!(MAX_HEADER_BYTES, 546);
    assert_eq!(MAX_ENVELOPE_BYTES, 546 + MAX_PLAINTEXT_BYTES + 16);
}

// --- T17 contract ------------------------------------------------------------------------------

#[test]
fn contract_isolation_duplicates_delete_and_absent() {
    let (_v, r) = fresh();
    let (a, b) = (key("subject-a"), key("subject-b"));
    r.create_exclusive(&a, batch(1, 0.2)).unwrap();
    r.create_exclusive(&b, batch(MAX_BATCH_TEMPLATES, 0.8))
        .unwrap();

    let ra = r.read(&a).unwrap();
    let rb = r.read(&b).unwrap();
    assert_eq!(ra.subject(), &a);
    assert_eq!((ra.len(), rb.len()), (1, MAX_BATCH_TEMPLATES));
    assert_eq!(ra.templates().first().unwrap().embedding(), &[0.2, 0.9][..]);
    assert_eq!(rb.templates().first().unwrap().embedding(), &[0.8, 0.6][..]);

    assert_eq!(
        r.create_exclusive(&a, batch(2, 0.9)),
        Err(StorageError::AlreadyExists)
    );
    assert_eq!(
        r.read(&a).unwrap(),
        ra,
        "duplicate must not alter the record"
    );
    assert_eq!(
        r.read(&key("subject-c")).err(),
        Some(StorageError::NotFound)
    );

    assert_eq!(r.delete_all(&a).unwrap().removed(), 1);
    assert_eq!(r.read(&a).err(), Some(StorageError::NotFound));
    assert_eq!(r.read(&b).unwrap(), rb, "delete of A must preserve B");
    assert_eq!(r.delete_all(&a).err(), Some(StorageError::NotFound));
    assert_eq!(r.delete_all(&b).unwrap().removed(), MAX_BATCH_TEMPLATES);
}

#[test]
fn reopening_a_new_repository_over_the_same_vault_sees_the_data() {
    let (v, r) = fresh();
    r.create_exclusive(&key("subject-a"), batch(3, 0.2))
        .unwrap();
    drop(r);
    let reopened = repo(&v);
    assert_eq!(reopened.read(&key("subject-a")).unwrap().len(), 3);
}

#[test]
fn concurrent_creation_has_exactly_one_winner_across_repositories() {
    for _ in 0..20 {
        let v = ModelVault::new(SCOPE);
        let barrier = Arc::new(Barrier::new(16));
        let handles: Vec<_> = (0..16_u8)
            .map(|i| {
                let v = Arc::clone(&v);
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    let r = repo(&v);
                    barrier.wait();
                    r.create_exclusive(&key("subject-a"), batch(2, 0.1 + f32::from(i) * 0.05))
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert!(
            results
                .iter()
                .filter_map(|r| r.as_ref().err())
                .all(|e| *e == StorageError::AlreadyExists)
        );
        assert_eq!(repo(&v).read(&key("subject-a")).unwrap().len(), 2);
    }
}

// --- authentication and format errors ----------------------------------------------------------

fn read_err(r: &AndroidKeystoreRepository, s: &str) -> (StorageError, VaultFailure) {
    r.read_detailed(&key(s)).expect_err("must fail")
}

#[test]
fn tampering_and_context_mismatch_never_yield_a_set() {
    let (v, r) = fresh();
    r.create_exclusive(&key("subject-a"), batch(2, 0.2))
        .unwrap();
    let original = v.raw("subject-a").unwrap();
    let parsed = parse_envelope(&original).unwrap();
    let ct_off = original.len() - parsed.ciphertext.len();

    // Every single-byte flip of the stored file is rejected (header, IV, ciphertext, tag).
    for i in 0..original.len() {
        let mut bad = original.clone();
        bad[i] ^= 0x01;
        v.put_raw("subject-a", bad);
        let err = r
            .read_detailed(&key("subject-a"))
            .expect_err(&format!("byte {i}"));
        assert!(
            matches!(err.0, StorageError::CorruptRecord),
            "byte {i}: {err:?}"
        );
    }
    // Tag and ciphertext flips specifically map to AuthFailed.
    for i in [ct_off, original.len() - 1] {
        let mut bad = original.clone();
        bad[i] ^= 0x80;
        v.put_raw("subject-a", bad);
        assert_eq!(
            read_err(&r, "subject-a"),
            (StorageError::CorruptRecord, VaultFailure::AuthFailed)
        );
    }

    // Record copied to another subject's name: AAD differs.
    v.put_raw("subject-a", original.clone());
    v.put_raw("subject-b", original.clone());
    assert_eq!(
        read_err(&r, "subject-b"),
        (StorageError::CorruptRecord, VaultFailure::AuthFailed)
    );
    assert_eq!(r.read(&key("subject-a")).unwrap().len(), 2);

    // Same bytes under a different trusted scope.
    let other_scope = repo(&{
        let o = ModelVault::new(b"scope-b");
        o.put_raw("subject-a", original.clone());
        o
    });
    assert_eq!(
        read_err(&other_scope, "subject-a").1,
        VaultFailure::AuthFailed
    );

    // Truncated and extended files are rejected before decryption.
    for len in [0, 3, 10, 40, original.len() - 1] {
        v.put_raw("subject-a", original[..len].to_vec());
        assert_eq!(
            read_err(&r, "subject-a").0,
            StorageError::CorruptRecord,
            "len {len}"
        );
    }
    let mut longer = original.clone();
    longer.push(0);
    v.put_raw("subject-a", longer);
    assert_eq!(read_err(&r, "subject-a").1, VaultFailure::Corrupt);
}

#[test]
fn unknown_versions_and_oversized_fields_are_rejected_without_decryption() {
    let (v, r) = fresh();
    r.create_exclusive(&key("subject-a"), batch(1, 0.2))
        .unwrap();
    let original = v.raw("subject-a").unwrap();

    for (offset, label) in [(4, "envelope version"), (6, "schema version"), (8, "flags")] {
        let mut bad = original.clone();
        bad[offset + 1] = 9;
        v.put_raw("subject-a", bad);
        assert_eq!(
            read_err(&r, "subject-a"),
            (
                StorageError::CorruptRecord,
                VaultFailure::UnsupportedVersion
            ),
            "{label}"
        );
    }
    let mut bad_magic = original.clone();
    bad_magic[..4].copy_from_slice(b"XXXX");
    v.put_raw("subject-a", bad_magic);
    assert_eq!(read_err(&r, "subject-a").1, VaultFailure::Corrupt);

    // `ct_len` claiming more than the limit: TooLarge, before any allocation.
    let ct_len_off = original.len() - parse_envelope(&original).unwrap().ciphertext.len() - 4;
    let mut huge = original.clone();
    huge[ct_len_off..ct_len_off + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    v.put_raw("subject-a", huge);
    assert_eq!(
        read_err(&r, "subject-a"),
        (StorageError::CorruptRecord, VaultFailure::TooLarge)
    );

    // File larger than MAX_ENVELOPE_BYTES: refused by the vault `load` cap.
    v.put_raw("subject-a", vec![0_u8; MAX_ENVELOPE_BYTES + 1]);
    assert_eq!(
        read_err(&r, "subject-a"),
        (StorageError::CorruptRecord, VaultFailure::TooLarge)
    );
    // And by the parser even if a backend ignored the cap.
    assert_eq!(
        parse_envelope(&vec![0_u8; MAX_ENVELOPE_BYTES + 1]).err(),
        Some(VaultFailure::TooLarge)
    );
}

#[test]
fn header_claims_must_match_the_authenticated_plaintext() {
    // A header model that differs from the plaintext templates would fail authentication (AAD).
    // Build a record whose header and AAD agree, but whose plaintext holds another model: the
    // post-authentication validation must reject it.
    let (v, r) = fresh();
    let subject = "subject-a";
    let item = tpl("other", "9", vec![0.2, 0.9]).encode().unwrap();
    let mut plain = u32::try_from(item.len()).unwrap().to_be_bytes().to_vec();
    plain.extend_from_slice(&item);
    let aad = build_aad(SCOPE, subject.as_bytes(), b"stub", b"1.0.0", 2, 1);
    let sealed = v.seal(&aad, &plain).unwrap();
    let (iv, ct) = sealed.split_at(IV_LEN);
    v.put_raw(
        subject,
        build_envelope(b"stub", b"1.0.0", 2, 1, iv, ct).unwrap(),
    );
    assert_eq!(
        read_err(&r, subject),
        (StorageError::CorruptRecord, VaultFailure::Corrupt)
    );

    // Count in header larger than the items present, and trailing bytes.
    let good = t(0.2).encode().unwrap();
    let mut one = u32::try_from(good.len()).unwrap().to_be_bytes().to_vec();
    one.extend_from_slice(&good);
    for (count, body) in [(2_u8, one.clone()), (1_u8, [one.clone(), vec![0]].concat())] {
        let aad = build_aad(SCOPE, subject.as_bytes(), b"stub", b"1.0.0", 2, count);
        let sealed = v.seal(&aad, &body).unwrap();
        let (iv, ct) = sealed.split_at(IV_LEN);
        v.put_raw(
            subject,
            build_envelope(b"stub", b"1.0.0", 2, count, iv, ct).unwrap(),
        );
        assert_eq!(read_err(&r, subject).1, VaultFailure::Corrupt);
    }
}

// --- failures, atomicity, key lifecycle --------------------------------------------------------

#[test]
fn write_failures_leave_no_partial_state_and_never_overwrite() {
    let (v, r) = fresh();
    let a = key("subject-a");
    v.fail_seal.store(true, Ordering::SeqCst);
    assert_eq!(
        r.create_exclusive(&a, batch(3, 0.2)),
        Err(StorageError::WriteFailed)
    );
    v.fail_seal.store(false, Ordering::SeqCst);
    v.fail_commit.store(true, Ordering::SeqCst);
    assert_eq!(
        r.create_exclusive(&a, batch(3, 0.2)),
        Err(StorageError::WriteFailed)
    );
    v.fail_commit.store(false, Ordering::SeqCst);
    assert_eq!(v.file_count(), 0);

    r.create_exclusive(&a, batch(1, 0.2)).unwrap();
    let before = v.raw("subject-a").unwrap();
    v.fail_seal.store(true, Ordering::SeqCst);
    assert_eq!(
        r.create_exclusive(&a, batch(8, 0.9)),
        Err(StorageError::WriteFailed)
    );
    v.fail_seal.store(false, Ordering::SeqCst);
    assert_eq!(
        r.create_exclusive(&a, batch(8, 0.9)),
        Err(StorageError::AlreadyExists)
    );
    assert_eq!(
        v.raw("subject-a").unwrap(),
        before,
        "existing record must be byte-identical"
    );
}

#[test]
fn key_loss_is_reported_not_treated_as_empty_and_preserves_records() {
    let (v, r) = fresh();
    r.create_exclusive(&key("subject-a"), batch(1, 0.2))
        .unwrap();
    let before = v.raw("subject-a").unwrap();
    v.key_lost.store(true, Ordering::SeqCst);
    assert_eq!(
        r.read_detailed(&key("subject-a")).err(),
        Some((StorageError::ReadFailed, VaultFailure::KeyLost))
    );
    assert_eq!(
        r.read_detailed(&key("subject-z")).err(),
        Some((StorageError::ReadFailed, VaultFailure::KeyLost)),
        "absence must not mask a lost key"
    );
    assert_eq!(
        r.delete_all_detailed(&key("subject-a")).err(),
        Some((StorageError::DeleteFailed, VaultFailure::KeyLost))
    );
    assert_eq!(
        r.create_exclusive(&key("subject-b"), batch(1, 0.3)),
        Err(StorageError::WriteFailed)
    );
    v.key_lost.store(false, Ordering::SeqCst);
    assert_eq!(v.raw("subject-a").unwrap(), before);
    assert_eq!(r.read(&key("subject-a")).unwrap().len(), 1);
}

#[test]
fn read_failure_is_typed() {
    let (v, r) = fresh();
    r.create_exclusive(&key("subject-a"), batch(1, 0.2))
        .unwrap();
    v.fail_load.store(true, Ordering::SeqCst);
    assert_eq!(r.read(&key("subject-a")), Err(StorageError::ReadFailed));
}

#[test]
fn delete_refuses_unauthenticated_records_and_removes_nothing() {
    let (v, r) = fresh();
    r.create_exclusive(&key("subject-a"), batch(2, 0.2))
        .unwrap();
    r.create_exclusive(&key("subject-b"), batch(1, 0.8))
        .unwrap();
    let mut bad = v.raw("subject-a").unwrap();
    let last = bad.len() - 1;
    bad[last] ^= 1;
    v.put_raw("subject-a", bad.clone());
    assert_eq!(
        r.delete_all_detailed(&key("subject-a")).err(),
        Some((StorageError::DeleteFailed, VaultFailure::AuthFailed))
    );
    assert_eq!(
        v.raw("subject-a").unwrap(),
        bad,
        "record that does not authenticate is not removed"
    );
    assert_eq!(r.read(&key("subject-b")).unwrap().len(), 1);
}

#[test]
fn delete_stops_when_the_record_was_recreated_after_authentication() {
    let (v, r) = fresh();
    r.create_exclusive(&key("subject-a"), batch(2, 0.2))
        .unwrap();
    // Deterministic race: right before the removal, someone else deleted A and enrolled it again
    // with a different (valid) batch of 5 templates.
    let newer = {
        let o = ModelVault::new(SCOPE);
        let ro = repo(&o);
        ro.create_exclusive(&key("subject-a"), batch(5, 0.7))
            .unwrap();
        o.raw("subject-a").unwrap()
    };
    *v.swap_before_delete.lock().unwrap() = Some(newer.clone());

    // The old request authenticated the 2-template record. It must stop: no retry against the new
    // record, nothing removed, and the failure is typed (`DeleteFailed` / `Changed`).
    assert_eq!(
        r.delete_all_detailed(&key("subject-a")).err(),
        Some((StorageError::DeleteFailed, VaultFailure::Changed))
    );
    assert_eq!(
        v.delete_changed_calls.load(Ordering::SeqCst),
        1,
        "no second attempt"
    );
    assert_eq!(
        v.raw("subject-a").unwrap(),
        newer,
        "the new record is byte-identical"
    );
    let set = r.read(&key("subject-a")).unwrap();
    assert_eq!(set.len(), 5, "the new batch is intact and readable");

    // Only an explicit, new request removes the new record, reporting its own count.
    assert_eq!(r.delete_all(&key("subject-a")).unwrap().removed(), 5);
    assert_eq!(v.file_count(), 0);
}

// --- privacy -----------------------------------------------------------------------------------

#[test]
fn stored_files_and_debug_output_contain_no_identity_or_plaintext_template() {
    let (v, r) = fresh();
    let s = key(SENTINEL_SUBJECT);
    r.create_exclusive(
        &s,
        TemplateBatch::new(vec![tpl("stub", "1.0.0", vec![0.313_37, 0.424_24])]).unwrap(),
    )
    .unwrap();
    let file = v.raw(SENTINEL_SUBJECT).unwrap();
    // The model's file name here is the subject only because this model uses it as the key; the
    // real Kotlin vault derives an HMAC name (checked in the JVM/AVD tests).
    assert!(file.starts_with(&ENVELOPE_MAGIC));
    assert!(
        !file.windows(4).any(|w| w == b"VLTT"),
        "plaintext template must not be stored"
    );
    assert!(
        !file
            .windows(SENTINEL_SUBJECT.len())
            .any(|w| w == SENTINEL_SUBJECT.as_bytes())
    );
    for needle in [0.313_37_f32, 0.424_24_f32] {
        let le = needle.to_le_bytes();
        assert!(!file.windows(4).any(|w| w == le), "raw float found in file");
    }

    let texts = [
        format!("{r:?}"),
        format!("{:?}", r.read_detailed(&key("subject-none")).err()),
        format!("{:?}", VaultFailure::AuthFailed),
        VaultFailure::KeyLost.to_string(),
    ];
    for t in texts {
        assert!(!t.contains(SENTINEL_SUBJECT), "{t}");
    }
    for e in [StorageError::CorruptRecord, StorageError::ReadFailed] {
        assert!(!e.to_string().contains(SENTINEL_SUBJECT));
    }
}

// --- Rust consumer over the persistent repository ---------------------------------------------

mod consumer {
    use super::*;
    use vultus_core::assurance::AssuranceLevel;
    use vultus_core::model::{
        BoundingBox, FaceDetection, InferenceError, ModelDescriptor, ModelTask,
    };
    use vultus_core::policy::{DecisionPolicy, PolicyId, ThresholdPolicy};
    use vultus_core::verification::{EvidencePolicy, SessionId};
    use vultus_infer::blazeface::{BlazeFaceScratch, DetectedFace};
    use vultus_infer::pipeline::{
        KeypointFaceDetector, KeypointFaceEmbedder, KeypointQualityAssessor, OpaqueSubjectId,
    };
    use vultus_infer::preprocess::Point2f;
    use vultus_infer::storage::{RepositoryEnrollmentService, RepositoryError};
    use vultus_infer::yuv::FrameScratch;

    struct Det;
    impl KeypointFaceDetector for Det {
        fn detect_faces_with_keypoints(
            &self,
            _: &FrameRef<'_>,
            _: &mut FrameScratch,
            _: &mut BlazeFaceScratch,
        ) -> Result<Vec<DetectedFace>, InferenceError> {
            let bbox = BoundingBox::new(1.0, 1.0, 8.0, 8.0).unwrap();
            let p = |x, y| Point2f { x, y };
            Ok(vec![DetectedFace {
                detection: FaceDetection::new(
                    bbox,
                    Score::new(0.99).unwrap(),
                    SignalOrigin::Heuristic,
                ),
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
            Ok(QualityAssessment::new(
                Score::new(0.95).unwrap(),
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
            let angle = f32::from(u16::try_from(ts / 100).unwrap()) * 1.2
                + f32::from(u16::try_from(ts % 100).unwrap()) * 0.01;
            Ok(vec![angle.cos(), angle.sin()])
        }
    }
    fn desc(name: &str, task: ModelTask) -> ModelDescriptor {
        ModelDescriptor::new(
            ModelId::new(name, "1.0.0").unwrap(),
            task,
            [0; 32],
            112,
            112,
        )
        .unwrap()
    }
    const PIXELS: [u8; 48] = [0; 48];
    fn frame(ts: u64) -> FrameRef<'static> {
        FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &PIXELS, Rotation::Deg0, ts).unwrap()
    }

    #[test]
    fn t17_service_runs_over_the_persistent_repository_and_never_approves() {
        let v = ModelVault::new(SCOPE);
        let svc = RepositoryEnrollmentService::new(repo(&v));
        let (qual, emb) = (
            Qual(desc("q", ModelTask::QualityAssessment)),
            Emb(desc("e", ModelTask::FaceEmbedding)),
        );
        let policy = ThresholdPolicy::placeholder_defaults(PolicyId::new("t18", "0.1.0").unwrap());
        let gate = policy.approval_floor().quality();
        let (a, b) = (
            OpaqueSubjectId::new("subject-a").unwrap(),
            OpaqueSubjectId::new("subject-b").unwrap(),
        );

        svc.enroll(&a, &Det, &qual, &emb, &frame(100), &gate)
            .unwrap();
        svc.enroll(&b, &Det, &qual, &emb, &frame(200), &gate)
            .unwrap();
        assert_eq!(
            svc.enroll(&a, &Det, &qual, &emb, &frame(300), &gate).err(),
            Some(RepositoryError::Storage(StorageError::AlreadyExists))
        );
        let verify = |svc: &RepositoryEnrollmentService<AndroidKeystoreRepository>,
                      s: &OpaqueSubjectId,
                      ts| {
            svc.verify_1to1(
                s,
                &Det,
                &qual,
                &emb,
                &frame(ts),
                &policy,
                SessionId::new("s").unwrap(),
                &EvidencePolicy::default(),
            )
        };
        let ok = verify(&svc, &a, 104).unwrap();
        assert_eq!(ok.outcome.assurance(), AssuranceLevel::OfflineUnattested);
        assert!(!ok.outcome.decision().is_approved());
        assert!(ok.similarity.similarity().value() > 0.9);
        let cross = verify(&svc, &a, 207).unwrap();
        assert!(cross.similarity.similarity().value() < 0.45);
        assert!(!cross.outcome.decision().is_approved());

        // A new service over a reopened repository (same vault) still verifies A and B.
        let reopened = RepositoryEnrollmentService::new(repo(&v));
        assert!(
            verify(&reopened, &b, 205)
                .unwrap()
                .similarity
                .similarity()
                .value()
                > 0.9
        );
        assert_eq!(svc.delete_subject(&a).unwrap().removed(), 1);
        assert_eq!(
            verify(&reopened, &a, 104).err(),
            Some(RepositoryError::Storage(StorageError::NotFound))
        );
        assert!(verify(&reopened, &b, 205).is_ok());

        // A tampered record is never verified and produces no report.
        let before_cmp = reopened.comparisons_executed();
        let mut raw = v.raw("subject-b").unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 1;
        v.put_raw("subject-b", raw);
        assert_eq!(
            verify(&reopened, &b, 205).err(),
            Some(RepositoryError::Storage(StorageError::CorruptRecord))
        );
        assert_eq!(
            reopened.comparisons_executed(),
            before_cmp,
            "no comparison on the tampered record"
        );
    }
}
