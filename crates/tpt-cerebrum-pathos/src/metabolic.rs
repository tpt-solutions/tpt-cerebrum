//! Neuro-Metabolic (Diabetes) models — "Type 3 Diabetes" / cerebral insulin
//! resistance.
//!
//! Cerebral metabolic rate of glucose (CMRglc) is derived from FDG-PET
//! standardized uptake values (SUV) via the Patlak-style lumped-constant
//! scaling, and neurovascular uncoupling is quantified as the demand/supply
//! mismatch between metabolic rate and perfusion.

use std::collections::HashMap;

/// Convert regional SUV to CMRglc (µmol/100g/min) via the lumped constant.
///
/// `cmrglc = (suv / suv_global_mean) * reference_cmrglc * LC * (plasma_glucose /
/// 100.0)`. `reference_cmrglc` is the whole-brain reference rate (~0.3
/// µmol/100g/min at normal glycemia).
pub fn cmrglc_from_suv(
    suv: &HashMap<String, f32>,
    lumped_constant: f32,
    plasma_glucose_mg_dl: f32,
    reference_cmrglc: f32,
) -> HashMap<String, f32> {
    let global_mean = if suv.is_empty() {
        1.0
    } else {
        suv.values().sum::<f32>() / suv.len() as f32
    };
    let glycemia = (plasma_glucose_mg_dl / 100.0).clamp(0.1, 5.0);
    suv.iter()
        .map(|(k, &v)| {
            let norm = if global_mean > 0.0 { v / global_mean } else { 0.0 };
            (k.clone(), norm * reference_cmrglc * lumped_constant * glycemia)
        })
        .collect()
}

/// Neurovascular uncoupling index per region = metabolic demand / perfusion.
/// A value > 1 indicates the tissue is metabolically under-supplied (a marker
/// of cerebral insulin resistance / small-vessel dysfunction).
pub fn neurovascular_uncoupling(
    cmrglc: &HashMap<String, f32>,
    perfusion: &HashMap<String, f32>,
) -> HashMap<String, f32> {
    cmrglc
        .iter()
        .map(|(k, &d)| {
            let supply = perfusion.get(k).copied().unwrap_or(1.0);
            (k.clone(), if supply > 0.0 { d / supply } else { 0.0 })
        })
        .collect()
}

/// Insulin-resistance index (0..1): how far the global mean CMRglc sits below
/// the healthy reference, scaled by hyperglycemia.
pub fn insulin_resistance_index(global_cmrglc: f32, healthy_reference: f32, plasma_glucose_mg_dl: f32) -> f32 {
    if healthy_reference <= 0.0 {
        return 0.0;
    }
    let sup = (plasma_glucose_mg_dl / 90.0).clamp(0.5, 3.0);
    let deficit = (healthy_reference - global_cmrglc) / healthy_reference;
    (deficit * sup).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmrglc_scales_with_suv_and_glucose() {
        let mut suv = HashMap::new();
        suv.insert("A".into(), 1.0f32);
        suv.insert("B".into(), 2.0f32);
        let out = cmrglc_from_suv(&suv, 0.5, 90.0, 0.3);
        // Global mean of {1.0, 2.0} is 1.5, so A's normalized value is
        // 1.0/1.5 = 0.6667 => 0.6667*0.3*0.5*0.9 = 0.09
        assert!((out["A"] - 0.09).abs() < 1e-5);
        assert!(out["B"] > out["A"], "higher SUV -> higher CMRglc");
    }

    #[test]
    fn uncoupling_high_when_underperfused() {
        let mut cmr = HashMap::new();
        cmr.insert("A".into(), 0.3f32);
        let mut perf = HashMap::new();
        perf.insert("A".into(), 0.15f32); // half the demand
        let nu = neurovascular_uncoupling(&cmr, &perf);
        assert!((nu["A"] - 2.0).abs() < 1e-5);
    }

    #[test]
    fn insulin_resistance_rises_with_hyperglycemia() {
        let lo = insulin_resistance_index(0.2, 0.3, 90.0);
        let hi = insulin_resistance_index(0.2, 0.3, 180.0);
        assert!(hi > lo, "hyperglycemia should raise the index");
    }
}
