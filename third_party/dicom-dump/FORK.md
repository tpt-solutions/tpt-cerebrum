# dicom-dump (local fork)

This is a copy of `dicom-dump` 0.10.0 from crates.io (MIT OR Apache-2.0), used through
`[patch.crates-io]` in the workspace `Cargo.toml`.

The only change: colour output is removed. `owo-colors` (which enables
`supports-color`, an Apache-2.0-only crate) is no longer a dependency. `ColorMode` is
still accepted, but the dump is always plain text. Nothing in tpt-cerebrum calls the
dump API; the crate is pulled in by the `dicom` crate, which has no way to disable it.
