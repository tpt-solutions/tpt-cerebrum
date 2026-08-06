//! Neural mass / mean-field models.
//!
//! [`JansenRit`] is the canonical three-population (pyramidal / excitatory
//! interneuron / inhibitory interneuron) mean-field model that produces
//! EEG-like macroscopic signals from a small set of coupled population state
//! variables. It is the Phase 3 bridge between Phase 2 micro-scale connectome
//! spiking dynamics and Phase 1 macro-scale chronos (fMRI/EEG) recordings:
//! the same integrator is reused, so a micro-scale simulation can be projected
//! onto a regional mean-field signal without a separate code path.

use crate::ode::{integrate_adaptive, OdeSystem};

/// Jansen-Rit neural mass model (6 state variables).
///
/// State order: `[y0, y0', y2, y2', y4, y4']` where `y0` is the excitatory
/// PSP onto pyramidal cells, `y2` the recurrent-excitatory PSP, and `y4` the
/// inhibitory PSP. Time in seconds.
#[derive(Debug, Clone)]
pub struct JansenRit {
    pub a: f64,
    pub b: f64,
    pub a1: f64,
    pub a2: f64,
    pub a3: f64,
    pub a4: f64,
    pub e0: f64,
    pub r: f64,
    pub c1: f64,
    pub c2: f64,
    pub c3: f64,
    pub c4: f64,
    /// Background input firing rate scale `p0` (Hz-ish).
    pub p0: f64,
    /// External drive added to `p0`.
    pub input: f64,
    pub dt_guide: f64,
}

impl Default for JansenRit {
    fn default() -> Self {
        Self {
            a: 100.0,
            b: 50.0,
            a1: 3.25,
            a2: 22.0,
            a3: 3.25,
            a4: 22.0,
            e0: 2.5,
            r: 0.56,
            c1: 135.0,
            c2: 0.8,
            c3: 135.0,
            c4: 0.25,
            p0: 120.0,
            input: 0.0,
            dt_guide: 0.001,
        }
    }
}

impl JansenRit {
    /// Sigmoid population firing-rate nonlinearity `S(v)`.
    pub fn sigmoid(&self, v: f64) -> f64 {
        self.e0 / (1.0 + (-self.r * v).exp())
    }

    /// The macroscopic EEG-like output: pyramidal cell membrane potential
    /// (excitatory PSP minus inhibitory PSP).
    pub fn output(&self, y: &[f64]) -> f64 {
        y[0] - y[4]
    }
}

impl OdeSystem for JansenRit {
    fn dim(&self) -> usize {
        6
    }

    fn deriv(&self, _t: f64, y: &[f64], dydt: &mut [f64]) {
        let y0 = y[0];
        let y2 = y[2];
        let y4 = y[4];

        let s_e = self.sigmoid(y2 - y4);
        let s_p = self.sigmoid(y0);
        let drive = (self.p0 + self.input) * (self.c2 * s_p + self.c4 * s_p);

        dydt[0] = y[1];
        dydt[1] = self.a1 * self.a * s_e - 2.0 * self.a * y[1] - self.a.powi(2) * y0;
        dydt[2] = y[3];
        dydt[3] = self.a2 * self.a * drive - 2.0 * self.a * y[3] - self.a.powi(2) * y2;
        dydt[4] = y[5];
        dydt[5] = self.a4 * self.b * (self.p0 + self.input) * self.c4 * s_p
            - 2.0 * self.b * y[5]
            - self.b.powi(2) * y4;
    }
}

/// Simulate a Jansen-Rit neural mass for `duration_s`, returning recorded
/// `(time, output)` samples and the mean output over the steady-state window.
pub fn simulate_jansen_rit(
    model: &JansenRit,
    duration_s: f64,
) -> (Vec<(f64, f64)>, f64, usize) {
    let cfg = crate::ode::AdaptiveConfig {
        abs_tol: 1e-7,
        rel_tol: 1e-6,
        h0: model.dt_guide,
        h_min: 1e-7,
        h_max: 0.005,
        safety: 0.9,
    };
    let y0 = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    let traj = integrate_adaptive(model, 0.0, &y0, duration_s, &cfg);

    let mut out = Vec::with_capacity(traj.len());
    let mut sum = 0.0;
    for (t, y) in &traj {
        let o = model.output(y);
        out.push((*t, o));
        sum += o;
    }
    let mean = sum / traj.len().max(1) as f64;
    (out, mean, traj.len())
}
