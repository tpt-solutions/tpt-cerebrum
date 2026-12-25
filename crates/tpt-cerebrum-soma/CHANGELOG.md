# Changelog

All notable changes to `tpt-cerebrum-soma` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `SomaClient` trait with `MockSomaClient` as the default implementation.
- `SomaRequest`, `SomaResponse`, `SomaScope` and `SomaCrossScaleQuery` types.
- `translate_capability` for mapping tpt-cerebrum capability tokens to `tpt-soma` scopes.
- `http` feature with `HttpSomaClient`, marked as deferred until a live `tpt-soma` server exists.
