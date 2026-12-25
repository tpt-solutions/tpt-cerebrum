//! Neuromodulation electric-field simulation (quasi-static approximation).
//!
//! A best-effort first-order solver for DBS / TMS / tDCS electric fields: in a
//! homogeneous, isotropic medium of conductivity `σ`, each electrode contact is
//! treated as a current monopole. The potential is the superposition
//! `Φ(r) = Σ_i I_i / (4πσ |r − r_i|)` and the field `E = −∇Φ`. Bipolar
//! montages (anode + return) fall out by superposition. This is the standard
//! low-order estimate used to seed patient-specific FEM solvers (spec §4); the
//! `patient_anatomy_path` FEM refinement is the follow-on, not done here.

/// A current source/sink electrode contact.
#[derive(Debug, Clone, Copy)]
pub struct Electrode {
    pub position: [f32; 3],
    /// Signed current (A); positive = source (anode), negative = sink (cathode).
    pub current: f32,
}

fn sub(a: &[f32; 3], b: &[f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn norm_squared(d: &[f32; 3]) -> f32 {
    d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
}

/// Electric potential (V) at `point` from a set of electrode monopoles.
pub fn potential(point: &[f32; 3], electrodes: &[Electrode], sigma: f32) -> f32 {
    let mut phi = 0.0f32;
    for e in electrodes {
        let d = sub(point, &e.position);
        let r = (norm_squared(&d) + 1e-9).sqrt();
        phi += e.current / (4.0 * std::f32::consts::PI * sigma * r);
    }
    phi
}

/// Electric field vector `E = −∇Φ` (V/m) at `point`.
pub fn field(point: &[f32; 3], electrodes: &[Electrode], sigma: f32) -> [f32; 3] {
    let mut e = [0.0f32; 3];
    let k = 4.0 * std::f32::consts::PI * sigma;
    for el in electrodes {
        let d = sub(point, &el.position);
        let r2 = norm_squared(&d) + 1e-9;
        let r = r2.sqrt();
        // dΦ/dr = -I / (4πσ r²); E = -∇Φ = Σ I (r - r_i) / (4πσ |r - r_i|³)
        for c in 0..3 {
            e[c] += el.current * d[c] / (k * r2 * r);
        }
    }
    e
}

/// Magnitude of the electric field (V/m) at `point`.
pub fn field_magnitude(point: &[f32; 3], electrodes: &[Electrode], sigma: f32) -> f32 {
    let e = field(point, electrodes, sigma);
    (e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt()
}

/// Sample the field magnitude over a regular grid centred on `center`,
/// returning `(points, magnitudes)` for downstream activation/coverage stats.
pub fn sample_grid(
    center: &[f32; 3],
    half_extent: f32,
    step: f32,
    electrodes: &[Electrode],
    sigma: f32,
) -> (Vec<[f32; 3]>, Vec<f32>) {
    let mut points = Vec::new();
    let mut mags = Vec::new();
    let n = ((2.0 * half_extent / step).floor() as i32).max(1);
    for i in -n..=n {
        for j in -n..=n {
            for k in -n..=n {
                let pt = [
                    center[0] + i as f32 * step,
                    center[1] + j as f32 * step,
                    center[2] + k as f32 * step,
                ];
                points.push(pt);
                mags.push(field_magnitude(&pt, electrodes, sigma));
            }
        }
    }
    (points, mags)
}
