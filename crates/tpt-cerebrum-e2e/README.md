# tpt-cerebrum-e2e

End-to-end integration tests for the tpt-cerebrum Phase 1 data pipeline. This crate has no library logic of its own. Its tests run real data through several crates together, so a break at any stage shows up here.

## Data planes covered

1. **Electrophysiology.** Raw EEG or ECoG is parsed at the edge by [`tpt-cerebrum-stream`](../tpt-cerebrum-stream/README.md), stored in [`tpt-cerebrum-tsdb`](../tpt-cerebrum-tsdb/README.md), and then queried. The test band-pass filters a synthetic 1 kHz channel on the edge side, so the edge-parsing stage is exercised rather than stubbed.
2. **Structural and diffusion imaging.** A DTI or fMRI volume is parsed by [`tpt-cerebrum-dicom`](../tpt-cerebrum-dicom/README.md), turned into a connectivity matrix, stored in [`tpt-cerebrum-connectome-store`](../tpt-cerebrum-connectome-store/README.md), and then checked through graph metrics.

The tests do not use [`tpt-cerebrum-core`](../tpt-cerebrum-core/README.md), because that crate needs a live PostgreSQL. This keeps the suite runnable in CI without external services.

## Running

```bash
cargo test -p tpt-cerebrum-e2e
```

No database, object store or network service is needed.

## Dependencies

- Workspace: `tpt-cerebrum-stream`, `-tsdb`, `-dicom`, `-connectome-store`, `-pathos`.
- External: `tpt-math-linalg-dense`, `tempfile`, `chrono`, `tokio` (`macros` and `rt-multi-thread`).

## Known limitations

- **Synthetic input for the edge stage.** The filter test uses a synthetic channel. It checks that the pipeline runs end to end, not signal quality on real recordings.
- **No database or network.** Storage in these tests is local and temporary. Behaviour that needs PostgreSQL or an object store is outside this suite.

## Adding a test

Put new cross-crate scenarios in `tests/`. Keep unit tests in the crate they cover. A test belongs here only when it needs more than one crate to run.

## Related

- [Project TODO](https://github.com/tpt-solutions/tpt-cerebrum/blob/master/TODO.md): the Phase 1 checklist these tests back.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
