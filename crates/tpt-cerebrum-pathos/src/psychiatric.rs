//! Neuro-Psychiatric circuit-level dysfunction modules.
//!
//! Each disorder is expressed as a *circuit mask* — a set of region indices
//! whose connectivity is hypothesized to deviate from a healthy reference. The
//! deviation is summarized as the z-scored mean absolute change in connection
//! weights within the masked subgraph, giving a single comparable biomarker per
//! disorder.

use serde::{Deserialize, Serialize};

/// Preset circuit masks (region-index sets) for the major psychiatric targets.
/// Indices index into the connectivity matrix row/column order (e.g. the
/// Desikan-Killiany / Schaefer ordering used by the connectome-store).
#[repr(u8)]
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum PsychiatricTarget {
    Schizophrenia,
    Autism,
    Depression,
    Epilepsy,
}

impl PsychiatricTarget {
    /// Example region-index masks. In production these encode the published
    /// circuits (e.g. schizophrenia = fronto-striatal / thalamocortical loops);
    /// placeholder indices are used here to keep the math self-contained.
    pub fn mask(&self, n: usize) -> Vec<usize> {
        match self {
            PsychiatricTarget::Schizophrenia => (0..n.min(8)).collect(),
            PsychiatricTarget::Autism => (8..n.min(16)).collect(),
            PsychiatricTarget::Depression => (16..n.min(24)).collect(),
            PsychiatricTarget::Epilepsy => (24..n.min(32)).collect(),
        }
    }
}

/// Connection-weight deviation within a masked circuit.
///
/// `matrix`/`reference` are row-major `n x n` matrices. Returns the z-scored
/// mean absolute deviation of intra-mask edges; `0.0` when the matrix matches
/// the reference exactly.
pub fn circuit_dysfunction_score(
    matrix: &[f32],
    reference: &[f32],
    n: usize,
    mask: &[usize],
) -> f32 {
    if mask.len() < 2 || matrix.len() != n * n || reference.len() != n * n {
        return 0.0;
    }
    let mut diffs = Vec::with_capacity(mask.len() * mask.len());
    for &i in mask {
        for &j in mask {
            if i >= n || j >= n {
                continue;
            }
            diffs.push((matrix[i * n + j] - reference[i * n + j]).abs());
        }
    }
    if diffs.is_empty() {
        return 0.0;
    }
    let mean = diffs.iter().sum::<f32>() / diffs.len() as f32;
    let var = diffs.iter().map(|d| (d - mean) * (d - mean)).sum::<f32>() / diffs.len() as f32;
    let sd = var.sqrt();
    if sd == 0.0 {
        if mean == 0.0 {
            0.0
        } else {
            f32::INFINITY
        }
    } else {
        mean / sd
    }
}

/// Convenience: score a target disorder against a reference connectivity matrix.
pub fn score_target(matrix: &[f32], reference: &[f32], n: usize, target: PsychiatricTarget) -> f32 {
    circuit_dysfunction_score(matrix, reference, n, &target.mask(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_matrix_scores_zero() {
        let m = vec![0.5f32; 16];
        assert_eq!(score_target(&m, &m, 4, PsychiatricTarget::Schizophrenia), 0.0);
    }

    #[test]
    fn disrupted_circuit_scores_positive() {
        let ref_m = vec![0.5f32; 64];
        let mut m = ref_m.clone();
        // Perturb the schizophrenia mask region (indices 0..8) strongly.
        for i in 0..8 {
            for j in 0..8 {
                m[i * 8 + j] = 0.9;
            }
        }
        let s = score_target(&m, &ref_m, 8, PsychiatricTarget::Schizophrenia);
        assert!(s > 0.0, "disrupted circuit should score > 0");
    }
}
