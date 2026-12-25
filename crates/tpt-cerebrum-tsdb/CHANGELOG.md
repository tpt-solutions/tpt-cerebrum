# Changelog

All notable changes to `tpt-cerebrum-tsdb` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `TimeSeriesDb`, `TsdbConfig` and `WriteSession` for append-only chunked ingest.
- Channel-major layout with `ChannelMetadata` and `ChannelType`.
- Time-range and channel-subset queries, plus `query_aggregate` with `AggregationType`.
- `CompressionType` with LZ4, Zstd and Snappy codecs, and Gorilla-style and delta encodings.
- `TsdbStats` for monitoring.
- Regression tests for duration-triggered flush and zero-width aggregation windows.

### Fixed

- `AggregationType::Percentile` returned the window mean. It now returns the nearest-rank percentile, and a percentile outside `[0, 100]` is rejected.

### Changed

- Time-series sync issues fixed in the spike-sorting commit.
- Storage correctness fixes in the platform-runnable commit.

### Known gaps

- `AggregationType::Percentile` returns the mean. Percentile aggregation is not implemented.
- The Gorilla-style codec is simplified.
