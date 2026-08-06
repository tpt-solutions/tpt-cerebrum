//! Drift-diffusion model (DDM) parameter estimation.
//!
//! Implements the **EZ-diffusion** closed-form estimator (Wagenmakers, van der
//! Maas & Grasman, 2007): from three summary statistics of a behavioural
//! experiment — mean reaction time (`mean_rt`), RT variance (`var_rt`), and
//! accuracy (`p_correct`) — it recovers the drift rate `v`, boundary
//! separation `a`, and non-decision time `ter` without numerical optimisation.

/// Estimated drift-diffusion parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct DdmEstimate {
    pub drift_rate: f64,
    pub boundary_separation: f64,
    pub non_decision_time: f64,
}

/// EZ-diffusion estimate from summary statistics.
///
/// * `mean_rt` — mean reaction time (seconds) across all trials.
/// * `var_rt` — variance of reaction times (seconds²).
/// * `p_correct` — proportion of correct responses in (0, 1).
pub fn ez_diffusion(mean_rt: f64, var_rt: f64, p_correct: f64) -> DdmEstimate {
    let pc = p_correct.clamp(1e-6, 1.0 - 1e-6);
    let log_pc = (pc / (1.0 - pc)).ln();

    // Information accumulation rate (drift rate).
    let v = ((log_pc * (pc.powi(2) - (1.0 - pc).powi(2))) / var_rt.sqrt()).abs();

    // Boundary separation.
    let a = (var_rt * (pc.powi(2) * (1.0 - pc).powi(2)) / v.powi(2)).powf(0.25);

    // Non-decision time.
    let ter = mean_rt - (a / (2.0 * v)) * log_pc;

    DdmEstimate {
        drift_rate: v,
        boundary_separation: a,
        non_decision_time: ter,
    }
}

/// Estimate DDM parameters directly from raw per-trial data.
pub fn fit_ddm(reaction_times: &[f64], correct: &[bool]) -> DdmEstimate {
    assert_eq!(reaction_times.len(), correct.len());
    let n = reaction_times.len();

    let mean_rt = reaction_times.iter().sum::<f64>() / n as f64;
    let var_rt = {
        let m = mean_rt;
        reaction_times.iter().map(|r| (r - m).powi(2)).sum::<f64>() / n as f64
    };
    let p_correct = correct.iter().filter(|&&c| c).count() as f64 / n as f64;

    ez_diffusion(mean_rt, var_rt, p_correct)
}
