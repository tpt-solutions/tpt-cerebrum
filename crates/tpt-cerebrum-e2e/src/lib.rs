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

#[cfg(test)]
use tempfile::tempdir;
#[cfg(test)]
use time::OffsetDateTime;
#[cfg(test)]
use tpt_cerebrum_connectome_store::{ConnectomeBuilder, ConnectomeStore};
#[cfg(test)]
use tpt_cerebrum_pathos::diffusion;
#[cfg(test)]
use tpt_cerebrum_tsdb::{ChannelMetadata, ChannelType, TimeSeriesDb, TsdbConfig};
#[cfg(test)]
use tpt_math_linalg_dense::DMatrix;

/// Full-stack load test at target scale (Phase 4 remaining item).
///
/// Exercises both data planes the platform is built on, in one timed run:
/// 1. **Graph + pathology plane** — build a macro-scale (Desikan-Killiany, 68
///    region) connectome, attach a structural connectivity matrix, and run the
///    Phase 4 proteopathy diffusion (`tpt-cerebrum-pathos::diffusion`) over it.
/// 2. **Electrophysiology plane** — ingest a burst of multi-channel, 30 kS/s
///    waveform data into `tpt-cerebrum-tsdb` (the design target from the Phase
///    0 TSDB ADR) and query it back.
///
/// The achieved electrophysiology throughput is printed and asserted against a
/// conservative CI floor; the graph+pathology work is asserted correct.
#[tokio::test]
async fn test_full_stack_load_target_scale() {
    // --- Graph + pathology plane ---
    let mut builder = ConnectomeBuilder::new();
    builder.add_desikan_killiany_regions().unwrap();
    let n = builder.region_node_ids().len();
    let ids = builder.region_node_ids();
    let mat = DMatrix::<f32>::from_fn(n, n, |i, j| {
        if i == j {
            return 0.0;
        }
        let (a, b) = (i.min(j), i.max(j));
        ((a * 31 + b * 17) % 5) as f32 * 0.2
    });
    builder.add_structural_connectivity(&mat, &ids).unwrap();
    let store: ConnectomeStore = builder.build();

    let csr = store.get_structural_csr().unwrap();
    let cfg = diffusion::DiffusionConfig {
        time_steps: 50,
        dt: 1.0,
        diffusion_rate: 0.3,
        clearance_rate: 0.01,
        connectivity_weight: 1.0,
        seed_indices: vec![0],
    };
    let out = diffusion::graph_diffusion(&csr, &cfg);
    assert!(diffusion::is_valid(&out), "pathology burden must be valid");
    assert!((out.final_burden[0] - 1.0).abs() < 1e-5, "seeded region pinned at 1.0");

    // --- Electrophysiology plane at target scale ---
    let dir = tempdir().unwrap();
    let tsdb = TimeSeriesDb::new(TsdbConfig {
        data_dir: dir.path().to_path_buf(),
        chunk_duration_ms: 100,
        ..Default::default()
    })
    .await
    .unwrap();

    const CHANNELS: usize = 32;
    const RATE: i64 = 30_000; // 30 kS/s per channel — design target
    const SECONDS: i64 = 1;
    for c in 0..CHANNELS {
        tsdb.register_channel(ChannelMetadata {
            id: format!("ch{c}"),
            name: format!("Channel {c}"),
            unit: "uV".to_string(),
            sample_rate: RATE as f64,
            channel_type: ChannelType::Eeg,
            ..Default::default()
        })
        .unwrap();
    }

    let session = tsdb.start_write("subject_fs".to_string(), "session_fs".to_string()).unwrap();
    let base_ns = i64::try_from(OffsetDateTime::now_utc().unix_timestamp_nanos()).unwrap();
    let start = std::time::Instant::now();
    for c in 0..CHANNELS {
        let timestamps: Vec<i64> = (0..RATE).map(|s| base_ns + s * 1_000_000_000 / RATE).collect();
        let values = vec![0.5f32; RATE as usize];
        session.write(&format!("ch{c}"), &timestamps, &values).unwrap();
    }
    session.commit().unwrap();
    let elapsed = start.elapsed();

    let total_samples = (CHANNELS as i64 * RATE * SECONDS) as usize;
    let samples_per_sec = total_samples as f64 / elapsed.as_secs_f64();
    println!(
        "full-stack load: {} connectome nodes + pathology, {} ephys samples ({} ch x {} S/s) in {:?} => {:.0} samples/sec",
        n, total_samples, CHANNELS, RATE, elapsed, samples_per_sec
    );
    assert!(
        samples_per_sec >= 50_000.0,
        "ephys ingest throughput {:.0} samples/sec below floor",
        samples_per_sec
    );

    let q_start = OffsetDateTime::now_utc() - time::Duration::seconds(10);
    let q_end = OffsetDateTime::now_utc() + time::Duration::seconds(10);
    let result = tsdb.query("subject_fs", "session_fs", &[], q_start, q_end, false).await.unwrap();
    assert_eq!(result.total_samples(), total_samples, "all ephys samples must round-trip");
}
