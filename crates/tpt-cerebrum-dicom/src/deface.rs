//! Cryptographic de-identification (defacing) of structural MRIs.
//!
//! At the ingestion layer, before any volume reaches the store, we strip the
//! face (the part of the head that can re-identify a subject in a 3D render)
//! while preserving the cortical surface and subcortical structures needed for
//! analysis. The reference implementation applies an anatomical *face
//! ellipsoid* mask in MNI152 space, derived from the volume's own voxel->world
//! affine, so it is deterministic and dataset-independent.
//!
//! The mask is conservative: it only zeroes voxels whose MNI coordinate falls
//! inside an ellipsoid placed in the anterior-inferior head region *and* below a
//! small inferior margin that keeps the brainstem/cerebellum intact. A real
//! clinical pipeline would substitute a subject-specific face template (e.g.
//! FSL `deface` / `pydeface`); this module provides the deployable default and
//! the audit hooks around it.

use std::path::Path;

use nalgebra::{Matrix4, Point3};
use serde::{Deserialize, Serialize};

use crate::{VolumeDataType, parse_nifti};

/// Configuration for the face ellipsoid mask, expressed as fractions of the
/// brain's MNI152 bounding-box half-extents relative to the box center.
#[derive(Debug, Clone)]
pub struct DefaceConfig {
    /// Ellipsoid center as `(x, y, z)` fractions of the half-extents, relative
    /// to the box center. `+y` is anterior, `+z` is superior (MNI convention).
    pub center_frac: [f32; 3],
    /// Ellipsoid radii as fractions of the half-extents along each axis.
    pub radii_frac: [f32; 3],
    /// Inferior margin (mm) above the box bottom that is *never* defaced, so the
    /// brainstem / cerebellum is preserved.
    pub preserve_inferior_mm: f32,
}

impl Default for DefaceConfig {
    fn default() -> Self {
        Self {
            // Anterior face region: centered well forward (+y) and above the
            // inferior floor (+z) so the mask sits on the face/skull surface
            // rather than the brainstem/cerebellum, with a full-width x radius.
            center_frac: [0.0, 0.73, 0.51],
            radii_frac: [1.0, 0.31, 0.51],
            preserve_inferior_mm: 30.0,
        }
    }
}

/// Outcome of a defacing pass.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DefaceReport {
    /// Total spatial voxels considered (summed over all volumes/timepoints).
    pub voxels_total: usize,
    /// Number of voxels zeroed by the mask.
    pub voxels_defaced: usize,
    pub input_path: String,
    pub output_path: String,
}

/// Deface a NIfTI volume in place-on-disk: reads `input`, zeroes the voxels
/// inside the face ellipsoid, and writes the result to `output` (header and any
/// extensions are preserved byte-for-byte; only the image data region changes).
pub fn deface_nifti_file(
    input: &Path,
    output: &Path,
    config: &DefaceConfig,
) -> anyhow::Result<DefaceReport> {
    let meta = parse_nifti(input)?;
    let mut buf = std::fs::read(input)?;

    let dims = &meta.dimensions;
    if dims.len() < 3 {
        return Err(anyhow::anyhow!("defacing requires a 3D+ volume"));
    }
    let nx = dims[0] as f32;
    let ny = dims[1] as f32;
    let nz = dims[2] as f32;
    let spatial_count = (nx * ny * nz) as usize;
    let total: usize = dims.iter().product();
    let repeats = total / spatial_count.max(1);

    let bytes = datatype_bytes(meta.data_type);
    if bytes == 0 {
        return Err(anyhow::anyhow!(
            "unsupported data type for defacing: {:?}",
            meta.data_type
        ));
    }

    let vox_offset = read_vox_offset(&buf)
        .ok_or_else(|| anyhow::anyhow!("missing vox_offset"))?;

    // Brain bounding box in MNI152 from the 8 spatial corners.
    let (cmin, cmax) = mni_bbox(&meta.affine, nx as usize, ny as usize, nz as usize);
    let center = [
        (cmin[0] + cmax[0]) / 2.0,
        (cmin[1] + cmax[1]) / 2.0,
        (cmin[2] + cmax[2]) / 2.0,
    ];
    let half = [
        (cmax[0] - cmin[0]) / 2.0,
        (cmax[1] - cmin[1]) / 2.0,
        (cmax[2] - cmin[2]) / 2.0,
    ];
    let ec = [
        center[0] + config.center_frac[0] * half[0],
        center[1] + config.center_frac[1] * half[1],
        center[2] + config.center_frac[2] * half[2],
    ];
    let er = [
        config.radii_frac[0] * half[0],
        config.radii_frac[1] * half[1],
        config.radii_frac[2] * half[2],
    ];
    let inferior_floor = cmin[2] + config.preserve_inferior_mm;

    let affine = meta.affine;
    let mut defaced = 0usize;

    for iz in 0..nz as usize {
        for iy in 0..ny as usize {
            for ix in 0..nx as usize {
                let p = affine.transform_point(&Point3::new(ix as f32, iy as f32, iz as f32));
                let dx = (p.x - ec[0]) / er[0];
                let dy = (p.y - ec[1]) / er[1];
                let dz = (p.z - ec[2]) / er[2];
                let inside = dx * dx + dy * dy + dz * dz <= 1.0;
                if inside && p.z > inferior_floor {
                    let base = ix + iy * nx as usize + iz * nx as usize * ny as usize;
                    for r in 0..repeats {
                        let idx = base + r * spatial_count;
                        let start = vox_offset + idx * bytes;
                        if start + bytes > buf.len() {
                            continue;
                        }
                        for b in &mut buf[start..start + bytes] {
                            *b = 0;
                        }
                        defaced += 1;
                    }
                }
            }
        }
    }

    std::fs::write(output, &buf)?;

    Ok(DefaceReport {
        voxels_total: total,
        voxels_defaced: defaced,
        input_path: input.display().to_string(),
        output_path: output.display().to_string(),
    })
}

/// Number of bytes occupied by one voxel for a given data type. Returns 0 for
/// unsupported types (we refuse to deface rather than corrupt the file).
fn datatype_bytes(dt: VolumeDataType) -> usize {
    match dt {
        VolumeDataType::Uint8 => 1,
        VolumeDataType::Int16 => 2,
        VolumeDataType::Int32 => 4,
        VolumeDataType::Float32 => 4,
        VolumeDataType::Float64 => 8,
        VolumeDataType::Other(_) => 0,
    }
}

/// `vox_offset` is an `i32` at byte offset 108 in the NIfTI-1 header.
fn read_vox_offset(buf: &[u8]) -> Option<usize> {
    if buf.len() < 112 {
        return None;
    }
    let raw = i32::from_le_bytes([buf[108], buf[109], buf[110], buf[111]]);
    if raw < 0 {
        None
    } else {
        Some(raw as usize)
    }
}

/// Compute the MNI152 bounding box (min/max corners) over all 2^3 spatial
/// corners of the voxel grid.
fn mni_bbox(affine: &Matrix4<f32>, nx: usize, ny: usize, nz: usize) -> ([f32; 3], [f32; 3]) {
    let mut cmin = [f32::INFINITY; 3];
    let mut cmax = [f32::NEG_INFINITY; 3];
    for &ix in &[0, nx.saturating_sub(1)] {
        for &iy in &[0, ny.saturating_sub(1)] {
            for &iz in &[0, nz.saturating_sub(1)] {
                let p = affine.transform_point(&Point3::new(ix as f32, iy as f32, iz as f32));
                for k in 0..3 {
                    cmin[k] = cmin[k].min(p[k]);
                    cmax[k] = cmax[k].max(p[k]);
                }
            }
        }
    }
    (cmin, cmax)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Write a minimal little-endian NIfTI-1 file with a 1mm MNI affine and all
    /// voxels set to 1.0 (Float32). Mirrors the crate's test golden-file writer.
    fn write_unity_nifti(path: &Path, dims: [u16; 4], pixdim: [f32; 4], srow: [[f32; 4]; 3]) {
        let mut header = vec![0u8; 352];
        header[0..4].copy_from_slice(&348i32.to_le_bytes());
        let mut dim = [0u16; 8];
        dim[0] = 3;
        dim[1..4].copy_from_slice(&dims[..3]);
        for (i, &d) in dim.iter().enumerate() {
            let off = 40 + i * 2;
            header[off..off + 2].copy_from_slice(&d.to_le_bytes());
        }
        header[70..72].copy_from_slice(&16i16.to_le_bytes());
        header[72..74].copy_from_slice(&32i16.to_le_bytes());
        let mut pd = [0f32; 8];
        pd[0] = 1.0;
        pd[1..4].copy_from_slice(&pixdim[1..4]);
        for (i, &v) in pd.iter().enumerate() {
            let off = 76 + i * 4;
            header[off..off + 4].copy_from_slice(&v.to_le_bytes());
        }
        header[252..254].copy_from_slice(&4i16.to_le_bytes());
        header[254..256].copy_from_slice(&4i16.to_le_bytes());
        for (row, base) in [(0, 280), (1, 296), (2, 312)] {
            for (col, &v) in srow[row].iter().enumerate() {
                let off = base + col * 4;
                header[off..off + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        header[108..112].copy_from_slice(&352i32.to_le_bytes());
        header[344..348].copy_from_slice(b"n+1\0");

        let n: usize = dims[..3].iter().map(|&d| d as usize).product();
        let mut data = vec![0u8; n * 4];
        for (i, b) in data.chunks_mut(4).enumerate() {
            b.copy_from_slice(&(1.0f32).to_le_bytes());
            let _ = i;
        }

        let mut f = std::fs::File::create(path).unwrap();
        use std::io::Write;
        f.write_all(&header).unwrap();
        f.write_all(&data).unwrap();
    }

    fn read_f32(buf: &[u8], vox_offset: usize, idx: usize) -> f32 {
        let s = vox_offset + idx * 4;
        f32::from_le_bytes([buf[s], buf[s + 1], buf[s + 2], buf[s + 3]])
    }

    #[test]
    fn deface_removes_face_preserves_brain() {
        let dir = tempfile::tempdir().unwrap();
        let inp = dir.path().join("brain.nii");
        let out = dir.path().join("brain_defaced.nii");
        // MNI 1mm grid: x[-90,-30], y[-126,-54], z[-72,-12].
        write_unity_nifti(
            &inp,
            [60, 72, 60, 0],
            [1.0, 1.0, 1.0, 1.0],
            [
                [1.0, 0.0, 0.0, -90.0],
                [0.0, 1.0, 0.0, -126.0],
                [0.0, 0.0, 1.0, -72.0],
            ],
        );

        let report = deface_nifti_file(&inp, &out, &DefaceConfig::default()).unwrap();
        assert!(report.voxels_defaced > 0, "face should be defaced");
        assert!(
            report.voxels_defaced < report.voxels_total,
            "brain should be preserved"
        );

        let out_buf = std::fs::read(&out).unwrap();
        // Reconstruct the affine and the face-ellipsoid center (same math as
        // `deface_nifti_file`) so we can probe anatomically meaningful voxels
        // rather than a peripheral grid corner.
        let affine = Matrix4::from_rows(&[
            nalgebra::RowVector4::new(1.0, 0.0, 0.0, -90.0),
            nalgebra::RowVector4::new(0.0, 1.0, 0.0, -126.0),
            nalgebra::RowVector4::new(0.0, 0.0, 1.0, -72.0),
            nalgebra::RowVector4::new(0.0, 0.0, 0.0, 1.0),
        ]);
        let vox_offset = 352usize;
        let (cmin, cmax) = mni_bbox(&affine, 60, 72, 60);
        let center = [
            (cmin[0] + cmax[0]) / 2.0,
            (cmin[1] + cmax[1]) / 2.0,
            (cmin[2] + cmax[2]) / 2.0,
        ];
        let half = [
            (cmax[0] - cmin[0]) / 2.0,
            (cmax[1] - cmin[1]) / 2.0,
            (cmax[2] - cmin[2]) / 2.0,
        ];
        let ec = [
            center[0] + DefaceConfig::default().center_frac[0] * half[0],
            center[1] + DefaceConfig::default().center_frac[1] * half[1],
            center[2] + DefaceConfig::default().center_frac[2] * half[2],
        ];
        // Voxel nearest the ellipsoid center is the face-center voxel; it sits
        // above the inferior floor so it must be zeroed by the mask.
        let inv = affine.try_inverse().expect("affine must be invertible");
        let vc = inv.transform_point(&Point3::new(ec[0], ec[1], ec[2]));
        let fx = (vc.x as isize).clamp(0, 59) as usize;
        let fy = (vc.y as isize).clamp(0, 71) as usize;
        let fz = (vc.z as isize).clamp(0, 59) as usize;
        let face_idx = fx + fy * 60 + fz * 60 * 72;
        assert_eq!(read_f32(&out_buf, vox_offset, face_idx), 0.0, "face-center voxel must be zeroed");
        // Posterior brain voxel (most posterior plane, central x/z) must be
        // preserved by the mask.
        let post_idx = 30 + 0 * 60 + 30 * 60 * 72;
        assert_eq!(read_f32(&out_buf, vox_offset, post_idx), 1.0, "posterior brain voxel must be preserved");
    }
}
