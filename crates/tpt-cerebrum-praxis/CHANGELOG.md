# Changelog

All notable changes to `tpt-cerebrum-praxis` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `PraxisModule`, `PraxisError` and behavioural data types (`BehavioralData`, `TrackingType`).
- `deeplabcut` module with CSV and string parsers.
- `ddm` module with `ez_diffusion`, `fit_ddm` and `DdmEstimate`.
- `decoding` module with ridge-regression `fit_ridge`, `predict`, `r_squared` and `evaluate_decoder`.
- Psychometric result and test types.

### Changed

- Behavioural tracking and psychometrics completed in Phase 3.
