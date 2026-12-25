//! Real-time BCI decoding algorithms.
//!
//! Two reference decoders turn binned neural population activity (e.g. spike
//! counts / LFP power per channel, per time window) into kinematic trajectories:
//!
//! - [`RidgeDecoder`] — a Wiener / ridge-regression filter (`y = X·W + b`), the
//!   workhorse for cursor / endpoint decoding. Closed-form ridge solution.
//! - [`KalmanDecoder`] — a linear-Gaussian Kalman filter with a constant-velocity
//!   state model, giving recursive, low-latency online decoding suitable for a
//!   robotic-arm loop built on the Phase 1 edge stream.

use ndarray::{s, Array1, Array2};
use tpt_math_linalg_dense::DMatrix;
use serde::{Deserialize, Serialize};

/// Ridge (Wiener) decoder: `kinematics = neural_features · W + b`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RidgeDecoder {
    /// `(n_channels, output_dim)` weights.
    pub weights: Vec<Vec<f32>>,
    /// `(output_dim,)` bias.
    pub bias: Vec<f32>,
}

impl RidgeDecoder {
    /// Calibrate from training pairs `(neural, kinematics)` of shape
    /// `(n_samples, n_channels)` and `(n_samples, output_dim)` respectively.
    /// `lambda` is the ridge regularization strength.
    pub fn calibrate(neural: &Array2<f32>, kinematics: &Array2<f32>, lambda: f32) -> Self {
        let n = neural.nrows();
        let c = neural.ncols();
        let dim = kinematics.ncols();
        let m = c + 1;

        // Normal equations are accumulated in f64 and solved with `tpt-math`,
        // whose inverse is defined for f64 only.
        let mut xtx = vec![0.0f64; m * m];
        let mut xty = vec![0.0f64; m * dim];
        for s in 0..n {
            for i in 0..c {
                let xi = neural[[s, i]] as f64;
                for j in 0..c {
                    xtx[i * m + j] += xi * neural[[s, j]] as f64;
                }
                xtx[i * m + c] += xi;
                xtx[c * m + i] += xi;
                for d in 0..dim {
                    xty[i * dim + d] += xi * kinematics[[s, d]] as f64;
                }
            }
            // The bias-row (column `c`) normal-equation sums are already
            // accumulated by the inner `i` loop above (`xtx[(c, i)] += xi`),
            // so the ones on the diagonal are the only remaining term here.
            // (Accumulating `neural[s, j]` again would double-count the bias
            // row and corrupt the ridge solution.)
            xtx[c * m + c] += 1.0;
            for d in 0..dim {
                xty[c * dim + d] += kinematics[[s, d]] as f64;
            }
        }
        for i in 0..m {
            xtx[i * m + i] += lambda as f64;
        }

        let xtx = DMatrix::<f64>::from_row_slice(m, m, &xtx);
        let xty = DMatrix::<f64>::from_row_slice(m, dim, &xty);
        let sol = xtx
            .inverse()
            .expect("ridge normal matrix must be invertible")
            * xty;

        let mut weights = vec![vec![0.0f32; dim]; c];
        let mut bias = vec![0.0f32; dim];
        for d in 0..dim {
            for i in 0..c {
                weights[i][d] = sol[(i, d)] as f32;
            }
            bias[d] = sol[(c, d)] as f32;
        }
        Self { weights, bias }
    }

    /// Decode a feature matrix `(n_windows, n_channels)` into kinematics
    /// `(n_windows, output_dim)`.
    pub fn decode(&self, neural: &Array2<f32>) -> Array2<f32> {
        let (w, c) = (self.weights.len(), self.weights.len());
        let _ = c;
        let n_windows = neural.nrows();
        let dim = self.bias.len();
        let mut out = Array2::<f32>::zeros((n_windows, dim));
        for r in 0..n_windows {
            for d in 0..dim {
                let mut acc = self.bias[d];
                for i in 0..w {
                    acc += neural[[r, i]] * self.weights[i][d];
                }
                out[[r, d]] = acc;
            }
        }
        out
    }

    /// Coefficient of determination of the fit on `(neural, kinematics)`.
    pub fn r_squared(&self, neural: &Array2<f32>, kinematics: &Array2<f32>) -> f32 {
        let pred = self.decode(neural);
        let n = kinematics.nrows();
        let dim = kinematics.ncols();
        let mut ss_res = 0.0f32;
        let mut ss_tot = 0.0f32;
        for d in 0..dim {
            let mean: f32 = (0..n).map(|r| kinematics[[r, d]]).sum::<f32>() / n as f32;
            for r in 0..n {
                ss_res += (kinematics[[r, d]] - pred[[r, d]]).powi(2);
                ss_tot += (kinematics[[r, d]] - mean).powi(2);
            }
        }
        if ss_tot == 0.0 {
            0.0
        } else {
            1.0 - ss_res / ss_tot
        }
    }
}

/// Linear-Gaussian Kalman filter for online kinematic decoding.
///
/// State `x = [pos; vel]` (2·dim). Constant-velocity transition; the neural
/// feature vector is the (linear) observation.
pub struct KalmanDecoder {
    dim: usize,
    state: Array1<f32>,
    cov: Array2<f32>,
    f: Array2<f32>, // transition
    h: Array2<f32>, // observation
    q: Array2<f32>, // process noise
    r: Array2<f32>, // observation noise
}

impl KalmanDecoder {
    /// Build a filter for `dim` kinematic outputs. `dt` is the decode step (s).
    pub fn new(dim: usize, dt: f32, obs_dim: usize, process_noise: f32, obs_noise: f32) -> Self {
        let s = 2 * dim;
        let mut f = Array2::<f32>::zeros((s, s));
        for i in 0..dim {
            f[[i, i]] = 1.0;
            f[[i, i + dim]] = dt;
            f[[i + dim, i + dim]] = 1.0;
        }
        let mut h = Array2::<f32>::zeros((obs_dim, s));
        for i in 0..obs_dim.min(dim) {
            h[[i, i]] = 1.0;
        }
        let q = Array2::<f32>::from_diag(&Array1::from_elem(s, process_noise));
        let r = Array2::<f32>::from_diag(&Array1::from_elem(obs_dim, obs_noise));
        let cov = Array2::<f32>::from_diag(&Array1::from_elem(s, 1.0));
        Self {
            dim,
            state: Array1::zeros(s),
            cov,
            f,
            h,
            q,
            r,
        }
    }

    /// Advance one step given a neural-feature observation vector.
    pub fn update(&mut self, observation: &Array1<f32>) -> Array1<f32> {
        // Predict
        self.state = self.f.dot(&self.state);
        self.cov = self.f.dot(&self.cov).dot(&self.f.t()) + &self.q;

        // Kalman gain K = cov H^T (H cov H^T + R)^-1
        let ht = self.h.t();
        let s_mat = self.h.dot(&self.cov).dot(&ht) + &self.r;
        let s_inv_f64 = DMatrix::<f64>::from_fn(s_mat.nrows(), s_mat.ncols(), |i, j| s_mat[[i, j]] as f64)
            .inverse()
            .expect("innovation covariance must be invertible");
        let s_inv = Array2::<f32>::from_shape_fn((s_mat.nrows(), s_mat.ncols()), |(i, j)| s_inv_f64[(i, j)] as f32);
        let k = self.cov.dot(&ht).dot(&s_inv);

        // Update
        let y = observation - self.h.dot(&self.state);
        self.state = &self.state + k.dot(&y);
        self.cov = (Array2::<f32>::from_diag(&Array1::from_elem(self.cov.nrows(), 1.0)) - k.dot(&self.h)).dot(&self.cov);

        self.state.slice(s![0..self.dim]).to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ndarray::array;

    #[test]
    fn ridge_recovers_linear_mapping() {
        // y = 2*x0 + 3*x1 exactly.
        let neural = array![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
        let kin = array![[0.0], [2.0], [3.0], [5.0]];
        let dec = RidgeDecoder::calibrate(&neural, &kin, 0.0);
        let r2 = dec.r_squared(&neural, &kin);
        assert!((r2 - 1.0).abs() < 1e-4, "exact linear fit R2=1, got {r2}");
        let out = dec.decode(&neural);
        assert!((out[[3, 0]] - 5.0).abs() < 1e-3);
    }

    #[test]
    fn kalman_tracks_ramp() {
        let mut kf = KalmanDecoder::new(1, 0.1, 1, 1e-3, 1e-2);
        // Observation = position (noisy). True ramp 0 -> 1.
        let mut last = 0.0f32;
        for t in 1..=20 {
            let obs = array![t as f32 * 0.05];
            let est = kf.update(&obs);
            last = est[0];
        }
        assert!(last > 0.7, "Kalman should track the ramp, got {last}");
    }
}
