//! Neurodegeneration (Longevity) models.
//!
//! - BrainAGE: a linear regressor mapping regional structural features to a
//!   predicted brain age; the gap (predicted − chronological) is the
//!   acceleration biomarker. Coefficients here are a *demonstration* model to be
//!   replaced by a trained regressor; the math (dot product + intercept) is the
//!   production path.
//! - Fluid-biomarker tracking: longitudinal CSF / plasma analytes (e.g. p-tau,
//!   Aβ42) accumulated as samples and reduced to a linearized trend slope.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// A trained (or demonstration) BrainAGE linear model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrainAgeModel {
    pub coefficients: Vec<f32>,
    pub intercept: f32,
    pub feature_names: Vec<String>,
}

impl BrainAgeModel {
    /// A small demonstration model: features are assumed to be
    /// `[mean_region_volume_mm3 (normalized), cortical_thickness_idx,
    ///  ventricular_volume_idx, mean_suvr]`. Coefficients are illustrative.
    pub fn demonstration() -> Self {
        Self {
            coefficients: vec![-0.8, -0.5, 1.2, 0.9],
            intercept: 50.0,
            feature_names: vec![
                "mean_region_volume".into(),
                "cortical_thickness".into(),
                "ventricular_volume".into(),
                "mean_suvr".into(),
            ],
        }
    }

    /// Predict brain age from a feature vector. Returns `None` if the feature
    /// dimension mismatches the model.
    pub fn predict(&self, features: &[f32]) -> Option<f32> {
        if features.len() != self.coefficients.len() {
            return None;
        }
        let mut y = self.intercept;
        for (c, x) in self.coefficients.iter().zip(features) {
            y += c * x;
        }
        Some(y)
    }

    /// |coefficient| per feature, normalized to sum 1 — a simple importance proxy.
    pub fn feature_importance(&self) -> HashMap<String, f32> {
        let total: f32 = self.coefficients.iter().map(|c| c.abs()).sum();
        self.feature_names
            .iter()
            .zip(self.coefficients.iter())
            .map(|(n, c)| (n.clone(), if total > 0.0 { c.abs() / total } else { 0.0 }))
            .collect()
    }
}

/// Brain-age gap = predicted − chronological (positive => older-appearing brain).
pub fn brain_age_gap(chronological_age: f32, predicted_age: f32) -> f32 {
    predicted_age - chronological_age
}

/// One longitudinal fluid-biomarker sample.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FluidBiomarkerSample {
    /// Time of sample in years (e.g. subject age or study time).
    pub t_years: f32,
    /// Analyte value (arbitrary units; e.g. CSF p-tau concentration).
    pub value: f32,
}

/// Ordinary-least-squares slope of biomarker versus time. A positive slope for
/// a pathological analyte (e.g. p-tau) indicates accumulation.
pub fn biomarker_trend(samples: &[FluidBiomarkerSample]) -> f32 {
    let n = samples.len() as f32;
    if n < 2.0 {
        return 0.0;
    }
    let mt: f32 = samples.iter().map(|s| s.t_years).sum::<f32>() / n;
    let mv: f32 = samples.iter().map(|s| s.value).sum::<f32>() / n;
    let mut num = 0.0f32;
    let mut den = 0.0f32;
    for s in samples {
        num += (s.t_years - mt) * (s.value - mv);
        den += (s.t_years - mt) * (s.t_years - mt);
    }
    if den == 0.0 {
        0.0
    } else {
        num / den
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brain_age_linear_and_gap() {
        let m = BrainAgeModel::demonstration();
        let f = [1.0, 1.0, 0.0, 0.0];
        // intercept + (-0.8)*1 + (-0.5)*1 = 48.7
        let pred = m.predict(&f).unwrap();
        assert!((pred - 48.7).abs() < 1e-4);
        assert!((brain_age_gap(46.0, pred) - 2.7).abs() < 1e-4);
        let imp = m.feature_importance();
        assert!((imp.values().sum::<f32>() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn biomarker_trend_positive_for_accumulation() {
        let samples = vec![
            FluidBiomarkerSample { t_years: 60.0, value: 10.0 },
            FluidBiomarkerSample { t_years: 65.0, value: 14.0 },
            FluidBiomarkerSample { t_years: 70.0, value: 18.0 },
        ];
        let slope = biomarker_trend(&samples);
        assert!(slope > 0.0, "accumulating analyte should have +slope");
        // exact OLS slope for (60,10),(65,14),(70,18) is 0.8.
        assert!((slope - 0.8).abs() < 1e-4);
    }
}
