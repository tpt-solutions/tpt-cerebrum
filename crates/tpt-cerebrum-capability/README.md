# tpt-cerebrum-capability

A custom capability-token system for [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). Tokens are Ed25519-signed, scoped to a data class and action, short-lived, and attenuable: a holder can derive a narrower token but never a broader one. Revocation works through nonce lists.

## Status

Phase 0 and Phase 1 security foundation. Issuance, scoping and revocation are in place. Attenuation is **not** fully verified yet. See [Known limitations](#known-limitations) before treating attenuated tokens as enforced.

## Concepts

- **Root key.** An Ed25519 key pair (`RootKeyPair`) signs root tokens. The API loads it from `CEREBRUM_ROOT_KEY`, or generates an ephemeral one for development.
- **Scope.** A `Scope` names a `DataClass` and the permitted `Action`s.
- **Caveats.** Each token carries an HMAC-chained caveat list. Attenuation appends a caveat, so each derived token is no broader than its parent.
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
- External: `ed25519-dalek`, `hmac`, `sha2`, `rand`, `zeroize`, `subtle`, `base64`, `chrono`, `uuid`, `parking_lot`, `clap`, `config`, `figment`.

## Testing

```bash
cargo test -p tpt-cerebrum-capability
```

Property tests use `proptest`, and benchmarks use `criterion`.

## Known limitations

- **Caveat chain is not verified.** `verify_caveat_chain` checks only that the caveat is valid base64. It does not walk the parent chain or recompute the HMAC caveats. Until this is implemented, a holder who edits an attenuated token's caveats may not be detected by this crate. Do not rely on attenuation for enforcement.
- **Root key loading is simplified.** The source marks PEM handling as simplified. Use a proper PEM parser before deploying with a real root key.
- **Revocation depends on distribution.** `RevocationList` only blocks tokens the verifier has seen as revoked. Keep the list synchronized across verifiers.

## Related

- [`tpt-cerebrum-audit`](../tpt-cerebrum-audit/README.md): records each verification decision.
- [`tpt-cerebrum-soma`](../tpt-cerebrum-soma/README.md): translates these tokens into `tpt-soma` scopes.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
