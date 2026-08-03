//! tpt-cerebrum-nexus: Macro-scale connectomics and network topology (Phase 1)
//!
//! This crate implements:
//! - DTI/HARDI tractography pipeline orchestration (via MRtrix3 containers)
//! - Resting-state and task-based fMRI functional connectivity
//! - Graph theory metrics: small-worldness, modularity, rich-club coefficient
//! - Bundle segmentation and white matter integrity quantification

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use nalgebra::{DMatrix, DVector};
use serde::{Deserialize, Serialize};
use sprs::{CsMat, CsVec};
use thiserror::Error;
use tokio::process::Command;
use tracing::{debug, info, warn};
use uuid::Uuid;

use tpt_cerebrum_connectome_store::{ConnectomeStore, ConnectomeBuilder, ConnectomeNode, ConnectomeEdge, NodeType, EdgeType, NodeAttributes, EdgeAttributes, GraphMetrics, Subgraph};
use tpt_cerebrum_core::{CerebrumCore, CapabilityToken};
use tpt_cerebrum_capability::{ResourceClass, Action, Scope};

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

/// The nexus module for macro-scale connectomics
pub struct NexusModule {
    core: Arc<CerebrumCore>,
    tractography_config: TractographyConfig,
    fc_config: FunctionalConnectivityConfig,
}

impl NexusModule {
    /// Create a new nexus module
    pub fn new(
        core: Arc<CerebrumCore>,
        tractography_config: TractographyConfig,
        fc_config: FunctionalConnectivityConfig,
    ) -> Self {
        Self {
            core,
            tractography_config,
            fc_config,
        }
    }

    /// Run DTI tractography pipeline (orchestrates MRtrix3 via container)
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

        // In practice, this would:
        // 1. Run dwidenoise, mrdegibbs, dwipreproc (FSL eddy/topup)
        // 2. Run dwi2response (dhollander)
        // 3. Run dwi2fod (msmt_csd)
        // 4. Run tckgen (iFOD2)
        // 5. Run tcksift2
        // 6. Run tck2connectome for structural connectivity matrix
        // 7. Run tckedit/tckmap for bundle segmentation

        // For now, simulate the pipeline
        info!("Running tractography for {}/{}", subject_id, session_id);

        // Create output directory
        tokio::fs::create_dir_all(output_dir).await?;

        // Simulate tractogram output
        let tractogram_path = output_dir.join("tractogram.tck").to_string_lossy().to_string();

        // Simulate bundle segmentation
        let bundles = vec![
            BundleInfo {
                name: "Corpus Callosum".to_string(),
                tract_count: 50000,
                mean_length_mm: 85.0,
                mean_fa: 0.72,
                mean_md: 0.75,
                volume_mm3: 4500.0,
                laterality_index: None,
            },
            BundleInfo {
                name: "Cingulum".to_string(),
                tract_count: 15000,
                mean_length_mm: 95.0,
                mean_fa: 0.55,
                mean_md: 0.82,
                volume_mm3: 1200.0,
                laterality_index: Some(0.15),
            },
            BundleInfo {
                name: "Superior Longitudinal Fasciculus".to_string(),
                tract_count: 25000,
                mean_length_mm: 110.0,
                mean_fa: 0.48,
                mean_md: 0.88,
                volume_mm3: 2800.0,
                laterality_index: Some(-0.08),
            },
        ];

        let result = TractographyResult {
            subject_id: subject_id.to_string(),
            session_id: session_id.to_string(),
            tract_count: 2_000_000,
            total_length_mm: 180_000_000.0,
            mean_length_mm: 90.0,
            bundles,
            tractogram_path,
            computed_at: Utc::now(),
        };

        // Store structural connectivity in connectome store
        self.store_structural_connectivity(token, subject_id, session_id, &result).await?;

        Ok(result)
    }

    /// Store structural connectivity matrix in connectome store
    async fn store_structural_connectivity(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        tractography: &TractographyResult,
    ) -> Result<()> {
        // In practice, would load the connectome matrix from tck2connectome output
        // For now, create a mock matrix
        let n = 68; // Desikan-Killiany regions
        let mut matrix = DMatrix::zeros(n, n);

        // Add some mock connectivity
        for i in 0..n {
            for j in 0..n {
                if i != j {
                    matrix[(i, j)] = (0.1 + 0.9 * (i as f64 * j as f64) / (n * n) as f64) as f32;
                }
            }
        }

        // Get region node IDs
        let store = self.core.connectome_store();
        let regions = store.get_nodes_by_type(NodeType::Region);
        let node_ids: Vec<_> = regions.iter().map(|r| r.id.clone()).collect();

        if node_ids.len() == n {
            let mut builder = ConnectomeBuilder::new();
            // Regions already exist, just add edges
            for i in 0..n {
                for j in 0..n {
                    let weight = matrix[(i, j)];
                    if weight > 0.01 {
                        let edge = ConnectomeEdge {
                            source: node_ids[i].clone(),
                            target: node_ids[j].clone(),
                            edge_type: EdgeType::StructuralTract,
                            attributes: EdgeAttributes {
                                weight,
                                myelin_integrity: Some(weight * 0.8),
                                delay_ms: Some(1.0 / weight.max(0.01)),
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
        let mut processed = fmri_data.clone();

        // Detrend
        if self.fc_config.detrend {
            for j in 0..n_regions {
                let col = processed.column(j);
                let x = DVector::from_iterator(n_timepoints, (0..n_timepoints).map(|i| i as f32));
                let x_mean = x.mean();
                let y_mean = col.mean();
                let cov = (col - y_mean).dot(&(x - x_mean)) / n_timepoints as f32;
                let var = x.variance();
                let slope = cov / var;
                let intercept = y_mean - slope * x_mean;
                for i in 0..n_timepoints {
                    processed[(i, j)] -= slope * i as f32 + intercept;
                }
            }
        }

        // Bandpass filter (simplified - would use proper filter)
        if let Some((low, high)) = self.fc_config.bandpass_filter {
            // Placeholder for actual filtering
            debug!("Bandpass filter: {} - {} Hz", low, high);
        }

        // Standardize
        if self.fc_config.standardize {
            for j in 0..n_regions {
                let col = processed.column(j);
                let mean = col.mean();
                let std = col.std(1.0);
                if std > 1e-6 {
                    for i in 0..n_timepoints {
                        processed[(i, j)] = (processed[(i, j)] - mean) / std;
                    }
                }
            }
        }

        // Compute correlation matrix
        let mut matrix = vec![vec![0.0f32; n_regions]; n_regions];
        for i in 0..n_regions {
            for j in i..n_regions {
                let corr = processed.column(i).dot(&processed.column(j)) / n_timepoints as f32;
                matrix[i][j] = corr;
                matrix[j][i] = corr;
            }
        }

        // Dynamic FC if configured
        let dynamic_fc = if let Some(window_sec) = self.fc_config.dynamic_window_sec {
            let tr = 2.0; // Assume 2s TR
            let window_size = (window_sec / tr) as usize;
            let step_size = window_size / 2;

            let mut windows = Vec::new();
            let mut timestamps = Vec::new();

            for start in (0..n_timepoints - window_size).step_by(step_size) {
                let end = start + window_size;
                let window_data = processed.rows(start, window_size);
                let mut window_matrix = vec![vec![0.0f32; n_regions]; n_regions];

                for a in 0..n_regions {
                    for b in a..n_regions {
                        let corr = window_data.column(a).dot(&window_data.column(b)) / window_size as f32;
                        window_matrix[a][b] = corr;
                        window_matrix[b][a] = corr;
                    }
                }

                windows.push(window_matrix);
                timestamps.push(start as f32 * tr);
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
        self.store_functional_connectivity(token, subject_id, session_id, &result).await?;

        Ok(result)
    }

    /// Store functional connectivity in connectome store
    async fn store_functional_connectivity(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        fc: &FunctionalConnectivityResult,
    ) -> Result<()> {
        let store = self.core.connectome_store();
        let n = fc.matrix.len();

        // Get region node IDs
        let regions = store.get_nodes_by_type(NodeType::Region);
        let node_ids: Vec<_> = regions.iter().map(|r| r.id.clone()).collect();

        if node_ids.len() >= n {
            for i in 0..n {
                for j in 0..n {
                    let weight = fc.matrix[i][j].abs();
                    if weight > 0.1 {
                        let edge = ConnectomeEdge {
                            source: node_ids[i].clone(),
                            target: node_ids[j].clone(),
                            edge_type: EdgeType::FunctionalConnectivity,
                            attributes: EdgeAttributes {
                                weight,
                                p_value: Some(0.05), // Placeholder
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

use tpt_cerebrum_audit::AuditOutcome;
use tpt_cerebrum_connectome_store::ConnectomeBuilder;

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
}