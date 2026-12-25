# tpt-cerebrum-federation

Federation primitives for [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum): reconciliation of a partner site's audit ledger against the central ledger, and sealed, signed envelopes for exchanging model weights. This is Phase 4 groundwork, written as a reference implementation.

## Status

Phase 4 preparation. The reconciliation logic and the weight envelope format are implemented and unit-tested. There is no network transport here, and no live partner site has been connected. See [Known limitations](#known-limitations).

## Audit reconciliation

A partner site keeps a local `AuditLedger` and periodically reconciles it with the central ledger.

- `FederatedAuditReconciler::reconcile` checks that every local event, identified by `event_id` and `row_hash`, appears in the central ledger. It also checks that the central ledger still passes `AuditLedger::verify_integrity`. It returns a `ReconciliationReport`.
- `reconcile_events` runs the same comparison on plain `&[AuditEvent]` slices, so the logic can be tested without an on-disk ledger.

The API exposes this as `POST /federation/reconcile`.

## Weight exchange

The `weight` module seals model weights for transfer between sites:

| Item                      | Purpose                                                              |
|---------------------------|----------------------------------------------------------------------|
| `WeightScope`             | Scope metadata carried with the weights                              |
| `FederatedKey`            | 32-byte key type (`[u8; 32]`)                                        |
| `WeightUpdateEnvelope`    | The sealed update that travels between sites                         |
| `seal_weights(...)`       | Produces an envelope                                                 |
| `open_weights(...)`       | Opens an envelope. Returns `WeightExchangeError` on failure          |
| `weights_digest(&[f32])`  | BLAKE3 digest of a weight vector, for comparing or logging           |

## Usage

```rust
use tpt_cerebrum_federation::weight::weights_digest;

let digest = weights_digest(&[0.12_f32, -0.5, 0.33]);
```

Use `seal_weights` and `open_weights` with the signatures in `src/weight.rs`. They take a key and a scope, so check the argument order there.

## Dependencies

- Workspace: `tpt-cerebrum-audit`.
- External: `ed25519-dalek`, `blake3`, `bincode`, `serde`, `serde_json`, `rand`, `zeroize`, `thiserror`, `tracing`, `anyhow`.

## Testing

```bash
cargo test -p tpt-cerebrum-federation
```

`tempfile` is the dev dependency for on-disk ledgers in tests.

## Known limitations

- **No transport.** The crate builds and checks envelopes. It does not send them. Moving them between sites is up to the caller.
- **Reference implementation.** The module docs describe it as the Phase 4 reference, so review the key management and envelope format before any production exchange.
- **Reconciliation proves consistency, not completeness.** It confirms that local events appear centrally. It does not detect central events that were never reported back to the partner.

## Related

- [`tpt-cerebrum-audit`](../tpt-cerebrum-audit/README.md): the ledger being reconciled.
- [`tpt-cerebrum-soma`](../tpt-cerebrum-soma/README.md): the `tpt-soma` interop surface for federation.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
