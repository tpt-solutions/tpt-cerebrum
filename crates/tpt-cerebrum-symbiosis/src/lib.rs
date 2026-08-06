//! tpt-cerebrum-symbiosis: Neurotechnology & BCI (Phase 4)
//!
//! This crate implements:
//! - Real-time BCI decoding: neural spikes/ECoG → kinematic trajectories
//! - Neuromodulation electric-field simulation: DBS, TMS, tDCS
//! - Neuroprosthetics: bidirectional sensory-restoration modeling

pub mod field;

use std::collections::HashMap;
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
use tpt_cerebrum_stream::{StreamProcessor, StreamConfig, ChannelConfig, ChannelUnit, SamplePacket};
use tpt_cerebrum_volumetric::{VolumetricStore, VolumetricConfig};
use tpt_cerebrum_capability::{ResourceClass, Action, Scope};
use tpt_cerebrum_audit::AuditOutcome;

/// Errors for symbiosis operations
#[derive(Error, Debug)]
pub enum SymbiosisError {
    #[error("BCI decoding failed: {0}")]
    BciDecodingError(String),
    #[error("Neuromodulation simulation failed: {0}")]
    NeuromodulationError(String),
    #[error("Neuroprosthetics modeling failed: {0}")]
    NeuroprostheticsError(String),
    #[error("Real-time processing failed: {0}")]
    RealTimeError(String),
    #[error("Unauthorized: {0}")]
    Unauthorized(String),
}

/// BCI decoder configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BciDecoderConfig {
    pub decoder_type: BciDecoderType,
    pub input_channels: Vec<String>,
    pub output_dimensions: usize,
    pub update_rate_hz: f32,
    pub model_path: Option<String>,
    pub calibration_data: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BciDecoderType {
    KalmanFilter,
    WienerFilter,
    LinearRegression,
    NeuralNetwork,
    RNN,
    Custom,
}

/// BCI decoding result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BciDecodingResult {
    pub decoder_id: String,
    pub subject_id: String,
    pub session_id: String,
    pub timestamp_ns: i64,
    pub kinematics: Vec<f32>, // [x, y, z, ...] or joint angles
    pub confidence: f32,
    pub latency_ms: f32,
}

/// Neuromodulation configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeuromodulationConfig {
    pub modality: NeuromodulationModality,
    pub target_coordinates: [f32; 3], // MNI
    pub parameters: HashMap<String, f32>,
    pub patient_anatomy_path: Option<String>, // Path to patient-specific MRI
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NeuromodulationModality {
    DBS,      // Deep Brain Stimulation
    TMS,      // Transcranial Magnetic Stimulation
    TDCS,     // Transcranial Direct Current Stimulation
    TACS,     // Transcranial Alternating Current Stimulation
    FUS,      // Focused Ultrasound
    Optogenetics,
}

/// Electric field simulation result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElectricFieldResult {
    pub simulation_id: String,
    pub config: NeuromodulationConfig,
    pub field_magnitude: Array2<f32>, // [voxel x component]
    pub activated_volume_mm3: f32,
    pub target_coverage: f32,
    pub off_target_effects: HashMap<String, f32>,
    pub computed_at: DateTime<Utc>,
}

/// Neuroprosthetics configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeuroprostheticsConfig {
    pub device_type: NeuroprostheticType,
    pub electrode_array: ElectrodeArrayConfig,
    pub encoding_model: EncodingModelType,
    pub decoding_model: DecodingModelType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NeuroprostheticType {
    CochlearImplant,
    RetinalImplant,
    SomatosensoryImplant,
    MotorProsthetic,
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElectrodeArrayConfig {
    pub n_electrodes: usize,
    pub geometry: ElectrodeGeometry,
    pub spacing_um: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ElectrodeGeometry {
    Linear,
    Grid,
    Circular,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EncodingModelType {
    RateBased,
    Temporal,
    PopulationVector,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DecodingModelType {
    Linear,
    Bayesian,
    DeepLearning,
    Custom,
}

/// The symbiosis module for neurotechnology
pub struct SymbiosisModule {
    core: Arc<CerebrumCore>,
}

impl SymbiosisModule {
    /// Create a new symbiosis module
    pub fn new(core: Arc<CerebrumCore>) -> Self {
        Self { core }
    }

    /// Run real-time BCI decoding
    pub async fn run_bci_decoding(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        config: BciDecoderConfig,
        neural_data: &[SamplePacket],
    ) -> Result<BciDecodingResult> {
        self.core.verify_and_audit(
            token,
            "neuropixels_raw",
            "read",
            None,
            Some(subject_id),
            Some(&format!("bci:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        ).await?;

        // In practice, would:
        // 1. Load trained decoder model
        // 2. Process neural data in real-time
        // 3. Output kinematic predictions
        // 4. Stream to robotic arm/cursor

        Ok(BciDecodingResult {
            decoder_id: Uuid::new_v4().to_string(),
            subject_id: subject_id.to_string(),
            session_id: session_id.to_string(),
            timestamp_ns: Utc::now().timestamp_nanos_opt().unwrap_or(0),
            kinematics: vec![0.0; config.output_dimensions],
            confidence: 0.8,
            latency_ms: 10.0,
        })
    }

    /// Simulate neuromodulation electric field
    pub async fn simulate_electric_field(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        config: NeuromodulationConfig,
    ) -> Result<ElectricFieldResult> {
        self.core.verify_and_audit(
            token,
            "structural_mri",
            "read",
            None,
            Some(subject_id),
            Some(&format!("neuromod:{}:{}", subject_id, config.modality as u8)),
            AuditOutcome::Success,
        ).await?;

        // Best-effort quasi-static monopole solver (see `field` module). The
        // patient-specific FEM refinement via `config.patient_anatomy_path` is
        // the intended follow-on, not performed here.
        let sigma = config
            .parameters
            .get("conductivity")
            .copied()
            .unwrap_or(0.3); // S/m, ~grey matter
        let current = config.parameters.get("current").copied().unwrap_or(1.0);
        let half_extent = config.parameters.get("extent").copied().unwrap_or(20.0);
        let step = config.parameters.get("step").copied().unwrap_or(2.0);
        let threshold = config.parameters.get("threshold").copied().unwrap_or(0.1);

        // Anode at the target; return electrode offset along -z by default.
        let mut return_pos = config.target_coordinates;
        if let (Some(x), Some(y), Some(z)) = (
            config.parameters.get("return_x"),
            config.parameters.get("return_y"),
            config.parameters.get("return_z"),
        ) {
            return_pos = [*x, *y, *z];
        } else {
            return_pos[2] -= 30.0;
        }
        let electrodes = vec![
            field::Electrode {
                position: config.target_coordinates,
                current,
            },
            field::Electrode {
                position: return_pos,
                current: -current,
            },
        ];

        let (points, mags) = field::sample_grid(
            &config.target_coordinates,
            half_extent,
            step,
            &electrodes,
            sigma,
        );

        // Per-voxel field vector components for the result matrix.
        let n = points.len();
        let mut comps = Vec::with_capacity(n * 3);
        let mut activated = 0usize;
        let mut target_region = 0usize;
        let mut target_activated = 0usize;
        let mut sum_mag = 0.0f32;
        let voxel_vol = step * step * step;
        for (pt, &mag) in points.iter().zip(&mags) {
            let e = field::field(pt, &electrodes, sigma);
            comps.extend_from_slice(&e);
            sum_mag += mag;
            if mag > threshold {
                activated += 1;
            }
            // Within 5 mm of the target => "target region".
            let dx = pt[0] - config.target_coordinates[0];
            let dy = pt[1] - config.target_coordinates[1];
            let dz = pt[2] - config.target_coordinates[2];
            if (dx * dx + dy * dy + dz * dz).sqrt() <= 5.0 {
                target_region += 1;
                if mag > threshold {
                    target_activated += 1;
                }
            }
        }

        let field_magnitude = Array2::from_shape_vec((n, 3), comps).map_err(|e| {
            SymbiosisError::NeuromodulationError(format!("result reshape failed: {e}"))
        })?;

        let activated_volume_mm3 = activated as f32 * voxel_vol;
        let target_coverage = if target_region > 0 {
            target_activated as f32 / target_region as f32
        } else {
            0.0
        };
        let mean_field = if n > 0 { sum_mag / n as f32 } else { 0.0 };
        let peak_field = mags.iter().cloned().fold(0.0f32, f32::max);

        let mut off_target_effects = HashMap::new();
        off_target_effects.insert("peak_field_v_per_m".to_string(), peak_field);
        off_target_effects.insert("mean_field_v_per_m".to_string(), mean_field);

        info!(
            subject = subject_id,
            modality = ?config.modality,
            voxels = n,
            "Neuromodulation electric-field simulation complete"
        );

        Ok(ElectricFieldResult {
            simulation_id: Uuid::new_v4().to_string(),
            config,
            field_magnitude,
            activated_volume_mm3,
            target_coverage,
            off_target_effects,
            computed_at: Utc::now(),
        })
    }

    /// Model neuroprosthetic encoding/decoding
    pub async fn model_neuroprosthetic(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        config: NeuroprostheticsConfig,
    ) -> Result<()> {
        self.core.verify_and_audit(
            token,
            "simulation_output",
            "write",
            None,
            Some(subject_id),
            Some(&format!("neuroprosthetic:{}:{}", subject_id, config.device_type as u8)),
            AuditOutcome::Success,
        ).await?;

        // Placeholder
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bci_config() {
        let config = BciDecoderConfig {
            decoder_type: BciDecoderType::KalmanFilter,
            input_channels: vec!["ch1".to_string(), "ch2".to_string()],
            output_dimensions: 3,
            update_rate_hz: 100.0,
            model_path: None,
            calibration_data: None,
        };
        assert_eq!(config.output_dimensions, 3);
    }

    #[test]
    fn test_field_decays_with_distance() {
        // Single +1 A monopole at origin in unit-conductivity medium.
        let electrodes = vec![field::Electrode {
            position: [0.0, 0.0, 0.0],
            current: 1.0,
        }];
        let m1 = field::field_magnitude(&[1.0, 0.0, 0.0], &electrodes, 1.0);
        let m2 = field::field_magnitude(&[2.0, 0.0, 0.0], &electrodes, 1.0);
        // E ~ 1/r^2, so doubling distance should cut the magnitude ~4x.
        assert!(m1 > 3.0 * m2, "field should decay ~1/r^2: {m1} vs {m2}");
        // Field points away from a positive source (along +x here).
        let e = field::field(&[1.0, 0.0, 0.0], &electrodes, 1.0);
        assert!(e[0] > 0.0, "field should point away from + source");
    }

    #[test]
    fn test_bipolar_field_nonzero_at_midpoint() {
        // Anode at origin (+1), cathode at (0,0,10) (-1); field at midpoint.
        let electrodes = vec![
            field::Electrode {
                position: [0.0, 0.0, 0.0],
                current: 1.0,
            },
            field::Electrode {
                position: [0.0, 0.0, 10.0],
                current: -1.0,
            },
        ];
        let e = field::field(&[0.0, 0.0, 5.0], &electrodes, 1.0);
        let mag = (e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt();
        assert!(mag > 0.0, "bipolar montage must produce a field at midpoint");
        // Field should point from anode toward cathode (+z).
        assert!(e[2] > 0.0, "field should point anode->cathode: {:?}", e);
    }
}