//! tpt-cerebrum-simulacrum: Biophysical simulation & theoretical models (Phase 3)
//!
//! This crate implements:
//! - Biophysical spiking-network solvers (Hodgkin-Huxley, Izhikevich)
//! - Neural mass / mean-field models bridging micro to macro
//! - Differentiable programming bridge for parameter fitting
//! - Predictive-coding and RL framework scaffolding
//!
//! The numerical engines live in their own modules and are pure, database-free
//! functions so they can be unit-tested against known reference solutions and
//! reused from the GPU path (the `gpu_accelerated` flag documents where the
//! solver is offloaded to `tpt-gpu`'s CUDA runtime).

pub mod biophysical;
pub mod diff_bridge;
pub mod neural_mass;
pub mod ode;
pub mod predictive_coding;
pub mod rl;

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use ndarray::{Array1, Array2};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::{info, instrument};
use uuid::Uuid;

use tpt_cerebrum_core::{CapabilityToken, CerebrumCore};
use tpt_cerebrum_audit::AuditOutcome;

/// Errors for simulacrum operations
#[derive(Error, Debug)]
pub enum SimulacrumError {
    #[error("Simulation failed: {0}")]
    SimulationError(String),
    #[error("Solver failed: {0}")]
    SolverError(String),
    #[error("Parameter fitting failed: {0}")]
    FittingError(String),
    #[error("Invalid model configuration: {0}")]
    InvalidConfig(String),
    #[error("Unauthorized: {0}")]
    Unauthorized(String),
}

/// Simulation configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulationConfig {
    pub model_type: ModelType,
    pub duration_ms: f32,
    pub dt_ms: f32,
    pub solver: SolverType,
    pub gpu_accelerated: bool,
    pub parameters: HashMap<String, f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelType {
    HodgkinHuxley,
    Izhikevich,
    AdEx,
    NeuralMass,
    MeanField,
    PredictiveCoding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SolverType {
    Euler,
    RungeKutta4,
    ExponentialEuler,
    AdaptiveStep,
}

impl Default for SimulationConfig {
    fn default() -> Self {
        Self {
            model_type: ModelType::Izhikevich,
            duration_ms: 1000.0,
            dt_ms: 0.1,
            solver: SolverType::AdaptiveStep,
            gpu_accelerated: false,
            parameters: HashMap::new(),
        }
    }
}

/// Number of neurons to simulate for population models (default 10).
fn population_size(params: &HashMap<String, f32>) -> usize {
    params
        .get("n_neurons")
        .and_then(|v| {
            let n = *v as usize;
            if n > 0 {
                Some(n)
            } else {
                None
            }
        })
        .unwrap_or(10)
}

/// Simulation result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulationResult {
    pub simulation_id: String,
    pub config: SimulationConfig,
    pub spike_trains: Option<Vec<Vec<f32>>>, // [neuron][spike_times (s)]
    pub voltage_traces: Option<Array2<f32>>, // [time][neuron]
    pub lfp_proxy: Option<Array1<f32>>,
    pub metadata: HashMap<String, String>,
    pub computed_at: DateTime<Utc>,
}

/// The simulacrum module for biophysical simulation
pub struct SimulacrumModule {
    core: Arc<CerebrumCore>,
    default_config: SimulationConfig,
}

impl SimulacrumModule {
    /// Create a new simulacrum module
    pub fn new(core: Arc<CerebrumCore>, default_config: SimulationConfig) -> Self {
        Self {
            core,
            default_config,
        }
    }

    /// Run a biophysical simulation for the requested model type.
    #[instrument(skip(self, token), fields(subject_id = %subject_id))]
    pub async fn run_simulation(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        config: SimulationConfig,
    ) -> Result<SimulationResult> {
        self.core
            .verify_and_audit(
                token,
                "simulation_output",
                "write",
                None,
                Some(subject_id),
                Some(&format!("simulation:{}", subject_id)),
                AuditOutcome::Success,
            )
            .await?;

        info!(model = ?config.model_type, "Running simulation for {}", subject_id);

        let duration_s = config.duration_ms as f64 / 1000.0;
        let mut metadata = HashMap::new();

        let (spike_trains, voltage_traces, lfp) = match config.model_type {
            ModelType::HodgkinHuxley => {
                let hh = biophysical::HodgkinHuxley::default();
                let (trace, spikes, steps) = biophysical::simulate_hh(&hh, duration_s, 20);
                metadata.insert("steps".to_string(), steps.to_string());
                let spikes_f: Vec<f32> = spikes.iter().map(|s| *s as f32).collect();
                let vals: Vec<f32> = trace.iter().map(|(_, v)| *v as f32).collect();
                let vtrace = Array2::from_shape_vec((trace.len(), 1), vals.clone())
                    .context("voltage trace shape")?;
                // LFP proxy for a single neuron is its membrane potential.
                let lfp_arr = Array1::from(vals);
                (Some(vec![spikes_f]), Some(vtrace), Some(lfp_arr))
            }
            ModelType::Izhikevich => {
                let n = population_size(&config.parameters);
                let neurons = vec![biophysical::Izhikevich::default(); n];
                let net = biophysical::SpikingNetwork::new(neurons, config.dt_ms as f64 / 1000.0);
                let out = net.run(duration_s);
                metadata.insert("n_neurons".to_string(), n.to_string());
                let spikes_f: Vec<Vec<f32>> = out
                    .spike_times
                    .iter()
                    .map(|s| s.iter().map(|x| *x as f32).collect())
                    .collect();
                let (rows, cols, flat) = flatten_traces(&out.voltage_traces);
                let vtrace = Array2::from_shape_vec((rows, cols), flat)
                    .context("voltage trace shape")?;
                let lfp_arr = Array1::from(out.lfp_proxy.iter().map(|(_, v)| *v as f32).collect::<Vec<f32>>());
                (Some(spikes_f), Some(vtrace), Some(lfp_arr))
            }
            ModelType::NeuralMass | ModelType::MeanField => {
                let model = neural_mass::JansenRit::default();
                let (trace, mean, steps) = neural_mass::simulate_jansen_rit(&model, duration_s);
                metadata.insert("steps".to_string(), steps.to_string());
                metadata.insert("mean_output".to_string(), format!("{:.4}", mean));
                let vals: Vec<f32> = trace.iter().map(|(_, v)| *v as f32).collect();
                let lfp_arr = Array1::from(vals);
                (None, None, Some(lfp_arr))
            }
            ModelType::AdEx | ModelType::PredictiveCoding => {
                return Err(SimulacrumError::InvalidConfig(format!(
                    "{:?} is not a spiking-network solver; use run_predictive_coding",
                    config.model_type
                ))
                .into());
            }
        };

        let result = SimulationResult {
            simulation_id: Uuid::new_v4().to_string(),
            config,
            spike_trains,
            voltage_traces,
            lfp_proxy: lfp,
            metadata,
            computed_at: Utc::now(),
        };

        // Phase 3 write-back: land trajectories in TSDB and the run + connectome
        // scope relationally so the simulation is queryable like any other signal.
        // Spiking-network models are abstract (no connectome nodes), so the touched
        // node set is empty here; neural-mass runs pass their region ids below.
        let neuron_traces = voltage_to_neuron_traces(&result.voltage_traces);
        let lfp_slice = result.lfp_proxy.as_ref().map(|a| a.to_vec());
        let mean_output = mean_output_from_metadata(&result.metadata);
        self.core
            .persist_simulation(
                subject_id,
                &result.simulation_id,
                &result.simulation_id,
                model_type_str(result.config.model_type),
                solver_type_str(result.config.solver),
                result.config.gpu_accelerated,
                result.config.duration_ms,
                result.config.dt_ms,
                &result.config.parameters,
                result.computed_at,
                &neuron_traces,
                lfp_slice.as_deref(),
                mean_output,
                &[],
            )
            .await?;

        Ok(result)
    }

    /// Fit model parameters to empirical data via the differentiable bridge.
    pub async fn fit_parameters(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        target_rate_hz: f64,
        init_current: f64,
    ) -> Result<HashMap<String, f32>> {
        self.core
            .verify_and_audit(
                token,
                "simulation_output",
                "read",
                None,
                Some(subject_id),
                Some(&format!("fitting:{}", subject_id)),
                AuditOutcome::Success,
            )
            .await?;

        let base = biophysical::HodgkinHuxley::default();
        let fit_model = diff_bridge::HhRateFit {
            target_rate_hz,
            duration_s: 1.0,
            base_hh: base,
        };
        let cfg = diff_bridge::GradDescentConfig {
            learning_rate: 2.0,
            max_iters: 200,
            eps: 1e-4,
            tol: 1e-4,
        };
        let result = diff_bridge::fit(std::sync::Arc::new(fit_model), &[init_current], &cfg);

        let mut out = HashMap::new();
        out.insert("i_ext".to_string(), result.params[0] as f32);
        out.insert("final_loss".to_string(), result.final_loss as f32);
        Ok(out)
    }

    /// Run the Jansen-Rit neural-mass model bridging micro- to macro-scale.
    pub async fn run_neural_mass(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        region_ids: &[String],
    ) -> Result<SimulationResult> {
        self.core
            .verify_and_audit(
                token,
                "simulation_output",
                "write",
                None,
                Some(subject_id),
                Some(&format!("neural_mass:{}", subject_id)),
                AuditOutcome::Success,
            )
            .await?;

        info!(regions = region_ids.len(), "Running neural mass for {}", subject_id);
        let model = neural_mass::JansenRit::default();
        let (trace, mean, steps) = neural_mass::simulate_jansen_rit(&model, 2.0);
        let mut metadata = HashMap::new();
        metadata.insert("regions".to_string(), region_ids.len().to_string());
        metadata.insert("steps".to_string(), steps.to_string());
        metadata.insert("mean_output".to_string(), format!("{:.4}", mean));

        let lfp_arr = Array1::from(trace.iter().map(|(_, v)| *v as f32).collect::<Vec<f32>>());
        let result = SimulationResult {
            simulation_id: Uuid::new_v4().to_string(),
            config: self.default_config.clone(),
            spike_trains: None,
            voltage_traces: None,
            lfp_proxy: Some(lfp_arr),
            metadata,
            computed_at: Utc::now(),
        };

        // Phase 3 write-back: a neural-mass run is built on the macro-scale
        // connectome, so the touched region ids are recorded in the connectome-store.
        let lfp_slice = result.lfp_proxy.as_ref().map(|a| a.to_vec());
        let mean_output = mean_output_from_metadata(&result.metadata);
        self.core
            .persist_simulation(
                subject_id,
                &result.simulation_id,
                &result.simulation_id,
                "neural_mass",
                solver_type_str(result.config.solver),
                result.config.gpu_accelerated,
                result.config.duration_ms,
                result.config.dt_ms,
                &result.config.parameters,
                result.computed_at,
                &[],
                lfp_slice.as_deref(),
                mean_output,
                region_ids,
            )
            .await?;

        Ok(result)
    }

    /// Train a predictive-coding layer and return the final reconstruction error.
    pub async fn run_predictive_coding(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        dataset: Vec<ndarray::Array1<f32>>,
    ) -> Result<f64> {
        self.core
            .verify_and_audit(
                token,
                "simulation_output",
                "read",
                None,
                Some(subject_id),
                Some(&format!("pc:{}", subject_id)),
                AuditOutcome::Success,
            )
            .await?;

        let mut layer = predictive_coding::PredictiveCodingLayer::new(8, 4, 42);
        layer.nonlinear = false; // linear PC: well-posed for the scaffold
        let f64_data: Vec<Array1<f64>> = dataset
            .iter()
            .map(|a| a.mapv(|x| x as f64))
            .collect();
        let energy = layer.learn(&f64_data);
        Ok(energy)
    }

    /// Run REINFORCE policy-gradient on a supplied MDP and return learned logits.
    pub async fn run_rl(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        mdp: &dyn rl::Mdp,
    ) -> Result<Array2<f32>> {
        self.core
            .verify_and_audit(
                token,
                "simulation_output",
                "read",
                None,
                Some(subject_id),
                Some(&format!("rl:{}", subject_id)),
                AuditOutcome::Success,
            )
            .await?;

        let logits = rl::reinforce(mdp, 200, 0.05, 0.99, 7);
        Ok(logits.mapv(|x| x as f32))
    }
}

/// Flatten per-neuron `(t, v)` traces into a `[time][neuron]` matrix.
fn flatten_traces(traces: &[Vec<(f64, f64)>]) -> (usize, usize, Vec<f32>) {
    let rows = traces.first().map(|t| t.len()).unwrap_or(0);
    let cols = traces.len();
    let mut flat = vec![0.0f32; rows * cols];
    for (j, tr) in traces.iter().enumerate() {
        for (i, (_, v)) in tr.iter().enumerate() {
            flat[i * cols + j] = *v as f32;
        }
    }
    (rows, cols, flat)
}

fn model_type_str(m: ModelType) -> &'static str {
    match m {
        ModelType::HodgkinHuxley => "hodgkin_huxley",
        ModelType::Izhikevich => "izhikevich",
        ModelType::AdEx => "adex",
        ModelType::NeuralMass => "neural_mass",
        ModelType::MeanField => "mean_field",
        ModelType::PredictiveCoding => "predictive_coding",
    }
}

fn solver_type_str(s: SolverType) -> &'static str {
    match s {
        SolverType::Euler => "euler",
        SolverType::RungeKutta4 => "rk4",
        SolverType::ExponentialEuler => "exp_euler",
        SolverType::AdaptiveStep => "adaptive",
    }
}

/// Convert a `[time][neuron]` voltage matrix into per-neuron `[neuron][time]` slices
/// for TSDB write-back.
fn voltage_to_neuron_traces(vt: &Option<Array2<f32>>) -> Vec<Vec<f32>> {
    match vt {
        Some(m) => {
            let n = m.ncols();
            (0..n).map(|j| m.column(j).to_vec()).collect()
        }
        None => Vec::new(),
    }
}

/// Re-key the `mean_output` metadata value into an `f64` for relational storage.
fn mean_output_from_metadata(meta: &HashMap<String, String>) -> Option<f64> {
    meta.get("mean_output").and_then(|s| s.parse::<f64>().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simulation_config_default() {
        let config = SimulationConfig::default();
        assert_eq!(config.model_type, ModelType::Izhikevich);
        assert_eq!(config.dt_ms, 0.1);
    }

    #[test]
    fn test_ode_euler_linear() {
        // dy/dt = -2 y, y(0)=1 => y(t) = exp(-2 t). At t=1 => exp(-2) ≈ 0.1353.
        struct Lin;
        impl ode::OdeSystem for Lin {
            fn dim(&self) -> usize {
                1
            }
            fn deriv(&self, _t: f64, y: &[f64], dydt: &mut [f64]) {
                dydt[0] = -2.0 * y[0];
            }
        }
        let traj = ode::integrate_fixed(&Lin, ode::FixedMethod::Euler, 0.0, &[1.0], 1.0, 0.0001);
        let last = traj.last().unwrap().1[0];
        assert!((last - (-2.0f64).exp()).abs() < 0.01, "got {last}");
    }

    #[test]
    fn test_ode_rk4_linear() {
        struct Lin;
        impl ode::OdeSystem for Lin {
            fn dim(&self) -> usize {
                1
            }
            fn deriv(&self, _t: f64, y: &[f64], dydt: &mut [f64]) {
                dydt[0] = -2.0 * y[0];
            }
        }
        let traj = ode::integrate_fixed(&Lin, ode::FixedMethod::RungeKutta4, 0.0, &[1.0], 1.0, 0.01);
        let last = traj.last().unwrap().1[0];
        assert!((last - (-2.0f64).exp()).abs() < 1e-6, "got {last}");
    }

    #[test]
    fn test_ode_adaptive_linear() {
        struct Lin;
        impl ode::OdeSystem for Lin {
            fn dim(&self) -> usize {
                1
            }
            fn deriv(&self, _t: f64, y: &[f64], dydt: &mut [f64]) {
                dydt[0] = -2.0 * y[0];
            }
        }
        let cfg = ode::AdaptiveConfig {
            rel_tol: 1e-9,
            abs_tol: 1e-11,
            ..Default::default()
        };
        let traj = ode::integrate_adaptive(&Lin, 0.0, &[1.0], 1.0, &cfg);
        let last = traj.last().unwrap().1[0];
        assert!((last - (-2.0f64).exp()).abs() < 1e-4, "got {last}");
    }

    #[test]
    fn test_hh_spikes_with_current() {
        let hh = biophysical::HodgkinHuxley::default();
        let (_trace, spikes, _steps) = biophysical::simulate_hh(&hh, 0.05, 20);
        assert!(!spikes.is_empty(), "HH neuron with i_ext=10 should spike");
    }

    #[test]
    fn test_hh_no_spikes_without_current() {
        let hh = biophysical::HodgkinHuxley { i_ext: 0.0, ..Default::default() };
        let (_trace, spikes, _steps) = biophysical::simulate_hh(&hh, 0.05, 20);
        assert!(spikes.is_empty(), "HH neuron with i_ext=0 should not spike");
    }

    #[test]
    fn test_izhikevich_network_runs() {
        let neurons = vec![biophysical::Izhikevich::default(); 5];
        let net = biophysical::SpikingNetwork::new(neurons, 1e-3);
        let out = net.run(0.2);
        assert_eq!(out.spike_times.len(), 5);
        assert!(out.duration_s > 0.0);
        let total: usize = out.spike_times.iter().map(|s| s.len()).sum();
        assert!(total > 0, "RS Izhikevich neurons should spike within 200 ms");
    }

    #[test]
    fn test_jansen_rit_bounded() {
        let model = neural_mass::JansenRit::default();
        let (trace, mean, _steps) = neural_mass::simulate_jansen_rit(&model, 2.0);
        assert!(trace.len() > 10);
        for (_, v) in &trace {
            assert!(v.abs() < 1e4, "output should stay bounded, got {v}");
        }
        assert!(mean.is_finite());
    }

    #[test]
    fn test_predictive_coding_learns() {
        let mut layer = predictive_coding::PredictiveCodingLayer::new(4, 2, 1);
        layer.nonlinear = false;
        let data: Vec<Array1<f64>> = (0..20)
            .map(|_| Array1::from_vec(vec![0.5, -0.3, 0.8, -0.1]))
            .collect();
        let e0 = layer.learn(&data);
        let e1 = layer.learn(&data);
        assert!(e1 <= e0 + 1e-9, "energy should not increase: {e0} -> {e1}");
    }

    #[test]
    fn test_q_learning_reaches_goal() {
        let gw = rl::GridWorld { n: 6 };
        let (_q, policy) = rl::tabular_q_learn(&gw, 500, 0.1, 0.99, 0.2, 1);
        // From every state, following the greedy policy should move right.
        for s in 0..5 {
            assert_eq!(policy[s], 1, "state {s} should choose right");
        }
    }

    #[test]
    fn test_reinforce_converges() {
        let gw = rl::GridWorld { n: 5 };
        let logits = rl::reinforce(&gw, 400, 0.05, 0.99, 3);
        // Right action logit should dominate left at the start state.
        assert!(logits[[0, 1]] > logits[[0, 0]], "policy should prefer right");
    }
}
