//! Biophysical spiking-network solvers.
//!
//! Two reference neuron models are provided:
//!
//! * [`HodgkinHuxley`] — the conductance-based HH model (4 state variables
//!   `V, m, h, n`). Stiff; integrated with the adaptive RKF45 integrator.
//! * [`Izhikevich`] — the 2-variable phenomenological model (cheap enough for
//!   large populations; integrated with fixed-step RK4 or Euler).
//!
//! [`SpikingNetwork`] ties a population of neurons together through an optional
//! connectivity (weight) matrix, recording spike times, per-neuron voltage
//! traces, and a summed local-field-potential proxy.

use crate::ode::{integrate_adaptive, integrate_fixed, FixedMethod, OdeSystem};

/// Output of a spiking-network simulation.
#[derive(Debug, Clone)]
pub struct SpikingOutput {
    /// Spike times (seconds) per neuron index.
    pub spike_times: Vec<Vec<f64>>,
    /// Voltage trace per neuron: `(time, voltage)` samples.
    pub voltage_traces: Vec<Vec<(f64, f64)>>,
    /// Local-field-potential proxy: population-averaged membrane potential
    /// sampled on the recording grid.
    pub lfp_proxy: Vec<(f64, f64)>,
    /// Total simulated time (seconds).
    pub duration_s: f64,
    /// Number of integration steps taken.
    pub steps: usize,
}

impl SpikingOutput {
    /// Mean firing rate (Hz) across the population.
    pub fn mean_firing_rate_hz(&self) -> f64 {
        if self.spike_times.is_empty() || self.duration_s <= 0.0 {
            return 0.0;
        }
        let total: usize = self.spike_times.iter().map(|s| s.len()).sum();
        total as f64 / (self.spike_times.len() as f64 * self.duration_s)
    }
}

/// Hodgkin-Huxley single-compartment neuron.
///
/// State vector order: `[V (mV), m, h, n]`. Time in seconds, conductances in
/// mS/cm², currents in µA/cm². Reversal potentials in mV.
#[derive(Debug, Clone)]
pub struct HodgkinHuxley {
    pub g_na: f64,
    pub g_k: f64,
    pub g_l: f64,
    pub e_na: f64,
    pub e_k: f64,
    pub e_l: f64,
    pub c_m: f64,
    /// Applied current (µA/cm²).
    pub i_ext: f64,
    /// Spike detection threshold (mV).
    pub spike_threshold: f64,
    /// Integration step guide for the adaptive solver.
    pub dt_guide: f64,
}

impl Default for HodgkinHuxley {
    fn default() -> Self {
        Self {
            g_na: 120.0,
            g_k: 36.0,
            g_l: 0.3,
            e_na: 50.0,
            e_k: -77.0,
            e_l: -54.387,
            c_m: 1.0,
            i_ext: 10.0,
            spike_threshold: 0.0,
            dt_guide: 0.01,
        }
    }
}

fn alpha_m(v: f64) -> f64 {
    0.1 * (v + 40.0) / (1.0 - (-(v + 40.0) / 10.0).exp())
}
fn beta_m(v: f64) -> f64 {
    4.0 * (-(v + 65.0) / 18.0).exp()
}
fn alpha_h(v: f64) -> f64 {
    0.07 * (-(v + 65.0) / 20.0).exp()
}
fn beta_h(v: f64) -> f64 {
    1.0 / (1.0 + (-(v + 35.0) / 10.0).exp())
}
fn alpha_n(v: f64) -> f64 {
    0.01 * (v + 55.0) / (1.0 - (-(v + 55.0) / 10.0).exp())
}
fn beta_n(v: f64) -> f64 {
    0.125 * (-(v + 65.0) / 80.0).exp()
}

impl OdeSystem for HodgkinHuxley {
    fn dim(&self) -> usize {
        4
    }

    fn deriv(&self, _t: f64, y: &[f64], dydt: &mut [f64]) {
        let v = y[0];
        let m = y[1];
        let h = y[2];
        let n = y[3];

        let i_na = self.g_na * m.powi(3) * h * (v - self.e_na);
        let i_k = self.g_k * n.powi(4) * (v - self.e_k);
        let i_l = self.g_l * (v - self.e_l);

        dydt[0] = (self.i_ext - i_na - i_k - i_l) / self.c_m;
        dydt[1] = alpha_m(v) * (1.0 - m) - beta_m(v) * m;
        dydt[2] = alpha_h(v) * (1.0 - h) - beta_h(v) * h;
        dydt[3] = alpha_n(v) * (1.0 - n) - beta_n(v) * n;
    }
}

/// Integrate a single Hodgkin-Huxley neuron.
///
/// The HH equations are expressed in **millisecond** time units; `duration_s`
/// (seconds) is converted internally. Returns `(time_s, V)` samples and the
/// detected spike times (seconds).
pub fn simulate_hh(
    neuron: &HodgkinHuxley,
    duration_s: f64,
    record_step: usize,
) -> (Vec<(f64, f64)>, Vec<f64>, usize) {
    let cfg = crate::ode::AdaptiveConfig {
        abs_tol: 1e-6,
        rel_tol: 1e-5,
        h0: neuron.dt_guide,
        h_min: 1e-8,
        h_max: 0.05,
        safety: 0.9,
    };
    let y0 = [-65.0, 0.05, 0.6, 0.32];
    // HH state/rate functions use ms; convert the requested duration.
    let dur_ms = duration_s * 1000.0;
    let traj = integrate_adaptive(neuron, 0.0, &y0, dur_ms, &cfg);

    let mut trace = Vec::new();
    let mut spikes = Vec::new();
    let mut prev_v = y0[0];
    for (i, (t, y)) in traj.iter().enumerate() {
        if i % record_step == 0 {
            trace.push((t / 1000.0, y[0]));
        }
        // Upward zero-crossing through threshold => spike.
        if prev_v < neuron.spike_threshold && y[0] >= neuron.spike_threshold {
            spikes.push(t / 1000.0);
        }
        prev_v = y[0];
    }
    (trace, spikes, traj.len())
}

/// Izhikevich single-compartment neuron.
///
/// State vector order: `[v, u]`. Parameters `a, b, c, d` follow the canonical
/// Izhikevich (2003) convention. `v` in mV-ish units, `u` is the recovery
/// variable.
#[derive(Debug, Clone)]
pub struct Izhikevich {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub i_ext: f64,
    pub v_peak: f64,
    pub v_reset: f64,
}

impl Default for Izhikevich {
    fn default() -> Self {
        // Regular spiking (RS) type.
        Self {
            a: 0.02,
            b: 0.2,
            c: -65.0,
            d: 8.0,
            i_ext: 5.0,
            v_peak: 30.0,
            v_reset: -65.0,
        }
    }
}

impl OdeSystem for Izhikevich {
    fn dim(&self) -> usize {
        2
    }

    fn deriv(&self, _t: f64, y: &[f64], dydt: &mut [f64]) {
        let v = y[0];
        let u = y[1];
        dydt[0] = 0.04 * v * v + 5.0 * v + 140.0 - u + self.i_ext;
        dydt[1] = self.a * (self.b * v - u);
    }
}

/// A population of neurons with an optional synaptic connectivity matrix.
#[derive(Debug, Clone)]
pub struct SpikingNetwork {
    /// Per-neuron Izhikevich parameters.
    pub neurons: Vec<Izhikevich>,
    /// Coupling weights `w[i][j]`: influence of neuron `j` on neuron `i`.
    pub weights: Option<Vec<Vec<f64>>>,
    /// Synaptic input gain applied to weighted coupling.
    pub coupling_gain: f64,
    /// Fixed integration step (seconds).
    pub dt: f64,
    /// Number of recorded samples retained per neuron (0 => record every step).
    pub record_every: usize,
}

impl SpikingNetwork {
    pub fn new(neurons: Vec<Izhikevich>, dt: f64) -> Self {
        Self {
            neurons,
            weights: None,
            coupling_gain: 0.0,
            dt,
            record_every: 0,
        }
    }

    /// Simulate the network for `duration_s`, resolving synaptic coupling
    /// instantaneously at each step.
    pub fn run(&self, duration_s: f64) -> SpikingOutput {
        let n = self.neurons.len();
        let steps = (duration_s / self.dt).ceil() as usize;
        let record_every = if self.record_every == 0 { 1 } else { self.record_every };

        let mut v = vec![0.0; n];
        // Initialize each neuron at its reset potential.
        for (i, neu) in self.neurons.iter().enumerate() {
            v[i] = neu.c;
        }
        let mut u: Vec<f64> = self
            .neurons
            .iter()
            .enumerate()
            .map(|(i, neu)| neu.b * v[i])
            .collect();

        let mut spike_times: Vec<Vec<f64>> = vec![Vec::new(); n];
        let mut voltage_traces: Vec<Vec<(f64, f64)>> = vec![Vec::new(); n];
        let mut lfp = Vec::new();

        let weights = self.weights.as_ref();

        for step in 0..steps {
            let t = step as f64 * self.dt;

            // Synaptic drive from spikes (instantaneous coupling).
            let mut drive = vec![0.0; n];
            if let Some(w) = weights {
                for i in 0..n {
                    let mut s = 0.0;
                    for j in 0..n {
                        // Couple via current membrane potential of source.
                        s += w[i][j] * (v[j] - self.neurons[j].v_reset);
                    }
                    drive[i] = self.coupling_gain * s;
                }
            }

            for i in 0..n {
                let neu = &self.neurons[i];
                let state = [v[i], u[i]];
                let peak = neu.v_peak;
                let mut local = neu.clone();
                local.i_ext = neu.i_ext + drive[i];
                // The Izhikevich equations are in millisecond time units, so the
                // per-step interval is `dt * 1000` ms (dt is stored in seconds).
                let h_ms = self.dt * 1000.0;
                let traj = integrate_fixed(
                    &local,
                    FixedMethod::RungeKutta4,
                    0.0,
                    &state,
                    h_ms,
                    h_ms,
                );
                let last = traj.last().unwrap();
                v[i] = last.1[0];
                u[i] = last.1[1];

                if v[i] >= peak {
                    spike_times[i].push(t);
                    v[i] = neu.c;
                    u[i] += neu.d;
                }
            }

            if step % record_every == 0 {
                let mean_v: f64 = v.iter().sum::<f64>() / n as f64;
                lfp.push((t, mean_v));
                for i in 0..n {
                    voltage_traces[i].push((t, v[i]));
                }
            }
        }

        SpikingOutput {
            spike_times,
            voltage_traces,
            lfp_proxy: lfp,
            duration_s,
            steps,
        }
    }
}
