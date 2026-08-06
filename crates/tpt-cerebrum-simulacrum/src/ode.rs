//! Ordinary differential equation integrators.
//!
//! Provides fixed-step explicit methods (Euler, classical RK4) and an
//! adaptive-step embedded Runge-Kutta-Fehlberg (RKF45) method with local-error
//! control. The adaptive method is the numerical-stability workhorse for the
//! stiff biophysical (Hodgkin-Huxley) and neural-mass solvers: it shrinks the
//! step where the trajectory is stiff and grows it where the system is smooth,
//! keeping a requested accuracy without hand-tuning `dt`.

/// A first-order ODE system `dy/dt = f(t, y)`.
pub trait OdeSystem {
    /// Dimensionality of the state vector.
    fn dim(&self) -> usize;
    /// Write `f(t, y)` into `dydt` (same length as `y`).
    fn deriv(&self, t: f64, y: &[f64], dydt: &mut [f64]);
}

/// Fixed-step integration methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixedMethod {
    Euler,
    RungeKutta4,
}

/// Integrate a fixed `dt` from `t0` (state `y0`) up to `t_end`.
///
/// Returns the recorded `(t, y)` samples (including the initial state).
pub fn integrate_fixed<S: OdeSystem>(
    system: &S,
    method: FixedMethod,
    t0: f64,
    y0: &[f64],
    t_end: f64,
    dt: f64,
) -> Vec<(f64, Vec<f64>)> {
    assert!(dt > 0.0, "dt must be positive");
    assert!(t_end >= t0, "t_end must be >= t0");

    let n = system.dim();
    let mut t = t0;
    let mut y = y0.to_vec();
    let mut out = Vec::new();
    out.push((t, y.clone()));

    let mut k1 = vec![0.0; n];
    let mut k2 = vec![0.0; n];
    let mut k3 = vec![0.0; n];
    let mut k4 = vec![0.0; n];
    let mut tmp = vec![0.0; n];

    while t < t_end - 1e-12 {
        let h = if t + dt > t_end { t_end - t } else { dt };

        match method {
            FixedMethod::Euler => {
                system.deriv(t, &y, &mut k1);
                for i in 0..n {
                    y[i] += h * k1[i];
                }
            }
            FixedMethod::RungeKutta4 => {
                system.deriv(t, &y, &mut k1);
                for i in 0..n {
                    tmp[i] = y[i] + 0.5 * h * k1[i];
                }
                system.deriv(t + 0.5 * h, &tmp, &mut k2);
                for i in 0..n {
                    tmp[i] = y[i] + 0.5 * h * k2[i];
                }
                system.deriv(t + 0.5 * h, &tmp, &mut k3);
                for i in 0..n {
                    tmp[i] = y[i] + h * k3[i];
                }
                system.deriv(t + h, &tmp, &mut k4);
                for i in 0..n {
                    y[i] += (h / 6.0) * (k1[i] + 2.0 * k2[i] + 2.0 * k3[i] + k4[i]);
                }
            }
        }

        t += h;
        out.push((t, y.clone()));
    }

    out
}

/// Error-control configuration for [`integrate_adaptive`].
#[derive(Debug, Clone)]
pub struct AdaptiveConfig {
    /// Per-step absolute tolerance.
    pub abs_tol: f64,
    /// Per-step relative tolerance.
    pub rel_tol: f64,
    /// Initial step size.
    pub h0: f64,
    /// Minimum allowed step size (error below this => bail with what we have).
    pub h_min: f64,
    /// Maximum allowed step size.
    pub h_max: f64,
    /// Safety factor on the step-size update.
    pub safety: f64,
}

impl Default for AdaptiveConfig {
    fn default() -> Self {
        Self {
            abs_tol: 1e-6,
            rel_tol: 1e-4,
            h0: 1e-2,
            h_min: 1e-9,
            h_max: 1.0,
            safety: 0.9,
        }
    }
}

/// Integrate with the embedded Runge-Kutta-Fehlberg (RKF45) method and local
/// error control, shrinking/growing the step to meet `abs_tol`/`rel_tol`.
///
/// Returns the recorded `(t, y)` samples (including the initial state).
pub fn integrate_adaptive<S: OdeSystem>(
    system: &S,
    t0: f64,
    y0: &[f64],
    t_end: f64,
    cfg: &AdaptiveConfig,
) -> Vec<(f64, Vec<f64>)> {
    assert!(t_end >= t0, "t_end must be >= t0");

    let n = system.dim();
    let mut t = t0;
    let mut y = y0.to_vec();
    let mut h = cfg.h0.min(cfg.h_max).max(cfg.h_min);
    if t + h > t_end {
        h = t_end - t;
    }

    let mut out = Vec::new();
    out.push((t, y.clone()));

    // RKF45 stage buffers.
    let mut k1 = vec![0.0; n];
    let mut k2 = vec![0.0; n];
    let mut k3 = vec![0.0; n];
    let mut k4 = vec![0.0; n];
    let mut k5 = vec![0.0; n];
    let mut k6 = vec![0.0; n];
    let mut y_tmp = vec![0.0; n];
    let mut y_4 = vec![0.0; n];
    let mut y_5 = vec![0.0; n];
    let mut err = vec![0.0; n];

    // RKF45 coefficients (Fehlberg).
    const A2: f64 = 1.0 / 4.0;
    const A3: f64 = 3.0 / 8.0;
    const A31: f64 = 3.0 / 32.0;
    const A4: f64 = 12.0 / 13.0;
    const A41: f64 = 1932.0 / 2197.0;
    const A42: f64 = -7200.0 / 2197.0;
    const A43: f64 = 7296.0 / 2197.0;
    const A5: f64 = 1.0;
    const A51: f64 = 439.0 / 216.0;
    const A52: f64 = -8.0;
    const A53: f64 = 3680.0 / 513.0;
    const A54: f64 = -845.0 / 4104.0;
    const A6: f64 = 1.0 / 2.0;
    const A61: f64 = -8.0 / 27.0;
    const A62: f64 = 2.0;
    const A63: f64 = -3544.0 / 2565.0;
    const A64: f64 = 1859.0 / 4104.0;
    const A65: f64 = -11.0 / 40.0;

    const B4_1: f64 = 25.0 / 216.0;
    const B4_3: f64 = 1408.0 / 2565.0;
    const B4_4: f64 = 2197.0 / 4104.0;
    const B4_5: f64 = -1.0 / 5.0;

    const B5_1: f64 = 16.0 / 135.0;
    const B5_3: f64 = 6656.0 / 12825.0;
    const B5_4: f64 = 28561.0 / 56430.0;
    const B5_5: f64 = -9.0 / 50.0;
    const B5_6: f64 = 2.0 / 55.0;

    let mut guard = 0usize;
    let max_steps = 10_000_000;

    while t < t_end - 1e-12 {
        if guard > max_steps {
            break;
        }
        guard += 1;

        if h < cfg.h_min {
            h = cfg.h_min;
        }
        if t + h > t_end {
            h = t_end - t;
        }

        // k1
        system.deriv(t, &y, &mut k1);
        // k2
        for i in 0..n {
            y_tmp[i] = y[i] + h * A2 * k1[i];
        }
        system.deriv(t + A2 * h, &y_tmp, &mut k2);
        // k3
        for i in 0..n {
            y_tmp[i] = y[i] + h * (A31 * k1[i] + A3 * k2[i]);
        }
        system.deriv(t + A3 * h, &y_tmp, &mut k3);
        // k4
        for i in 0..n {
            y_tmp[i] = y[i] + h * (A41 * k1[i] + A42 * k2[i] + A43 * k3[i]);
        }
        system.deriv(t + A4 * h, &y_tmp, &mut k4);
        // k5
        for i in 0..n {
            y_tmp[i] = y[i] + h * (A51 * k1[i] + A52 * k2[i] + A53 * k3[i] + A54 * k4[i]);
        }
        system.deriv(t + A5 * h, &y_tmp, &mut k5);
        // k6
        for i in 0..n {
            y_tmp[i] = y[i]
                + h * (A61 * k1[i] + A62 * k2[i] + A63 * k3[i] + A64 * k4[i] + A65 * k5[i]);
        }
        system.deriv(t + A6 * h, &y_tmp, &mut k6);

        // 4th- and 5th-order solutions.
        for i in 0..n {
            y_4[i] = y[i]
                + h * (B4_1 * k1[i] + B4_3 * k3[i] + B4_4 * k4[i] + B4_5 * k5[i]);
            y_5[i] = y[i]
                + h * (B5_1 * k1[i] + B5_3 * k3[i] + B5_4 * k4[i] + B5_5 * k5[i] + B5_6 * k6[i]);
            let scal = cfg.abs_tol + cfg.rel_tol * y[i].abs();
            err[i] = (y_5[i] - y_4[i]).abs() / scal.max(1e-300);
        }

        // LTE estimate (max scaled error component).
        let mut max_err = 0.0;
        for &e in &err {
            if e > max_err {
                max_err = e;
            }
        }

        if max_err <= 1.0 || h <= cfg.h_min {
            // Accept step (also accept if we can't shrink further).
            t += h;
            y.copy_from_slice(&y_5);
            out.push((t, y.clone()));
        }

        if max_err > 0.0 && max_err.is_finite() {
            let factor =
                (cfg.safety * (1.0 / max_err).powf(0.2)).clamp(0.1, 5.0);
            h *= factor;
        }
        if h > cfg.h_max {
            h = cfg.h_max;
        }
    }

    out
}
