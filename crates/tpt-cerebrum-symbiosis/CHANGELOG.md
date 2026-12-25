# Changelog

All notable changes to `tpt-cerebrum-symbiosis` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `SymbiosisModule` with BCI decoding, neuromodulation field simulation and neuroprosthetic modelling.
- `bci` module: `RidgeDecoder`, `KalmanDecoder`, `BciDecoderType`, `BciDecodingResult`.
- `field` module: `Electrode`, `potential`, `field`, `field_magnitude`, `sample_grid`.
- `prosthetics` module: `population_vector_encode`, `decode_percept`, `model_bidirectional`.
- `SymbiosisError` and the configuration types for decoders, neuromodulation and prosthetics.

### Changed

- BCI and prosthetics modelling added in the Phase 4 symbiosis work, alongside the platform-runnable fixes.
