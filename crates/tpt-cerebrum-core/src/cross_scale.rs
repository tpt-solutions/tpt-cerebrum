//! Cross-scale MSCG consolidation + tau (proteopathy) reference diffusion model.
//!
//! Hardware-free reference implementation for the Phase 4 "consolidation + federation
//! core" prep. It operates on the existing [`ConnectomeStore`] (no new storage engine):
//!
//! - [`UnifiedMscg`] consolidates all store nodes and the structural-tract adjacency
//!   into a single matrix form usable by cross-scale algorithms.
//! - [`TauDiffusionModel`] is a susceptibility-weighted network-diffusion reference
//!   model (`x' = (1-beta)*x + beta*A_norm*x`) — the spec §3 tau-spread worked example.
//! - [`cross_scale_join`] is the *true* cross-scale join (k-hop traversal returning
//!   `target`-type nodes), replacing the old same-hemisphere stub.
//!
//! Real fitting/validation of the tau / pathology models against imaging,
//! electrophysiology, and clinical labels is explicitly deferred (see
//! `plans/phase4-prep.md`).

use std::collections::HashMap;

use anyhow::{Context, Result};
use sprs::{CsMat, TriMat};
use tpt_cerebrum_connectome_store::{ConnectomeNode, ConnectomeStore, NodeType};

/// Unified multi-scale connectome graph (MSCG) consolidation.
pub struct UnifiedMscg {
    /// All node ids, in CSR/index order (matches `structural_adj` row/column indexing).
    pub node_ids: Vec<String>,
    /// Node-type lookup keyed by node id.
    pub node_types: HashMap<String, NodeType>,
    /// Structural-tract adjacency among every node (weights = `EdgeAttributes::weight`),
    /// stored as `f64` for the diffusion math.
    pub structural_adj: CsMat<f64>,
}

impl UnifiedMscg {
    /// Build the unified MSCG from a connectome store: the structural-tract adjacency
    /// among every node (rows/cols indexed by [`ConnectomeStore::node_ids`] order).
    pub fn build(store: &ConnectomeStore) -> Result<Self> {
        let node_ids = store.node_ids();
        let n = node_ids.len();

        // The structural CSR is keyed by the same index_map as `node_ids`, but it is
        // `f32`; rebuild an `f64` view so the diffusion math does not truncate.
        let csr_f32 = store.get_structural_csr()?;
        let mut tri = TriMat::new((n, n));
        for (_, (r, c)) in csr_f32.iter() {
            let w = csr_f32.get(r, c).copied().unwrap_or(0.0);
            if w != 0.0 {
                tri.add_triplet(r, c, w as f64);
            }
        }
        let structural_adj = tri.to_csr();

        let mut node_types = HashMap::with_capacity(n);
        for id in &node_ids {
            if let Some(node) = store.get_node(id) {
                node_types.insert(id.clone(), node.node_type);
            }
        }

        Ok(Self { node_ids, node_types, structural_adj })
    }
}

/// Susceptibility-weighted network diffusion reference model for tau spread.
///
/// `A_norm` is the degree-normalized (row-stochastic) structural adjacency, so a
/// single step redistributes each node's load across its structural neighbors
/// proportional to edge weight.
pub struct TauDiffusionModel {
    /// Row-stochastic normalized adjacency `A_norm`.
    adjacency: CsMat<f64>,
    node_ids: Vec<String>,
    beta: f64,
}

impl TauDiffusionModel {
    /// Build from a consolidated MSCG with the given susceptibility weight `beta`
    /// (0 = frozen, 1 = pure diffusion).
    pub fn from_mscg(mscg: &UnifiedMscg, beta: f64) -> Self {
        let n = mscg.structural_adj.rows();

        // Row sums via a manual CSR scatter over the stored entries.
        let mut row_sums = vec![0.0f64; n];
        for (w, (r, _c)) in mscg.structural_adj.iter() {
            row_sums[r] += *w;
        }

        // Degree-normalize each row: A_norm[i][j] = A[i][j] / sum_j A[i][j].
        let mut tri = TriMat::new((n, n));
        for (w, (r, c)) in mscg.structural_adj.iter() {
            let rs = row_sums[r];
            if rs > 0.0 {
                tri.add_triplet(r, c, *w / rs);
            }
        }
        let adjacency = tri.to_csr();

        Self { adjacency, node_ids: mscg.node_ids.clone(), beta }
    }

    /// Run the diffusion for `steps` iterations, seeded at the given node ids
    /// (each seeded node starts at load 1.0). Returns per-node pathology load.
    pub fn simulate(&self, seed: &[String], steps: usize) -> HashMap<String, f64> {
        let n = self.node_ids.len();
        let mut x = vec![0.0f64; n];
        for s in seed {
            if let Some(idx) = self.node_ids.iter().position(|i| i == s) {
                x[idx] = 1.0;
            }
        }

        for _ in 0..steps {
            // A * x via manual CSR scatter.
            let mut ax = vec![0.0f64; n];
            for (w, (r, c)) in self.adjacency.iter() {
                ax[r] += *w * x[c];
            }
            for i in 0..n {
                x[i] = (1.0 - self.beta) * x[i] + self.beta * ax[i];
            }
        }

        let mut loads = HashMap::with_capacity(n);
        for (i, id) in self.node_ids.iter().enumerate() {
            loads.insert(id.clone(), x[i]);
        }
        loads
    }
}

/// Return node ids whose pathology load meets or exceeds `threshold`, ordered by
/// descending load (most-affected first).
pub fn affected_regions(loads: &HashMap<String, f64>, threshold: f64) -> Vec<String> {
    let mut out: Vec<(String, f64)> =
        loads.iter().filter(|(_, &v)| v >= threshold).map(|(k, &v)| (k.clone(), v)).collect();
    out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    out.into_iter().map(|(k, _)| k).collect()
}

/// Write each per-node tau load into the node's `attributes.custom["tau_load"]`
/// (as a decimal string) so it is queryable through the existing node API
/// (`update_node`).
pub fn apply_tau_loads(store: &ConnectomeStore, loads: &HashMap<String, f64>) -> Result<()> {
    for (id, load) in loads {
        let mut node =
            store.get_node(id).with_context(|| format!("tau load target node {id} not found"))?;
        node.attributes.custom.insert("tau_load".to_string(), format!("{:.6}", load));
        store.update_node(id, node)?;
    }
    Ok(())
}

/// True cross-scale join: return `target`-type nodes within `k`-hop of `region_id`
/// over the full connectome graph (all edge types), not just the same hemisphere.
pub fn cross_scale_join(
    store: &ConnectomeStore,
    region_id: &str,
    target: NodeType,
    k: usize,
) -> Vec<ConnectomeNode> {
    let neighborhood = match store.k_hop_neighborhood(region_id, k, None) {
        Ok(n) => n,
        Err(_) => return Vec::new(),
    };
    neighborhood.into_iter().filter(|n| n.node_type == target).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tpt_cerebrum_connectome_store::{ConnectomeEdge, EdgeAttributes, EdgeType, NodeAttributes};

    fn region(store: &ConnectomeStore, id: &str) {
        store
            .add_node(ConnectomeNode {
                id: id.to_string(),
                node_type: NodeType::Region,
                label: id.to_string(),
                attributes: NodeAttributes::default(),
                created_at: time::OffsetDateTime::now_utc(),
                updated_at: time::OffsetDateTime::now_utc(),
            })
            .unwrap();
    }

    fn cell(store: &ConnectomeStore, id: &str) {
        store
            .add_node(ConnectomeNode {
                id: id.to_string(),
                node_type: NodeType::Cell,
                label: id.to_string(),
                attributes: NodeAttributes::default(),
                created_at: time::OffsetDateTime::now_utc(),
                updated_at: time::OffsetDateTime::now_utc(),
            })
            .unwrap();
    }

    fn struct_edge(store: &ConnectomeStore, s: &str, t: &str, w: f32) {
        store
            .add_edge(ConnectomeEdge {
                source: s.to_string(),
                target: t.to_string(),
                edge_type: EdgeType::StructuralTract,
                attributes: EdgeAttributes { weight: w, ..Default::default() },
                created_at: time::OffsetDateTime::now_utc(),
                updated_at: time::OffsetDateTime::now_utc(),
            })
            .unwrap();
    }

    /// Spec §3 tau-diffusion worked example end-to-end on a synthetic connectome.
    #[test]
    fn test_tau_diffusion_cross_scale() {
        let store = ConnectomeStore::new();

        // Lattice of Region nodes joined by StructuralTract edges: r0 - r1 - r2.
        region(&store, "r0");
        region(&store, "r1");
        region(&store, "r2");
        struct_edge(&store, "r0", "r1", 1.0);
        struct_edge(&store, "r1", "r0", 1.0);
        struct_edge(&store, "r1", "r2", 1.0);
        struct_edge(&store, "r2", "r1", 1.0);

        // A micro Cell node attached to r1 via a Synapse edge (cross-scale attachment).
        cell(&store, "c0");
        store
            .add_edge(ConnectomeEdge {
                source: "r1".to_string(),
                target: "c0".to_string(),
                edge_type: EdgeType::Synapse,
                attributes: EdgeAttributes { weight: 1.0, ..Default::default() },
                created_at: time::OffsetDateTime::now_utc(),
                updated_at: time::OffsetDateTime::now_utc(),
            })
            .unwrap();

        // Build consolidation + tau diffusion model.
        let mscg = UnifiedMscg::build(&store).unwrap();
        let model = TauDiffusionModel::from_mscg(&mscg, 0.5);

        // Seed tau at r0 and diffuse.
        let loads = model.simulate(&["r0".to_string()], 10);

        // (a) load propagates to structural neighbors r1 and r2.
        assert!(loads["r1"] > 0.0, "tau must reach r1");
        assert!(loads["r2"] > 0.0, "tau must reach r2 via r1");

        // (b) apply_tau_loads lands per-node load in node attributes.
        apply_tau_loads(&store, &loads).unwrap();
        let r1 = store.get_node("r1").unwrap();
        let stored = r1.attributes.custom.get("tau_load").unwrap();
        let parsed: f64 = stored.parse().unwrap();
        assert!(
            (parsed - loads["r1"]).abs() < 1e-5,
            "stored tau_load must equal the computed load"
        );

        // (c) cross_scale_join from an affected region returns the attached micro cell.
        let joined = cross_scale_join(&store, "r1", NodeType::Cell, 1);
        let ids: Vec<&str> = joined.iter().map(|n| n.id.as_str()).collect();
        assert!(ids.contains(&"c0"), "cross-scale join must surface the attached Cell node");

        // affected_regions helper ranks by descending load.
        let affected = affected_regions(&loads, 1e-6);
        assert!(affected.contains(&"r1".to_string()));
        assert_eq!(affected[0], "r0");
    }
}
