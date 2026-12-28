//! End-to-end pipeline tests for Phase 1 data planes.
//!
//! Run with `cargo test -p tpt-cerebrum-e2e`.

use time::{Duration, OffsetDateTime};
use tempfile::tempdir;
use tpt_cerebrum_connectome_store::{ConnectomeBuilder, EdgeType};
use tpt_cerebrum_dicom::{parse_nifti, validate, ImageFormat, VolumeDataType};
use tpt_cerebrum_stream::filter_design::butterworth_bandpass;
use tpt_cerebrum_stream::{FilterCoefficients, FirFilter};
use tpt_cerebrum_tsdb::{ChannelMetadata, ChannelType, TimeSeriesDb, TsdbConfig};
use tpt_math_linalg_dense::DMatrix;

/// Build a minimal, valid little-endian NIfTI-1 file in memory (mirrors the
/// `tpt-cerebrum-dicom` golden fixture) so the test needs no external dataset.
fn write_synthetic_nifti(
    path: &std::path::Path,
    dims: [u16; 4],
    pixdim: [f32; 4],
    srow: [[f32; 4]; 3],
) {
    let mut header = vec![0u8; 352];
    header[0..4].copy_from_slice(&348i32.to_le_bytes());
    let mut dim = [0u16; 8];
    dim[0] = 3;
    dim[1..4].copy_from_slice(&dims[..3]);
    for (i, &d) in dim.iter().enumerate() {
        let off = 40 + i * 2;
        header[off..off + 2].copy_from_slice(&d.to_le_bytes());
    }
    header[70..72].copy_from_slice(&16i16.to_le_bytes());
    header[72..74].copy_from_slice(&32i16.to_le_bytes());
    let mut pd = [0f32; 8];
    pd[0] = if pixdim[0] == 0.0 { 1.0 } else { pixdim[0] };
    pd[1..4].copy_from_slice(&pixdim[1..4]);
    for (i, &v) in pd.iter().enumerate() {
        let off = 76 + i * 4;
        header[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }
    header[252..254].copy_from_slice(&4i16.to_le_bytes());
    header[254..256].copy_from_slice(&4i16.to_le_bytes());
    for (row, base) in [(0, 280), (1, 296), (2, 312)] {
        for (col, &v) in srow[row].iter().enumerate() {
            let off = base + col * 4;
            header[off..off + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
    header[108..112].copy_from_slice(&352i32.to_le_bytes());
    header[344..348].copy_from_slice(b"n+1\0");

    let n: usize = dims[..3].iter().map(|&d| d as usize).product();
    let mut data = vec![0u8; n * 4];
    for (i, b) in data.chunks_mut(4).enumerate() {
        b.copy_from_slice(&(i as f32).to_le_bytes());
    }

    let mut f = std::fs::File::create(path).unwrap();
    use std::io::Write;
    f.write_all(&header).unwrap();
    f.write_all(&data).unwrap();
}

/// Phase 1 data plane 1: raw EEG/ECoG → edge-parsed → stored in `tsdb` → queryable.
#[tokio::test]
async fn e2e_ephys_stream_to_tsdb() {
    // 1. Edge-side no_std filtering: band-pass a synthetic 1 kHz channel so the
    //    "edge-parsed" stage is genuinely exercised, not just stubbed.
    let coeffs: FilterCoefficients<8> = butterworth_bandpass::<8>(8.0, 45.0, 1000.0, 2);
    let mut fir = FirFilter::<8>::new(coeffs);
    let raw: Vec<f32> =
        (0..200).map(|i| (i as f32 * 0.3).sin() + (i as f32 * 0.05).sin()).collect();
    let mut filtered = vec![0.0f32; raw.len()];
    fir.process_block(&raw, &mut filtered);
    assert!(filtered.iter().any(|v| *v != 0.0), "FIR filter must produce output");

    // 2. Ingest the (filtered) samples into the high-frequency TSDB.
    // Fresh directory per run: the default config writes to ./data/tsdb, which persists
    // across runs and made this test fail on its second run.
    let tsdb_dir = tempdir().unwrap();
    let db = TimeSeriesDb::new(TsdbConfig {
        data_dir: tsdb_dir.path().to_path_buf(),
        ..TsdbConfig::default()
    })
    .await
    .unwrap();
    db.register_channel(ChannelMetadata {
        id: "ch_0".to_string(),
        name: "Fz".to_string(),
        unit: "uV".to_string(),
        sample_rate: 1000.0,
        channel_type: ChannelType::Eeg,
        montage: Some("10-20".to_string()),
        location: None,
        custom: Default::default(),
    })
    .unwrap();

    let subject = "sub-e2e-001".to_string();
    let session = "ses-01".to_string();
    let session_handle = db.start_write(subject.clone(), session.clone()).unwrap();
    let base_ns = i64::try_from(OffsetDateTime::now_utc().unix_timestamp_nanos()).unwrap();
    let timestamps: Vec<i64> = (0..200).map(|i| base_ns + i as i64 * 1_000_000).collect();
    session_handle.write("ch_0", &timestamps, &filtered).unwrap();
    session_handle.commit().unwrap();

    // 3. Queryability: the stored series must round-trip exactly through the engine.
    let start = OffsetDateTime::now_utc() - Duration::seconds(60);
    let end = OffsetDateTime::now_utc() + Duration::seconds(60);
    let result = db
        .query(&subject, &session, &["ch_0".to_string()], start, end, false)
        .await
        .expect("query must succeed");
    let (stored_ts, stored_vals) =
        result.get_channel("ch_0").expect("channel data must be queryable");
    assert_eq!(stored_ts.len(), 200);
    assert_eq!(stored_vals.len(), 200);
    for (a, b) in stored_vals.iter().zip(filtered.iter()) {
        assert!((a - b).abs() < 1e-3, "stored value must match ingested value");
    }

    assert!(db.get_channel("ch_0").is_some(), "channel must be registered after ingest");
    assert_eq!(db.list_channels().len(), 1);
}

/// Phase 1 data plane 2: raw DTI/fMRI → parsed → tractography matrix →
/// connectome-store → graph metrics + traversal queryable.
#[test]
fn e2e_dti_to_connectome_metrics() {
    // 1. Parse a raw volumetric image (synthetic NIfTI standing in for DTI/fMRI).
    let dir = tempdir().unwrap();
    let path = dir.path().join("synthetic_dti.nii");
    write_synthetic_nifti(
        &path,
        [4, 4, 4, 0],
        [1.0, 2.0, 2.0, 2.0],
        [[2.0, 0.0, 0.0, -90.0], [0.0, 2.0, 0.0, -126.0], [0.0, 0.0, 2.0, -72.0]],
    );
    let meta = parse_nifti(&path).expect("DTI volume must parse");
    assert_eq!(meta.format, ImageFormat::Nifti);
    assert_eq!(meta.data_type, VolumeDataType::Float32);
    assert!(validate(&meta).is_ok(), "parsed volume must pass validation");

    // 2. Tractography (orchestrated externally in production) yields a structural
    //    connectivity matrix; here we synthesize a deterministic one keyed to the
    //    same regions the connectome-store will hold.
    let mut builder = ConnectomeBuilder::new();
    builder.add_schaefer_regions(20).unwrap();
    let node_ids = builder.region_node_ids();
    let n = node_ids.len();
    assert_eq!(n, 20);

    // deterministic structural weight: nearby parcels more strongly connected
    let matrix = DMatrix::<f32>::from_fn(n, n, |i, j| {
        if i == j {
            0.0
        } else {
            ((i as f32 - j as f32).abs() / n as f32).clamp(0.05, 1.0)
        }
    });
    builder.add_structural_connectivity(&matrix, &node_ids).unwrap();
    let store = builder.build();

    // 3. Store must reflect the ingested connectivity, and graph metrics must be
    //    computable + queryable.
    assert!(store.node_count() >= n);
    assert!(store.edge_count() > 0, "connectome must contain structural edges");

    let metrics = store.compute_metrics().expect("metrics must compute");
    assert!(metrics.small_worldness.is_finite() && metrics.small_worldness > 0.0);
    assert!(metrics.modularity.is_finite());
    assert!(metrics.rich_club_coefficient.is_finite());

    // 4. Traversal queryability: a node's neighbors are reachable through the store.
    let neighbors = store
        .get_neighbors(&node_ids[0], Some(EdgeType::StructuralTract))
        .expect("neighbor query must succeed");
    assert!(!neighbors.is_empty(), "region 0 must have structural neighbors");
}
