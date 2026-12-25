# Changelog

All notable changes to `tpt-cerebrum-connectome-store` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `ConnectomeStore` sparse-graph engine with typed nodes (`NodeType`) and typed edges (`EdgeType`).
- CSR/CSC adjacency exports for structural and functional connectivity.
- Traversal: neighbours, incoming edges, k-hop neighbourhoods and subgraph extraction.
- `compute_metrics` for small-worldness, modularity and rich-club coefficient.
- Neuron, glial and synapse helpers, and simulation-scope recording.
- Snapshot serialisation through `to_bytes` and `from_bytes`.
- Macro-scale and micro-scale correctness and load checkpoints in the test suite.

### Changed

- Cross-scale join correctness tests added (Phase 2).
- Metrics and micro-scale load work extended during Phase 1 and Phase 2.

### Known gaps

- Schaefer atlas loader is a placeholder, and adjacency is rebuilt rather than updated incrementally.
