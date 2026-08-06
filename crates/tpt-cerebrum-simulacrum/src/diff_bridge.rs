//! Differentiable-programming bridge.
//!
//! A small gradient-descent optimizer that fits a model's scalar parameters to
//! empirical target data by numerical differentiation of a scalar loss. This
//! is the Phase 3 parameter-fitting path for the biophysical / neural-mass
//! solvers: a user supplies (a) a parametric forward model and (b) empirical
//! observations, and the bridge returns parameters that minimise the modelling
//! error. The numerical-gradient approach keeps the bridge backend-agnostic
//! (no autodiff dependency) while remaining a genuine differentiable fitter;
//! swapping in a PyTorch/JAX backend (per the ADR) is a drop-in change behind
//! the same `fit` surface.

use std::sync::Arc;

/// A differentiable forward model: maps a parameter vector to a scalar loss
/// given fixed empirical observations.
pub trait DifferentiableModel: Send + Sync {
    /// Number of free parameters.
    fn n_params(&self) -> usize;
    /// Evaluate the scalar loss `L(theta)`.
    fn loss(&self, theta: &[f64]) -> f64;
}

/// Gradient-descent optimizer configuration.
#[derive(Debug, Clone)]
pub struct GradDescentConfig {
    pub learning_rate: f64,
    pub max_iters: usize,
    /// Finite-difference step for numerical gradient.
    pub eps: f64,
    /// Stop when `||gradient|| < tol`.
    pub tol: f64,
}

impl Default for GradDescentConfig {
    fn default() -> Self {
        Self {
            learning_rate: 0.1,
            max_iters: 500,
            eps: 1e-5,
            tol: 1e-6,
        }
    }
}

/// Result of a fitting run.
#[derive(Debug, Clone)]
pub struct FitResult {
    pub params: Vec<f64>,
    pub final_loss: f64,
    pub iterations: usize,
    pub loss_history: Vec<f64>,
}

/// Fit `model`'s parameters to empirical data via numerical-gradient descent.
pub fn fit(model: Arc<dyn DifferentiableModel>, init: &[f64], cfg: &GradDescentConfig) -> FitResult {
    let n = model.n_params();
    let mut theta = init.to_vec();
    let mut loss_history = Vec::with_capacity(cfg.max_iters);

    for iter in 0..cfg.max_iters {
        let loss = model.loss(&theta);
        loss_history.push(loss);

        // Central-difference numerical gradient.
        let mut grad = vec![0.0; n];
        let mut theta_plus = theta.clone();
        let mut theta_minus = theta.clone();
        for i in 0..n {
            theta_plus[i] += cfg.eps;
            theta_minus[i] -= cfg.eps;
            let lp = model.loss(&theta_plus);
            let lm = model.loss(&theta_minus);
            grad[i] = (lp - lm) / (2.0 * cfg.eps);
            theta_plus[i] = theta[i];
            theta_minus[i] = theta[i];
        }

        let gnorm: f64 = grad.iter().map(|g| g * g).sum::<f64>().sqrt();
        if gnorm < cfg.tol {
            break;
        }

        for i in 0..n {
            theta[i] -= cfg.learning_rate * grad[i];
        }
        let _ = iter;
    }

    let final_loss = model.loss(&theta);
    loss_history.push(final_loss);

    FitResult {
        params: theta,
        final_loss,
        iterations: loss_history.len(),
        loss_history,
    }
}

/// Example: a Hodgkin-Huxley model whose injected current `i_ext` is fit to a
/// target mean firing rate. Demonstrates the bridge driving a biophysical
/// solver (see [`crate::biophysical`]) from empirical observations.
pub struct HhRateFit {
    pub target_rate_hz: f64,
    pub duration_s: f64,
    pub base_hh: crate::biophysical::HodgkinHuxley,
}

impl DifferentiableModel for HhRateFit {
    fn n_params(&self) -> usize {
        1
    }
    fn loss(&self, theta: &[f64]) -> f64 {
        let mut hh = self.base_hh.clone();
        // theta[0] is the injected current; must stay positive.
        hh.i_ext = theta[0].max(0.0);
        let (_trace, spikes, _steps) = crate::biophysical::simulate_hh(&hh, self.duration_s, 50);
        let rate = spikes.len() as f64 / self.duration_s;
        (rate - self.target_rate_hz).powi(2)
    }
}
