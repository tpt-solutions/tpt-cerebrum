# tpt-cerebrum-volumetric

Object storage for volumetric neuroimaging in [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). Raw NIfTI, DICOM and Zarr volumes are stored in an S3-compatible bucket (MinIO in the project's Compose setup), with checksums written on upload, a fixed key layout, and sub-volume reads for chunked Zarr data.

## Status

Phase 1. Upload, download, metadata and key layout are implemented. The NIfTI-to-Zarr conversion path is **not** complete, and it currently writes placeholder data. See [Known limitations](#known-limitations) before using `convert_to_zarr`.

## What it provides

- **Raw object storage.** `upload` stores a volume and its metadata. `download` retrieves it to a local path. `get_metadata` and `list_objects` (filtered by subject and optional session) read the metadata back.
- **Checksums.** `compute_checksum` computes the digest the crate uses for checksum-on-write, as the crate docs describe.
- **Zarr.** `convert_to_zarr` builds a chunked Zarr array (format 2) for a stored volume, and `read_subvolume` reads part of it without fetching the whole volume.
- **Key layout.** `BucketLayout` produces the object keys: `raw_key`, `raw_meta_key`, `zarr_root`, `zarr_array_meta_key`, `zarr_chunk_key`, `zarr_meta_key`. Keys are partitioned by subject and session.

| Item                            | Purpose                                                              |
|---------------------------------|----------------------------------------------------------------------|
| `VolumetricStore`               | The store. `new(VolumetricConfig).await` connects to the bucket      |
| `VolumetricConfig`              | Bucket, endpoint and Zarr chunk and compression settings             |
| `VolumetricMetadata`            | Per-volume metadata: subject, session, format, shape                 |
| `VolumetricFormat`              | `Nifti`, `NiftiGz`, `Dicom`, `DicomDir`, `Minc`, `Zarr`              |
| `ZarrArrayMetadata`, `ZarrCompressor` | Zarr array description and compressor                         |
| `BucketLayout`                  | Key-layout helpers                                                   |
| `VolumetricError`               | Error type                                                           |

## Configuration

`VolumetricConfig` holds the bucket and endpoint settings, and `VolumetricConfig::default()` provides defaults. The project README lists `MINIO_*` environment variables for MinIO, but no code in this workspace reads them. Set the endpoint and credentials through `VolumetricConfig` until that is wired up.

## Usage

```rust
use tpt_cerebrum_volumetric::{VolumetricConfig, VolumetricStore};
use std::path::Path;

let store = VolumetricStore::new(VolumetricConfig::default()).await?;
let meta = store.get_metadata("object-id");
store.download("object-id", Path::new("out.nii.gz")).await?;
```

Build `VolumetricConfig` from your environment. Check `src/lib.rs` for its fields.

## Dependencies

- Workspace: none.
- External: `object_store` 0.10, `aws-config`, `aws-sdk-s3`, `zip` 0.6, `nifti`, `dicom`, `zstd`, `lz4_flex`, `flate2`, `blake3`, `sha2`, `hex`, `tempfile`, `tokio`, `bytes`.

## Testing

```bash
cargo test -p tpt-cerebrum-volumetric
```

Property tests use `proptest`.

## Known limitations

- **Zarr conversion writes placeholder data.** `convert_to_zarr` creates the array metadata and chunks, but it fills them with zeros instead of the decoded NIfTI voxels. The NIfTI read is commented out in the source. Do not use the Zarr output as a derivative of the raw volume until this is fixed.
- **MINC is not implemented.** The `Minc` format is declared. Converting `.mnc` files to NIfTI first is the workaround.
- **Parts of the DICOM and NIfTI metadata code are simplified.** DICOM series metadata parsing and NIfTI affine extraction are marked as simplified in the source. Verify the affine on a known volume before relying on it for spatial work.
- **Sub-volume reads are simplified.** The source notes that a full implementation would handle chunk boundaries, so check results at chunk edges.

## Related

- [`tpt-cerebrum-dicom`](../tpt-cerebrum-dicom/README.md): parses and validates the volumes this crate stores.
- [`tpt-cerebrum-core`](../tpt-cerebrum-core/README.md): records the volume metadata in the relational layer.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
