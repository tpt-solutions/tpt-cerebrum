# Changelog

All notable changes to `tpt-cerebrum-federation` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `FederatedAuditReconciler` and `ReconciliationReport` for partner-to-central audit reconciliation.
- `reconcile_events` for testing reconciliation on in-memory event slices.
- `weight` module with `WeightScope`, `FederatedKey`, `WeightUpdateEnvelope`, `seal_weights`, `open_weights` and `weights_digest`.
- `WeightExchangeError` for envelope failures.

### Changed

- Federation and soma crates added in Phase 4 preparation.
- Federation weighting added alongside the pathology and symbiosis work.
