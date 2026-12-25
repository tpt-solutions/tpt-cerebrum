# Changelog

All notable changes to `tpt-cerebrum-chronos` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- Electrophysiology module (`ChronosModule`) with spike sorting, LFP spectral analysis and ERP extraction.
- Spike-sorting pipeline: threshold peak detection, waveform extraction, PCA features, k-means clustering, and template matching.
- `SpikeSortingConfig`, `SpikeSortingMethod` and `SortingBackend` configuration types.
- LFP outputs: power spectral density, coherence, and phase-amplitude coupling.
- ERP extraction with epoch averaging.

### Fixed

- The CUDA fallback warning referred to a `gpu` feature that does not exist. It now states that no CUDA implementation is available.

### Changed

- Spike sorting wired into the API and the time-series store (Phase 1 spike-sorting commit).
- Spike-sorting backend falls back from `Cuda` to `CpuParallel` with a warning. The GPU path is not implemented.
