//! Status-byte translation of the Android vault: every code in both directions, checked against the
//! single source of truth `vault-status-codes.txt` (also compared with `VaultStatus.kt` by the
//! `cargo xtask status` gate). Synthetic data only.
#![allow(missing_docs, clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use vultus_ffi::android_storage::VaultFailure;

const CODES: &str = include_str!("../vault-status-codes.txt");

/// `NAME` in the code file -> variant. Written by hand on purpose: it is the independent reference.
const VARIANTS: &[(&str, VaultFailure)] = &[
    ("ALREADY_EXISTS", VaultFailure::AlreadyExists),
    ("NOT_FOUND", VaultFailure::NotFound),
    ("CHANGED", VaultFailure::Changed),
    ("KEY_LOST", VaultFailure::KeyLost),
    ("KEY_UNAVAILABLE", VaultFailure::KeyUnavailable),
    ("AUTH_FAILED", VaultFailure::AuthFailed),
    ("UNSUPPORTED_VERSION", VaultFailure::UnsupportedVersion),
    ("TOO_LARGE", VaultFailure::TooLarge),
    ("CORRUPT", VaultFailure::Corrupt),
    ("IO", VaultFailure::Io),
    ("UNKNOWN", VaultFailure::Unknown),
];

fn parse_codes() -> Vec<(String, u8)> {
    CODES
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (name, num) = l.split_once('=').expect("NAME=número");
            (name.trim().to_owned(), num.trim().parse().expect("u8"))
        })
        .collect()
}

#[test]
fn code_file_is_well_formed_and_complete() {
    let codes = parse_codes();
    assert_eq!(codes.first(), Some(&("OK".to_owned(), 0)));
    assert_eq!(codes.len(), VARIANTS.len() + 1, "OK + one line per variant");
    let mut nums: Vec<u8> = codes.iter().map(|c| c.1).collect();
    nums.sort_unstable();
    nums.dedup();
    assert_eq!(nums.len(), codes.len(), "duplicate number");
}

#[test]
fn every_code_roundtrips_in_both_directions() {
    let codes = parse_codes();
    for (name, variant) in VARIANTS {
        let (_, num) = codes
            .iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("{name} missing in vault-status-codes.txt"));
        assert_eq!(variant.code(), *num, "code() of {name}");
        assert_eq!(VaultFailure::from_code(*num), *variant, "from_code({num})");
        assert_eq!(
            VaultFailure::from_code(variant.code()),
            *variant,
            "roundtrip {name}"
        );
    }
}

#[test]
fn key_lost_is_code_4_and_distinct_from_not_found() {
    assert_eq!(VaultFailure::KeyLost.code(), 4);
    assert_eq!(VaultFailure::from_code(4), VaultFailure::KeyLost);
    assert_ne!(VaultFailure::from_code(4), VaultFailure::NotFound);
    assert_eq!(VaultFailure::from_code(2), VaultFailure::NotFound);
}

#[test]
fn unknown_and_success_bytes_decode_as_unknown() {
    for byte in [0_u8, 11, 12, 100, 200, 254, 255] {
        assert_eq!(
            VaultFailure::from_code(byte),
            VaultFailure::Unknown,
            "{byte}"
        );
    }
}
