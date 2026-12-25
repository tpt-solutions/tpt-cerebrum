# Changelog

All notable changes to `tpt-cerebrum-nexus` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `NexusModule` with tractography and functional-connectivity configuration types.
- `TractographyAlgorithm` (`Ifod2`, `SdStream`, `TensorDet`, `TensorProb`) and `TractographyResult` with per-bundle `BundleInfo`.
- `FcMethod` (`Pearson`, `Partial`, `Tangent`, `Coherence`, `MutualInformation`), static and dynamic functional-connectivity results.
- Graph-theory metrics for small-worldness, modularity and rich-club coefficient.

### Changed

- Macro-scale connectomics and the tractography and functional-connectivity endpoints expanded in Phase 1.

### Known gaps

- Edge p-values written from functional connectivity are a hard-coded placeholder (`0.05`).
