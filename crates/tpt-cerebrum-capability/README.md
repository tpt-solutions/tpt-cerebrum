# tpt-cerebrum-capability

A custom capability-token system for [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). Tokens are Ed25519-signed, scoped to a data class and action, short-lived, and attenuable: a holder can derive a narrower token but never a broader one. Revocation works through nonce lists.

## Status

Phase 0 and Phase 1 security foundation. Every token, root or attenuated, carries an Ed25519 signature by the root key, and verification checks that signature before anything else. Attenuation is performed by the holder of the root signing key (the service), not by token holders. See [Known limitations](#known-limitations).

## Concepts

- **Root key.** An Ed25519 key pair (`RootKeyPair`) signs root tokens. The API loads it from `CEREBRUM_ROOT_KEY`, or generates an ephemeral one for development.
- **Scope.** A `Scope` names a `DataClass` and the permitted `Action`s.
- **Signature.** Each token's `signature` is an Ed25519 signature by the root key over its signed fields (token id, subject, resource class, scopes, action, expiry, parent id and issue time), with a domain separator. `revoked` and `signature` are not signed. Any change to a signed field makes verification fail with `CapabilityError::InvalidSignature`.
- **Attenuation.** `CapabilityToken::attenuate` derives a narrower child. It checks the parent, rejects widened actions, scopes, or node sets, and signs the child with the root signing key. Because attenuation needs that key, holders cannot narrow tokens offline; they ask the service (`CapabilityVerifier::attenuate`) to do it.
- **Revocation.** `RevocationList` holds revoked token nonces.

## What it provides

| Item                    | Purpose                                                                 |
|-------------------------|-------------------------------------------------------------------------|
| `CapabilityService`     | Issues tokens with a default lifetime, verifies them, revokes by token id, and exposes the `RevocationList` |
| `CapabilityVerifier`    | Verifies a token against the root key, derives attenuated tokens (`attenuate`), and checks node-level access (`assert_node_access`) |
| `CapabilityToken`       | The token; `to_string()` produces compact URL-safe base64              |
| `RootKeyPair`           | Ed25519 root key pair                                                   |
| `Scope`                 | Data class and permitted actions                                        |
| `RevocationList`        | Nonce-based revocation: `revoke`, `is_revoked`, `cleanup`               |
| `DataClass`             | `StructuralMri`, `FunctionalMri`, `DtiTractography`, `EegRaw`, `EcogRaw`, `NeuropixelsRaw`, `ScrnaSeq`, `SpatialTranscriptomics`, `SimulationOutput`, `BehavioralTracking`, `Psychometric`, `ProteopathyDiffusion`, `TumorInfiltration`, `BciDecoding`, `Neuromodulation`, `Custom` |
| `Action`                | `Read`, `Query`, `Write`, `Export`, `Delete`, `Admin`, `Custom`         |
| `ResourceClass`         | Type alias for `DataClass`                                              |
| `CapabilityError`       | Error type for issuance, attenuation and verification                   |

## Usage

Tokens are issued and verified through the API (`POST /auth/issue`, `POST /auth/verify`, `POST /capability/verify`, `POST /capability/attenuate`). Use the crate types directly when you embed it:

```rust
use std::time::Duration;
use tpt_cerebrum_capability::{Action, CapabilityService, DataClass, RootKeyPair};

let root = RootKeyPair::generate();
let service = CapabilityService::new(root, Duration::from_secs(3600));

// Scopes name a DataClass and an Action, for example DataClass::EegRaw with Action::Read.
let _example = (DataClass::EegRaw, Action::Read);
```

`issue_token` and `attenuate` take further arguments; check `src/lib.rs` for their exact signatures.

## Dependencies

- Workspace: none.
- External: `ed25519-dalek`, `rand`, `zeroize`, `base64`, `chrono`, `uuid`, `parking_lot`, `clap`, `config`, `figment`.

## Testing

```bash
cargo test -p tpt-cerebrum-capability
```

Property tests use `proptest`, and benchmarks use `criterion`.

## Known limitations

- **Parent chain is not walked.** Each token is verified against the root key on its own signature. The verifier does not hold the parent token, so it cannot check that a child's `parent_token_id` refers to a real, unrevoked parent. A child remains valid after its parent is revoked until the child expires or is revoked directly.
- **Attenuation is service-side only.** Narrowing a token requires the root signing key. This is deliberate, but it means holders cannot attenuate offline.
- **Root key loading is simplified.** `RootKeyPair::from_pem` decodes base64 rather than parsing PEM. Use a proper PEM parser before deploying with a real root key.
- **Revocation depends on distribution.** `RevocationList` only blocks tokens the verifier has seen as revoked. Keep the list synchronized across verifiers.

## Related

- [`tpt-cerebrum-audit`](../tpt-cerebrum-audit/README.md): records each verification decision.
- [`tpt-cerebrum-soma`](../tpt-cerebrum-soma/README.md): translates these tokens into `tpt-soma` scopes.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
