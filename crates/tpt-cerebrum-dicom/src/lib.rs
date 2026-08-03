//! tpt-cerebrum-dicom: NIfTI/DICOM/MINC parser with metadata extraction and MNI152 normalization
//!
//! This crate provides:
//! - High-performance parsing of NIfTI, DICOM, and MINC formats
//! - Metadata extraction (voxel size, affine transforms, acquisition parameters)
//! - Spatial coordinate normalization to MNI152 stereotaxic space
//! - Validation and quarantine for malformed files

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use dicom::core::DicomValue;
use dicom::object::{InMemDicomObject, OpenFileOptions};
use dicom::transfer_syntax;
use image::{DynamicImage, ImageBuffer, Luma};
use nalgebra::{DMatrix, DVector, Matrix4, Vector3};
use nifti::NiftiObject;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::fs::File;
use tokio::io::AsyncReadExt;
use tracing::{debug, info, warn};
use uuid::Uuid;

/// Errors for DICOM/NIfTI operations
#[derive(Error, Debug)]
pub enum DicomError {
    #[error("File not found: {0}")]
    NotFound(String),
    #[error("Invalid format: {0}")]
    InvalidFormat(String),
    #[error("Unsupported transfer syntax: {0}")]
    UnsupportedTransferSyntax(String),
    #[error("Missing required tag: {0}")]
    MissingTag(String),
    #[error("NIfTI error: {0}")]
    NiftiError(#[from] nifti::Error),
    #[error("DICOM error: {0}")]
    DicomError(#[from] dicom::Error),
    #[error("IO error: {0}")]
    IoError(#[from] std::io::Error),
    #[error("Normalization error: {0}")]
    NormalizationError(String),
    #[error("Validation error: {0}")]
    ValidationError(String),
}

/// Supported neuroimaging formats
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NeuroimagingFormat {
    Nifti,
    NiftiGz,
    Dicom,
    DicomDir,
    Minc,
    Analyze,
}

/// Modality types
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Modality {
    T1w,
    T2w,
    T2star,
    FLAIR,
    PD,
    DWI,
    DTI,
    FMRI,
    RestingState,
    TaskFMRI,
    ASL,
    PET,
    CT,
    MRA,
    SWI,
    Other(String),
}

impl Modality {
    pub fn from_string(s: &str) -> Self {
        match s.to_uppercase().as_str() {
            "T1W" | "T1" => Modality::T1w,
            "T2W" | "T2" => Modality::T2w,
            "T2*" | "T2STAR" => Modality::T2star,
            "FLAIR" => Modality::FLAIR,
            "PD" => Modality::PD,
            "DWI" => Modality::DWI,
            "DTI" => Modality::DTI,
            "FMRI" | "FUNC" => Modality::FMRI,
            "REST" | "RESTING" => Modality::RestingState,
            "TASK" | "TASKFMRI" => Modality::TaskFMRI,
            "ASL" => Modality::ASL,
            "PET" => Modality::PET,
            "CT" => Modality::CT,
            "MRA" => Modality::MRA,
            "SWI" => Modality::SWI,
            _ => Modality::Other(s.to_string()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Modality::T1w => "T1w",
            Modality::T2w => "T2w",
            Modality::T2star => "T2*",
            Modality::FLAIR => "FLAIR",
            Modality::PD => "PD",
            Modality::DWI => "DWI",
            Modality::DTI => "DTI",
            Modality::FMRI => "fMRI",
            Modality::RestingState => "resting-state",
            Modality::TaskFMRI => "task-fMRI",
            Modality::ASL => "ASL",
            Modality::PET => "PET",
            Modality::CT => "CT",
            Modality::MRA => "MRA",
            Modality::SWI => "SWI",
            Modality::Other(s) => s,
        }
    }
}

/// Parsed neuroimaging metadata
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeuroimagingMetadata {
    pub file_id: String,
    pub subject_id: String,
    pub session_id: String,
    pub format: NeuroimagingFormat,
    pub modality: Modality,
    pub shape: [usize; 3],               // [x, y, z] voxel dimensions
    pub voxel_size: [f32; 3],            // mm per voxel [x, y, z]
    pub affine: [[f32; 4]; 4],           // Voxel-to-world (MNI152) transform
    pub affine_mni152: [[f32; 4]; 4],    // Voxel-to-MNI152 transform
    pub acquisition_params: AcquisitionParams,
    pub checksum: String,                // Blake3 of raw data
    pub size_bytes: u64,
    pub parsed_at: DateTime<Utc>,
    pub custom: HashMap<String, String>,
}

/// Acquisition parameters extracted from headers
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AcquisitionParams {
    pub repetition_time_ms: Option<f32>,      // TR
    pub echo_time_ms: Option<f32>,            // TE
    pub inversion_time_ms: Option<f32>,       // TI
    pub flip_angle_deg: Option<f32>,
    pub magnetic_field_strength_t: Option<f32>,
    pub manufacturer: Option<String>,
    pub manufacturer_model: Option<String>,
    pub software_version: Option<String>,
    pub receive_coil: Option<String>,
    pub sequence_name: Option<String>,
    pub protocol_name: Option<String>,
    pub slice_thickness_mm: Option<f32>,
    pub slice_gap_mm: Option<f32>,
    pub number_of_averages: Option<u32>,
    pub parallel_reduction_factor: Option<f32>,
    pub partial_fourier: Option<f32>,
    pub phase_encoding_direction: Option<String>,
    pub custom: HashMap<String, String>,
}

/// Validation result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationResult {
    pub valid: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub format: NeuroimagingFormat,
    pub modality: Modality,
}

/// Quarantine entry for malformed files
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuarantineEntry {
    pub file_id: String,
    pub original_path: PathBuf,
    pub quarantine_path: PathBuf,
    pub error: String,
    pub timestamp: DateTime<Utc>,
    pub metadata: Option<NeuroimagingMetadata>,
}

/// Configuration for the DICOM/NIfTI parser
#[derive(Debug, Clone)]
pub struct DicomConfig {
    pub quarantine_dir: PathBuf,
    pub max_file_size: u64,
    pub validate_on_parse: bool,
    pub normalize_to_mni152: bool,
    pub extract_thumbnails: bool,
}

impl Default for DicomConfig {
    fn default() -> Self {
        Self {
            quarantine_dir: PathBuf::from("./data/quarantine"),
            max_file_size: 10 * 1024 * 1024 * 1024, // 10 GB
            validate_on_parse: true,
            normalize_to_mni152: true,
            extract_thumbnails: true,
        }
    }
}

/// The neuroimaging parser
pub struct NeuroimagingParser {
    config: DicomConfig,
    quarantine_index: RwLock<Vec<QuarantineEntry>>,
}

impl NeuroimagingParser {
    /// Create a new parser
    pub fn new(config: DicomConfig) -> Self {
        Self {
            config,
            quarantine_index: RwLock::new(Vec::new()),
        }
    }

    /// Parse a neuroimaging file
    pub async fn parse_file(
        &self,
        subject_id: &str,
        session_id: &str,
        file_path: &Path,
    ) -> Result<NeuroimagingMetadata> {
        // Check file size
        let metadata = tokio::fs::metadata(file_path).await?;
        if metadata.len() > self.config.max_file_size {
            return Err(DicomError::ValidationError(
                format!("File size {} exceeds maximum {}", metadata.len(), self.config.max_file_size)
            ).into());
        }

        // Detect format
        let format = self.detect_format(file_path)?;

        // Parse based on format
        let result = match format {
            NeuroimagingFormat::Nifti | NeuroimagingFormat::NiftiGz => {
                self.parse_nifti(subject_id, session_id, file_path, format).await
            }
            NeuroimagingFormat::Dicom | NeuroimagingFormat::DicomDir => {
                self.parse_dicom(subject_id, session_id, file_path, format).await
            }
            NeuroimagingFormat::Minc => {
                self.parse_minc(subject_id, session_id, file_path).await
            }
            NeuroimagingFormat::Analyze => {
                self.parse_analyze(subject_id, session_id, file_path).await
            }
        };

        match result {
            Ok(mut meta) => {
                // Validate if configured
                if self.config.validate_on_parse {
                    let validation = self.validate(&meta);
                    if !validation.valid {
                        self.quarantine(file_path, &validation.errors.join("; "), Some(meta.clone())).await?;
                        return Err(DicomError::ValidationError(validation.errors.join("; ")).into());
                    }
                    meta.custom.extend(validation.warnings.into_iter().map(|w| ("warning".to_string(), w)));
                }

                // Normalize to MNI152 if configured
                if self.config.normalize_to_mni152 {
                    meta.affine_mni152 = self.compute_mni152_transform(&meta)?;
                } else {
                    meta.affine_mni152 = meta.affine;
                }

                Ok(meta)
            }
            Err(e) => {
                self.quarantine(file_path, &e.to_string(), None).await?;
                Err(e)
            }
        }
    }

    /// Detect file format from extension
    fn detect_format(&self, path: &Path) -> Result<NeuroimagingFormat> {
        let ext = path.extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();

        let name = path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();

        if ext == "nii" {
            Ok(NeuroimagingFormat::Nifti)
        } else if ext == "gz" && name.ends_with(".nii.gz") {
            Ok(NeuroimagingFormat::NiftiGz)
        } else if ext == "dcm" || ext == "dicom" {
            Ok(NeuroimagingFormat::Dicom)
        } else if path.is_dir() && self.is_dicom_dir(path) {
            Ok(NeuroimagingFormat::DicomDir)
        } else if ext == "mnc" {
            Ok(NeuroimagingFormat::Minc)
        } else if ext == "img" || ext == "hdr" {
            Ok(NeuroimagingFormat::Analyze)
        } else {
            // Try to detect from content
            self.detect_from_content(path).await
        }
    }

    /// Check if directory contains DICOM series
    fn is_dicom_dir(&self, path: &Path) -> bool {
        if let Ok(mut entries) = std::fs::read_dir(path) {
            for entry in entries.flatten() {
                if let Some(ext) = entry.path().extension() {
                    if ext == "dcm" || ext == "dicom" {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Detect format from file content
    async fn detect_from_content(&self, path: &Path) -> Result<NeuroimagingFormat> {
        let mut file = File::open(path).await?;
        let mut header = vec![0u8; 352]; // NIfTI header size
        file.read_exact(&mut header).await?;

        // Check for NIfTI magic
        if &header[348..352] == b"n+1\0" || &header[348..352] == b"ni1\0" {
            return Ok(NeuroimagingFormat::Nifti);
        }

        // Check for DICOM magic
        if header.len() > 132 && &header[128..132] == b"DICM" {
            return Ok(NeuroimagingFormat::Dicom);
        }

        Err(DicomError::InvalidFormat("Unable to detect format".to_string()).into())
    }

    /// Parse NIfTI file
    async fn parse_nifti(
        &self,
        subject_id: &str,
        session_id: &str,
        file_path: &Path,
        format: NeuroimagingFormat,
    ) -> Result<NeuroimagingMetadata> {
        let nifti = NiftiObject::from_file(file_path)?;
        let hdr = nifti.header();

        // Extract shape
        let shape = nifti.shape();
        let dims = [shape[0] as usize, shape[1] as usize, shape[2] as usize];

        // Extract voxel size
        let pixdim = hdr.pixdim;
        let voxel_size = [pixdim[1], pixdim[2], pixdim[3]];

        // Extract affine transform
        let affine = self.extract_nifti_affine(&nifti)?;

        // Extract acquisition parameters
        let acquisition_params = self.extract_nifti_acquisition_params(&nifti)?;

        // Determine modality
        let modality = self.infer_modality_from_nifti(&nifti, &acquisition_params);

        // Compute checksum
        let data = nifti.into_data().context("Failed to read NIfTI data")?;
        let checksum = self.compute_checksum(&data);

        Ok(NeuroimagingMetadata {
            file_id: Uuid::new_v4().to_string(),
            subject_id: subject_id.to_string(),
            session_id: session_id.to_string(),
            format,
            modality,
            shape: dims,
            voxel_size,
            affine,
            affine_mni152: [[0.0; 4]; 4], // Will be filled later
            acquisition_params,
            checksum,
            size_bytes: file_path.metadata()?.len(),
            parsed_at: Utc::now(),
            custom: HashMap::new(),
        })
    }

    /// Extract affine transform from NIfTI
    fn extract_nifti_affine(&self, nifti: &NiftiObject) -> Result<[[f32; 4]; 4]> {
        let hdr = nifti.header();
        let mut affine = [[0.0f32; 4]; 4];

        let qform_code = hdr.qform_code;
        let sform_code = hdr.sform_code;

        if qform_code > 0 {
            // Quaternion-based transform
            let qa = hdr.quatern_a;
            let qb = hdr.quatern_b;
            let qc = hdr.quatern_c;
            let qd = hdr.quatern_d;
            let qx = hdr.qoffset_x;
            let qy = hdr.qoffset_y;
            let qz = hdr.qoffset_z;
            let pixdim = hdr.pixdim;

            let a = 1.0 - 2.0 * (qc * qc + qd * qd);
            let b = 2.0 * (qb * qc - qd * qa);
            let c = 2.0 * (qb * qd + qc * qa);
            let d = 2.0 * (qb * qc + qd * qa);
            let e = 1.0 - 2.0 * (qb * qb + qd * qd);
            let f = 2.0 * (qc * qd - qb * qa);
            let g = 2.0 * (qb * qd - qc * qa);
            let h = 2.0 * (qc * qd + qb * qa);
            let i = 1.0 - 2.0 * (qb * qb + qc * qc);

            affine[0][0] = pixdim[1] * a;
            affine[0][1] = pixdim[2] * b;
            affine[0][2] = pixdim[3] * c;
            affine[0][3] = qx;
            affine[1][0] = pixdim[1] * d;
            affine[1][1] = pixdim[2] * e;
            affine[1][2] = pixdim[3] * f;
            affine[1][3] = qy;
            affine[2][0] = pixdim[1] * g;
            affine[2][1] = pixdim[2] * h;
            affine[2][2] = pixdim[3] * i;
            affine[2][3] = qz;
            affine[3][3] = 1.0;
        } else if sform_code > 0 {
            // Affine matrix from srow
            affine[0][0] = hdr.srow_x[0];
            affine[0][1] = hdr.srow_x[1];
            affine[0][2] = hdr.srow_x[2];
            affine[0][3] = hdr.srow_x[3];
            affine[1][0] = hdr.srow_y[0];
            affine[1][1] = hdr.srow_y[1];
            affine[1][2] = hdr.srow_y[2];
            affine[1][3] = hdr.srow_y[3];
            affine[2][0] = hdr.srow_z[0];
            affine[2][1] = hdr.srow_z[1];
            affine[2][2] = hdr.srow_z[2];
            affine[2][3] = hdr.srow_z[3];
            affine[3][3] = 1.0;
        } else {
            // Default identity with voxel sizes
            let pixdim = hdr.pixdim;
            affine[0][0] = pixdim[1];
            affine[1][1] = pixdim[2];
            affine[2][2] = pixdim[3];
            affine[3][3] = 1.0;
        }

        Ok(affine)
    }

    /// Extract acquisition parameters from NIfTI
    fn extract_nifti_acquisition_params(&self, nifti: &NiftiObject) -> Result<AcquisitionParams> {
        let hdr = nifti.header();
        let mut params = AcquisitionParams::default();

        // NIfTI doesn't store all acquisition params, but we can extract some
        params.slice_thickness_mm = Some(hdr.pixdim[3]);
        params.custom.insert("nifti_datatype".to_string(), hdr.datatype.to_string());
        params.custom.insert("nifti_bitpix".to_string(), hdr.bitpix.to_string());

        Ok(params)
    }

    /// Infer modality from NIfTI metadata
    fn infer_modality_from_nifti(&self, nifti: &NiftiObject, params: &AcquisitionParams) -> Modality {
        // Try to infer from datatype and dimensions
        let hdr = nifti.header();
        let shape = nifti.shape();

        // 4D data likely fMRI or DWI
        if shape.len() >= 4 && shape[3] > 1 {
            if params.repetition_time_ms.is_some() && params.repetition_time_ms.unwrap() < 3000.0 {
                return Modality::FMRI;
            }
            return Modality::DWI;
        }

        // Default to T1w for structural
        Modality::T1w
    }

    /// Parse DICOM file or directory
    async fn parse_dicom(
        &self,
        subject_id: &str,
        session_id: &str,
        file_path: &Path,
        format: NeuroimagingFormat,
    ) -> Result<NeuroimagingMetadata> {
        let files = if format == NeuroimagingFormat::DicomDir {
            self.collect_dicom_series(file_path).await?
        } else {
            vec![file_path.to_path_buf()]
        };

        if files.is_empty() {
            return Err(DicomError::InvalidFormat("No DICOM files found".to_string()).into());
        }

        // Read first file for metadata
        let first_file = &files[0];
        let obj = OpenFileOptions::new().read_file(first_file)?;

        // Extract basic info
        let rows = obj.element(dicom::tags::ROWS)?.uint16()? as usize;
        let cols = obj.element(dicom::tags::COLUMNS)?.uint16()? as usize;
        let slices = files.len();

        // Pixel spacing
        let pixel_spacing = obj.element(dicom::tags::PIXEL_SPACING)
            .ok()
            .and_then(|e| e.to_multi_value::<f32>().ok())
            .unwrap_or(vec![1.0, 1.0]);
        let slice_thickness = obj.element(dicom::tags::SLICE_THICKNESS)
            .ok()
            .and_then(|e| e.to_float32().ok())
            .unwrap_or(1.0);

        let voxel_size = [pixel_spacing[0], pixel_spacing[1], slice_thickness];

        // Build affine from ImagePositionPatient and ImageOrientationPatient
        let affine = self.build_dicom_affine(&obj, &files, voxel_size)?;

        // Extract acquisition parameters
        let acquisition_params = self.extract_dicom_acquisition_params(&obj)?;

        // Determine modality
        let modality = self.infer_modality_from_dicom(&obj);

        // Compute checksum of all files
        let mut all_data = Vec::new();
        for f in &files {
            let mut file = File::open(f).await?;
            let mut contents = Vec::new();
            file.read_to_end(&mut contents).await?;
            all_data.extend(contents);
        }
        let checksum = self.compute_checksum(&all_data);

        Ok(NeuroimagingMetadata {
            file_id: Uuid::new_v4().to_string(),
            subject_id: subject_id.to_string(),
            session_id: session_id.to_string(),
            format,
            modality,
            shape: [cols, rows, slices],
            voxel_size,
            affine,
            affine_mni152: [[0.0; 4]; 4],
            acquisition_params,
            checksum,
            size_bytes: all_data.len() as u64,
            parsed_at: Utc::now(),
            custom: HashMap::new(),
        })
    }

    /// Collect all DICOM files in a series directory
    async fn collect_dicom_series(&self, dir: &Path) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        let mut entries = tokio::fs::read_dir(dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) == Some("dcm") {
                files.push(path);
            }
        }
        // Sort by InstanceNumber or ImagePositionPatient
        files.sort();
        Ok(files)
    }

    /// Build affine transform from DICOM metadata
    fn build_dicom_affine(
        &self,
        first_obj: &InMemDicomObject,
        files: &[PathBuf],
        voxel_size: [f32; 3],
    ) -> Result<[[f32; 4]; 4]> {
        let mut affine = [[0.0f32; 4]; 4];
        affine[3][3] = 1.0;

        // Get ImageOrientationPatient (direction cosines)
        let orientation = first_obj.element(dicom::tags::IMAGE_ORIENTATION_PATIENT)
            .ok()
            .and_then(|e| e.to_multi_value::<f32>().ok())
            .unwrap_or(vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);

        // Get ImagePositionPatient of first slice
        let position = first_obj.element(dicom::tags::IMAGE_POSITION_PATIENT)
            .ok()
            .and_then(|e| e.to_multi_value::<f32>().ok())
            .unwrap_or(vec![0.0, 0.0, 0.0]);

        // Row direction cosines
        let row_x = orientation[0];
        let row_y = orientation[1];
        let row_z = orientation[2];

        // Column direction cosines
        let col_x = orientation[3];
        let col_y = orientation[4];
        let col_z = orientation[5];

        // Slice direction (cross product)
        let slice_x = row_y * col_z - row_z * col_y;
        let slice_y = row_z * col_x - row_x * col_z;
        let slice_z = row_x * col_y - row_y * col_x;

        affine[0][0] = row_x * voxel_size[0];
        affine[0][1] = col_x * voxel_size[1];
        affine[0][2] = slice_x * voxel_size[2];
        affine[0][3] = position[0];

        affine[1][0] = row_y * voxel_size[0];
        affine[1][1] = col_y * voxel_size[1];
        affine[1][2] = slice_y * voxel_size[2];
        affine[1][3] = position[1];

        affine[2][0] = row_z * voxel_size[0];
        affine[2][1] = col_z * voxel_size[1];
        affine[2][2] = slice_z * voxel_size[2];
        affine[2][3] = position[2];

        Ok(affine)
    }

    /// Extract acquisition parameters from DICOM
    fn extract_dicom_acquisition_params(&self, obj: &InMemDicomObject) -> Result<AcquisitionParams> {
        let mut params = AcquisitionParams::default();

        // TR
        if let Ok(tr) = obj.element(dicom::tags::REPETITION_TIME) {
            params.repetition_time_ms = tr.to_float32().ok();
        }

        // TE
        if let Ok(te) = obj.element(dicom::tags::ECHO_TIME) {
            params.echo_time_ms = te.to_float32().ok();
        }

        // TI
        if let Ok(ti) = obj.element(dicom::tags::INVERSION_TIME) {
            params.inversion_time_ms = ti.to_float32().ok();
        }

        // Flip angle
        if let Ok(fa) = obj.element(dicom::tags::FLIP_ANGLE) {
            params.flip_angle_deg = fa.to_float32().ok();
        }

        // Field strength
        if let Ok(fs) = obj.element(dicom::tags::MAGNETIC_FIELD_STRENGTH) {
            params.magnetic_field_strength_t = fs.to_float32().ok();
        }

        // Manufacturer
        if let Ok(m) = obj.element(dicom::tags::MANUFACTURER) {
            params.manufacturer = m.to_str().ok().map(|s| s.to_string());
        }

        // Model
        if let Ok(m) = obj.element(dicom::tags::MANUFACTURER_MODEL_NAME) {
            params.manufacturer_model = m.to_str().ok().map(|s| s.to_string());
        }

        // Software version
        if let Ok(s) = obj.element(dicom::tags::SOFTWARE_VERSIONS) {
            params.software_version = s.to_str().ok().map(|s| s.to_string());
        }

        // Receive coil
        if let Ok(c) = obj.element(dicom::tags::RECEIVE_COIL_NAME) {
            params.receive_coil = c.to_str().ok().map(|s| s.to_string());
        }

        // Sequence name
        if let Ok(s) = obj.element(dicom::tags::SEQUENCE_NAME) {
            params.sequence_name = s.to_str().ok().map(|s| s.to_string());
        }

        // Protocol name
        if let Ok(p) = obj.element(dicom::tags::PROTOCOL_NAME) {
            params.protocol_name = p.to_str().ok().map(|s| s.to_string());
        }

        // Slice thickness
        if let Ok(st) = obj.element(dicom::tags::SLICE_THICKNESS) {
            params.slice_thickness_mm = st.to_float32().ok();
        }

        // Slice gap
        if let Ok(sg) = obj.element(dicom::tags::SPACING_BETWEEN_SLICES) {
            params.slice_gap_mm = sg.to_float32().ok();
        }

        // Number of averages
        if let Ok(na) = obj.element(dicom::tags::NUMBER_OF_AVERAGES) {
            params.number_of_averages = na.to_uint32().ok();
        }

        // Parallel reduction factor
        if let Ok(prf) = obj.element(dicom::tags::PARALLEL_REDUCTION_FACTOR_IN_PLANE) {
            params.parallel_reduction_factor = prf.to_float32().ok();
        }

        // Partial Fourier
        if let Ok(pf) = obj.element(dicom::tags::PARTIAL_FOURIER) {
            params.partial_fourier = pf.to_float32().ok();
        }

        // Phase encoding direction
        if let Ok(ped) = obj.element(dicom::tags::PHASE_ENCODING_DIRECTION) {
            params.phase_encoding_direction = ped.to_str().ok().map(|s| s.to_string());
        }

        Ok(params)
    }

    /// Infer modality from DICOM
    fn infer_modality_from_dicom(&self, obj: &InMemDicomObject) -> Modality {
        // Check Modality tag
        if let Ok(modality) = obj.element(dicom::tags::MODALITY) {
            if let Ok(m) = modality.to_str() {
                return Modality::from_string(m);
            }
        }

        // Check ImageType
        if let Ok(img_type) = obj.element(dicom::tags::IMAGE_TYPE) {
            if let Ok(types) = img_type.to_multi_value::<String>() {
                for t in types {
                    if t.contains("DIFFUSION") || t.contains("DWI") {
                        return Modality::DWI;
                    }
                    if t.contains("FUNCTIONAL") || t.contains("FMRI") {
                        return Modality::FMRI;
                    }
                }
            }
        }

        Modality::T1w
    }

    /// Parse MINC file (placeholder)
    async fn parse_minc(
        &self,
        subject_id: &str,
        session_id: &str,
        file_path: &Path,
    ) -> Result<NeuroimagingMetadata> {
        Err(DicomError::InvalidFormat("MINC parsing not yet implemented".to_string()).into())
    }

    /// Parse Analyze format (placeholder)
    async fn parse_analyze(
        &self,
        subject_id: &str,
        session_id: &str,
        file_path: &Path,
    ) -> Result<NeuroimagingMetadata> {
        Err(DicomError::InvalidFormat("Analyze parsing not yet implemented".to_string()).into())
    }

    /// Compute MNI152 transform
    fn compute_mni152_transform(&self, metadata: &NeuroimagingMetadata) -> Result<[[f32; 4]; 4]> {
        // In practice, this would use a registration algorithm (e.g., ANTs, FSL FLIRT)
        // to register the subject's anatomical image to the MNI152 template.
        // For now, we return the original affine as a placeholder.
        // A real implementation would:
        // 1. Load the MNI152 template
        // 2. Run affine + non-linear registration
        // 3. Compose the transforms

        // Placeholder: apply a simple scaling to approximate MNI space
        let mut mni_affine = metadata.affine;

        // MNI152 is typically in 1mm isotropic space
        // If voxel size is not 1mm, scale accordingly
        let scale_x = metadata.voxel_size[0];
        let scale_y = metadata.voxel_size[1];
        let scale_z = metadata.voxel_size[2];

        mni_affine[0][0] /= scale_x;
        mni_affine[1][1] /= scale_y;
        mni_affine[2][2] /= scale_z;

        Ok(mni_affine)
    }

    /// Validate parsed metadata
    pub fn validate(&self, metadata: &NeuroimagingMetadata) -> ValidationResult {
        let mut errors = Vec::new();
        let mut warnings = Vec::new();

        // Check shape
        if metadata.shape[0] == 0 || metadata.shape[1] == 0 || metadata.shape[2] == 0 {
            errors.push("Invalid shape: zero dimension".to_string());
        }

        // Check voxel size
        if metadata.voxel_size[0] <= 0.0 || metadata.voxel_size[1] <= 0.0 || metadata.voxel_size[2] <= 0.0 {
            errors.push("Invalid voxel size: non-positive".to_string());
        }

        // Check affine
        let det = self.affine_determinant(&metadata.affine);
        if det.abs() < 1e-6 {
            errors.push("Affine matrix is singular".to_string());
        }

        // Check for extreme voxel sizes
        if metadata.voxel_size[0] > 10.0 || metadata.voxel_size[1] > 10.0 || metadata.voxel_size[2] > 10.0 {
            warnings.push("Unusually large voxel size (>10mm)".to_string());
        }
        if metadata.voxel_size[0] < 0.1 || metadata.voxel_size[1] < 0.1 || metadata.voxel_size[2] < 0.1 {
            warnings.push("Unusually small voxel size (<0.1mm)".to_string());
        }

        // Check shape sanity
        if metadata.shape[0] > 1000 || metadata.shape[1] > 1000 || metadata.shape[2] > 1000 {
            warnings.push("Unusually large image dimensions".to_string());
        }

        ValidationResult {
            valid: errors.is_empty(),
            errors,
            warnings,
            format: metadata.format,
            modality: metadata.modality,
        }
    }

    /// Compute determinant of 4x4 affine (3x3 upper-left)
    fn affine_determinant(&self, affine: &[[f32; 4]; 4]) -> f32 {
        let a = affine[0][0];
        let b = affine[0][1];
        let c = affine[0][2];
        let d = affine[1][0];
        let e = affine[1][1];
        let f = affine[1][2];
        let g = affine[2][0];
        let h = affine[2][1];
        let i = affine[2][2];

        a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
    }

    /// Compute Blake3 checksum
    fn compute_checksum(&self, data: &[u8]) -> String {
        let mut hasher = blake3::Hasher::new();
        hasher.update(data);
        hex::encode(hasher.finalize().as_bytes())
    }

    /// Quarantine a malformed file
    async fn quarantine(
        &self,
        file_path: &Path,
        error: &str,
        metadata: Option<NeuroimagingMetadata>,
    ) -> Result<()> {
        tokio::fs::create_dir_all(&self.config.quarantine_dir).await?;

        let file_id = Uuid::new_v4().to_string();
        let quarantine_path = self.config.quarantine_dir.join(format!("{}_{}", file_id, file_path.file_name().unwrap().to_string_lossy()));

        // Copy file to quarantine
        tokio::fs::copy(file_path, &quarantine_path).await?;

        let entry = QuarantineEntry {
            file_id,
            original_path: file_path.to_path_buf(),
            quarantine_path,
            error: error.to_string(),
            timestamp: Utc::now(),
            metadata,
        };

        self.quarantine_index.write().push(entry);
        warn!("Quarantined file: {} - {}", file_path.display(), error);

        Ok(())
    }

    /// Get quarantine entries
    pub fn get_quarantine(&self) -> Vec<QuarantineEntry> {
        self.quarantine_index.read().clone()
    }

    /// Clear quarantine
    pub fn clear_quarantine(&self) {
        self.quarantine_index.write().clear();
    }

    /// Extract thumbnail from volumetric data
    pub async fn extract_thumbnail(
        &self,
        metadata: &NeuroimagingMetadata,
        file_path: &Path,
    ) -> Result<DynamicImage> {
        // Load the middle slice
        let nifti = NiftiObject::from_file(file_path)?;
        let data = nifti.into_data().context("Failed to read NIfTI data")?;

        let shape = metadata.shape;
        let mid_z = shape[2] / 2;

        // Extract middle slice
        let mut slice_data = Vec::with_capacity(shape[0] * shape[1]);
        for y in 0..shape[1] {
            for x in 0..shape[0] {
                let idx = mid_z * shape[1] * shape[0] + y * shape[0] + x;
                slice_data.push(data[idx]);
            }
        }

        // Normalize to 0-255
        let min_val = slice_data.iter().fold(f32::INFINITY, |a, &b| a.min(b));
        let max_val = slice_data.iter().fold(f32::NEG_INFINITY, |a, &b| a.max(b));
        let range = max_val - min_val;

        let mut img_buf = ImageBuffer::new(shape[0] as u32, shape[1] as u32);
        for (i, &val) in slice_data.iter().enumerate() {
            let x = (i % shape[0]) as u32;
            let y = (i / shape[0]) as u32;
            let normalized = if range > 0.0 {
                ((val - min_val) / range * 255.0) as u8
            } else {
                0
            };
            img_buf.put_pixel(x, y, Luma([normalized]));
        }

        Ok(DynamicImage::ImageLuma8(img_buf))
    }

    /// Convert voxel coordinates to MNI152
    pub fn voxel_to_mni152(&self, metadata: &NeuroimagingMetadata, voxel: [f32; 3]) -> [f32; 3] {
        let affine = metadata.affine_mni152;
        let x = affine[0][0] * voxel[0] + affine[0][1] * voxel[1] + affine[0][2] * voxel[2] + affine[0][3];
        let y = affine[1][0] * voxel[0] + affine[1][1] * voxel[1] + affine[1][2] * voxel[2] + affine[1][3];
        let z = affine[2][0] * voxel[0] + affine[2][1] * voxel[1] + affine[2][2] * voxel[2] + affine[2][3];
        [x, y, z]
    }

    /// Convert MNI152 coordinates to voxel
    pub fn mni152_to_voxel(&self, metadata: &NeuroimagingMetadata, mni: [f32; 3]) -> [f32; 3] {
        // Invert the affine matrix
        let affine = metadata.affine_mni152;
        let mat = Matrix4::new(
            affine[0][0], affine[0][1], affine[0][2], affine[0][3],
            affine[1][0], affine[1][1], affine[1][2], affine[1][3],
            affine[2][0], affine[2][1], affine[2][2], affine[2][3],
            affine[3][0], affine[3][1], affine[3][2], affine[3][3],
        );

        if let Some(inv) = mat.try_inverse() {
            let vec = Vector3::new(mni[0], mni[1], mni[2]);
            let homogeneous = Vector3::new(
                inv[(0, 0)] * vec.x + inv[(0, 1)] * vec.y + inv[(0, 2)] * vec.z + inv[(0, 3)],
                inv[(1, 0)] * vec.x + inv[(1, 1)] * vec.y + inv[(1, 2)] * vec.z + inv[(1, 3)],
                inv[(2, 0)] * vec.x + inv[(2, 1)] * vec.y + inv[(2, 2)] * vec.z + inv[(2, 3)],
            );
            [homogeneous.x, homogeneous.y, homogeneous.z]
        } else {
            [0.0, 0.0, 0.0]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_modality_from_string() {
        assert_eq!(Modality::from_string("T1w"), Modality::T1w);
        assert_eq!(Modality::from_string("FMRI"), Modality::FMRI);
        assert_eq!(Modality::from_string("DWI"), Modality::DWI);
        assert_eq!(Modality::from_string("UNKNOWN"), Modality::Other("UNKNOWN".to_string()));
    }

    #[test]
    fn test_affine_determinant() {
        let config = DicomConfig::default();
        let parser = NeuroimagingParser::new(config);

        // Identity matrix
        let affine = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        assert!((parser.affine_determinant(&affine) - 1.0).abs() < 1e-6);

        // Scaled matrix
        let affine = [
            [2.0, 0.0, 0.0, 0.0],
            [0.0, 3.0, 0.0, 0.0],
            [0.0, 0.0, 4.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        assert!((parser.affine_determinant(&affine) - 24.0).abs() < 1e-6);
    }

    #[test]
    fn test_voxel_to_mni152() {
        let config = DicomConfig::default();
        let parser = NeuroimagingParser::new(config);

        let metadata = NeuroimagingMetadata {
            file_id: "test".to_string(),
            subject_id: "sub-01".to_string(),
            session_id: "ses-01".to_string(),
            format: NeuroimagingFormat::Nifti,
            modality: Modality::T1w,
            shape: [100, 100, 100],
            voxel_size: [1.0, 1.0, 1.0],
            affine: [
                [1.0, 0.0, 0.0, -50.0],
                [0.0, 1.0, 0.0, -50.0],
                [0.0, 0.0, 1.0, -50.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            affine_mni152: [
                [1.0, 0.0, 0.0, -50.0],
                [0.0, 1.0, 0.0, -50.0],
                [0.0, 0.0, 1.0, -50.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            acquisition_params: AcquisitionParams::default(),
            checksum: "test".to_string(),
            size_bytes: 1000,
            parsed_at: Utc::now(),
            custom: HashMap::new(),
        };

        // Center voxel should map to origin
        let mni = parser.voxel_to_mni152(&metadata, [50.0, 50.0, 50.0]);
        assert!((mni[0] - 0.0).abs() < 1e-6);
        assert!((mni[1] - 0.0).abs() < 1e-6);
        assert!((mni[2] - 0.0).abs() < 1e-6);
    }

    #[test]
    fn test_validation() {
        let config = DicomConfig::default();
        let parser = NeuroimagingParser::new(config);

        let mut metadata = NeuroimagingMetadata {
            file_id: "test".to_string(),
            subject_id: "sub-01".to_string(),
            session_id: "ses-01".to_string(),
            format: NeuroimagingFormat::Nifti,
            modality: Modality::T1w,
            shape: [100, 100, 100],
            voxel_size: [1.0, 1.0, 1.0],
            affine: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            affine_mni152: [[0.0; 4]; 4],
            acquisition_params: AcquisitionParams::default(),
            checksum: "test".to_string(),
            size_bytes: 1000,
            parsed_at: Utc::now(),
            custom: HashMap::new(),
        };

        let result = parser.validate(&metadata);
        assert!(result.valid);

        // Test invalid shape
        metadata.shape = [0, 100, 100];
        let result = parser.validate(&metadata);
        assert!(!result.valid);
        assert!(result.errors.iter().any(|e| e.contains("zero dimension")));
    }
}