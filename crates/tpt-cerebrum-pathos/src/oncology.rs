//! Neuro-Oncology (Cancer) models.
//!
//! Tumor infiltration is modeled as a distance-weighted probability from the
//! tumor center over the macro-scale region layout (MNI152 coordinates), and
//! white-matter disruption is scored on structural tracts whose endpoints fall
//! near the tumor. Blood-Brain Barrier permeability scales with local
//! infiltration. These are anatomical-reference estimates; patient-specific
//! FEM / radiomics refinement is the intended follow-on.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{TumorInfiltrationResult, TumorType};

/// A region with its MNI152 centroid.
#[derive(Debug, Clone)]
pub struct RegionSite {
    pub id: String,
    pub mni: [f32; 3],
}

/// A weighted structural tract between two regions.
#[derive(Debug, Clone)]
pub struct Tract {
    pub source: String,
    pub target: String,
    pub weight: f32,
}

fn dist(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Characteristic infiltration length (mm) per tumor type — gliomas are more
/// diffusely infiltrative than, say, a benign meningioma.
fn infiltration_length(tumor_type: TumorType) -> f32 {
    match tumor_type {
        TumorType::Glioblastoma => 35.0,
        TumorType::LowGradeGlioma => 25.0,
        TumorType::Metastasis => 15.0,
        TumorType::Meningioma => 12.0,
        TumorType::Custom => 20.0,
    }
}

/// BBB permeability multiplier per tumor type (disruption severity).
fn bbb_factor(tumor_type: TumorType) -> f32 {
    match tumor_type {
        TumorType::Glioblastoma => 1.0,
        TumorType::LowGradeGlioma => 0.7,
        TumorType::Metastasis => 0.8,
        TumorType::Meningioma => 0.5,
        TumorType::Custom => 0.7,
    }
}

/// Gaussian proximity of a point to the tumor center.
fn infiltration_at(point: &[f32; 3], center: &[f32; 3], lambda: f32) -> f32 {
    let d = dist(point, center);
    (-(d * d) / (2.0 * lambda * lambda)).exp()
}

/// Compute tumor infiltration, white-matter disruption, and BBB permeability
/// across the region layout.
pub fn model_tumor_infiltration(
    regions: &[RegionSite],
    tracts: &[Tract],
    center: &[f32; 3],
    tumor_type: TumorType,
) -> TumorInfiltrationResult {
    let lambda = infiltration_length(tumor_type);
    let bbb = bbb_factor(tumor_type);

    let mut infiltration_map = HashMap::new();
    for r in regions {
        let p = infiltration_at(&r.mni, center, lambda);
        infiltration_map.insert(r.id.clone(), p);
    }

    let mut wm_disruption = HashMap::new();
    for t in tracts {
        let ps = regions.iter().find(|r| r.id == t.source).map(|r| r.mni);
        let pt = regions.iter().find(|r| r.id == t.target).map(|r| r.mni);
        let val = match (ps, pt) {
            (Some(a), Some(b)) => {
                let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0, (a[2] + b[2]) / 2.0];
                infiltration_at(&mid, center, lambda) * t.weight
            }
            _ => 0.0,
        };
        let key = format!("{}|{}", t.source, t.target);
        wm_disruption.insert(key, val);
    }

    let mut bbb_permeability = HashMap::new();
    for (id, p) in &infiltration_map {
        bbb_permeability.insert(id.clone(), p * bbb);
    }

    TumorInfiltrationResult {
        subject_id: String::new(),
        tumor_type,
        infiltration_map,
        wm_disruption,
        bbb_permeability,
        computed_at: chrono::Utc::now(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infiltration_decreases_with_distance() {
        let regions = vec![
            RegionSite { id: "r0".into(), mni: [0.0, 0.0, 0.0] },
            RegionSite { id: "r1".into(), mni: [10.0, 0.0, 0.0] },
            RegionSite { id: "r2".into(), mni: [60.0, 0.0, 0.0] },
        ];
        let tracts = vec![Tract { source: "r0".into(), target: "r1".into(), weight: 1.0 }];
        let res =
            model_tumor_infiltration(&regions, &tracts, &[0.0, 0.0, 0.0], TumorType::Glioblastoma);
        assert!((res.infiltration_map["r0"] - 1.0).abs() < 1e-5, "center region ~1.0");
        assert!(res.infiltration_map["r1"] < res.infiltration_map["r0"]);
        assert!(
            res.infiltration_map["r2"] < res.infiltration_map["r1"],
            "far region less infiltrated"
        );
        assert!(res.wm_disruption.contains_key("r0|r1"));
        assert!(res.bbb_permeability["r0"] > 0.0);
    }
}
