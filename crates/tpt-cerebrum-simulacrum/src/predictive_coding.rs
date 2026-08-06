//! Predictive-coding framework scaffolding.
//!
//! A minimal but real hierarchical predictive-coding (PC) network for testing
//! theoretical brain-function models. The network minimizes a free-energy /
//! prediction-error objective by (a) iteratively *inferring* hidden states and
//! (b) *learning* the bottom-up and top-down weight matrices.
//!
//! The reference formulation used here is a two-compartment linear PC network:
//!
//! ```text
//!   x  --V-->  h  --W-->  x_hat
//! ```
//!
//! where `h` is inferred to minimise `||x - W h||^2 + ||h - V x||^2`, and the
//! weights `V` (bottom-up) and `W` (top-down) are learned to minimise the same
//! prediction error across a dataset.

use ndarray::{Array1, Array2};

fn sigmoid(x: f64) -> f64 {
    1.0 / (1.0 + (-x).exp())
}

/// A single predictive-coding layer.
#[derive(Debug, Clone)]
pub struct PredictiveCodingLayer {
    /// Bottom-up weights `V` mapping input -> hidden (shape `[hidden, input]`).
    pub v: Array2<f64>,
    /// Top-down weights `W` mapping hidden -> reconstruction (shape `[input, hidden]`).
    pub w: Array2<f64>,
    /// Hidden-unit nonlinearity.
    pub nonlinear: bool,
    /// Learning rate for weight updates.
    pub learn_rate: f64,
    /// Inference step count per presentation.
    pub infer_steps: usize,
    /// Inference learning rate (state update).
    pub infer_rate: f64,
}

impl PredictiveCodingLayer {
    /// Construct with random (small) weights for the given dimensions.
    pub fn new(input_dim: usize, hidden_dim: usize, seed: u64) -> Self {
        let mut s = seed.wrapping_mul(2654435761).wrapping_add(1);
        let mut rnd = |range: f64| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((s >> 33) as f64 / (u64::MAX as f64) - 0.5) * range
        };
        let v = Array2::from_shape_fn((hidden_dim, input_dim), |_| rnd(0.4));
        let w = Array2::from_shape_fn((input_dim, hidden_dim), |_| rnd(0.4));
        Self {
            v,
            w,
            nonlinear: true,
            learn_rate: 0.01,
            infer_steps: 50,
            infer_rate: 0.1,
        }
    }

    fn activation(&self, x: f64) -> f64 {
        if self.nonlinear {
            sigmoid(x)
        } else {
            x
        }
    }

    /// Infer the hidden state for a given input `x`, returning the pre-activation
    /// hidden vector `h_raw`, the (post-activation) hidden vector `h`, and the
    /// final prediction-error energy `||x - W h||^2`.
    pub fn infer(&self, x: &Array1<f64>) -> (Array1<f64>, Array1<f64>, f64) {
        let mut h = Array1::zeros(self.v.nrows());
        let mut h_raw = Array1::zeros(self.v.nrows());
        for _ in 0..self.infer_steps {
            let e_x = x - &self.w.dot(&h);
            let bottom = self.v.dot(x);
            let e_h = &h_raw - &bottom;
            // Gradient of free energy w.r.t. h_raw.
            let d_h = -2.0 * self.w.t().dot(&e_x) + 2.0 * e_h;
            h_raw = &h_raw - self.infer_rate * &d_h;
            for i in 0..h_raw.len() {
                h[i] = self.activation(h_raw[i]);
            }
        }
        let e_x = x - &self.w.dot(&h);
        let energy = e_x.dot(&e_x);
        (h_raw, h, energy)
    }

    /// Learn weights from a dataset of inputs, running inference then updating
    /// `V` (bottom-up) and `W` (top-down). Returns the mean final energy.
    pub fn learn(&mut self, dataset: &[Array1<f64>]) -> f64 {
        let mut total_energy = 0.0;
        for x in dataset {
            let (h_raw, h, energy) = self.infer(x);
            total_energy += energy;
            let e_x = x - &self.w.dot(&h);
            let bottom = self.v.dot(x);
            let e_h = &h_raw - &bottom;

            // W update: descend d/dW ||x - W h||^2 = -2 e_x h^T
            for i in 0..self.w.nrows() {
                for j in 0..self.w.ncols() {
                    self.w[[i, j]] += self.learn_rate * 2.0 * e_x[i] * h[j];
                }
            }
            // V update: descend d/dV ||h_raw - V x||^2 = -2 e_h x^T
            for i in 0..self.v.nrows() {
                for j in 0..self.v.ncols() {
                    self.v[[i, j]] += self.learn_rate * 2.0 * e_h[i] * x[j];
                }
            }
        }
        total_energy / dataset.len().max(1) as f64
    }
}
