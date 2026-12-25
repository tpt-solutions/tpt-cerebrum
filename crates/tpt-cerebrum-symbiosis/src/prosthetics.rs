//! Neuroprosthetics: bidirectional sensory-restoration modeling.
//!
//! Encoding maps an intended percept (a stimulus vector) to a pattern of
//! electrode stimulation currents via a *population-vector* code: each
//! electrode has a preferred stimulus direction, and its drive is the dot
//! product of that preference with the stimulus. Decoding inverts this (via the
//! pseudo-inverse of the preference matrix) to recover the percept from
//! recorded electrode responses — the sensing half of a bidirectional implant.

use tpt_math_linalg_dense::DMatrix;
use ndarray::Array1;
use serde::{Deserialize, Serialize};

/// Population-vector encoding: `drive_e = dot(preference_e, stimulus)`.
///
/// `preferences[e]` is electrode `e`'s preferred stimulus direction (same
/// dimensionality as `stimulus`).
pub fn population_vector_encode(stimulus: &[f32], preferences: &[Vec<f32>]) -> Vec<f32> {
    preferences
        .iter()
        .map(|p| p.iter().zip(stimulus.iter()).map(|(a, b)| a * b).sum())
        .collect()
}

/// Recover the percept from electrode drives via the Moore-Penrose
/// pseudo-inverse of the preference matrix (minimum-norm solution).
pub fn decode_percept(drives: &[f32], preferences: &[Vec<f32>]) -> Vec<f32> {
    let e = preferences.len();
    let dim = preferences.first().map(|p| p.len()).unwrap_or(0);
    if e == 0 || dim == 0 {
        return vec![0.0; dim];
    }
    let p = DMatrix::<f64>::from_fn(e, dim, |r, c| preferences[r][c] as f64);
    let pinv = pseudo_inverse(&p);
    let d = DMatrix::<f64>::from_fn(e, 1, |r, _| drives[r] as f64);
    let sol = pinv * d;
    (0..dim).map(|i| sol[(i, 0)] as f32).collect()
}

/// Moore-Penrose pseudo-inverse via SVD (`tpt-math`).
fn pseudo_inverse(m: &DMatrix<f64>) -> DMatrix<f64> {
    if let Ok(p) = m.pseudo_inverse() {
        return p;
    }
    // Damped least-squares fallback, used only if the SVD fails.
    let (r, c) = (m.nrows(), m.ncols());
    let mt = m.transpose();
    if r >= c {
        // (M^T M + λI)^-1 M^T
        let gram = mt.clone() * m.clone();
        let reg = DMatrix::<f64>::from_fn(c, c, |i, j| gram[(i, j)] + if i == j { 1e-3 } else { 0.0 });
        let inv = reg.inverse().unwrap_or_else(|_| DMatrix::zeros(c, c));
        inv * mt
    } else {
        // M^T (M M^T + λI)^-1
        let gram = m.clone() * mt.clone();
        let reg = DMatrix::<f64>::from_fn(r, r, |i, j| gram[(i, j)] + if i == j { 1e-3 } else { 0.0 });
        let inv = reg.inverse().unwrap_or_else(|_| DMatrix::zeros(r, r));
        mt * inv
    }
}

/// Result of an encode/decode round-trip for a sensory-restoration model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeuroprostheticResult {
    pub stimulus_dim: usize,
    pub n_electrodes: usize,
    pub electrode_drive: Vec<f32>,
    pub reconstructed_percept: Vec<f32>,
    /// Reconstruction error (MSE) — lower is better.
    pub reconstruction_error: f32,
}

/// Encode a stimulus, then decode it back, reporting the reconstruction error.
pub fn model_bidirectional(stimulus: &[f32], preferences: &[Vec<f32>]) -> NeuroprostheticResult {
    let drive = population_vector_encode(stimulus, preferences);
    let recon = decode_percept(&drive, preferences);
    let err = stimulus
        .iter()
        .zip(recon.iter())
        .map(|(a, b)| (a - b).powi(2))
        .sum::<f32>()
        / stimulus.len().max(1) as f32;
    NeuroprostheticResult {
        stimulus_dim: stimulus.len(),
        n_electrodes: preferences.len(),
        electrode_drive: drive,
        reconstructed_percept: recon,
        reconstruction_error: err,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn population_vector_matches_dot_product() {
        let stimulus = vec![1.0, 2.0];
        let prefs = vec![
            vec![1.0, 0.0], // electrode responds to dim 0
            vec![0.0, 1.0], // electrode responds to dim 1
        ];
        let drive = population_vector_encode(&stimulus, &prefs);
        assert!((drive[0] - 1.0).abs() < 1e-5);
        assert!((drive[1] - 2.0).abs() < 1e-5);
    }

    #[test]
    fn bidirectional_reconstruction_low_error() {
        let stimulus = vec![0.5, -0.3, 0.8];
        // Orthonormal-ish preferences -> near-perfect reconstruction.
        let prefs = vec![
            vec![1.0, 0.0, 0.0],
            vec![0.0, 1.0, 0.0],
            vec![0.0, 0.0, 1.0],
            vec![0.5, 0.5, 0.0],
        ];
        let res = model_bidirectional(&stimulus, &prefs);
        assert!(res.reconstruction_error < 1e-4, "recon error {}", res.reconstruction_error);
    }
}
