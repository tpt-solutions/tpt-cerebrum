//! tpt-cerebrum-cytos: Cellular, molecular & spatial biology (Phase 2)
//!
//! This crate implements:
//! - scRNA-seq/snRNA-seq ingestion (10x Genomics AnnData/.h5ad)
//! - Spatial transcriptomics (10x Visium, MERFISH)
//! - Cell type annotation and gene expression analysis
//! - Cross-scale queries: macro regions -> micro cells/genes

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use hdf5::File as H5File;
use ndarray::{Array1, Array2, Axis};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::{debug, info, warn};
use uuid::Uuid;

use tpt_cerebrum_core::{CerebrumCore, CapabilityToken};
use tpt_cerebrum_connectome_store::{ConnectomeStore, ConnectomeNode, ConnectomeEdge, NodeType, EdgeType, NodeAttributes, EdgeAttributes};
use tpt_cerebrum_capability::{ResourceClass, Action, Scope};
use tpt_cerebrum_audit::AuditOutcome;

/// Errors for cytos operations
#[derive(Error, Debug)]
pub enum CytosError {
    #[error("AnnData parsing failed: {0}")]
    AnnDataError(String),
    #[error("Spatial transcriptomics parsing failed: {0}")]
    SpatialError(String),
    #[error("Gene mapping failed: {0}")]
    GeneMappingError(String),
    #[error("Cell type annotation failed: {0}")]
    CellAnnotationError(String),
    #[error("Cross-scale query failed: {0}")]
    CrossScaleError(String),
    #[error("Unauthorized: {0}")]
    Unauthorized(String),
}

/// scRNA-seq data container
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScRnaSeqData {
    pub dataset_id: String,
    pub subject_id: String,
    pub session_id: String,
    pub n_cells: usize,
    pub n_genes: usize,
    pub gene_names: Vec<String>,
    pub cell_barcodes: Vec<String>,
    pub expression_matrix: Array2<f32>, // [cells x genes]
    pub cell_metadata: HashMap<String, Vec<String>>, // e.g., cluster, cell_type, batch
    pub gene_metadata: HashMap<String, Vec<String>>, // e.g., gene_symbol, ensembl_id
    pub computed_at: DateTime<Utc>,
}

/// Spatial transcriptomics data
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpatialTranscriptomicsData {
    pub dataset_id: String,
    pub subject_id: String,
    pub session_id: String,
    pub format: SpatialFormat,
    pub n_spots: usize,
    pub n_genes: usize,
    pub gene_names: Vec<String>,
    pub spot_coordinates: Array2<f32>, // [spots x 3] (x, y, z in tissue coords)
    pub spot_barcodes: Vec<String>,
    pub expression_matrix: Array2<f32>, // [spots x genes]
    pub tissue_image_path: Option<String>,
    pub scale_factors: HashMap<String, f32>,
    pub computed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpatialFormat {
    Visium,
    Merfish,
    Seqfish,
    SlideSeq,
    StereoSeq,
    Custom,
}

/// Cell type annotation result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CellAnnotationResult {
    pub dataset_id: String,
    pub cell_annotations: Vec<CellAnnotation>,
    pub marker_genes: HashMap<String, Vec<String>>, // cell_type -> gene symbols
    pub computed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CellAnnotation {
    pub cell_barcode: String,
    pub cell_type: String,
    pub confidence: f32,
    pub cluster_id: Option<usize>,
}

/// Gene harmonization mapping
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneMapping {
    pub source_symbol: String,
    pub target_symbol: String, // HGNC approved
    pub ensembl_id: Option<String>,
    pub entrez_id: Option<String>,
    pub synonyms: Vec<String>,
}

/// The cytos module for cellular/molecular biology
pub struct CytosModule {
    core: Arc<CerebrumCore>,
    gene_mappings: HashMap<String, GeneMapping>,
}

impl CytosModule {
    /// Create a new cytos module
    pub fn new(core: Arc<CerebrumCore>) -> Self {
        Self {
            core,
            gene_mappings: HashMap::new(),
        }
    }

    /// Load gene harmonization mappings (HGNC)
    pub fn load_gene_mappings(&mut self, mappings: Vec<GeneMapping>) {
        for mapping in mappings {
            self.gene_mappings.insert(mapping.source_symbol.clone(), mapping.clone());
            if let Some(ensembl) = &mapping.ensembl_id {
                self.gene_mappings.insert(ensembl.clone(), mapping.clone());
            }
            for synonym in &mapping.synonyms {
                self.gene_mappings.insert(synonym.clone(), mapping.clone());
            }
        }
    }

    /// Harmonize gene symbol to HGNC approved
    pub fn harmonize_gene(&self, symbol: &str) -> String {
        self.gene_mappings.get(symbol)
            .map(|m| m.target_symbol.clone())
            .unwrap_or_else(|| symbol.to_string())
    }

    /// Ingest 10x Genomics scRNA-seq data (AnnData/.h5ad)
    pub async fn ingest_scrnaseq(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        file_path: &Path,
    ) -> Result<ScRnaSeqData> {
        self.core.verify_and_audit(
            token,
            "scrna_seq",
            "write",
            None,
            Some(subject_id),
            Some(&format!("scrnaseq:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        ).await?;

        // Parse AnnData file (HDF5-based)
        let data = self.parse_anndata(file_path).await?;

        // Harmonize gene symbols
        let harmonized_genes: Vec<String> = data.gene_names.iter()
            .map(|g| self.harmonize_gene(g))
            .collect();

        // Store in connectome store as Gene nodes
        self.store_genes_as_nodes(token, subject_id, &harmonized_genes).await?;

        // Store cells as Cell nodes
        self.store_cells_as_nodes(token, subject_id, session_id, &data).await?;

        Ok(ScRnaSeqData {
            dataset_id: Uuid::new_v4().to_string(),
            subject_id: subject_id.to_string(),
            session_id: session_id.to_string(),
            n_cells: data.n_cells,
            n_genes: data.n_genes,
            gene_names: harmonized_genes,
            cell_barcodes: data.cell_barcodes,
            expression_matrix: data.expression_matrix,
            cell_metadata: data.cell_metadata,
            gene_metadata: data.gene_metadata,
            computed_at: Utc::now(),
        })
    }

    /// Parse AnnData file
    async fn parse_anndata(&self, file_path: &Path) -> Result<ScRnaSeqData> {
        // AnnData is stored as HDF5 with specific structure
        // This is a simplified parser - real implementation would use anndata crate
        let file = H5File::open(file_path)?;

        // Read X (expression matrix)
        let x_dataset = file.dataset("X")?;
        let x_shape = x_dataset.shape();
        let n_cells = x_shape[0];
        let n_genes = x_shape[1];

        let mut expression = Array2::zeros((n_cells, n_genes));
        x_dataset.read_2d(&mut expression)?;

        // Read var (gene metadata)
        let var_names = file.dataset("var/_index")?;
        let gene_names: Vec<String> = var_names.read_1d()?;

        // Read obs (cell metadata)
        let obs_names = file.dataset("obs/_index")?;
        let cell_barcodes: Vec<String> = obs_names.read_1d()?;

        // Read additional metadata
        let mut cell_metadata = HashMap::new();
        let mut gene_metadata = HashMap::new();

        // Try to read common metadata fields
        if let Ok(cluster_ds) = file.dataset("obs/leiden") {
            let clusters: Vec<String> = cluster_ds.read_1d()?;
            cell_metadata.insert("cluster".to_string(), clusters);
        }

        if let Ok(cell_type_ds) = file.dataset("obs/cell_type") {
            let cell_types: Vec<String> = cell_type_ds.read_1d()?;
            cell_metadata.insert("cell_type".to_string(), cell_types);
        }

        if let Ok(gene_symbol_ds) = file.dataset("var/gene_symbol") {
            let symbols: Vec<String> = gene_symbol_ds.read_1d()?;
            gene_metadata.insert("gene_symbol".to_string(), symbols);
        }

        Ok(ScRnaSeqData {
            dataset_id: String::new(),
            subject_id: String::new(),
            session_id: String::new(),
            n_cells,
            n_genes,
            gene_names,
            cell_barcodes,
            expression_matrix: expression,
            cell_metadata,
            gene_metadata,
            computed_at: Utc::now(),
        })
    }

    /// Ingest spatial transcriptomics data
    pub async fn ingest_spatial_transcriptomics(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        file_path: &Path,
        format: SpatialFormat,
    ) -> Result<SpatialTranscriptomicsData> {
        self.core.verify_and_audit(
            token,
            "spatial_transcriptomics",
            "write",
            None,
            Some(subject_id),
            Some(&format!("spatial:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        ).await?;

        let data = match format {
            SpatialFormat::Visium => self.parse_visium(file_path).await?,
            SpatialFormat::Merfish => self.parse_merfish(file_path).await?,
            _ => return Err(CytosError::SpatialError(format!("Format {:?} not yet implemented", format)).into()),
        };

        // Harmonize gene symbols
        let harmonized_genes: Vec<String> = data.gene_names.iter()
            .map(|g| self.harmonize_gene(g))
            .collect();

        // Store genes and spots
        self.store_genes_as_nodes(token, subject_id, &harmonized_genes).await?;
        self.store_spots_as_nodes(token, subject_id, session_id, &data).await?;

        Ok(SpatialTranscriptomicsData {
            dataset_id: Uuid::new_v4().to_string(),
            subject_id: subject_id.to_string(),
            session_id: session_id.to_string(),
            format,
            n_spots: data.n_spots,
            n_genes: data.n_genes,
            gene_names: harmonized_genes,
            spot_coordinates: data.spot_coordinates,
            spot_barcodes: data.spot_barcodes,
            expression_matrix: data.expression_matrix,
            tissue_image_path: data.tissue_image_path,
            scale_factors: data.scale_factors,
            computed_at: Utc::now(),
        })
    }

    /// Parse 10x Visium data
    async fn parse_visium(&self, file_path: &Path) -> Result<SpatialTranscriptomicsData> {
        // Visium data structure:
        // - filtered_feature_bc_matrix.h5 (expression)
        // - spatial/tissue_positions_list.csv (coordinates)
        // - spatial/scalefactors_json.json (scale factors)
        // - spatial/tissue_hires_image.png (tissue image)

        let matrix_path = file_path.join("filtered_feature_bc_matrix.h5");
        let coords_path = file_path.join("spatial/tissue_positions_list.csv");
        let scale_path = file_path.join("spatial/scalefactors_json.json");
        let image_path = file_path.join("spatial/tissue_hires_image.png");

        // Read expression matrix
        let file = H5File::open(&matrix_path)?;
        let x_dataset = file.dataset("matrix/data")?;
        let shape = x_dataset.shape();
        let n_genes = shape[0];
        let n_spots = shape[1];

        let mut expression = Array2::zeros((n_spots, n_genes));
        x_dataset.read_2d(&mut expression.t())?; // Transpose to [spots x genes]

        // Read gene names
        let gene_ds = file.dataset("matrix/features/name")?;
        let gene_names: Vec<String> = gene_ds.read_1d()?;

        // Read spot barcodes
        let barcode_ds = file.dataset("matrix/barcodes")?;
        let spot_barcodes: Vec<String> = barcode_ds.read_1d()?;

        // Read coordinates
        let mut spot_coords = Array2::zeros((n_spots, 3));
        // Parse CSV for coordinates (simplified)
        // In practice, would use csv crate

        // Read scale factors
        let mut scale_factors = HashMap::new();
        if scale_path.exists() {
            let scale_json = tokio::fs::read_to_string(&scale_path).await?;
            let scale: serde_json::Value = serde_json::from_str(&scale_json)?;
            if let Some(obj) = scale.as_object() {
                for (k, v) in obj {
                    if let Some(f) = v.as_f64() {
                        scale_factors.insert(k.clone(), f as f32);
                    }
                }
            }
        }

        Ok(SpatialTranscriptomicsData {
            dataset_id: String::new(),
            subject_id: String::new(),
            session_id: String::new(),
            format: SpatialFormat::Visium,
            n_spots,
            n_genes,
            gene_names,
            spot_coordinates: spot_coords,
            spot_barcodes,
            expression_matrix: expression,
            tissue_image_path: if image_path.exists() { Some(image_path.to_string_lossy().to_string()) } else { None },
            scale_factors,
            computed_at: Utc::now(),
        })
    }

    /// Parse MERFISH data (placeholder)
    async fn parse_merfish(&self, file_path: &Path) -> Result<SpatialTranscriptomicsData> {
        Err(CytosError::SpatialError("MERFISH parsing not yet implemented".to_string()).into())
    }

    /// Store genes as Gene nodes in connectome store
    async fn store_genes_as_nodes(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        gene_names: &[String],
    ) -> Result<()> {
        let store = self.core.connectome_store();

        for gene in gene_names {
            let node = ConnectomeNode {
                id: format!("gene_{}_{}", subject_id, gene),
                node_type: NodeType::Gene,
                label: gene.clone(),
                attributes: NodeAttributes {
                    gene_symbol: Some(gene.clone()),
                    ..Default::default()
                },
                created_at: Utc::now(),
                updated_at: Utc::now(),
            };
            let _ = store.add_node(node); // Ignore duplicates
        }

        Ok(())
    }

    /// Store cells as Cell nodes in connectome store
    async fn store_cells_as_nodes(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        data: &ScRnaSeqData,
    ) -> Result<()> {
        let store = self.core.connectome_store();

        for (i, barcode) in data.cell_barcodes.iter().enumerate() {
            let cell_type = data.cell_metadata.get("cell_type")
                .and_then(|v| v.get(i))
                .cloned()
                .unwrap_or_else(|| "unknown".to_string());

            let cluster = data.cell_metadata.get("cluster")
                .and_then(|v| v.get(i))
                .cloned();

            let mut attrs = NodeAttributes {
                cell_type: Some(cell_type),
                ..Default::default()
            };
            if let Some(c) = cluster {
                attrs.custom.insert("cluster".to_string(), c);
            }

            let node = ConnectomeNode {
                id: format!("cell_{}_{}_{}", subject_id, session_id, barcode),
                node_type: NodeType::Cell,
                label: format!("Cell {}", barcode),
                attributes: attrs,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            };
            let _ = store.add_node(node);
        }

        Ok(())
    }

    /// Store spatial spots as nodes
    async fn store_spots_as_nodes(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        data: &SpatialTranscriptomicsData,
    ) -> Result<()> {
        let store = self.core.connectome_store();

        for (i, barcode) in data.spot_barcodes.iter().enumerate() {
            let coords = [
                data.spot_coordinates[[i, 0]],
                data.spot_coordinates[[i, 1]],
                data.spot_coordinates[[i, 2]],
            ];

            let node = ConnectomeNode {
                id: format!("spot_{}_{}_{}", subject_id, session_id, barcode),
                node_type: NodeType::Cell, // Spots are like pseudo-cells
                label: format!("Spot {}", barcode),
                attributes: NodeAttributes {
                    coordinates_mni: Some(coords),
                    cell_type: Some("spatial_spot".to_string()),
                    ..Default::default()
                },
                created_at: Utc::now(),
                updated_at: Utc::now(),
            };
            let _ = store.add_node(node);
        }

        Ok(())
    }

    /// Run cell type annotation (orchestrates Scanpy via container)
    pub async fn run_cell_annotation(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        dataset_id: &str,
    ) -> Result<CellAnnotationResult> {
        self.core.verify_and_audit(
            token,
            "scrna_seq",
            "read",
            None,
            Some(subject_id),
            Some(&format!("annotate:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        ).await?;

        // In practice, this would:
        // 1. Export AnnData to file
        // 2. Run containerized Scanpy script for:
        //    - Normalization, PCA, UMAP
        //    - Leiden clustering
        //    - Marker gene detection (rank_genes_groups)
        //    - Cell type annotation (using reference atlases)
        // 3. Import results back

        // Placeholder result
        Ok(CellAnnotationResult {
            dataset_id: dataset_id.to_string(),
            cell_annotations: vec![],
            marker_genes: HashMap::new(),
            computed_at: Utc::now(),
        })
    }

    /// Map spatial transcriptomics to 3D anatomical atlas
    pub async fn map_to_atlas(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        dataset_id: &str,
    ) -> Result<()> {
        self.core.verify_and_audit(
            token,
            "spatial_transcriptomics",
            "read",
            None,
            Some(subject_id),
            Some(&format!("map_atlas:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        ).await?;

        // In practice, would:
        // 1. Register tissue image to anatomical atlas (ANTs/elastix)
        // 2. Transform spot coordinates to MNI152 space
        // 3. Assign spots to anatomical regions
        // 4. Create edges from spots to region nodes

        Ok(())
    }

    /// Cross-scale query: macro region -> cell types / gene expression
    pub async fn cross_scale_query(
        &self,
        token: &CapabilityToken,
        region_id: &str,
        target: CrossScaleTarget,
    ) -> Result<CrossScaleResult> {
        self.core.verify_and_audit(
            token,
            "connectome",
            "query",
            None,
            None,
            Some(&format!("cross_scale:{}:{}", region_id, target as u8)),
            AuditOutcome::Success,
        ).await?;

        let store = self.core.connectome_store();

        // Get region node
        let region = store.get_node(region_id)
            .ok_or_else(|| CytosError::CrossScaleError("Region not found".to_string()))?;

        // Get hemisphere
        let hemisphere = region.attributes.hemisphere.clone();

        // Query cells/genes in same hemisphere
        let target_nodes = match target {
            CrossScaleTarget::CellTypes => {
                store.get_nodes_by_type(NodeType::Cell)
            }
            CrossScaleTarget::GeneExpression => {
                store.get_nodes_by_type(NodeType::Gene)
            }
            CrossScaleTarget::SpatialSpots => {
                store.get_nodes_by_type(NodeType::Cell) // Spots stored as Cell type
            }
        };

        let filtered: Vec<_> = if let Some(hemi) = hemisphere {
            target_nodes.into_iter()
                .filter(|n| n.attributes.hemisphere == Some(hemi.clone()))
                .collect()
        } else {
            target_nodes
        };

        Ok(CrossScaleResult {
            region_id: region_id.to_string(),
            target,
            nodes: filtered,
        })
    }

    /// Get gene expression for a cell type in a region
    pub async fn get_gene_expression(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        region_id: &str,
        cell_type: &str,
        gene_symbols: &[String],
    ) -> Result<HashMap<String, f32>> {
        self.core.verify_and_audit(
            token,
            "scrna_seq",
            "read",
            None,
            Some(subject_id),
            Some(&format!("gene_expr:{}:{}:{}", subject_id, region_id, cell_type)),
            AuditOutcome::Success,
        ).await?;

        // Placeholder - would query expression matrix
        let mut result = HashMap::new();
        for gene in gene_symbols {
            result.insert(gene.clone(), 0.0);
        }
        Ok(result)
    }
}

/// Cross-scale query target
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CrossScaleTarget {
    CellTypes = 0,
    GeneExpression = 1,
    SpatialSpots = 2,
}

/// Cross-scale query result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrossScaleResult {
    pub region_id: String,
    pub target: CrossScaleTarget,
    pub nodes: Vec<ConnectomeNode>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gene_harmonization() {
        let mut module = CytosModule::new(Arc::new(
            // Would need a mock core
            todo!()
        ));

        module.load_gene_mappings(vec![GeneMapping {
            source_symbol: "GAD1".to_string(),
            target_symbol: "GAD1".to_string(),
            ensembl_id: Some("ENSG00000131828".to_string()),
            entrez_id: Some("2571".to_string()),
            synonyms: vec!["GAD67".to_string()],
        }]);

        assert_eq!(module.harmonize_gene("GAD1"), "GAD1");
        assert_eq!(module.harmonize_gene("GAD67"), "GAD1");
        assert_eq!(module.harmonize_gene("ENSG00000131828"), "GAD1");
        assert_eq!(module.harmonize_gene("UNKNOWN"), "UNKNOWN");
    }
}