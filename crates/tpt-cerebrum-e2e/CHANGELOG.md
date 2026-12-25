# Changelog

All notable changes to `tpt-cerebrum-e2e` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- Integration test harness (`tests/e2e_pipeline.rs`) for the electrophysiology and imaging data planes.
- Edge-side filtering check on a synthetic 1 kHz channel, so the parsing stage is exercised.

### Changed

- Pipeline tests updated in the "make platform runnable" commit, which also contained the storage-correctness fixes.
