//! Explicit assurance levels for verification outcomes (`REQ-OFF-001`, `REQ-OFF-005`).

/// Verification assurance level declared on every outcome (`REQ-OFF-001`, `ADR-0003`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssuranceLevel {
    /// Offline verification without hardware/platform attestation (`REQ-OFF-005`).
    ///
    /// **Low guarantee warning (`REQ-OFF-005`):** `OfflineUnattested` provides low assurance
    /// against runtime hooking (e.g., Frida) and compromised/rooted devices controlled by an
    /// attacker. Relying integrators must enforce higher assurance levels for high-risk actions.
    OfflineUnattested,
    /// Offline verification backed by platform attestation and/or hardware-bound proof.
    OfflineAttested,
    /// Verification validated with backend/online authority.
    Online,
}

impl AssuranceLevel {
    /// Returns the canonical `snake_case` identifier (`offline_unattested`, `offline_attested`,
    /// `online`) specified by `REQ-OFF-001`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OfflineUnattested => "offline_unattested",
            Self::OfflineAttested => "offline_attested",
            Self::Online => "online",
        }
    }

    /// Returns `true` when the level has explicitly low guarantee against hooking/root (`REQ-OFF-005`).
    #[must_use]
    pub const fn is_low_guarantee(self) -> bool {
        matches!(self, Self::OfflineUnattested)
    }
}

#[cfg(test)]
mod tests {
    use super::AssuranceLevel;

    #[test]
    fn assurance_level_identifiers_and_guarantee_flag() {
        assert_eq!(
            AssuranceLevel::OfflineUnattested.as_str(),
            "offline_unattested"
        );
        assert_eq!(AssuranceLevel::OfflineAttested.as_str(), "offline_attested");
        assert_eq!(AssuranceLevel::Online.as_str(), "online");

        assert!(AssuranceLevel::OfflineUnattested.is_low_guarantee());
        assert!(!AssuranceLevel::OfflineAttested.is_low_guarantee());
        assert!(!AssuranceLevel::Online.is_low_guarantee());
    }
}
