# Testing Strategy & Coverage Targets

Per `TODO.md` (Phase 1 — "Unit test coverage targets for
stream/dicom/connectome-store/tsdb/nexus/chronos crates" and the Phase 1 E2E
integration test), this document records the testing approach and the
enforced coverage thresholds.

## 1. Layers

1. **Unit tests** — `#[cfg(test)]` modules inside each crate. Every Phase 1 crate
   already carries unit tests (capability: forged/expired/attenuation; connectome:
   graph metrics against reference graphs; stream: filter design + spike sorting;
   tsdb: round-trip; dicom: NIfTI golden file; nexus/chronos: domain algorithms).
2. **Cross-crate E2E** — `crates/tpt-cerebrum-e2e/tests/e2e_pipeline.rs`. Covers both
   Phase 1 data planes without requiring a live Postgres (`tpt-cerebrum-core`):
   - EEG/ECoG → edge filter (`tpt-cerebrum-stream`) → `tpt-cerebrum-tsdb` → query round-trip.
   - DTI/fMRI → parse (`tpt-cerebrum-dicom`) → structural connectivity →
     `tpt-cerebrum-connectome-store` → graph metrics + neighbor traversal.
3. **CI** — `cargo test --workspace`, `cargo clippy -- -D warnings`, plus a
   `tarpaulin` coverage job gated by `tarpaulin.toml` (`fail_under = 60`).

## 2. Coverage targets

Defined in `tarpaulin.toml`:

| Crate | Target |
|---|---|
| tpt-cerebrum-capability | 80% |
| tpt-cerebrum-audit | 80% |
| tpt-cerebrum-connectome-store | 70% |
| tpt-cerebrum-tsdb | 70% |
| tpt-cerebrum-stream | 70% |
| tpt-cerebrum-dicom | 70% |
| tpt-cerebrum-nexus | 60% |
| tpt-cerebrum-chronos | 60% |

The workspace-wide hard floor is `fail_under = 60`; per-crate values are tracked
as the engines stabilize and may be promoted to hard gates later.

## 3. Running locally

```bash
cargo test --workspace
cargo test -p tpt-cerebrum-e2e
cargo tarpaulin --workspace --out Xml   # requires `cargo install cargo-tarpaulin`
```

## 4. Frontier tests (Phase 2+)

- `tpt-cerebrum-harmonize` — gene-symbol / cell-type normalization (unit tested).
- Golden-file tests for 10x PBMC AnnData and Visium/MERFISH are deferred pending
  downloadable reference data in CI (see Phase 2 TODO).
