//! tpt-cerebrum-nexus: Macro-scale connectomics and network topology (Phase 1)
//!
//! This crate implements:
//! - DTI/HARDI tractography pipeline orchestration (via MRtrix3 containers)
//! - Resting-state and task-based fMRI functional connectivity
//! - Graph theory metrics: small-worldness, modularity, rich-club coefficient
//! - Bundle segmentation and white matter integrity quantification

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use tpt_math_linalg_dense::DMatrix;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::process::Command;
use tracing::{debug, info, warn};

use tpt_cerebrum_connectome_store::{ConnectomeStore, ConnectomeBuilder, ConnectomeNode, ConnectomeEdge, NodeType, EdgeType, NodeAttributes, EdgeAttributes, GraphMetrics, Subgraph};
use tpt_cerebrum_core::{AuditOutcome, CapabilityToken, CerebrumCore};
use tpt_cerebrum_capability::{ResourceClass, Action, Scope};

/// Arithmetic mean of a slice (the nalgebra `column(j).mean()` replacement).
fn mean_of(values: &[f32]) -> f32 {
    values.iter().sum::<f32>() / values.len() as f32
}

/// Errors for nexus operations
#[derive(Error, Debug)]
pub enum NexusError {
    #[error("Tractography failed: {0}")]
    TractographyError(String),
    #[error("Functional connectivity computation failed: {0}")]
    FunctionalConnectivityError(String),
    #[error("Graph metric computation failed: {0}")]
    GraphMetricError(String),
    #[error("Container execution failed: {0}")]
    ContainerError(String),
    #[error("Invalid input data: {0}")]
    InvalidInput(String),
    #[error("Unauthorized: {0}")]
    Unauthorized(String),
}

/// Tractography configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TractographyConfig {
    pub algorithm: TractographyAlgorithm,
    pub max_tracts: usize,
    pub min_length_mm: f32,
    pub max_length_mm: f32,
    pub step_size_mm: f32,
    pub angle_threshold_deg: f32,
    pub seed_density: usize,
    pub bundle_segmentation: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TractographyAlgorithm {
    Ifod2,
    SdStream,
    TensorDet,
    TensorProb,
}

impl TractographyAlgorithm {
    /// The exact string MRtrix3's `tckgen -algorithm` expects.
    pub fn mrtrix_name(&self) -> &'static str {
        match self {
            TractographyAlgorithm::Ifod2 => "iFOD2",
            TractographyAlgorithm::SdStream => "SD_STREAM",
            TractographyAlgorithm::TensorDet => "Tensor_Det",
            TractographyAlgorithm::TensorProb => "Tensor_Prob",
        }
    }
}

impl Default for TractographyConfig {
    fn default() -> Self {
        Self {
            algorithm: TractographyAlgorithm::Ifod2,
            max_tracts: 10_000_000,
            min_length_mm: 10.0,
            max_length_mm: 250.0,
            step_size_mm: 0.5,
            angle_threshold_deg: 45.0,
            seed_density: 1,
            bundle_segmentation: true,
        }
    }
}

/// Functional connectivity configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionalConnectivityConfig {
    pub method: FcMethod,
    pub bandpass_filter: Option<(f32, f32)>, // (low, high) Hz
    pub detrend: bool,
    pub standardize: bool,
    pub dynamic_window_sec: Option<f32>, // For dynamic FC
    /// Repetition time of the fMRI acquisition, in seconds. Drives both the
    /// bandpass sample rate and the dynamic-FC window/step conversion.
    pub tr_seconds: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FcMethod {
    Pearson,
    Partial,
    Tangent,
    Coherence,
    MutualInformation,
}

impl Default for FunctionalConnectivityConfig {
    fn default() -> Self {
        Self {
            method: FcMethod::Pearson,
            bandpass_filter: Some((0.01, 0.1)),
            detrend: true,
            standardize: true,
            dynamic_window_sec: None,
            tr_seconds: 2.0,
        }
    }
}

/// Tractography result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TractographyResult {
    pub subject_id: String,
    pub session_id: String,
    pub tract_count: usize,
    pub total_length_mm: f32,
    pub mean_length_mm: f32,
    pub bundles: Vec<BundleInfo>,
    pub tractogram_path: String,
    /// Path of the `tck2connectome` region-by-region CSV matrix.
    pub connectome_csv_path: String,
    /// Names of the MRtrix3 steps that were orchestrated, in execution order.
    pub pipeline_steps: Vec<String>,
    pub computed_at: DateTime<Utc>,
}

/// White matter bundle information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleInfo {
    pub name: String,
    pub tract_count: usize,
    pub mean_length_mm: f32,
    pub mean_fa: f32,
    pub mean_md: f32,
    pub volume_mm3: f32,
    pub laterality_index: Option<f32>,
}

/// Functional connectivity result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionalConnectivityResult {
    pub subject_id: String,
    pub session_id: String,
    pub matrix: Vec<Vec<f32>>, // Correlation matrix
    pub node_labels: Vec<String>,
    pub method: FcMethod,
    pub dynamic_fc: Option<DynamicFunctionalConnectivity>,
    pub computed_at: DateTime<Utc>,
}

/// Dynamic functional connectivity (sliding window)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DynamicFunctionalConnectivity {
    pub window_size_tr: usize,
    pub step_size_tr: usize,
    pub windows: Vec<Vec<Vec<f32>>>, // [window][node][node]
    pub window_timestamps: Vec<f32>,
}

/// Signal-processing primitives for BOLD time-course preprocessing and
/// connectivity estimation.
///
/// These are deliberately implemented here rather than delegated to a
/// container: they are small, numerically well-defined, and running them
/// in-process keeps the FC path free of orchestration latency. The heavyweight,
/// peer-reviewed pipelines (tractography, fMRIPrep) *are* containerized — see
/// [`container`].
pub mod signal {
    use tpt_math_linalg_dense::DMatrix;
    use std::f32::consts::PI;

    /// Biquad section coefficients `(b0, b1, b2, a1, a2)` with `a0` normalized
    /// to 1.
    #[derive(Debug, Clone, Copy)]
    pub struct Biquad {
        pub b0: f32,
        pub b1: f32,
        pub b2: f32,
        pub a1: f32,
        pub a2: f32,
    }

    impl Biquad {
        /// 2nd-order Butterworth bandpass via the bilinear transform of
        /// `H(s) = B·s / (s² + B·s + ω₀²)`.
        pub fn butterworth_bandpass(low: f32, high: f32, fs: f32) -> Self {
            let w0 = 2.0 * PI * (low * high).sqrt();
            let bw = 2.0 * PI * (high - low);
            let c = 2.0 * fs;

            let d0 = c * c + bw * c + w0 * w0;
            let d1 = -2.0 * c * c + 2.0 * w0 * w0;
            let d2 = c * c - bw * c + w0 * w0;
            let n0 = bw * c;

            Self {
                b0: n0 / d0,
                b1: 0.0,
                b2: -n0 / d0,
                a1: d1 / d0,
                a2: d2 / d0,
            }
        }

        /// Apply the section in direct form II transposed.
        fn apply(&self, input: &[f32]) -> Vec<f32> {
            let mut z1 = 0.0f32;
            let mut z2 = 0.0f32;
            input
                .iter()
                .map(|&x| {
                    let y = self.b0 * x + z1;
                    z1 = self.b1 * x - self.a1 * y + z2;
                    z2 = self.b2 * x - self.a2 * y;
                    y
                })
                .collect()
        }
    }

    /// Zero-phase bandpass: filter forward, reverse, filter again, reverse.
    ///
    /// Forward-backward filtering squares the magnitude response but cancels
    /// phase entirely, which matters for FC because a phase lag between two
    /// regions would otherwise bias their correlation.
    pub fn filtfilt_bandpass(signal: &[f32], low: f32, high: f32, fs: f32) -> Vec<f32> {
        if signal.len() < 4 || low <= 0.0 || high <= low || high >= fs / 2.0 {
            return signal.to_vec();
        }
        let biquad = Biquad::butterworth_bandpass(low, high, fs);

        let forward = biquad.apply(signal);
        let mut reversed: Vec<f32> = forward.into_iter().rev().collect();
        reversed = biquad.apply(&reversed);
        reversed.reverse();
        reversed
    }

    /// Pearson correlation matrix over the columns of `data` (`[time x region]`).
    pub fn correlation_matrix(data: &DMatrix<f32>) -> Vec<Vec<f32>> {
        let n_t = data.nrows();
        let n_r = data.ncols();
        let mut out = vec![vec![0.0f32; n_r]; n_r];
        if n_t == 0 || n_r == 0 {
            return out;
        }

        // Precompute per-column mean and (population) standard deviation.
        let mut means = vec![0.0f32; n_r];
        let mut stds = vec![0.0f32; n_r];
        for j in 0..n_r {
            let mean = (0..n_t).map(|i| data[(i, j)]).sum::<f32>() / n_t as f32;
            let var = (0..n_t)
                .map(|i| {
                    let d = data[(i, j)] - mean;
                    d * d
                })
                .sum::<f32>()
                / n_t as f32;
            means[j] = mean;
            stds[j] = var.sqrt();
        }

        for a in 0..n_r {
            out[a][a] = 1.0;
            for b in (a + 1)..n_r {
                let denom = stds[a] * stds[b];
                let corr = if denom > 1e-12 {
                    let cov = (0..n_t)
                        .map(|i| (data[(i, a)] - means[a]) * (data[(i, b)] - means[b]))
                        .sum::<f32>()
                        / n_t as f32;
                    (cov / denom).clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                out[a][b] = corr;
                out[b][a] = corr;
            }
        }
        out
    }

    /// Partial correlation matrix, computed by inverting the covariance matrix
    /// and normalizing the resulting precision matrix:
    /// `ρ_ij·k = −Θ_ij / √(Θ_ii·Θ_jj)`.
    ///
    /// Falls back to plain correlation when the covariance matrix is singular
    /// (which happens whenever `timepoints <= regions`, a common regime for
    /// short resting-state runs on fine parcellations).
    pub fn partial_correlation(data: &DMatrix<f32>) -> Vec<Vec<f32>> {
        let n_t = data.nrows();
        let n_r = data.ncols();
        if n_r == 0 || n_t <= n_r {
            return correlation_matrix(data);
        }

        let corr = correlation_matrix(data);
        // Ridge regularization (1e-6 on the diagonal) keeps the inverse well-conditioned.
        let cov = DMatrix::<f64>::from_fn(n_r, n_r, |i, j| {
            corr[i][j] as f64 + if i == j { 1e-6 } else { 0.0 }
        });

        let Some(precision) = cov.inverse().ok() else {
            return corr;
        };

        let mut out = vec![vec![0.0f32; n_r]; n_r];
        for i in 0..n_r {
            out[i][i] = 1.0;
            for j in (i + 1)..n_r {
                let denom = (precision[(i, i)] * precision[(j, j)]).sqrt();
                let value = if denom > 1e-12 {
                    (-precision[(i, j)] / denom) as f32
                } else {
                    0.0
                };
                out[i][j] = value.clamp(-1.0, 1.0);
                out[j][i] = out[i][j];
            }
        }
        out
    }
}

/// Container orchestration for the peer-reviewed neuroimaging pipelines.
///
/// The roadmap explicitly rejects reimplementing MRtrix3/FSL/FreeSurfer in
/// Rust: they are validated, published tools and rebuilding them is pure
/// validation risk. This module therefore owns only the *orchestration* —
/// building the MRtrix3 command sequence, running it in a container runtime,
/// and parsing the tool's own output files back into typed Rust values.
pub mod container {
    use super::*;
    use std::ffi::OsStr;
    use std::process::Stdio;

    /// Supported container runtimes.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    pub enum ContainerRuntime {
        Docker,
        Podman,
        /// Apptainer/Singularity, the usual choice on HPC clusters where
        /// researchers do not have Docker daemon access.
        Apptainer,
        /// Run the tools directly from `PATH` (for hosts with a native MRtrix3
        /// install, and for CI images that bake the tools in).
        Native,
    }

    impl ContainerRuntime {
        pub fn as_str(&self) -> &'static str {
            match self {
                ContainerRuntime::Docker => "docker",
                ContainerRuntime::Podman => "podman",
                ContainerRuntime::Apptainer => "apptainer",
                ContainerRuntime::Native => "native",
            }
        }
    }

    /// Container execution settings.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct ContainerConfig {
        pub runtime: ContainerRuntime,
        /// Image reference, e.g. `mrtrix3/mrtrix3:3.0.4`. Ignored for
        /// [`ContainerRuntime::Native`].
        pub image: String,
        /// Additional runtime arguments (e.g. `--gpus=all`).
        pub extra_args: Vec<String>,
        /// Per-step wall-clock budget. Tractography on a full-resolution HARDI
        /// acquisition legitimately runs for hours, so the default is generous.
        pub step_timeout_secs: u64,
        /// When true, commands are planned and logged but never executed. This
        /// is what the unit tests exercise, and it lets operators inspect the
        /// exact command sequence before committing cluster time.
        pub dry_run: bool,
    }

    impl Default for ContainerConfig {
        fn default() -> Self {
            Self {
                runtime: ContainerRuntime::Docker,
                image: "mrtrix3/mrtrix3:3.0.4".to_string(),
                extra_args: Vec::new(),
                step_timeout_secs: 6 * 60 * 60,
                dry_run: true,
            }
        }
    }

    /// A single pipeline step: one MRtrix3 invocation.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct PipelineStep {
        /// Short stable identifier used in logs and in `pipeline_steps`.
        pub name: &'static str,
        /// Program plus arguments, as executed *inside* the container.
        pub argv: Vec<String>,
    }

    impl PipelineStep {
        fn new(name: &'static str, argv: Vec<String>) -> Self {
            Self { name, argv }
        }
    }

    impl ContainerConfig {
        /// Assemble the host-side command line for a step, including bind
        /// mounts for each directory the step needs to read or write.
        pub fn command_line(&self, step: &PipelineStep, mounts: &[&Path]) -> Vec<String> {
            match self.runtime {
                ContainerRuntime::Native => step.argv.clone(),
                ContainerRuntime::Apptainer => {
                    let mut argv = vec!["apptainer".to_string(), "exec".to_string()];
                    for mount in dedup_mounts(mounts) {
                        argv.push("--bind".to_string());
                        argv.push(format!("{m}:{m}", m = mount));
                    }
                    argv.extend(self.extra_args.iter().cloned());
                    argv.push(self.image.clone());
                    argv.extend(step.argv.iter().cloned());
                    argv
                }
                runtime => {
                    let mut argv = vec![
                        runtime.as_str().to_string(),
                        "run".to_string(),
                        "--rm".to_string(),
                    ];
                    for mount in dedup_mounts(mounts) {
                        argv.push("-v".to_string());
                        argv.push(format!("{m}:{m}", m = mount));
                    }
                    argv.extend(self.extra_args.iter().cloned());
                    argv.push(self.image.clone());
                    argv.extend(step.argv.iter().cloned());
                    argv
                }
            }
        }

        /// Execute one step, returning its stdout.
        pub async fn run(&self, step: &PipelineStep, mounts: &[&Path]) -> Result<String> {
            let argv = self.command_line(step, mounts);
            debug!("[{}] {}", step.name, argv.join(" "));

            if self.dry_run {
                return Ok(String::new());
            }

            let (program, args) = argv
                .split_first()
                .ok_or_else(|| NexusError::ContainerError("empty command".to_string()))?;

            let child = Command::new(OsStr::new(program))
                .args(args)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| NexusError::ContainerError(format!("spawn {program}: {e}")))?;

            let output = tokio::time::timeout(
                std::time::Duration::from_secs(self.step_timeout_secs),
                child.wait_with_output(),
            )
            .await
            .map_err(|_| {
                NexusError::ContainerError(format!(
                    "step {} exceeded {}s budget",
                    step.name, self.step_timeout_secs
                ))
            })?
            .map_err(|e| NexusError::ContainerError(e.to_string()))?;

            if !output.status.success() {
                return Err(NexusError::ContainerError(format!(
                    "step {} exited with {}: {}",
                    step.name,
                    output.status,
                    String::from_utf8_lossy(&output.stderr).trim()
                ))
                .into());
            }

            Ok(String::from_utf8_lossy(&output.stdout).to_string())
        }
    }

    fn dedup_mounts(mounts: &[&Path]) -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        for m in mounts {
            let s = m.to_string_lossy().to_string();
            if !s.is_empty() && !seen.contains(&s) {
                seen.push(s);
            }
        }
        seen
    }

    /// White-matter bundles segmented from the whole-brain tractogram.
    ///
    /// These are the JHU/AutoPtx-style bundles that Phase 1 analyses actually
    /// consume; the list is intentionally short rather than exhaustive.
    pub const TARGET_BUNDLES: &[&str] = &[
        "corpus_callosum",
        "cingulum_left",
        "cingulum_right",
        "superior_longitudinal_fasciculus_left",
        "superior_longitudinal_fasciculus_right",
        "arcuate_fasciculus_left",
        "arcuate_fasciculus_right",
        "corticospinal_tract_left",
        "corticospinal_tract_right",
        "uncinate_fasciculus_left",
        "uncinate_fasciculus_right",
    ];

    /// The full MRtrix3 command sequence for one subject/session.
    #[derive(Debug, Clone)]
    pub struct TractographyPlan {
        pub steps: Vec<PipelineStep>,
        pub tractogram: PathBuf,
        pub connectome_csv: PathBuf,
    }

    impl TractographyPlan {
        /// Build the canonical MRtrix3 pipeline:
        /// denoise → Gibbs ringing removal → eddy/motion correction → bias
        /// field correction → mask → response function (dhollander) → FOD
        /// (multi-shell multi-tissue CSD) → intensity normalization → 5TT
        /// segmentation → anatomically-constrained iFOD2 tracking → SIFT2
        /// weighting → connectome matrix → per-bundle segmentation.
        pub fn build(dwi: &Path, out: &Path, config: &TractographyConfig) -> Self {
            let p = |name: &str| out.join(name).to_string_lossy().to_string();
            let dwi_s = dwi.to_string_lossy().to_string();

            let mut steps = vec![
                PipelineStep::new(
                    "dwidenoise",
                    vec![
                        "dwidenoise".into(),
                        dwi_s.clone(),
                        p("dwi_denoised.mif"),
                        "-force".into(),
                    ],
                ),
                PipelineStep::new(
                    "mrdegibbs",
                    vec![
                        "mrdegibbs".into(),
                        p("dwi_denoised.mif"),
                        p("dwi_degibbs.mif"),
                        "-force".into(),
                    ],
                ),
                PipelineStep::new(
                    "dwifslpreproc",
                    vec![
                        "dwifslpreproc".into(),
                        p("dwi_degibbs.mif"),
                        p("dwi_preproc.mif"),
                        "-rpe_none".into(),
                        "-pe_dir".into(),
                        "AP".into(),
                        "-force".into(),
                    ],
                ),
                PipelineStep::new(
                    "dwibiascorrect",
                    vec![
                        "dwibiascorrect".into(),
                        "ants".into(),
                        p("dwi_preproc.mif"),
                        p("dwi_unbiased.mif"),
                        "-force".into(),
                    ],
                ),
                PipelineStep::new(
                    "dwi2mask",
                    vec![
                        "dwi2mask".into(),
                        p("dwi_unbiased.mif"),
                        p("mask.mif"),
                        "-force".into(),
                    ],
                ),
                PipelineStep::new(
                    "dwi2response",
                    vec![
                        "dwi2response".into(),
                        "dhollander".into(),
                        p("dwi_unbiased.mif"),
                        p("wm.txt"),
                        p("gm.txt"),
                        p("csf.txt"),
                        "-mask".into(),
                        p("mask.mif"),
                        "-force".into(),
                    ],
                ),
                PipelineStep::new(
                    "dwi2fod",
                    vec![
                        "dwi2fod".into(),
                        "msmt_csd".into(),
                        p("dwi_unbiased.mif"),
                        p("wm.txt"),
                        p("wmfod.mif"),
                        p("gm.txt"),
                        p("gmfod.mif"),
                        p("csf.txt"),
                        p("csffod.mif"),
                        "-mask".into(),
                        p("mask.mif"),
                        "-force".into(),
                    ],
                ),
                PipelineStep::new(
                    "mtnormalise",
                    vec![
                        "mtnormalise".into(),
                        p("wmfod.mif"),
                        p("wmfod_norm.mif"),
                        p("gmfod.mif"),
                        p("gmfod_norm.mif"),
                        p("csffod.mif"),
                        p("csffod_norm.mif"),
                        "-mask".into(),
                        p("mask.mif"),
                        "-force".into(),
                    ],
                ),
                PipelineStep::new(
                    "5ttgen",
                    vec![
                        "5ttgen".into(),
                        "fsl".into(),
                        p("dwi_unbiased.mif"),
                        p("5tt.mif"),
                        "-force".into(),
                    ],
                ),
                PipelineStep::new(
                    "tckgen",
                    vec![
                        "tckgen".into(),
                        p("wmfod_norm.mif"),
                        p("tractogram.tck"),
                        "-algorithm".into(),
                        config.algorithm.mrtrix_name().to_string(),
                        "-select".into(),
                        config.max_tracts.to_string(),
                        "-minlength".into(),
                        config.min_length_mm.to_string(),
                        "-maxlength".into(),
                        config.max_length_mm.to_string(),
                        "-step".into(),
                        config.step_size_mm.to_string(),
                        "-angle".into(),
                        config.angle_threshold_deg.to_string(),
                        "-act".into(),
                        p("5tt.mif"),
                        "-backtrack".into(),
                        "-crop_at_gmwmi".into(),
                        "-seed_dynamic".into(),
                        p("wmfod_norm.mif"),
                        "-force".into(),
                    ],
                ),
                PipelineStep::new(
                    "tcksift2",
                    vec![
                        "tcksift2".into(),
                        p("tractogram.tck"),
                        p("wmfod_norm.mif"),
                        p("sift2_weights.txt"),
                        "-act".into(),
                        p("5tt.mif"),
                        "-force".into(),
                    ],
                ),
                PipelineStep::new(
                    "tck2connectome",
                    vec![
                        "tck2connectome".into(),
                        p("tractogram.tck"),
                        p("parcellation.mif"),
                        p("connectome.csv"),
                        "-tck_weights_in".into(),
                        p("sift2_weights.txt"),
                        "-symmetric".into(),
                        "-zero_diagonal".into(),
                        "-force".into(),
                    ],
                ),
            ];

            if config.bundle_segmentation {
                for bundle in TARGET_BUNDLES {
                    steps.push(PipelineStep::new(
                        "tckedit",
                        vec![
                            "tckedit".into(),
                            p("tractogram.tck"),
                            p(&format!("bundle_{bundle}.tck")),
                            "-include".into(),
                            p(&format!("roi_{bundle}.mif")),
                            "-force".into(),
                        ],
                    ));
                    steps.push(PipelineStep::new(
                        "tckstats",
                        vec![
                            "tckstats".into(),
                            p(&format!("bundle_{bundle}.tck")),
                            "-dump".into(),
                            p(&format!("bundle_{bundle}_lengths.txt")),
                            "-force".into(),
                        ],
                    ));
                }
            }

            Self {
                steps,
                tractogram: out.join("tractogram.tck"),
                connectome_csv: out.join("connectome.csv"),
            }
        }
    }

    /// Parse an MRtrix3 `tck2connectome` CSV matrix.
    ///
    /// MRtrix3 writes whitespace- or comma-separated floats, one row per line,
    /// optionally prefixed with `#` comment lines.
    pub async fn parse_connectome_csv(path: &Path) -> Result<Vec<Vec<f32>>> {
        let text = tokio::fs::read_to_string(path)
            .await
            .with_context(|| format!("reading connectome matrix {}", path.display()))?;
        parse_connectome_str(&text)
    }

    /// Parse a connectome matrix from an in-memory MRtrix3 CSV body.
    pub fn parse_connectome_str(text: &str) -> Result<Vec<Vec<f32>>> {
        let mut matrix = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let row: Vec<f32> = line
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|s| !s.is_empty())
                .map(|s| s.parse::<f32>())
                .collect::<std::result::Result<_, _>>()
                .map_err(|e| NexusError::InvalidInput(format!("malformed connectome row: {e}")))?;
            matrix.push(row);
        }

        if matrix.is_empty() {
            return Err(NexusError::InvalidInput("empty connectome matrix".to_string()).into());
        }
        let n = matrix.len();
        if matrix.iter().any(|r| r.len() != n) {
            return Err(NexusError::InvalidInput(format!(
                "connectome matrix is not square ({n} rows, widths {:?})",
                matrix.iter().map(|r| r.len()).collect::<Vec<_>>()
            ))
            .into());
        }
        Ok(matrix)
    }

    /// Read the per-bundle `tckstats -dump` length files MRtrix3 produced and
    /// summarize them.
    pub async fn parse_bundle_stats(output_dir: &Path) -> Result<Vec<BundleInfo>> {
        let mut bundles = Vec::new();
        for name in TARGET_BUNDLES {
            let path = output_dir.join(format!("bundle_{name}_lengths.txt"));
            let Ok(text) = tokio::fs::read_to_string(&path).await else {
                continue;
            };
            let lengths: Vec<f32> = text
                .lines()
                .filter_map(|l| l.trim().parse::<f32>().ok())
                .collect();
            if lengths.is_empty() {
                continue;
            }
            let mean_length_mm = lengths.iter().sum::<f32>() / lengths.len() as f32;
            bundles.push(BundleInfo {
                name: (*name).to_string(),
                tract_count: lengths.len(),
                mean_length_mm,
                mean_fa: read_scalar(output_dir, &format!("bundle_{name}_fa.txt"))
                    .await
                    .unwrap_or(0.0),
                mean_md: read_scalar(output_dir, &format!("bundle_{name}_md.txt"))
                    .await
                    .unwrap_or(0.0),
                volume_mm3: read_scalar(output_dir, &format!("bundle_{name}_volume.txt"))
                    .await
                    .unwrap_or(0.0),
                laterality_index: None,
            });
        }

        // Derive laterality indices for bundles that have both hemispheres:
        // LI = (L − R) / (L + R) on streamline count.
        let counts: HashMap<String, usize> = bundles
            .iter()
            .map(|b| (b.name.clone(), b.tract_count))
            .collect();
        for bundle in &mut bundles {
            let (base, is_left) = if let Some(base) = bundle.name.strip_suffix("_left") {
                (base, true)
            } else if let Some(base) = bundle.name.strip_suffix("_right") {
                (base, false)
            } else {
                continue;
            };
            let other = if is_left {
                counts.get(&format!("{base}_right"))
            } else {
                counts.get(&format!("{base}_left"))
            };
            if let Some(&other) = other {
                let (l, r) = if is_left {
                    (bundle.tract_count as f32, other as f32)
                } else {
                    (other as f32, bundle.tract_count as f32)
                };
                if l + r > 0.0 {
                    bundle.laterality_index = Some((l - r) / (l + r));
                }
            }
        }

        Ok(bundles)
    }

    async fn read_scalar(dir: &Path, file: &str) -> Option<f32> {
        let text = tokio::fs::read_to_string(dir.join(file)).await.ok()?;
        text.split_whitespace().next()?.parse::<f32>().ok()
    }
}

/// The nexus module for macro-scale connectomics
pub struct NexusModule {
    core: Arc<CerebrumCore>,
    tractography_config: TractographyConfig,
    fc_config: FunctionalConnectivityConfig,
    container: container::ContainerConfig,
}

impl NexusModule {
    /// Create a new nexus module with the default (dry-run) container config.
    pub fn new(
        core: Arc<CerebrumCore>,
        tractography_config: TractographyConfig,
        fc_config: FunctionalConnectivityConfig,
    ) -> Self {
        Self {
            core,
            tractography_config,
            fc_config,
            container: container::ContainerConfig::default(),
        }
    }

    /// Create a new nexus module with an explicit container configuration.
    pub fn with_container(
        core: Arc<CerebrumCore>,
        tractography_config: TractographyConfig,
        fc_config: FunctionalConnectivityConfig,
        container: container::ContainerConfig,
    ) -> Self {
        Self {
            core,
            tractography_config,
            fc_config,
            container,
        }
    }

    /// Run the DTI/HARDI tractography pipeline by orchestrating MRtrix3 in a
    /// container.
    ///
    /// Per the roadmap's descoping decision, none of the MRtrix3 algorithms are
    /// reimplemented here: this method builds the canonical MRtrix3 command
    /// sequence, executes each step in the configured container runtime, then
    /// parses MRtrix3's own outputs (the `tck2connectome` CSV matrix and the
    /// per-bundle `tckstats` summaries) back into the connectome store.
    pub async fn run_tractography(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        dwi_path: &Path,
        output_dir: &Path,
    ) -> Result<TractographyResult> {
        // Verify capability
        self.core.verify_and_audit(
            token,
            "dti_tractography",
            "write",
            None,
            Some(subject_id),
            Some(&format!("tractography:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        ).await?;

        if !self.container.dry_run && !dwi_path.exists() {
            return Err(NexusError::InvalidInput(format!(
                "DWI input not found: {}",
                dwi_path.display()
            ))
            .into());
        }

        tokio::fs::create_dir_all(output_dir).await?;

        let plan = container::TractographyPlan::build(
            dwi_path,
            output_dir,
            &self.tractography_config,
        );

        info!(
            "Running MRtrix3 tractography for {}/{} ({} steps, runtime={}, dry_run={})",
            subject_id,
            session_id,
            plan.steps.len(),
            self.container.runtime.as_str(),
            self.container.dry_run
        );

        for step in &plan.steps {
            self.container
                .run(step, &[dwi_path.parent().unwrap_or(Path::new(".")), output_dir])
                .await
                .map_err(|e| NexusError::TractographyError(format!("{}: {e}", step.name)))?;
        }

        // Parse the connectome matrix MRtrix3 wrote (tck2connectome output).
        let matrix = if self.container.dry_run {
            None
        } else {
            match container::parse_connectome_csv(&plan.connectome_csv).await {
                Ok(m) => Some(m),
                Err(e) => {
                    warn!("Could not parse connectome CSV: {e}");
                    None
                }
            }
        };

        // Parse per-bundle statistics from the bundle segmentation step.
        let bundles = if self.container.dry_run {
            Vec::new()
        } else {
            container::parse_bundle_stats(output_dir).await.unwrap_or_default()
        };

        let tract_count = matrix
            .as_ref()
            .map(|m| m.iter().flatten().sum::<f32>().round() as usize)
            .unwrap_or(0);
        let total_length_mm = bundles
            .iter()
            .map(|b| b.mean_length_mm * b.tract_count as f32)
            .sum::<f32>();
        let mean_length_mm = if tract_count > 0 {
            total_length_mm / tract_count as f32
        } else {
            0.0
        };

        let result = TractographyResult {
            subject_id: subject_id.to_string(),
            session_id: session_id.to_string(),
            tract_count,
            total_length_mm,
            mean_length_mm,
            bundles,
            tractogram_path: plan.tractogram.to_string_lossy().to_string(),
            connectome_csv_path: plan.connectome_csv.to_string_lossy().to_string(),
            pipeline_steps: plan.steps.iter().map(|s| s.name.to_string()).collect(),
            computed_at: Utc::now(),
        };

        // Store structural connectivity in the connectome store.
        if let Some(matrix) = matrix {
            self.store_structural_connectivity(subject_id, session_id, &matrix)
                .await?;
        }

        Ok(result)
    }

    /// Store a structural connectivity matrix in the connectome store.
    ///
    /// Rows/columns are matched positionally against the region nodes already
    /// present in the store (populated from the Desikan-Killiany or Schaefer
    /// atlas), which is the same ordering `tck2connectome` uses when handed the
    /// corresponding parcellation image.
    async fn store_structural_connectivity(
        &self,
        subject_id: &str,
        session_id: &str,
        matrix: &[Vec<f32>],
    ) -> Result<()> {
        let store = self.core.connectome_store();
        let mut regions = store.get_nodes_by_type(NodeType::Region);
        regions.sort_by(|a, b| a.id.cmp(&b.id));
        let node_ids: Vec<_> = regions.iter().map(|r| r.id.clone()).collect();

        let n = matrix.len();
        if node_ids.len() < n {
            return Err(NexusError::InvalidInput(format!(
                "Connectome matrix is {n}x{n} but the store only holds {} region nodes; \
                 populate the atlas before ingesting tractography",
                node_ids.len()
            ))
            .into());
        }

        // Normalize by the strongest connection so tract counts become a
        // comparable [0,1] structural weight across subjects.
        let max_weight = matrix
            .iter()
            .flatten()
            .copied()
            .fold(0.0f32, f32::max)
            .max(1.0);

        let mut edges_written = 0usize;
        for (i, row) in matrix.iter().enumerate() {
            for (j, &raw) in row.iter().enumerate().take(n) {
                if i == j || raw <= 0.0 {
                    continue;
                }
                let weight = raw / max_weight;
                let mut attributes = EdgeAttributes {
                    weight,
                    // Streamline count is the raw tract-strength evidence; keep
                    // it alongside the normalized weight for provenance.
                    myelin_integrity: None,
                    delay_ms: None,
                    ..Default::default()
                };
                attributes
                    .custom
                    .insert("streamline_count".to_string(), raw.to_string());
                attributes
                    .custom
                    .insert("session_id".to_string(), session_id.to_string());
                attributes
                    .custom
                    .insert("subject_id".to_string(), subject_id.to_string());

                store.add_edge(ConnectomeEdge {
                    source: node_ids[i].clone(),
                    target: node_ids[j].clone(),
                    edge_type: EdgeType::StructuralTract,
                    attributes,
                    created_at: Utc::now(),
                    updated_at: Utc::now(),
                })?;
                edges_written += 1;
            }
        }

        info!("Stored {edges_written} structural edges for {subject_id}/{session_id}");
        Ok(())
    }

    /// Compute functional connectivity from fMRI time series
    pub async fn compute_functional_connectivity(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        fmri_data: &DMatrix<f32>, // [timepoints x regions]
        region_labels: &[String],
    ) -> Result<FunctionalConnectivityResult> {
        self.core.verify_and_audit(
            token,
            "functional_mri",
            "write",
            None,
            Some(subject_id),
            Some(&format!("fc:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        ).await?;

        let n_regions = fmri_data.ncols();
        let n_timepoints = fmri_data.nrows();

        // Preprocess
        let mut cols: Vec<Vec<f32>> = (0..n_regions)
            .map(|j| (0..n_timepoints).map(|i| fmri_data[(i, j)]).collect())
            .collect();

        // Detrend: remove the least-squares linear trend from every region's
        // time course (scanner drift is the dominant low-frequency confound in
        // resting-state BOLD).
        if self.fc_config.detrend {
            let x_mean = (n_timepoints as f32 - 1.0) / 2.0;
            let x_var: f32 = (0..n_timepoints)
                .map(|i| {
                    let d = i as f32 - x_mean;
                    d * d
                })
                .sum::<f32>()
                / n_timepoints as f32;

            for j in 0..n_regions {
                let y_mean = mean_of(&cols[j]);
                let cov: f32 = (0..n_timepoints)
                    .map(|i| (cols[j][i] - y_mean) * (i as f32 - x_mean))
                    .sum::<f32>()
                    / n_timepoints as f32;
                let slope = if x_var > f32::EPSILON { cov / x_var } else { 0.0 };
                let intercept = y_mean - slope * x_mean;
                for i in 0..n_timepoints {
                    cols[j][i] -= slope * i as f32 + intercept;
                }
            }
        }

        // Bandpass filter the BOLD time courses. Resting-state FC is
        // conventionally restricted to 0.01–0.1 Hz; we realize the band with a
        // zero-phase (forward-backward) 2nd-order Butterworth so the
        // correlation structure is not distorted by filter phase lag.
        if let Some((low, high)) = self.fc_config.bandpass_filter {
            let fs = 1.0 / self.fc_config.tr_seconds.max(1e-3);
            if high < fs / 2.0 {
                for j in 0..n_regions {
                    let column: Vec<f32> = cols[j].clone();
                    let filtered = signal::filtfilt_bandpass(&column, low, high, fs);
                    for i in 0..n_timepoints {
                        cols[j][i] = filtered[i];
                    }
                }
            } else {
                warn!(
                    "Bandpass high cutoff {high} Hz exceeds Nyquist {} Hz for TR={}s; skipping filter",
                    fs / 2.0,
                    self.fc_config.tr_seconds
                );
            }
        }

        // Standardize (z-score) each region so the dot product below is exactly
        // the Pearson correlation.
        if self.fc_config.standardize {
            for j in 0..n_regions {
                let mean = mean_of(&cols[j]);
                let var: f32 = (0..n_timepoints)
                    .map(|i| {
                        let d = cols[j][i] - mean;
                        d * d
                    })
                    .sum::<f32>()
                    / n_timepoints as f32;
                let std = var.sqrt();
                if std > 1e-6 {
                    for i in 0..n_timepoints {
                        cols[j][i] = (cols[j][i] - mean) / std;
                    }
                }
            }
        }

        let processed = DMatrix::from_fn(n_timepoints, n_regions, |i, j| cols[j][i]);

        // Compute the connectivity matrix for the configured method.
        let matrix = match self.fc_config.method {
            FcMethod::Partial => signal::partial_correlation(&processed),
            _ => signal::correlation_matrix(&processed),
        };

        // Dynamic FC if configured: sliding-window correlation over the
        // preprocessed time courses, stepping by half a window (50% overlap).
        let dynamic_fc = if let Some(window_sec) = self.fc_config.dynamic_window_sec {
            let tr = self.fc_config.tr_seconds;
            let window_size = ((window_sec / tr).round() as usize).clamp(2, n_timepoints);
            let step_size = (window_size / 2).max(1);

            let mut windows = Vec::new();
            let mut timestamps = Vec::new();

            let mut start = 0usize;
            while start + window_size <= n_timepoints {
                let window_data = DMatrix::from_fn(window_size, n_regions, |i, j| processed[(start + i, j)]);
                windows.push(signal::correlation_matrix(&window_data));
                timestamps.push(start as f32 * tr);
                start += step_size;
            }

            Some(DynamicFunctionalConnectivity {
                window_size_tr: window_size,
                step_size_tr: step_size,
                windows,
                window_timestamps: timestamps,
            })
        } else {
            None
        };

        let result = FunctionalConnectivityResult {
            subject_id: subject_id.to_string(),
            session_id: session_id.to_string(),
            matrix,
            node_labels: region_labels.to_vec(),
            method: self.fc_config.method,
            dynamic_fc,
            computed_at: Utc::now(),
        };

        // Store functional connectivity in connectome store
        self.store_functional_connectivity(token, subject_id, session_id, &result, n_timepoints)
            .await?;

        Ok(result)
    }

    /// Store functional connectivity in connectome store
    async fn store_functional_connectivity(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        fc: &FunctionalConnectivityResult,
        n_timepoints: usize,
    ) -> Result<()> {
        let store = self.core.connectome_store();
        let n = fc.matrix.len();

        // Get region node IDs
        let regions = store.get_nodes_by_type(NodeType::Region);
        let node_ids: Vec<_> = regions.iter().map(|r| r.id.clone()).collect();

        if node_ids.len() >= n {
            for i in 0..n {
                for j in 0..n {
                    let r = fc.matrix[i][j];
                    let weight = r.abs();
                    if weight > 0.1 {
                        let p_value = fc_p_value(fc.method, r, n_timepoints, n);
                        let edge = ConnectomeEdge {
                            source: node_ids[i].clone(),
                            target: node_ids[j].clone(),
                            edge_type: EdgeType::FunctionalConnectivity,
                            attributes: EdgeAttributes {
                                weight,
                                p_value: p_value.map(|p| p as f32),
                                ..Default::default()
                            },
                            created_at: Utc::now(),
                            updated_at: Utc::now(),
                        };
                        store.add_edge(edge)?;
                    }
                }
            }
        }

        Ok(())
    }

    /// Compute graph theory metrics
    pub async fn compute_graph_metrics(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
    ) -> Result<GraphMetrics> {
        self.core.verify_and_audit(
            token,
            "connectome",
            "read",
            None,
            Some(subject_id),
            Some(&format!("graph_metrics:{}", subject_id)),
            AuditOutcome::Success,
        ).await?;

        let metrics = self.core.get_graph_metrics(token, subject_id).await?;
        Ok(metrics)
    }

    /// Get structural connectome for a subject
    pub async fn get_structural_connectome(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
    ) -> Result<GraphMetrics> {
        self.core.verify_and_audit(
            token,
            "structural_mri",
            "read",
            None,
            Some(subject_id),
            Some(&format!("structural_connectome:{}", subject_id)),
            AuditOutcome::Success,
        ).await?;

        let metrics = self.core.get_structural_connectome(token, subject_id).await?;
        Ok(metrics)
    }

    /// Get functional connectome for a subject/session
    pub async fn get_functional_connectome(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
    ) -> Result<GraphMetrics> {
        self.core.verify_and_audit(
            token,
            "functional_mri",
            "read",
            None,
            Some(subject_id),
            Some(&format!("functional_connectome:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        ).await?;

        let metrics = self.core.get_functional_connectome(token, subject_id, session_id).await?;
        Ok(metrics)
    }

    /// Query graph neighbors
    pub async fn query_neighbors(
        &self,
        token: &CapabilityToken,
        node_id: &str,
        edge_type: Option<EdgeType>,
    ) -> Result<Vec<(ConnectomeNode, ConnectomeEdge)>> {
        self.core.query_neighbors(token, node_id, edge_type).await
    }

    /// K-hop neighborhood query
    pub async fn query_k_hop(
        &self,
        token: &CapabilityToken,
        node_id: &str,
        k: usize,
        edge_type: Option<EdgeType>,
    ) -> Result<Vec<ConnectomeNode>> {
        self.core.query_k_hop(token, node_id, k, edge_type).await
    }

    /// Subgraph extraction
    pub async fn extract_subgraph(
        &self,
        token: &CapabilityToken,
        node_ids: &[String],
    ) -> Result<Subgraph> {
        self.core.extract_subgraph(token, node_ids).await
    }

    /// Cross-scale query: macro region -> micro cells/genes
    pub async fn cross_scale_query(
        &self,
        token: &CapabilityToken,
        region_id: &str,
        target_node_type: NodeType,
    ) -> Result<Vec<ConnectomeNode>> {
        self.core.cross_scale_query(token, region_id, target_node_type).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tractography_config_default() {
        let config = TractographyConfig::default();
        assert_eq!(config.algorithm, TractographyAlgorithm::Ifod2);
        assert_eq!(config.max_tracts, 10_000_000);
    }

    #[test]
    fn test_fc_config_default() {
        let config = FunctionalConnectivityConfig::default();
        assert_eq!(config.method, FcMethod::Pearson);
        assert_eq!(config.bandpass_filter, Some((0.01, 0.1)));
    }

    // ------------------------------------------------------------------
    // Container orchestration
    // ------------------------------------------------------------------

    #[test]
    fn plan_covers_the_full_mrtrix_pipeline_in_order() {
        let plan = container::TractographyPlan::build(
            Path::new("/data/sub-01/dwi.mif"),
            Path::new("/out"),
            &TractographyConfig::default(),
        );

        let names: Vec<_> = plan.steps.iter().map(|s| s.name).collect();
        // Preprocessing must precede FOD estimation, which must precede tracking.
        let idx = |n: &str| names.iter().position(|x| *x == n).expect(n);
        assert!(idx("dwidenoise") < idx("mrdegibbs"));
        assert!(idx("mrdegibbs") < idx("dwifslpreproc"));
        assert!(idx("dwi2response") < idx("dwi2fod"));
        assert!(idx("dwi2fod") < idx("tckgen"));
        assert!(idx("tckgen") < idx("tcksift2"));
        assert!(idx("tcksift2") < idx("tck2connectome"));
        assert!(plan.tractogram.ends_with("tractogram.tck"));
        assert!(plan.connectome_csv.ends_with("connectome.csv"));
    }

    #[test]
    fn plan_threads_config_into_tckgen() {
        let config = TractographyConfig {
            algorithm: TractographyAlgorithm::SdStream,
            max_tracts: 500_000,
            min_length_mm: 20.0,
            max_length_mm: 200.0,
            ..Default::default()
        };
        let plan =
            container::TractographyPlan::build(Path::new("dwi.mif"), Path::new("out"), &config);
        let tckgen = plan.steps.iter().find(|s| s.name == "tckgen").unwrap();
        assert!(tckgen.argv.contains(&"SD_STREAM".to_string()));
        assert!(tckgen.argv.contains(&"500000".to_string()));
        assert!(tckgen.argv.contains(&"20".to_string()));
    }

    #[test]
    fn bundle_segmentation_can_be_disabled() {
        let with = container::TractographyPlan::build(
            Path::new("dwi.mif"),
            Path::new("out"),
            &TractographyConfig::default(),
        );
        let without = container::TractographyPlan::build(
            Path::new("dwi.mif"),
            Path::new("out"),
            &TractographyConfig {
                bundle_segmentation: false,
                ..Default::default()
            },
        );
        assert!(with.steps.len() > without.steps.len());
        assert!(!without.steps.iter().any(|s| s.name == "tckedit"));
    }

    #[test]
    fn docker_command_line_binds_mounts_and_image() {
        let cfg = container::ContainerConfig::default();
        let step = container::TractographyPlan::build(
            Path::new("/data/dwi.mif"),
            Path::new("/out"),
            &TractographyConfig::default(),
        )
        .steps
        .remove(0);

        let argv = cfg.command_line(&step, &[Path::new("/data"), Path::new("/out")]);
        assert_eq!(argv[0], "docker");
        assert!(argv.contains(&"/data:/data".to_string()));
        assert!(argv.contains(&"/out:/out".to_string()));
        assert!(argv.contains(&"mrtrix3/mrtrix3:3.0.4".to_string()));
        assert!(argv.iter().any(|a| a == "dwidenoise"));
    }

    #[test]
    fn native_runtime_runs_the_bare_command() {
        let cfg = container::ContainerConfig {
            runtime: container::ContainerRuntime::Native,
            ..Default::default()
        };
        let step = container::PipelineStep {
            name: "tckgen",
            argv: vec!["tckgen".into(), "a".into(), "b".into()],
        };
        assert_eq!(
            cfg.command_line(&step, &[Path::new("/data")]),
            vec!["tckgen", "a", "b"]
        );
    }

    #[test]
    fn apptainer_uses_bind_flags() {
        let cfg = container::ContainerConfig {
            runtime: container::ContainerRuntime::Apptainer,
            image: "mrtrix3.sif".to_string(),
            ..Default::default()
        };
        let step = container::PipelineStep {
            name: "tckgen",
            argv: vec!["tckgen".into()],
        };
        let argv = cfg.command_line(&step, &[Path::new("/scratch"), Path::new("/scratch")]);
        assert_eq!(argv[0], "apptainer");
        assert_eq!(argv[1], "exec");
        // Duplicate mounts collapse to one bind.
        assert_eq!(argv.iter().filter(|a| *a == "--bind").count(), 1);
    }

    // ------------------------------------------------------------------
    // Connectome CSV parsing
    // ------------------------------------------------------------------

    #[test]
    fn parses_mrtrix_connectome_csv() {
        let csv = "# generated by tck2connectome\n0 5 3\n5,0,7\n3 7 0\n";
        let m = container::parse_connectome_str(csv).unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m[0], vec![0.0, 5.0, 3.0]);
        assert_eq!(m[1][2], 7.0);
    }

    #[test]
    fn rejects_non_square_connectome() {
        assert!(container::parse_connectome_str("0 1\n1 0 2\n").is_err());
        assert!(container::parse_connectome_str("").is_err());
        assert!(container::parse_connectome_str("0 x\n1 0\n").is_err());
    }

    // ------------------------------------------------------------------
    // Signal processing
    // ------------------------------------------------------------------

    #[test]
    fn correlation_matrix_is_exact_for_known_signals() {
        // Column 1 = t, column 2 = 2t (perfectly correlated),
        // column 3 = -t (perfectly anti-correlated).
        let n = 64;
        let data = DMatrix::from_fn(n, 3, |i, j| match j {
            0 => i as f32,
            1 => 2.0 * i as f32,
            _ => -(i as f32),
        });
        let c = signal::correlation_matrix(&data);
        assert!((c[0][0] - 1.0).abs() < 1e-5);
        assert!((c[0][1] - 1.0).abs() < 1e-4);
        assert!((c[0][2] + 1.0).abs() < 1e-4);
    }

    #[test]
    fn correlation_matrix_handles_constant_columns() {
        let data = DMatrix::from_fn(16, 2, |i, j| if j == 0 { 1.0 } else { i as f32 });
        let c = signal::correlation_matrix(&data);
        // A zero-variance column has undefined correlation; we report 0 rather
        // than NaN so downstream graph construction stays well-defined.
        assert_eq!(c[0][1], 0.0);
        assert!(c.iter().flatten().all(|v| v.is_finite()));
    }

    #[test]
    fn filtfilt_bandpass_keeps_in_band_and_kills_out_of_band() {
        let fs = 10.0f32; // TR = 0.1 s
        let n = 4096;
        let make = |freq: f32| -> Vec<f32> {
            (0..n)
                .map(|i| (2.0 * std::f32::consts::PI * freq * i as f32 / fs).sin())
                .collect()
        };

        let peak = |v: &[f32]| -> f32 {
            v[n / 4..3 * n / 4]
                .iter()
                .fold(0.0f32, |acc, x| acc.max(x.abs()))
        };

        let in_band = signal::filtfilt_bandpass(&make(0.05), 0.01, 0.1, fs);
        let out_of_band = signal::filtfilt_bandpass(&make(1.5), 0.01, 0.1, fs);

        assert!(peak(&in_band) > 0.5, "in-band attenuated: {}", peak(&in_band));
        assert!(
            peak(&out_of_band) < 0.1 * peak(&in_band),
            "out-of-band not rejected: {}",
            peak(&out_of_band)
        );
    }

    #[test]
    fn filtfilt_is_zero_phase() {
        // A zero-phase filter must not shift the peak of a symmetric burst.
        let fs = 10.0f32;
        let n = 1024;
        let center = n / 2;
        let x: Vec<f32> = (0..n)
            .map(|i| {
                let d = (i as f32 - center as f32) / 30.0;
                (-d * d).exp() * (2.0 * std::f32::consts::PI * 0.05 * i as f32 / fs).cos()
            })
            .collect();
        let y = signal::filtfilt_bandpass(&x, 0.01, 0.1, fs);
        let argmax = |v: &[f32]| {
            v.iter()
                .enumerate()
                .max_by(|a, b| a.1.abs().partial_cmp(&b.1.abs()).unwrap())
                .unwrap()
                .0
        };
        let shift = (argmax(&y) as i64 - argmax(&x) as i64).abs();
        assert!(shift <= 2, "zero-phase filter shifted peak by {shift} samples");
    }

    #[test]
    fn partial_correlation_removes_the_common_driver() {
        // x and y are both driven by z; their marginal correlation is high but
        // their partial correlation given z should collapse toward zero.
        let n = 512;
        let mut seed = 42u64;
        let mut rand = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as f32 / (1u64 << 31) as f32) - 0.5
        };

        let z: Vec<f32> = (0..n).map(|_| rand()).collect();
        let x: Vec<f32> = z.iter().map(|v| v + 0.1 * rand()).collect();
        let y: Vec<f32> = z.iter().map(|v| v + 0.1 * rand()).collect();

        let data = DMatrix::from_fn(n, 3, |i, j| match j {
            0 => x[i],
            1 => y[i],
            _ => z[i],
        });

        let marginal = signal::correlation_matrix(&data);
        let partial = signal::partial_correlation(&data);

        assert!(marginal[0][1] > 0.9, "expected strong marginal r, got {}", marginal[0][1]);
        assert!(
            partial[0][1].abs() < marginal[0][1],
            "partial r ({}) should be below marginal r ({})",
            partial[0][1],
            marginal[0][1]
        );
    }

    #[test]
    fn partial_correlation_falls_back_when_underdetermined() {
        // Fewer timepoints than regions => singular covariance => fall back.
        let data = DMatrix::from_fn(3, 8, |i, j| (i * j) as f32);
        let p = signal::partial_correlation(&data);
        assert_eq!(p.len(), 8);
        assert!(p.iter().flatten().all(|v| v.is_finite()));
    }
}

/// Two-sided p-value for a correlation `r` estimated from `n_timepoints` samples.
///
/// Pearson correlation uses `df = n - 2`. Partial correlation controlling for the
/// other `n_nodes - 2` variables uses `df = n - n_nodes`. Returns `None` when the
/// degrees of freedom are not positive, so no p-value is reported rather than a
/// fabricated one.
fn fc_p_value(method: FcMethod, r: f32, n_timepoints: usize, n_nodes: usize) -> Option<f64> {
    let df = match method {
        FcMethod::Partial => n_timepoints as f64 - n_nodes as f64,
        _ => n_timepoints as f64 - 2.0,
    };
    correlation_p_value(r as f64, df)
}

/// Two-sided p-value for `H0: rho = 0` given sample correlation `r` and `df` degrees of freedom.
///
/// Uses t = r * sqrt(df / (1 - r^2)) and the Student-t tail, which equals the
/// regularized incomplete beta I_{df/(df+t^2)}(df/2, 1/2).
fn correlation_p_value(r: f64, df: f64) -> Option<f64> {
    if df <= 0.0 {
        return None;
    }
    if r.abs() >= 1.0 {
        return Some(0.0);
    }
    let t2 = r * r * df / (1.0 - r * r);
    let x = df / (df + t2);
    Some(regularized_incomplete_beta(x, df / 2.0, 0.5).clamp(0.0, 1.0))
}

/// Natural log of the gamma function (Lanczos approximation, g = 7).
fn ln_gamma(x: f64) -> f64 {
    const COEF: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    if x < 0.5 {
        // Reflection formula.
        let pi = std::f64::consts::PI;
        return (pi / (pi * x).sin()).abs().ln() - ln_gamma(1.0 - x);
    }
    let x = x - 1.0;
    let mut a = COEF[0];
    let t = x + 7.5;
    for (i, c) in COEF.iter().enumerate().skip(1) {
        a += c / (x + i as f64);
    }
    0.5 * (2.0 * std::f64::consts::PI).ln() + (x + 0.5) * t.ln() - t + a.ln()
}

/// Regularized incomplete beta function I_x(a, b), via Lentz's continued fraction.
fn regularized_incomplete_beta(x: f64, a: f64, b: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let front = (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b)
        + a * x.ln()
        + b * (1.0 - x).ln())
    .exp();
    if x < (a + 1.0) / (a + b + 2.0) {
        front * beta_continued_fraction(x, a, b) / a
    } else {
        1.0 - front * beta_continued_fraction(1.0 - x, b, a) / b
    }
}

fn beta_continued_fraction(x: f64, a: f64, b: f64) -> f64 {
    const TINY: f64 = 1e-300;
    const EPS: f64 = 1e-14;
    let qab = a + b;
    let qap = a + 1.0;
    let qam = a - 1.0;
    let mut c = 1.0;
    let mut d = 1.0 - qab * x / qap;
    if d.abs() < TINY {
        d = TINY;
    }
    d = 1.0 / d;
    let mut h = d;
    for m in 1..=300 {
        let m = m as f64;
        let m2 = 2.0 * m;
        let aa = m * (b - m) * x / ((qam + m2) * (a + m2));
        d = 1.0 + aa * d;
        if d.abs() < TINY {
            d = TINY;
        }
        c = 1.0 + aa / c;
        if c.abs() < TINY {
            c = TINY;
        }
        d = 1.0 / d;
        h *= d * c;
        let aa = -(a + m) * (qab + m) * x / ((a + m2) * (qap + m2));
        d = 1.0 + aa * d;
        if d.abs() < TINY {
            d = TINY;
        }
        c = 1.0 + aa / c;
        if c.abs() < TINY {
            c = TINY;
        }
        d = 1.0 / d;
        let del = d * c;
        h *= del;
        if (del - 1.0).abs() < EPS {
            break;
        }
    }
    h
}

#[cfg(test)]
mod p_value_tests {
    use super::*;

    #[test]
    fn student_t_two_sided_critical_values() {
        // t = 2.228 with df = 10 is the two-sided 0.05 critical value.
        let t: f64 = 2.228;
        let df: f64 = 10.0;
        let r = t / (t * t + df).sqrt();
        let p = correlation_p_value(r, df).unwrap();
        assert!((p - 0.05).abs() < 1e-3, "p = {p}");

        // t = 2.042 with df = 30 is the two-sided 0.05 critical value.
        let t: f64 = 2.042;
        let df: f64 = 30.0;
        let r = t / (t * t + df).sqrt();
        let p = correlation_p_value(r, df).unwrap();
        assert!((p - 0.05).abs() < 1e-3, "p = {p}");
    }

    #[test]
    fn zero_correlation_is_not_significant() {
        assert!((correlation_p_value(0.0, 50.0).unwrap() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn strong_correlation_is_highly_significant() {
        let p = correlation_p_value(0.95, 100.0).unwrap();
        assert!(p < 1e-20, "p = {p}");
    }

    #[test]
    fn no_p_value_without_degrees_of_freedom() {
        assert!(correlation_p_value(0.5, 0.0).is_none());
        assert!(fc_p_value(FcMethod::Partial, 0.5, 10, 10).is_none());
    }
}
