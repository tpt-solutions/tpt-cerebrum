# Changelog

All notable changes to `tpt-cerebrum-api` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- Router (`create_router`) covering health, auth, subjects, sessions, cohorts, connectome, electrophysiology, cytology, volumetric, time-series, data-class, audit, capability, federation and soma endpoints, plus `/metrics`.
- `ApiConfig`, `AppState` and `ApiError` types.
- Capability-token authentication and audit logging middleware.
- `tpt-cerebrum-api` binary that constructs every domain module from environment variables and serves the router.

### Fixed

- The volumetric store ignored the `MINIO_*` environment variables and always used defaults. It now reads `MINIO_BUCKET`, `MINIO_ENDPOINT` (with the scheme taken from `MINIO_USE_SSL` when omitted), `MINIO_USE_SSL`, `MINIO_ACCESS_KEY` and `MINIO_SECRET_KEY`.

### Changed

- **Breaking:** the HTTP layer is hyper 1.x with a small in-crate router (`src/web.rs`) instead of axum. axum depended on `sync_wrapper`, which is Apache-2.0 only. Handlers, routes and JSON shapes are unchanged.
- The API no longer depends on `axum`, `tower`, `tower-http` or `axum-test`.
- The API is the single runnable service: the binary opens every domain module and serves the router from one process, alongside PostgreSQL and MinIO.
- Spike-sorting endpoint wired to `tpt-cerebrum-chronos`.
- Federation and soma endpoints added in Phase 4 preparation work.

### Fixed

- Time-series sync issues in the backing store, which the spike-sorting endpoint exposed, are fixed.
- Storage correctness fixes from the platform-runnable work.
