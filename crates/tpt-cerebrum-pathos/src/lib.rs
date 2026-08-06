//! tpt-cerebrum-pathos: Translational pathology models (Phase 4)
//!
//! This crate implements:
//! - Neurodegeneration: proteopathy diffusion, BrainAGE, fluid biomarkers
//! - Neuro-Oncology: tumor infiltration, BBB permeability, microenvironment
//! - Neuro-Metabolic: FDG-PET glucose metabolism, neurovascular uncoupling
//! - Neuro-Psychiatric: circuit-level dysfunction modules

pub mod diffusion;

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
use tpt_cerebrum_connectome_store::{ConnectomeStore, NodeType};
use tpt_cerebrum_capability::{ResourceClass, Action, Scope};
use tpt_cerebrum_audit::AuditOutcome;

/// Errors for pathos operations
#[derive(Error, Debug)]
pub enum PathosError {
    #[error("Proteopathy diffusion failed: {0}")]
    ProteopathyError(String),
    #[error("Tumor modeling failed: {0}")]
    TumorError(String),
    #[error("Metabolic modeling failed: {0}")]
    MetabolicError(String),
    #[error("Psychiatric modeling failed: {0}")]
    PsychiatricError(String),
    #[error("Unauthorized: {0}")]
    Unauthorized(String),
}

/// Proteopathy diffusion configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProteopathyConfig {
    pub protein: ProteopathyProtein,
    pub seed_regions: Vec<String>,
    pub time_steps: usize,
    pub diffusion_rate: f32,
    pub clearance_rate: f32,
    pub connectivity_weight: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProteopathyProtein {
    Tau,
    AmyloidBeta,
    AlphaSynuclein,
    TDP43,
}

/// Proteopathy diffusion result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProteopathyResult {
    pub simulation_id: String,
    pub subject_id: String,
    pub config: ProteopathyConfig,
    pub concentration_over_time: Array2<f32>, // [time x region]
    pub final_burden: HashMap<String, f32>,
    pub computed_at: DateTime<Utc>,
}

/// BrainAGE result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrainAgeResult {
    pub subject_id: String,
    pub chronological_age: f32,
    pub predicted_brain_age: f32,
    pub brain_age_gap: f32,
    pub feature_importance: HashMap<String, f32>,
    pub computed_at: DateTime<Utc>,
}

/// Tumor infiltration result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TumorInfiltrationResult {
    pub subject_id: String,
    pub tumor_type: TumorType,
    pub infiltration_map: HashMap<String, f32>, // region -> infiltration probability
    pub wm_disruption: HashMap<String, f32>,    // tract -> disruption score
    pub bbb_permeability: HashMap<String, f32>, // region -> permeability
    pub computed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TumorType {
    Glioblastoma,
    LowGradeGlioma,
    Metastasis,
    Meningioma,
    Custom,
}

/// FDG-PET metabolic result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetabolicResult {
    pub subject_id: String,
    pub cmrglc: HashMap<String, f32>, // region -> cerebral metabolic rate of glucose
    pub insulin_resistance_index: Option<f32>,
    pub neurovascular_uncoupling: HashMap<String, f32>,
    pub computed_at: DateTime<Utc>,
}

/// The pathos module for translational pathology
pub struct PathosModule {
    core: Arc<CerebrumCore>,
}

impl PathosModule {
    /// Create a new pathos module
    pub fn new(core: Arc<CerebrumCore>) -> Self {
        Self { core }
    }

    /// Run proteopathy diffusion simulation
    pub async fn run_proteopathy_diffusion(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        config: ProteopathyConfig,
    ) -> Result<ProteopathyResult> {
        self.core.verify_and_audit(
            token,
            "simulation_output",
            "write",
            None,
            Some(subject_id),
            Some(&format!("proteopathy:{}:{}", subject_id, config.protein as u8)),
            AuditOutcome::Success,
        ).await?;

        // Load the structural connectome (macro-scale adjacency) and its region
        // ordering from the custom connectome-store.
        let store = self.core.connectome_store();
        let csr = store.get_structural_csr().map_err(|e| {
            PathosError::ProteopathyError(format!("failed to load structural connectome: {e}"))
        })?;
        let ids = store.region_node_ids();

        // Resolve seed region names to matrix indices.
        let index_of: HashMap<&str, usize> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| (id.as_str(), i))
            .collect();
        let mut seed_indices = Vec::new();
        for seed in &config.seed_regions {
            match index_of.get(seed.as_str()) {
                Some(&i) => seed_indices.push(i),
                None => {
                    return Err(PathosError::ProteopathyError(format!(
                        "seed region '{}' not found in connectome ({} regions)",
                        seed,
                        ids.len()
                    ))
                    .into())
                }
            }
        }

        let dcfg = diffusion::DiffusionConfig {
            time_steps: config.time_steps,
            dt: 1.0,
            diffusion_rate: config.diffusion_rate,
            clearance_rate: config.clearance_rate,
            connectivity_weight: config.connectivity_weight,
            seed_indices,
        };
        let out = diffusion::graph_diffusion(&csr, &dcfg);

        let n_steps = out.history.len();
        let n_regions = out.final_burden.len();
        let mut flat = Vec::with_capacity(n_steps * n_regions);
        for step in &out.history {
            flat.extend_from_slice(step);
        }
        let concentration_over_time =
            Array2::from_shape_vec((n_steps, n_regions), flat).map_err(|e| {
                PathosError::ProteopathyError(format!("result reshape failed: {e}"))
            })?;

        let final_burden = ids
            .iter()
            .enumerate()
            .map(|(i, id)| (id.clone(), out.final_burden[i]))
            .collect();

        info!(
            subject = subject_id,
            protein = ?config.protein,
            regions = n_regions,
            "Proteopathy diffusion complete"
        );

        Ok(ProteopathyResult {
            simulation_id: Uuid::new_v4().to_string(),
            subject_id: subject_id.to_string(),
            config,
            concentration_over_time,
            final_burden,
            computed_at: Utc::now(),
        })
    }

    /// Calculate BrainAGE
    pub async fn calculate_brain_age(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        chronological_age: f32,
    ) -> Result<BrainAgeResult> {
        self.core.verify_and_audit(
            token,
            "structural_mri",
            "read",
            None,
            Some(subject_id),
            Some(&format!("brainage:{}", subject_id)),
            AuditOutcome::Success,
        ).await?;

        // Placeholder - would use trained model on structural features
        Ok(BrainAgeResult {
            subject_id: subject_id.to_string(),
            chronological_age,
            predicted_brain_age: chronological_age + 2.0,
            brain_age_gap: 2.0,
            feature_importance: HashMap::new(),
            computed_at: Utc::now(),
        })
    }

    /// Model tumor infiltration
    pub async fn model_tumor_infiltration(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        tumor_type: TumorType,
        tumor_center: [f32; 3], // MNI coordinates
    ) -> Result<TumorInfiltrationResult> {
        self.core.verify_and_audit(
            token,
            "structural_mri",
            "read",
            None,
            Some(subject_id),
            Some(&format!("tumor:{}:{}", subject_id, tumor_type as u8)),
            AuditOutcome::Success,
        ).await?;

        // Placeholder
        Ok(TumorInfiltrationResult {
            subject_id: subject_id.to_string(),
            tumor_type,
            infiltration_map: HashMap::new(),
            wm_disruption: HashMap::new(),
            bbb_permeability: HashMap::new(),
            computed_at: Utc::now(),
        })
    }

    /// Analyze FDG-PET metabolic data
    pub async fn analyze_metabolic(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
    ) -> Result<MetabolicResult> {
        self.core.verify_and_audit(
            token,
            "functional_mri",
            "read",
            None,
            Some(subject_id),
            Some(&format!("metabolic:{}", subject_id)),
            AuditOutcome::Success,
        ).await?;

        // Placeholder
        Ok(MetabolicResult {
            subject_id: subject_id.to_string(),
            cmrglc: HashMap::new(),
            insulin_resistance_index: None,
            neurovascular_uncoupling: HashMap::new(),
            computed_at: Utc::now(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_proteopathy_config() {
        let config = ProteopathyConfig {
            protein: ProteopathyProtein::Tau,
            seed_regions: vec!["entorhinal".to_string()],
            time_steps: 100,
            diffusion_rate: 0.1,
            clearance_rate: 0.01,
            connectivity_weight: 1.0,
        };
        assert_eq!(config.protein, ProteopathyProtein::Tau);
    }

    #[test]
    fn test_graph_diffusion_spreads_from_seed() {
        // 3-node chain: 0 -- 1 -- 2 (symmetric edges).
        let mut trip = sprs::TriMat::new((3, 3));
        trip.add_triplet(0, 1, 1.0);
        trip.add_triplet(1, 0, 1.0);
        trip.add_triplet(1, 2, 1.0);
        trip.add_triplet(2, 1, 1.0);
        let mat: sprs::CsMat<f32> = trip.to_csr();

        let cfg = diffusion::DiffusionConfig {
            time_steps: 300,
            dt: 1.0,
            diffusion_rate: 0.5,
            clearance_rate: 0.01,
            connectivity_weight: 1.0,
            seed_indices: vec![0],
        };
        let out = diffusion::graph_diffusion(&mat, &cfg);

        assert!(diffusion::is_valid(&out), "burden must be finite and non-negative");
        // Seeded source stays pinned at 1.0.
        assert!((out.final_burden[0] - 1.0).abs() < 1e-6);
        // Burden decreases with graph distance: neighbour (1) > two hops (2).
        assert!(
            out.final_burden[1] > out.final_burden[2],
            "burden should decrease with distance: {} vs {}",
            out.final_burden[1],
            out.final_burden[2]
        );
        assert!(out.final_burden[2] > 0.0, "node 2 should receive some pathology");
    }
}