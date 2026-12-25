# Changelog

All notable changes to `tpt-cerebrum-capability` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- Ed25519-signed capability tokens with `CapabilityService`, `CapabilityVerifier`, `CapabilityToken` and `RootKeyPair`.
- `DataClass` (16 variants) and `Action` (7 variants) for scoping tokens to research data classes.
- Nonce-based `RevocationList`.
- Attenuation through HMAC-chained caveats (structure only; see Known limitations in the README).
- `CapabilityError` for issuance, attenuation and verification failures.

### Changed

- Capability and audit enhancements in the Phase 1 hardening pass.
- Caveat verification remains structural: it checks encoding, not the full HMAC chain.
