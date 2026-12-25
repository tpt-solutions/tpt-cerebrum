# tpt-cerebrum-stream

A `no_std`, allocation-free real-time parser for brain-computer-interface, EEG, ECoG and Neuropixels streams in [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). It runs at the edge, on the device that digitizes the signal, before data reaches the host.

## Status

Phase 1. The filters, ring buffer, wire protocol and processor are implemented. One parser is documented in the source as simplified. See [Known limitations](#known-limitations).

## Feature flags

| Feature | Default | Effect                                                                  |
|---------|---------|-------------------------------------------------------------------------|
| `std`   | on      | Enables the std-only parts. Without it, the crate is `#![no_std]`        |

## What it provides

- **Filters.** `FirFilter<N>` and `IirFilter<N>` with `FilterCoefficients<N>`. Coefficients are fixed at compile time, so the filter does not allocate. The `filter_design` module builds coefficients.
- **Ring buffer.** `RingBuffer<T, N>`, a fixed-capacity queue with a bounded time per operation, which the design takes from `tpt-embedded-core`.
- **Stream processing.** `StreamProcessor<N_CHANNELS, BUFFER_SIZE>` combines filters, buffering and spike detection for a fixed channel count.
- **Spikes.** `SpikeEvent` and the `spike_sorting` module, with a threshold or template-matching approach.
- **Wire protocol.** The `wire_protocol` module and `buffered_transfer` define the host-device format for chunked transfer.
- **Probe support.** The `neuropixels` module parses Neuropixels frames.
- **Configuration.** `StreamConfig`, `ChannelConfig`, `ChannelUnit` (`Microvolts`, `Millivolts`, `Volts`, `Digital`) and `StreamFormat` (`Neuropixels`, `OpenEphys`, `IntanRhd`, `Blackrock`, `TptBinary`, `Generic`).
- **Samples.** `SamplePacket` carries a timestamped block of samples.
- **Errors.** `StreamError`.

## Building

The project README's no_std build for an embedded target:

```bash
cargo build --package tpt-cerebrum-stream --target thumbv7em-none-eabihf --no-default-features
```

The project README also excludes this crate from the default workspace build. Build it on its own, with the command above, when you target a device.

## Usage

```rust
use tpt_cerebrum_stream::{FirFilter, FilterCoefficients};
```

Build coefficients for your sample rate and band, then feed samples through the filter one at a time. Check `src/lib.rs` for the constructor signatures and the `StreamProcessor` const parameters.

## Dependencies

- Workspace: none.
- External: `heapless`, `embedded-hal`, `embassy-sync`, `postcard`, `zerocopy`, `bytemuck`, `ndarray`, `rustfft`, `num-traits`, `num-complex`, `serde-big-array`, `crc32fast`, `bincode`, `serde`, `serde_json`, `chrono`, `uuid`, `thiserror`, `anyhow`.

Several of these are heavier than a typical embedded dependency set. Check each one against your target's `no_std` support before you ship firmware.

## Testing

```bash
cargo test -p tpt-cerebrum-stream
```

Property tests use `proptest`. The end-to-end tests in [`tpt-cerebrum-e2e`](../tpt-cerebrum-e2e/README.md) run the edge filter stage against a synthetic channel.

## Known limitations

- **Simplified Neuropixels parser.** The frame parser is marked as simplified in the source. It assumes 16-bit samples and divides the payload by the channel and shank counts. Check it against your probe's frame layout before relying on it.
- **Dependency footprint.** Some dependencies are not designed for bare-metal targets. Confirm each one builds for your target in `no_std` mode.

## Related

- [`tpt-cerebrum-tsdb`](../tpt-cerebrum-tsdb/README.md): stores the data this crate forwards to the host.
- [`tpt-cerebrum-chronos`](../tpt-cerebrum-chronos/README.md): host-side spike sorting and spectral analysis.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
