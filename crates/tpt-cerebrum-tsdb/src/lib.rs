//! tpt-cerebrum-tsdb: Custom high-frequency time-series engine for electrophysiology
//!
//! This crate implements a purpose-built columnar time-series database optimized for:
//! - Multi-channel high-frequency waveform data (millions of samples/sec)
//! - Channel-major layout for efficient channel-subset queries
//! - Configurable compression (delta encoding, Gorilla-style, domain-specific)
//! - Time-range + channel-subset scan API with downsampled/aggregate views
//! - Append-only chunked ingest with configurable flush/compaction policy

use std::collections::HashMap;
use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ahash::AHashMap;
use anyhow::{Context, Result};
use blake3::Hasher as Blake3Hasher;
use bytes::{Buf, BufMut, Bytes, BytesMut};
use chrono::{DateTime, Utc};
use crossbeam::queue::SegQueue;
use lz4_flex::block::{compress as lz4_block_compress, decompress as lz4_block_decompress};
use parking_lot::{Mutex, RwLock};
use postcard::{from_bytes, to_stdvec};
use serde::{Deserialize, Serialize};
use snap::raw::{Decoder as SnapDecoder, Encoder as SnapEncoder};
use thiserror::Error;
use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::{debug, error, info, warn};
use uuid::Uuid;
use zstd::bulk::{compress as zstd_block_compress, decompress as zstd_block_decompress};

/// Errors for TSDB operations
#[derive(Error, Debug)]
pub enum TsdbError {
    #[error("Channel not found: {0}")]
    ChannelNotFound(String),
    #[error("Chunk not found: {0}")]
    ChunkNotFound(String),
    #[error("Invalid time range: {0}")]
    InvalidTimeRange(String),
    #[error("Invalid argument: {0}")]
    InvalidArgument(String),
    #[error("Compression error: {0}")]
    CompressionError(String),
    #[error("Serialization error: {0}")]
    SerializationError(String),
    #[error("IO error: {0}")]
    IoError(#[from] std::io::Error),
    #[error("Channel already exists: {0}")]
    ChannelExists(String),
    #[error("Configuration error: {0}")]
    ConfigError(String),
}

/// Compression algorithms supported
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompressionType {
    None,
    Lz4,
    Zstd,
    Snap,
    Delta,       // Delta encoding for timestamps
    Gorilla,     // Gorilla-style compression for values
    PhysioDelta, // Domain-specific for physiological waveforms
}

impl Default for CompressionType {
    fn default() -> Self {
        CompressionType::Lz4
    }
}

impl fmt::Display for CompressionType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CompressionType::None => write!(f, "none"),
            CompressionType::Lz4 => write!(f, "lz4"),
            CompressionType::Zstd => write!(f, "zstd"),
            CompressionType::Snap => write!(f, "snap"),
            CompressionType::Delta => write!(f, "delta"),
            CompressionType::Gorilla => write!(f, "gorilla"),
            CompressionType::PhysioDelta => write!(f, "physio_delta"),
        }
    }
}

/// Channel metadata
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelMetadata {
    pub id: String,
    pub name: String,
    pub unit: String,               // e.g., "uV", "mV", "Hz"
    pub sample_rate: f64,           // Samples per second
    pub montage: Option<String>,    // Electrode montage reference
    pub location: Option<[f32; 3]>, // MNI coordinates
    pub channel_type: ChannelType,
    pub custom: AHashMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelType {
    Eeg,
    Ecog,
    Spike,
    Lfp,
    Emg,
    Ecg,
    Accelerometer,
    Custom,
}

impl Default for ChannelMetadata {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            unit: "uV".to_string(),
            sample_rate: 1000.0,
            montage: None,
            location: None,
            channel_type: ChannelType::Eeg,
            custom: AHashMap::new(),
        }
    }
}

/// A time-series chunk - columnar storage for a time range
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeSeriesChunk {
    pub chunk_id: String,
    pub subject_id: String,
    pub session_id: String,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub sample_count: usize,
    pub channels: Vec<ChannelData>,
    pub compression: CompressionType,
    pub checksum: String, // Blake3 of uncompressed data
    pub created_at: DateTime<Utc>,
}

/// Per-channel data within a chunk
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelData {
    pub channel_id: String,
    pub timestamps: Vec<i64>, // Unix nanoseconds (delta-encoded in storage)
    pub values: Vec<f32>,     // Sample values
    pub compression: CompressionType,
    pub compressed_size: usize,
    pub uncompressed_size: usize,
}

/// Downsampled/aggregate view for fast dashboard queries
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AggregateView {
    pub view_id: String,
    pub source_chunk_id: String,
    pub channel_id: String,
    pub aggregation: AggregationType,
    pub window_ms: u64,
    pub timestamps: Vec<i64>, // Window start times
    pub values: Vec<f32>,     // Aggregated values
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum AggregationType {
    Mean,
    Min,
    Max,
    StdDev,
    Rms,
    /// Nearest-rank percentile in `[0, 100]`, e.g. `Percentile(95.0)` for the 95th.
    Percentile(f32),
}

/// Configuration for the TSDB
#[derive(Debug, Clone)]
pub struct TsdbConfig {
    pub data_dir: PathBuf,
    pub chunk_duration_ms: u64,   // Duration of each chunk
    pub target_chunk_size: usize, // Target uncompressed bytes per chunk
    pub compression: CompressionType,
    pub compression_level: i32,
    pub flush_interval: Duration,
    pub max_chunks_in_memory: usize,
    pub enable_aggregate_views: bool,
    pub aggregate_windows_ms: Vec<u64>, // e.g., [100, 1000, 10000] for 100ms, 1s, 10s
}

impl Default for TsdbConfig {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from("./data/tsdb"),
            chunk_duration_ms: 1000,            // 1 second chunks
            target_chunk_size: 4 * 1024 * 1024, // 4MB
            compression: CompressionType::Lz4,
            compression_level: 3,
            flush_interval: Duration::from_secs(1),
            max_chunks_in_memory: 100,
            enable_aggregate_views: true,
            aggregate_windows_ms: vec![100, 1000, 10000],
        }
    }
}

/// In-memory chunk buffer for building chunks
struct ChunkBuffer {
    subject_id: String,
    session_id: String,
    start_time: DateTime<Utc>,
    channel_buffers: AHashMap<String, ChannelBuffer>,
    sample_count: usize,
}

struct ChannelBuffer {
    metadata: ChannelMetadata,
    timestamps: Vec<i64>,
    values: Vec<f32>,
}

/// The main time-series database
pub struct TimeSeriesDb {
    config: TsdbConfig,
    channels: RwLock<AHashMap<String, ChannelMetadata>>,
    chunk_index: RwLock<ChunkIndex>,
    write_buffer: Mutex<Option<ChunkBuffer>>,
    flush_handle: Mutex<Option<JoinHandle<()>>>,
    shutdown_tx: Mutex<Option<mpsc::Sender<()>>>,
}

/// Chunk index for fast lookup
#[derive(Debug, Default, Clone)]
struct ChunkIndex {
    // subject_id -> session_id -> list of chunk metadata
    by_subject_session: AHashMap<String, AHashMap<String, Vec<ChunkMetadata>>>,
    // chunk_id -> chunk metadata
    by_id: AHashMap<String, ChunkMetadata>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChunkMetadata {
    chunk_id: String,
    subject_id: String,
    session_id: String,
    start_time: DateTime<Utc>,
    end_time: DateTime<Utc>,
    sample_count: usize,
    channel_ids: Vec<String>,
    file_path: PathBuf,
    compression: CompressionType,
    checksum: String,
}

impl TimeSeriesDb {
    /// Create a new time-series database
    pub async fn new(config: TsdbConfig) -> Result<Self> {
        tokio::fs::create_dir_all(&config.data_dir).await?;

        let db = Self {
            config,
            channels: RwLock::new(AHashMap::new()),
            chunk_index: RwLock::new(ChunkIndex::default()),
            write_buffer: Mutex::new(None),
            flush_handle: Mutex::new(None),
            shutdown_tx: Mutex::new(None),
        };

        // Load existing chunks
        db.load_chunks().await?;

        Ok(db)
    }

    /// Register a channel
    pub fn register_channel(&self, metadata: ChannelMetadata) -> Result<()> {
        let mut channels = self.channels.write();
        if channels.contains_key(&metadata.id) {
            return Err(TsdbError::ChannelExists(format!(
                "Channel already exists: {}",
                metadata.id
            ))
            .into());
        }
        channels.insert(metadata.id.clone(), metadata);
        Ok(())
    }

    /// Get channel metadata
    pub fn get_channel(&self, channel_id: &str) -> Option<ChannelMetadata> {
        self.channels.read().get(channel_id).cloned()
    }

    /// List all channels
    pub fn list_channels(&self) -> Vec<ChannelMetadata> {
        self.channels.read().values().cloned().collect()
    }

    /// Start a new write session
    pub fn start_write(&self, subject_id: String, session_id: String) -> Result<WriteSession> {
        let mut buffer = self.write_buffer.lock();
        if buffer.is_some() {
            return Err(
                TsdbError::ConfigError("Write session already in progress".to_string()).into()
            );
        }

        let chunk_buffer = ChunkBuffer {
            subject_id,
            session_id,
            start_time: Utc::now(),
            channel_buffers: AHashMap::new(),
            sample_count: 0,
        };

        *buffer = Some(chunk_buffer);

        Ok(WriteSession { db: self })
    }

    /// Write samples for a channel (called via WriteSession)
    fn write_samples_internal(
        &self,
        channel_id: &str,
        timestamps: &[i64],
        values: &[f32],
    ) -> Result<()> {
        let mut buffer = self.write_buffer.lock();
        let chunk_buffer = buffer
            .as_mut()
            .ok_or_else(|| TsdbError::ConfigError("No active write session".to_string()))?;

        let channel_buffer =
            chunk_buffer.channel_buffers.entry(channel_id.to_string()).or_insert_with(|| {
                let metadata = self.channels.read().get(channel_id).cloned().unwrap_or_else(|| {
                    ChannelMetadata {
                        id: channel_id.to_string(),
                        name: channel_id.to_string(),
                        ..Default::default()
                    }
                });
                ChannelBuffer { metadata, timestamps: Vec::new(), values: Vec::new() }
            });

        // Validate sample rate consistency
        if !channel_buffer.timestamps.is_empty() && timestamps.len() > 1 {
            let expected_interval = (1_000_000_000.0 / channel_buffer.metadata.sample_rate) as i64;
            let actual_interval = timestamps[1] - timestamps[0];
            if (actual_interval - expected_interval).abs() > expected_interval / 10 {
                warn!(
                    "Sample interval mismatch for channel {}: expected ~{}ns, got {}ns",
                    channel_id, expected_interval, actual_interval
                );
            }
        }

        channel_buffer.timestamps.extend_from_slice(timestamps);
        channel_buffer.values.extend_from_slice(values);
        chunk_buffer.sample_count += timestamps.len();

        // Check if we should flush based on chunk duration
        let elapsed =
            Utc::now().signed_duration_since(chunk_buffer.start_time).num_milliseconds() as u64;
        if elapsed >= self.config.chunk_duration_ms {
            let subject_id = chunk_buffer.subject_id.clone();
            let session_id = chunk_buffer.session_id.clone();
            drop(buffer);
            self.flush_chunk()?;
            // Start a fresh chunk so the write session survives the flush and
            // subsequent samples keep landing in the same subject/session.
            let mut buffer = self.write_buffer.lock();
            *buffer = Some(ChunkBuffer {
                subject_id,
                session_id,
                start_time: Utc::now(),
                channel_buffers: AHashMap::new(),
                sample_count: 0,
            });
        }

        Ok(())
    }

    /// Flush the current chunk to disk
    fn flush_chunk(&self) -> Result<()> {
        let mut buffer = self.write_buffer.lock();
        let chunk_buffer =
            buffer.take().ok_or_else(|| TsdbError::ConfigError("No chunk to flush".to_string()))?;

        if chunk_buffer.channel_buffers.is_empty() {
            return Ok(());
        }

        let chunk_id = Uuid::new_v4().to_string();

        // Build channel data with compression
        let mut channel_data = Vec::new();
        let mut all_timestamps = Vec::new();
        let mut all_values = Vec::new();

        for (channel_id, ch_buffer) in chunk_buffer.channel_buffers {
            let (compressed_timestamps, compressed_values, compression) =
                self.compress_channel_data(&ch_buffer.timestamps, &ch_buffer.values)?;

            let uncompressed_size = ch_buffer.timestamps.len() * 8 + ch_buffer.values.len() * 4;
            let compressed_size = compressed_timestamps.len() + compressed_values.len();

            // Compute checksum of uncompressed data
            let mut hasher = Blake3Hasher::new();
            for ts in &ch_buffer.timestamps {
                hasher.update(&ts.to_le_bytes());
            }
            for v in &ch_buffer.values {
                hasher.update(&v.to_le_bytes());
            }
            let checksum = hex::encode(hasher.finalize().as_bytes());

            channel_data.push(ChannelData {
                channel_id: channel_id.clone(),
                timestamps: compressed_timestamps,
                values: compressed_values,
                compression,
                compressed_size,
                uncompressed_size,
            });

            all_timestamps.extend(ch_buffer.timestamps);
            all_values.extend(ch_buffer.values);
        }

        // Bound the chunk's recorded time range by the *data* it actually
        // contains (min/max sample timestamp), not the wall-clock flush time.
        // Streaming timestamps track wall-clock closely, but anchoring to the
        // sample range keeps the chunk-level overlap test correct even when
        // samples carry timestamps ahead of the flush instant.
        let data_start_ns = all_timestamps.iter().cloned().min().unwrap_or(0);
        let data_end_ns = all_timestamps.iter().cloned().max().unwrap_or(0);
        let start_time = DateTime::<Utc>::from_timestamp_nanos(data_start_ns);
        let end_time = DateTime::<Utc>::from_timestamp_nanos(data_end_ns);

        // Compute overall checksum
        let mut hasher = Blake3Hasher::new();
        for ts in &all_timestamps {
            hasher.update(&ts.to_le_bytes());
        }
        for v in &all_values {
            hasher.update(&v.to_le_bytes());
        }
        let checksum = hex::encode(hasher.finalize().as_bytes());

        let chunk = TimeSeriesChunk {
            chunk_id: chunk_id.clone(),
            subject_id: chunk_buffer.subject_id.clone(),
            session_id: chunk_buffer.session_id.clone(),
            start_time,
            end_time,
            sample_count: chunk_buffer.sample_count,
            channels: channel_data,
            compression: self.config.compression,
            checksum: checksum.clone(),
            created_at: Utc::now(),
        };

        // Write to disk
        let file_path = self.config.data_dir.join(format!("{}.chunk", chunk_id));
        let chunk_bytes = to_stdvec(&chunk).context("Chunk serialization")?;
        std::fs::write(&file_path, &chunk_bytes).context("Chunk write")?;

        // Update index
        let mut index = self.chunk_index.write();
        let metadata = ChunkMetadata {
            chunk_id: chunk_id.clone(),
            subject_id: chunk_buffer.subject_id.clone(),
            session_id: chunk_buffer.session_id.clone(),
            start_time,
            end_time,
            sample_count: chunk_buffer.sample_count,
            channel_ids: chunk.channels.iter().map(|c| c.channel_id.clone()).collect(),
            file_path,
            compression: self.config.compression,
            checksum,
        };

        index
            .by_subject_session
            .entry(chunk_buffer.subject_id.clone())
            .or_default()
            .entry(chunk_buffer.session_id.clone())
            .or_default()
            .push(metadata.clone());
        index.by_id.insert(chunk_id.clone(), metadata);

        // Generate aggregate views if enabled
        if self.config.enable_aggregate_views {
            self.generate_aggregate_views(&chunk)?;
        }

        info!(
            "Flushed chunk {} with {} samples across {} channels",
            chunk_id,
            chunk_buffer.sample_count,
            chunk.channels.len()
        );

        Ok(())
    }

    /// Compress channel data
    fn compress_channel_data(
        &self,
        timestamps: &[i64],
        values: &[f32],
    ) -> Result<(Vec<i64>, Vec<f32>, CompressionType)> {
        match self.config.compression {
            CompressionType::None => {
                Ok((timestamps.to_vec(), values.to_vec(), CompressionType::None))
            }
            CompressionType::Delta => {
                // Delta encode timestamps
                let mut delta_ts = Vec::with_capacity(timestamps.len());
                if !timestamps.is_empty() {
                    delta_ts.push(timestamps[0]);
                    for i in 1..timestamps.len() {
                        delta_ts.push(timestamps[i] - timestamps[i - 1]);
                    }
                }
                Ok((delta_ts, values.to_vec(), CompressionType::Delta))
            }
            CompressionType::Gorilla => {
                // Simplified Gorilla-style: delta-of-delta for timestamps, XOR for values
                let mut delta_ts = Vec::with_capacity(timestamps.len());
                if !timestamps.is_empty() {
                    delta_ts.push(timestamps[0]);
                    let mut prev_delta = 0i64;
                    for i in 1..timestamps.len() {
                        let delta = timestamps[i] - timestamps[i - 1];
                        let delta_of_delta = delta - prev_delta;
                        delta_ts.push(delta_of_delta);
                        prev_delta = delta;
                    }
                }
                // For values, use simple delta encoding
                let mut delta_vals = Vec::with_capacity(values.len());
                if !values.is_empty() {
                    delta_vals.push(values[0].to_bits() as i64);
                    for i in 1..values.len() {
                        let bits = values[i].to_bits() ^ values[i - 1].to_bits();
                        delta_vals.push(bits as i64);
                    }
                }
                Ok((
                    delta_ts,
                    delta_vals.iter().map(|&b| f32::from_bits(b as u32)).collect(),
                    CompressionType::Gorilla,
                ))
            }
            CompressionType::PhysioDelta => {
                // Domain-specific: physiological signals have predictable patterns
                // Use delta encoding with zigzag for timestamps
                let mut delta_ts = Vec::with_capacity(timestamps.len());
                if !timestamps.is_empty() {
                    delta_ts.push(timestamps[0]);
                    for i in 1..timestamps.len() {
                        let delta = timestamps[i] - timestamps[i - 1];
                        // Zigzag encoding for signed integers
                        let encoded = (delta << 1) ^ (delta >> 63);
                        delta_ts.push(encoded);
                    }
                }
                // For values, use predictive coding (simple linear prediction)
                let mut pred_vals = Vec::with_capacity(values.len());
                if !values.is_empty() {
                    pred_vals.push(values[0]);
                    for i in 1..values.len() {
                        // Simple predictor: previous value
                        let predicted = values[i - 1];
                        let residual = values[i] - predicted;
                        pred_vals.push(residual);
                    }
                }
                Ok((delta_ts, pred_vals, CompressionType::PhysioDelta))
            }
            ct @ (CompressionType::Lz4 | CompressionType::Zstd | CompressionType::Snap) => {
                // Applied at chunk level; preserve the requested compression type
                Ok((timestamps.to_vec(), values.to_vec(), ct))
            }
        }
    }

    /// Decompress channel data
    fn decompress_channel_data(&self, channel_data: &ChannelData) -> Result<(Vec<i64>, Vec<f32>)> {
        let mut timestamps = channel_data.timestamps.clone();
        let mut values = channel_data.values.clone();

        match channel_data.compression {
            CompressionType::None => Ok((timestamps, values)),
            CompressionType::Delta => {
                // Reconstruct timestamps from deltas
                for i in 1..timestamps.len() {
                    timestamps[i] += timestamps[i - 1];
                }
                Ok((timestamps, values))
            }
            CompressionType::Gorilla => {
                // Reconstruct timestamps from delta-of-delta
                if timestamps.len() > 1 {
                    let mut prev_delta = 0i64;
                    for i in 1..timestamps.len() {
                        let delta = timestamps[i] + prev_delta;
                        timestamps[i] = timestamps[i - 1] + delta;
                        prev_delta = delta;
                    }
                }
                // Reconstruct values from XOR
                if values.len() > 1 {
                    let mut prev_bits = values[0].to_bits();
                    for i in 1..values.len() {
                        let bits = prev_bits ^ values[i].to_bits();
                        values[i] = f32::from_bits(bits);
                        prev_bits = bits;
                    }
                }
                Ok((timestamps, values))
            }
            CompressionType::PhysioDelta => {
                // Reconstruct timestamps from zigzag
                for i in 1..timestamps.len() {
                    let encoded = timestamps[i];
                    let delta = (encoded >> 1) ^ (-(encoded & 1));
                    timestamps[i] = timestamps[i - 1] + delta;
                }
                // Reconstruct values from residuals
                for i in 1..values.len() {
                    values[i] += values[i - 1];
                }
                Ok((timestamps, values))
            }
            CompressionType::Lz4 | CompressionType::Zstd | CompressionType::Snap => {
                // Handled at chunk level
                Ok((timestamps, values))
            }
        }
    }

    /// Generate aggregate views for a chunk
    fn generate_aggregate_views(&self, chunk: &TimeSeriesChunk) -> Result<()> {
        for channel_data in &chunk.channels {
            let (timestamps, values) = self.decompress_channel_data(channel_data)?;

            for &window_ms in &self.config.aggregate_windows_ms {
                let (agg_timestamps, agg_values) =
                    self.aggregate_window(&timestamps, &values, window_ms, AggregationType::Mean)?;

                let view = AggregateView {
                    view_id: Uuid::new_v4().to_string(),
                    source_chunk_id: chunk.chunk_id.clone(),
                    channel_id: channel_data.channel_id.clone(),
                    aggregation: AggregationType::Mean,
                    window_ms,
                    timestamps: agg_timestamps,
                    values: agg_values,
                    created_at: Utc::now(),
                };

                // Save view to disk
                let view_path = self.config.data_dir.join(format!(
                    "{}_{}_{}ms.view",
                    chunk.chunk_id, channel_data.channel_id, window_ms
                ));
                let view_bytes = to_stdvec(&view).context("View serialization")?;
                std::fs::write(&view_path, &view_bytes).context("View write")?;
            }
        }
        Ok(())
    }

    /// Aggregate values into time windows
    fn aggregate_window(
        &self,
        timestamps: &[i64],
        values: &[f32],
        window_ms: u64,
        agg_type: AggregationType,
    ) -> Result<(Vec<i64>, Vec<f32>)> {
        if timestamps.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }

        if window_ms == 0 {
            return Err(
                TsdbError::InvalidArgument("window_ms must be greater than 0".to_string()).into()
            );
        }

        if let AggregationType::Percentile(p) = agg_type {
            if !(0.0..=100.0).contains(&p) {
                return Err(TsdbError::InvalidArgument(format!(
                    "percentile must be between 0 and 100, got {p}"
                ))
                .into());
            }
        }

        let window_ns = window_ms * 1_000_000;
        let start_window = timestamps[0] / window_ns as i64 * window_ns as i64;

        // Raw values per window, kept only when a percentile is requested.
        let mut window_values: HashMap<i64, Vec<f32>> = HashMap::new();
        let mut window_sums = HashMap::new();
        let mut window_counts = HashMap::new();
        let mut window_mins = HashMap::new();
        let mut window_maxs = HashMap::new();
        let mut window_sq_sums = HashMap::new();

        for (&ts, &val) in timestamps.iter().zip(values.iter()) {
            let window = (ts - start_window) / window_ns as i64;
            let window_start = start_window + window * window_ns as i64;

            let sum = window_sums.entry(window_start).or_insert(0.0);
            *sum += val as f64;
            *window_counts.entry(window_start).or_insert(0) += 1;
            let m = window_mins.entry(window_start).or_insert(val);
            *m = m.min(val);
            let m = window_maxs.entry(window_start).or_insert(val);
            *m = m.max(val);
            let sq = window_sq_sums.entry(window_start).or_insert(0.0);
            *sq += (val as f64) * (val as f64);
            if matches!(agg_type, AggregationType::Percentile(_)) {
                window_values.entry(window_start).or_default().push(val);
            }
        }

        let mut agg_timestamps = Vec::new();
        let mut agg_values = Vec::new();

        for window_start in window_sums.keys().copied().collect::<Vec<_>>() {
            let count = window_counts[&window_start] as f64;
            let sum = window_sums[&window_start];

            let value = match agg_type {
                AggregationType::Mean => sum / count,
                AggregationType::Min => window_mins[&window_start] as f64,
                AggregationType::Max => window_maxs[&window_start] as f64,
                AggregationType::StdDev => {
                    let mean = sum / count;
                    let variance = window_sq_sums[&window_start] / count - mean * mean;
                    variance.max(0.0).sqrt()
                }
                AggregationType::Rms => (window_sq_sums[&window_start] / count).sqrt(),
                AggregationType::Percentile(p) => {
                    nearest_rank_percentile(window_values.entry(window_start).or_default(), p)
                }
            };

            agg_timestamps.push(window_start);
            agg_values.push(value as f32);
        }

        // Sort by timestamp
        let mut pairs: Vec<_> = agg_timestamps.into_iter().zip(agg_values).collect();
        pairs.sort_by_key(|p| p.0);
        let (ts, vals): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();

        Ok((ts, vals))
    }

    /// Query time-series data
    pub async fn query(
        &self,
        subject_id: &str,
        session_id: &str,
        channel_ids: &[String],
        start_time: DateTime<Utc>,
        end_time: DateTime<Utc>,
        use_aggregates: bool,
    ) -> Result<QueryResult> {
        // Resolve the chunks that overlap the query window. Scope the read
        // guard so it is dropped *before* any `.await` below — `parking_lot`'s
        // `RwLockReadGuard` is not `Send`, so holding it across an await would
        // make this future `!Send` (which axum handlers require).
        let relevant_chunks: Vec<ChunkMetadata> = {
            let index = self.chunk_index.read();
            let session_chunks = index
                .by_subject_session
                .get(subject_id)
                .and_then(|s| s.get(session_id))
                .ok_or_else(|| {
                    TsdbError::ChunkNotFound(format!("No data for {}/{}", subject_id, session_id))
                })?;

            session_chunks
                .iter()
                .filter(|chunk_meta| {
                    chunk_meta.end_time >= start_time
                        && chunk_meta.start_time <= end_time
                        && (channel_ids.is_empty()
                            || channel_ids.iter().any(|c| chunk_meta.channel_ids.contains(c)))
                })
                .cloned()
                .collect()
        };

        if relevant_chunks.is_empty() {
            return Ok(QueryResult::empty());
        }

        // Load and merge chunks
        let mut channel_results: AHashMap<String, (Vec<i64>, Vec<f32>)> = AHashMap::new();

        for chunk_meta in relevant_chunks {
            let chunk_bytes = tokio::fs::read(&chunk_meta.file_path).await?;
            let chunk: TimeSeriesChunk =
                from_bytes(&chunk_bytes).context("Chunk deserialization")?;

            // Verify checksum
            let mut hasher = Blake3Hasher::new();
            for ch_data in &chunk.channels {
                let (ts, vals) = self.decompress_channel_data(ch_data)?;
                for t in &ts {
                    hasher.update(&t.to_le_bytes());
                }
                for v in &vals {
                    hasher.update(&v.to_le_bytes());
                }
            }
            let computed = hex::encode(hasher.finalize().as_bytes());
            if computed != chunk.checksum {
                warn!("Checksum mismatch for chunk {}", chunk.chunk_id);
            }

            for ch_data in chunk.channels {
                if !channel_ids.is_empty() && !channel_ids.contains(&ch_data.channel_id) {
                    continue;
                }

                let (ts, vals) = self.decompress_channel_data(&ch_data)?;

                // Filter by time range
                let start_ns = start_time.timestamp_nanos_opt().unwrap_or(0);
                let end_ns = end_time.timestamp_nanos_opt().unwrap_or(i64::MAX);

                let filtered: Vec<_> = ts
                    .into_iter()
                    .zip(vals)
                    .filter(|(t, _)| *t >= start_ns && *t <= end_ns)
                    .collect();

                if !filtered.is_empty() {
                    let (f_ts, f_vals): (Vec<_>, Vec<_>) = filtered.into_iter().unzip();
                    channel_results
                        .entry(ch_data.channel_id)
                        .and_modify(|(existing_ts, existing_vals)| {
                            existing_ts.extend(f_ts.clone());
                            existing_vals.extend(f_vals.clone());
                        })
                        .or_insert((f_ts, f_vals));
                }
            }
        }

        // Sort each channel's results by timestamp
        for (_, (ts, vals)) in channel_results.iter_mut() {
            let mut pairs: Vec<_> = ts.drain(..).zip(vals.drain(..)).collect();
            pairs.sort_by_key(|p| p.0);
            *ts = pairs.iter().map(|p| p.0).collect();
            *vals = pairs.iter().map(|p| p.1).collect();
        }

        Ok(QueryResult {
            subject_id: subject_id.to_string(),
            session_id: session_id.to_string(),
            start_time,
            end_time,
            channels: channel_results,
        })
    }

    /// Query using aggregate views for faster dashboard rendering
    pub async fn query_aggregate(
        &self,
        subject_id: &str,
        session_id: &str,
        channel_ids: &[String],
        start_time: DateTime<Utc>,
        end_time: DateTime<Utc>,
        window_ms: u64,
    ) -> Result<QueryResult> {
        // Similar to query but loads aggregate views instead of raw chunks
        // For now, fall back to regular query with aggregation
        let result =
            self.query(subject_id, session_id, channel_ids, start_time, end_time, true).await?;

        // Apply aggregation to results
        let mut agg_channels = AHashMap::new();
        for (ch_id, (ts, vals)) in result.channels {
            let (agg_ts, agg_vals) =
                self.aggregate_window(&ts, &vals, window_ms, AggregationType::Mean)?;
            agg_channels.insert(ch_id, (agg_ts, agg_vals));
        }

        Ok(QueryResult {
            subject_id: result.subject_id,
            session_id: result.session_id,
            start_time: result.start_time,
            end_time: result.end_time,
            channels: agg_channels,
        })
    }

    /// Load existing chunks from disk
    async fn load_chunks(&self) -> Result<()> {
        let mut entries = tokio::fs::read_dir(&self.config.data_dir).await?;

        // First pass: read + parse every chunk file. No lock is held across the
        // `.await`s here so the future stays `Send` (the index guards from
        // `parking_lot` are not `Send`).
        let mut loaded: Vec<ChunkMetadata> = Vec::new();
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) == Some("chunk") {
                let chunk_bytes = tokio::fs::read(&path).await?;
                let chunk: TimeSeriesChunk =
                    from_bytes(&chunk_bytes).context("Chunk deserialization")?;

                let metadata = ChunkMetadata {
                    chunk_id: chunk.chunk_id.clone(),
                    subject_id: chunk.subject_id.clone(),
                    session_id: chunk.session_id.clone(),
                    start_time: chunk.start_time,
                    end_time: chunk.end_time,
                    sample_count: chunk.sample_count,
                    channel_ids: chunk.channels.iter().map(|c| c.channel_id.clone()).collect(),
                    file_path: path,
                    compression: chunk.compression,
                    checksum: chunk.checksum,
                };

                loaded.push(metadata);
            }
        }

        // Second pass: populate the index under a short-lived guard (no await
        // held while the guard is alive).
        let mut index = self.chunk_index.write();
        for metadata in loaded {
            index
                .by_subject_session
                .entry(metadata.subject_id.clone())
                .or_default()
                .entry(metadata.session_id.clone())
                .or_default()
                .push(metadata.clone());
            index.by_id.insert(metadata.chunk_id.clone(), metadata);
        }

        info!("Loaded {} chunks", index.by_id.len());
        Ok(())
    }

    /// Get database statistics
    pub fn stats(&self) -> TsdbStats {
        let index = self.chunk_index.read();
        let channels = self.channels.read();

        TsdbStats {
            total_chunks: index.by_id.len(),
            total_channels: channels.len(),
            total_samples: index.by_id.values().map(|m| m.sample_count).sum(),
            subjects: index.by_subject_session.keys().cloned().collect(),
        }
    }
}

/// Write session for batching writes
pub struct WriteSession<'a> {
    db: &'a TimeSeriesDb,
}

impl<'a> WriteSession<'a> {
    /// Write samples for a channel
    pub fn write(&self, channel_id: &str, timestamps: &[i64], values: &[f32]) -> Result<()> {
        self.db.write_samples_internal(channel_id, timestamps, values)
    }

    /// Commit the current chunk
    pub fn commit(self) -> Result<()> {
        self.db.flush_chunk()
    }
}

impl<'a> Drop for WriteSession<'a> {
    fn drop(&mut self) {
        // Auto-commit on drop
        let _ = self.db.flush_chunk();
    }
}

/// Query result
#[derive(Debug, Clone)]
pub struct QueryResult {
    pub subject_id: String,
    pub session_id: String,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub channels: AHashMap<String, (Vec<i64>, Vec<f32>)>,
}

impl QueryResult {
    fn empty() -> Self {
        Self {
            subject_id: String::new(),
            session_id: String::new(),
            start_time: Utc::now(),
            end_time: Utc::now(),
            channels: AHashMap::new(),
        }
    }

    pub fn get_channel(&self, channel_id: &str) -> Option<&(Vec<i64>, Vec<f32>)> {
        self.channels.get(channel_id)
    }

    pub fn channel_count(&self) -> usize {
        self.channels.len()
    }

    pub fn total_samples(&self) -> usize {
        self.channels.values().map(|(ts, _)| ts.len()).sum()
    }
}

/// Database statistics
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TsdbStats {
    pub total_chunks: usize,
    pub total_channels: usize,
    pub total_samples: usize,
    pub subjects: Vec<String>,
}

/// Compression utilities
pub mod compression {
    use super::*;

    /// Compress bytes with LZ4
    pub fn lz4_compress(data: &[u8], _level: i32) -> Result<Vec<u8>> {
        Ok(lz4_block_compress(data))
    }

    /// Decompress LZ4 bytes
    pub fn lz4_decompress(data: &[u8], original_size: usize) -> Result<Vec<u8>> {
        Ok(lz4_block_decompress(data, original_size)?)
    }

    /// Compress bytes with Zstd
    pub fn zstd_compress(data: &[u8], level: i32) -> Result<Vec<u8>> {
        Ok(zstd_block_compress(data, level)?)
    }

    /// Decompress Zstd bytes
    pub fn zstd_decompress(data: &[u8], original_size: usize) -> Result<Vec<u8>> {
        Ok(zstd_block_decompress(data, original_size)?)
    }

    /// Compress bytes with Snappy
    pub fn snap_compress(data: &[u8]) -> Result<Vec<u8>> {
        let mut encoder = SnapEncoder::new();
        let compressed = encoder.compress_vec(data)?;
        Ok(compressed)
    }

    /// Decompress Snappy bytes
    pub fn snap_decompress(data: &[u8]) -> Result<Vec<u8>> {
        let mut decoder = SnapDecoder::new();
        let decompressed = decoder.decompress_vec(data)?;
        Ok(decompressed)
    }
}

/// Nearest-rank percentile: the smallest value such that at least `p` percent of
/// the values are less than or equal to it. Sorts `values` in place.
fn nearest_rank_percentile(values: &mut [f32], p: f32) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let rank = ((p as f64 / 100.0) * values.len() as f64).ceil() as usize;
    let index = rank.clamp(1, values.len()) - 1;
    values[index] as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use tokio::time::sleep;

    #[tokio::test]
    async fn test_basic_write_read() {
        let dir = tempdir().unwrap();
        let config = TsdbConfig {
            data_dir: dir.path().to_path_buf(),
            chunk_duration_ms: 100,
            ..Default::default()
        };

        let db = TimeSeriesDb::new(config).await.unwrap();

        // Register channels
        db.register_channel(ChannelMetadata {
            id: "ch1".to_string(),
            name: "Channel 1".to_string(),
            unit: "uV".to_string(),
            sample_rate: 1000.0,
            channel_type: ChannelType::Eeg,
            ..Default::default()
        })
        .unwrap();

        db.register_channel(ChannelMetadata {
            id: "ch2".to_string(),
            name: "Channel 2".to_string(),
            unit: "uV".to_string(),
            sample_rate: 1000.0,
            channel_type: ChannelType::Eeg,
            ..Default::default()
        })
        .unwrap();

        // Write data
        let session = db.start_write("subject_001".to_string(), "session_001".to_string()).unwrap();

        // Anchor sample timestamps near "now" so they fall inside the
        // now-based query window (epoch-relative timestamps would never match).
        let base_ns = Utc::now().timestamp_nanos_opt().unwrap();
        let timestamps: Vec<i64> = (0..1000).map(|i| base_ns + i * 1_000_000).collect(); // 1ms intervals
        let values1: Vec<f32> = (0..1000).map(|i| (i as f32 * 0.1).sin() * 50.0).collect();
        let values2: Vec<f32> = (0..1000).map(|i| (i as f32 * 0.05).cos() * 30.0).collect();

        session.write("ch1", &timestamps, &values1).unwrap();
        session.write("ch2", &timestamps, &values2).unwrap();

        // Wait for chunk to flush
        sleep(Duration::from_millis(200)).await;
        session.commit().unwrap();

        // Query data
        let start = Utc::now() - chrono::Duration::seconds(10);
        let end = Utc::now() + chrono::Duration::seconds(10);

        let result = db
            .query(
                "subject_001",
                "session_001",
                &["ch1".to_string(), "ch2".to_string()],
                start,
                end,
                false,
            )
            .await
            .unwrap();

        assert_eq!(result.channel_count(), 2);
        assert!(result.total_samples() > 0);

        let (ts1, vals1) = result.get_channel("ch1").unwrap();
        assert_eq!(ts1.len(), 1000);
        assert!((vals1[0] - values1[0]).abs() < 0.001);
    }

    #[tokio::test]
    async fn test_compression_types() {
        let dir = tempdir().unwrap();
        let config = TsdbConfig {
            data_dir: dir.path().to_path_buf(),
            chunk_duration_ms: 100,
            compression: CompressionType::Delta,
            ..Default::default()
        };

        let db = TimeSeriesDb::new(config).await.unwrap();

        db.register_channel(ChannelMetadata {
            id: "ch1".to_string(),
            name: "Channel 1".to_string(),
            sample_rate: 1000.0,
            ..Default::default()
        })
        .unwrap();

        let session = db.start_write("subject_001".to_string(), "session_001".to_string()).unwrap();

        // Anchor sample timestamps near "now" so they fall inside the query window.
        let base_ns = Utc::now().timestamp_nanos_opt().unwrap();
        let timestamps: Vec<i64> = (0..100).map(|i| base_ns + i * 1_000_000).collect();
        let values: Vec<f32> = (0..100).map(|i| i as f32).collect();

        session.write("ch1", &timestamps, &values).unwrap();
        sleep(Duration::from_millis(200)).await;
        session.commit().unwrap();

        let start = Utc::now() - chrono::Duration::seconds(10);
        let end = Utc::now() + chrono::Duration::seconds(10);

        let result = db
            .query("subject_001", "session_001", &["ch1".to_string()], start, end, false)
            .await
            .unwrap();

        let (ts, vals) = result.get_channel("ch1").unwrap();
        assert_eq!(ts.len(), 100);
        for (i, (&t, &v)) in ts.iter().zip(vals.iter()).enumerate() {
            assert_eq!(t, timestamps[i]);
            assert!((v - values[i]).abs() < 0.001);
        }
    }

    #[tokio::test]
    async fn test_aggregate_views() {
        let dir = tempdir().unwrap();
        let config = TsdbConfig {
            data_dir: dir.path().to_path_buf(),
            chunk_duration_ms: 100,
            enable_aggregate_views: true,
            aggregate_windows_ms: vec![100], // 100ms windows
            ..Default::default()
        };

        let db = TimeSeriesDb::new(config).await.unwrap();

        db.register_channel(ChannelMetadata {
            id: "ch1".to_string(),
            name: "Channel 1".to_string(),
            sample_rate: 1000.0,
            ..Default::default()
        })
        .unwrap();

        let session = db.start_write("subject_001".to_string(), "session_001".to_string()).unwrap();

        // 2 seconds of data at 1000Hz, anchored near "now" for the query window.
        let base_ns = Utc::now().timestamp_nanos_opt().unwrap();
        let timestamps: Vec<i64> = (0..2000).map(|i| base_ns + i * 1_000_000).collect();
        let values: Vec<f32> = (0..2000).map(|i| (i as f32 * 0.01).sin() * 50.0).collect();

        session.write("ch1", &timestamps, &values).unwrap();
        sleep(Duration::from_millis(200)).await;
        session.commit().unwrap();

        let start = Utc::now() - chrono::Duration::seconds(10);
        let end = Utc::now() + chrono::Duration::seconds(10);

        // Query with aggregation
        let result = db
            .query_aggregate("subject_001", "session_001", &["ch1".to_string()], start, end, 100)
            .await
            .unwrap();

        let (ts, vals) = result.get_channel("ch1").unwrap();
        // Should have ~20 windows (2 seconds / 100ms)
        assert!(!ts.is_empty());
        assert_eq!(ts.len(), vals.len());
    }

    #[tokio::test]
    async fn test_time_range_filtering() {
        let dir = tempdir().unwrap();
        let config = TsdbConfig {
            data_dir: dir.path().to_path_buf(),
            chunk_duration_ms: 100,
            ..Default::default()
        };

        let db = TimeSeriesDb::new(config).await.unwrap();

        db.register_channel(ChannelMetadata {
            id: "ch1".to_string(),
            name: "Channel 1".to_string(),
            sample_rate: 1000.0,
            ..Default::default()
        })
        .unwrap();

        let session = db.start_write("subject_001".to_string(), "session_001".to_string()).unwrap();

        let base_time = Utc::now();
        let timestamps: Vec<i64> = (0..1000)
            .map(|i| (base_time + chrono::Duration::milliseconds(i)).timestamp_nanos_opt().unwrap())
            .collect();
        let values: Vec<f32> = vec![1.0; 1000];

        session.write("ch1", &timestamps, &values).unwrap();
        sleep(Duration::from_millis(200)).await;
        session.commit().unwrap();

        // Query only middle 500ms
        let start = base_time + chrono::Duration::milliseconds(250);
        let end = base_time + chrono::Duration::milliseconds(750);

        let result = db
            .query("subject_001", "session_001", &["ch1".to_string()], start, end, false)
            .await
            .unwrap();

        let (ts, _) = result.get_channel("ch1").unwrap();
        // Should have ~500 samples
        assert!(ts.len() >= 450 && ts.len() <= 550);
    }

    #[test]
    fn test_delta_compression() {
        let timestamps = vec![1000, 2000, 3000, 4000, 5000];
        let values = vec![1.0, 2.0, 3.0, 4.0, 5.0];

        // Delta encode
        let mut delta_ts = vec![timestamps[0]];
        for i in 1..timestamps.len() {
            delta_ts.push(timestamps[i] - timestamps[i - 1]);
        }

        // Decode
        let mut decoded = vec![delta_ts[0]];
        for i in 1..delta_ts.len() {
            decoded.push(decoded[i - 1] + delta_ts[i]);
        }

        assert_eq!(decoded, timestamps);
    }

    #[test]
    fn test_zigzag_encoding() {
        // Zigzag is defined over i64 (shift by 63), so the literals must be i64.
        let values: Vec<i64> = vec![0, -1, 1, -2, 2, -100, 100];

        for v in values {
            let encoded = (v << 1) ^ (v >> 63);
            let decoded = (encoded >> 1) ^ (-(encoded & 1));
            assert_eq!(decoded, v);
        }
    }

    /// Phase 1 load test: sustain a realistic multi-channel electrophysiology
    /// ingest rate and verify the round-trip. Target design constraint (Phase 0
    /// ADR): millions of samples/sec across many channels. This test ingests
    /// `CHANNELS x SAMPLE_RATE x SECONDS` samples, reports achieved throughput,
    /// and asserts a conservative floor so it acts as a CI regression gate while
    /// still recording the real number. Correctness is verified by querying the
    /// full range back and comparing a checksum of the values.
    #[tokio::test]
    async fn test_ingest_throughput_macro_scale() {
        const CHANNELS: usize = 32;
        const SAMPLE_RATE: i64 = 30_000; // 30 kS/s per channel
        const SECONDS: i64 = 1;
        const TOTAL_SAMPLES: usize = (CHANNELS as i64 * SAMPLE_RATE * SECONDS) as usize;
        // Conservative CI floor: the engine must at least keep up with a small
        // fraction of the design target; the actual achieved rate is printed.
        const THROUGHPUT_FLOOR: f64 = 50_000.0;

        let dir = tempdir().unwrap();
        let config = TsdbConfig {
            data_dir: dir.path().to_path_buf(),
            chunk_duration_ms: 100,
            ..Default::default()
        };
        let db = TimeSeriesDb::new(config).await.unwrap();

        for c in 0..CHANNELS {
            db.register_channel(ChannelMetadata {
                id: format!("ch{c}"),
                name: format!("Channel {c}"),
                unit: "uV".to_string(),
                sample_rate: SAMPLE_RATE as f64,
                channel_type: ChannelType::Eeg,
                ..Default::default()
            })
            .unwrap();
        }

        let session =
            db.start_write("subject_load".to_string(), "session_load".to_string()).unwrap();

        // Anchor timestamps to the present so the query window (now ± 10s) overlaps
        // the data. Using epoch-relative ns (as the older tests did) puts the data
        // in 1970 and returns zero rows.
        let base_ns = Utc::now().timestamp_nanos_opt().unwrap();

        let start = std::time::Instant::now();
        let mut expected_sum: f64 = 0.0;
        for c in 0..CHANNELS {
            let mut timestamps = Vec::with_capacity(SAMPLE_RATE as usize);
            let mut values = Vec::with_capacity(SAMPLE_RATE as usize);
            for s in 0..SAMPLE_RATE {
                let t = base_ns + s * 1_000_000_000 / SAMPLE_RATE; // ns, even spacing
                let v = ((s as f32) * 0.01 + c as f32).sin() * 50.0;
                expected_sum += v as f64;
                timestamps.push(t);
                values.push(v);
            }
            session.write(&format!("ch{c}"), &timestamps, &values).unwrap();
        }
        session.commit().unwrap();
        let elapsed = start.elapsed();

        let samples_per_sec = TOTAL_SAMPLES as f64 / elapsed.as_secs_f64();
        println!(
            "TSDB ingest: {} samples ({} ch x {} S/s x {} s) in {:?} => {:.0} samples/sec",
            TOTAL_SAMPLES, CHANNELS, SAMPLE_RATE, SECONDS, elapsed, samples_per_sec
        );
        assert!(
            samples_per_sec >= THROUGHPUT_FLOOR,
            "ingest throughput {:.0} samples/sec below floor {:.0}",
            samples_per_sec,
            THROUGHPUT_FLOOR
        );

        // Round-trip correctness: query the full range and recompute the value sum.
        let q_start = Utc::now() - chrono::Duration::seconds(10);
        let q_end = Utc::now() + chrono::Duration::seconds(10);
        let result =
            db.query("subject_load", "session_load", &[], q_start, q_end, false).await.unwrap();

        assert_eq!(result.channel_count(), CHANNELS);
        assert_eq!(result.total_samples(), TOTAL_SAMPLES, "all samples must be queryable");

        let mut actual_sum: f64 = 0.0;
        for c in 0..CHANNELS {
            let (ts, vals) = result.get_channel(&format!("ch{c}")).unwrap();
            assert_eq!(ts.len(), SAMPLE_RATE as usize);
            actual_sum += vals.iter().map(|v| *v as f64).sum::<f64>();
        }
        assert!((actual_sum - expected_sum).abs() < 1.0, "round-trip value mismatch");
    }

    /// Regression test (TODO.md Platform review remediation): a duration-triggered
    /// flush must not kill the active write session. Samples written after the
    /// flush must still land in the same subject/session and be queryable.
    #[tokio::test]
    async fn test_write_session_survives_duration_flush() {
        let dir = tempdir().unwrap();
        let config = TsdbConfig {
            data_dir: dir.path().to_path_buf(),
            chunk_duration_ms: 100,
            ..Default::default()
        };
        let db = TimeSeriesDb::new(config).await.unwrap();
        db.register_channel(ChannelMetadata {
            id: "ch0".to_string(),
            name: "Channel 0".to_string(),
            unit: "uV".to_string(),
            sample_rate: 1000.0,
            channel_type: ChannelType::Eeg,
            ..Default::default()
        })
        .unwrap();

        let base_ns = Utc::now().timestamp_nanos_opt().unwrap();
        let session = db.start_write("subj".to_string(), "sess".to_string()).unwrap();

        // First burst, then wait past the 100ms chunk window to force a flush,
        // then a second burst that must still be written to the same session.
        let mut t = base_ns;
        for s in 0..10 {
            session.write("ch0", &[t], &[s as f32]).unwrap();
            t += 1_000_000;
        }
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        for s in 10..20 {
            session.write("ch0", &[t], &[s as f32]).unwrap();
            t += 1_000_000;
        }
        session.commit().unwrap();

        let start = DateTime::<Utc>::from_timestamp_nanos(base_ns - 1_000_000);
        let end = DateTime::<Utc>::from_timestamp_nanos(t + 1_000_000);
        let result =
            db.query("subj", "sess", &["ch0".to_string()], start, end, true).await.unwrap();
        let (_, vals) = &result.channels["ch0"];
        assert_eq!(vals.len(), 20, "all 20 samples must survive the mid-session flush");
    }

    /// Regression test (TODO.md Platform review remediation): a zero aggregation
    /// window must return a `TsdbError` instead of panicking on integer division.
    #[tokio::test]
    async fn test_aggregate_rejects_zero_window() {
        let dir = tempdir().unwrap();
        let config = TsdbConfig { data_dir: dir.path().to_path_buf(), ..Default::default() };
        let db = TimeSeriesDb::new(config).await.unwrap();
        db.register_channel(ChannelMetadata {
            id: "ch0".to_string(),
            name: "Channel 0".to_string(),
            unit: "uV".to_string(),
            sample_rate: 1000.0,
            channel_type: ChannelType::Eeg,
            ..Default::default()
        })
        .unwrap();

        let base_ns = Utc::now().timestamp_nanos_opt().unwrap();
        let session = db.start_write("subj".to_string(), "sess".to_string()).unwrap();
        session.write("ch0", &[base_ns, base_ns + 1_000_000], &[1.0f32, 2.0f32]).unwrap();
        session.commit().unwrap();

        let start = DateTime::<Utc>::from_timestamp_nanos(base_ns - 1_000_000);
        let end = DateTime::<Utc>::from_timestamp_nanos(base_ns + 2_000_000);
        let result = db.query_aggregate("subj", "sess", &["ch0".to_string()], start, end, 0).await;
        assert!(result.is_err(), "zero window_ms must error, not panic");
    }
}
#[cfg(test)]
mod percentile_tests {
    use super::*;

    #[test]
    fn nearest_rank_matches_definition() {
        let mut v: Vec<f32> = vec![15.0, 20.0, 35.0, 40.0, 50.0];
        assert_eq!(nearest_rank_percentile(&mut v, 0.0), 15.0);
        assert_eq!(nearest_rank_percentile(&mut v, 30.0), 20.0);
        assert_eq!(nearest_rank_percentile(&mut v, 40.0), 20.0);
        assert_eq!(nearest_rank_percentile(&mut v, 50.0), 35.0);
        assert_eq!(nearest_rank_percentile(&mut v, 100.0), 50.0);
    }

    #[test]
    fn percentile_is_not_the_mean() {
        let mut v: Vec<f32> = (1..=100).map(|i| i as f32).collect();
        assert_eq!(nearest_rank_percentile(&mut v, 95.0), 95.0);
        assert_eq!(nearest_rank_percentile(&mut v, 50.0), 50.0);
    }
}
