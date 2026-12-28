# tpt-cerebrum-nexus

Macro-scale connectomics for [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). It turns diffusion and functional MRI into region-to-region networks: tractography for structural connectivity, functional connectivity for activity correlations, and the graph metrics that describe the resulting networks.

## Status

Phase 1. Configuration types, result types and the connectivity pipeline are in place, and the API exposes them at `/connectome/tractography` and `/connectome/functional-connectivity`. Functional-connectivity edges carry a t-test p-value for their correlation; see [Known limitations](#known-limitations).

## What it provides

**Tractography** (`TractographyConfig`, `TractographyAlgorithm`, `TractographyResult`, `BundleInfo`)

- Algorithms: `Ifod2`, `SdStream`, `TensorDet`, `TensorProb`.
- Orchestration of the MRtrix3 tools runs through containers, as the project's deployment design specifies.
- Bundle segmentation and white-matter integrity quantification, as the crate docs describe. `BundleInfo` describes each bundle.

**Functional connectivity** (`FunctionalConnectivityConfig`, `FcMethod`, `FunctionalConnectivityResult`, `DynamicFunctionalConnectivity`)

- Methods: `Pearson`, `Partial`, `Tangent`, `Coherence`, `MutualInformation`.
- Static connectivity matrices, plus a dynamic (time-resolved) variant.
- Edges are kept when the absolute connectivity weight exceeds 0.1.

**Graph metrics.** Small-worldness, modularity and rich-club coefficient, shared with [`tpt-cerebrum-connectome-store`](../tpt-cerebrum-connectome-store/README.md).

**Other types.** `NexusModule` is the entry point. The `signal` and `container` submodules hold the helpers for those steps. `NexusError` is the error type.

## Dependencies

- Workspace: `tpt-cerebrum-core`, `-connectome-store`, `-capability`, `-audit`.
- External: `tpt-math-linalg-dense`, `sprs`, `petgraph`, `chrono`, `uuid`, `tokio`, `tracing`.

## Testing

```bash
cargo test -p tpt-cerebrum-nexus
```

Property tests use `proptest`.

## Known limitations

- **Edge p-values are uncorrected.** Each stored edge gets a two-sided t-test p-value for its correlation: Pearson uses df = n − 2, and partial correlation uses df = n − nodes. No multiple-comparison correction is applied, and autocorrelation in the time series is not accounted for, so treat small p-values as exploratory.
- **Container dependency.** Tractography needs the MRtrix3 tools in their containers. The crate does not ship them.
- **Thresholding.** The fixed 0.1 weight cut-off decides which edges are stored. Results depend on it, and it is not configurable in this version.

## Related

- [`tpt-cerebrum-dicom`](../tpt-cerebrum-dicom/README.md): parses and aligns the input volumes.
- [`tpt-cerebrum-connectome-store`](../tpt-cerebrum-connectome-store/README.md): stores the networks this crate produces.
- [`tpt-cerebrum-pathos`](../tpt-cerebrum-pathos/README.md) and [`tpt-cerebrum-simulacrum`](../tpt-cerebrum-simulacrum/README.md): use these networks for disease and simulation models.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
