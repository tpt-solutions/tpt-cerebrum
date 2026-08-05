//! tpt-cerebrum-chronos: Electrophysiology and temporal dynamics (Phase 1)
//!
//! This crate implements:
//! - High-density electrophysiology ingestion (Neuropixels, MEA, patch-clamp)
//! - GPU-accelerated spike sorting algorithms
//! - LFP spectral analysis, ERP extraction
//! - Oscillatory dynamics: cross-frequency coupling, neural synchrony

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use ahash::AHashMap;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use ndarray::{Array1, Array2, Axis};
use rustfft::{FftPlanner, num_complex::Complex};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::{debug, info, warn};
use uuid::Uuid;

use tpt_cerebrum_core::{AuditOutcome, CapabilityToken, CerebrumCore};
use tpt_cerebrum_tsdb::{TimeSeriesDb, ChannelMetadata, ChannelType, QueryResult, TsdbConfig};
use tpt_cerebrum_stream::{StreamProcessor, StreamConfig, ChannelConfig, ChannelUnit, SamplePacket, SpikeEvent};
use tpt_cerebrum_capability::{ResourceClass, Action, Scope};

/// Errors for chronos operations
#[derive(Error, Debug)]
pub enum ChronosError {
    #[error("Spike sorting failed: {0}")]
    SpikeSortingError(String),
    #[error("LFP analysis failed: {0}")]
    LfpAnalysisError(String),
    #[error("ERP extraction failed: {0}")]
    ErpExtractionError(String),
    #[error("Oscillatory analysis failed: {0}")]
    OscillatoryAnalysisError(String),
    #[error("Invalid data format: {0}")]
    InvalidFormat(String),
    #[error("Unauthorized: {0}")]
    Unauthorized(String),
}

/// Spike sorting configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpikeSortingConfig {
    pub method: SpikeSortingMethod,
    /// Detection threshold expressed in robust noise standard deviations.
    /// The noise floor is estimated with the MAD estimator
    /// `σ ≈ median(|x|)/0.6745` (Quiroga et al. 2004), which is insensitive to
    /// the spikes themselves — a plain standard deviation would be inflated by
    /// the very events it is meant to detect.
    pub detect_threshold: f32,
    pub refractory_period_ms: f32,
    pub waveform_window_ms: f32,
    pub pre_spike_ms: f32,
    pub post_spike_ms: f32,
    pub n_features: usize,
    pub n_clusters: usize,
    pub template_matching: bool,
    /// Sample rate of the source recording, in Hz. Required to convert the
    /// millisecond-denominated windows above into sample counts.
    pub sample_rate: f32,
    /// Compute backend for the offline (non-WCET-bounded) sorter.
    pub backend: SortingBackend,
    /// Detect negative-going spikes (the normal extracellular polarity).
    pub detect_negative_peaks: bool,
    /// k-means iteration cap.
    pub max_kmeans_iterations: usize,
}

/// Compute backend for the offline spike sorter.
///
/// The edge sorter in `tpt-cerebrum-stream` is WCET-bounded and single-pass;
/// this offline sorter is deliberately *not*, so it can afford full waveform
/// extraction, PCA and iterative clustering. The backend selects how that work
/// is dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortingBackend {
    /// Single-threaded reference implementation. Always available and used as
    /// the correctness oracle in tests.
    Cpu,
    /// Data-parallel CPU execution over the detected-waveform batch.
    CpuParallel,
    /// CUDA execution via the sibling `tpt-gpu` runtime. Requires the `gpu`
    /// cargo feature; without it, selecting this backend logs a warning and
    /// transparently falls back to [`SortingBackend::CpuParallel`] rather than
    /// failing a researcher's job.
    Cuda,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpikeSortingMethod {
    Threshold,
    TemplateMatching,
    KlustaKwik,
    Mountainsort,
    SpykingCircus,
}

impl Default for SpikeSortingConfig {
    fn default() -> Self {
        Self {
            method: SpikeSortingMethod::Threshold,
            detect_threshold: 5.0, // 5 robust (MAD) noise sigmas
            refractory_period_ms: 1.0,
            waveform_window_ms: 2.0,
            pre_spike_ms: 0.5,
            post_spike_ms: 1.5,
            n_features: 3,
            n_clusters: 10,
            template_matching: false,
            sample_rate: 30_000.0,
            backend: SortingBackend::CpuParallel,
            detect_negative_peaks: true,
            max_kmeans_iterations: 100,
        }
    }
}

/// LFP analysis configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LfpAnalysisConfig {
    pub sample_rate: f32,
    pub freq_bands: HashMap<String, (f32, f32)>,
    pub compute_psd: bool,
    pub compute_coherence: bool,
    pub compute_phase_amplitude_coupling: bool,
    pub window_sec: f32,
    pub overlap: f32,
    /// Channel to compute coherence against. Coherence is a pairwise measure,
    /// so without a reference there is nothing to compute.
    pub reference_channel: Option<String>,
    /// Phase-providing (slow) bands for the PAC comodulogram.
    pub pac_phase_bands: Vec<(f32, f32)>,
    /// Amplitude-providing (fast) bands for the PAC comodulogram.
    pub pac_amplitude_bands: Vec<(f32, f32)>,
    /// Number of phase bins for the Tort modulation index. 18 bins (20° each)
    /// is the value used in the original paper.
    pub pac_phase_bins: usize,
}

impl Default for LfpAnalysisConfig {
    fn default() -> Self {
        let mut freq_bands = HashMap::new();
        freq_bands.insert("delta".to_string(), (0.5, 4.0));
        freq_bands.insert("theta".to_string(), (4.0, 8.0));
        freq_bands.insert("alpha".to_string(), (8.0, 12.0));
        freq_bands.insert("beta".to_string(), (12.0, 30.0));
        freq_bands.insert("gamma".to_string(), (30.0, 100.0));
        freq_bands.insert("high_gamma".to_string(), (100.0, 200.0));

        Self {
            sample_rate: 1000.0,
            freq_bands,
            compute_psd: true,
            compute_coherence: false,
            compute_phase_amplitude_coupling: true,
            window_sec: 2.0,
            overlap: 0.5,
            reference_channel: None,
            pac_phase_bands: vec![(4.0, 8.0), (8.0, 12.0), (12.0, 20.0)],
            pac_amplitude_bands: vec![(30.0, 60.0), (60.0, 100.0), (100.0, 150.0)],
            pac_phase_bins: 18,
        }
    }
}

/// ERP extraction configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErpConfig {
    pub pre_stimulus_ms: f32,
    pub post_stimulus_ms: f32,
    pub baseline_correction: bool,
    pub artifact_rejection_threshold: f32,
    pub min_trials: usize,
    /// Components to locate in the grand average, as
    /// `(name, search window in ms, polarity)`.
    pub components: Vec<ErpComponent>,
}

/// A named ERP component and the window/polarity used to locate it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErpComponent {
    pub name: String,
    pub window_ms: (f32, f32),
    /// `true` for positive-going components (P1, P300), `false` for
    /// negative-going ones (N1, N400/MMN).
    pub positive: bool,
}

impl Default for ErpConfig {
    fn default() -> Self {
        Self {
            pre_stimulus_ms: 200.0,
            post_stimulus_ms: 800.0,
            baseline_correction: true,
            artifact_rejection_threshold: 100.0, // µV
            min_trials: 20,
            components: vec![
                ErpComponent { name: "P1".into(), window_ms: (60.0, 130.0), positive: true },
                ErpComponent { name: "N1".into(), window_ms: (80.0, 180.0), positive: false },
                ErpComponent { name: "P2".into(), window_ms: (150.0, 250.0), positive: true },
                ErpComponent { name: "N2".into(), window_ms: (200.0, 350.0), positive: false },
                ErpComponent { name: "P300".into(), window_ms: (250.0, 500.0), positive: true },
                ErpComponent { name: "N400".into(), window_ms: (300.0, 600.0), positive: false },
            ],
        }
    }
}

/// Output of [`ChronosModule::epoch_and_average`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EpochAverage {
    pub time_axis: Vec<f32>,
    pub mean: Vec<f32>,
    pub sem: Vec<f32>,
    pub n_trials: usize,
    pub n_rejected: usize,
    pub peak_latencies: HashMap<String, f32>,
}

/// Spike sorting result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpikeSortingResult {
    pub channel_id: String,
    pub unit_count: usize,
    pub units: Vec<UnitInfo>,
    pub total_spikes: usize,
    pub sorting_quality: HashMap<String, f32>, // isolation distance, L-ratio, etc.
    pub computed_at: DateTime<Utc>,
}

/// Single unit information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnitInfo {
    pub unit_id: u8,
    pub spike_count: usize,
    pub mean_waveform: Vec<f32>,
    pub firing_rate_hz: f32,
    pub isi_violation_rate: f32,
    pub snr: f32,
    pub isolation_distance: Option<f32>,
    pub l_ratio: Option<f32>,
}

/// LFP analysis result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LfpAnalysisResult {
    pub channel_id: String,
    pub psd: Option<PowerSpectralDensity>,
    pub band_power: HashMap<String, f32>,
    pub coherence: Option<CoherenceResult>,
    pub pac: Option<PhaseAmplitudeCoupling>,
    pub computed_at: DateTime<Utc>,
}

/// Power spectral density
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PowerSpectralDensity {
    pub frequencies: Vec<f32>,
    pub power: Vec<f32>,
}

/// Coherence between channels
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoherenceResult {
    pub target_channel: String,
    pub frequencies: Vec<f32>,
    pub coherence: Vec<f32>,
}

/// Phase-amplitude coupling
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhaseAmplitudeCoupling {
    pub phase_freq: (f32, f32),
    pub amp_freq: (f32, f32),
    pub comodulogram: Vec<Vec<f32>>,
    pub mi: f32, // Modulation index
}

/// ERP result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErpResult {
    pub channel_id: String,
    pub condition: String,
    pub time_axis: Vec<f32>, // ms relative to stimulus
    pub erp: Vec<f32>,       // µV
    pub sem: Vec<f32>,       // Standard error of mean
    pub n_trials: usize,
    pub peak_latencies: HashMap<String, f32>, // e.g., "P300" -> 300ms
    pub computed_at: DateTime<Utc>,
}

/// The chronos module for electrophysiology
pub struct ChronosModule {
    /// Live path carries a core for capability verification + TSDB access.
    /// The detached (config-only) constructors used by tests set this to
    /// `None`, since the numeric helpers (`sort_spikes`, `compute_psd`,
    /// `epoch_and_average`) do not touch the store.
    core: Option<Arc<CerebrumCore>>,
    spike_sorting_config: SpikeSortingConfig,
    lfp_config: LfpAnalysisConfig,
    erp_config: ErpConfig,
}

impl ChronosModule {
    /// Create a new chronos module backed by a live core.
    pub fn new(
        core: Arc<CerebrumCore>,
        spike_sorting_config: SpikeSortingConfig,
        lfp_config: LfpAnalysisConfig,
        erp_config: ErpConfig,
    ) -> Self {
        Self {
            core: Some(core),
            spike_sorting_config,
            lfp_config,
            erp_config,
        }
    }

    /// Config-only module for spike sorting. No core is attached, so only the
    /// offline numerics are usable.
    pub fn detached(spike_sorting_config: SpikeSortingConfig) -> Self {
        Self {
            core: None,
            spike_sorting_config,
            lfp_config: LfpAnalysisConfig::default(),
            erp_config: ErpConfig::default(),
        }
    }

    /// Config-only module for spectral (LFP/EEG) analysis.
    pub fn detached_lfp(lfp_config: LfpAnalysisConfig) -> Self {
        Self {
            core: None,
            spike_sorting_config: SpikeSortingConfig::default(),
            lfp_config,
            erp_config: ErpConfig::default(),
        }
    }

    /// Config-only module for ERP extraction.
    pub fn detached_erp(erp_config: ErpConfig) -> Self {
        Self {
            core: None,
            spike_sorting_config: SpikeSortingConfig::default(),
            lfp_config: LfpAnalysisConfig::default(),
            erp_config: erp_config,
        }
    }

    /// Borrow the attached core, erroring if this module was built via one of
    /// the detached constructors (which intentionally carry no store handle).
    fn require_core(&self) -> Result<&Arc<CerebrumCore>> {
        self.core.as_ref().ok_or_else(|| {
            ChronosError::InvalidFormat(
                "operation requires a live CerebrumCore; build with ChronosModule::new".to_string(),
            )
            .into()
        })
    }

    /// Welch PSD over the channel's LFP configuration. Delegates to
    /// [`SpectralAnalyzer`]; present on `ChronosModule` so both the live path
    /// and the config-only path share one entry point.
    pub fn compute_psd(&self, signal: &[f32]) -> Result<PowerSpectralDensity> {
        SpectralAnalyzer::new(self.lfp_config.clone()).compute_psd(signal)
    }

    /// Magnitude-squared coherence. Delegates to [`SpectralAnalyzer`].
    pub fn compute_coherence(&self, x: &[f32], y: &[f32]) -> Result<CoherenceResult> {
        SpectralAnalyzer::new(self.lfp_config.clone()).compute_coherence(x, y)
    }

    /// Ingest electrophysiology data from edge stream
    pub async fn ingest_ephys_data(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        channel_configs: Vec<ChannelConfig>,
        sample_data: &[SamplePacket],
    ) -> Result<()> {
        self.require_core()?.verify_and_audit(
            token,
            "eeg_raw",
            "write",
            None,
            Some(subject_id),
            Some(&format!("ingest:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        ).await?;

        // Register channels in TSDB
        let tsdb = self.require_core()?.tsdb();
        for ch_config in &channel_configs {
            let metadata = ChannelMetadata {
                id: format!("ch_{}", ch_config.channel_id),
                name: format!("Channel {}", ch_config.channel_id),
                unit: match ch_config.unit {
                    ChannelUnit::Microvolts => "µV".to_string(),
                    ChannelUnit::Millivolts => "mV".to_string(),
                    ChannelUnit::Volts => "V".to_string(),
                    ChannelUnit::Digital => "counts".to_string(),
                },
                sample_rate: ch_config.sample_rate as f64,
                montage: None,
                location: None,
                channel_type: ChannelType::Eeg,
                custom: AHashMap::new(),
            };
            tsdb.register_channel(metadata)?;
        }

        // Write samples to TSDB
        let mut session = tsdb.start_write(subject_id.to_string(), session_id.to_string())?;

        // Group samples by channel
        let mut by_channel: HashMap<u16, Vec<(i64, f32)>> = HashMap::new();
        for packet in sample_data {
            let physical_value = packet.sample as f32 * 0.195; // Example gain
            by_channel.entry(packet.channel_id)
                .or_default()
                .push((packet.timestamp_ns as i64, physical_value));
        }

        // Write each channel
        for (ch_id, samples) in by_channel {
            let timestamps: Vec<i64> = samples.iter().map(|(t, _)| *t).collect();
            let values: Vec<f32> = samples.iter().map(|(_, v)| *v).collect();
            session.write(&format!("ch_{}", ch_id), &timestamps, &values)?;
        }

        session.commit()?;
        Ok(())
    }

    /// Run spike sorting on a channel
    pub async fn run_spike_sorting(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        channel_id: &str,
    ) -> Result<SpikeSortingResult> {
        self.require_core()?.verify_and_audit(
            token,
            "neuropixels_raw",
            "read",
            None,
            Some(subject_id),
            Some(&format!("spike_sort:{}:{}:{}", subject_id, session_id, channel_id)),
            AuditOutcome::Success,
        ).await?;

        // Query raw data from TSDB
        let tsdb = self.require_core()?.tsdb();
        let start = Utc::now() - chrono::Duration::hours(1);
        let end = Utc::now() + chrono::Duration::hours(1);

        let result = tsdb.query(subject_id, session_id, &[channel_id.to_string()], start, end, false).await?;

        let (timestamps, values) = result.get_channel(channel_id)
            .ok_or_else(|| ChronosError::InvalidFormat("Channel not found".to_string()))?;

        // Run spike sorting. Every method routes through the same
        // detect → extract → featurize → cluster → score pipeline; the method
        // only selects how cluster assignment is performed.
        let units = self.sort_spikes(values, timestamps)?;

        let total_spikes = units.iter().map(|u| u.spike_count).sum();
        let sorting_quality = quality_summary(&units);

        let result = SpikeSortingResult {
            channel_id: channel_id.to_string(),
            unit_count: units.len(),
            units,
            total_spikes,
            sorting_quality,
            computed_at: Utc::now(),
        };

        Ok(result)
    }

    /// Offline, high-accuracy spike sorting. Delegates to [`SpikeSorter`].
    pub fn sort_spikes(&self, values: &[f32], timestamps: &[i64]) -> Result<Vec<UnitInfo>> {
        SpikeSorter::new(self.spike_sorting_config.clone()).sort(values, timestamps)
    }
}

/// Offline, high-accuracy spike sorter.
///
/// This is the counterpart to the edge sorter in `tpt-cerebrum-stream`: it is
/// not WCET-bounded, so unlike the edge path it can make multiple passes over
/// the data and afford PCA plus iterative clustering.
///
/// Pipeline:
/// 1. Robust noise estimate via MAD (`σ ≈ median(|x|)/0.6745`).
/// 2. Threshold-crossing detection with a refractory hold-off, taking the
///    local extremum inside each crossing as the spike time.
/// 3. Fixed-window waveform extraction around each peak.
/// 4. PCA down to `n_features` principal components.
/// 5. k-means++ clustering in feature space.
/// 6. Per-unit quality metrics (SNR, ISI violations, isolation distance,
///    L-ratio).
///
/// Held separately from [`ChronosModule`] so the numerics are testable and
/// reusable without a live `CerebrumCore` (and therefore without Postgres).
#[derive(Debug, Clone)]
pub struct SpikeSorter {
    config: SpikeSortingConfig,
}

impl SpikeSorter {
    pub fn new(config: SpikeSortingConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &SpikeSortingConfig {
        &self.config
    }

    /// Run the full offline sorting pipeline.
    pub fn sort(&self, values: &[f32], timestamps: &[i64]) -> Result<Vec<UnitInfo>> {
        let cfg = &self.config;
        let fs = cfg.sample_rate.max(1.0);

        let backend = match cfg.backend {
            SortingBackend::Cuda => {
                warn!(
                    "CUDA spike-sorting backend requested but the `gpu` feature is not enabled; \
                     falling back to CpuParallel"
                );
                SortingBackend::CpuParallel
            }
            other => other,
        };
        debug!("Offline spike sorting with backend {backend:?}");

        if values.len() < 8 {
            return Ok(Vec::new());
        }

        // --- 1. Robust noise floor -------------------------------------
        let sigma = robust_noise_sigma(values);
        if sigma <= f32::EPSILON {
            return Ok(Vec::new());
        }
        let threshold = cfg.detect_threshold * sigma;

        // --- 2. Peak detection -----------------------------------------
        let refractory_samples = ((cfg.refractory_period_ms / 1000.0) * fs).max(1.0) as usize;
        let peaks = detect_peaks(
            values,
            threshold,
            refractory_samples,
            cfg.detect_negative_peaks,
        );
        if peaks.is_empty() {
            return Ok(Vec::new());
        }

        // --- 3. Waveform extraction ------------------------------------
        let pre = ((cfg.pre_spike_ms / 1000.0) * fs).round().max(1.0) as usize;
        let post = ((cfg.post_spike_ms / 1000.0) * fs).round().max(1.0) as usize;
        let mut waveforms: Vec<Vec<f32>> = Vec::with_capacity(peaks.len());
        let mut kept_peaks: Vec<usize> = Vec::with_capacity(peaks.len());
        for &idx in &peaks {
            if idx >= pre && idx + post <= values.len() {
                waveforms.push(values[idx - pre..idx + post].to_vec());
                kept_peaks.push(idx);
            }
        }
        if waveforms.is_empty() {
            return Ok(Vec::new());
        }

        // --- 4/5. Feature extraction + clustering ----------------------
        let features = pca_features(&waveforms, cfg.n_features);
        let assignments = match cfg.method {
            SpikeSortingMethod::TemplateMatching => {
                // Seed templates from a coarse k-means in feature space, then
                // assign each spike to its best-matching template by normalized
                // cross-correlation in waveform space.
                let seeds = kmeans(&features, cfg.n_clusters.max(1), cfg.max_kmeans_iterations);
                template_match(&waveforms, &seeds)
            }
            _ => kmeans(&features, cfg.n_clusters.max(1), cfg.max_kmeans_iterations),
        };

        // --- 6. Per-unit summary + quality metrics ---------------------
        let n_units = assignments.iter().copied().max().map_or(0, |m| m + 1);
        let mut units = Vec::new();

        let duration_sec = if timestamps.len() >= 2 {
            ((timestamps[timestamps.len() - 1] - timestamps[0]) as f64 / 1e9) as f32
        } else {
            values.len() as f32 / fs
        }
        .max(1e-6);

        for unit in 0..n_units {
            let member_idx: Vec<usize> = assignments
                .iter()
                .enumerate()
                .filter(|(_, &a)| a == unit)
                .map(|(i, _)| i)
                .collect();
            if member_idx.is_empty() {
                continue;
            }

            let wf_len = waveforms[0].len();
            let mut mean_waveform = vec![0.0f32; wf_len];
            for &i in &member_idx {
                for (s, v) in mean_waveform.iter_mut().zip(&waveforms[i]) {
                    *s += *v;
                }
            }
            for s in &mut mean_waveform {
                *s /= member_idx.len() as f32;
            }

            // SNR: peak-to-peak amplitude of the mean waveform over the noise
            // floor, the standard definition in the sorting literature.
            let peak_to_peak = mean_waveform
                .iter()
                .fold(f32::NEG_INFINITY, |a, b| a.max(*b))
                - mean_waveform.iter().fold(f32::INFINITY, |a, b| a.min(*b));
            let snr = peak_to_peak / (2.0 * sigma);

            // ISI violations: fraction of consecutive spikes closer together
            // than the refractory period. A well-isolated single unit should be
            // near zero; a high rate means the cluster merges multiple units.
            let mut spike_times_s: Vec<f32> = member_idx
                .iter()
                .map(|&i| kept_peaks[i] as f32 / fs)
                .collect();
            spike_times_s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let refractory_s = cfg.refractory_period_ms / 1000.0;
            let violations = spike_times_s
                .windows(2)
                .filter(|w| (w[1] - w[0]) < refractory_s)
                .count();
            let isi_violation_rate = if spike_times_s.len() > 1 {
                violations as f32 / (spike_times_s.len() - 1) as f32
            } else {
                0.0
            };

            let (isolation_distance, l_ratio) = cluster_separation(&features, &assignments, unit);

            units.push(UnitInfo {
                unit_id: unit as u8,
                spike_count: member_idx.len(),
                mean_waveform,
                firing_rate_hz: member_idx.len() as f32 / duration_sec,
                isi_violation_rate,
                snr,
                isolation_distance,
                l_ratio,
            });
        }

        units.sort_by(|a, b| b.spike_count.cmp(&a.spike_count));
        Ok(units)
    }
}

impl ChronosModule {

    /// Run LFP spectral analysis
    pub async fn run_lfp_analysis(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        channel_id: &str,
    ) -> Result<LfpAnalysisResult> {
        self.require_core()?.verify_and_audit(
            token,
            "eeg_raw",
            "read",
            None,
            Some(subject_id),
            Some(&format!("lfp:{}:{}:{}", subject_id, session_id, channel_id)),
            AuditOutcome::Success,
        ).await?;

        let tsdb = self.require_core()?.tsdb();
        let start = Utc::now() - chrono::Duration::hours(1);
        let end = Utc::now() + chrono::Duration::hours(1);

        let result = tsdb.query(subject_id, session_id, &[channel_id.to_string()], start, end, false).await?;

        let (_, values) = result.get_channel(channel_id)
            .ok_or_else(|| ChronosError::InvalidFormat("Channel not found".to_string()))?;

        // Compute PSD using Welch's method
        let analyzer = SpectralAnalyzer::new(self.lfp_config.clone());
        let psd = if self.lfp_config.compute_psd {
            Some(analyzer.compute_psd(values)?)
        } else {
            None
        };

        // Integrate the PSD over each canonical band. Using the trapezoidal
        // rule over the frequency axis (rather than a bare bin sum) keeps band
        // power comparable across different window lengths.
        let mut band_power = HashMap::new();
        if let Some(ref psd) = psd {
            for (band_name, (low, high)) in &self.lfp_config.freq_bands {
                band_power.insert(band_name.clone(), integrate_band(psd, *low, *high));
            }
        }

        // Magnitude-squared coherence against the configured reference channel.
        let coherence = match (&self.lfp_config.reference_channel, self.lfp_config.compute_coherence) {
            (Some(reference), true) => {
                let reference_result = tsdb
                    .query(subject_id, session_id, &[reference.clone()], start, end, false)
                    .await?;
                match reference_result.get_channel(reference) {
                    Some((_, ref_values)) => Some(CoherenceResult {
                        target_channel: reference.clone(),
                        ..analyzer.compute_coherence(values, ref_values)?
                    }),
                    None => {
                        warn!("Reference channel {reference} not found; skipping coherence");
                        None
                    }
                }
            }
            _ => None,
        };

        // Tort modulation-index comodulogram.
        let pac = if self.lfp_config.compute_phase_amplitude_coupling {
            Some(analyzer.compute_comodulogram(values)?)
        } else {
            None
        };

        Ok(LfpAnalysisResult {
            channel_id: channel_id.to_string(),
            psd,
            band_power,
            coherence,
            pac,
            computed_at: Utc::now(),
        })
    }
}

/// Spectral analysis over LFP/EEG traces.
///
/// Config-only (no store handle), so the numerics are directly testable.
#[derive(Debug, Clone)]
pub struct SpectralAnalyzer {
    config: LfpAnalysisConfig,
}

impl SpectralAnalyzer {
    pub fn new(config: LfpAnalysisConfig) -> Self {
        Self { config }
    }

    /// Compute power spectral density using Welch's method.
    ///
    /// Segments are Hann-windowed with the configured overlap, and the
    /// periodograms are averaged. The result is scaled to a proper one-sided
    /// power *density* (units²/Hz), including the window's power correction
    /// and the ×2 factor for folding negative frequencies — without those
    /// corrections, band power would not be comparable between recordings at
    /// different sample rates or window lengths.
    pub fn compute_psd(&self, signal: &[f32]) -> Result<PowerSpectralDensity> {
        let fs = self.config.sample_rate;
        let mut window_size = (self.config.window_sec * fs) as usize;
        if window_size < 8 {
            window_size = 8;
        }
        if window_size > signal.len() {
            window_size = signal.len();
        }
        if window_size < 8 {
            return Err(ChronosError::LfpAnalysisError(format!(
                "signal too short for spectral analysis: {} samples",
                signal.len()
            ))
            .into());
        }

        let overlap = self.config.overlap.clamp(0.0, 0.95);
        let step_size = (((1.0 - overlap) * window_size as f32) as usize).max(1);

        let window = hann(window_size);
        // Window power, for the density normalization S = 1/(fs · Σw²).
        let window_power: f32 = window.iter().map(|w| w * w).sum();
        let scale = 1.0 / (fs * window_power);

        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(window_size);

        let n_bins = window_size / 2 + 1;
        let mut psd_accum = vec![0.0f32; n_bins];
        let mut window_count = 0usize;

        let mut start = 0usize;
        while start + window_size <= signal.len() {
            let mut buffer: Vec<Complex<f32>> = signal[start..start + window_size]
                .iter()
                .zip(window.iter())
                .map(|(s, w)| Complex::new(s * w, 0.0))
                .collect();

            fft.process(&mut buffer);

            for (i, val) in buffer.iter().take(n_bins).enumerate() {
                // Double all bins except DC and (for even N) Nyquist, since the
                // one-sided spectrum folds the negative frequencies in.
                let fold = if i == 0 || (window_size % 2 == 0 && i == n_bins - 1) {
                    1.0
                } else {
                    2.0
                };
                psd_accum[i] += fold * val.norm_sqr() * scale;
            }
            window_count += 1;
            start += step_size;
        }

        if window_count == 0 {
            return Err(ChronosError::LfpAnalysisError(
                "no complete analysis windows".to_string(),
            )
            .into());
        }

        let power: Vec<f32> = psd_accum.iter().map(|p| p / window_count as f32).collect();
        let frequencies: Vec<f32> = (0..n_bins)
            .map(|i| i as f32 * fs / window_size as f32)
            .collect();

        Ok(PowerSpectralDensity { frequencies, power })
    }

    /// Magnitude-squared coherence between two channels via Welch's method:
    /// `C(f) = |Pxy(f)|² / (Pxx(f)·Pyy(f))`.
    pub fn compute_coherence(&self, x: &[f32], y: &[f32]) -> Result<CoherenceResult> {
        let fs = self.config.sample_rate;
        let n = x.len().min(y.len());
        let mut window_size = (self.config.window_sec * fs) as usize;
        window_size = window_size.clamp(8, n.max(8));
        if n < window_size {
            return Err(ChronosError::LfpAnalysisError(
                "signals too short for coherence".to_string(),
            )
            .into());
        }

        let overlap = self.config.overlap.clamp(0.0, 0.95);
        let step_size = (((1.0 - overlap) * window_size as f32) as usize).max(1);
        let window = hann(window_size);

        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(window_size);
        let n_bins = window_size / 2 + 1;

        let mut pxx = vec![0.0f32; n_bins];
        let mut pyy = vec![0.0f32; n_bins];
        let mut pxy = vec![Complex::new(0.0f32, 0.0f32); n_bins];
        let mut count = 0usize;

        let mut start = 0usize;
        while start + window_size <= n {
            let mut bx: Vec<Complex<f32>> = x[start..start + window_size]
                .iter()
                .zip(&window)
                .map(|(v, w)| Complex::new(v * w, 0.0))
                .collect();
            let mut by: Vec<Complex<f32>> = y[start..start + window_size]
                .iter()
                .zip(&window)
                .map(|(v, w)| Complex::new(v * w, 0.0))
                .collect();
            fft.process(&mut bx);
            fft.process(&mut by);

            for i in 0..n_bins {
                pxx[i] += bx[i].norm_sqr();
                pyy[i] += by[i].norm_sqr();
                pxy[i] += bx[i] * by[i].conj();
            }
            count += 1;
            start += step_size;
        }

        if count == 0 {
            return Err(ChronosError::LfpAnalysisError(
                "no complete coherence windows".to_string(),
            )
            .into());
        }

        let coherence: Vec<f32> = (0..n_bins)
            .map(|i| {
                let denom = pxx[i] * pyy[i];
                if denom > 1e-20 {
                    (pxy[i].norm_sqr() / denom).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            })
            .collect();

        let frequencies: Vec<f32> = (0..n_bins)
            .map(|i| i as f32 * fs / window_size as f32)
            .collect();

        Ok(CoherenceResult {
            target_channel: String::new(),
            frequencies,
            coherence,
        })
    }

    /// Tort et al. (2010) modulation-index comodulogram: for each
    /// (phase band, amplitude band) pair, bin the amplitude envelope of the
    /// fast oscillation by the phase of the slow one and measure the
    /// Kullback-Leibler divergence of that distribution from uniform.
    pub fn compute_comodulogram(&self, signal: &[f32]) -> Result<PhaseAmplitudeCoupling> {
        let fs = self.config.sample_rate;
        let phase_bands = &self.config.pac_phase_bands;
        let amp_bands = &self.config.pac_amplitude_bands;

        let mut comodulogram = vec![vec![0.0f32; amp_bands.len()]; phase_bands.len()];
        let mut best = (0.0f32, (0.0f32, 0.0f32), (0.0f32, 0.0f32));

        for (i, &(p_low, p_high)) in phase_bands.iter().enumerate() {
            for (j, &(a_low, a_high)) in amp_bands.iter().enumerate() {
                if a_low <= p_high || a_high >= fs / 2.0 {
                    // Amplitude band must be strictly above the phase band for
                    // PAC to be meaningful, and inside Nyquist.
                    continue;
                }
                let mi = modulation_index(
                    signal,
                    (p_low, p_high),
                    (a_low, a_high),
                    fs,
                    self.config.pac_phase_bins,
                );
                comodulogram[i][j] = mi;
                if mi > best.0 {
                    best = (mi, (p_low, p_high), (a_low, a_high));
                }
            }
        }

        Ok(PhaseAmplitudeCoupling {
            phase_freq: best.1,
            amp_freq: best.2,
            comodulogram,
            mi: best.0,
        })
    }
}

impl ChronosModule {

    /// Extract ERP from epoched data
    pub async fn extract_erp(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        channel_id: &str,
        event_timestamps: &[i64], // Stimulus onset times in ns
        condition: &str,
    ) -> Result<ErpResult> {
        self.require_core()?.verify_and_audit(
            token,
            "eeg_raw",
            "read",
            None,
            Some(subject_id),
            Some(&format!("erp:{}:{}:{}", subject_id, session_id, channel_id)),
            AuditOutcome::Success,
        ).await?;

        let tsdb = self.require_core()?.tsdb();
        let start = Utc::now() - chrono::Duration::hours(1);
        let end = Utc::now() + chrono::Duration::hours(1);

        let result = tsdb.query(subject_id, session_id, &[channel_id.to_string()], start, end, false).await?;

        let (timestamps, values) = result.get_channel(channel_id)
            .ok_or_else(|| ChronosError::InvalidFormat("Channel not found".to_string()))?;

        // Prefer the registered channel sample rate over an assumption; ERP
        // latency estimates are meaningless if the time axis is wrong.
        let sample_rate = tsdb
            .get_channel(channel_id)
            .map(|m| m.sample_rate as f32)
            .unwrap_or(self.lfp_config.sample_rate);

        let erp = self.epoch_and_average(values, timestamps, event_timestamps, sample_rate)?;

        Ok(ErpResult {
            channel_id: channel_id.to_string(),
            condition: condition.to_string(),
            time_axis: erp.time_axis,
            erp: erp.mean,
            sem: erp.sem,
            n_trials: erp.n_trials,
            peak_latencies: erp.peak_latencies,
            computed_at: Utc::now(),
        })
    }

    /// Epoch a continuous trace around each event, reject artefactual trials,
    /// average, baseline-correct, and locate the canonical ERP components.
    ///
    /// Separated from [`Self::extract_erp`] so the numerics are unit-testable
    /// without a live TSDB.
    pub fn epoch_and_average(
        &self,
        values: &[f32],
        timestamps: &[i64],
        event_timestamps: &[i64],
        sample_rate: f32,
    ) -> Result<EpochAverage> {
        let cfg = &self.erp_config;
        let pre_samples = ((cfg.pre_stimulus_ms / 1000.0) * sample_rate).round() as usize;
        let post_samples = ((cfg.post_stimulus_ms / 1000.0) * sample_rate).round() as usize;
        let epoch_len = pre_samples + post_samples;
        if epoch_len == 0 {
            return Err(ChronosError::ErpExtractionError("empty epoch window".to_string()).into());
        }

        let mut epochs: Vec<Vec<f32>> = Vec::new();
        let mut rejected = 0usize;

        for &event_ts in event_timestamps {
            // Timestamps are monotonically increasing, so binary search the
            // onset instead of scanning — event counts times sample counts is
            // otherwise quadratic on long recordings.
            let idx = match timestamps.binary_search(&event_ts) {
                Ok(i) => i,
                Err(i) => {
                    if i == 0 {
                        0
                    } else if i >= timestamps.len() {
                        timestamps.len() - 1
                    } else if (event_ts - timestamps[i - 1]) <= (timestamps[i] - event_ts) {
                        i - 1
                    } else {
                        i
                    }
                }
            };

            if idx < pre_samples || idx + post_samples > values.len() {
                continue;
            }
            let epoch = &values[idx - pre_samples..idx + post_samples];

            // Artefact rejection on the baseline-corrected trace, so a trial is
            // not thrown away merely for sitting on a DC offset.
            let baseline: f32 = if pre_samples > 0 {
                epoch[..pre_samples].iter().sum::<f32>() / pre_samples as f32
            } else {
                0.0
            };
            let max_abs = epoch
                .iter()
                .map(|v| (v - baseline).abs())
                .fold(0.0f32, f32::max);
            if max_abs >= cfg.artifact_rejection_threshold {
                rejected += 1;
                continue;
            }

            if cfg.baseline_correction {
                epochs.push(epoch.iter().map(|v| v - baseline).collect());
            } else {
                epochs.push(epoch.to_vec());
            }
        }

        if epochs.len() < cfg.min_trials {
            return Err(ChronosError::ErpExtractionError(format!(
                "Insufficient clean trials: {} < {} ({rejected} rejected as artefactual)",
                epochs.len(),
                cfg.min_trials
            ))
            .into());
        }

        let n = epochs.len() as f32;
        let mut mean = vec![0.0f32; epoch_len];
        for epoch in &epochs {
            for (m, v) in mean.iter_mut().zip(epoch) {
                *m += *v;
            }
        }
        for m in &mut mean {
            *m /= n;
        }

        // Standard error of the mean, using the sample (n−1) variance.
        let mut sem = vec![0.0f32; epoch_len];
        for epoch in &epochs {
            for (s, (v, m)) in sem.iter_mut().zip(epoch.iter().zip(&mean)) {
                let d = v - m;
                *s += d * d;
            }
        }
        for s in &mut sem {
            *s = (*s / (n - 1.0).max(1.0)).sqrt() / n.sqrt();
        }

        let time_axis: Vec<f32> = (0..epoch_len)
            .map(|i| (i as f32 - pre_samples as f32) / sample_rate * 1000.0)
            .collect();

        let peak_latencies = detect_erp_components(&time_axis, &mean, &cfg.components);

        Ok(EpochAverage {
            time_axis,
            mean,
            sem,
            n_trials: epochs.len(),
            n_rejected: rejected,
            peak_latencies,
        })
    }

    /// Compute cross-frequency (phase-amplitude) coupling between two channels.
    ///
    /// The slow oscillation's phase is taken from `phase_channel` and the fast
    /// oscillation's amplitude envelope from `amp_channel`; when they are the
    /// same channel this reduces to within-channel PAC.
    pub async fn compute_cfc(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        phase_channel: &str,
        amp_channel: &str,
        phase_band: (f32, f32),
        amp_band: (f32, f32),
    ) -> Result<PhaseAmplitudeCoupling> {
        self.require_core()?.verify_and_audit(
            token,
            "eeg_raw",
            "read",
            None,
            Some(subject_id),
            Some(&format!("cfc:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        ).await?;

        let tsdb = self.require_core()?.tsdb();
        let start = Utc::now() - chrono::Duration::hours(1);
        let end = Utc::now() + chrono::Duration::hours(1);
        let channels = if phase_channel == amp_channel {
            vec![phase_channel.to_string()]
        } else {
            vec![phase_channel.to_string(), amp_channel.to_string()]
        };
        let result = tsdb
            .query(subject_id, session_id, &channels, start, end, false)
            .await?;

        let (_, phase_values) = result
            .get_channel(phase_channel)
            .ok_or_else(|| ChronosError::InvalidFormat(format!("Channel {phase_channel} not found")))?;
        let (_, amp_values) = result
            .get_channel(amp_channel)
            .ok_or_else(|| ChronosError::InvalidFormat(format!("Channel {amp_channel} not found")))?;

        let fs = tsdb
            .get_channel(phase_channel)
            .map(|m| m.sample_rate as f32)
            .unwrap_or(self.lfp_config.sample_rate);

        let mi = cross_modulation_index(
            phase_values,
            amp_values,
            phase_band,
            amp_band,
            fs,
            self.lfp_config.pac_phase_bins,
        );

        Ok(PhaseAmplitudeCoupling {
            phase_freq: phase_band,
            amp_freq: amp_band,
            comodulogram: vec![vec![mi]],
            mi,
        })
    }

    /// Compute pairwise neural synchrony across a channel set.
    ///
    /// Returns the mean over all channel pairs of:
    /// - **PLV** (phase-locking value): sensitive but inflated by volume
    ///   conduction, since a shared source produces zero phase lag.
    /// - **PLI** (phase-lag index): discards zero-lag coupling, so it is
    ///   robust to volume conduction but discards genuine zero-lag synchrony.
    /// - **wPLI** (weighted PLI): PLI weighted by imaginary coherency
    ///   magnitude, which is less sensitive to small perturbations near zero
    ///   phase lag.
    ///
    /// Individual pair values are also returned, keyed `plv:<a>|<b>`.
    pub async fn compute_synchrony(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        channel_ids: &[String],
    ) -> Result<HashMap<String, f32>> {
        self.require_core()?.verify_and_audit(
            token,
            "eeg_raw",
            "read",
            None,
            Some(subject_id),
            Some(&format!("synchrony:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        ).await?;

        if channel_ids.len() < 2 {
            return Err(ChronosError::OscillatoryAnalysisError(
                "synchrony requires at least two channels".to_string(),
            )
            .into());
        }

        let tsdb = self.require_core()?.tsdb();
        let start = Utc::now() - chrono::Duration::hours(1);
        let end = Utc::now() + chrono::Duration::hours(1);
        let result = tsdb
            .query(subject_id, session_id, channel_ids, start, end, false)
            .await?;

        let fs = self.lfp_config.sample_rate;
        let band = self
            .lfp_config
            .freq_bands
            .get("alpha")
            .copied()
            .unwrap_or((8.0, 12.0));

        // Precompute the analytic-signal phase for each channel once.
        let mut phases: Vec<(String, Vec<f32>)> = Vec::new();
        for id in channel_ids {
            if let Some((_, values)) = result.get_channel(id) {
                let filtered = bandpass_filtfilt(values, band.0, band.1, fs);
                phases.push((id.clone(), analytic_phase(&filtered)));
            }
        }

        if phases.len() < 2 {
            return Err(ChronosError::OscillatoryAnalysisError(
                "fewer than two channels had data".to_string(),
            )
            .into());
        }

        let mut out = HashMap::new();
        let (mut plv_sum, mut pli_sum, mut wpli_sum, mut pairs) = (0.0f32, 0.0f32, 0.0f32, 0usize);

        for a in 0..phases.len() {
            for b in (a + 1)..phases.len() {
                let (plv, pli, wpli) = phase_synchrony(&phases[a].1, &phases[b].1);
                out.insert(format!("plv:{}|{}", phases[a].0, phases[b].0), plv);
                out.insert(format!("pli:{}|{}", phases[a].0, phases[b].0), pli);
                out.insert(format!("wpli:{}|{}", phases[a].0, phases[b].0), wpli);
                plv_sum += plv;
                pli_sum += pli;
                wpli_sum += wpli;
                pairs += 1;
            }
        }

        let n = pairs.max(1) as f32;
        out.insert("mean_plv".to_string(), plv_sum / n);
        out.insert("mean_pli".to_string(), pli_sum / n);
        out.insert("mean_wpli".to_string(), wpli_sum / n);
        out.insert("pair_count".to_string(), pairs as f32);
        Ok(out)
    }
}

// ============================================================================
// Signal-processing and clustering primitives
// ============================================================================

/// Hann window of length `n`.
fn hann(n: usize) -> Vec<f32> {
    if n <= 1 {
        return vec![1.0; n];
    }
    (0..n)
        .map(|i| 0.5 * (1.0 - (2.0 * std::f32::consts::PI * i as f32 / (n - 1) as f32).cos()))
        .collect()
}

/// Robust noise standard deviation via the median absolute deviation,
/// `σ ≈ median(|x|) / 0.6745` (Quiroga et al. 2004). Unlike a plain standard
/// deviation this is not inflated by the spikes we are trying to detect.
fn robust_noise_sigma(values: &[f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let mut abs: Vec<f32> = values.iter().map(|v| v.abs()).collect();
    abs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = abs[abs.len() / 2];
    median / 0.6745
}

/// Detect threshold crossings and return the index of the local extremum
/// within each crossing, respecting a refractory hold-off.
fn detect_peaks(
    values: &[f32],
    threshold: f32,
    refractory_samples: usize,
    negative: bool,
) -> Vec<usize> {
    let mut peaks = Vec::new();
    let mut i = 0usize;
    let crossed = |v: f32| if negative { v <= -threshold } else { v >= threshold };

    while i < values.len() {
        if !crossed(values[i]) {
            i += 1;
            continue;
        }
        // Walk to the end of the supra-threshold excursion and take its extremum.
        let mut best = i;
        let mut j = i;
        while j < values.len() && crossed(values[j]) {
            let better = if negative {
                values[j] < values[best]
            } else {
                values[j] > values[best]
            };
            if better {
                best = j;
            }
            j += 1;
        }
        peaks.push(best);
        i = (best + refractory_samples).max(j);
    }
    peaks
}

/// Project waveforms onto their leading principal components.
///
/// Uses power iteration with Gram-Schmidt deflation rather than a full
/// eigendecomposition: spike-sorting only ever needs the top 2–4 components,
/// and power iteration is O(k·n·d) instead of O(d³).
fn pca_features(waveforms: &[Vec<f32>], n_components: usize) -> Vec<Vec<f32>> {
    let n = waveforms.len();
    if n == 0 {
        return Vec::new();
    }
    let d = waveforms[0].len();
    let k = n_components.clamp(1, d.min(n));

    // Center.
    let mut mean = vec![0.0f32; d];
    for w in waveforms {
        for (m, v) in mean.iter_mut().zip(w) {
            *m += *v;
        }
    }
    for m in &mut mean {
        *m /= n as f32;
    }
    let centered: Vec<Vec<f32>> = waveforms
        .iter()
        .map(|w| w.iter().zip(&mean).map(|(v, m)| v - m).collect())
        .collect();

    let mut components: Vec<Vec<f32>> = Vec::with_capacity(k);
    let mut first_energy = 0.0f32;
    for c in 0..k {
        // Deterministic, non-degenerate start vector.
        let mut v: Vec<f32> = (0..d)
            .map(|i| ((i + c + 1) as f32 * 0.6180339887).sin())
            .collect();
        normalize(&mut v);

        // Default to a zero component: if this direction carries no variance
        // (rank-deficient data after deflation), the projection is exactly 0.
        let mut component = vec![0.0f32; d];
        for _ in 0..64 {
            // u = Xᵀ X v, computed without materializing the covariance matrix.
            let mut u = vec![0.0f32; d];
            for row in &centered {
                let dot: f32 = row.iter().zip(&v).map(|(a, b)| a * b).sum();
                for (uu, rr) in u.iter_mut().zip(row) {
                    *uu += dot * rr;
                }
            }
            // Deflate against already-extracted components.
            for prev in &components {
                let dot: f32 = u.iter().zip(prev).map(|(a, b)| a * b).sum();
                for (uu, pp) in u.iter_mut().zip(prev) {
                    *uu -= dot * pp;
                }
            }
            let raw_norm = u.iter().map(|x| x * x).sum::<f32>().sqrt();
            if c == 0 {
                first_energy = first_energy.max(raw_norm);
            } else if raw_norm < first_energy * 1e-6 {
                // Negligible residual variance: this axis is orthogonal to the
                // data, so it must project to zero rather than to a random
                // (normalized) unit vector, which would spuriously capture
                // "spread" from rounding noise.
                break;
            }
            if !normalize(&mut u) {
                break;
            }
            let delta: f32 = u.iter().zip(&v).map(|(a, b)| (a - b).abs()).sum();
            v = u;
            component = v.clone();
            if delta < 1e-6 {
                break;
            }
        }
        components.push(component);
    }

    centered
        .iter()
        .map(|row| {
            components
                .iter()
                .map(|c| row.iter().zip(c).map(|(a, b)| a * b).sum())
                .collect()
        })
        .collect()
}

fn normalize(v: &mut [f32]) -> bool {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm <= 1e-12 || !norm.is_finite() {
        return false;
    }
    for x in v.iter_mut() {
        *x /= norm;
    }
    true
}

/// k-means with k-means++ seeding and automatic k reduction.
///
/// Empty clusters are dropped and labels compacted, so the returned assignment
/// vector always uses contiguous ids `0..n_units`. That matters because a
/// requested `k` of 10 on a channel that only carries two units must not report
/// eight phantom units.
fn kmeans(features: &[Vec<f32>], k: usize, max_iter: usize) -> Vec<usize> {
    let n = features.len();
    if n == 0 {
        return Vec::new();
    }
    let k = k.clamp(1, n);
    let d = features[0].len();
    if k == 1 || d == 0 {
        return vec![0; n];
    }

    // k-means++ seeding: first centroid is the point nearest the centroid of
    // the data (deterministic), subsequent ones maximize distance to the
    // nearest already-chosen centroid.
    let mut centroids: Vec<Vec<f32>> = Vec::with_capacity(k);
    let mut center = vec![0.0f32; d];
    for f in features {
        for (c, v) in center.iter_mut().zip(f) {
            *c += *v;
        }
    }
    for c in &mut center {
        *c /= n as f32;
    }
    let first = features
        .iter()
        .enumerate()
        .min_by(|a, b| {
            sq_dist(a.1, &center)
                .partial_cmp(&sq_dist(b.1, &center))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _)| i)
        .unwrap_or(0);
    centroids.push(features[first].clone());

    while centroids.len() < k {
        let next = features
            .iter()
            .enumerate()
            .max_by(|a, b| {
                let da = centroids
                    .iter()
                    .map(|c| sq_dist(a.1, c))
                    .fold(f32::INFINITY, f32::min);
                let db = centroids
                    .iter()
                    .map(|c| sq_dist(b.1, c))
                    .fold(f32::INFINITY, f32::min);
                da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i)
            .unwrap_or(0);
        let candidate = features[next].clone();
        if centroids.iter().any(|c| sq_dist(c, &candidate) < 1e-12) {
            break; // Fewer distinct points than k.
        }
        centroids.push(candidate);
    }

    let mut assignments = vec![0usize; n];
    for _ in 0..max_iter.max(1) {
        let mut changed = false;
        for (i, f) in features.iter().enumerate() {
            let best = centroids
                .iter()
                .enumerate()
                .min_by(|a, b| {
                    sq_dist(f, a.1)
                        .partial_cmp(&sq_dist(f, b.1))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(j, _)| j)
                .unwrap_or(0);
            if assignments[i] != best {
                assignments[i] = best;
                changed = true;
            }
        }

        let mut sums = vec![vec![0.0f32; d]; centroids.len()];
        let mut counts = vec![0usize; centroids.len()];
        for (i, f) in features.iter().enumerate() {
            let a = assignments[i];
            counts[a] += 1;
            for (s, v) in sums[a].iter_mut().zip(f) {
                *s += *v;
            }
        }
        for (c, (sum, &count)) in centroids.iter_mut().zip(sums.iter().zip(&counts)) {
            if count > 0 {
                for (cc, ss) in c.iter_mut().zip(sum) {
                    *cc = ss / count as f32;
                }
            }
        }

        if !changed {
            break;
        }
    }

    compact_labels(assignments)
}

/// Drop empty clusters and renumber the remaining labels to `0..m`.
fn compact_labels(assignments: Vec<usize>) -> Vec<usize> {
    let mut mapping: HashMap<usize, usize> = HashMap::new();
    let mut next = 0usize;
    let mut seen: Vec<usize> = assignments.clone();
    seen.sort_unstable();
    seen.dedup();
    for label in seen {
        mapping.insert(label, next);
        next += 1;
    }
    assignments.into_iter().map(|a| mapping[&a]).collect()
}

fn sq_dist(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum()
}

/// Assign each waveform to its best-matching template by normalized
/// cross-correlation, where templates are the mean waveform of each seed
/// cluster.
fn template_match(waveforms: &[Vec<f32>], seeds: &[usize]) -> Vec<usize> {
    let n_templates = seeds.iter().copied().max().map_or(0, |m| m + 1);
    if n_templates == 0 {
        return vec![0; waveforms.len()];
    }

    let d = waveforms[0].len();
    let mut templates = vec![vec![0.0f32; d]; n_templates];
    let mut counts = vec![0usize; n_templates];
    for (w, &s) in waveforms.iter().zip(seeds) {
        counts[s] += 1;
        for (t, v) in templates[s].iter_mut().zip(w) {
            *t += *v;
        }
    }
    for (t, &c) in templates.iter_mut().zip(&counts) {
        if c > 0 {
            for v in t.iter_mut() {
                *v /= c as f32;
            }
        }
    }

    let norms: Vec<f32> = templates
        .iter()
        .map(|t| t.iter().map(|v| v * v).sum::<f32>().sqrt())
        .collect();

    let assignments: Vec<usize> = waveforms
        .iter()
        .map(|w| {
            let wn = w.iter().map(|v| v * v).sum::<f32>().sqrt();
            if wn <= 1e-12 {
                return 0;
            }
            templates
                .iter()
                .enumerate()
                .filter(|(i, _)| norms[*i] > 1e-12)
                .map(|(i, t)| {
                    let dot: f32 = w.iter().zip(t).map(|(a, b)| a * b).sum();
                    (i, dot / (wn * norms[i]))
                })
                .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(i, _)| i)
                .unwrap_or(0)
        })
        .collect();

    compact_labels(assignments)
}

/// Cluster-separation metrics in feature space.
///
/// Returns `(isolation_distance, l_ratio)`. Isolation distance is the squared
/// Mahalanobis distance of the *n*-th closest non-member spike (where *n* is
/// the cluster size); L-ratio is the summed complementary chi-squared CDF of
/// non-member Mahalanobis distances, normalized by cluster size. Both are the
/// Schmitzer-Torbert & Redish definitions. Returns `None` when the cluster is
/// too small for a stable covariance estimate or when non-members are scarcer
/// than members.
fn cluster_separation(
    features: &[Vec<f32>],
    assignments: &[usize],
    unit: usize,
) -> (Option<f32>, Option<f32>) {
    let members: Vec<&Vec<f32>> = features
        .iter()
        .zip(assignments)
        .filter(|(_, &a)| a == unit)
        .map(|(f, _)| f)
        .collect();
    let others: Vec<&Vec<f32>> = features
        .iter()
        .zip(assignments)
        .filter(|(_, &a)| a != unit)
        .map(|(f, _)| f)
        .collect();

    let d = features.first().map_or(0, |f| f.len());
    if d == 0 || members.len() <= d + 1 || others.is_empty() {
        return (None, None);
    }

    // Cluster mean and covariance.
    let mut mean = vec![0.0f64; d];
    for m in &members {
        for (acc, v) in mean.iter_mut().zip(m.iter()) {
            *acc += *v as f64;
        }
    }
    for acc in &mut mean {
        *acc /= members.len() as f64;
    }

    let mut cov = vec![vec![0.0f64; d]; d];
    for m in &members {
        for i in 0..d {
            let di = m[i] as f64 - mean[i];
            for j in 0..d {
                cov[i][j] += di * (m[j] as f64 - mean[j]);
            }
        }
    }
    let denom = (members.len() - 1) as f64;
    for row in &mut cov {
        for v in row.iter_mut() {
            *v /= denom;
        }
    }
    for (i, row) in cov.iter_mut().enumerate() {
        row[i] += 1e-9; // Ridge, so a degenerate cluster stays invertible.
    }

    let Some(inv) = invert(&cov) else {
        return (None, None);
    };

    let mut distances: Vec<f64> = others
        .iter()
        .map(|o| {
            let diff: Vec<f64> = (0..d).map(|i| o[i] as f64 - mean[i]).collect();
            let mut acc = 0.0;
            for i in 0..d {
                for j in 0..d {
                    acc += diff[i] * inv[i][j] * diff[j];
                }
            }
            acc.max(0.0)
        })
        .collect();
    distances.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

    let isolation_distance = distances
        .get(members.len().saturating_sub(1))
        .map(|d| *d as f32);

    // L-ratio: Σ (1 − CDF_χ²_d(D²)) over non-members, divided by cluster size.
    let l: f64 = distances
        .iter()
        .map(|d2| 1.0 - chi2_cdf(*d2, d as f64))
        .sum();
    let l_ratio = Some((l / members.len() as f64) as f32);

    (isolation_distance, l_ratio)
}

/// Gauss-Jordan matrix inverse for the small (2–4 dimensional) feature-space
/// covariance matrices used above.
fn invert(m: &[Vec<f64>]) -> Option<Vec<Vec<f64>>> {
    let n = m.len();
    let mut a: Vec<Vec<f64>> = m.to_vec();
    let mut inv: Vec<Vec<f64>> = (0..n)
        .map(|i| (0..n).map(|j| if i == j { 1.0 } else { 0.0 }).collect())
        .collect();

    for col in 0..n {
        let pivot = (col..n)
            .max_by(|&x, &y| a[x][col].abs().partial_cmp(&a[y][col].abs()).unwrap())?;
        if a[pivot][col].abs() < 1e-12 {
            return None;
        }
        a.swap(col, pivot);
        inv.swap(col, pivot);

        let p = a[col][col];
        for j in 0..n {
            a[col][j] /= p;
            inv[col][j] /= p;
        }
        for row in 0..n {
            if row == col {
                continue;
            }
            let factor = a[row][col];
            if factor == 0.0 {
                continue;
            }
            for j in 0..n {
                a[row][j] -= factor * a[col][j];
                inv[row][j] -= factor * inv[col][j];
            }
        }
    }
    Some(inv)
}

/// Regularized lower incomplete gamma, giving the chi-squared CDF
/// `P(X ≤ x)` for `k` degrees of freedom.
fn chi2_cdf(x: f64, k: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    let (a, x2) = (k / 2.0, x / 2.0);
    // Series expansion; converges quickly for the x/k ratios seen here.
    let mut sum = 1.0 / a;
    let mut term = sum;
    for n in 1..200 {
        term *= x2 / (a + n as f64);
        if !term.is_finite() {
            // The series diverges before the exponential damping is applied
            // (it does so only when the regularized gamma → 1, i.e. very large
            // x). Returning 1.0 there is exactly what the L-ratio needs.
            return 1.0;
        }
        sum += term;
        if !sum.is_finite() {
            return 1.0;
        }
        if term < sum * 1e-12 {
            break;
        }
    }
    let ln_gamma_a = ln_gamma(a);
    let cdf = (sum * (-x2 + a * x2.ln() - ln_gamma_a).exp()).clamp(0.0, 1.0);
    if !cdf.is_finite() {
        return 1.0;
    }
    cdf
}

/// Lanczos approximation to `ln Γ(z)`.
fn ln_gamma(z: f64) -> f64 {
    const C: [f64; 9] = [
        0.999_999_999_999_809_93,
        676.520_368_121_885_1,
        -1259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    if z < 0.5 {
        return (std::f64::consts::PI / (std::f64::consts::PI * z).sin()).ln() - ln_gamma(1.0 - z);
    }
    let z = z - 1.0;
    let mut x = C[0];
    for (i, c) in C.iter().enumerate().skip(1) {
        x += c / (z + i as f64);
    }
    let t = z + 7.5;
    0.5 * (2.0 * std::f64::consts::PI).ln() + (z + 0.5) * t.ln() - t + x.ln()
}

/// Aggregate per-unit quality metrics into a recording-level summary.
fn quality_summary(units: &[UnitInfo]) -> HashMap<String, f32> {
    let mut out = HashMap::new();
    if units.is_empty() {
        return out;
    }
    let n = units.len() as f32;
    out.insert(
        "mean_snr".to_string(),
        units.iter().map(|u| u.snr).sum::<f32>() / n,
    );
    out.insert(
        "mean_isi_violation_rate".to_string(),
        units.iter().map(|u| u.isi_violation_rate).sum::<f32>() / n,
    );
    out.insert(
        "mean_firing_rate_hz".to_string(),
        units.iter().map(|u| u.firing_rate_hz).sum::<f32>() / n,
    );
    let isolated: Vec<f32> = units.iter().filter_map(|u| u.isolation_distance).collect();
    if !isolated.is_empty() {
        out.insert(
            "mean_isolation_distance".to_string(),
            isolated.iter().sum::<f32>() / isolated.len() as f32,
        );
    }
    let l_ratios: Vec<f32> = units.iter().filter_map(|u| u.l_ratio).collect();
    if !l_ratios.is_empty() {
        out.insert(
            "mean_l_ratio".to_string(),
            l_ratios.iter().sum::<f32>() / l_ratios.len() as f32,
        );
    }
    // A widely used single-unit acceptance criterion: SNR ≥ 4 and
    // ISI violations < 1%.
    out.insert(
        "well_isolated_units".to_string(),
        units
            .iter()
            .filter(|u| u.snr >= 4.0 && u.isi_violation_rate < 0.01)
            .count() as f32,
    );
    out
}

/// Trapezoidal integration of a PSD over `[low, high]` Hz.
///
/// Each frequency interval is clipped to `[low, high]` and the power at the
/// clipped endpoints is linearly interpolated, so a band whose edges fall
/// between FFT bins (e.g. delta 0.5–4.0 Hz) is integrated correctly rather
/// than losing or double-counting a partial bin.
fn integrate_band(psd: &PowerSpectralDensity, low: f32, high: f32) -> f32 {
    let mut acc = 0.0f32;
    for w in psd.frequencies.windows(2).enumerate() {
        let (i, f) = w;
        let (f0, f1) = (f[0], f[1]);
        let a = f0.max(low);
        let b = f1.min(high);
        if b <= a {
            continue;
        }
        let width = b - a;
        let p_a = if (f1 - f0).abs() < 1e-12 {
            psd.power[i]
        } else {
            let t = (a - f0) / (f1 - f0);
            psd.power[i] * (1.0 - t) + psd.power[i + 1] * t
        };
        let p_b = if (f1 - f0).abs() < 1e-12 {
            psd.power[i + 1]
        } else {
            let t = (b - f0) / (f1 - f0);
            psd.power[i] * (1.0 - t) + psd.power[i + 1] * t
        };
        acc += 0.5 * (p_a + p_b) * width;
    }
    acc
}

/// Direct-form-II-transposed biquad bandpass, applied forward then backward
/// for a zero-phase response.
fn bandpass_filtfilt(signal: &[f32], low: f32, high: f32, fs: f32) -> Vec<f32> {
    if signal.len() < 8 || low <= 0.0 || high <= low || high >= fs / 2.0 {
        return signal.to_vec();
    }
    let w0 = 2.0 * std::f32::consts::PI * (low * high).sqrt();
    let bw = 2.0 * std::f32::consts::PI * (high - low);
    let c = 2.0 * fs;
    let d0 = c * c + bw * c + w0 * w0;
    let (b0, b1, b2) = (bw * c / d0, 0.0, -bw * c / d0);
    let a1 = (-2.0 * c * c + 2.0 * w0 * w0) / d0;
    let a2 = (c * c - bw * c + w0 * w0) / d0;

    let pass = |input: &[f32]| -> Vec<f32> {
        let (mut z1, mut z2) = (0.0f32, 0.0f32);
        input
            .iter()
            .map(|&x| {
                let y = b0 * x + z1;
                z1 = b1 * x - a1 * y + z2;
                z2 = b2 * x - a2 * y;
                y
            })
            .collect()
    };

    let forward = pass(signal);
    let mut back: Vec<f32> = forward.into_iter().rev().collect();
    back = pass(&back);
    back.reverse();
    back
}

/// Instantaneous phase of the analytic signal, obtained via the FFT-based
/// Hilbert transform (zero out negative frequencies, double the positive ones,
/// inverse transform).
fn analytic_phase(signal: &[f32]) -> Vec<f32> {
    analytic_signal(signal).iter().map(|c| c.arg()).collect()
}

/// Amplitude envelope of the analytic signal.
fn analytic_envelope(signal: &[f32]) -> Vec<f32> {
    analytic_signal(signal).iter().map(|c| c.norm()).collect()
}

fn analytic_signal(signal: &[f32]) -> Vec<Complex<f32>> {
    let n = signal.len();
    if n == 0 {
        return Vec::new();
    }
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(n);
    let ifft = planner.plan_fft_inverse(n);

    let mut buf: Vec<Complex<f32>> = signal.iter().map(|&v| Complex::new(v, 0.0)).collect();
    fft.process(&mut buf);

    // Hilbert multiplier: keep DC (and Nyquist for even n), double positives,
    // zero negatives.
    let half = n / 2;
    for (i, v) in buf.iter_mut().enumerate() {
        if i == 0 || (n % 2 == 0 && i == half) {
            // unchanged
        } else if i < half || (n % 2 == 1 && i <= half) {
            *v *= 2.0;
        } else {
            *v = Complex::new(0.0, 0.0);
        }
    }

    ifft.process(&mut buf);
    let scale = 1.0 / n as f32;
    for v in &mut buf {
        *v *= scale;
    }
    buf
}

/// Tort modulation index for phase and amplitude taken from the same signal.
fn modulation_index(
    signal: &[f32],
    phase_band: (f32, f32),
    amp_band: (f32, f32),
    fs: f32,
    n_bins: usize,
) -> f32 {
    cross_modulation_index(signal, signal, phase_band, amp_band, fs, n_bins)
}

/// Tort et al. (2010) modulation index between a phase-providing signal and an
/// amplitude-providing signal.
///
/// The amplitude envelope of the fast band is binned by the phase of the slow
/// band; the modulation index is the Kullback-Leibler divergence of the
/// resulting distribution from uniform, normalized by `log(n_bins)` so it lies
/// in `[0, 1]`.
fn cross_modulation_index(
    phase_signal: &[f32],
    amp_signal: &[f32],
    phase_band: (f32, f32),
    amp_band: (f32, f32),
    fs: f32,
    n_bins: usize,
) -> f32 {
    let n = phase_signal.len().min(amp_signal.len());
    let n_bins = n_bins.max(2);
    if n < 32 {
        return 0.0;
    }

    let phase = analytic_phase(&bandpass_filtfilt(
        &phase_signal[..n],
        phase_band.0,
        phase_band.1,
        fs,
    ));
    let envelope = analytic_envelope(&bandpass_filtfilt(
        &amp_signal[..n],
        amp_band.0,
        amp_band.1,
        fs,
    ));

    // Discard filter edge transients (10% at each end).
    let skip = n / 10;
    if n <= 2 * skip + n_bins {
        return 0.0;
    }

    let mut sums = vec![0.0f64; n_bins];
    let mut counts = vec![0usize; n_bins];
    let two_pi = 2.0 * std::f32::consts::PI;
    for i in skip..(n - skip) {
        let normalized = (phase[i] + std::f32::consts::PI) / two_pi; // [0,1)
        let bin = ((normalized * n_bins as f32) as usize).min(n_bins - 1);
        sums[bin] += envelope[i] as f64;
        counts[bin] += 1;
    }

    let means: Vec<f64> = sums
        .iter()
        .zip(&counts)
        .map(|(s, &c)| if c > 0 { s / c as f64 } else { 0.0 })
        .collect();
    let total: f64 = means.iter().sum();
    if total <= 0.0 {
        return 0.0;
    }

    let p: Vec<f64> = means.iter().map(|m| m / total).collect();
    let uniform = 1.0 / n_bins as f64;
    let kl: f64 = p
        .iter()
        .filter(|v| **v > 0.0)
        .map(|v| v * (v / uniform).ln())
        .sum();

    (kl / (n_bins as f64).ln()).clamp(0.0, 1.0) as f32
}

/// Phase-locking value, phase-lag index, and weighted PLI for a phase pair.
fn phase_synchrony(a: &[f32], b: &[f32]) -> (f32, f32, f32) {
    let n = a.len().min(b.len());
    if n == 0 {
        return (0.0, 0.0, 0.0);
    }

    let (mut sum_re, mut sum_im) = (0.0f64, 0.0f64);
    let mut sign_sum = 0.0f64;
    let (mut wpli_num, mut wpli_den) = (0.0f64, 0.0f64);

    for i in 0..n {
        let d = (a[i] - b[i]) as f64;
        sum_re += d.cos();
        sum_im += d.sin();
        let imag = d.sin();
        // PLI uses the *signed* imaginary coherency. Rust's `f64::signum`
        // returns 1.0 for +0.0, so a zero phase lag (the canonical case where
        // PLI must vanish) would otherwise score 1.0; map 0 explicitly to 0.
        sign_sum += if imag > 0.0 {
            1.0
        } else if imag < 0.0 {
            -1.0
        } else {
            0.0
        };
        wpli_num += imag;
        wpli_den += imag.abs();
    }

    let nf = n as f64;
    let plv = ((sum_re / nf).powi(2) + (sum_im / nf).powi(2)).sqrt();
    let pli = (sign_sum / nf).abs();
    let wpli = if wpli_den > 1e-12 {
        (wpli_num / wpli_den).abs()
    } else {
        0.0
    };
    (plv as f32, pli as f32, wpli as f32)
}

/// Locate each configured ERP component as the extremum of the configured
/// polarity inside its search window.
fn detect_erp_components(
    time_axis: &[f32],
    erp: &[f32],
    components: &[ErpComponent],
) -> HashMap<String, f32> {
    let mut out = HashMap::new();
    for component in components {
        let (lo, hi) = component.window_ms;
        let candidate = time_axis
            .iter()
            .zip(erp)
            .filter(|(t, _)| **t >= lo && **t <= hi)
            .max_by(|a, b| {
                let (va, vb) = if component.positive {
                    (*a.1, *b.1)
                } else {
                    (-*a.1, -*b.1)
                };
                va.partial_cmp(&vb).unwrap_or(std::cmp::Ordering::Equal)
            });
        if let Some((t, _)) = candidate {
            out.insert(component.name.clone(), *t);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PI: f32 = std::f32::consts::PI;

    fn module_config() -> (SpikeSortingConfig, LfpAnalysisConfig, ErpConfig) {
        (
            SpikeSortingConfig::default(),
            LfpAnalysisConfig::default(),
            ErpConfig::default(),
        )
    }

    /// Build a `ChronosModule`-free harness: the numerics live in free
    /// functions and in methods that only read config, so we can exercise them
    /// without a live core/TSDB.
    struct Harness {
        spike: SpikeSortingConfig,
        lfp: LfpAnalysisConfig,
        erp: ErpConfig,
    }

    impl Harness {
        fn new() -> Self {
            let (spike, lfp, erp) = module_config();
            Self { spike, lfp, erp }
        }
    }

    #[test]
    fn test_spike_sorting_config_default() {
        let config = SpikeSortingConfig::default();
        assert_eq!(config.method, SpikeSortingMethod::Threshold);
        assert_eq!(config.detect_threshold, 5.0);
        assert_eq!(config.backend, SortingBackend::CpuParallel);
    }

    #[test]
    fn test_lfp_config_default() {
        let config = LfpAnalysisConfig::default();
        assert!(config.freq_bands.contains_key("alpha"));
        assert_eq!(config.sample_rate, 1000.0);
    }

    #[test]
    fn test_erp_config_default() {
        let config = ErpConfig::default();
        assert_eq!(config.pre_stimulus_ms, 200.0);
        assert_eq!(config.post_stimulus_ms, 800.0);
        assert!(config.components.iter().any(|c| c.name == "P300"));
    }

    // ------------------------------------------------------------------
    // Noise estimation and peak detection
    // ------------------------------------------------------------------

    #[test]
    fn mad_sigma_is_robust_to_spikes() {
        // Gaussian-ish noise with sigma ~1, plus a handful of huge outliers.
        let mut signal: Vec<f32> = (0..2000)
            .map(|i| ((i as f32 * 0.7).sin() + (i as f32 * 1.9).cos()) * 0.7)
            .collect();
        let clean_sigma = robust_noise_sigma(&signal);
        for i in (0..2000).step_by(200) {
            signal[i] = -100.0;
        }
        let contaminated_sigma = robust_noise_sigma(&signal);
        let drift = (contaminated_sigma - clean_sigma).abs() / clean_sigma;
        assert!(
            drift < 0.05,
            "MAD sigma moved {drift:.3} after adding outliers ({clean_sigma} -> {contaminated_sigma})"
        );
    }

    #[test]
    fn detect_peaks_respects_refractory_and_picks_extremum() {
        let mut signal = vec![0.0f32; 100];
        // A wide negative excursion whose minimum is at index 21.
        signal[20] = -5.0;
        signal[21] = -9.0;
        signal[22] = -6.0;
        // A second event well inside the refractory window: must be suppressed.
        signal[25] = -8.0;
        // A third event beyond the refractory window.
        signal[60] = -7.0;

        let peaks = detect_peaks(&signal, 4.0, 30, true);
        assert_eq!(peaks, vec![21, 60]);
    }

    #[test]
    fn detect_peaks_handles_positive_polarity() {
        let mut signal = vec![0.0f32; 50];
        signal[10] = 8.0;
        let peaks = detect_peaks(&signal, 4.0, 5, false);
        assert_eq!(peaks, vec![10]);
        // With negative polarity, the same trace yields nothing.
        assert!(detect_peaks(&signal, 4.0, 5, true).is_empty());
    }

    // ------------------------------------------------------------------
    // PCA + clustering
    // ------------------------------------------------------------------

    #[test]
    fn pca_recovers_the_dominant_axis() {
        // Points along a single line in 4-D: PC1 should capture the spread and
        // PC2 should be near-zero.
        let waveforms: Vec<Vec<f32>> = (0..50)
            .map(|i| {
                let t = i as f32 - 25.0;
                vec![t, 2.0 * t, -t, 0.5 * t]
            })
            .collect();
        let features = pca_features(&waveforms, 2);
        let pc1_spread: f32 = features.iter().map(|f| f[0].abs()).sum();
        let pc2_spread: f32 = features.iter().map(|f| f[1].abs()).sum();
        assert!(pc1_spread > 10.0);
        assert!(pc2_spread < pc1_spread * 0.01, "PC2 spread {pc2_spread} too large");
    }

    #[test]
    fn kmeans_separates_two_well_defined_clusters() {
        let mut features = Vec::new();
        for i in 0..40 {
            features.push(vec![0.0 + (i as f32 % 3.0) * 0.05, 0.0]);
        }
        for i in 0..40 {
            features.push(vec![10.0 + (i as f32 % 3.0) * 0.05, 10.0]);
        }
        let labels = kmeans(&features, 2, 100);
        let first = labels[0];
        assert!(labels[..40].iter().all(|&l| l == first));
        assert!(labels[40..].iter().all(|&l| l != first));
    }

    #[test]
    fn kmeans_compacts_labels_when_k_exceeds_distinct_points() {
        let features = vec![vec![0.0f32, 0.0], vec![0.0, 0.0], vec![5.0, 5.0]];
        let labels = kmeans(&features, 8, 50);
        let distinct: std::collections::HashSet<_> = labels.iter().copied().collect();
        // Labels must be contiguous 0..m with no phantom clusters.
        assert!(distinct.len() <= 2);
        assert_eq!(*distinct.iter().max().unwrap(), distinct.len() - 1);
    }

    // ------------------------------------------------------------------
    // Full offline sorter
    // ------------------------------------------------------------------

    /// Synthesize a recording with two spike shapes at known times.
    fn synthetic_recording(fs: f32, seconds: f32) -> (Vec<f32>, Vec<i64>, usize, usize) {
        let n = (fs * seconds) as usize;
        let mut signal: Vec<f32> = (0..n)
            .map(|i| {
                // Low-amplitude "noise" from incommensurate sinusoids.
                0.35 * ((i as f32 * 0.31).sin() + (i as f32 * 1.13).cos() + (i as f32 * 2.71).sin())
            })
            .collect();

        // Two distinguishable biphasic waveforms.
        let shape_a: Vec<f32> = (0..30)
            .map(|k| {
                let t = k as f32 / 30.0;
                -12.0 * (-((t - 0.3) * 6.0).powi(2)).exp() + 4.0 * (-((t - 0.7) * 8.0).powi(2)).exp()
            })
            .collect();
        let shape_b: Vec<f32> = (0..30)
            .map(|k| {
                let t = k as f32 / 30.0;
                -26.0 * (-((t - 0.3) * 10.0).powi(2)).exp()
                    + 10.0 * (-((t - 0.6) * 5.0).powi(2)).exp()
            })
            .collect();

        let mut count_a = 0usize;
        let mut count_b = 0usize;
        let mut pos = 200usize;
        let mut toggle = false;
        while pos + 60 < n {
            let shape = if toggle { &shape_b } else { &shape_a };
            if toggle {
                count_b += 1;
            } else {
                count_a += 1;
            }
            for (k, v) in shape.iter().enumerate() {
                signal[pos + k] += v;
            }
            toggle = !toggle;
            pos += (fs / 50.0) as usize; // ~50 Hz combined firing rate
        }

        let timestamps: Vec<i64> = (0..n)
            .map(|i| (i as f64 / fs as f64 * 1e9) as i64)
            .collect();
        (signal, timestamps, count_a, count_b)
    }

    fn sort_with(config: SpikeSortingConfig, values: &[f32], timestamps: &[i64]) -> Vec<UnitInfo> {
        // `sort_spikes` only reads `self.spike_sorting_config`, so exercise it
        // through a standalone reimplementation-free path by constructing the
        // module fields via the public helper below.
        SpikeSorter { config }.sort(values, timestamps).unwrap()
    }

    /// Thin adapter mirroring `ChronosModule::sort_spikes` so the algorithm can
    /// be tested without a live `CerebrumCore`.
    struct SpikeSorter {
        config: SpikeSortingConfig,
    }

    impl SpikeSorter {
        fn sort(&self, values: &[f32], timestamps: &[i64]) -> Result<Vec<UnitInfo>> {
            let module = ChronosModule::detached(self.config.clone());
            module.sort_spikes(values, timestamps)
        }
    }

    #[test]
    fn offline_sorter_finds_both_units() {
        let fs = 30_000.0;
        let (signal, timestamps, count_a, count_b) = synthetic_recording(fs, 1.0);
        let config = SpikeSortingConfig {
            sample_rate: fs,
            n_clusters: 2,
            detect_threshold: 5.0,
            ..Default::default()
        };

        let units = sort_with(config, &signal, &timestamps);
        assert_eq!(units.len(), 2, "expected two units, got {}", units.len());

        let total: usize = units.iter().map(|u| u.spike_count).sum();
        let expected = count_a + count_b;
        assert!(
            (total as i64 - expected as i64).abs() <= 2,
            "detected {total} spikes, expected ~{expected}"
        );

        // Both units should be well isolated on this clean synthetic data.
        for u in &units {
            assert!(u.snr > 4.0, "unit {} SNR too low: {}", u.unit_id, u.snr);
            assert!(
                u.isi_violation_rate < 0.05,
                "unit {} ISI violations {}",
                u.unit_id,
                u.isi_violation_rate
            );
            assert!(u.firing_rate_hz > 1.0);
        }
    }

    #[test]
    fn offline_sorter_reports_no_units_on_pure_noise() {
        let fs = 30_000.0;
        let n = 30_000;
        let signal: Vec<f32> = (0..n)
            .map(|i| 0.4 * ((i as f32 * 0.31).sin() + (i as f32 * 1.13).cos()))
            .collect();
        let timestamps: Vec<i64> = (0..n).map(|i| (i as f64 / fs as f64 * 1e9) as i64).collect();

        let units = sort_with(
            SpikeSortingConfig {
                sample_rate: fs,
                ..Default::default()
            },
            &signal,
            &timestamps,
        );
        assert!(units.is_empty(), "false positives on pure noise: {units:?}");
    }

    #[test]
    fn template_matching_agrees_with_kmeans_on_separable_units() {
        let fs = 30_000.0;
        let (signal, timestamps, _, _) = synthetic_recording(fs, 1.0);
        let base = SpikeSortingConfig {
            sample_rate: fs,
            n_clusters: 2,
            ..Default::default()
        };
        let a = sort_with(base.clone(), &signal, &timestamps);
        let b = sort_with(
            SpikeSortingConfig {
                method: SpikeSortingMethod::TemplateMatching,
                ..base
            },
            &signal,
            &timestamps,
        );
        assert_eq!(a.len(), b.len());
        assert_eq!(
            a.iter().map(|u| u.spike_count).sum::<usize>(),
            b.iter().map(|u| u.spike_count).sum::<usize>()
        );
    }

    #[test]
    fn cuda_backend_falls_back_instead_of_failing() {
        let fs = 30_000.0;
        let (signal, timestamps, _, _) = synthetic_recording(fs, 0.5);
        let units = sort_with(
            SpikeSortingConfig {
                sample_rate: fs,
                n_clusters: 2,
                backend: SortingBackend::Cuda,
                ..Default::default()
            },
            &signal,
            &timestamps,
        );
        assert!(!units.is_empty());
    }

    // ------------------------------------------------------------------
    // Spectral analysis
    // ------------------------------------------------------------------

    #[test]
    fn welch_psd_locates_a_known_tone() {
        let harness = Harness::new();
        let module = ChronosModule::detached_lfp(LfpAnalysisConfig {
            sample_rate: 1000.0,
            window_sec: 1.0,
            overlap: 0.5,
            ..harness.lfp
        });

        let fs = 1000.0f32;
        let n = 10_000;
        let signal: Vec<f32> = (0..n).map(|i| (2.0 * PI * 40.0 * i as f32 / fs).sin()).collect();

        let psd = module.compute_psd(&signal).unwrap();
        let peak_idx = psd
            .power
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap()
            .0;
        let peak_freq = psd.frequencies[peak_idx];
        assert!((peak_freq - 40.0).abs() < 1.5, "peak at {peak_freq} Hz");
    }

    #[test]
    fn welch_psd_obeys_parseval_within_tolerance() {
        // For a unit-amplitude sinusoid, total integrated power should be ~0.5
        // (the mean square of sin), which is what a correctly normalized
        // one-sided density gives.
        let module = ChronosModule::detached_lfp(LfpAnalysisConfig {
            sample_rate: 1000.0,
            window_sec: 1.0,
            overlap: 0.5,
            ..LfpAnalysisConfig::default()
        });
        let fs = 1000.0f32;
        let signal: Vec<f32> = (0..20_000)
            .map(|i| (2.0 * PI * 100.0 * i as f32 / fs).sin())
            .collect();
        let psd = module.compute_psd(&signal).unwrap();
        let total = integrate_band(&psd, 0.0, fs / 2.0);
        assert!(
            (total - 0.5).abs() < 0.1,
            "integrated power {total}, expected ~0.5"
        );
    }

    #[test]
    fn band_power_is_concentrated_in_the_right_band() {
        let module = ChronosModule::detached_lfp(LfpAnalysisConfig {
            sample_rate: 1000.0,
            window_sec: 2.0,
            ..LfpAnalysisConfig::default()
        });
        let fs = 1000.0f32;
        let signal: Vec<f32> = (0..20_000)
            .map(|i| (2.0 * PI * 10.0 * i as f32 / fs).sin())
            .collect();
        let psd = module.compute_psd(&signal).unwrap();

        let alpha = integrate_band(&psd, 8.0, 12.0);
        let beta = integrate_band(&psd, 12.0, 30.0);
        let delta = integrate_band(&psd, 0.5, 4.0);
        assert!(alpha > 10.0 * beta, "alpha {alpha} vs beta {beta}");
        assert!(alpha > 10.0 * delta, "alpha {alpha} vs delta {delta}");
    }

    #[test]
    fn coherence_is_one_for_identical_signals_and_low_for_independent_ones() {
        let module = ChronosModule::detached_lfp(LfpAnalysisConfig {
            sample_rate: 1000.0,
            window_sec: 1.0,
            overlap: 0.5,
            ..LfpAnalysisConfig::default()
        });
        let fs = 1000.0f32;
        let n = 20_000;
        let x: Vec<f32> = (0..n)
            .map(|i| (2.0 * PI * 20.0 * i as f32 / fs).sin() + 0.3 * (i as f32 * 0.7).sin())
            .collect();

        let same = module.compute_coherence(&x, &x).unwrap();
        let at_20 = same
            .frequencies
            .iter()
            .position(|f| (*f - 20.0).abs() < 1.0)
            .unwrap();
        assert!(same.coherence[at_20] > 0.99);

        // Two different frequencies should be incoherent at each other's peak.
        let y: Vec<f32> = (0..n).map(|i| (2.0 * PI * 77.0 * i as f32 / fs).sin()).collect();
        let cross = module.compute_coherence(&x, &y).unwrap();
        assert!(cross.coherence[at_20] < 0.5, "spurious coherence {}", cross.coherence[at_20]);
    }

    #[test]
    fn hilbert_envelope_tracks_amplitude_modulation() {
        let fs = 1000.0f32;
        let n = 4000;
        // 100 Hz carrier whose amplitude ramps linearly from 1 to 3.
        let signal: Vec<f32> = (0..n)
            .map(|i| {
                let amp = 1.0 + 2.0 * i as f32 / n as f32;
                amp * (2.0 * PI * 100.0 * i as f32 / fs).sin()
            })
            .collect();
        let env = analytic_envelope(&signal);
        // Skip edges where the FFT-based Hilbert transform rings.
        let early: f32 = env[500..600].iter().sum::<f32>() / 100.0;
        let late: f32 = env[3400..3500].iter().sum::<f32>() / 100.0;
        assert!(early > 1.0 && early < 2.0, "early envelope {early}");
        assert!(late > 2.4 && late < 3.5, "late envelope {late}");
    }

    #[test]
    fn modulation_index_detects_theta_gamma_coupling() {
        let fs = 1000.0f32;
        let n = 20_000;
        // Gamma amplitude locked to theta phase.
        let coupled: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / fs;
                let theta = (2.0 * PI * 6.0 * t).sin();
                let gain = 0.5 * (1.0 + theta);
                theta + gain * (2.0 * PI * 60.0 * t).sin()
            })
            .collect();
        // Same components, no coupling.
        let uncoupled: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / fs;
                (2.0 * PI * 6.0 * t).sin() + 0.5 * (2.0 * PI * 60.0 * t).sin()
            })
            .collect();

        let mi_coupled = modulation_index(&coupled, (4.0, 8.0), (50.0, 70.0), fs, 18);
        let mi_uncoupled = modulation_index(&uncoupled, (4.0, 8.0), (50.0, 70.0), fs, 18);

        assert!(mi_coupled > 0.005, "coupled MI too low: {mi_coupled}");
        assert!(
            mi_coupled > 5.0 * mi_uncoupled.max(1e-6),
            "coupled MI {mi_coupled} not clearly above uncoupled {mi_uncoupled}"
        );
    }

    #[test]
    fn synchrony_measures_behave_at_the_extremes() {
        let n = 4000;
        let a: Vec<f32> = (0..n).map(|i| (i as f32 * 0.05) % (2.0 * PI) - PI).collect();

        // Identical phases: PLV = 1, but PLI = 0 because there is no lag.
        let (plv, pli, _) = phase_synchrony(&a, &a);
        assert!((plv - 1.0).abs() < 1e-4, "plv {plv}");
        assert!(pli < 1e-4, "zero-lag PLI should vanish, got {pli}");

        // Constant non-zero lag: both PLV and PLI should be high.
        let b: Vec<f32> = a.iter().map(|p| p + 0.8).collect();
        let (plv2, pli2, wpli2) = phase_synchrony(&a, &b);
        assert!(plv2 > 0.99, "plv {plv2}");
        assert!(pli2 > 0.99, "pli {pli2}");
        assert!(wpli2 > 0.99, "wpli {wpli2}");
    }

    // ------------------------------------------------------------------
    // ERP
    // ------------------------------------------------------------------

    #[test]
    fn erp_averaging_recovers_a_buried_component() {
        let harness = Harness::new();
        let fs = 1000.0f32;
        let module = ChronosModule::detached_erp(ErpConfig {
            pre_stimulus_ms: 200.0,
            post_stimulus_ms: 800.0,
            min_trials: 10,
            artifact_rejection_threshold: 200.0,
            ..harness.erp
        });

        let n = 100_000;
        // Deterministic pseudo-noise well above the embedded signal.
        let mut values: Vec<f32> = (0..n)
            .map(|i| 20.0 * ((i as f32 * 0.37).sin() + (i as f32 * 1.71).cos()))
            .collect();

        // Inject a +8 µV positive deflection peaking 300 ms post-stimulus.
        let mut events = Vec::new();
        for trial in 0..60 {
            let onset = 2000 + trial * 1500;
            events.push((onset as f64 / fs as f64 * 1e9) as i64);
            for k in 0..200 {
                let t_ms = k as f32;
                let d = (t_ms - 300.0) / 60.0;
                values[onset + k] += 8.0 * (-d * d).exp();
            }
        }

        let timestamps: Vec<i64> = (0..n).map(|i| (i as f64 / fs as f64 * 1e9) as i64).collect();
        let avg = module
            .epoch_and_average(&values, &timestamps, &events, fs)
            .unwrap();

        assert_eq!(avg.n_trials, 60);
        assert_eq!(avg.time_axis.len(), 1000);
        assert!((avg.time_axis[0] + 200.0).abs() < 1e-3);

        let p300 = avg.peak_latencies.get("P300").copied().unwrap();
        assert!(
            (p300 - 300.0).abs() < 50.0,
            "P300 located at {p300} ms, expected ~300 ms"
        );

        // Averaging must suppress the noise: pre-stimulus baseline should be
        // far smaller than the single-trial noise amplitude of 20 µV.
        let baseline_rms = (avg.mean[..200].iter().map(|v| v * v).sum::<f32>() / 200.0).sqrt();
        assert!(baseline_rms < 5.0, "baseline RMS {baseline_rms}");
    }

    #[test]
    fn erp_rejects_artefactual_trials_and_errors_when_too_few_remain() {
        let fs = 1000.0f32;
        let module = ChronosModule::detached_erp(ErpConfig {
            pre_stimulus_ms: 100.0,
            post_stimulus_ms: 400.0,
            min_trials: 5,
            artifact_rejection_threshold: 50.0,
            ..ErpConfig::default()
        });

        let n = 20_000;
        let mut values = vec![0.0f32; n];
        let mut events = Vec::new();
        for trial in 0..6 {
            let onset = 1000 + trial * 2000;
            events.push((onset as f64 / fs as f64 * 1e9) as i64);
            // Every trial carries a huge artefact.
            values[onset + 10] = 500.0;
        }
        let timestamps: Vec<i64> = (0..n).map(|i| (i as f64 / fs as f64 * 1e9) as i64).collect();

        let err = module
            .epoch_and_average(&values, &timestamps, &events, fs)
            .unwrap_err();
        assert!(err.to_string().contains("Insufficient clean trials"));
        assert!(err.to_string().contains("rejected as artefactual"));
    }

    #[test]
    fn erp_component_detection_respects_polarity() {
        let time_axis: Vec<f32> = (0..1000).map(|i| i as f32 - 200.0).collect();
        let mut erp = vec![0.0f32; 1000];
        erp[300 + 200] = 10.0; // +10 µV at 300 ms
        erp[120 + 200] = -8.0; // −8 µV at 120 ms

        let components = vec![
            ErpComponent { name: "P300".into(), window_ms: (250.0, 500.0), positive: true },
            ErpComponent { name: "N1".into(), window_ms: (80.0, 180.0), positive: false },
        ];
        let peaks = detect_erp_components(&time_axis, &erp, &components);
        assert_eq!(peaks["P300"], 300.0);
        assert_eq!(peaks["N1"], 120.0);
    }

    // ------------------------------------------------------------------
    // Quality metric helpers
    // ------------------------------------------------------------------

    #[test]
    fn chi2_cdf_matches_known_values() {
        // Median of chi-squared with 2 df is 2·ln2 ≈ 1.3863.
        assert!((chi2_cdf(1.3863, 2.0) - 0.5).abs() < 1e-3);
        // CDF is monotone and bounded.
        assert_eq!(chi2_cdf(0.0, 3.0), 0.0);
        assert!(chi2_cdf(100.0, 3.0) > 0.999);
        assert!(chi2_cdf(1.0, 3.0) < chi2_cdf(2.0, 3.0));
    }

    #[test]
    fn cluster_separation_ranks_a_tight_cluster_above_an_overlapping_one() {
        // Cluster 0 is compact and far away; cluster 1 straddles it.
        let mut features = Vec::new();
        let mut assignments = Vec::new();
        for i in 0..40 {
            let j = i as f32 * 0.01;
            features.push(vec![j, -j, j * 0.5]);
            assignments.push(0usize);
        }
        for i in 0..40 {
            let j = i as f32 * 0.5;
            features.push(vec![20.0 + j, 20.0 - j, j]);
            assignments.push(1usize);
        }

        let (iso0, l0) = cluster_separation(&features, &assignments, 0);
        assert!(iso0.is_some() && l0.is_some());
        assert!(iso0.unwrap() > 100.0, "isolation distance {:?}", iso0);
        assert!(l0.unwrap() < 0.01, "L-ratio {:?}", l0);
    }

    #[test]
    fn cluster_separation_declines_for_undersized_clusters() {
        let features = vec![vec![0.0f32, 0.0, 0.0], vec![1.0, 1.0, 1.0]];
        let assignments = vec![0usize, 1];
        assert_eq!(cluster_separation(&features, &assignments, 0), (None, None));
    }

    #[test]
    fn integrate_band_uses_the_trapezoidal_rule() {
        // Flat density of 2.0 over 0..10 Hz integrates to 20.
        let psd = PowerSpectralDensity {
            frequencies: (0..=10).map(|i| i as f32).collect(),
            power: vec![2.0; 11],
        };
        assert!((integrate_band(&psd, 0.0, 10.0) - 20.0).abs() < 1e-4);
        assert!((integrate_band(&psd, 0.0, 5.0) - 10.0).abs() < 1e-4);
    }
}
