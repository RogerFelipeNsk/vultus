//! Replaceable, volatile biometric template storage contract (`REQ-TPL-001`, `REQ-TPL-002`,
//! `REQ-TPL-004`, `REQ-TPL-005`, `REQ-VER-002`, `REQ-VER-005`, `REQ-ENR-004`, `REQ-ENR-005`,
//! `REQ-ENR-006`, `REQ-LCY-001`, `REQ-LCY-002`, `REQ-LCY-004`, `ADR-0005`, `ADR-0010`).
//!
//! # Two planes
//!
//! * **Trusted adapter plane (this module).** [`TemplateRepository`] is the contract between the
//!   SDK and a *trusted* storage adapter. This plane is the only place that handles
//!   [`Template`]s directly ([`TemplateBatch`] in, [`TemplateSet`] out). The adapter is part of
//!   the trusted computing base: the SDK cannot prove that it returns the records that were
//!   written for a subject. It only revalidates structure, model/dimension coherence and that the
//!   returned set is labelled with the requested [`SubjectKey`]. A trusted adapter that
//!   deliberately relabels a *valid* record set under another key is **not detectable** here.
//!   Binding a template to its subject cryptographically (authenticated encryption with the
//!   subject key as associated data, keys in Android Keystore / iOS Secure Enclave) is a future
//!   adapter concern and is not provided by this version.
//! * **Consumer plane (`vultus-infer`).** The high-level enrollment/verification service accepts
//!   frames and opaque identities only. It exposes no way to inject bytes or templates.
//!
//! # Authorization is the application's job
//!
//! The contract performs **no authorization**. A call to [`TemplateRepository::delete_all`] does
//! not prove that the caller may delete, and a successful deletion does not by itself authorize a
//! new enrollment. The application must authenticate/authorize the actor before deleting a
//! subject, and must make an explicit decision before enrolling the same identity again. The
//! repository never overwrites, never lists identities and never searches 1:N.
//!
//! # Verification support in this version
//!
//! A repository may hold up to [`MAX_BATCH_TEMPLATES`] templates per identity (a prototype limit,
//! not a biometric recommendation). The 1:1 verification of the high-level service supports only
//! identities with **exactly one** template. A multi-template record cannot be verified in this
//! version: no aggregation policy (max, mean, any-of) is defined or invented.
//!
//! # Memory limits
//!
//! Data lives only in RAM. Dropping a repository releases memory but does **not** zeroize it:
//! copies may remain in allocator pages, swap or core dumps. There is no persistence, no
//! encryption at rest and no synchronization in this version.
//!
//! # Example
//!
//! ```
//! use vultus_core::frame::{FrameRef, PixelFormat, Rotation};
//! use vultus_core::model::ModelId;
//! use vultus_core::signals::{QualityAssessment, QualityGate, Score, SignalOrigin};
//! use vultus_core::storage::{
//!     InMemoryTemplateRepository, StorageError, SubjectKey, TemplateBatch, TemplateRepository,
//! };
//! use vultus_core::template::{AcceptedCapture, Template};
//!
//! // Synthetic template (no real biometric data).
//! let buf = [0_u8; 4 * 4 * 3];
//! let frame = FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &buf, Rotation::Deg0, 1)?;
//! let gate = QualityGate::new(Score::new(0.5)?);
//! let quality = QualityAssessment::new(Score::new(0.9)?, vec![], SignalOrigin::Heuristic);
//! let capture = AcceptedCapture::try_new(quality, &frame, &gate)?;
//! let template =
//!     Template::from_accepted_capture(&capture, ModelId::new("stub", "1.0.0")?, vec![0.6, 0.8])?;
//!
//! let repo = InMemoryTemplateRepository::new();
//! let alice = SubjectKey::new("subject-a")?;
//! repo.create_exclusive(&alice, TemplateBatch::new(vec![template.clone()])?)?;
//!
//! // Re-enrolling an existing identity is refused; the application must decide explicitly.
//! let again = TemplateBatch::new(vec![template])?;
//! assert_eq!(repo.create_exclusive(&alice, again), Err(StorageError::AlreadyExists));
//!
//! assert_eq!(repo.read(&alice)?.len(), 1);
//! assert_eq!(repo.delete_all(&alice)?.removed(), 1);
//! assert_eq!(repo.read(&alice).err(), Some(StorageError::NotFound));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use core::fmt;
use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::model::ModelId;
use crate::template::Template;

/// Maximum number of templates accepted in one batch or held per identity.
///
/// Prototype limit of this version, not a biometric recommendation.
pub const MAX_BATCH_TEMPLATES: usize = 8;

/// Maximum byte length of a [`SubjectKey`].
pub const MAX_SUBJECT_KEY_BYTES: usize = 128;

/// Typed storage failure. Never carries identities, bytes or embedding values (`REQ-PRV-003`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageError {
    /// The external identity is empty, too long or contains characters outside the allowed set.
    InvalidIdentity,
    /// A batch with zero templates was supplied.
    EmptyBatch,
    /// A batch exceeded [`MAX_BATCH_TEMPLATES`].
    BatchTooLarge,
    /// Templates of one batch or set were produced by different models or model versions.
    IncompatibleModel,
    /// Templates of one batch or set have different embedding dimensions.
    IncompatibleDimension,
    /// Templates of one batch or set use different template format versions.
    IncompatibleFormat,
    /// The identity already has stored templates; silent overwrite is refused (`ADR-0005`).
    AlreadyExists,
    /// The identity has no stored templates; there is no fallback search (`REQ-VER-005`).
    NotFound,
    /// The adapter returned a record that violates the contract (empty, mixed or oversized).
    CorruptRecord,
    /// The adapter returned a record labelled with a different identity than requested.
    SubjectMismatch,
    /// The adapter failed while reading.
    ReadFailed,
    /// The adapter failed while writing; nothing may have been stored.
    WriteFailed,
    /// The adapter failed while deleting.
    DeleteFailed,
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidIdentity => "identidade externa inválida",
            Self::EmptyBatch => "lote de templates vazio",
            Self::BatchTooLarge => "lote de templates excede o limite do protótipo",
            Self::IncompatibleModel => "templates de modelos ou versões diferentes",
            Self::IncompatibleDimension => "templates com dimensões diferentes",
            Self::IncompatibleFormat => "templates com versões de formato diferentes",
            Self::AlreadyExists => "identidade já possui templates; sobrescrita recusada",
            Self::NotFound => "identidade sem templates armazenados",
            Self::CorruptRecord => "registro devolvido pelo adaptador viola o contrato",
            Self::SubjectMismatch => "registro devolvido pertence a outra identidade",
            Self::ReadFailed => "falha de leitura no adaptador de armazenamento",
            Self::WriteFailed => "falha de escrita no adaptador de armazenamento",
            Self::DeleteFailed => "falha de exclusão no adaptador de armazenamento",
        })
    }
}

impl std::error::Error for StorageError {}

/// Opaque external identity of a subject (`1..=128` bytes of `[A-Za-z0-9._:-]`).
///
/// `Debug` is redacted. The value is reachable only through [`SubjectKey::as_str`], intended for
/// trusted adapters. Do not use personal identifiers (names, document numbers) as keys.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SubjectKey(String);

impl SubjectKey {
    /// Creates a validated [`SubjectKey`].
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::InvalidIdentity`] if `key` is empty, longer than
    /// [`MAX_SUBJECT_KEY_BYTES`] or contains a character outside `[A-Za-z0-9._:-]`.
    pub fn new(key: impl Into<String>) -> Result<Self, StorageError> {
        let key = key.into();
        let valid_chars = key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'));
        if key.is_empty() || key.len() > MAX_SUBJECT_KEY_BYTES || !valid_chars {
            return Err(StorageError::InvalidIdentity);
        }
        Ok(Self(key))
    }

    /// Returns the opaque identity string (for trusted adapters).
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SubjectKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SubjectKey(<redacted>)")
    }
}

/// Shared invariants: `1..=MAX_BATCH_TEMPLATES` templates, one model, one dimension, one format.
fn validate_group(templates: &[Template]) -> Result<(), StorageError> {
    let Some(first) = templates.first() else {
        return Err(StorageError::EmptyBatch);
    };
    if templates.len() > MAX_BATCH_TEMPLATES {
        return Err(StorageError::BatchTooLarge);
    }
    for t in templates {
        if t.model() != first.model() {
            return Err(StorageError::IncompatibleModel);
        }
        if t.dimension() != first.dimension() {
            return Err(StorageError::IncompatibleDimension);
        }
        if t.format_version() != first.format_version() {
            return Err(StorageError::IncompatibleFormat);
        }
    }
    Ok(())
}

/// Validated non-empty, bounded, homogeneous group of templates for atomic creation.
///
/// Validation happens before any repository is touched, so an invalid batch has no side effect.
#[derive(Clone, PartialEq)]
pub struct TemplateBatch {
    templates: Vec<Template>,
}

impl TemplateBatch {
    /// Creates a validated batch.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::EmptyBatch`], [`StorageError::BatchTooLarge`],
    /// [`StorageError::IncompatibleModel`], [`StorageError::IncompatibleDimension`] or
    /// [`StorageError::IncompatibleFormat`].
    pub fn new(templates: Vec<Template>) -> Result<Self, StorageError> {
        validate_group(&templates)?;
        Ok(Self { templates })
    }

    /// Returns the templates of this batch.
    #[must_use]
    pub fn templates(&self) -> &[Template] {
        &self.templates
    }

    /// Returns the number of templates.
    #[must_use]
    pub fn len(&self) -> usize {
        self.templates.len()
    }

    /// Always `false`: a batch has at least one template.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.templates.is_empty()
    }

    /// Returns the model shared by every template of the batch.
    #[must_use]
    pub fn model(&self) -> Option<&ModelId> {
        self.templates.first().map(Template::model)
    }

    /// Returns the embedding dimension shared by every template of the batch.
    #[must_use]
    pub fn dimension(&self) -> Option<usize> {
        self.templates.first().map(Template::dimension)
    }

    /// Consumes the batch and returns its templates (for trusted adapters).
    #[must_use]
    pub fn into_templates(self) -> Vec<Template> {
        self.templates
    }
}

impl fmt::Debug for TemplateBatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TemplateBatch")
            .field("count", &self.templates.len())
            .field("model", &self.model())
            .field("dimension", &self.dimension())
            .finish()
    }
}

/// Records read for one identity, labelled with the identity the adapter says they belong to.
///
/// Built by adapters with the same invariants as [`TemplateBatch`]; violations surface as
/// [`StorageError::CorruptRecord`] so the consumer never trusts a malformed record.
#[derive(Clone, PartialEq)]
pub struct TemplateSet {
    subject: SubjectKey,
    templates: Vec<Template>,
}

impl TemplateSet {
    /// Creates a set read from storage.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::CorruptRecord`] if `templates` is empty, exceeds
    /// [`MAX_BATCH_TEMPLATES`] or mixes models, dimensions or format versions.
    pub fn new(subject: SubjectKey, templates: Vec<Template>) -> Result<Self, StorageError> {
        validate_group(&templates).map_err(|_| StorageError::CorruptRecord)?;
        Ok(Self { subject, templates })
    }

    /// Returns the identity this set is labelled with.
    #[must_use]
    pub const fn subject(&self) -> &SubjectKey {
        &self.subject
    }

    /// Returns the templates of this set.
    #[must_use]
    pub fn templates(&self) -> &[Template] {
        &self.templates
    }

    /// Returns the number of templates.
    #[must_use]
    pub fn len(&self) -> usize {
        self.templates.len()
    }

    /// Always `false`: a set has at least one template.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.templates.is_empty()
    }

    /// Returns the model shared by every template of the set.
    #[must_use]
    pub fn model(&self) -> Option<&ModelId> {
        self.templates.first().map(Template::model)
    }

    /// Returns the embedding dimension shared by every template of the set.
    #[must_use]
    pub fn dimension(&self) -> Option<usize> {
        self.templates.first().map(Template::dimension)
    }

    /// Checks that the set is labelled with `requested`.
    ///
    /// Detects accidental swaps of valid records. It cannot detect a trusted adapter that
    /// relabels records consistently (see the module documentation).
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::SubjectMismatch`] if the labels differ.
    pub fn ensure_subject(&self, requested: &SubjectKey) -> Result<(), StorageError> {
        if &self.subject == requested {
            Ok(())
        } else {
            Err(StorageError::SubjectMismatch)
        }
    }
}

impl fmt::Debug for TemplateSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TemplateSet")
            .field("count", &self.templates.len())
            .field("model", &self.model())
            .field("dimension", &self.dimension())
            .finish_non_exhaustive()
    }
}

/// Minimal traceable result of a deletion: only how many templates were removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeletionReceipt {
    removed: usize,
}

impl DeletionReceipt {
    /// Creates a receipt (for trusted adapters).
    #[must_use]
    pub const fn new(removed: usize) -> Self {
        Self { removed }
    }

    /// Returns the number of templates removed.
    #[must_use]
    pub const fn removed(&self) -> usize {
        self.removed
    }
}

/// Contract of a trusted, replaceable template storage adapter.
///
/// Implementations are shared (`&self`, `Send + Sync`) and must provide interior mutability.
/// Required semantics, verified by the contract tests of this crate:
///
/// * `create_exclusive` stores the whole batch or nothing, and fails with
///   [`StorageError::AlreadyExists`] without modifying the existing record when the identity is
///   present. Exactly one of several concurrent creations for the same identity succeeds.
/// * `read` returns only the record of the requested identity, labelled with it, or
///   [`StorageError::NotFound`]. It never falls back to another identity.
/// * `delete_all` removes every template of the identity and nothing else, returning
///   [`StorageError::NotFound`] if the identity has none (a repeated deletion changes nothing).
/// * There is no overwrite, listing or 1:N search operation.
///
/// The adapter is trusted and performs no authorization; see the module documentation.
pub trait TemplateRepository: Send + Sync {
    /// Atomically creates the record of `subject` from `batch`.
    ///
    /// # Errors
    ///
    /// [`StorageError::AlreadyExists`] or [`StorageError::WriteFailed`].
    fn create_exclusive(
        &self,
        subject: &SubjectKey,
        batch: TemplateBatch,
    ) -> Result<(), StorageError>;

    /// Reads the record of `subject`.
    ///
    /// # Errors
    ///
    /// [`StorageError::NotFound`], [`StorageError::ReadFailed`] or
    /// [`StorageError::CorruptRecord`].
    fn read(&self, subject: &SubjectKey) -> Result<TemplateSet, StorageError>;

    /// Deletes every template of `subject`.
    ///
    /// # Errors
    ///
    /// [`StorageError::NotFound`] or [`StorageError::DeleteFailed`].
    fn delete_all(&self, subject: &SubjectKey) -> Result<DeletionReceipt, StorageError>;
}

impl<R: TemplateRepository + ?Sized> TemplateRepository for std::sync::Arc<R> {
    fn create_exclusive(
        &self,
        subject: &SubjectKey,
        batch: TemplateBatch,
    ) -> Result<(), StorageError> {
        (**self).create_exclusive(subject, batch)
    }

    fn read(&self, subject: &SubjectKey) -> Result<TemplateSet, StorageError> {
        (**self).read(subject)
    }

    fn delete_all(&self, subject: &SubjectKey) -> Result<DeletionReceipt, StorageError> {
        (**self).delete_all(subject)
    }
}

/// Reads `subject` from `repository` and validates what the adapter returned: the set must be
/// labelled with the requested identity (`REQ-VER-002`).
///
/// # Errors
///
/// Any error of [`TemplateRepository::read`], or [`StorageError::SubjectMismatch`].
pub fn read_checked<R: TemplateRepository + ?Sized>(
    repository: &R,
    subject: &SubjectKey,
) -> Result<TemplateSet, StorageError> {
    let set = repository.read(subject)?;
    set.ensure_subject(subject)?;
    Ok(set)
}

/// Volatile reference implementation of [`TemplateRepository`] (RAM only, `REQ-LCY-001`).
///
/// Not persistent, not encrypted, not zeroized on drop. `Debug` shows only the identity count.
#[derive(Default)]
pub struct InMemoryTemplateRepository {
    records: Mutex<BTreeMap<SubjectKey, Vec<Template>>>,
}

impl InMemoryTemplateRepository {
    /// Creates an empty repository.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl fmt::Debug for InMemoryTemplateRepository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.records.lock().ok().map(|r| r.len());
        f.debug_struct("InMemoryTemplateRepository")
            .field("identities", &count)
            .finish()
    }
}

impl TemplateRepository for InMemoryTemplateRepository {
    fn create_exclusive(
        &self,
        subject: &SubjectKey,
        batch: TemplateBatch,
    ) -> Result<(), StorageError> {
        let mut records = self.records.lock().map_err(|_| StorageError::WriteFailed)?;
        if records.contains_key(subject) {
            return Err(StorageError::AlreadyExists);
        }
        records.insert(subject.clone(), batch.into_templates());
        Ok(())
    }

    fn read(&self, subject: &SubjectKey) -> Result<TemplateSet, StorageError> {
        let records = self.records.lock().map_err(|_| StorageError::ReadFailed)?;
        let templates = records.get(subject).ok_or(StorageError::NotFound)?;
        TemplateSet::new(subject.clone(), templates.clone())
    }

    fn delete_all(&self, subject: &SubjectKey) -> Result<DeletionReceipt, StorageError> {
        let mut records = self
            .records
            .lock()
            .map_err(|_| StorageError::DeleteFailed)?;
        let removed = records.remove(subject).ok_or(StorageError::NotFound)?;
        Ok(DeletionReceipt::new(removed.len()))
    }
}
