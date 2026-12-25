# tpt-cerebrum-tsdb

A custom, high-frequency, columnar time-series engine for electrophysiology in [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). It is built for multi-channel waveform data, at the scale of millions of samples per second, with channel-major storage so that queries for a subset of channels read only those channels.

## Status

Phase 1. Append-only chunked ingest, time-range and channel-subset queries, aggregates and several compression codecs are implemented. The Gorilla-style codec is simplified. Percentiles use the nearest-rank method. See [Known limitations](#known-limitations).

## Design

- **Channel-major layout.** Each channel's samples are stored together, so channel-subset scans read only what they need.
- **Chunked, append-only writes.** `start_write` opens a `WriteSession`, which takes samples with `write` and stores them with `commit`.
- **Flush and compaction policy.** Configured through `TsdbConfig`.
- **Time-range and channel queries.** `query` returns raw samples. `query_aggregate` returns downsampled views.

## What it provides

| Item                            | Purpose                                                              |
|---------------------------------|----------------------------------------------------------------------|
| `TimeSeriesDb`                  | The database: register channels, write, query, stats                 |
| `TsdbConfig`                    | Data directory, chunking and flush policy                            |
| `WriteSession`                  | Buffered writes for one subject and session. `write` then `commit`   |
| `TimeSeriesChunk`, `ChannelData`| Storage and in-memory forms of a chunk                              |
| `ChannelMetadata`, `ChannelType`| Channel descriptors: `Eeg`, `Ecog`, `Spike`, `Lfp`, `Emg`, `Ecg`, `Accelerometer`, `Custom` |
| `QueryResult`                   | Raw samples for a query                                              |
| `AggregateView`, `AggregationType` | Downsampled view: `Mean`, `Min`, `Max`, `StdDev`, `Rms`, `Percentile` |
| `CompressionType`               | `None`, `Lz4`, `Zstd`, `Snap`, `Delta`, `Gorilla`, `PhysioDelta`     |
| `compression` module            | LZ4, Zstd and Snappy codecs, with their compress and decompress functions |
| `TsdbStats`                     | Counts and sizes for monitoring                                      |
| `TsdbError`                     | Error type                                                           |

## Usage

```rust
use tpt_cerebrum_tsdb::{TimeSeriesDb, TsdbConfig};

let db = TimeSeriesDb::new(TsdbConfig::default()).await?;
db.register_channel(channel_metadata)?;

let mut session = db.start_write("subject-1".into(), "session-1".into())?;
session.write("ch-01", &timestamps, &values)?;
session.commit()?;
```

Build `channel_metadata` with a `ChannelMetadata` value. Check `src/lib.rs` for its fields and for the `TsdbConfig` defaults.

## Dependencies

- Workspace: none.
- External: `object_store`, `lz4_flex`, `zstd` 0.12, `snap`, `blake3`, `crossbeam`, `dashmap`, `parking_lot`, `bytes`, `bincode`, `postcard`, `zerocopy`, `bytemuck`, `tokio`, `tracing`.

## Testing

```bash
cargo test -p tpt-cerebrum-tsdb
```

Regression tests cover the duration-triggered flush and the zero-width aggregation window. Property tests use `proptest`, and benchmarks use `criterion`.

## Known limitations

- **Percentile uses nearest rank.** `AggregationType::Percentile(p)` returns the smallest value in the window at or above rank `ceil(p/100 * n)`, with no interpolation. Other definitions, such as linear interpolation, give slightly different values.
- **Gorilla-style codec is simplified.** The codec uses delta-of-delta for timestamps and XOR for values, but it is not the full Gorilla scheme. Verify round-trips on your data before relying on it for storage.
- **Compression choice matters for raw data.** Pick the codec for each channel type and measure the ratio and read speed on real recordings before settling on one.

## Related

- [`tpt-cerebrum-stream`](../tpt-cerebrum-stream/README.md): edge-side parser that feeds this database.
- [`tpt-cerebrum-chronos`](../tpt-cerebrum-chronos/README.md): reads channels from this database for spike sorting and spectral analysis.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
