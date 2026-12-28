# tpt-cerebrum-dicom

Ingestion front end for volumetric neuroimaging in [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). It parses NIfTI and DICOM files, extracts their metadata, checks that each file is usable, and quarantines the ones that are not. It also aligns volumes to the MNI152 template space and can deface NIfTI volumes.

## Scope

This crate does parsing and metrology. It does not perform nonlinear spatial normalization, which warps a subject onto MNI152. That step belongs to `fMRIPrep` or `FreeSurfer`, run through container orchestration. What this crate provides is the affine alignment that the file's own header determines:

- **NIfTI**: `sform` or `qform`.
- **DICOM**: `ImagePositionPatient` and `ImageOrientationPatient`.

The alignment is expressed relative to the MNI152 template affine.

## Status

Phase 1. NIfTI and DICOM ingestion work. MINC is detected but not parsed. See [Known limitations](#known-limitations).

## What it provides

| Item                                 | Purpose                                                                 |
|--------------------------------------|-------------------------------------------------------------------------|
| `parse(path)`                        | Detects the format and returns `VolumeMetadata`                         |
| `parse_nifti(path)`, `parse_dicom(path)` | Format-specific parsers                                             |
| `validate(&VolumeMetadata)`          | Checks a parsed volume. Returns `Result<(), String>`                    |
| `ingest(path, quarantine_dir)`       | Parse, validate, then return `IngestOutcome::Accepted` or `Quarantined` |
| `mni152_template_affine(voxel_sizes_mm)` | The MNI152 template affine for the given voxel sizes                |
| `ImageFormat`                        | `Nifti`, `Dicom`, `Mino` (MINC)                                         |
| `VolumeDataType`                     | `Uint8`, `Int16`, `Int32`, `Float32`, `Float64`, `Other`               |
| `deface` module                      | `DefaceConfig`, `DefaceReport`, `deface_nifti_file` for removing facial features from NIfTI volumes |
| `DicomError`                         | Error type                                                              |

Quarantining means a malformed file is kept out of the store and set aside in `quarantine_dir`, so it can be inspected instead of silently entering the data.

## Usage

```rust
use std::path::Path;
use tpt_cerebrum_dicom::{ingest, parse};

let meta = parse(Path::new("sub-01_T1w.nii.gz"))?;
let outcome = ingest(Path::new("sub-01_T1w.nii.gz"), Some(Path::new("quarantine")))?;
```

`parse` returns the metadata without touching the store. `ingest` is the path the platform uses, because it applies validation before a file is accepted.

## Dependencies

- Workspace: none.
- External: `nifti` 0.5, `dicom` 0.10, `tpt-math-linalg-fixed`, `ndarray`, `image` 0.24, `chrono`, `uuid`, `tokio`, `parking_lot`.

## Testing

```bash
cargo test -p tpt-cerebrum-dicom
```

Property tests use `proptest`.

## Known limitations

- **MINC is not supported.** `parse` returns an `UnsupportedFormat` error for `.mnc` files. Convert them to NIfTI first with `mnc2nii` or `c3d`.
- **No nonlinear normalization.** The alignment is affine only. Do not use it where a warp to MNI152 is required.

## Related

- [`tpt-cerebrum-volumetric`](../tpt-cerebrum-volumetric/README.md): stores the volumes this crate accepts.
- [`tpt-cerebrum-nexus`](../tpt-cerebrum-nexus/README.md): consumes diffusion data for tractography.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
