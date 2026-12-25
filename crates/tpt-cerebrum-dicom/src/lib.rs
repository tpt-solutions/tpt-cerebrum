//! tpt-cerebrum-dicom: NIfTI / DICOM parsing (MINC is detected but not parsed), metadata extraction,
//! and spatial normalization to the MNI152 template space.
//!
//! This crate is the ingestion front-end for volumetric imaging data in Phase 1.
//! It is intentionally *parsing- and metrology-only*: heavy nonlinear spatial
//! normalization (the part that truly warps a subject volume onto the MNI152
//! template) is delegated to `fMRIPrep` / `FreeSurfer` run via container
//! orchestration (see the Phase 2 descope note in `spec.txt`). What this crate
//! provides is the affine (rigid + anisotropic-scale) alignment that is fully
//! determined by the file's own `sform`/`qform` (NIfTI) or
//! ImagePositionPatient/ImageOrientationPatient (DICOM), expressed relative to
//! the standard MNI152 template affine, plus a validated ingest path that
//! quarantines malformed files instead of letting them into the store.

use std::path::{Path, PathBuf};

pub mod deface;

/// Build a diagonal 4x4 matrix from its diagonal entries.
fn diag4(d: [f32; 4]) -> Matrix4<f32> {
    Matrix4::from_fn(|i, j| if i == j { d[i] } else { 0.0 })
}

/// Apply a 4x4 affine to a 3D point. The bottom row is not used, because an
/// affine's bottom row is always `[0 0 0 1]`.
pub(crate) fn transform_point(m: &Matrix4<f32>, p: [f32; 3]) -> [f32; 3] {
    let row = |i: usize| m[(i, 0)] * p[0] + m[(i, 1)] * p[1] + m[(i, 2)] * p[2] + m[(i, 3)];
    [row(0), row(1), row(2)]
}

/// Serialize the affine as a row-major `[[f32; 4]; 4]` (the `tpt-math` matrix
/// type does not implement serde).
mod affine_serde {
    use super::Matrix4;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(m: &Matrix4<f32>, s: S) -> Result<S::Ok, S::Error> {
        m.data.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Matrix4<f32>, D::Error> {
        Ok(Matrix4::new(<[[f32; 4]; 4]>::deserialize(d)?))
    }
}

use anyhow::{Context, Result};
use tpt_math_linalg_fixed::Matrix4;
use nifti::NiftiObject;
use dicom::object::DicomAttribute;
use serde::{Deserialize, Serialize};

/// Errors produced while parsing or ingesting imaging volumes.
#[derive(Debug, thiserror::Error)]
pub enum DicomError {
    #[error("unsupported image format: {0}")]
    UnsupportedFormat(String),

    #[error("failed to read NIfTI volume: {0}")]
    NiftiRead(String),

    #[error("failed to read DICOM object: {0}")]
    DicomRead(String),

    #[error("invalid or missing required field: {0}")]
    InvalidHeader(String),

    #[error("file is malformed and was quarantined: {0}")]
    Quarantined(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Supported on-disk volumetric image formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageFormat {
    /// NIfTI-1 / NIfTI-2 (`.nii`, `.nii.gz`, `.hdr`/`.img`).
    Nifti,
    /// DICOM (single file or series directory; we parse the per-file object).
    Dicom,
    /// MINC (`.mnc`, HDF5/NetCDF based). No pure-Rust reader is wired in the
    /// workspace; conversion to NIfTI via `mnc2nii` is the supported path.
    Mino,
}

impl ImageFormat {
    /// Detect the format from a file path's extension and (for ambiguous
    /// cases) leading magic bytes.
    pub fn detect(path: &Path) -> Result<ImageFormat> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());

        match ext.as_deref() {
            Some("nii") | Some("nii.gz") | Some("hdr") | Some("img") | Some("img.gz") => {
                Ok(ImageFormat::Nifti)
            }
            Some("dcm") | Some("dicom") => Ok(ImageFormat::Dicom),
            Some("mnc") => Ok(ImageFormat::Mino),
            _ => {
                // Fall back to magic-byte sniffing for extension-less files.
                let mut buf = [0u8; 4];
                let mut f = std::fs::File::open(path)?;
                use std::io::Read;
                let n = f.read(&mut buf)?;
                if n >= 4 {
                    if &buf[0..4] == b"n+1\0" || &buf[0..4] == b"ni1\0" {
                        return Ok(ImageFormat::Nifti);
                    }
                    // MINC is either classic NetCDF ("CDF\x01") or HDF5 ("\x89HDF").
                    if &buf[0..3] == b"CDF" || &buf[0..4] == b"\x89HDF" {
                        return Ok(ImageFormat::Mino);
                    }
                }
                Err(DicomError::UnsupportedFormat(
                    path.display().to_string(),
                )
                .into())
            }
        }
    }
}

/// Voxel data type, normalized across input formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VolumeDataType {
    Uint8,
    Int16,
    Int32,
    Float32,
    Float64,
    Other(i16),
}

impl VolumeDataType {
    fn from_nifti(code: i16) -> VolumeDataType {
        match code {
            2 => VolumeDataType::Uint8,
            4 => VolumeDataType::Int16,
            8 => VolumeDataType::Int32,
            16 => VolumeDataType::Float32,
            64 => VolumeDataType::Float64,
            other => VolumeDataType::Other(other),
        }
    }
}

/// Extracted, format-agnostic metadata for a volumetric image.
///
/// All spatial quantities are expressed in millimetres. `affine` maps
/// voxel indices `(i, j, k)` (column, row, slice) to world / scanner
/// coordinates in mm via homogeneous coordinates:
/// `[x; y; z; 1] = affine * [i; j; k; 1]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeMetadata {
    pub format: ImageFormat,
    /// Raw NIfTI `dim` array (length 8); `dim[0]` is the dimensionality.
    pub raw_dim: [u16; 8],
    /// Effective spatial + temporal extents, in voxels (e.g. `[x, y, z, t]`).
    pub dimensions: Vec<usize>,
    /// Voxel size in mm along each spatial axis (length 3).
    pub voxel_sizes_mm: [f32; 3],
    /// Voxel -> world (mm) affine, as stored / derived from the file.
    #[serde(with = "affine_serde")]
    pub affine: Matrix4<f32>,
    /// Whether the affine already references MNI152 template space
    /// (i.e. `sform_code`/`qform_code` == 4 for NIfTI, or the DICOM has an
    /// explicit MNI152 frame of reference).
    pub is_mni152_aligned: bool,
    pub data_type: VolumeDataType,
    pub modality: String,
    pub orientation: Option<String>,
    pub description: Option<String>,
    pub source_path: PathBuf,
}

impl VolumeMetadata {
    /// Number of spatial dimensions (3, or fewer if degenerate).
    pub fn spatial_dimensions(&self) -> usize {
        self.dimensions.len().min(3)
    }

    /// Total voxel count across all dimensions.
    pub fn voxel_count(&self) -> usize {
        self.dimensions.iter().product()
    }

    /// Compute the affine that maps this volume's voxel grid onto the MNI152
    /// template grid. This is the *affine* component only:
    ///
    /// ```text
    /// M = A_template * A_file^{-1}
    /// ```
    ///
    /// where `A_template` is the standard MNI152 template affine (selected by
    /// the file's voxel resolution) and `A_file` is `self.affine`. True
    /// nonlinear normalization must still be performed by `fMRIPrep` /
    /// `FreeSurfer`; callers should treat the result as the rigid+scale
    /// pre-alignment step.
    pub fn to_mni152_affine(&self) -> Result<Matrix4<f32>> {
        let a_file_inv = self
            .affine
            .inverse()
            .ok_or_else(|| DicomError::InvalidHeader("file affine is not invertible".into()))?;
        let a_template = mni152_template_affine(self.voxel_sizes_mm);
        Ok(a_template * a_file_inv)
    }
}

/// Standard FSL MNI152 non-linear template affine (mm), chosen by resolution.
///
/// The 2 mm template uses the classic FSL offsets; the 1 mm template scales
/// those offsets by 2. This is the affine target that the affine-only
/// normalization aligns against.
pub fn mni152_template_affine(voxel_sizes_mm: [f32; 3]) -> Matrix4<f32> {
    let min_vox = voxel_sizes_mm
        .iter()
        .copied()
        .filter(|v| *v > 0.0)
        .fold(f32::INFINITY, f32::min);
    // The FSL MNI152 non-linear template has the same physical origin
    // (-90, -126, -72) mm regardless of resolution; only the voxel scale
    // changes (1 mm vs 2 mm).
    let scale = if min_vox > 0.0 && min_vox < 1.5 { 1.0 } else { 2.0 };
    Matrix4::new([
        [scale, 0.0, 0.0, -90.0],
        [0.0, scale, 0.0, -126.0],
        [0.0, 0.0, scale, -72.0],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

/// Parse a volume's metadata, dispatching on the detected format.
pub fn parse(path: &Path) -> Result<VolumeMetadata> {
    let format = ImageFormat::detect(path)?;
    match format {
        ImageFormat::Nifti => parse_nifti(path),
        ImageFormat::Dicom => parse_dicom(path),
        ImageFormat::Mino => Err(DicomError::UnsupportedFormat(
            "MINC (.mnc) has no pure-Rust reader in this workspace; convert to NIfTI with \
             `mnc2nii` (or `c3d`) before ingest"
                .into(),
        )
        .into()),
    }
}

/// Parse a NIfTI-1 volume (`.nii`, `.nii.gz`, `.hdr`/`.img`).
pub fn parse_nifti(path: &Path) -> Result<VolumeMetadata> {
    let obj = nifti::InMemNiftiObject::from_file(path)
        .map_err(|e| DicomError::NiftiRead(e.to_string()))?;
    let header = obj.header();

    let raw_dim = header.dim;
    let ndims = raw_dim[0] as usize;
    let mut dimensions = Vec::new();
    for &d in &raw_dim[1..=ndims.min(7)] {
        dimensions.push(d as usize);
    }

    let voxel_sizes_mm = [header.pixdim[1], header.pixdim[2], header.pixdim[3]];

    let (affine, is_aligned) = affine_from_nifti_header(header);

    let description = if header.descrip.iter().any(|&b| b != 0) {
        Some(
            String::from_utf8_lossy(&header.descrip)
                .trim_end_matches('\0')
                .to_string(),
        )
    } else {
        None
    };

    let modality = if header.intent_code > 0 {
        format!("intent_code_{}", header.intent_code)
    } else {
        "unknown".to_string()
    };

    Ok(VolumeMetadata {
        format: ImageFormat::Nifti,
        raw_dim,
        dimensions,
        voxel_sizes_mm,
        affine,
        is_mni152_aligned: is_aligned,
        data_type: VolumeDataType::from_nifti(header.datatype),
        modality,
        orientation: None,
        description,
        source_path: path.to_path_buf(),
    })
}

/// Reconstruct the voxel -> world affine from a NIfTI header, preferring the
/// method indicated by `sform_code`/`qform_code`:
/// 1. `sform_code > 0` -> use `srow_*` directly.
/// 2. `qform_code > 0` -> reconstruct from the quaternion (`quatern_*`,
///    `qoffset_*`, `pixdim[1..3]`).
/// 3. otherwise -> diagonal scaling from `pixdim`.
fn affine_from_nifti_header(header: &nifti::NiftiHeader) -> (Matrix4<f32>, bool) {
    let aligned = header.sform_code == 4 || header.qform_code == 4;

    if header.sform_code > 0 {
        let affine = Matrix4::new([
            [header.srow_x[0], header.srow_x[1], header.srow_x[2], header.srow_x[3]],
            [header.srow_y[0], header.srow_y[1], header.srow_y[2], header.srow_y[3]],
            [header.srow_z[0], header.srow_z[1], header.srow_z[2], header.srow_z[3]],
            [0.0, 0.0, 0.0, 1.0],
        ]);
        return (affine, aligned);
    }

    if header.qform_code > 0 {
        return (affine_from_qform(header), aligned);
    }

    // Fallback: diagonal scaling (no rotation / translation known).
    let affine = diag4([
        header.pixdim[1],
        header.pixdim[2],
        header.pixdim[3],
        1.0,
    ]);
    (affine, false)
}

/// Build an affine from the NIfTI quaternion method (`quatern_b/c/d`,
/// `qoffset_*` and voxel sizes). Mirrors the standard NIfTI quaternion-to-
/// matrix formula.
fn affine_from_qform(header: &nifti::NiftiHeader) -> Matrix4<f32> {
    let b = header.quatern_b as f64;
    let c = header.quatern_c as f64;
    let d = header.quatern_d as f64;
    let b2 = b * b;
    let c2 = c * c;
    let d2 = d * d;
    let a2 = 1.0 - (b2 + c2 + d2);
    let a = if a2 > 0.0 { a2.sqrt() } else { 0.0 };

    // Rotation matrix R (NIfTI convention).
    let r11 = a * a + b2 - c2 - d2;
    let r12 = 2.0 * (b * c - a * d);
    let r13 = 2.0 * (b * d + a * c);
    let r21 = 2.0 * (b * c + a * d);
    let r22 = a * a + c2 - b2 - d2;
    let r23 = 2.0 * (c * d - a * b);
    let r31 = 2.0 * (b * d - a * c);
    let r32 = 2.0 * (c * d + a * b);
    let r33 = a * a + d2 - b2 - c2;

    let qfac = if (header.pixdim[0] as f64) < 0.0 { -1.0 } else { 1.0 };
    let dx = header.pixdim[1] as f64;
    let dy = header.pixdim[2] as f64;
    let dz = header.pixdim[3] as f64 * qfac;

    Matrix4::new([
        [
            (r11 * dx) as f32,
            (r12 * dy) as f32,
            (r13 * dz) as f32,
            header.quatern_x,
        ],
        [
            (r21 * dx) as f32,
            (r22 * dy) as f32,
            (r23 * dz) as f32,
            header.quatern_y,
        ],
        [
            (r31 * dx) as f32,
            (r32 * dy) as f32,
            (r33 * dz) as f32,
            header.quatern_z,
        ],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

/// Parse a single DICOM file object into normalized metadata.
///
/// DICOM is series-oriented; this extracts the per-slice geometry available
/// from `ImagePositionPatient` / `ImageOrientationPatient` so a downstream
/// series assembler can build the volume. We read a curated, widely-present
/// tag set and degrade gracefully when optional tags are absent.
pub fn parse_dicom(path: &Path) -> Result<VolumeMetadata> {
    let obj = dicom::object::open_file(path)
        .map_err(|e| DicomError::DicomRead(e.to_string()))?;

    let rows = tag_usize(&obj, "Rows").unwrap_or(0);
    let cols = tag_usize(&obj, "Columns").unwrap_or(0);
    let mut dimensions = vec![cols, rows];

    // Slice count is available on the multi-frame tag; single-frame files only
    // carry one slice, so we record 1 and let the series assembler expand.
    if let Some(n) = tag_usize(&obj, "NumberOfFrames") {
        dimensions.push(n);
    } else {
        dimensions.push(1);
    }

    let pixel_spacing = tag_vec3_f32(&obj, "PixelSpacing");
    let slice_thickness = tag_f32(&obj, "SliceThickness").unwrap_or(1.0);
    let voxel_sizes_mm = match pixel_spacing {
        Some([dx, dy, _z]) => [dx, dy, slice_thickness],
        _ => [1.0, 1.0, slice_thickness],
    };

    let affine = affine_from_dicom(&obj, voxel_sizes_mm).unwrap_or_else(|| {
        diag4([
            voxel_sizes_mm[0],
            voxel_sizes_mm[1],
            voxel_sizes_mm[2],
            1.0,
        ])
    });

    let modality = tag_str(&obj, "Modality").unwrap_or_else(|| "unknown".to_string());

    // DICOM references MNI152 only when an explicit spatial frame of reference
    // UID for a standard template is present; we cannot read that UID's
    // semantics here, so affine-only alignment is the honest default.
    let is_aligned = false;

    Ok(VolumeMetadata {
        format: ImageFormat::Dicom,
        raw_dim: [dimensions.len() as u16, rows as u16, cols as u16, dimensions.get(2).copied().unwrap_or(1) as u16, 0, 0, 0, 0],
        dimensions,
        voxel_sizes_mm,
        affine,
        is_mni152_aligned: is_aligned,
        data_type: VolumeDataType::Int16,
        modality,
        orientation: tag_str(&obj, "ImageOrientationPatient").map(|_| "patient".to_string()),
        description: tag_str(&obj, "SeriesDescription"),
        source_path: path.to_path_buf(),
    })
}

/// Build an affine from DICOM `ImagePositionPatient` (IPP, the origin) and
/// `ImageOrientationPatient` (IOP, the direction cosines).
fn affine_from_dicom(obj: &impl dicom::object::DicomObject, voxel_sizes_mm: [f32; 3]) -> Option<Matrix4<f32>> {
    let ipp = tag_vec3_f32(obj, "ImagePositionPatient")?;
    let iop = tag_vec6_f32(obj, "ImageOrientationPatient")?;
    if iop.iter().any(|v| !v.is_finite()) {
        return None;
    }

    let (nx, ny, nz) = (ipp[0], ipp[1], ipp[2]);
    // Row direction (x), column direction (y), slice direction (z) = x cross y.
    let r = [iop[0], iop[1], iop[2]];
    let c = [iop[3], iop[4], iop[5]];
    let mut s = [
        r[1] * c[2] - r[2] * c[1],
        r[2] * c[0] - r[0] * c[2],
        r[0] * c[1] - r[1] * c[0],
    ];
    let s_norm = (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt();
    if s_norm < 1e-6 {
        return None;
    }
    s = [s[0] / s_norm, s[1] / s_norm, s[2] / s_norm];

    let (dx, dy, dz) = (voxel_sizes_mm[0], voxel_sizes_mm[1], voxel_sizes_mm[2]);
    Some(Matrix4::new([
        [r[0] * dx, c[0] * dy, s[0] * dz, nx],
        [r[1] * dx, c[1] * dy, s[1] * dz, ny],
        [r[2] * dx, c[2] * dy, s[2] * dz, nz],
        [0.0, 0.0, 0.0, 1.0],
    ]))
}

// ---------------------------------------------------------------------------
// Validation + quarantine ingest path
// ---------------------------------------------------------------------------

/// Outcome of attempting to ingest a volume file.
#[derive(Debug, Clone)]
pub enum IngestOutcome {
    /// Parsed and passed all validation checks.
    Accepted(VolumeMetadata),
    /// Parsed (or partially parsed) but failed validation; the file should be
    /// moved to a quarantine area and never reach the store.
    Quarantined {
        reason: String,
        metadata: Option<VolumeMetadata>,
    },
}

/// Sanity-check a parsed volume. Returns `Ok(())` if valid, or a descriptive
/// reason if the file should be quarantined.
pub fn validate(meta: &VolumeMetadata) -> std::result::Result<(), String> {
    if meta.dimensions.is_empty() {
        return Err("no dimensions present".into());
    }
    if meta.dimensions.contains(&0) {
        return Err("one or more dimensions are zero".into());
    }
    if meta.dimensions.len() > 4 {
        return Err(format!("too many dimensions: {}", meta.dimensions.len()));
    }
    for (i, &v) in meta.voxel_sizes_mm.iter().enumerate() {
        if !v.is_finite() || v <= 0.0 {
            return Err(format!("voxel size along axis {} is invalid ({v})", i));
        }
    }
    for r in 0..4 {
        for c in 0..4 {
            if !meta.affine[(r, c)].is_finite() {
                return Err(format!("affine entry ({r},{c}) is non-finite"));
            }
        }
    }
    if meta.affine[(3, 3)].abs() < 1e-6 {
        return Err("affine last row is degenerate".into());
    }
    Ok(())
}

/// Parse + validate a volume file. On validation failure, optionally copy the
/// offending file into `quarantine_dir` and return [`IngestOutcome::Quarantined`].
pub fn ingest(path: &Path, quarantine_dir: Option<&Path>) -> Result<IngestOutcome> {
    let parsed = match parse(path) {
        Ok(m) => m,
        Err(e) => {
            let meta = None;
            if let Some(qd) = quarantine_dir {
                move_to_quarantine(path, qd, "parse_failure")?;
            }
            return Ok(IngestOutcome::Quarantined {
                reason: e.to_string(),
                metadata: meta,
            });
        }
    };

    match validate(&parsed) {
        Ok(()) => Ok(IngestOutcome::Accepted(parsed)),
        Err(reason) => {
            if let Some(qd) = quarantine_dir {
                move_to_quarantine(path, qd, "validation_failure")?;
            }
            Ok(IngestOutcome::Quarantined {
                reason,
                metadata: Some(parsed),
            })
        }
    }
}

fn move_to_quarantine(src: &Path, quarantine_dir: &Path, reason_tag: &str) -> Result<()> {
    std::fs::create_dir_all(quarantine_dir)
        .with_context(|| format!("creating quarantine dir {}", quarantine_dir.display()))?;
    let file_name = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "volume".into());
    let dest = quarantine_dir.join(format!("{reason_tag}__{file_name}"));
    std::fs::copy(src, &dest)
        .with_context(|| format!("quarantining {} -> {}", src.display(), dest.display()))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Small DICOM tag helpers (defensive: missing/garbage tags degrade to None)
// ---------------------------------------------------------------------------

fn tag_str(obj: &impl dicom::object::DicomObject, name: &str) -> Option<String> {
    
    obj.attr_by_name_opt(name)
        .ok()
        .flatten()
        .and_then(|v| v.to_str().ok().map(|s| s.trim().to_string()))
}

fn tag_f32(obj: &impl dicom::object::DicomObject, name: &str) -> Option<f32> {
    obj.attr_by_name_opt(name)
        .ok()
        .flatten()
        .and_then(|v| v.to_str().ok().map(|s| s.trim().to_string()))
        .and_then(|s| s.trim().parse::<f32>().ok())
}

fn tag_usize(obj: &impl dicom::object::DicomObject, name: &str) -> Option<usize> {
    tag_f32(obj, name).map(|v| v as usize)
}

fn tag_vec3_f32(obj: &impl dicom::object::DicomObject, name: &str) -> Option<[f32; 3]> {
    
    let v = obj.attr_by_name_opt(name).ok().flatten()?;
    let s = v.to_str().ok()?;
    let parts: Vec<f32> = s.split(|c: char| c.is_whitespace() || c == '\\').filter_map(|p: &str| p.parse::<f32>().ok()).collect();
    if parts.len() == 3 {
        Some([parts[0], parts[1], parts[2]])
    } else {
        None
    }
}

fn tag_vec6_f32(obj: &impl dicom::object::DicomObject, name: &str) -> Option<[f32; 6]> {
    
    let v = obj.attr_by_name_opt(name).ok().flatten()?;
    let s = v.to_str().ok()?;
    let parts: Vec<f32> = s.split(|c: char| c.is_whitespace() || c == '\\').filter_map(|p: &str| p.parse::<f32>().ok()).collect();
    if parts.len() == 6 {
        Some([parts[0], parts[1], parts[2], parts[3], parts[4], parts[5]])
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal, valid little-endian NIfTI-1 file entirely in memory and
    /// write it to `path`. This is a self-contained golden file (no external
    /// datasets required) that exercises the full parse round-trip.
    fn write_synthetic_nifti(path: &Path, dims: [u16; 4], pixdim: [f32; 4], srow: [[f32; 4]; 3]) {
        let mut header = vec![0u8; 352];
        // sizeof_hdr = 348 (i32 LE)
        header[0..4].copy_from_slice(&348i32.to_le_bytes());
        // dim[0..=3] (8 x u16 LE) at offset 40
        let mut dim = [0u16; 8];
        dim[0] = 3;
        dim[1..4].copy_from_slice(&dims[..3]);
        for (i, &d) in dim.iter().enumerate() {
            let off = 40 + i * 2;
            header[off..off + 2].copy_from_slice(&d.to_le_bytes());
        }
        // datatype = 16 (float32), bitpix = 32 at offsets 70/72
        header[70..72].copy_from_slice(&16i16.to_le_bytes());
        header[72..74].copy_from_slice(&32i16.to_le_bytes());
        // pixdim[0..=3] (8 x f32 LE) at offset 76
        let mut pd = [0f32; 8];
        pd[0] = if pixdim[0] == 0.0 { 1.0 } else { pixdim[0] };
        pd[1..4].copy_from_slice(&pixdim[1..4]);
        for (i, &v) in pd.iter().enumerate() {
            let off = 76 + i * 4;
            header[off..off + 4].copy_from_slice(&v.to_le_bytes());
        }
        // qform_code = 4 at offset 252, sform_code = 4 at offset 254 (i16 LE)
        header[252..254].copy_from_slice(&4i16.to_le_bytes());
        header[254..256].copy_from_slice(&4i16.to_le_bytes());
        // srow_x/y/z at offsets 280/296/312
        for (row, base) in [(0, 280), (1, 296), (2, 312)] {
            for (col, &v) in srow[row].iter().enumerate() {
                let off = base + col * 4;
                header[off..off + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        // vox_offset = 352 (i32 LE) at offset 108
        header[108..112].copy_from_slice(&352i32.to_le_bytes());
        // magic "n+1\0" at offset 344
        header[344..348].copy_from_slice(b"n+1\0");
        // extension flag (4 bytes at 348) = 0

        // voxel data: product(dims) floats
        let n: usize = dims[..3].iter().map(|&d| d as usize).product();
        let mut data = vec![0u8; n * 4];
        for (i, b) in data.chunks_mut(4).enumerate() {
            b.copy_from_slice(&(i as f32).to_le_bytes());
        }

        let mut f = std::fs::File::create(path).unwrap();
        use std::io::Write;
        f.write_all(&header).unwrap();
        f.write_all(&data).unwrap();
    }

    #[test]
    fn test_nifti_roundtrip_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.nii");
        write_synthetic_nifti(
            &path,
            [4, 4, 4, 0],
            [1.0, 2.0, 2.0, 2.0],
            [
                [2.0, 0.0, 0.0, -90.0],
                [0.0, 2.0, 0.0, -126.0],
                [0.0, 0.0, 2.0, -72.0],
            ],
        );

        let meta = parse_nifti(&path).expect("parse should succeed");
        assert_eq!(meta.format, ImageFormat::Nifti);
        assert_eq!(meta.dimensions, vec![4, 4, 4]);
        assert_eq!(meta.voxel_sizes_mm, [2.0, 2.0, 2.0]);
        assert_eq!(meta.data_type, VolumeDataType::Float32);
        assert!(meta.is_mni152_aligned);
        // affine last row is identity translation tail
        assert_eq!(meta.affine[(3, 3)], 1.0);
        assert_eq!(meta.affine[(0, 3)], -90.0);
    }

    #[test]
    fn test_validation_rejects_zero_dimension() {
        let meta = VolumeMetadata {
            format: ImageFormat::Nifti,
            raw_dim: [3, 0, 4, 4, 0, 0, 0, 0],
            dimensions: vec![0, 4, 4],
            voxel_sizes_mm: [2.0, 2.0, 2.0],
            affine: Matrix4::identity(),
            is_mni152_aligned: false,
            data_type: VolumeDataType::Float32,
            modality: "unknown".into(),
            orientation: None,
            description: None,
            source_path: PathBuf::from("x.nii"),
        };
        assert!(validate(&meta).is_err());
    }

    #[test]
    fn test_validation_accepts_valid() {
        let meta = VolumeMetadata {
            format: ImageFormat::Nifti,
            raw_dim: [3, 4, 4, 4, 0, 0, 0, 0],
            dimensions: vec![4, 4, 4],
            voxel_sizes_mm: [2.0, 2.0, 2.0],
            affine: Matrix4::identity(),
            is_mni152_aligned: false,
            data_type: VolumeDataType::Float32,
            modality: "unknown".into(),
            orientation: None,
            description: None,
            source_path: PathBuf::from("x.nii"),
        };
        assert!(validate(&meta).is_ok());
    }

    #[test]
    fn test_minc_detected_unsupported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("brain.mnc");
        // classic NetCDF magic "CDF\x01"
        std::fs::write(&path, b"CDF\x01rest").unwrap();
        assert_eq!(ImageFormat::detect(&path).unwrap(), ImageFormat::Mino);
        let err = parse(&path).unwrap_err();
        assert!(err.to_string().contains("MINC"));
    }

    #[test]
    fn test_mni152_transform_is_finite_and_invertible() {
        let meta = VolumeMetadata {
            format: ImageFormat::Nifti,
            raw_dim: [3, 4, 4, 4, 0, 0, 0, 0],
            dimensions: vec![4, 4, 4],
            voxel_sizes_mm: [2.0, 2.0, 2.0],
            affine: Matrix4::new([
                [2.0, 0.0, 0.0, -90.0],
                [0.0, 2.0, 0.0, -126.0],
                [0.0, 0.0, 2.0, -72.0],
                [0.0, 0.0, 0.0, 1.0],
            ]),
            is_mni152_aligned: true,
            data_type: VolumeDataType::Float32,
            modality: "unknown".into(),
            orientation: None,
            description: None,
            source_path: PathBuf::from("x.nii"),
        };
        let m = meta.to_mni152_affine().unwrap();
        for r in 0..4 {
            for c in 0..4 {
                assert!(m[(r, c)].is_finite(), "entry ({r},{c}) not finite");
            }
        }
        // Because the file is already in MNI152 2mm space, M should be ~identity.
        let diff = m
            .iter()
            .zip(Matrix4::<f32>::identity().iter())
            .map(|(a, b)| (a - b) * (a - b))
            .sum::<f32>()
            .sqrt();
        assert!(diff < 1e-3, "expected near-identity transform, got norm {diff}");
    }
}
