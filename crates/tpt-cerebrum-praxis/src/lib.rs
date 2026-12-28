//! tpt-cerebrum-praxis: Behavioral tracking & psychometrics (Phase 3)
//!
//! This crate implements:
//! - Behavioral tracking ingestion (DeepLabCut, eye-tracking, motion capture)
//! - Psychometrics/cognitive-testing longitudinal tracking
//! - Drift-diffusion decision-making models (EZ-diffusion closed-form fit)
//! - Neural decoding pipelines (ridge-regression population decoder)

// Many ingestion/decoding entry points legitimately take several coordinated
// arguments (subject/session/channels/time-window), and scientific data
// structures are often tuple-heavy. The workspace clippy policy already allows
// `too_many_arguments` and `type_complexity` for this scientific-code style.
#![allow(clippy::too_many_arguments, clippy::type_complexity)]

pub mod ddm;
pub mod decoding;
pub mod deeplabcut;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use time::OffsetDateTime;
use ndarray::{Array1, Array2};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::instrument;
use uuid::Uuid;

use tpt_cerebrum_audit::AuditOutcome;
use tpt_cerebrum_core::{CapabilityToken, CerebrumCore};

/// Errors for praxis operations
#[derive(Error, Debug)]
pub enum PraxisError {
    #[error("Behavioral ingestion failed: {0}")]
    BehavioralIngestionError(String),
    #[error("Psychometrics processing failed: {0}")]
    PsychometricsError(String),
    #[error("Decoding pipeline failed: {0}")]
    DecodingError(String),
    #[error("Time-locking failed: {0}")]
    TimeLockError(String),
    #[error("Unauthorized: {0}")]
    Unauthorized(String),
}

/// Behavioral tracking data
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BehavioralData {
    pub session_id: String,
    pub subject_id: String,
    pub tracking_type: TrackingType,
    pub timestamps: Vec<f64>, // seconds
    pub data: Array2<f32>,    // [time x features]
    pub feature_names: Vec<String>,
    pub metadata: HashMap<String, String>,
    pub recorded_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackingType {
    DeepLabCut,
    EyeTracking,
    MotionCapture,
    Custom,
}

/// Psychometric test result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PsychometricResult {
    pub test_id: String,
    pub subject_id: String,
    pub session_id: String,
    pub test_type: PsychometricTestType,
    pub score: f32,
    pub percentile: Option<f32>,
    pub reaction_times: Option<Vec<f32>>,
    pub accuracy: Option<f32>,
    pub drift_diffusion_params: Option<DriftDiffusionParams>,
    pub administered_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PsychometricTestType {
    NBack,
    Stroop,
    Flanker,
    GoNoGo,
    DigitSpan,
    TrailMaking,
    Custom,
}

/// Drift-diffusion model parameters
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriftDiffusionParams {
    pub drift_rate: f32,
    pub boundary_separation: f32,
    pub non_decision_time: f32,
    pub starting_point_bias: f32,
}

/// Neural decoding result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecodingResult {
    pub decoder_id: String,
    pub subject_id: String,
    pub session_id: String,
    pub decoded_variable: String,
    pub predictions: Vec<f32>,
    pub ground_truth: Option<Vec<f32>>,
    pub accuracy: Option<f32>,
    pub model_type: DecoderType,
    pub computed_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DecoderType {
    LinearRegression,
    SVM,
    RandomForest,
    NeuralNetwork,
    KalmanFilter,
    Custom,
}

/// The praxis module for behavioral/psychometric data
pub struct PraxisModule {
    core: Arc<CerebrumCore>,
}

impl PraxisModule {
    /// Create a new praxis module
    pub fn new(core: Arc<CerebrumCore>) -> Self {
        Self { core }
    }

    /// Ingest behavioral tracking data
    #[instrument(skip(self, token, data))]
    pub async fn ingest_behavioral(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        data: BehavioralData,
    ) -> Result<()> {
        self.core
            .verify_and_audit(
                token,
                "behavioral_tracking",
                "write",
                None,
                Some(subject_id),
                Some(&format!("behavioral:{}:{}", subject_id, session_id)),
                AuditOutcome::Success,
            )
            .await?;

        let tsdb = self.core.tsdb();
        let write_session = tsdb.start_write(subject_id.to_string(), session_id.to_string())?;

        for (i, feature) in data.feature_names.iter().enumerate() {
            let channel_id = format!("behavioral_{}", feature);
            let timestamps_ns: Vec<i64> =
                data.timestamps.iter().map(|t| (t * 1e9) as i64).collect();
            let values: Vec<f32> = data.data.column(i).to_vec();
            write_session.write(&channel_id, &timestamps_ns, &values)?;
        }

        write_session.commit()?;
        Ok(())
    }

    /// Ingest a parsed DeepLabCut tracking table, time-locked to neural data by
    /// frame index, storing per-bodypart coordinates as behavioral channels.
    pub async fn ingest_deeplabcut(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        table: &deeplabcut::DeepLabCutTable,
        frame_rate_hz: f64,
    ) -> Result<()> {
        self.core
            .verify_and_audit(
                token,
                "behavioral_tracking",
                "write",
                None,
                Some(subject_id),
                Some(&format!("deeplabcut:{}:{}", subject_id, session_id)),
                AuditOutcome::Success,
            )
            .await?;

        // Pivot: for each bodypart, collect (t, x) and (t, y) channels.
        let mut by_part: HashMap<&str, (Vec<i64>, Vec<f32>, Vec<f32>)> = HashMap::new();
        for row in &table.rows {
            let entry = by_part
                .entry(row.bodypart.as_str())
                .or_insert_with(|| (Vec::new(), Vec::new(), Vec::new()));
            let t_ns = (row.frame as f64 / frame_rate_hz * 1e9) as i64;
            entry.0.push(t_ns);
            entry.1.push(row.x);
            entry.2.push(row.y);
        }

        let tsdb = self.core.tsdb();
        let write_session = tsdb.start_write(subject_id.to_string(), session_id.to_string())?;
        for (part, (ts, xs, ys)) in by_part {
            write_session.write(&format!("dlc_{}_x", part), &ts, &xs)?;
            write_session.write(&format!("dlc_{}_y", part), &ts, &ys)?;
        }
        write_session.commit()?;
        Ok(())
    }

    /// Ingest a DeepLabCut CSV file from disk.
    pub async fn ingest_deeplabcut_csv(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        path: &Path,
        frame_rate_hz: f64,
    ) -> Result<usize> {
        let table = deeplabcut::parse_deeplabcut_csv(path)
            .map_err(|e| PraxisError::BehavioralIngestionError(e.to_string()))?;
        let n = table.rows.len();
        self.ingest_deeplabcut(token, subject_id, session_id, &table, frame_rate_hz).await?;
        Ok(n)
    }

    /// Record psychometric test result
    pub async fn record_psychometric(
        &self,
        token: &CapabilityToken,
        result: PsychometricResult,
    ) -> Result<()> {
        self.core
            .verify_and_audit(
                token,
                "psychometric",
                "write",
                None,
                Some(&result.subject_id),
                Some(&format!("psychometric:{}:{}", result.subject_id, result.session_id)),
                AuditOutcome::Success,
            )
            .await?;
        Ok(())
    }

    /// Run a neural decoding pipeline: query neural + behavioral channels from
    /// TSDB, align by sample index, fit a ridge decoder, and report R².
    pub async fn run_decoding(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        neural_channel_ids: &[String],
        behavioral_channel_id: &str,
        start_time: OffsetDateTime,
        end_time: OffsetDateTime,
    ) -> Result<DecodingResult> {
        self.core
            .verify_and_audit(
                token,
                "simulation_output",
                "read",
                None,
                Some(subject_id),
                Some(&format!("decoding:{}:{}", subject_id, session_id)),
                AuditOutcome::Success,
            )
            .await?;

        let neural = self
            .core
            .query_time_series(
                token,
                subject_id,
                session_id,
                neural_channel_ids,
                start_time,
                end_time,
            )
            .await
            .map_err(|e| PraxisError::DecodingError(e.to_string()))?;
        let behavioral = self
            .core
            .query_time_series(
                token,
                subject_id,
                session_id,
                &[behavioral_channel_id.to_string()],
                start_time,
                end_time,
            )
            .await
            .map_err(|e| PraxisError::DecodingError(e.to_string()))?;

        // Align by sample index: build X from neural channels, y from behavioral.
        let n = neural_channel_ids
            .iter()
            .filter_map(|c| neural.get_channel(c))
            .map(|(ts, _)| ts.len())
            .min()
            .unwrap_or(0);
        let y_src = behavioral
            .get_channel(behavioral_channel_id)
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        let n = n.min(y_src.len());

        if n == 0 {
            return Err(PraxisError::TimeLockError(
                "no overlapping samples between neural and behavioral channels".to_string(),
            )
            .into());
        }

        let mut x = Array2::<f64>::zeros((n, neural_channel_ids.len()));
        for (j, c) in neural_channel_ids.iter().enumerate() {
            if let Some((_, vals)) = neural.get_channel(c) {
                for i in 0..n {
                    x[[i, j]] = vals[i] as f64;
                }
            }
        }
        let y = Array1::from(y_src[..n].iter().map(|v| *v as f64).collect::<Vec<f64>>());

        let decoder = decoding::fit_ridge(&x, &y, 1e-3);
        let preds = decoding::predict(&decoder, &x);
        let r2 = decoding::r_squared(&decoder, &x, &y);

        Ok(DecodingResult {
            decoder_id: Uuid::new_v4().to_string(),
            subject_id: subject_id.to_string(),
            session_id: session_id.to_string(),
            decoded_variable: behavioral_channel_id.to_string(),
            predictions: preds.iter().map(|v| *v as f32).collect(),
            ground_truth: Some(y.iter().map(|v| *v as f32).collect()),
            accuracy: Some(r2 as f32),
            model_type: DecoderType::LinearRegression,
            computed_at: OffsetDateTime::now_utc(),
        })
    }

    /// Fit drift-diffusion parameters from raw reaction-time / choice data.
    pub async fn fit_drift_diffusion(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        reaction_times: &[f32],
        choices: &[bool], // true = upper boundary, false = lower
    ) -> Result<DriftDiffusionParams> {
        self.core
            .verify_and_audit(
                token,
                "psychometric",
                "read",
                None,
                Some(subject_id),
                Some(&format!("ddm_fit:{}", subject_id)),
                AuditOutcome::Success,
            )
            .await?;

        let rts: Vec<f64> = reaction_times.iter().map(|r| *r as f64).collect();
        let est = ddm::fit_ddm(&rts, choices);
        Ok(DriftDiffusionParams {
            drift_rate: est.drift_rate as f32,
            boundary_separation: est.boundary_separation as f32,
            non_decision_time: est.non_decision_time as f32,
            starting_point_bias: 0.5,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_drift_diffusion_params_struct() {
        let params = DriftDiffusionParams {
            drift_rate: 0.1,
            boundary_separation: 1.0,
            non_decision_time: 0.3,
            starting_point_bias: 0.5,
        };
        assert_eq!(params.drift_rate, 0.1);
    }

    #[test]
    fn test_ez_diffusion_known_shape() {
        // High-accuracy, low-variance RTs => large drift, small boundary.
        let est = ddm::ez_diffusion(0.6, 0.01, 0.9);
        assert!(est.drift_rate > 0.0, "drift should be positive for pc>0.5");
        assert!(est.non_decision_time < 0.6, "ter should be < mean RT");
        assert!(est.boundary_separation.is_finite());
    }

    #[test]
    fn test_decoding_perfect_fit() {
        // y = 2 x0 + 3 x1 exactly => R2 == 1.
        let x =
            Array2::from_shape_vec((4, 2), vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0]).unwrap();
        let y = Array1::from_vec(vec![0.0, 2.0, 3.0, 5.0]);
        let dec = decoding::fit_ridge(&x, &y, 0.0);
        let r2 = decoding::r_squared(&dec, &x, &y);
        assert!((r2 - 1.0).abs() < 1e-9, "perfect linear fit should give R2=1, got {r2}");
    }

    #[test]
    fn test_deeplabcut_parse() {
        let csv = "\
scorer,scorer,scorer
bodyparts,nose,nose,nose,paw,paw,paw
coords,x,y,likelihood,x,y,likelihood
0,10.0,20.0,0.99,1.0,2.0,0.95
1,11.0,21.0,0.98,1.1,2.1,0.94
";
        let table = deeplabcut::parse_deeplabcut_str(csv).unwrap();
        assert_eq!(table.bodyparts, vec!["nose".to_string(), "paw".to_string()]);
        assert_eq!(table.rows.len(), 4); // 2 frames * 2 bodyparts
        let r0 = &table.rows[0];
        assert_eq!(r0.frame, 0);
        assert_eq!(r0.bodypart, "nose");
        assert!((r0.x - 10.0).abs() < 1e-3);
    }
}
