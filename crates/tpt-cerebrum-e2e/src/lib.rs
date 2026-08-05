//! Integration test harness for the tpt-cerebrum Phase 1 pipeline.
//!
//! This crate holds the cross-crate end-to-end tests (no `src` logic of its own)
//! covering the two data planes called out in `TODO.md`:
//!
//! 1. Raw EEG/ECoG → edge-parsed (`tpt-cerebrum-stream`) → stored in
//!    `tpt-cerebrum-tsdb` → queryable.
//! 2. Raw DTI/fMRI volume → parsed (`tpt-cerebrum-dicom`) → tractography
//!    connectivity matrix → stored in `tpt-cerebrum-connectome-store` →
//!    graph metrics queryable.
//!
//! These tests deliberately avoid `tpt-cerebrum-core` (which requires a live
//! Postgres) so they run in CI without external services.
