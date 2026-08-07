//! Proteopathy (tau/amyloid) diffusion over the structural connectome.
//!
//! Models pathological protein spread as a discrete-time diffusion process on
//! the macro-scale structural connectivity graph: each region's pathology
//! burden evolves by (a) propagation along weighted tract edges, (b) linear
//! clearance, and (c) a pinned source at the seeded regions. This is the
//! Phase 4 "tau accumulation propagates along the connectome" model sketched
//! in spec §3; it reuses the custom connectome-store's structural CSR matrix
//! exactly as the cross-phase dependency #5 intends.

use sprs::CsMat;

/// Configuration for a single proteopathy diffusion run.
#[derive(Debug, Clone)]
pub struct DiffusionConfig {
    pub time_steps: usize,
    /// Integration step (arbitrary time units).
    pub dt: f32,
    /// Propagation strength along edges.
    pub diffusion_rate: f32,
    /// Linear clearance (degradation / microglial uptake) rate.
    pub clearance_rate: f32,
    /// Scales incoming edge weights (connectivity_weight).
    pub connectivity_weight: f32,
    /// Region indices that act as continuous sources (burden pinned to 1.0).
    pub seed_indices: Vec<usize>,
}

/// Result of a diffusion run: `history[t][region]` pathology burden, plus the
/// final per-region burden for convenience.
#[derive(Debug, Clone)]
pub struct DiffusionOutput {
    pub history: Vec<Vec<f32>>,
    pub final_burden: Vec<f32>,
}

/// Run proteopathy diffusion on a structural adjacency matrix `adj`
/// (region × region, weights = tract strength). Returns the time course and
/// final burden per region.
pub fn graph_diffusion(adj: &CsMat<f32>, cfg: &DiffusionConfig) -> DiffusionOutput {
    let n = adj.rows();
    // Row-normalised transition matrix P[i][j] = weight(i->j) / sum(weights(i)),
    // scaled by connectivity_weight. Pathological protein flows j -> i.
    let mut p = vec![vec![0.0f32; n]; n];
    for (i, row) in adj.outer_iterator().enumerate() {
        for (j, &w) in row.iter() {
            if w > 0.0 {
                p[j][i] += w; // accumulate incoming weight at destination i
            }
        }
    }
    for i in 0..n {
        let sum: f32 = p.iter().map(|row| row[i]).sum();
        if sum > 0.0 {
            for row in p.iter_mut() {
                row[i] = (row[i] / sum) * cfg.connectivity_weight;
            }
        }
    }

    let mut c = vec![0.0f32; n];
    for &s in &cfg.seed_indices {
        if s < n {
            c[s] = 1.0;
        }
    }

    let mut history = Vec::with_capacity(cfg.time_steps + 1);
    history.push(c.clone());

    for _ in 0..cfg.time_steps {
        let mut next = vec![0.0f32; n];
        for i in 0..n {
            let mut inflow = 0.0;
            for j in 0..n {
                inflow += p[j][i] * c[j];
            }
            // Standard graph-diffusion discretization: burden diffuses *in*
            // from neighbours and *out* of the node (proportional to its own
            // burden), plus linear clearance. The outflow term is required for
            // mass conservation and numerical stability — without it the
            // spectral radius of the update exceeds 1 and burdens diverge.
            next[i] = c[i] * (1.0 - cfg.clearance_rate * cfg.dt - cfg.diffusion_rate * cfg.dt)
                + cfg.diffusion_rate * cfg.dt * inflow;
        }
        // Pinned continuous sources.
        for &s in &cfg.seed_indices {
            if s < n {
                next[s] = 1.0;
            }
        }
        c = next;
        history.push(c.clone());
    }

    DiffusionOutput {
        history,
        final_burden: c,
    }
}

/// Convenience: final burden for the seeded regions is always 1.0 (sources),
/// and burden should be non-negative and finite everywhere.
pub fn is_valid(output: &DiffusionOutput) -> bool {
    output
        .final_burden
        .iter()
        .all(|&b| b.is_finite() && b >= 0.0)
}
