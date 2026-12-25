# Changelog

All notable changes to `tpt-cerebrum-zk` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `ZkSystem` with Groth16 setup, prove, verify, and key loading, over BN254 and BLS12-381 (`CurveType`).
- Circuits: `EdgeCountCircuit`, `ModularityCircuit`, `SmallWorldnessCircuit`, `RichClubCircuit` and `SimulationAggregateCircuit`.
- `benchmark` module with `run_feasibility_spike`, `benchmark_prove` and `benchmark_verify`.
- `verified-export` feature with `VerifiedExport`, `export_edge_count`, `export_simulation_aggregate` and `verify_export`.
- `bench_scale` example, gated behind `verified-export`.

### Changed

- ZK track completed in Phase 0 and carried forward as a non-blocking Phase 1 export path.
- Verified-export code path made optional so the standard query path does not depend on proving machinery.

### Known gaps

- The modularity, small-worldness and rich-club circuits enforce placeholder constraints and do not prove their metrics yet.
