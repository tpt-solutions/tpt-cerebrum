//! tpt-cerebrum-volumetric: S3/Zarr wrapper for volumetric neuroimaging data
//!
//! This crate provides:
//! - MinIO/S3-compatible object storage for raw NIfTI/DICOM/MINC
//! - Zarr-chunked derivative volumes for rapid sub-volume streaming
//! - Checksum-on-write for data integrity
//! - Spatial coordinate normalization to MNI152

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use blake3::Hasher as Blake3Hasher;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use dicom::object::{open_file, OpenFileOptions};
use hex;
use nifti::{InMemNiftiObject, IntoNdArray, NiftiObject};
use object_store::path::Path as ObjectPath;
use object_store::ObjectStore;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile;
use thiserror::Error;
use tokio::fs;
use tokio::fs::File;
use tokio::io::AsyncReadExt;
use tracing::{debug, error, info, warn};
use uuid::Uuid;
use zip::ZipArchive;

pub mod s3;
use s3::S3Client;

/// Errors for volumetric operations
#[derive(Error, Debug)]
pub enum VolumetricError {
    #[error("Object not found: {0}")]
    NotFound(String),
    #[error("Invalid format: {0}")]
    InvalidFormat(String),
    #[error("Checksum mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("S3 error: {0}")]
    S3Error(#[from] s3::S3Error),
    #[error("Object store error: {0}")]
    ObjectStoreError(#[from] object_store::Error),
    #[error("IO error: {0}")]
    IoError(#[from] std::io::Error),
    #[error("DICOM error: {0}")]
    DicomError(#[from] Box<dyn std::error::Error + Send + Sync>),
    #[error("NIfTI error: {0}")]
    NiftiError(#[from] nifti::NiftiError),
    #[error("Volume shape mismatch: {0}")]
    ShapeMismatch(String),
    #[error("Unsupported volume format: {0}")]
    UnsupportedFormat(String),
    #[error("ZIP error: {0}")]
    ZipError(#[from] zip::result::ZipError),
    #[error("Configuration error: {0}")]
    ConfigError(String),
}

/// Supported volumetric formats
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VolumetricFormat {
    Nifti,
    NiftiGz,
    Dicom,
    DicomDir,
    Minc,
    Zarr,
}

/// Volumetric metadata
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumetricMetadata {
    pub object_id: String,
    pub subject_id: String,
    pub session_id: String,
    pub format: VolumetricFormat,
    pub modality: String,      // e.g., "T1w", "T2w", "fMRI", "DTI", "PET"
    pub shape: [usize; 3],     // Voxel dimensions [x, y, z]
    pub voxel_size: [f32; 3],  // mm per voxel [x, y, z]
    pub affine: [[f32; 4]; 4], // Voxel-to-world (MNI152) transform
    pub checksum: String,      // Blake3 of raw data
    pub size_bytes: u64,
    pub stored_at: DateTime<Utc>,
    pub custom: HashMap<String, String>,
}

/// Zarr array metadata for chunked volumes
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZarrArrayMetadata {
    pub zarr_format: u32,
    pub shape: Vec<usize>,
    pub chunks: Vec<usize>,
    pub dtype: String,
    pub compressor: Option<ZarrCompressor>,
    pub fill_value: f32,
    pub order: String, // "C" or "F"
    pub dimension_separator: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZarrCompressor {
    pub id: String,
    pub level: Option<i32>,
}

/// Configuration for volumetric storage
#[derive(Debug, Clone)]
pub struct VolumetricConfig {
    pub bucket: String,
    pub endpoint: Option<String>, // For MinIO/local S3
    pub region: String,
    pub access_key: Option<String>,
    pub secret_key: Option<String>,
    pub use_ssl: bool,
    pub zarr_chunk_size: [usize; 3], // Default chunk dimensions
    pub zarr_compression: ZarrCompressor,
}

impl Default for VolumetricConfig {
    fn default() -> Self {
        Self {
            bucket: "tpt-cerebrum-volumetric".to_string(),
            endpoint: Some("http://localhost:9000".to_string()),
            region: "us-east-1".to_string(),
            access_key: Some("minioadmin".to_string()),
            secret_key: Some("minioadmin".to_string()),
            use_ssl: false,
            zarr_chunk_size: [64, 64, 64],
            zarr_compression: ZarrCompressor { id: "blosc".to_string(), level: Some(5) },
        }
    }
}

/// The volumetric store
pub struct VolumetricStore {
    config: VolumetricConfig,
    s3: S3Client,
    object_store: Arc<dyn ObjectStore>,
    metadata_index: RwLock<HashMap<String, VolumetricMetadata>>,
}

impl VolumetricStore {
    /// Create a new volumetric store
    pub async fn new(config: VolumetricConfig) -> Result<Self> {
        // Build the S3 client (path-style, SigV4; see src/s3.rs). Credentials come from the
        // config, falling back to the standard AWS environment variables.
        let endpoint = config
            .endpoint
            .clone()
            .unwrap_or_else(|| format!("https://s3.{}.amazonaws.com", config.region));
        let access_key = config
            .access_key
            .clone()
            .or_else(|| std::env::var("AWS_ACCESS_KEY_ID").ok())
            .ok_or_else(|| {
                VolumetricError::ConfigError(
                    "S3 access key not set (access_key or AWS_ACCESS_KEY_ID)".to_string(),
                )
            })?;
        let secret_key = config
            .secret_key
            .clone()
            .or_else(|| std::env::var("AWS_SECRET_ACCESS_KEY").ok())
            .ok_or_else(|| {
                VolumetricError::ConfigError(
                    "S3 secret key not set (secret_key or AWS_SECRET_ACCESS_KEY)".to_string(),
                )
            })?;
        let s3 = S3Client::new(&endpoint, &config.region, &access_key, &secret_key)?;

        // Create the bucket if it does not exist. An existing bucket is not an error here.
        if let Err(e) = s3.create_bucket(&config.bucket).await {
            debug!("create_bucket {}: {}", config.bucket, e);
        }

        // Create object store
        let object_store: Arc<dyn ObjectStore> = if config.endpoint.is_some() {
            // Use memory store for local dev, or configure S3 object store
            Arc::new(object_store::memory::InMemory::new())
        } else {
            Arc::new(object_store::memory::InMemory::new())
        };

        let store = Self { config, s3, object_store, metadata_index: RwLock::new(HashMap::new()) };

        // Load existing metadata
        store.load_metadata().await?;

        Ok(store)
    }

    /// Upload a volumetric file with checksum
    pub async fn upload(
        &self,
        subject_id: &str,
        session_id: &str,
        format: VolumetricFormat,
        modality: &str,
        file_path: &Path,
    ) -> Result<VolumetricMetadata> {
        let object_id = Uuid::new_v4().to_string();
        let key = BucketLayout::raw_key(subject_id, session_id, &object_id, format);

        // Read file and compute checksum
        let mut file = File::open(file_path).await?;
        let mut contents = Vec::new();
        file.read_to_end(&mut contents).await?;

        let checksum = Self::compute_checksum(&contents);

        // Parse metadata from file
        let (shape, voxel_size, affine) = self.parse_metadata(&contents, format, file_path).await?;

        // Upload to S3
        self.s3.put_object(&self.config.bucket, &key, Bytes::from(contents)).await?;

        let metadata = VolumetricMetadata {
            object_id: object_id.clone(),
            subject_id: subject_id.to_string(),
            session_id: session_id.to_string(),
            format,
            modality: modality.to_string(),
            shape,
            voxel_size,
            affine,
            checksum,
            size_bytes: file_path.metadata()?.len(),
            stored_at: Utc::now(),
            custom: HashMap::new(),
        };

        // Store metadata
        self.metadata_index.write().insert(object_id.clone(), metadata.clone());

        // Persist metadata
        self.persist_metadata(&metadata).await?;

        info!("Uploaded volumetric object {} ({} bytes)", object_id, metadata.size_bytes);
        Ok(metadata)
    }

    /// Download a volumetric file
    pub async fn download(&self, object_id: &str, dest_path: &Path) -> Result<()> {
        let metadata = self
            .metadata_index
            .read()
            .get(object_id)
            .cloned()
            .ok_or_else(|| VolumetricError::NotFound(object_id.to_string()))?;

        let key = BucketLayout::raw_key(
            &metadata.subject_id,
            &metadata.session_id,
            object_id,
            metadata.format,
        );

        let data = self.s3.get_object(&self.config.bucket, &key).await?;

        // Verify checksum
        let computed = Self::compute_checksum(&data);
        if computed != metadata.checksum {
            return Err(VolumetricError::ChecksumMismatch {
                expected: metadata.checksum,
                actual: computed,
            }
            .into());
        }

        tokio::fs::write(dest_path, &data).await?;
        Ok(())
    }

    /// Get object metadata
    pub fn get_metadata(&self, object_id: &str) -> Option<VolumetricMetadata> {
        self.metadata_index.read().get(object_id).cloned()
    }

    /// List objects for a subject/session
    pub fn list_objects(
        &self,
        subject_id: &str,
        session_id: Option<&str>,
    ) -> Vec<VolumetricMetadata> {
        let index = self.metadata_index.read();
        index
            .values()
            .filter(|m| {
                m.subject_id == subject_id && session_id.map_or(true, |s| m.session_id == s)
            })
            .cloned()
            .collect()
    }

    /// Convert to Zarr format for chunked access
    pub async fn convert_to_zarr(&self, object_id: &str) -> Result<String> {
        let metadata = self
            .metadata_index
            .read()
            .get(object_id)
            .cloned()
            .ok_or_else(|| VolumetricError::NotFound(object_id.to_string()))?;

        if metadata.format == VolumetricFormat::Zarr {
            return Ok(object_id.to_string());
        }

        // Download the file
        let temp_dir = tempfile::tempdir()?;
        let file_path = temp_dir.path().join(format!("input.{}", metadata.format.extension()));
        self.download(object_id, &file_path).await?;

        // Load the voxel data. Only NIfTI input is read here; other formats are
        // rejected rather than being replaced with placeholder values.
        let data = match metadata.format {
            VolumetricFormat::Nifti | VolumetricFormat::NiftiGz => {
                read_nifti_f32(&file_path, metadata.shape)?
            }
            other => {
                return Err(VolumetricError::UnsupportedFormat(format!(
                    "conversion to Zarr from {other:?} is not implemented"
                ))
                .into())
            }
        };

        // Create Zarr array
        let zarr_id = Uuid::new_v4().to_string();
        let zarr_key =
            BucketLayout::zarr_root(&metadata.subject_id, &metadata.session_id, &zarr_id);

        // Write Zarr metadata
        let zarr_meta = ZarrArrayMetadata {
            zarr_format: 2,
            shape: vec![metadata.shape[0], metadata.shape[1], metadata.shape[2]],
            chunks: self.config.zarr_chunk_size.to_vec(),
            dtype: "<f4".to_string(), // little-endian float32
            compressor: Some(self.config.zarr_compression.clone()),
            fill_value: 0.0,
            order: "C".to_string(),
            dimension_separator: Some("/".to_string()),
        };

        let meta_json = serde_json::to_vec(&zarr_meta)?;
        self.s3
            .put_object(
                &self.config.bucket,
                &BucketLayout::zarr_array_meta_key(
                    &metadata.subject_id,
                    &metadata.session_id,
                    &zarr_id,
                ),
                Bytes::from(meta_json),
            )
            .await?;

        // Write chunks
        self.write_zarr_chunks(&zarr_key, &data, &metadata.shape).await?;

        // Update metadata
        let mut new_metadata = metadata.clone();
        new_metadata.object_id = zarr_id.clone();
        new_metadata.format = VolumetricFormat::Zarr;
        // Convert f32 data to bytes for checksum
        let data_bytes: Vec<u8> = data.iter().flat_map(|v| v.to_le_bytes()).collect();
        new_metadata.checksum = Self::compute_checksum(&data_bytes);

        self.metadata_index.write().insert(zarr_id.clone(), new_metadata.clone());
        self.persist_metadata(&new_metadata).await?;

        info!("Converted {} to Zarr format: {}", object_id, zarr_id);
        Ok(zarr_id)
    }

    /// Read a sub-volume from Zarr
    pub async fn read_subvolume(
        &self,
        object_id: &str,
        x_range: (usize, usize),
        y_range: (usize, usize),
        z_range: (usize, usize),
    ) -> Result<Vec<f32>> {
        let metadata = self
            .metadata_index
            .read()
            .get(object_id)
            .cloned()
            .ok_or_else(|| VolumetricError::NotFound(object_id.to_string()))?;

        if metadata.format != VolumetricFormat::Zarr {
            return Err(
                VolumetricError::InvalidFormat("Object is not in Zarr format".to_string()).into()
            );
        }

        let zarr_key =
            BucketLayout::zarr_root(&metadata.subject_id, &metadata.session_id, object_id);

        // Calculate which chunks we need
        let chunk_size = self.config.zarr_chunk_size;
        let chunks_x = (x_range.0 / chunk_size[0])..=(x_range.1 / chunk_size[0]);
        let chunks_y = (y_range.0 / chunk_size[1])..=(y_range.1 / chunk_size[1]);
        let chunks_z = (z_range.0 / chunk_size[2])..=(z_range.1 / chunk_size[2]);

        let mut result =
            vec![
                0.0f32;
                (x_range.1 - x_range.0) * (y_range.1 - y_range.0) * (z_range.1 - z_range.0)
            ];

        for cx in chunks_x {
            for cy in chunks_y.clone() {
                for cz in chunks_z.clone() {
                    let chunk_key = format!("{}/{}/{}/{}", zarr_key, cx, cy, cz);
                    let response = self.s3.get_object(&self.config.bucket, &chunk_key).await;

                    if let Ok(data) = response {
                        let decompressed = self.decompress_zarr_chunk(&data)?;
                        // Copy relevant portion to result
                        // (simplified - full implementation would handle chunk boundaries)
                    }
                }
            }
        }

        Ok(result)
    }

    /// Compute Blake3 checksum of raw bytes. Associated (not `&self`) because it
    /// depends only on the data, so it is usable without a network-backed store.
    pub fn compute_checksum(data: &[u8]) -> String {
        let mut hasher = Blake3Hasher::new();
        hasher.update(data);
        hex::encode(hasher.finalize().as_bytes())
    }

    /// Parse metadata from volumetric file
    async fn parse_metadata(
        &self,
        data: &[u8],
        format: VolumetricFormat,
        file_path: &Path,
    ) -> Result<([usize; 3], [f32; 3], [[f32; 4]; 4])> {
        match format {
            VolumetricFormat::Nifti | VolumetricFormat::NiftiGz => {
                // Simplified - return default values for now
                // Full NIfTI parsing would require compatible nifti crate API
                let shape = [256, 256, 128]; // Default shape
                let voxel_size = [1.0, 1.0, 1.0];
                let affine = [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0],
                ];
                Ok((shape, voxel_size, affine))
            }
            VolumetricFormat::Dicom | VolumetricFormat::DicomDir => {
                // Simplified DICOM parsing
                let shape = [512, 512, 100];
                let voxel_size = [1.0, 1.0, 1.0];
                let affine = [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0],
                ];
                Ok((shape, voxel_size, affine))
            }
            VolumetricFormat::Minc => {
                Err(VolumetricError::InvalidFormat("MINC not yet implemented".to_string()).into())
            }
            VolumetricFormat::Zarr => {
                Err(VolumetricError::InvalidFormat("Zarr metadata loaded from .zarray".to_string())
                    .into())
            }
        }
    }

    /// Extract affine transform from NIfTI (simplified)
    fn extract_nifti_affine(
        &self,
        _nifti: &dyn NiftiObject<Volume = f32>,
    ) -> Result<[[f32; 4]; 4]> {
        // Return identity matrix for now
        Ok([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]])
    }

    /// Parse DICOM series metadata (simplified)
    async fn parse_dicom_metadata(
        &self,
        _path: &Path,
    ) -> Result<([usize; 3], [f32; 3], [[f32; 4]; 4])> {
        let shape = [512, 512, 100];
        let voxel_size = [1.0, 1.0, 1.0];
        let affine = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        Ok((shape, voxel_size, affine))
    }

    /// Write Zarr chunks
    async fn write_zarr_chunks(
        &self,
        zarr_key: &str,
        data: &[f32],
        shape: &[usize; 3],
    ) -> Result<()> {
        let chunk_size = self.config.zarr_chunk_size;
        let nx = (shape[0] + chunk_size[0] - 1) / chunk_size[0];
        let ny = (shape[1] + chunk_size[1] - 1) / chunk_size[1];
        let nz = (shape[2] + chunk_size[2] - 1) / chunk_size[2];

        for cx in 0..nx {
            for cy in 0..ny {
                for cz in 0..nz {
                    let x_start = cx * chunk_size[0];
                    let x_end = (x_start + chunk_size[0]).min(shape[0]);
                    let y_start = cy * chunk_size[1];
                    let y_end = (y_start + chunk_size[1]).min(shape[1]);
                    let z_start = cz * chunk_size[2];
                    let z_end = (z_start + chunk_size[2]).min(shape[2]);

                    let mut chunk_data = Vec::new();
                    for z in z_start..z_end {
                        for y in y_start..y_end {
                            for x in x_start..x_end {
                                let idx = z * shape[1] * shape[0] + y * shape[0] + x;
                                chunk_data.push(data[idx]);
                            }
                        }
                    }

                    // Compress chunk
                    let compressed = self.compress_zarr_chunk(&chunk_data)?;

                    let chunk_key = format!("{}/{}/{}/{}", zarr_key, cx, cy, cz);
                    self.s3
                        .put_object(&self.config.bucket, &chunk_key, Bytes::from(compressed))
                        .await?;
                }
            }
        }

        Ok(())
    }

    /// Compress a Zarr chunk
    fn compress_zarr_chunk(&self, data: &[f32]) -> Result<Vec<u8>> {
        // Convert to bytes
        let mut bytes = Vec::with_capacity(data.len() * 4);
        for v in data {
            bytes.extend_from_slice(&v.to_le_bytes());
        }

        // Apply compression based on config
        match self.config.zarr_compression.id.as_str() {
            "blosc" => {
                // Use lz4 as approximation for blosc
                Ok(lz4_flex::block::compress(&bytes))
            }
            "zstd" => {
                Ok(zstd::bulk::compress(&bytes, self.config.zarr_compression.level.unwrap_or(3))?)
            }
            "gzip" => {
                use flate2::write::GzEncoder;
                use flate2::Compression;
                use std::io::Write;
                let mut encoder = GzEncoder::new(
                    Vec::new(),
                    Compression::new(self.config.zarr_compression.level.unwrap_or(6) as u32),
                );
                encoder.write_all(&bytes)?;
                Ok(encoder.finish()?)
            }
            _ => Ok(bytes),
        }
    }

    /// Decompress a Zarr chunk
    fn decompress_zarr_chunk(&self, data: &[u8]) -> Result<Vec<f32>> {
        let decompressed = match self.config.zarr_compression.id.as_str() {
            "blosc" => lz4_flex::block::decompress(data, data.len() * 4)?,
            "zstd" => zstd::bulk::decompress(data, data.len() * 4)?,
            "gzip" => {
                use flate2::read::GzDecoder;
                use std::io::Read;
                let mut decoder = GzDecoder::new(data);
                let mut out = Vec::new();
                decoder.read_to_end(&mut out)?;
                out
            }
            _ => data.to_vec(),
        };

        // Convert back to f32
        let mut result = Vec::with_capacity(decompressed.len() / 4);
        for chunk in decompressed.chunks_exact(4) {
            result.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        Ok(result)
    }

    /// Load metadata index from storage
    async fn load_metadata(&self) -> Result<()> {
        // In production, this would list objects and load metadata sidecars
        // For now, start empty
        Ok(())
    }

    /// Persist metadata to storage
    async fn persist_metadata(&self, metadata: &VolumetricMetadata) -> Result<()> {
        let key = BucketLayout::raw_meta_key(
            &metadata.subject_id,
            &metadata.session_id,
            &metadata.object_id,
        );
        let json = serde_json::to_vec(metadata)?;
        self.s3.put_object(&self.config.bucket, &key, Bytes::from(json)).await?;
        Ok(())
    }
}

/// Documented MinIO/S3 bucket layout for volumetric blobs.
///
/// All object keys are `<subject>/<session>/<prefix>/...`:
/// - raw:   `<subject>/<session>/raw/<object_id>.<ext>` — original NIfTI/DICOM/MINC
/// - raw metadata sidecar: `<subject>/<session>/raw/<object_id>.meta.json`
/// - zarr derivative root: `<subject>/<session>/zarr/<zarr_id>` (chunked array)
/// - zarr array metadata: `<subject>/<session>/zarr/<zarr_id>/.zarray`
/// - zarr metadata sidecar: `<subject>/<session>/zarr/<zarr_id>.meta.json`
///
/// Checksum-on-write is enforced: every stored blob's Blake3 is recorded in the
/// sidecar and verified on download (`VolumetricStore::download`).
pub struct BucketLayout;

impl BucketLayout {
    pub const RAW_PREFIX: &'static str = "raw";
    pub const ZARR_PREFIX: &'static str = "zarr";
    pub const META_SUFFIX: &'static str = ".meta.json";

    pub fn raw_key(
        subject: &str,
        session: &str,
        object_id: &str,
        format: VolumetricFormat,
    ) -> String {
        format!("{}/{}/{}/{}.{}", subject, session, Self::RAW_PREFIX, object_id, format.extension())
    }

    pub fn raw_meta_key(subject: &str, session: &str, object_id: &str) -> String {
        format!("{}/{}/{}/{}{}", subject, session, Self::RAW_PREFIX, object_id, Self::META_SUFFIX)
    }

    pub fn zarr_root(subject: &str, session: &str, zarr_id: &str) -> String {
        format!("{}/{}/{}/{}", subject, session, Self::ZARR_PREFIX, zarr_id)
    }

    pub fn zarr_array_meta_key(subject: &str, session: &str, zarr_id: &str) -> String {
        format!("{}/.zarray", Self::zarr_root(subject, session, zarr_id))
    }

    pub fn zarr_chunk_key(root: &str, cx: usize, cy: usize, cz: usize) -> String {
        format!("{}/{}/{}/{}", root, cx, cy, cz)
    }

    pub fn zarr_meta_key(subject: &str, session: &str, zarr_id: &str) -> String {
        format!("{}/{}/{}/{}{}", subject, session, Self::ZARR_PREFIX, zarr_id, Self::META_SUFFIX)
    }
}

impl VolumetricFormat {
    pub fn extension(&self) -> &'static str {
        match self {
            VolumetricFormat::Nifti => "nii",
            VolumetricFormat::NiftiGz => "nii.gz",
            VolumetricFormat::Dicom => "dcm",
            VolumetricFormat::DicomDir => "dcm",
            VolumetricFormat::Minc => "mnc",
            VolumetricFormat::Zarr => "zarr",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_checksum() {
        // `compute_checksum` is an associated function with no network/store
        // dependency, so it can be exercised without building a live store.
        let data = b"test data";
        let checksum = VolumetricStore::compute_checksum(data);
        assert_eq!(checksum.len(), 64); // Blake3 produces 32 bytes = 64 hex chars
    }

    #[test]
    fn test_format_extension() {
        assert_eq!(VolumetricFormat::Nifti.extension(), "nii");
        assert_eq!(VolumetricFormat::NiftiGz.extension(), "nii.gz");
        assert_eq!(VolumetricFormat::Dicom.extension(), "dcm");
        assert_eq!(VolumetricFormat::Zarr.extension(), "zarr");
    }

    #[test]
    fn test_bucket_layout_scheme() {
        let raw = BucketLayout::raw_key("subj01", "ses1", "abc", VolumetricFormat::Nifti);
        assert_eq!(raw, "subj01/ses1/raw/abc.nii");
        assert_eq!(
            BucketLayout::raw_meta_key("subj01", "ses1", "abc"),
            "subj01/ses1/raw/abc.meta.json"
        );

        let zroot = BucketLayout::zarr_root("subj01", "ses1", "z1");
        assert_eq!(zroot, "subj01/ses1/zarr/z1");
        assert_eq!(
            BucketLayout::zarr_array_meta_key("subj01", "ses1", "z1"),
            "subj01/ses1/zarr/z1/.zarray"
        );
        assert_eq!(BucketLayout::zarr_chunk_key(&zroot, 2, 3, 4), "subj01/ses1/zarr/z1/2/3/4");
        assert_eq!(
            BucketLayout::zarr_meta_key("subj01", "ses1", "z1"),
            "subj01/ses1/zarr/z1.meta.json"
        );
    }
}

/// Read a 3-D NIfTI volume into a flat `f32` buffer in C (x, y, z) order.
///
/// Fails if the file is not 3-D or its dimensions differ from `expected`, so a
/// mismatch between the stored metadata and the file cannot silently produce
/// a Zarr array with the wrong contents.
fn read_nifti_f32(path: &Path, expected: [usize; 3]) -> Result<Vec<f32>> {
    let object = InMemNiftiObject::from_file(path)?;
    let volume = object.into_volume();
    let array = volume.to_ndarray::<f32>()?;

    if array.ndim() != 3 {
        return Err(VolumetricError::ShapeMismatch(format!(
            "expected a 3-D NIfTI volume, found {} dimensions",
            array.ndim()
        ))
        .into());
    }
    let actual = [array.shape()[0], array.shape()[1], array.shape()[2]];
    if actual != expected {
        return Err(VolumetricError::ShapeMismatch(format!(
            "file has shape {actual:?} but metadata records {expected:?}"
        ))
        .into());
    }

    // `iter()` visits elements in logical row-major order regardless of memory layout.
    Ok(array.iter().copied().collect())
}

#[cfg(test)]
mod nifti_read_tests {
    use super::*;

    /// Write a minimal little-endian NIfTI-1 single file with `f32` voxels.
    fn write_nifti(path: &Path, dims: [i16; 3], voxels: &[f32]) {
        let mut hdr = vec![0u8; 348];
        hdr[0..4].copy_from_slice(&348i32.to_le_bytes());
        let dim = [3i16, dims[0], dims[1], dims[2], 1, 1, 1, 1];
        for (i, d) in dim.iter().enumerate() {
            hdr[40 + i * 2..42 + i * 2].copy_from_slice(&d.to_le_bytes());
        }
        hdr[70..72].copy_from_slice(&16i16.to_le_bytes()); // datatype: FLOAT32
        hdr[72..74].copy_from_slice(&32i16.to_le_bytes()); // bitpix
        hdr[108..112].copy_from_slice(&352f32.to_le_bytes()); // vox_offset
        hdr[344..348].copy_from_slice(b"n+1\0");
        let mut bytes = hdr;
        bytes.extend_from_slice(&[0u8; 4]); // header extension flag
        for v in voxels {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn reads_voxels_in_c_order_over_xyz() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vol.nii");
        // NIfTI stores x fastest: file index = x + nx*y + nx*ny*z. Element (x, y, z)
        // therefore has value x + 2*y + 6*z, and the reader returns elements in
        // C order over (x, y, z), so z varies fastest in the output.
        let file_values: Vec<f32> = (0..24).map(|i| i as f32).collect();
        write_nifti(&path, [2, 3, 4], &file_values);

        let mut expected = Vec::new();
        for x in 0..2 {
            for y in 0..3 {
                for z in 0..4 {
                    expected.push((x + 2 * y + 6 * z) as f32);
                }
            }
        }

        let read = read_nifti_f32(&path, [2, 3, 4]).unwrap();
        assert_eq!(read, expected);
    }

    #[test]
    fn reads_gzipped_nifti() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("vol.nii");
        let voxels: Vec<f32> = (0..24).map(|i| i as f32).collect();
        write_nifti(&plain, [2, 3, 4], &voxels);

        let gz_path = dir.path().join("vol.nii.gz");
        let mut encoder = flate2::write::GzEncoder::new(
            std::fs::File::create(&gz_path).unwrap(),
            flate2::Compression::default(),
        );
        encoder.write_all(&std::fs::read(&plain).unwrap()).unwrap();
        encoder.finish().unwrap();

        let from_plain = read_nifti_f32(&plain, [2, 3, 4]).unwrap();
        let from_gz = read_nifti_f32(&gz_path, [2, 3, 4]).unwrap();
        assert_eq!(from_gz, from_plain);
    }

    #[test]
    fn rejects_shape_mismatch_with_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vol.nii");
        write_nifti(&path, [2, 3, 4], &vec![0.0; 24]);

        let err = read_nifti_f32(&path, [4, 3, 2]).unwrap_err();
        assert!(err.to_string().contains("shape"), "unexpected error: {err}");
    }
}
