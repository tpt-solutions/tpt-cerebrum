# Changelog

All notable changes to `tpt-cerebrum-dicom` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- NIfTI parser (`parse_nifti`) and DICOM parser (`parse_dicom`), dispatched through `parse`.
- `validate` and `ingest`, with quarantine of malformed files (`IngestOutcome`).
- `mni152_template_affine` for affine alignment to MNI152 space.
- `deface` module with `deface_nifti_file`.
- `ImageFormat`, `VolumeDataType`, `VolumeMetadata` and `DicomError` types.

### Changed

- Parser implementation and core tables landed together in the Phase 1 DICOM/NIfTI commit.
- MINC is detected, but `parse` returns `UnsupportedFormat` for it. This is a known gap, not a removed feature.
