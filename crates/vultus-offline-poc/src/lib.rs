//! Host-only COSE proof for a restricted Vultus verification result.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use coset::cbor::value::Value;
use coset::{CborSerializable, CoseSign1, CoseSign1Builder, HeaderBuilder, iana};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{
    ECDSA_P256_SHA256_FIXED, ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair,
    UnparsedPublicKey,
};
use vultus_core::assurance::AssuranceLevel;
use vultus_core::policy::{Decision, InconclusiveAction, RejectionReason};
use vultus_core::verification::VerificationOutcome;

/// Fixed protocol domain included in payload and COSE external AAD.
pub const DOMAIN: &str = "vultus/offline-result/v1";
/// Fixed external AAD signed alongside the protected header and payload.
pub const EXTERNAL_AAD: &[u8] = b"vultus/offline-result/v1";
/// Maximum accepted serialized COSE token size.
pub const MAX_TOKEN_BYTES: usize = 16 * 1024;
/// Maximum accepted payload size.
pub const MAX_PAYLOAD_BYTES: usize = 4 * 1024;
/// `PoC` challenge lifetime, measured in seconds.
pub const CHALLENGE_TTL_SECONDS: u64 = 120;
const SESSION_ID_BYTES: usize = 16;
const CHALLENGE_BYTES: usize = 32;
const SIGNATURE_BYTES: usize = 64;

/// Failures returned by the host-only offline result prototype.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PocError {
    /// A caller supplied an invalid input or profile value.
    InvalidInput,
    /// The token is malformed or outside the closed v1 profile.
    InvalidToken,
    /// Signature verification failed.
    InvalidSignature,
    /// The key is absent or outside its trusted validity period.
    UntrustedKey,
    /// The key is marked revoked by the configured trust registry.
    RevokedKey,
    /// The configured revocation status is stale or unavailable.
    RevocationUnavailable,
    /// Signed context differs from verifier-held expected context.
    InvalidContext,
    /// Timestamp is expired, future-dated, or otherwise outside the accepted window.
    InvalidTime,
    /// Challenge is unknown or was lost from in-memory verifier state.
    InvalidChallenge,
    /// Challenge has already been consumed.
    ChallengeConsumed,
    /// Trusted time moved backwards during this verifier process.
    ClockRollback,
    /// Assurance exceeds the host `PoC`'s accepted assurance policy.
    UnsupportedAssurance,
    /// A cryptographic provider operation failed.
    CryptoFailure,
    /// CBOR/COSE encoding failed.
    EncodingFailure,
    /// In-memory verifier lock was poisoned.
    LockFailure,
}

impl fmt::Display for PocError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for PocError {}

/// Challenge and expected context registered by the relying verifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    /// Verifier-generated random challenge bytes.
    pub nonce: [u8; CHALLENGE_BYTES],
    /// Challenge issue time in Unix seconds, supplied by relying verifier.
    pub issued_at: u64,
    /// Challenge expiration in Unix seconds.
    pub expires_at: u64,
    /// Expected recipient/application audience.
    pub audience: String,
    /// Expected operation name.
    pub operation: String,
    /// Opaque 16-byte core session identifier.
    pub session_id: [u8; SESSION_ID_BYTES],
    /// Expected core policy identifier.
    pub policy_id: String,
    /// Expected core policy version.
    pub policy_version: String,
}

/// Expected relying-party context supplied out of band to verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedContext {
    /// Recipient/application audience.
    pub audience: String,
    /// Operation requested from the relying party.
    pub operation: String,
    /// Opaque session identifier expected by the verifier.
    pub session_id: [u8; SESSION_ID_BYTES],
    /// Core policy identifier expected by the verifier.
    pub policy_id: String,
    /// Core policy version expected by the verifier.
    pub policy_version: String,
}

impl ExpectedContext {
    fn matches(&self, claims: &Claims) -> bool {
        self.audience == claims.audience
            && self.operation == claims.operation
            && self.session_id == claims.session_id
            && self.policy_id == claims.policy_id
            && self.policy_version == claims.policy_version
    }
}

/// A trust entry installed independently of a signed result.
#[derive(Debug, Clone)]
pub struct TrustedKey {
    /// SEC1 uncompressed P-256 public point.
    pub public_key_sec1: Vec<u8>,
    /// Issuer name bound by verifier configuration.
    pub issuer: String,
    /// Inclusive validity start in Unix seconds.
    pub valid_from: u64,
    /// Exclusive validity end in Unix seconds.
    pub valid_until: u64,
    /// Exclusive freshness deadline for the external revocation status.
    pub revocation_valid_until: u64,
    /// Whether the verifier's external revocation state marks the key revoked.
    pub revoked: bool,
}

/// Trust registry is configured by the verifier; payload fields never install keys.
#[derive(Debug, Clone, Default)]
pub struct TrustRegistry {
    keys: BTreeMap<Vec<u8>, TrustedKey>,
}

impl TrustRegistry {
    /// Adds a trusted P-256 key by its COSE `kid`.
    ///
    /// # Errors
    ///
    /// Returns [`PocError::InvalidInput`] when the key identifier or SEC1 public key is malformed.
    pub fn insert(&mut self, kid: Vec<u8>, key: TrustedKey) -> Result<(), PocError> {
        if kid.is_empty() || kid.len() > 64 || key.public_key_sec1.len() != 65 {
            return Err(PocError::InvalidInput);
        }
        self.keys.insert(kid, key);
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Claims {
    issuer: String,
    audience: String,
    operation: String,
    session_id: [u8; SESSION_ID_BYTES],
    challenge: [u8; CHALLENGE_BYTES],
    issued_at: u64,
    expires_at: u64,
    decision: String,
    assurance: String,
    policy_id: String,
    policy_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Verified signed fields with authorization explicitly kept separate.
pub struct VerifiedResult {
    /// True after the configured key verified the exact `Sig_structure`.
    pub signature_valid: bool,
    /// Decision name copied from the typed core outcome.
    pub decision: String,
    /// Assurance name copied from the typed core outcome.
    pub assurance: String,
    /// Always false in this `PoC`: signature verification is not authorization.
    pub authorized: bool,
}

#[derive(Debug)]
struct ChallengeState {
    pending: BTreeMap<[u8; CHALLENGE_BYTES], Challenge>,
    consumed: BTreeMap<[u8; CHALLENGE_BYTES], bool>,
    last_trusted_time: Option<u64>,
}

/// Cloneable handle to one in-memory challenge state shared by verifier instances.
#[derive(Debug, Clone)]
pub struct ChallengeStore {
    inner: Arc<Mutex<ChallengeState>>,
}

impl ChallengeStore {
    /// Creates an empty in-memory challenge store.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(ChallengeState {
                pending: BTreeMap::new(),
                consumed: BTreeMap::new(),
                last_trusted_time: None,
            })),
        }
    }
}

impl Default for ChallengeStore {
    fn default() -> Self {
        Self::new()
    }
}

/// In-memory verifier with a preconfigured trust registry and atomic one-time challenge state.
#[derive(Debug)]
pub struct Verifier {
    trust: TrustRegistry,
    state: ChallengeStore,
}

impl Verifier {
    /// Creates a host verifier with an externally configured trust registry.
    #[must_use]
    pub fn new(trust: TrustRegistry) -> Self {
        Self::with_shared_state(trust, ChallengeStore::new())
    }

    /// Creates a verifier sharing challenge state with any other verifier given the same store.
    #[must_use]
    pub fn with_shared_state(trust: TrustRegistry, state: ChallengeStore) -> Self {
        Self { trust, state }
    }

    /// Issues a verifier-generated challenge and stores its expected context in memory.
    ///
    /// # Errors
    ///
    /// Returns an error if random generation, context validation, time arithmetic, or state locking fails.
    pub fn issue_challenge(
        &self,
        context: ExpectedContext,
        now: u64,
    ) -> Result<Challenge, PocError> {
        let mut nonce = [0_u8; CHALLENGE_BYTES];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| PocError::CryptoFailure)?;
        self.register_challenge(nonce, context, now)
    }

    /// Registers an already generated challenge; exposed for deterministic interoperability tests.
    ///
    /// # Errors
    ///
    /// Returns an error if context is malformed, time overflows, nonce is already present, or state locking fails.
    pub fn register_challenge(
        &self,
        nonce: [u8; CHALLENGE_BYTES],
        context: ExpectedContext,
        now: u64,
    ) -> Result<Challenge, PocError> {
        validate_context(&context)?;
        let expires_at = now
            .checked_add(CHALLENGE_TTL_SECONDS)
            .ok_or(PocError::InvalidTime)?;
        let challenge = Challenge {
            nonce,
            issued_at: now,
            expires_at,
            audience: context.audience,
            operation: context.operation,
            session_id: context.session_id,
            policy_id: context.policy_id,
            policy_version: context.policy_version,
        };
        let mut state = self.state.inner.lock().map_err(|_| PocError::LockFailure)?;
        if state.last_trusted_time.is_some_and(|last| now < last) {
            return Err(PocError::ClockRollback);
        }
        if state.pending.contains_key(&nonce) || state.consumed.contains_key(&nonce) {
            return Err(PocError::InvalidChallenge);
        }
        state.last_trusted_time = Some(now);
        state.pending.insert(nonce, challenge.clone());
        Ok(challenge)
    }

    /// Verifies COSE, trust, context and time, then atomically consumes the matching challenge.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed tokens, invalid signatures, untrusted/revoked keys, stale revocation
    /// status, context/time mismatch, replay, rollback, or poisoned in-memory state.
    pub fn verify(&self, token: &[u8], now: u64) -> Result<VerifiedResult, PocError> {
        self.observe_trusted_time(now)?;
        let (sign1, claims) = decode_token(token)?;
        if sign1.unprotected != coset::Header::default() {
            return Err(PocError::InvalidToken);
        }
        let protected = &sign1.protected.header;
        if protected.alg != Some(iana::Algorithm::ES256.into())
            || protected.key_id.is_empty()
            || !protected.crit.is_empty()
            || protected.content_type.is_some()
            || !protected.iv.is_empty()
            || !protected.partial_iv.is_empty()
            || !protected.counter_signatures.is_empty()
            || !protected.rest.is_empty()
            || sign1.signature.len() != SIGNATURE_BYTES
        {
            return Err(PocError::InvalidToken);
        }

        let trust = self
            .trust
            .keys
            .get(&protected.key_id)
            .ok_or(PocError::UntrustedKey)?;
        if trust.revoked {
            return Err(PocError::RevokedKey);
        }
        if now >= trust.revocation_valid_until {
            return Err(PocError::RevocationUnavailable);
        }
        if now < trust.valid_from || now >= trust.valid_until || trust.issuer != claims.issuer {
            return Err(PocError::UntrustedKey);
        }
        sign1
            .verify_signature(EXTERNAL_AAD, |signature, data| {
                UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &trust.public_key_sec1)
                    .verify(data, signature)
                    .map_err(|_| PocError::InvalidSignature)
            })
            .map_err(|_| PocError::InvalidSignature)?;

        if claims.assurance != AssuranceLevel::OfflineUnattested.as_str() {
            return Err(PocError::UnsupportedAssurance);
        }
        if claims.expires_at <= claims.issued_at
            || claims.expires_at - claims.issued_at != CHALLENGE_TTL_SECONDS
            || now < claims.issued_at
            || now >= claims.expires_at
        {
            return Err(PocError::InvalidTime);
        }

        let mut state = self.state.inner.lock().map_err(|_| PocError::LockFailure)?;
        if state.last_trusted_time.is_some_and(|last| now < last) {
            return Err(PocError::ClockRollback);
        }
        if state.consumed.contains_key(&claims.challenge) {
            return Err(PocError::ChallengeConsumed);
        }
        let challenge = state
            .pending
            .get(&claims.challenge)
            .ok_or(PocError::InvalidChallenge)?;
        let expected = ExpectedContext {
            audience: challenge.audience.clone(),
            operation: challenge.operation.clone(),
            session_id: challenge.session_id,
            policy_id: challenge.policy_id.clone(),
            policy_version: challenge.policy_version.clone(),
        };
        if !expected.matches(&claims)
            || challenge.issued_at != claims.issued_at
            || challenge.expires_at != claims.expires_at
        {
            return Err(PocError::InvalidContext);
        }
        state.pending.remove(&claims.challenge);
        state.consumed.insert(claims.challenge, true);
        state.last_trusted_time = Some(now);
        Ok(VerifiedResult {
            signature_valid: true,
            decision: claims.decision,
            assurance: claims.assurance,
            authorized: false,
        })
    }

    fn observe_trusted_time(&self, now: u64) -> Result<(), PocError> {
        let mut state = self.state.inner.lock().map_err(|_| PocError::LockFailure)?;
        if state.last_trusted_time.is_some_and(|last| now < last) {
            return Err(PocError::ClockRollback);
        }
        state.last_trusted_time = Some(now);
        Ok(())
    }
}

/// Signs an outcome minted by `vultus-core`; caller cannot supply decision or assurance fields.
///
/// # Errors
///
/// Returns an error if the typed outcome does not fit the v1 session/context profile or signing fails.
pub fn sign_outcome(
    outcome: &VerificationOutcome,
    challenge: &Challenge,
    issuer: &str,
    kid: &[u8],
    signing_key: &EcdsaKeyPair,
) -> Result<Vec<u8>, PocError> {
    if kid.is_empty() || kid.len() > 64 || outcome.session_id().as_str().len() != 16 {
        return Err(PocError::InvalidInput);
    }
    let session = outcome.session_id().as_str().as_bytes();
    let mut session_id = [0_u8; SESSION_ID_BYTES];
    session_id.copy_from_slice(session);
    if session_id != challenge.session_id
        || outcome.policy_id().id() != challenge.policy_id
        || outcome.policy_id().version() != challenge.policy_version
    {
        return Err(PocError::InvalidContext);
    }
    let claims = Claims {
        issuer: issuer.to_owned(),
        audience: challenge.audience.clone(),
        operation: challenge.operation.clone(),
        session_id,
        challenge: challenge.nonce,
        issued_at: challenge.issued_at,
        expires_at: challenge.expires_at,
        decision: decision_name(outcome.decision()).to_owned(),
        assurance: outcome.assurance().as_str().to_owned(),
        policy_id: challenge.policy_id.clone(),
        policy_version: challenge.policy_version.clone(),
    };
    sign_claims(&claims, kid, signing_key)
}

/// Generates an ephemeral P-256 signing key for this process only.
///
/// # Errors
///
/// Returns [`PocError::CryptoFailure`] if the system RNG or key generation fails.
pub fn generate_ephemeral_key() -> Result<(Vec<u8>, EcdsaKeyPair), PocError> {
    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
        .map_err(|_| PocError::CryptoFailure)?;
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
        .map_err(|_| PocError::CryptoFailure)?;
    Ok((key.public_key().as_ref().to_vec(), key))
}

/// Builds a signed token from fixed claims; internal tests use this to model a trusted but
/// policy-violating issuer. Application callers should use [`sign_outcome`].
fn sign_claims(
    claims: &Claims,
    kid: &[u8],
    signing_key: &EcdsaKeyPair,
) -> Result<Vec<u8>, PocError> {
    let payload = encode_claims(claims)?;
    sign_payload(&payload, kid, signing_key)
}

fn sign_payload(
    payload: &[u8],
    kid: &[u8],
    signing_key: &EcdsaKeyPair,
) -> Result<Vec<u8>, PocError> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(PocError::InvalidInput);
    }
    let protected = HeaderBuilder::new()
        .algorithm(iana::Algorithm::ES256)
        .key_id(kid.to_vec())
        .build();
    let rng = SystemRandom::new();
    let sign1 = CoseSign1Builder::new()
        .protected(protected)
        .payload(payload.to_vec())
        .try_create_signature(EXTERNAL_AAD, |data| {
            signing_key
                .sign(&rng, data)
                .map(|signature| signature.as_ref().to_vec())
                .map_err(|_| PocError::CryptoFailure)
        })?
        .build();
    sign1.to_vec().map_err(|_| PocError::EncodingFailure)
}

fn decode_token(token: &[u8]) -> Result<(CoseSign1, Claims), PocError> {
    if token.is_empty() || token.len() > MAX_TOKEN_BYTES {
        return Err(PocError::InvalidToken);
    }
    let sign1 = CoseSign1::from_slice(token).map_err(|_| PocError::InvalidToken)?;
    if sign1
        .payload
        .as_ref()
        .is_none_or(|payload| payload.len() > MAX_PAYLOAD_BYTES)
    {
        return Err(PocError::InvalidToken);
    }
    let canonical = sign1.clone().to_vec().map_err(|_| PocError::InvalidToken)?;
    if canonical != token {
        return Err(PocError::InvalidToken);
    }
    let protected_data = sign1
        .protected
        .original_data
        .as_ref()
        .ok_or(PocError::InvalidToken)?;
    let decoded_header =
        coset::Header::from_slice(protected_data).map_err(|_| PocError::InvalidToken)?;
    let protected_canonical = decoded_header
        .clone()
        .to_vec()
        .map_err(|_| PocError::InvalidToken)?;
    if protected_canonical.as_slice() != protected_data.as_slice() {
        return Err(PocError::InvalidToken);
    }
    let payload = sign1.payload.as_ref().ok_or(PocError::InvalidToken)?;
    let claims = decode_claims(payload)?;
    Ok((sign1, claims))
}

fn encode_claims(claims: &Claims) -> Result<Vec<u8>, PocError> {
    validate_claims(claims)?;
    let value = Value::Array(vec![
        Value::Integer(1.into()),
        Value::Text(DOMAIN.to_owned()),
        Value::Text(claims.issuer.clone()),
        Value::Text(claims.audience.clone()),
        Value::Text(claims.operation.clone()),
        Value::Bytes(claims.session_id.to_vec()),
        Value::Bytes(claims.challenge.to_vec()),
        Value::Integer(claims.issued_at.into()),
        Value::Integer(claims.expires_at.into()),
        Value::Text(claims.decision.clone()),
        Value::Text(claims.assurance.clone()),
        Value::Text(claims.policy_id.clone()),
        Value::Text(claims.policy_version.clone()),
        Value::Array(Vec::new()),
    ]);
    let mut bytes = Vec::new();
    coset::cbor::ser::into_writer(&value, &mut bytes).map_err(|_| PocError::EncodingFailure)?;
    Ok(bytes)
}

fn decode_claims(bytes: &[u8]) -> Result<Claims, PocError> {
    let value: Value = coset::cbor::de::from_reader(bytes).map_err(|_| PocError::InvalidToken)?;
    let mut canonical = Vec::new();
    coset::cbor::ser::into_writer(&value, &mut canonical).map_err(|_| PocError::InvalidToken)?;
    if canonical != bytes {
        return Err(PocError::InvalidToken);
    }
    let Value::Array(mut values) = value else {
        return Err(PocError::InvalidToken);
    };
    if values.len() != 14 {
        return Err(PocError::InvalidToken);
    }
    let evidence = values.pop().ok_or(PocError::InvalidToken)?;
    if evidence != Value::Array(Vec::new()) {
        return Err(PocError::InvalidToken);
    }
    let policy_version = take_text(&mut values)?;
    let policy_id = take_text(&mut values)?;
    let assurance = take_text(&mut values)?;
    let decision = take_text(&mut values)?;
    let expires_at = take_uint(&mut values)?;
    let issued_at = take_uint(&mut values)?;
    let challenge = take_fixed_bytes::<CHALLENGE_BYTES>(&mut values)?;
    let session_id = take_fixed_bytes::<SESSION_ID_BYTES>(&mut values)?;
    let operation = take_text(&mut values)?;
    let audience = take_text(&mut values)?;
    let issuer = take_text(&mut values)?;
    let domain = take_text(&mut values)?;
    let version = take_uint(&mut values)?;
    if !values.is_empty() || version != 1 || domain != DOMAIN {
        return Err(PocError::InvalidToken);
    }
    let claims = Claims {
        issuer,
        audience,
        operation,
        session_id,
        challenge,
        issued_at,
        expires_at,
        decision,
        assurance,
        policy_id,
        policy_version,
    };
    validate_claims(&claims)?;
    Ok(claims)
}

fn take_text(values: &mut Vec<Value>) -> Result<String, PocError> {
    match values.pop().ok_or(PocError::InvalidToken)? {
        Value::Text(value)
            if !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control) =>
        {
            Ok(value)
        }
        _ => Err(PocError::InvalidToken),
    }
}

fn take_uint(values: &mut Vec<Value>) -> Result<u64, PocError> {
    match values.pop().ok_or(PocError::InvalidToken)? {
        Value::Integer(value) => u64::try_from(value).map_err(|_| PocError::InvalidToken),
        _ => Err(PocError::InvalidToken),
    }
}

fn take_fixed_bytes<const N: usize>(values: &mut Vec<Value>) -> Result<[u8; N], PocError> {
    match values.pop().ok_or(PocError::InvalidToken)? {
        Value::Bytes(value) if value.len() == N => {
            let mut result = [0_u8; N];
            result.copy_from_slice(&value);
            Ok(result)
        }
        _ => Err(PocError::InvalidToken),
    }
}

fn validate_context(context: &ExpectedContext) -> Result<(), PocError> {
    for value in [
        &context.audience,
        &context.operation,
        &context.policy_id,
        &context.policy_version,
    ] {
        if value.is_empty() || value.len() > 128 || value.chars().any(char::is_control) {
            return Err(PocError::InvalidInput);
        }
    }
    Ok(())
}

fn validate_claims(claims: &Claims) -> Result<(), PocError> {
    for value in [
        &claims.issuer,
        &claims.audience,
        &claims.operation,
        &claims.decision,
        &claims.assurance,
        &claims.policy_id,
        &claims.policy_version,
    ] {
        if value.is_empty() || value.len() > 128 || value.chars().any(char::is_control) {
            return Err(PocError::InvalidToken);
        }
    }
    if claims.expires_at <= claims.issued_at
        || claims.expires_at - claims.issued_at != CHALLENGE_TTL_SECONDS
        || !is_known_decision(&claims.decision)
    {
        return Err(PocError::InvalidToken);
    }
    Ok(())
}

fn is_known_decision(value: &str) -> bool {
    matches!(
        value,
        "approved"
            | "rejected:quality"
            | "rejected:similarity"
            | "rejected:liveness"
            | "rejected:device_risk"
            | "rejected:missing_signal"
            | "rejected:policy"
            | "rejected:other"
            | "inconclusive:retry_capture"
            | "inconclusive:require_additional_step"
            | "inconclusive:reject"
            | "inconclusive:other"
    )
}

fn decision_name(decision: &Decision) -> &'static str {
    match decision {
        Decision::Approved(_) => "approved",
        Decision::Rejected(RejectionReason::QualityBelowThreshold) => "rejected:quality",
        Decision::Rejected(RejectionReason::SimilarityBelowThreshold) => "rejected:similarity",
        Decision::Rejected(RejectionReason::LivenessBelowThreshold) => "rejected:liveness",
        Decision::Rejected(RejectionReason::DeviceRiskAboveThreshold) => "rejected:device_risk",
        Decision::Rejected(RejectionReason::MissingRequiredSignal) => "rejected:missing_signal",
        Decision::Rejected(RejectionReason::PolicyRuleDenied) => "rejected:policy",
        Decision::Rejected(_) => "rejected:other",
        Decision::Inconclusive(InconclusiveAction::RetryCapture) => "inconclusive:retry_capture",
        Decision::Inconclusive(InconclusiveAction::RequireAdditionalStep) => {
            "inconclusive:require_additional_step"
        }
        Decision::Inconclusive(InconclusiveAction::Reject) => "inconclusive:reject",
        Decision::Inconclusive(_) => "inconclusive:other",
        _ => "decision:unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;
    use vultus_core::policy::{PolicyId, ThresholdPolicy};
    use vultus_core::signals::{QualityAssessment, Score, SignalOrigin, VerificationSignals};
    use vultus_core::verification::{EvidencePolicy, SessionId};

    const NOW: u64 = 1_800_000_000;
    const KID: &[u8] = b"test-es256-key";
    const ISSUER: &str = "vultus-poc";

    struct TestSetup {
        verifier: Arc<Verifier>,
        challenge: Challenge,
        key: EcdsaKeyPair,
        public: Vec<u8>,
    }

    fn setup() -> Result<TestSetup, PocError> {
        let (public, key) = generate_ephemeral_key()?;
        let mut trust = TrustRegistry::default();
        trust.insert(
            KID.to_vec(),
            TrustedKey {
                public_key_sec1: public.clone(),
                issuer: ISSUER.to_owned(),
                valid_from: NOW - 100,
                valid_until: NOW + 10_000,
                revocation_valid_until: NOW + 10_000,
                revoked: false,
            },
        )?;
        let verifier = Arc::new(Verifier::new(trust));
        let context = ExpectedContext {
            audience: "relying-party:test".to_owned(),
            operation: "open:test-resource".to_owned(),
            session_id: *b"session-12345678",
            policy_id: "quality-poc".to_owned(),
            policy_version: "0.1".to_owned(),
        };
        let challenge = verifier.register_challenge([7; CHALLENGE_BYTES], context, NOW)?;
        Ok(TestSetup {
            verifier,
            challenge,
            key,
            public,
        })
    }

    fn restricted_outcome(
        session: &str,
    ) -> Result<VerificationOutcome, Box<dyn std::error::Error>> {
        let id = PolicyId::new("quality-poc", "0.1")?;
        let policy = ThresholdPolicy::placeholder_defaults(id);
        let signals = VerificationSignals::new(
            QualityAssessment::new(Score::new(0.9)?, vec![], SignalOrigin::Heuristic),
            None,
            None,
            None,
        );
        Ok(VerificationOutcome::evaluate(
            &policy,
            &signals,
            AssuranceLevel::OfflineUnattested,
            SessionId::new(session)?,
            &EvidencePolicy::default(),
        ))
    }

    fn valid_token(setup: &TestSetup) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        Ok(sign_outcome(
            &restricted_outcome("session-12345678")?,
            &setup.challenge,
            ISSUER,
            KID,
            &setup.key,
        )?)
    }

    #[test]
    fn restricted_t10_outcome_is_signed_without_becoming_authorization()
    -> Result<(), Box<dyn std::error::Error>> {
        let setup = setup()?;
        let token = valid_token(&setup)?;
        let result = setup.verifier.verify(&token, NOW + 1)?;
        assert!(result.signature_valid);
        assert_eq!(result.decision, "inconclusive:require_additional_step");
        assert_eq!(result.assurance, "offline_unattested");
        assert!(!result.authorized);
        Ok(())
    }

    #[test]
    fn tampering_truncation_oversize_unknown_key_and_bad_signature_reject()
    -> Result<(), Box<dyn std::error::Error>> {
        let setup = setup()?;
        let token = valid_token(&setup)?;
        let mut tampered = token.clone();
        let byte = tampered.get_mut(5).ok_or(PocError::InvalidToken)?;
        *byte ^= 1;
        assert!(setup.verifier.verify(&tampered, NOW + 1).is_err());
        assert!(
            setup
                .verifier
                .verify(&token[..token.len() - 1], NOW + 1)
                .is_err()
        );
        assert!(
            setup
                .verifier
                .verify(&vec![0; MAX_TOKEN_BYTES + 1], NOW + 1)
                .is_err()
        );

        let sign1 = CoseSign1::from_slice(&token)?;
        let wrong_header = HeaderBuilder::new()
            .algorithm(iana::Algorithm::ES256)
            .key_id(b"unknown".to_vec())
            .build();
        let wrong_kid = CoseSign1Builder::new()
            .protected(wrong_header)
            .payload(sign1.payload.clone().ok_or(PocError::InvalidToken)?)
            .signature(sign1.signature.clone())
            .build()
            .to_vec()?;
        assert_eq!(
            setup.verifier.verify(&wrong_kid, NOW + 1),
            Err(PocError::UntrustedKey)
        );
        let wrong_algorithm = HeaderBuilder::new()
            .algorithm(iana::Algorithm::ES384)
            .key_id(KID.to_vec())
            .build();
        let wrong_algorithm_token = CoseSign1Builder::new()
            .protected(wrong_algorithm)
            .payload(sign1.payload.clone().ok_or(PocError::InvalidToken)?)
            .signature(sign1.signature.clone())
            .build()
            .to_vec()?;
        assert_eq!(
            setup.verifier.verify(&wrong_algorithm_token, NOW + 1),
            Err(PocError::InvalidToken)
        );
        assert!(coset::Header::from_slice(&[0xa2, 0x01, 0x26, 0x01, 0x26]).is_err());
        let (wrong_public, _wrong_signing_key) = generate_ephemeral_key()?;
        let mut wrong_key_trust = TrustRegistry::default();
        wrong_key_trust.insert(
            KID.to_vec(),
            TrustedKey {
                public_key_sec1: wrong_public,
                issuer: ISSUER.to_owned(),
                valid_from: NOW - 100,
                valid_until: NOW + 10_000,
                revocation_valid_until: NOW + 10_000,
                revoked: false,
            },
        )?;
        let wrong_key_verifier = Verifier::new(wrong_key_trust);
        assert_eq!(
            wrong_key_verifier.verify(&token, NOW + 1),
            Err(PocError::InvalidSignature)
        );
        assert_eq!(setup.public.len(), 65);
        Ok(())
    }

    #[test]
    fn invalid_signature_does_not_consume_challenge() -> Result<(), Box<dyn std::error::Error>> {
        let setup = setup()?;
        let token = valid_token(&setup)?;
        let mut invalid = token.clone();
        let last = invalid.last_mut().ok_or(PocError::InvalidToken)?;
        *last ^= 0x80;
        assert_eq!(
            setup.verifier.verify(&invalid, NOW + 1),
            Err(PocError::InvalidSignature)
        );
        assert!(setup.verifier.verify(&token, NOW + 1)?.signature_valid);
        Ok(())
    }

    #[test]
    fn validly_signed_context_and_assurance_violations_do_not_consume_legitimate_challenge()
    -> Result<(), Box<dyn std::error::Error>> {
        let setup = setup()?;
        let mut context_mismatch = Claims {
            issuer: ISSUER.to_owned(),
            audience: "other-relying-party".to_owned(),
            operation: setup.challenge.operation.clone(),
            session_id: setup.challenge.session_id,
            challenge: setup.challenge.nonce,
            issued_at: setup.challenge.issued_at,
            expires_at: setup.challenge.expires_at,
            decision: "inconclusive:require_additional_step".to_owned(),
            assurance: "offline_unattested".to_owned(),
            policy_id: setup.challenge.policy_id.clone(),
            policy_version: setup.challenge.policy_version.clone(),
        };
        let context_token = sign_claims(&context_mismatch, KID, &setup.key)?;
        assert_eq!(
            setup.verifier.verify(&context_token, NOW + 1),
            Err(PocError::InvalidContext)
        );
        context_mismatch
            .audience
            .clone_from(&setup.challenge.audience);
        context_mismatch.operation = "different-operation".to_owned();
        let operation_token = sign_claims(&context_mismatch, KID, &setup.key)?;
        assert_eq!(
            setup.verifier.verify(&operation_token, NOW + 1),
            Err(PocError::InvalidContext)
        );
        context_mismatch
            .operation
            .clone_from(&setup.challenge.operation);
        context_mismatch.session_id = [0x55; SESSION_ID_BYTES];
        let session_token = sign_claims(&context_mismatch, KID, &setup.key)?;
        assert_eq!(
            setup.verifier.verify(&session_token, NOW + 1),
            Err(PocError::InvalidContext)
        );
        context_mismatch.session_id = setup.challenge.session_id;
        context_mismatch.assurance = "offline_attested".to_owned();
        let assurance_token = sign_claims(&context_mismatch, KID, &setup.key)?;
        assert_eq!(
            setup.verifier.verify(&assurance_token, NOW + 1),
            Err(PocError::UnsupportedAssurance)
        );
        let legitimate = valid_token(&setup)?;
        assert!(setup.verifier.verify(&legitimate, NOW + 1)?.signature_valid);
        Ok(())
    }

    #[test]
    fn expiry_future_wrong_context_replay_and_revocation_fail_closed()
    -> Result<(), Box<dyn std::error::Error>> {
        let setup = setup()?;
        let token = valid_token(&setup)?;
        assert_eq!(
            setup.verifier.verify(&token, NOW - 1),
            Err(PocError::ClockRollback)
        );
        let valid = setup.verifier.verify(&token, NOW + 1)?;
        assert!(!valid.authorized);
        assert_eq!(
            setup.verifier.verify(&token, NOW + 2),
            Err(PocError::ChallengeConsumed)
        );

        let mut revoked_trust = TrustRegistry::default();
        revoked_trust.insert(
            KID.to_vec(),
            TrustedKey {
                public_key_sec1: setup.public.clone(),
                issuer: ISSUER.to_owned(),
                valid_from: NOW - 10,
                valid_until: NOW + 10_000,
                revocation_valid_until: NOW + 10_000,
                revoked: true,
            },
        )?;
        let revoked = Verifier::new(revoked_trust);
        assert_eq!(revoked.verify(&token, NOW + 1), Err(PocError::RevokedKey));

        let mut stale_trust = TrustRegistry::default();
        stale_trust.insert(
            KID.to_vec(),
            TrustedKey {
                public_key_sec1: setup.public.clone(),
                issuer: ISSUER.to_owned(),
                valid_from: NOW - 10,
                valid_until: NOW + 10_000,
                revocation_valid_until: NOW + 1,
                revoked: false,
            },
        )?;
        let stale = Verifier::new(stale_trust);
        let stale_context = ExpectedContext {
            audience: "relying-party:test".to_owned(),
            operation: "open:test-resource".to_owned(),
            session_id: *b"session-12345678",
            policy_id: "quality-poc".to_owned(),
            policy_version: "0.1".to_owned(),
        };
        let stale_challenge =
            stale.register_challenge([0x33; CHALLENGE_BYTES], stale_context, NOW)?;
        let stale_outcome = restricted_outcome("session-12345678")?;
        let stale_token = sign_outcome(&stale_outcome, &stale_challenge, ISSUER, KID, &setup.key)?;
        assert_eq!(
            stale.verify(&stale_token, NOW + 2),
            Err(PocError::RevocationUnavailable)
        );
        assert_eq!(
            stale.verify(&stale_token, NOW + 1),
            Err(PocError::ClockRollback)
        );
        let stale_state = stale
            .state
            .inner
            .lock()
            .map_err(|_| PocError::LockFailure)?;
        assert!(stale_state.pending.contains_key(&stale_challenge.nonce));
        Ok(())
    }

    #[test]
    fn concurrent_verification_consumes_challenge_once() -> Result<(), Box<dyn std::error::Error>> {
        let setup = setup()?;
        let token = Arc::new(valid_token(&setup)?);
        let verifier = Arc::clone(&setup.verifier);
        let token_a = Arc::clone(&token);
        let token_b = Arc::clone(&token);
        let verifier_a = Arc::clone(&verifier);
        let verifier_b = Arc::new(Verifier::with_shared_state(
            setup.verifier.trust.clone(),
            setup.verifier.state.clone(),
        ));
        let a = thread::spawn(move || verifier_a.verify(&token_a, NOW + 1));
        let b = thread::spawn(move || verifier_b.verify(&token_b, NOW + 1));
        let result_a = a.join().map_err(|_| PocError::LockFailure)?;
        let result_b = b.join().map_err(|_| PocError::LockFailure)?;
        let successes = usize::from(result_a.is_ok()) + usize::from(result_b.is_ok());
        assert_eq!(successes, 1);
        Ok(())
    }

    #[test]
    fn clock_rollback_rejects_after_a_valid_time_observation()
    -> Result<(), Box<dyn std::error::Error>> {
        let setup = setup()?;
        let first = valid_token(&setup)?;
        assert!(setup.verifier.verify(&first, NOW + 10)?.signature_valid);
        let context = ExpectedContext {
            audience: "relying-party:test".to_owned(),
            operation: "open:test-resource".to_owned(),
            session_id: *b"session-12345678",
            policy_id: "quality-poc".to_owned(),
            policy_version: "0.1".to_owned(),
        };
        let nonce = [8; CHALLENGE_BYTES];
        let challenge = setup
            .verifier
            .register_challenge(nonce, context, NOW + 10)?;
        let claims = Claims {
            issuer: ISSUER.to_owned(),
            audience: challenge.audience.clone(),
            operation: challenge.operation.clone(),
            session_id: challenge.session_id,
            challenge: challenge.nonce,
            issued_at: challenge.issued_at,
            expires_at: challenge.expires_at,
            decision: "inconclusive:require_additional_step".to_owned(),
            assurance: "offline_unattested".to_owned(),
            policy_id: challenge.policy_id.clone(),
            policy_version: challenge.policy_version.clone(),
        };
        let token = sign_claims(&claims, KID, &setup.key)?;
        assert_eq!(
            setup.verifier.verify(&token, NOW + 9),
            Err(PocError::ClockRollback)
        );
        Ok(())
    }

    #[test]
    fn unknown_version_and_missing_or_wrong_challenge_reject_without_consuming()
    -> Result<(), Box<dyn std::error::Error>> {
        let setup = setup()?;
        let token = valid_token(&setup)?;
        let sign1 = CoseSign1::from_slice(&token)?;
        let payload = sign1.payload.ok_or(PocError::InvalidToken)?;
        let mut unknown_version_payload = payload.clone();
        let version = unknown_version_payload
            .get_mut(1)
            .ok_or(PocError::InvalidToken)?;
        *version = 2;
        let unknown_version = sign_payload(&unknown_version_payload, KID, &setup.key)?;
        assert_eq!(
            setup.verifier.verify(&unknown_version, NOW + 1),
            Err(PocError::InvalidToken)
        );

        let mut missing_nonce_value: Value = coset::cbor::de::from_reader(payload.as_slice())?;
        let Value::Array(fields) = &mut missing_nonce_value else {
            return Err(PocError::InvalidToken.into());
        };
        *fields.get_mut(6).ok_or(PocError::InvalidToken)? = Value::Bytes(Vec::new());
        let mut missing_nonce_payload = Vec::new();
        coset::cbor::ser::into_writer(&missing_nonce_value, &mut missing_nonce_payload)?;
        let missing_nonce = sign_payload(&missing_nonce_payload, KID, &setup.key)?;
        assert_eq!(
            setup.verifier.verify(&missing_nonce, NOW + 1),
            Err(PocError::InvalidToken)
        );

        let mut wrong_nonce_value: Value = coset::cbor::de::from_reader(payload.as_slice())?;
        let Value::Array(fields) = &mut wrong_nonce_value else {
            return Err(PocError::InvalidToken.into());
        };
        *fields.get_mut(6).ok_or(PocError::InvalidToken)? = Value::Bytes(vec![9; CHALLENGE_BYTES]);
        let mut wrong_nonce_payload = Vec::new();
        coset::cbor::ser::into_writer(&wrong_nonce_value, &mut wrong_nonce_payload)?;
        let wrong_nonce = sign_payload(&wrong_nonce_payload, KID, &setup.key)?;
        assert_eq!(
            setup.verifier.verify(&wrong_nonce, NOW + 1),
            Err(PocError::InvalidChallenge)
        );
        assert!(setup.verifier.verify(&token, NOW + 1)?.signature_valid);
        Ok(())
    }

    #[test]
    fn challenge_issue_time_is_inclusive_and_expiry_is_exclusive()
    -> Result<(), Box<dyn std::error::Error>> {
        let at_issue_setup = setup()?;
        let at_issue_token = valid_token(&at_issue_setup)?;
        assert!(
            at_issue_setup
                .verifier
                .verify(&at_issue_token, NOW)?
                .signature_valid
        );

        let expiry_setup = setup()?;
        let expiry_token = valid_token(&expiry_setup)?;
        assert_eq!(
            expiry_setup
                .verifier
                .verify(&expiry_token, expiry_setup.challenge.expires_at),
            Err(PocError::InvalidTime)
        );
        {
            let state = expiry_setup
                .verifier
                .state
                .inner
                .lock()
                .map_err(|_| PocError::LockFailure)?;
            assert!(state.pending.contains_key(&expiry_setup.challenge.nonce));
        }
        assert_eq!(
            expiry_setup
                .verifier
                .verify(&expiry_token, expiry_setup.challenge.expires_at - 1),
            Err(PocError::ClockRollback)
        );
        {
            let state = expiry_setup
                .verifier
                .state
                .inner
                .lock()
                .map_err(|_| PocError::LockFailure)?;
            assert!(state.pending.contains_key(&expiry_setup.challenge.nonce));
        }

        let before_expiry_setup = setup()?;
        let before_expiry_token = valid_token(&before_expiry_setup)?;
        assert!(
            before_expiry_setup
                .verifier
                .verify(
                    &before_expiry_token,
                    before_expiry_setup.challenge.expires_at - 1
                )?
                .signature_valid
        );
        Ok(())
    }

    #[test]
    fn challenge_state_is_not_restored_after_verifier_restart()
    -> Result<(), Box<dyn std::error::Error>> {
        let setup = setup()?;
        let token = valid_token(&setup)?;
        let mut trust = TrustRegistry::default();
        trust.insert(
            KID.to_vec(),
            TrustedKey {
                public_key_sec1: setup.public.clone(),
                issuer: ISSUER.to_owned(),
                valid_from: NOW - 100,
                valid_until: NOW + 10_000,
                revocation_valid_until: NOW + 10_000,
                revoked: false,
            },
        )?;
        let restarted = Verifier::new(trust);
        assert_eq!(
            restarted.verify(&token, NOW + 1),
            Err(PocError::InvalidChallenge)
        );
        Ok(())
    }
}
