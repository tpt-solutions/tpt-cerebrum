# tpt-cerebrum-chronos

Electrophysiology and temporal dynamics for [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum): ingestion of high-density recordings, spike sorting, local field potential (LFP) spectral analysis, event-related potentials (ERPs) and cross-frequency coupling.

## Status

Phase 1. The spike-sorting, spectral and ERP pipelines run on the CPU and are exposed through the API's `/ephys/*` routes. The GPU backend is not implemented; see [Known limitations](#known-limitations).

## What it provides

**Spike sorting**

1. Threshold peak detection on the raw trace, with an option to detect negative peaks and a refractory period.
2. Waveform extraction around each peak, using pre- and post-spike windows in milliseconds.
3. PCA feature extraction.
4. Clustering into units. Every method except `TemplateMatching` uses k-means in feature space. `TemplateMatching` seeds templates from k-means, then assigns spikes by normalized cross-correlation.
5. Per-unit summaries and quality metrics.

**LFP analysis.** Power spectral density (`compute_psd`), coherence between two signals (`compute_coherence`) and a comodulogram for phase-amplitude coupling (`compute_comodulogram`).

**ERP extraction.** Epoch-and-average around event times (`epoch_and_average`), with `extract_erp` as the async entry point.

| Item                              | Purpose                                                            |
|-----------------------------------|--------------------------------------------------------------------|
| `ChronosModule`                   | Entry point. With a core attached it verifies capabilities and reads the time-series store. The `detached`, `detached_lfp` and `detached_erp` constructors run the numeric helpers without a store |
| `SpikeSorter`                     | `new(SpikeSortingConfig)`, then `sort(values, timestamps)`          |
| `SpectralAnalyzer`                | `new(LfpAnalysisConfig)`, then `compute_psd`, `compute_coherence`   |
| `SpikeSortingConfig`             | Sample rate, thresholds, windows, method, backend, cluster count     |
| `SpikeSortingMethod`              | `Threshold`, `TemplateMatching`, `KlustaKwik`, `Mountainsort`, `SpykingCircus` |
| `SortingBackend`                  | `Cpu`, `CpuParallel`, `Cuda`                                        |
| `SpikeSortingResult`, `UnitInfo`  | Sorting output: units, spike times, quality metrics                 |
| `LfpAnalysisConfig`               | Parameters for spectral analysis                                    |
| `PowerSpectralDensity`, `CoherenceResult`, `PhaseAmplitudeCoupling`, `LfpAnalysisResult` | Spectral outputs |
| `ErpConfig`, `ErpResult`, `ErpComponent`, `EpochAverage` | ERP configuration and outputs                        |
| `ChronosError`                    | Error type                                                          |

## Usage

```rust
use tpt_cerebrum_chronos::{SpikeSorter, SpikeSortingConfig, SpikeSortingMethod};

let config = SpikeSortingConfig {
    method: SpikeSortingMethod::TemplateMatching,
    ..Default::default()
};
let sorter = SpikeSorter::new(config);
let units = sorter.sort(&samples, &timestamps)?;
```

Set the other `SpikeSortingConfig` fields from your recording (sample rate, threshold, window lengths). Check `src/lib.rs` for their names and defaults. `samples` is `&[f32]` and `timestamps` is `&[i64]`.

## Dependencies

- Workspace: `tpt-cerebrum-core`, `-tsdb`, `-stream`, `-capability`, `-audit`.
- External: `ndarray`, `nalgebra`, `rustfft`, `ahash`, `chrono`, `uuid`, `tokio`.

## Testing

```bash
cargo test -p tpt-cerebrum-chronos
```

Property tests use `proptest`.

## Known limitations

- **No GPU path.** `SortingBackend::Cuda` logs a warning and falls back to `CpuParallel`. The warning refers to a `gpu` feature that this crate does not define, so enabling a feature will not change the behaviour.
- **Only `TemplateMatching` has its own algorithm.** `KlustaKwik`, `Mountainsort` and `SpykingCircus` run the same k-means clustering as `Threshold`. Choosing them does not run those algorithms.
- Results depend on the spike-detection threshold and window settings, which must match the recording's sample rate and units.

## Related

- [`tpt-cerebrum-tsdb`](../tpt-cerebrum-tsdb/README.md): stores the raw channels this crate reads.
- [`tpt-cerebrum-stream`](../tpt-cerebrum-stream/README.md): edge-side filtering and spike detection on live streams.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
