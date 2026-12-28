# Changelog

All notable changes to `tpt-cerebrum-volumetric` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `VolumetricStore` and `VolumetricConfig` for S3-compatible (MinIO) object storage.
- `upload`, `download`, `get_metadata` and `list_objects`.
- Checksum computation on write (`compute_checksum`).
- `BucketLayout` key-layout helpers.
- `convert_to_zarr` and `read_subvolume` for chunked Zarr access.
- `VolumetricFormat` covering NIfTI, NIfTI-gzip, DICOM, DICOM directories, MINC and Zarr.

### Fixed

- `convert_to_zarr` wrote zero-filled placeholder data. It now reads the voxels from the NIfTI file and checks their shape against the stored metadata.

### Changed

- Volumetric updates and the platform-runnable storage fixes.
- S3 access uses `object_store` with the shared HTTPS setup from `tpt-cerebrum-tls`. The unused AWS SDK dependencies (`aws-config`, `aws-sdk-s3`) are removed.
- The `MINIO_*` environment variables configure the store when the API builds it.

### Known gaps

- `convert_to_zarr` supports NIfTI and gzipped NIfTI input only; other formats return an error.
- MINC parsing is not implemented.
- DICOM series metadata and NIfTI affine extraction are simplified.
