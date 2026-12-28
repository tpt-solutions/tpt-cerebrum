# Changelog

All notable changes to `tpt-cerebrum-core` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `CerebrumCore` and `CoreConfig`, the data-access entry point over the connectome store, time-series database and volumetric store.
- `Subject`, `Session`, `Cohort`, `CohortMembership` and `DataClassRegistry` records.
- Migrations `0001_init`, `0002_cytos` and `0003_phase3`.
- `cross_scale` module with `cross_scale_join`, `UnifiedMscg`, `TauDiffusionModel`, `apply_tau_loads` and `affected_regions`.
- `write_simulation_trajectories_to_tsdb` and `SimulationPersistReceipt` for persisting simulation output.
- Re-exports of the audit and capability types.

### Changed

- Core tables and migration runner added in the Phase 0 and Phase 1 data-layer work.
- Cross-scale join replaced the earlier same-hemisphere stub (Phase 2 and Phase 4 preparation).
- Storage correctness fixes in the platform-runnable commit.
- The relational layer moved from `sqlx` to `tokio-postgres` with `deadpool-postgres` pooling. Connections use the shared TLS setup in `tpt-cerebrum-tls`.

### Known gaps

- Joins against electrophysiology and clinical labels are deferred.
