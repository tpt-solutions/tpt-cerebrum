# Changelog

All notable changes to `tpt-cerebrum-capability` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- Ed25519-signed capability tokens with `CapabilityService`, `CapabilityVerifier`, `CapabilityToken` and `RootKeyPair`.
- `DataClass` (16 variants) and `Action` (7 variants) for scoping tokens to research data classes.
- Nonce-based `RevocationList`, with `is_empty` alongside `len`.
- `CapabilityError` for issuance, attenuation and verification failures.

### Changed

- **Breaking:** `CapabilityToken` has a `signature` field in place of `caveat`. Tokens serialized by earlier builds no longer parse.
- **Breaking:** `CapabilityToken::attenuate` takes the root `&SigningKey` instead of `&VerifyingKey`, because child tokens are now signed by the root key. `CapabilityVerifier::attenuate` is unchanged for callers.
- Dropped the `hmac`, `sha2` and `subtle` dependencies.

### Fixed

- Tokens were not signed. Verification checked only that the token's JSON parsed, its expiry and its revocation status, so a token with any content was accepted. Every token now carries a root-key Ed25519 signature over its signed fields, and `verify` checks it with `verify_strict` before expiry and revocation.
- Attenuated tokens used an HMAC keyed with the public root key, so anyone who knew the public key could forge them. Attenuation now produces a root-signed child, so it cannot be forged without the root signing key.
- The forged-signature test passed only because a corrupted base64 string failed JSON parsing. It is replaced by tests that change signed fields and check for `InvalidSignature`, and that reject tokens from another root key and forged attenuations.
