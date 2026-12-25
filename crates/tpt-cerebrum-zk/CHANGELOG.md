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

### Fixed

- The verified-export helpers kept one key per circuit type, so a second export with a different graph size failed to prove. They now set up a key for each size, and `prove` returns an error when a circuit's size does not match its key.
- `ModularityCircuit` and `RichClubCircuit` now enforce their statements. Previously they enforced only `x == x`, so their proofs did not show the metric was correct.
- `SmallWorldnessCircuit` is no longer given placeholder constraints. Setup, proving and verification refuse the type with `UnsupportedCircuit`.
- Adjacency entries in `EdgeCountCircuit` and the other graph circuits are boolean witnesses, so the prover cannot place non-bit values in the matrix.
- `SimulationAggregateCircuit` binds `n` to the witness length. Before, `n` was not constrained.
- `ZkSystem::prove` checks satisfiability first and returns `ProofGenerationError` for a false statement, instead of panicking inside Groth16.
- `ModularityCircuit::from_graph` and `RichClubCircuit::from_graph` compute the public statement from a graph and reject self-loops and asymmetric matrices.

### Known gaps

- Small-worldness is not implemented.
- Circuits have not been independently reviewed.
- `setup` samples randomness in the calling process, so the party that runs setup could forge proofs for that key. Verified exports are not sound against an adversarial verifier until keys come from a multi-party ceremony or a transparent proof system.
