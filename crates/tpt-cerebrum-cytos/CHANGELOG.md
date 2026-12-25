# Changelog

All notable changes to `tpt-cerebrum-cytos` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `CytosModule` with scRNA-seq and spatial-transcriptomics ingestion.
- Pure-Rust `interchange` readers for JSON and CSV exports, used by default.
- `hdf5` cargo feature for direct `.h5ad` and `.h5` reading.
- `SpatialFormat` with Visium and MERFISH parsers.
- Cell annotation (`CellAnnotation`, `CellAnnotationResult`) and gene mapping.
- `CrossScaleTarget` and `CrossScaleResult` for macro-to-micro queries.
- `scanpy` module for annotation orchestration.

### Changed

- Spatial transcriptomics and cross-scale query completed in Phase 2.
- Cross-scale join consolidated with the core layer, and the parsing gap for other spatial formats documented.
