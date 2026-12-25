# tpt-cerebrum-audit

An append-only, hash-chained audit ledger for [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). Every access to protected data is recorded, and each entry commits to the one before it, so altering or deleting history breaks the chain and is detectable.

## Status

Phase 0 and Phase 1 foundation. The API writes every request through this crate.

## How the chain works

Each event's row hash is SHA-256 over the previous row's hash and the event payload:

```
row_hash = SHA-256(prev_row_hash || event_payload)
```

`AuditLedger::verify_integrity` walks the chain and reports the first inconsistency. Writes go through a single choke point, the capability-verification middleware, so events are not created out of band.

Hash chaining detects edits to earlier entries. It does not stop someone who can rewrite the whole ledger from recomputing every hash. Anchor the head hash outside the store to close that gap. Federation reconciliation is the mechanism intended for this; see [`tpt-cerebrum-federation`](../tpt-cerebrum-federation/README.md).

## What it provides

| Item                                  | Purpose                                                                 |
|---------------------------------------|-------------------------------------------------------------------------|
| `AuditLedger`                         | Append, query and verify the ledger                                     |
| `AuditEvent`                          | One chained entry                                                       |
| `AuditOutcome`                        | `Success`, `Denied`, `Failure`, `Error`                                 |
| `AuditConfig`                         | Ledger location and settings                                            |
| `AuditMiddleware`                     | Records each request for the API                                        |
| `create_audit_event(...)`             | Builds a correctly chained event                                        |
| `query_fingerprint(query) -> String`  | Stable fingerprint of a query, so queries can be grouped without storing their text |
| `ComplianceReport`                    | Summary produced for audit and compliance reviews                       |
| `AuditError`                          | Error type for ledger operations                                        |

The ledger is persisted with [sled](https://crates.io/crates/sled) at the path given by `AUDIT_DATA_DIR` (default `./data/audit.db`).

## Usage

```rust
use tpt_cerebrum_audit::AuditLedger;

let ledger = AuditLedger::open("./data/audit.db")?;
ledger.verify_integrity()?;
```

Appends go through `append_event`, which is async. Queries include `get`, `range`, `by_actor`, `by_resource`, `by_scope` and `by_time_range`, and `export_jsonl` writes the ledger out for review.

## Dependencies

- Workspace: `tpt-cerebrum-capability` (token types for the verification step).
- External: `sled` (storage), `sha2` and `hex` (hashing), `parking_lot`, `chrono`, `uuid`, `serde`, `tracing`.

## Testing

```bash
cargo test -p tpt-cerebrum-audit
```

The tests include a security case for unauthorized query attempts and a regression test for concurrent appends. Property tests use `proptest`, and benchmarks use `criterion`.

## Known limitations

- The crate defines a clap `Cli` type, but it has no `[[bin]]` target. It is a library.
- Tamper evidence depends on where the head hash is stored. A chain held only inside the store can be rebuilt by someone with write access. See "How the chain works" above.

## Related

- [`tpt-cerebrum-capability`](../tpt-cerebrum-capability/README.md): issues and verifies the tokens whose use is recorded here.
- [`tpt-cerebrum-federation`](../tpt-cerebrum-federation/README.md): reconciles a partner ledger against a central one.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
