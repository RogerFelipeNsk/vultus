//! Command-line host demonstration for the offline result proof.

#![allow(clippy::print_stdout)]

use std::error::Error;
use std::fmt::Write as _;

use coset::{CborSerializable, CoseSign1};
use vultus_core::assurance::AssuranceLevel;
use vultus_core::policy::{PolicyId, ThresholdPolicy};
use vultus_core::signals::{QualityAssessment, Score, SignalOrigin, VerificationSignals};
use vultus_core::verification::{EvidencePolicy, SessionId, VerificationOutcome};
use vultus_offline_poc::{
    CHALLENGE_TTL_SECONDS, DOMAIN, EXTERNAL_AAD, ExpectedContext, TrustRegistry, TrustedKey,
    Verifier, generate_ephemeral_key, sign_outcome,
};

const ISSUER: &str = "vultus-host-poc";
const KID: &[u8] = b"host-poc-es256-1";

fn main() -> Result<(), Box<dyn Error>> {
    match std::env::args().nth(1).as_deref() {
        Some("demo") | None => demo(),
        Some("vector") => vector(),
        Some(other) => Err(format!("comando desconhecido: {other}; use demo ou vector").into()),
    }
}

fn demo() -> Result<(), Box<dyn Error>> {
    let now = unix_time()?;
    let context = expected_context();
    let (public_key, signing_key) = generate_ephemeral_key()?;
    let mut trust = TrustRegistry::default();
    trust.insert(
        KID.to_vec(),
        TrustedKey {
            public_key_sec1: public_key,
            issuer: ISSUER.to_owned(),
            valid_from: now.saturating_sub(1),
            valid_until: now.saturating_add(600),
            revocation_valid_until: now.saturating_add(600),
            revoked: false,
        },
    )?;
    let verifier = Verifier::new(trust);
    let challenge = verifier.issue_challenge(context, now)?;
    let outcome = restricted_outcome()?;
    let token = sign_outcome(&outcome, &challenge, ISSUER, KID, &signing_key)?;
    let result = verifier.verify(&token, now)?;

    println!("signature_valid={}", result.signature_valid);
    println!("decision={}", result.decision);
    println!("assurance={}", result.assurance);
    println!("authorized={}", result.authorized);
    println!("challenge_ttl_seconds={CHALLENGE_TTL_SECONDS}");
    println!("private_key_persisted=false");
    Ok(())
}

fn vector() -> Result<(), Box<dyn Error>> {
    let now = 1_800_000_000;
    let context = expected_context();
    let (public_key, signing_key) = generate_ephemeral_key()?;
    let mut trust = TrustRegistry::default();
    trust.insert(
        KID.to_vec(),
        TrustedKey {
            public_key_sec1: public_key.clone(),
            issuer: ISSUER.to_owned(),
            valid_from: now - 1,
            valid_until: now + 600,
            revocation_valid_until: now + 600,
            revoked: false,
        },
    )?;
    let verifier = Verifier::new(trust);
    let challenge = verifier.register_challenge([7; 32], context, now)?;
    let outcome = restricted_outcome()?;
    let token = sign_outcome(&outcome, &challenge, ISSUER, KID, &signing_key)?;
    let sign1 = CoseSign1::from_slice(&token)?;
    let payload = sign1
        .payload
        .as_ref()
        .ok_or("detached payload unexpected")?;
    let sig_structure = sign1.tbs_data(EXTERNAL_AAD);
    println!("# PUBLIC ONLY: generated ephemeral key is discarded after this command");
    println!("domain={DOMAIN}");
    println!("kid={}", hex(KID));
    println!("public_key_sec1={}", hex(&public_key));
    println!("payload={}", hex(payload));
    println!("sig_structure={}", hex(&sig_structure));
    println!("signature_r_s={}", hex(&sign1.signature));
    Ok(())
}

fn expected_context() -> ExpectedContext {
    ExpectedContext {
        audience: "vultus-host-demo".to_owned(),
        operation: "demonstrate-restricted-result".to_owned(),
        session_id: *b"host-session-001",
        policy_id: "offline-poc-policy".to_owned(),
        policy_version: "0.1".to_owned(),
    }
}

fn restricted_outcome() -> Result<VerificationOutcome, Box<dyn Error>> {
    let policy_id = PolicyId::new("offline-poc-policy", "0.1")?;
    let policy = ThresholdPolicy::placeholder_defaults(policy_id);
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
        SessionId::new("host-session-001")?,
        &EvidencePolicy::default(),
    ))
}

fn unix_time() -> Result<u64, Box<dyn Error>> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs())
}

fn hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(output, "{byte:02x}");
    }
    output
}
