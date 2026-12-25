# tpt-cerebrum-cytos

Cellular, molecular and spatial biology for [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). It ingests single-cell RNA-seq and spatial transcriptomics, annotates cell types, and links brain regions to the cells and genes they contain.

## Status

Phase 2. The data model, the pure-Rust interchange readers and the cross-scale queries are in place. Only some spatial formats have parsers. See [Known limitations](#known-limitations).

## Parsing strategy

Real `.h5ad` (AnnData) and `.h5` (10x) files are HDF5 containers, and parsing them needs a system HDF5 installation.

- **Default build.** The `interchange` module reads a flat JSON or CSV representation that Scanpy or CellRanger can export. It is pure Rust, and it builds without system libraries.
- **`hdf5` feature.** Enables direct `.h5ad` and `.h5` reading through the `hdf5` crate. Requires HDF5 on the system.

Both paths fill the same in-memory model, so storage, the cross-scale join and gene-expression queries behave the same either way.

## What it provides

| Item                                  | Purpose                                                      |
|---------------------------------------|--------------------------------------------------------------|
| `CytosModule`                         | Entry point for ingestion, annotation and queries            |
| `ScRnaSeqData`                        | Single-cell expression data                                  |
| `SpatialTranscriptomicsData`          | Spatial expression: spot coordinates, barcodes, tissue image, scale factors |
| `SpatialFormat`                       | `Visium`, `Merfish`, `Seqfish`, `SlideSeq`, `StereoSeq`, `Custom` |
| `CellAnnotation`, `CellAnnotationResult` | Cell-type calls                                        |
| `GeneMapping`                         | Gene-symbol mapping, normalised through `tpt-cerebrum-harmonize` |
| `CrossScaleTarget`                    | `CellTypes`, `GeneExpression`, `SpatialSpots`               |
| `CrossScaleResult`                    | Result of a cross-scale query                                |
| `interchange` module                  | JSON and CSV readers (default build)                         |
| `scanpy` module                       | Scanpy-based annotation orchestration                        |
| `CytosError`                          | Error type                                                   |

## Dependencies

- Workspace: `tpt-cerebrum-core`, `-connectome-store`, `-capability`, `-audit`, `-harmonize`.
- External: `csv`, `ndarray`, `nalgebra`, `serde_json`, `chrono`, `uuid`, `tokio`, and optionally `hdf5` 0.8.

## Testing

```bash
cargo test -p tpt-cerebrum-cytos
```

Golden-file tests use synthetic interchange files. To build and test the HDF5 path (requires a system HDF5 install):

```bash
cargo test -p tpt-cerebrum-cytos --features hdf5
```

## Known limitations

- **Only Visium and MERFISH are parsed.** Requesting `Seqfish`, `SlideSeq`, `StereoSeq` or `Custom` returns a "not yet implemented" error.
- **HDF5 needs a system install.** The `hdf5` feature will not build without HDF5 available.
- **Gene and cell-type names go through harmonization.** The built-in tables in `tpt-cerebrum-harmonize` are a curated subset, so check the mapping output before comparing datasets.

## Related

- [`tpt-cerebrum-harmonize`](../tpt-cerebrum-harmonize/README.md): normalises gene symbols and cell-type labels.
- [`tpt-cerebrum-connectome-store`](../tpt-cerebrum-connectome-store/README.md): stores the macro-to-micro graph that cross-scale queries traverse.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
