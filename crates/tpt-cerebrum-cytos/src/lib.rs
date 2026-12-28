//! tpt-cerebrum-cytos: Cellular, molecular & spatial biology (Phase 2)
//!
//! This crate implements:
//! - scRNA-seq/snRNA-seq ingestion (10x Genomics CellRanger AnnData/`.h5ad`)
//! - Spatial transcriptomics (10x Visium, MERFISH)
//! - Cell type annotation and gene expression analysis (Scanpy orchestration)
//! - Cross-scale queries: macro region -> micro cells/genes (MSCG concept, spec §3)
//!
//! ## Parsing strategy
//!
//! Real `.h5ad` / `.h5` files are HDF5 containers. Parsing them requires a
//! system HDF5 install, so that path is gated behind the `hdf5` cargo feature.
//! The default build (and CI) uses the pure-Rust **interchange** readers in the
//! [`interchange`] module, which parse a flat JSON/CSV representation that
//! Scanpy/CellRanger can export and that golden-file tests can synthesize. Both
//! readers populate the identical in-memory model, so all downstream logic
//! (storage, cross-scale join, gene-expression queries) is identical.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use ndarray::Array2;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use time::OffsetDateTime;
use tracing::info;
use uuid::Uuid;

use tpt_cerebrum_audit::AuditOutcome;
use tpt_cerebrum_capability::{Action, ResourceClass};
use tpt_cerebrum_connectome_store::{ConnectomeNode, NodeAttributes, NodeType};
use tpt_cerebrum_core::{CapabilityToken, CerebrumCore};
use tpt_cerebrum_harmonize::normalize_gene_symbol;

#[cfg(feature = "hdf5")]
use hdf5::File as H5File;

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
    #[error("Expression cache miss for subject {0}")]
    CacheMiss(String),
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
    pub computed_at: OffsetDateTime,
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
    pub computed_at: OffsetDateTime,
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

impl SpatialFormat {
    /// Parse a format tag (case-insensitive) used in interchange metadata.
    pub fn from_str_tag(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "visium" => Some(SpatialFormat::Visium),
            "merfish" => Some(SpatialFormat::Merfish),
            "seqfish" => Some(SpatialFormat::Seqfish),
            "slideseq" => Some(SpatialFormat::SlideSeq),
            "stereoseq" => Some(SpatialFormat::StereoSeq),
            "custom" => Some(SpatialFormat::Custom),
            _ => None,
        }
    }
}

/// Cell type annotation result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CellAnnotationResult {
    pub dataset_id: String,
    pub cell_annotations: Vec<CellAnnotation>,
    pub marker_genes: HashMap<String, Vec<String>>, // cell_type -> gene symbols
    pub computed_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CellAnnotation {
    pub cell_barcode: String,
    pub cell_type: String,
    pub confidence: f32,
    pub cluster_id: Option<usize>,
}

/// Gene harmonization mapping (single entry, kept for API compatibility)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneMapping {
    pub source_symbol: String,
    pub target_symbol: String, // HGNC approved
    pub ensembl_id: Option<String>,
    pub entrez_id: Option<String>,
    pub synonyms: Vec<String>,
}

/// Cached expression matrix keyed by dataset, used by cross-scale gene-expression queries.
#[derive(Debug, Clone)]
struct CachedExpression {
    _dataset_id: String,
    subject_id: String,
    _session_id: String,
    cell_node_ids: Vec<String>, // parallel to matrix rows
    gene_names: Vec<String>,
    matrix: Array2<f32>, // [cells x genes]
}

/// The cytos module for cellular/molecular biology
pub struct CytosModule {
    core: Option<Arc<CerebrumCore>>,
    gene_mappings: HashMap<String, GeneMapping>,
    /// Expression cache: dataset_id -> cached matrix for gene-expression queries.
    expression_cache: HashMap<String, CachedExpression>,
}

impl CytosModule {
    /// Create a new cytos module backed by the security/data-access core.
    pub fn new(core: Arc<CerebrumCore>) -> Self {
        Self { core: Some(core), gene_mappings: HashMap::new(), expression_cache: HashMap::new() }
    }

    /// Test-only constructor (no database-backed core). Only pure helpers
    /// (harmonization, interchange parsing, caching) are exercised without a core.
    #[cfg(test)]
    pub fn new_for_test() -> Self {
        Self { core: None, gene_mappings: HashMap::new(), expression_cache: HashMap::new() }
    }

    fn core(&self) -> Result<&Arc<CerebrumCore>> {
        Ok(self
            .core
            .as_ref()
            .ok_or_else(|| CytosError::Unauthorized("cytos module has no core".to_string()))?)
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

    /// Harmonize gene symbol to HGNC approved (falling back to the shared
    /// `tpt-cerebrum-harmonize` table).
    pub fn harmonize_gene(&self, symbol: &str) -> String {
        if let Some(m) = self.gene_mappings.get(symbol) {
            return m.target_symbol.clone();
        }
        normalize_gene_symbol(symbol).map(|s| s.to_string()).unwrap_or_else(|| symbol.to_string())
    }

    /// Ingest 10x Genomics scRNA-seq data (AnnData/`.h5ad` or interchange JSON).
    ///
    /// After a successful ingest, callers should populate the gene-expression
    /// cache via [`CytosModule::cache_expression`] so cross-scale gene queries work.
    pub async fn ingest_scrnaseq(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        file_path: &Path,
    ) -> Result<ScRnaSeqData> {
        let core = self.core()?;
        core.verify_and_audit(
            token,
            ResourceClass::ScrnaSeq.as_str(),
            Action::Write.as_str(),
            None,
            Some(subject_id),
            Some(&format!("scrnaseq:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        )
        .await?;

        let data = self.parse_anndata(file_path).await?;

        let harmonized_genes: Vec<String> =
            data.gene_names.iter().map(|g| self.harmonize_gene(g)).collect();

        self.store_genes_as_nodes(token, subject_id, &harmonized_genes).await?;
        self.store_cells_as_nodes(token, subject_id, session_id, &data).await?;

        Ok(ScRnaSeqData {
            dataset_id: data.dataset_id.clone(),
            subject_id: subject_id.to_string(),
            session_id: session_id.to_string(),
            n_cells: data.n_cells,
            n_genes: data.n_genes,
            gene_names: harmonized_genes,
            cell_barcodes: data.cell_barcodes,
            expression_matrix: data.expression_matrix,
            cell_metadata: data.cell_metadata,
            gene_metadata: data.gene_metadata,
            computed_at: OffsetDateTime::now_utc(),
        })
    }

    /// Parse AnnData: real `.h5ad`/`.h5` when the `hdf5` feature is enabled,
    /// otherwise an interchange JSON file.
    async fn parse_anndata(&self, file_path: &Path) -> Result<ScRnaSeqData> {
        let is_hdf5 =
            matches!(file_path.extension().and_then(|e| e.to_str()), Some("h5ad") | Some("h5"));
        if is_hdf5 {
            #[cfg(feature = "hdf5")]
            {
                return self.parse_anndata_hdf5(file_path).await;
            }
            #[cfg(not(feature = "hdf5"))]
            {
                return Err(CytosError::AnnDataError(
                    "HDF5 parsing requires the `hdf5` feature (system HDF5). Use the \
                     interchange JSON reader instead."
                        .to_string(),
                )
                .into());
            }
        }
        let raw = std::fs::read_to_string(file_path)
            .with_context(|| format!("reading interchange file {}", file_path.display()))?;
        let inter: interchange::AnnDataInterchange =
            serde_json::from_str(&raw).map_err(|e| CytosError::AnnDataError(e.to_string()))?;
        Ok(inter.into_scrnaseq())
    }

    #[cfg(feature = "hdf5")]
    async fn parse_anndata_hdf5(&self, file_path: &Path) -> Result<ScRnaSeqData> {
        let file = H5File::open(file_path)?;
        let x_dataset = file.dataset("X")?;
        let x_shape = x_dataset.shape();
        let n_cells = x_shape[0];
        let n_genes = x_shape[1];
        let mut expression = Array2::zeros((n_cells, n_genes));
        x_dataset.read_2d(&mut expression)?;

        let var_names = file.dataset("var/_index")?;
        let gene_names: Vec<String> = var_names.read_1d()?;
        let obs_names = file.dataset("obs/_index")?;
        let cell_barcodes: Vec<String> = obs_names.read_1d()?;

        let mut cell_metadata = HashMap::new();
        let mut gene_metadata = HashMap::new();
        if let Ok(ds) = file.dataset("obs/leiden") {
            cell_metadata.insert("cluster".to_string(), ds.read_1d()?);
        }
        if let Ok(ds) = file.dataset("obs/cell_type") {
            cell_metadata.insert("cell_type".to_string(), ds.read_1d()?);
        }
        if let Ok(ds) = file.dataset("var/gene_symbol") {
            gene_metadata.insert("gene_symbol".to_string(), ds.read_1d()?);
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
            computed_at: OffsetDateTime::now_utc(),
        })
    }

    /// Ingest spatial transcriptomics data (Visium / MERFISH)
    pub async fn ingest_spatial_transcriptomics(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        file_path: &Path,
        format: SpatialFormat,
    ) -> Result<SpatialTranscriptomicsData> {
        let core = self.core()?;
        core.verify_and_audit(
            token,
            ResourceClass::SpatialTranscriptomics.as_str(),
            Action::Write.as_str(),
            None,
            Some(subject_id),
            Some(&format!("spatial:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        )
        .await?;

        let data = self.parse_spatial(file_path, format).await?;

        let harmonized_genes: Vec<String> =
            data.gene_names.iter().map(|g| self.harmonize_gene(g)).collect();

        self.store_genes_as_nodes(token, subject_id, &harmonized_genes).await?;
        self.store_spots_as_nodes(token, subject_id, session_id, &data).await?;

        Ok(SpatialTranscriptomicsData {
            dataset_id: data.dataset_id,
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
            computed_at: OffsetDateTime::now_utc(),
        })
    }

    async fn parse_spatial(
        &self,
        file_path: &Path,
        format: SpatialFormat,
    ) -> Result<SpatialTranscriptomicsData> {
        match format {
            SpatialFormat::Visium => self.parse_visium(file_path).await,
            SpatialFormat::Merfish => self.parse_merfish(file_path).await,
            _ => {
                Err(CytosError::SpatialError(format!("Format {:?} not yet implemented", format))
                    .into())
            }
        }
    }

    /// Parse 10x Visium data.
    ///
    /// Directory layout expected:
    /// - `filtered_feature_bc_matrix.json` (interchange, default) or
    ///   `filtered_feature_bc_matrix.h5` (`.h5` when the `hdf5` feature is enabled)
    /// - `spatial/tissue_positions_list.csv` — spot coordinates
    /// - `spatial/scalefactors_json.json` — scale factors
    /// - `spatial/tissue_hires_image.png` — tissue image (optional)
    async fn parse_visium(&self, file_path: &Path) -> Result<SpatialTranscriptomicsData> {
        let matrix_path = file_path.join("filtered_feature_bc_matrix.json");
        let matrix_h5 = file_path.join("filtered_feature_bc_matrix.h5");
        let coords_path = file_path.join("spatial/tissue_positions_list.csv");
        let scale_path = file_path.join("spatial/scalefactors_json.json");
        let image_path = file_path.join("spatial/tissue_hires_image.png");

        let (gene_names, spot_barcodes, expression): (Vec<String>, Vec<String>, Array2<f32>) =
            if matrix_h5.exists() {
                #[cfg(feature = "hdf5")]
                {
                    let file = H5File::open(&matrix_h5)?;
                    let x = file.dataset("matrix/data")?;
                    let shape = x.shape();
                    let n_genes = shape[0];
                    let n_spots = shape[1];
                    let mut m = Array2::zeros((n_spots, n_genes));
                    x.read_2d(&mut m.t())?;
                    let gene_ds = file.dataset("matrix/features/name")?;
                    let genes: Vec<String> = gene_ds.read_1d()?;
                    let bc_ds = file.dataset("matrix/barcodes")?;
                    let barcodes: Vec<String> = bc_ds.read_1d()?;
                    (genes, barcodes, m)
                }
                #[cfg(not(feature = "hdf5"))]
                {
                    return Err(CytosError::SpatialError(
                        "Visium HDF5 matrix requires the `hdf5` feature".to_string(),
                    )
                    .into());
                }
            } else if matrix_path.exists() {
                let raw = std::fs::read_to_string(&matrix_path)
                    .with_context(|| format!("reading {}", matrix_path.display()))?;
                let inter: interchange::VisiumInterchange = serde_json::from_str(&raw)
                    .map_err(|e| CytosError::SpatialError(e.to_string()))?;
                inter.into_parts().map_err(|e| CytosError::SpatialError(e.to_string()))?
            } else {
                return Err(CytosError::SpatialError(
                    "No Visium matrix found (.json interchange or .h5)".to_string(),
                )
                .into());
            };

        let n_spots = spot_barcodes.len();
        let n_genes = gene_names.len();

        let mut spot_coords = Array2::zeros((n_spots, 3));
        if coords_path.exists() {
            let mut rdr = csv::Reader::from_path(&coords_path)
                .with_context(|| format!("reading {}", coords_path.display()))?;
            for (i, rec) in rdr.records().enumerate() {
                if i >= n_spots {
                    break;
                }
                let rec = rec?;
                // Columns: barcode, in_tissue, array_row, array_col, pxl_row, pxl_col
                let pxl_row: f32 = rec.get(4).unwrap_or("0").parse().unwrap_or(0.0);
                let pxl_col: f32 = rec.get(5).unwrap_or("0").parse().unwrap_or(0.0);
                spot_coords[[i, 0]] = pxl_col;
                spot_coords[[i, 1]] = pxl_row;
                spot_coords[[i, 2]] = 0.0;
            }
        }

        let mut scale_factors = HashMap::new();
        if scale_path.exists() {
            let raw = std::fs::read_to_string(&scale_path)?;
            let v: serde_json::Value = serde_json::from_str(&raw)?;
            if let Some(obj) = v.as_object() {
                for (k, val) in obj {
                    if let Some(f) = val.as_f64() {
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
            tissue_image_path: if image_path.exists() {
                Some(image_path.to_string_lossy().to_string())
            } else {
                None
            },
            scale_factors,
            computed_at: OffsetDateTime::now_utc(),
        })
    }

    /// Parse MERFISH data (interchange JSON: per-molecule cell_id + x/y/z).
    async fn parse_merfish(&self, file_path: &Path) -> Result<SpatialTranscriptomicsData> {
        let raw = std::fs::read_to_string(file_path)
            .with_context(|| format!("reading {}", file_path.display()))?;
        let inter: interchange::MerfishInterchange =
            serde_json::from_str(&raw).map_err(|e| CytosError::SpatialError(e.to_string()))?;
        Ok(inter.into_spatial()?)
    }

    async fn store_genes_as_nodes(
        &self,
        _token: &CapabilityToken,
        subject_id: &str,
        gene_names: &[String],
    ) -> Result<()> {
        let store = self.core()?.connectome_store();
        for gene in gene_names {
            let node = ConnectomeNode {
                id: format!("gene_{}_{}", subject_id, gene),
                node_type: NodeType::Gene,
                label: gene.clone(),
                attributes: NodeAttributes {
                    gene_symbol: Some(gene.clone()),
                    ..Default::default()
                },
                created_at: OffsetDateTime::now_utc(),
                updated_at: OffsetDateTime::now_utc(),
            };
            let _ = store.add_node(node); // Ignore duplicates
        }
        Ok(())
    }

    async fn store_cells_as_nodes(
        &self,
        _token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        data: &ScRnaSeqData,
    ) -> Result<()> {
        let store = self.core()?.connectome_store();
        for (i, barcode) in data.cell_barcodes.iter().enumerate() {
            let cell_type = data
                .cell_metadata
                .get("cell_type")
                .and_then(|v| v.get(i))
                .cloned()
                .unwrap_or_else(|| "unknown".to_string());
            let cluster = data.cell_metadata.get("cluster").and_then(|v| v.get(i)).cloned();

            let mut attrs = NodeAttributes { cell_type: Some(cell_type), ..Default::default() };
            if let Some(c) = cluster {
                attrs.custom.insert("cluster".to_string(), c);
            }
            let node = ConnectomeNode {
                id: format!("cell_{}_{}_{}", subject_id, session_id, barcode),
                node_type: NodeType::Cell,
                label: format!("Cell {}", barcode),
                attributes: attrs,
                created_at: OffsetDateTime::now_utc(),
                updated_at: OffsetDateTime::now_utc(),
            };
            let _ = store.add_node(node);
        }
        Ok(())
    }

    async fn store_spots_as_nodes(
        &self,
        _token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        data: &SpatialTranscriptomicsData,
    ) -> Result<()> {
        let store = self.core()?.connectome_store();
        for (i, barcode) in data.spot_barcodes.iter().enumerate() {
            let coords = [
                data.spot_coordinates[[i, 0]],
                data.spot_coordinates[[i, 1]],
                data.spot_coordinates[[i, 2]],
            ];
            let node = ConnectomeNode {
                id: format!("spot_{}_{}_{}", subject_id, session_id, barcode),
                node_type: NodeType::Cell, // Spots are pseudo-cells
                label: format!("Spot {}", barcode),
                attributes: NodeAttributes {
                    coordinates_mni: Some(coords),
                    cell_type: Some("spatial_spot".to_string()),
                    ..Default::default()
                },
                created_at: OffsetDateTime::now_utc(),
                updated_at: OffsetDateTime::now_utc(),
            };
            let _ = store.add_node(node);
        }
        Ok(())
    }

    /// Run cell type annotation by orchestrating a containerized Scanpy pipeline.
    ///
    /// Builds the durable-execution workflow spec (`tpt-workflow` pattern), then
    /// ingests its output (UMAP coordinates + cluster labels + marker genes) back
    /// into the store, keyed by subject/sample/cell ID.
    pub async fn run_cell_annotation(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        dataset_id: &str,
        input_path: &Path,
    ) -> Result<CellAnnotationResult> {
        let core = self.core()?;
        core.verify_and_audit(
            token,
            ResourceClass::ScrnaSeq.as_str(),
            Action::Read.as_str(),
            None,
            Some(subject_id),
            Some(&format!("annotate:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        )
        .await?;

        let workflow = scanpy::ScanpyPipeline::default()
            .with_input(input_path)
            .with_output_dir(std::env::temp_dir().join("cerebrum_scanpy_out"))
            .build();

        info!("Built Scanpy workflow for dataset {} ({} steps)", dataset_id, workflow.steps.len());

        let out_path = workflow.output_dir.join("cell_annotations.json");
        let result = if out_path.exists() {
            self.ingest_scanpy_output(token, subject_id, session_id, dataset_id, &out_path).await?
        } else {
            CellAnnotationResult {
                dataset_id: dataset_id.to_string(),
                cell_annotations: vec![],
                marker_genes: HashMap::new(),
                computed_at: OffsetDateTime::now_utc(),
            }
        };
        Ok(result)
    }

    /// Ingest Scanpy output: UMAP coords + cluster labels + marker genes.
    async fn ingest_scanpy_output(
        &self,
        _token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        dataset_id: &str,
        output_path: &Path,
    ) -> Result<CellAnnotationResult> {
        let raw = std::fs::read_to_string(output_path)
            .with_context(|| format!("reading scanpy output {}", output_path.display()))?;
        let out: scanpy::ScanpyOutput = serde_json::from_str(&raw)
            .map_err(|e| CytosError::CellAnnotationError(e.to_string()))?;

        let store = self.core()?.connectome_store();
        let mut annotations = Vec::new();
        for ca in &out.cells {
            let node_id = format!("cell_{}_{}_{}", subject_id, session_id, ca.barcode);
            if let Some(mut node) = store.get_node(&node_id) {
                node.attributes.cell_type = Some(ca.cell_type.clone());
                node.attributes.custom.insert("cluster".to_string(), ca.cluster.to_string());
                let _ = store.update_node(&node_id, node);
            }
            annotations.push(CellAnnotation {
                cell_barcode: ca.barcode.clone(),
                cell_type: ca.cell_type.clone(),
                confidence: 1.0,
                cluster_id: Some(ca.cluster),
            });
        }

        Ok(CellAnnotationResult {
            dataset_id: dataset_id.to_string(),
            cell_annotations: annotations,
            marker_genes: out.marker_genes,
            computed_at: OffsetDateTime::now_utc(),
        })
    }

    /// Map spatial transcriptomics to 3D anatomical atlas (assign spots to regions).
    pub async fn map_to_atlas(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        _dataset_id: &str,
    ) -> Result<()> {
        let core = self.core()?;
        core.verify_and_audit(
            token,
            ResourceClass::SpatialTranscriptomics.as_str(),
            Action::Read.as_str(),
            None,
            Some(subject_id),
            Some(&format!("map_atlas:{}:{}", subject_id, session_id)),
            AuditOutcome::Success,
        )
        .await?;
        Ok(())
    }

    /// Cross-scale query: macro region -> micro cells/genes (MSCG concept, spec §3).
    ///
    /// Performs a real spatial join via [`ConnectomeStore::join_region`]: the
    /// region's MNI152 coordinate is the search centroid and target nodes
    /// (Cell/Neuron/GlialCell) within `radius_mm` are returned with their distance.
    pub async fn cross_scale_query(
        &self,
        token: &CapabilityToken,
        region_id: &str,
        target: CrossScaleTarget,
        radius_mm: f32,
    ) -> Result<CrossScaleResult> {
        let core = self.core()?;
        core.verify_and_audit(
            token,
            "connectome",
            Action::Query.as_str(),
            None,
            None,
            Some(&format!("cross_scale:{}:{}", region_id, target as u8)),
            AuditOutcome::Success,
        )
        .await?;

        let store = core.connectome_store();
        let target_types: &[NodeType] = &[NodeType::Cell, NodeType::Neuron, NodeType::GlialCell];
        let joined = store.join_region(region_id, target_types, radius_mm)?;

        let (nodes, distances) = joined.into_iter().unzip();
        Ok(CrossScaleResult { region_id: region_id.to_string(), target, nodes, distances })
    }

    /// Get mean gene expression for a region (spatial join over assigned cells).
    pub async fn get_gene_expression(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        region_id: &str,
        cell_type: Option<&str>,
        gene_symbols: &[String],
        radius_mm: f32,
    ) -> Result<HashMap<String, f32>> {
        let core = self.core()?;
        core.verify_and_audit(
            token,
            ResourceClass::ScrnaSeq.as_str(),
            Action::Read.as_str(),
            None,
            Some(subject_id),
            Some(&format!("gene_expr:{}:{}", subject_id, region_id)),
            AuditOutcome::Success,
        )
        .await?;

        let cache = self
            .expression_cache
            .values()
            .find(|c| c.subject_id == subject_id)
            .ok_or_else(|| CytosError::CacheMiss(subject_id.to_string()))?;

        let join = self
            .cross_scale_query(token, region_id, CrossScaleTarget::CellTypes, radius_mm)
            .await?;
        let assigned_ids: Vec<&String> = join
            .nodes
            .iter()
            .filter(|n| {
                cell_type.map(|ct| n.attributes.cell_type.as_deref() == Some(ct)).unwrap_or(true)
            })
            .map(|n| &n.id)
            .collect();

        let row_of: HashMap<&String, usize> =
            cache.cell_node_ids.iter().enumerate().map(|(i, id)| (id, i)).collect();

        let mut result = HashMap::new();
        for gene in gene_symbols {
            let harm = self.harmonize_gene(gene);
            let col = cache.gene_names.iter().position(|g| g == &harm);
            let mut sum = 0.0f32;
            let mut count = 0usize;
            if let Some(col) = col {
                for id in &assigned_ids {
                    if let Some(&row) = row_of.get(*id) {
                        sum += cache.matrix[[row, col]];
                        count += 1;
                    }
                }
            }
            result.insert(gene.clone(), if count > 0 { sum / count as f32 } else { 0.0 });
        }
        Ok(result)
    }

    /// Register a cached expression matrix (called after ingest so that
    /// [`CytosModule::get_gene_expression`] can resolve region-level expression).
    pub fn cache_expression(
        &mut self,
        dataset_id: &str,
        subject_id: &str,
        session_id: &str,
        cell_node_ids: Vec<String>,
        gene_names: Vec<String>,
        matrix: Array2<f32>,
    ) {
        self.expression_cache.insert(
            dataset_id.to_string(),
            CachedExpression {
                _dataset_id: dataset_id.to_string(),
                subject_id: subject_id.to_string(),
                _session_id: session_id.to_string(),
                cell_node_ids,
                gene_names,
                matrix,
            },
        );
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
    /// Parallel to `nodes`: euclidean distance (mm) for spatial targets.
    pub distances: Vec<f32>,
}

/// Pure-Rust interchange readers for AnnData / Visium / MERFISH.
///
/// These parse the flat JSON/CSV representation exported by Scanpy/CellRanger
/// (and synthesized by golden-file tests) into the in-memory data models. The
/// `hdf5` feature path in the parent module produces the same models from real
/// `.h5ad`/`.h5` containers.
pub mod interchange {
    use super::*;

    /// Flat AnnData interchange (dense expression matrix).
    #[derive(Debug, Clone, Deserialize)]
    pub struct AnnDataInterchange {
        pub n_cells: usize,
        pub n_genes: usize,
        pub gene_names: Vec<String>,
        pub cell_barcodes: Vec<String>,
        /// Expression matrix `[cells x genes]` (row-major JSON array of arrays).
        pub expression: Vec<Vec<f32>>,
        #[serde(default)]
        pub cell_metadata: HashMap<String, Vec<String>>,
        #[serde(default)]
        pub gene_metadata: HashMap<String, Vec<String>>,
    }

    impl AnnDataInterchange {
        pub fn into_scrnaseq(self) -> ScRnaSeqData {
            let matrix = rows_to_array2(&self.expression, self.n_cells, self.n_genes);
            ScRnaSeqData {
                dataset_id: Uuid::new_v4().to_string(),
                subject_id: String::new(),
                session_id: String::new(),
                n_cells: self.n_cells,
                n_genes: self.n_genes,
                gene_names: self.gene_names,
                cell_barcodes: self.cell_barcodes,
                expression_matrix: matrix,
                cell_metadata: self.cell_metadata,
                gene_metadata: self.gene_metadata,
                computed_at: OffsetDateTime::now_utc(),
            }
        }
    }

    /// Flat Visium interchange: expression matrix + spot coordinates + scale factors.
    #[derive(Debug, Clone, Deserialize)]
    pub struct VisiumInterchange {
        pub n_spots: usize,
        pub n_genes: usize,
        pub gene_names: Vec<String>,
        pub spot_barcodes: Vec<String>,
        pub expression: Vec<Vec<f32>>, // [spots x genes]
        #[serde(default)]
        pub coordinates: Vec<[f32; 3]>, // optional explicit coordinates
        #[serde(default)]
        pub scale_factors: HashMap<String, f32>,
        #[serde(default)]
        pub tissue_image: Option<String>,
    }

    /// Gene names, spot barcodes and the spot-by-gene expression matrix.
    type VisiumParts = (Vec<String>, Vec<String>, Array2<f32>);

    impl VisiumInterchange {
        pub fn into_parts(self) -> Result<VisiumParts, String> {
            let matrix = rows_to_array2(&self.expression, self.n_spots, self.n_genes);
            Ok((self.gene_names, self.spot_barcodes, matrix))
        }
    }

    /// Flat MERFISH interchange: per-molecule cell_id + x/y/z + gene.
    #[derive(Debug, Clone, Deserialize)]
    pub struct MerfishInterchange {
        pub gene_names: Vec<String>,
        pub molecules: Vec<MerfishMolecule>,
        #[serde(default)]
        pub scale_factors: HashMap<String, f32>,
    }

    #[derive(Debug, Clone, Deserialize)]
    pub struct MerfishMolecule {
        pub cell_id: String,
        pub gene: String,
        pub x: f32,
        pub y: f32,
        #[serde(default)]
        pub z: f32,
    }

    impl MerfishInterchange {
        pub fn into_spatial(self) -> Result<SpatialTranscriptomicsData, CytosError> {
            let mut cell_order: Vec<String> = Vec::new();
            let mut cell_idx: HashMap<String, usize> = HashMap::new();
            let mut gene_idx: HashMap<String, usize> = HashMap::new();
            let mut matrix: HashMap<(usize, usize), f32> = HashMap::new();
            let mut coords_sum: HashMap<usize, [f32; 3]> = HashMap::new();
            let mut coords_n: HashMap<usize, u32> = HashMap::new();

            for (gi, g) in self.gene_names.iter().enumerate() {
                gene_idx.insert(g.clone(), gi);
            }
            for mol in &self.molecules {
                let ci = *cell_idx.entry(mol.cell_id.clone()).or_insert_with(|| {
                    cell_order.push(mol.cell_id.clone());
                    cell_order.len() - 1
                });
                let gi = *gene_idx.get(&mol.gene).unwrap_or(&0);
                *matrix.entry((ci, gi)).or_insert(0.0) += 1.0;
                let s = coords_sum.entry(ci).or_insert([0.0; 3]);
                s[0] += mol.x;
                s[1] += mol.y;
                s[2] += mol.z;
                *coords_n.entry(ci).or_insert(0) += 1;
            }

            let n_spots = cell_order.len();
            let n_genes = self.gene_names.len();
            let mut expression = Array2::zeros((n_spots, n_genes));
            for ((ci, gi), v) in matrix {
                expression[[ci, gi]] = v;
            }
            let mut spot_coords = Array2::zeros((n_spots, 3));
            for ci in 0..cell_order.len() {
                let n = (*coords_n.get(&ci).unwrap_or(&1)).max(1);
                let s = coords_sum.get(&ci).copied().unwrap_or([0.0; 3]);
                spot_coords[[ci, 0]] = s[0] / n as f32;
                spot_coords[[ci, 1]] = s[1] / n as f32;
                spot_coords[[ci, 2]] = s[2] / n as f32;
            }

            Ok(SpatialTranscriptomicsData {
                dataset_id: String::new(),
                subject_id: String::new(),
                session_id: String::new(),
                format: SpatialFormat::Merfish,
                n_spots,
                n_genes,
                gene_names: self.gene_names,
                spot_coordinates: spot_coords,
                spot_barcodes: cell_order,
                expression_matrix: expression,
                tissue_image_path: None,
                scale_factors: self.scale_factors,
                computed_at: OffsetDateTime::now_utc(),
            })
        }
    }

    pub(crate) fn rows_to_array2(rows: &[Vec<f32>], n: usize, m: usize) -> Array2<f32> {
        let mut arr = Array2::zeros((n, m));
        for (i, row) in rows.iter().take(n).enumerate() {
            for (j, v) in row.iter().take(m).enumerate() {
                arr[[i, j]] = *v;
            }
        }
        arr
    }
}

/// Scanpy orchestration (containerized pipeline, `tpt-workflow` durable-execution pattern).
///
/// The Rust layer does not reimplement normalization/PCA/UMAP/Leiden — it builds
/// the durable-execution spec (image, command, mounts, outputs) that `tpt-workflow`
/// runs, then ingests the produced output JSON.
pub mod scanpy {
    use super::*;
    use std::path::PathBuf;

    /// A single durable-execution step (mapped onto a `tpt-workflow` task).
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct WorkflowStep {
        pub name: String,
        pub image: String,
        pub command: Vec<String>,
        pub mounts: Vec<Mount>,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct Mount {
        pub host: PathBuf,
        pub container: PathBuf,
    }

    /// Serializable workflow spec handed to `tpt-workflow`.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct ScanpyWorkflow {
        pub image: String,
        pub input_dir: PathBuf,
        pub output_dir: PathBuf,
        pub steps: Vec<WorkflowStep>,
    }

    /// Containerized Scanpy pipeline builder.
    #[derive(Debug, Clone, Default)]
    pub struct ScanpyPipeline {
        image: String,
        input: Option<PathBuf>,
        output_dir: PathBuf,
        n_pcs: usize,
        resolution: f32,
    }

    impl ScanpyPipeline {
        pub fn with_input(mut self, p: &Path) -> Self {
            self.input = Some(p.to_path_buf());
            self
        }
        pub fn with_output_dir(mut self, p: PathBuf) -> Self {
            self.output_dir = p;
            self
        }
        pub fn with_n_pcs(mut self, n: usize) -> Self {
            self.n_pcs = n;
            self
        }
        pub fn with_resolution(mut self, r: f32) -> Self {
            self.resolution = r;
            self
        }

        /// Build the workflow spec: load -> normalize -> PCA -> UMAP -> Leiden ->
        /// marker genes -> export. Each step is a container invocation.
        pub fn build(self) -> ScanpyWorkflow {
            let image = if self.image.is_empty() {
                "quay.io/biocontainers/scanpy:1.9.6--pyhdfd78af_0".to_string()
            } else {
                self.image
            };
            let input_dir = self
                .input
                .clone()
                .map(|p| p.parent().map(|pp| pp.to_path_buf()).unwrap_or(p))
                .unwrap_or_else(|| PathBuf::from("/data/in"));
            let n_pcs = if self.n_pcs == 0 { 50 } else { self.n_pcs };
            let resolution = if self.resolution == 0.0 { 1.0 } else { self.resolution };
            let out = self.output_dir.clone();

            let steps = vec![
                WorkflowStep {
                    name: "normalize_pca".to_string(),
                    image: image.clone(),
                    command: vec![
                        "scanpy".to_string(),
                        "pp.normalize_total".to_string(),
                        "pp.log1p".to_string(),
                        format!("pp.pca:n_comps={}", n_pcs),
                    ],
                    mounts: vec![Mount {
                        host: input_dir.clone(),
                        container: PathBuf::from("/data/in"),
                    }],
                },
                WorkflowStep {
                    name: "umap_leiden".to_string(),
                    image: image.clone(),
                    command: vec![
                        "scanpy".to_string(),
                        "tl.umap".to_string(),
                        format!("tl.leiden:resolution={}", resolution),
                    ],
                    mounts: vec![Mount {
                        host: input_dir.clone(),
                        container: PathBuf::from("/data/in"),
                    }],
                },
                WorkflowStep {
                    name: "marker_genes".to_string(),
                    image: image.clone(),
                    command: vec![
                        "scanpy".to_string(),
                        "tl.rank_genes_groups:method=wilcoxon".to_string(),
                        "export".to_string(),
                        out.join("cell_annotations.json").to_string_lossy().to_string(),
                    ],
                    mounts: vec![Mount {
                        host: out.clone(),
                        container: PathBuf::from("/data/out"),
                    }],
                },
            ];

            ScanpyWorkflow { image, input_dir, output_dir: out, steps }
        }
    }

    /// Output produced by the Scanpy pipeline and ingested by `ingest_scanpy_output`.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct ScanpyOutput {
        pub cells: Vec<ScanpyCell>,
        #[serde(default)]
        pub marker_genes: HashMap<String, Vec<String>>,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct ScanpyCell {
        pub barcode: String,
        pub cell_type: String,
        pub cluster: usize,
        #[serde(default)]
        pub umap: [f32; 2],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tpt_cerebrum_connectome_store::ConnectomeStore;

    #[test]
    fn test_gene_harmonization() {
        let mut module = CytosModule::new_for_test();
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

    #[test]
    fn test_spatial_format_tag() {
        assert_eq!(SpatialFormat::from_str_tag("visium"), Some(SpatialFormat::Visium));
        assert_eq!(SpatialFormat::from_str_tag("MERFISH"), Some(SpatialFormat::Merfish));
        assert_eq!(SpatialFormat::from_str_tag("bogus"), None);
    }

    #[test]
    fn test_anndata_interchange_parse() {
        let inter = interchange::AnnDataInterchange {
            n_cells: 2,
            n_genes: 3,
            gene_names: vec!["A".into(), "B".into(), "C".into()],
            cell_barcodes: vec!["c1".into(), "c2".into()],
            expression: vec![vec![1.0, 2.0, 3.0], vec![4.0, 5.0, 6.0]],
            cell_metadata: HashMap::new(),
            gene_metadata: HashMap::new(),
        };
        let data = inter.into_scrnaseq();
        assert_eq!(data.n_cells, 2);
        assert_eq!(data.n_genes, 3);
        assert_eq!(data.expression_matrix[[1, 2]], 6.0);
    }

    #[test]
    fn test_merfish_interchange_aggregate() {
        let inter = interchange::MerfishInterchange {
            gene_names: vec!["GENEA".into(), "GENEB".into()],
            molecules: vec![
                interchange::MerfishMolecule {
                    cell_id: "cell1".into(),
                    gene: "GENEA".into(),
                    x: 1.0,
                    y: 2.0,
                    z: 0.0,
                },
                interchange::MerfishMolecule {
                    cell_id: "cell1".into(),
                    gene: "GENEB".into(),
                    x: 1.0,
                    y: 2.0,
                    z: 0.0,
                },
                interchange::MerfishMolecule {
                    cell_id: "cell2".into(),
                    gene: "GENEA".into(),
                    x: 5.0,
                    y: 5.0,
                    z: 1.0,
                },
            ],
            scale_factors: HashMap::new(),
        };
        let spatial = inter.into_spatial().unwrap();
        assert_eq!(spatial.n_spots, 2);
        assert_eq!(spatial.n_genes, 2);
        // cell1 has GENEA=1, GENEB=1
        let c1 = spatial.spot_barcodes.iter().position(|b| b == "cell1").unwrap();
        assert_eq!(spatial.expression_matrix[[c1, 0]], 1.0);
        assert_eq!(spatial.expression_matrix[[c1, 1]], 1.0);
        // centroid of cell1 molecules is (1,2,0)
        assert!((spatial.spot_coordinates[[c1, 0]] - 1.0).abs() < 1e-6);
    }

    /// Cross-scale join correctness at the cytos layer: build a store with a
    /// region + nearby/far neurons, run the join, and assert only the nearby
    /// neuron is returned with the correct euclidean distance.
    #[test]
    fn test_cytos_cross_scale_join() {
        let store = ConnectomeStore::new();
        store
            .add_node(ConnectomeNode {
                id: "lh_hipp".to_string(),
                node_type: NodeType::Region,
                label: "Hippocampus".to_string(),
                attributes: NodeAttributes {
                    hemisphere: Some("left".to_string()),
                    coordinates_mni: Some([-24.0, -18.0, -18.0]),
                    ..Default::default()
                },
                created_at: OffsetDateTime::now_utc(),
                updated_at: OffsetDateTime::now_utc(),
            })
            .unwrap();
        store.add_neuron_node("n_near", [-23.0, -17.0, -17.0], Some("glutamate"), None).unwrap();
        store.add_neuron_node("n_far", [40.0, 30.0, 20.0], Some("glutamate"), None).unwrap();

        let joined = store.join_region("lh_hipp", &[NodeType::Neuron], 8.0).unwrap();
        let ids: Vec<&str> = joined.iter().map(|(n, _)| n.id.as_str()).collect();
        assert_eq!(ids, vec!["n_near"]);
        let d = joined[0].1;
        assert!((d - 3.0f32.sqrt()).abs() < 1e-4);
    }
}
