# Changelog

All notable changes to `tpt-cerebrum-pathos` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `PathosModule` and `PathosError`.
- `diffusion` module with `graph_diffusion`, `DiffusionConfig` and `DiffusionOutput`.
- `neurodegeneration` module: `BrainAgeModel`, `brain_age_gap`, `FluidBiomarkerSample`, `biomarker_trend`, `ProteopathyProtein`.
- `oncology` module: `model_tumor_infiltration`, `RegionSite`, `Tract`, `TumorType`.
- `metabolic` module: `cmrglc_from_suv`, `neurovascular_uncoupling`, `insulin_resistance_index`.
- `psychiatric` module: `circuit_dysfunction_score`, `score_target`, `PsychiatricTarget`.

### Changed

- Pathology models added in the Phase 4 pathology commit, with the platform-runnable fixes applied afterwards.

### Known gaps

- Neurodegeneration coefficients are illustrative, and psychiatric indices are placeholders.
