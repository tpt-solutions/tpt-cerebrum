# Changelog

All notable changes to `tpt-cerebrum-stream` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `no_std` real-time parser, with the `std` feature enabled by default.
- `FirFilter`, `IirFilter` and `FilterCoefficients` with the `filter_design` module.
- `RingBuffer` and `StreamProcessor`.
- `SpikeEvent` and the `spike_sorting` module.
- `wire_protocol` and `buffered_transfer` modules for host-device transfer.
- `neuropixels` module and `StreamFormat` variants for common acquisition systems.
- `StreamConfig`, `ChannelConfig`, `ChannelUnit`, `SamplePacket` and `StreamError`.

### Changed

- Real `no_std` filter design added in the Phase 1 DSP work.
- Stream enhancements and expanded Neuropixels support.

### Known gaps

- The Neuropixels frame parser is a simplified implementation.
