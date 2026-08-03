//! tpt-cerebrum-praxis: Behavioral tracking & psychometrics (Phase 3)
//!
//! This crate implements:
//! - Behavioral tracking ingestion (DeepLabCut, eye-tracking, motion capture)
//! - Psychometrics/cognitive-testing longitudinal tracking
//! - Drift-diffusion decision-making models
//! - Neural decoding pipelines

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use ndarray::{Array1, Array2};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::{debug, info, warn};
use uuid::Uuid;

use tpt_cerebrum_core::{CerebrumCore, CapabilityToken};
use tpt_cerebrum_tsdb::{TimeSeriesDb, ChannelMetadata, ChannelType};
use tpt_cerebrum_capability::{ResourceClass, Action, Scope};
use tpt_cerebrum_audit::AuditOutcome;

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
    pub recorded_at: DateTime<Utc>,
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
    pub administered_at: DateTime<Utc>,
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
    pub computed_at: DateTime<Utc>,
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
    pub async fn ingest_behavioral(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        data: BehavioralData,
    ) -> Result<()> {
        self.core.verify_and_audit(
            token,
            "behavioral_tracking",
            "write",
            None,
            Some(subject_id),
            Some(&format!("behavioral:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        ).await?;

        // Store in TSDB as time-series
        let tsdb = self.core.tsdb();
        let mut write_session = tsdb.start_write(subject_id.to_string(), session_id.to_string())?;

        for (i, feature) in data.feature_names.iter().enumerate() {
            let channel_id = format!("behavioral_{}", feature);
            let timestamps_ns: Vec<i64> = data.timestamps.iter()
                .map(|t| (t * 1e9) as i64)
                .collect();
            let values: Vec<f32> = data.data.column(i).to_vec();
            write_session.write(&channel_id, &timestamps_ns, &values)?;
        }

        write_session.commit()?;
        Ok(())
    }

    /// Record psychometric test result
    pub async fn record_psychometric(
        &self,
        token: &CapabilityToken,
        result: PsychometricResult,
    ) -> Result<()> {
        self.core.verify_and_audit(
            token,
            "psychometric",
            "write",
            None,
            Some(&result.subject_id),
            Some(&format!("psychometric:{}:{}", result.subject_id, result.session_id)),
            AuditOutcome::Success,
        ).await?;

        // Store in relational DB via core
        // Placeholder
        Ok(())
    }

    /// Run neural decoding
    pub async fn run_decoding(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        neural_channel_ids: &[String],
        behavioral_channel_ids: &[String],
        decoder_type: DecoderType,
    ) -> Result<DecodingResult> {
        self.core.verify_and_audit(
            token,
            "simulation_output",
            "read",
            None,
            Some(subject_id),
            Some(&format!("decoding:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        ).await?;

        // Placeholder - would:
        // 1. Query neural data from TSDB
        // 2. Query behavioral data from TSDB
        // 3. Time-lock and align
        // 4. Train/fit decoder
        // 5. Return predictions

        Ok(DecodingResult {
            decoder_id: Uuid::new_v4().to_string(),
            subject_id: subject_id.to_string(),
            session_id: session_id.to_string(),
            decoded_variable: "kinematics".to_string(),
            predictions: vec![],
            ground_truth: None,
            accuracy: None,
            model_type: decoder_type,
            computed_at: Utc::now(),
        })
    }

    /// Fit drift-diffusion model to reaction time data
    pub async fn fit_drift_diffusion(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        reaction_times: &[f32],
        choices: &[bool], // true = upper boundary, false = lower
    ) -> Result<DriftDiffusionParams> {
        self.core.verify_and_audit(
            token,
            "psychometric",
            "read",
            None,
            Some(subject_id),
            Some(&format!("ddm_fit:{}", subject_id)),
            AuditOutcome::Success,
        ).await?;

        // Placeholder - would use HDDM or similar
        Ok(DriftDiffusionParams {
            drift_rate: 0.1,
            boundary_separation: 1.0,
            non_decision_time: 0.3,
            starting_point_bias: 0.5,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_drift_diffusion_params() {
        let params = DriftDiffusionParams {
            drift_rate: 0.1,
            boundary_separation: 1.0,
            non_decision_time: 0.3,
            starting_point_bias: 0.5,
        };
        assert_eq!(params.drift_rate, 0.1);
    }
}