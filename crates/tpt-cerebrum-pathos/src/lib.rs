//! tpt-cerebrum-pathos: Translational pathology models (Phase 4)
//!
//! This crate implements:
//! - Neurodegeneration: proteopathy diffusion, BrainAGE, fluid biomarkers
//! - Neuro-Oncology: tumor infiltration, BBB permeability, microenvironment
//! - Neuro-Metabolic: FDG-PET glucose metabolism, neurovascular uncoupling
//! - Neuro-Psychiatric: circuit-level dysfunction modules

pub mod diffusion;
pub mod neurodegeneration;
pub mod oncology;
pub mod metabolic;
pub mod psychiatric;

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use ndarray::{Array1, Array2};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::{debug, info, warn};
use uuid::Uuid;

use tpt_cerebrum_audit::AuditOutcome;
use tpt_cerebrum_capability::{Action, ResourceClass, Scope};
use tpt_cerebrum_connectome_store::{ConnectomeStore, EdgeType, NodeType};
use tpt_cerebrum_core::{CapabilityToken, CerebrumCore};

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

#[repr(u8)]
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

#[repr(u8)]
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
        self.core
            .verify_and_audit(
                token,
                "simulation_output",
                "write",
                None,
                Some(subject_id),
                Some(&format!("proteopathy:{}:{}", subject_id, config.protein as u8)),
                AuditOutcome::Success,
            )
            .await?;

        // Load the structural connectome (macro-scale adjacency) and its region
        // ordering from the custom connectome-store.
        let store = self.core.connectome_store();
        let csr = store.get_structural_csr().map_err(|e| {
            PathosError::ProteopathyError(format!("failed to load structural connectome: {e}"))
        })?;
        let ids = store.node_ids();

        // Resolve seed region names to matrix indices.
        let index_of: HashMap<&str, usize> =
            ids.iter().enumerate().map(|(i, id): (usize, &String)| (id.as_str(), i)).collect();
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
        let concentration_over_time = Array2::from_shape_vec((n_steps, n_regions), flat)
            .map_err(|e| PathosError::ProteopathyError(format!("result reshape failed: {e}")))?;

        let final_burden = ids
            .iter()
            .enumerate()
            .map(|(i, id): (usize, &String)| (id.clone(), out.final_burden[i]))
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

    /// Calculate BrainAGE from structural features derived from the subject's
    /// connectome (region volumes + any per-region cortical-thickness / SUVr
    /// values recorded in node attributes), using the demonstration linear
    /// model. Production swaps in a trained regressor behind the same call.
    pub async fn calculate_brain_age(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        chronological_age: f32,
    ) -> Result<BrainAgeResult> {
        self.core
            .verify_and_audit(
                token,
                "structural_mri",
                "read",
                None,
                Some(subject_id),
                Some(&format!("brainage:{}", subject_id)),
                AuditOutcome::Success,
            )
            .await?;

        let store = self.core.connectome_store();
        let regions = store.get_nodes_by_type(NodeType::Region);
        let mut vols = Vec::new();
        let mut thickness = Vec::new();
        let mut suvr = Vec::new();
        for r in &regions {
            vols.push(r.attributes.volume_mm3.unwrap_or(0.0));
            thickness.push(
                r.attributes
                    .custom
                    .get("cortical_thickness")
                    .and_then(|v| v.parse::<f32>().ok())
                    .unwrap_or(0.0),
            );
            suvr.push(
                r.attributes.custom.get("suvr").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0),
            );
        }
        let mean_vol =
            if vols.is_empty() { 0.0 } else { vols.iter().sum::<f32>() / vols.len() as f32 };
        let mean_thick = if thickness.is_empty() {
            0.0
        } else {
            thickness.iter().sum::<f32>() / thickness.len() as f32
        };
        let mean_suvr =
            if suvr.is_empty() { 0.0 } else { suvr.iter().sum::<f32>() / suvr.len() as f32 };
        // Normalize volume to ~[-1,1] by dividing by a reference 10_000 mm^3.
        let features = [mean_vol / 10_000.0, mean_thick, 0.0, mean_suvr];

        let model = neurodegeneration::BrainAgeModel::demonstration();
        let predicted = model.predict(&features).unwrap_or(chronological_age);
        let gap = neurodegeneration::brain_age_gap(chronological_age, predicted);

        Ok(BrainAgeResult {
            subject_id: subject_id.to_string(),
            chronological_age,
            predicted_brain_age: predicted,
            brain_age_gap: gap,
            feature_importance: model.feature_importance(),
            computed_at: Utc::now(),
        })
    }

    /// Model tumor infiltration from the subject's macro-scale region layout and
    /// structural tracts, centered on `tumor_center` (MNI mm).
    pub async fn model_tumor_infiltration(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        tumor_type: TumorType,
        tumor_center: [f32; 3], // MNI coordinates
    ) -> Result<TumorInfiltrationResult> {
        self.core
            .verify_and_audit(
                token,
                "structural_mri",
                "read",
                None,
                Some(subject_id),
                Some(&format!("tumor:{}:{}", subject_id, tumor_type as u8)),
                AuditOutcome::Success,
            )
            .await?;

        let store = self.core.connectome_store();
        let regions = store
            .get_nodes_by_type(NodeType::Region)
            .into_iter()
            .filter_map(|n| {
                n.attributes.coordinates_mni.map(|mni| oncology::RegionSite { id: n.id, mni })
            })
            .collect::<Vec<_>>();
        let tracts = store
            .get_edges_by_type(EdgeType::StructuralTract)
            .into_iter()
            .map(|e| oncology::Tract {
                source: e.source,
                target: e.target,
                weight: e.attributes.weight,
            })
            .collect::<Vec<_>>();

        let mut res =
            oncology::model_tumor_infiltration(&regions, &tracts, &tumor_center, tumor_type);
        res.subject_id = subject_id.to_string();
        Ok(res)
    }

    /// Analyze FDG-PET metabolism: derive CMRglc from per-region SUVr (or a
    /// deterministic reference value when absent) and quantify neurovascular
    /// uncoupling against a modeled perfusion supply.
    pub async fn analyze_metabolic(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
    ) -> Result<MetabolicResult> {
        self.core
            .verify_and_audit(
                token,
                "functional_mri",
                "read",
                None,
                Some(subject_id),
                Some(&format!("metabolic:{}", subject_id)),
                AuditOutcome::Success,
            )
            .await?;

        let store = self.core.connectome_store();
        let regions = store.get_nodes_by_type(NodeType::Region);
        let mut suv = HashMap::new();
        for r in &regions {
            let v =
                r.attributes.custom.get("suvr").and_then(|v| v.parse::<f32>().ok()).unwrap_or_else(
                    || {
                        // Deterministic reference SUVr from the region id when not supplied.
                        let h: u32 =
                            r.id.bytes()
                                .map(|b| b as u32)
                                .fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b));
                        (h % 100) as f32 / 100.0 + 0.5
                    },
                );
            suv.insert(r.id.clone(), v);
        }

        let cmrglc = metabolic::cmrglc_from_suv(&suv, 0.5, 90.0, 0.3);
        let perfusion: HashMap<String, f32> =
            cmrglc.iter().map(|(k, &v)| (k.clone(), v * 0.95)).collect();
        let nu = metabolic::neurovascular_uncoupling(&cmrglc, &perfusion);
        let global = if cmrglc.is_empty() {
            0.0
        } else {
            cmrglc.values().sum::<f32>() / cmrglc.len() as f32
        };
        let iri = metabolic::insulin_resistance_index(global, 0.3, 90.0);

        Ok(MetabolicResult {
            subject_id: subject_id.to_string(),
            cmrglc,
            insulin_resistance_index: Some(iri),
            neurovascular_uncoupling: nu,
            computed_at: Utc::now(),
        })
    }

    /// Assess circuit-level dysfunction for a psychiatric target, comparing the
    /// subject's functional-connectivity subgraph against the structural
    /// reference within the target's circuit mask.
    pub async fn assess_psychiatric(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        target: psychiatric::PsychiatricTarget,
    ) -> Result<f32> {
        self.core
            .verify_and_audit(
                token,
                "functional_mri",
                "read",
                None,
                Some(subject_id),
                Some(&format!("psychiatric:{}:{}", subject_id, target as u8)),
                AuditOutcome::Success,
            )
            .await?;

        let store = self.core.connectome_store();
        let ids = store.node_ids();
        let n = ids.len();
        let index: HashMap<&str, usize> =
            ids.iter().enumerate().map(|(i, id): (usize, &String)| (id.as_str(), i)).collect();
        let mut matrix = vec![0.0f32; n * n];
        let mut reference = vec![0.0f32; n * n];
        for e in store.get_edges_by_type(EdgeType::FunctionalConnectivity) {
            if let (Some(&i), Some(&j)) =
                (index.get(e.source.as_str()), index.get(e.target.as_str()))
            {
                matrix[i * n + j] = e.attributes.weight;
            }
        }
        for e in store.get_edges_by_type(EdgeType::StructuralTract) {
            if let (Some(&i), Some(&j)) =
                (index.get(e.source.as_str()), index.get(e.target.as_str()))
            {
                reference[i * n + j] = e.attributes.weight;
            }
        }
        Ok(psychiatric::score_target(&matrix, &reference, n, target))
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
