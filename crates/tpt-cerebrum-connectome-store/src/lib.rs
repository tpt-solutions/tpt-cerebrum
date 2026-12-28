//! tpt-cerebrum-connectome-store: Custom sparse-graph engine for connectomic data
//!
//! This crate implements a purpose-built graph database optimized for:
//! - Macro-scale connectomes (hundreds to thousands of regions)
//! - Sparse adjacency matrices (structural/functional connectivity)
//! - Typed nodes (region, column, cell, gene) and typed edges (tract, functional, synapse)
//! - Graph-theory primitives: small-worldness, modularity, rich-club coefficient
//! - Efficient traversal: neighbors, k-hop, subgraph extraction

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::Hash;

use ahash::AHashMap;
use anyhow::{Context, Result};
use time::OffsetDateTime;
use indexmap::IndexMap;
use parking_lot::RwLock;
use petgraph::graph::UnGraph;
use postcard::{from_bytes, to_stdvec};
use serde::{Deserialize, Serialize};
use sprs::CsMat;
use thiserror::Error;
use tpt_math_linalg_dense::DMatrix;

/// Errors for connectome store operations
#[derive(Error, Debug)]
pub enum ConnectomeError {
    #[error("Node not found: {0}")]
    NodeNotFound(String),
    #[error("Edge not found: {0} -> {1}")]
    EdgeNotFound(String, String),
    #[error("Invalid node type: {0}")]
    InvalidNodeType(String),
    #[error("Invalid edge type: {0}")]
    InvalidEdgeType(String),
    #[error("Serialization error: {0}")]
    SerializationError(String),
    #[error("Index error: {0}")]
    IndexError(String),
    #[error("Computation error: {0}")]
    ComputationError(String),
}

/// Node types in the multi-scale connectome graph
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NodeType {
    Region,    // Macro: Desikan-Killiany, Schaefer atlas regions
    Column,    // Meso: Cortical columns
    Nucleus,   // Meso: Subcortical nuclei
    Cell,      // Micro: Generic individual cells (used for spatial spots / pseudo-cells)
    Neuron,    // Micro: Individual neurons
    GlialCell, // Micro: Astrocytes, oligodendrocytes, microglia, etc.
    Gene,      // Micro: Gene expression nodes
}

impl fmt::Display for NodeType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NodeType::Region => write!(f, "region"),
            NodeType::Column => write!(f, "column"),
            NodeType::Nucleus => write!(f, "nucleus"),
            NodeType::Cell => write!(f, "cell"),
            NodeType::Neuron => write!(f, "neuron"),
            NodeType::GlialCell => write!(f, "glial_cell"),
            NodeType::Gene => write!(f, "gene"),
        }
    }
}

/// Edge types in the connectome graph
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EdgeType {
    StructuralTract,        // DTI-derived white matter tracts
    FunctionalConnectivity, // fMRI-derived functional connectivity
    Synapse,                // Micro-scale synaptic connections
    Microcircuit,           // Meso-scale local circuits
    IntraRegional,          // Meso-scale intra-regional projections
    GeneRegulation,         // Gene regulatory edges
}

impl fmt::Display for EdgeType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EdgeType::StructuralTract => write!(f, "structural_tract"),
            EdgeType::FunctionalConnectivity => write!(f, "functional_connectivity"),
            EdgeType::Synapse => write!(f, "synapse"),
            EdgeType::Microcircuit => write!(f, "microcircuit"),
            EdgeType::IntraRegional => write!(f, "intra_regional"),
            EdgeType::GeneRegulation => write!(f, "gene_regulation"),
        }
    }
}

/// Node attributes - flexible key-value store
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeAttributes {
    pub atlas: Option<String>,      // e.g., "desikan-killiany", "schaefer-400"
    pub hemisphere: Option<String>, // "left", "right"
    pub coordinates_mni: Option<[f32; 3]>, // MNI152 coordinates
    pub volume_mm3: Option<f32>,
    pub cell_type: Option<String>,        // For cell nodes
    pub gene_symbol: Option<String>,      // For gene nodes
    pub neurotransmitter: Option<String>, // For cell/synapse nodes
    pub custom: AHashMap<String, String>, // Extensible
}

impl Default for NodeAttributes {
    fn default() -> Self {
        Self {
            atlas: None,
            hemisphere: None,
            coordinates_mni: None,
            volume_mm3: None,
            cell_type: None,
            gene_symbol: None,
            neurotransmitter: None,
            custom: AHashMap::new(),
        }
    }
}

/// Edge attributes - weighted, typed connections
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EdgeAttributes {
    pub weight: f32,                      // Connection strength
    pub myelin_integrity: Option<f32>,    // For structural tracts
    pub delay_ms: Option<f32>,            // Conduction delay
    pub neurotransmitter: Option<String>, // For synapses
    pub receptor_density: Option<f32>,    // For synapses
    pub plasticity_state: Option<f32>,    // For synapses
    pub p_value: Option<f32>,             // Statistical significance
    pub custom: AHashMap<String, String>, // Extensible
}

impl Default for EdgeAttributes {
    fn default() -> Self {
        Self {
            weight: 1.0,
            myelin_integrity: None,
            delay_ms: None,
            neurotransmitter: None,
            receptor_density: None,
            plasticity_state: None,
            p_value: None,
            custom: AHashMap::new(),
        }
    }
}

/// A node in the connectome graph
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectomeNode {
    pub id: String, // Unique identifier
    pub node_type: NodeType,
    pub label: String, // Human-readable label
    pub attributes: NodeAttributes,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

/// An edge in the connectome graph
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectomeEdge {
    pub source: String,
    pub target: String,
    pub edge_type: EdgeType,
    pub attributes: EdgeAttributes,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

/// Internal node index mapping
#[derive(Debug, Clone)]
struct NodeIndexMap {
    id_to_idx: AHashMap<String, usize>,
    idx_to_id: Vec<String>,
    type_index: AHashMap<NodeType, Vec<usize>>,
}

impl NodeIndexMap {
    fn new() -> Self {
        Self { id_to_idx: AHashMap::new(), idx_to_id: Vec::new(), type_index: AHashMap::new() }
    }

    fn get_or_insert(&mut self, id: &str, node_type: NodeType) -> usize {
        if let Some(&idx) = self.id_to_idx.get(id) {
            idx
        } else {
            let idx = self.idx_to_id.len();
            self.id_to_idx.insert(id.to_string(), idx);
            self.idx_to_id.push(id.to_string());
            self.type_index.entry(node_type).or_default().push(idx);
            idx
        }
    }

    fn get(&self, id: &str) -> Option<usize> {
        self.id_to_idx.get(id).copied()
    }

    fn get_id(&self, idx: usize) -> Option<&str> {
        self.idx_to_id.get(idx).map(|s| s.as_str())
    }

    fn len(&self) -> usize {
        self.idx_to_id.len()
    }

    fn nodes_of_type(&self, node_type: NodeType) -> &[usize] {
        self.type_index.get(&node_type).map(|v| v.as_slice()).unwrap_or(&[])
    }
}

/// The main connectome store
pub struct ConnectomeStore {
    nodes: RwLock<IndexMap<String, ConnectomeNode>>,
    edges: RwLock<Vec<ConnectomeEdge>>,
    adjacency: RwLock<AdjacencyIndex>,
    index_map: RwLock<NodeIndexMap>,
    // CSR matrices for efficient graph algorithms (built on demand)
    structural_csr: RwLock<Option<CsMat<f32>>>,
    functional_csr: RwLock<Option<CsMat<f32>>>,
    csr_dirty: RwLock<bool>,
    // Record of which graph nodes/edges each biophysical simulation touched.
    // Keyed by run id; populated by `record_simulation_scope` so a simulation
    // run can later be re-associated with the exact connectome subgraph it
    // exercised (see `crates/tpt-cerebrum-core` persistence wiring).
    simulation_scopes: RwLock<AHashMap<String, SimulationScope>>,
}

/// Which connectome nodes/edges a single simulation run touched.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulationScope {
    pub run_id: String,
    /// Connectome node ids (e.g. macro-scale region ids) the run exercised.
    pub node_ids: Vec<String>,
    /// Connectome edge ids the run exercised, encoded as `"{source}|{target}|{edge_type}"`.
    pub edge_ids: Vec<String>,
    pub recorded_at: OffsetDateTime,
}

/// Adjacency index for fast neighbor lookups
#[derive(Debug, Default, Clone)]
struct AdjacencyIndex {
    // Outgoing edges: source_idx -> vec of (target_idx, edge_idx)
    outgoing: AHashMap<usize, Vec<(usize, usize)>>,
    // Incoming edges: target_idx -> vec of (source_idx, edge_idx)
    incoming: AHashMap<usize, Vec<(usize, usize)>>,
    // Edge type index: edge_type -> vec of edge_idx
    by_type: AHashMap<EdgeType, Vec<usize>>,
}

impl ConnectomeStore {
    /// Create a new empty connectome store
    pub fn new() -> Self {
        Self {
            nodes: RwLock::new(IndexMap::new()),
            edges: RwLock::new(Vec::new()),
            adjacency: RwLock::new(AdjacencyIndex::default()),
            index_map: RwLock::new(NodeIndexMap::new()),
            structural_csr: RwLock::new(None),
            functional_csr: RwLock::new(None),
            csr_dirty: RwLock::new(true),
            simulation_scopes: RwLock::new(AHashMap::new()),
        }
    }

    /// Add a node to the graph
    pub fn add_node(&self, node: ConnectomeNode) -> Result<()> {
        let mut nodes = self.nodes.write();
        let mut index_map = self.index_map.write();

        if nodes.contains_key(&node.id) {
            return Err(
                ConnectomeError::NodeNotFound(format!("Node already exists: {}", node.id)).into()
            );
        }

        index_map.get_or_insert(&node.id, node.node_type);
        nodes.insert(node.id.clone(), node);

        // Mark CSR as dirty
        *self.csr_dirty.write() = true;

        Ok(())
    }

    /// Get a node by ID
    pub fn get_node(&self, id: &str) -> Option<ConnectomeNode> {
        self.nodes.read().get(id).cloned()
    }

    /// Update a node
    pub fn update_node(&self, id: &str, mut node: ConnectomeNode) -> Result<()> {
        let mut nodes = self.nodes.write();
        node.updated_at = OffsetDateTime::now_utc();
        nodes.insert(id.to_string(), node);
        Ok(())
    }

    /// Remove a node and all its edges
    pub fn remove_node(&self, id: &str) -> Result<()> {
        let mut nodes = self.nodes.write();
        let mut edges = self.edges.write();
        let mut adjacency = self.adjacency.write();
        let index_map = self.index_map.write();

        if !nodes.contains_key(id) {
            return Err(ConnectomeError::NodeNotFound(id.to_string()).into());
        }

        // Remove edges connected to this node
        let idx = index_map.get(id).ok_or_else(|| ConnectomeError::NodeNotFound(id.to_string()))?;

        // Remove from adjacency
        adjacency.outgoing.remove(&idx);
        adjacency.incoming.remove(&idx);

        // Remove edges from edge list and type index
        edges.retain(|e| e.source != id && e.target != id);

        // Rebuild adjacency (simplified - in production use incremental updates)
        self.rebuild_adjacency(&edges, &index_map, &mut adjacency);

        nodes.shift_remove(id);
        *self.csr_dirty.write() = true;

        Ok(())
    }

    /// Add an edge to the graph
    pub fn add_edge(&self, edge: ConnectomeEdge) -> Result<()> {
        let mut edges = self.edges.write();
        let mut adjacency = self.adjacency.write();
        let index_map = self.index_map.read();

        let source_idx = index_map
            .get(&edge.source)
            .ok_or_else(|| ConnectomeError::NodeNotFound(edge.source.clone()))?;
        let target_idx = index_map
            .get(&edge.target)
            .ok_or_else(|| ConnectomeError::NodeNotFound(edge.target.clone()))?;

        let edge_idx = edges.len();
        edges.push(edge.clone());

        // Update adjacency
        adjacency.outgoing.entry(source_idx).or_default().push((target_idx, edge_idx));
        adjacency.incoming.entry(target_idx).or_default().push((source_idx, edge_idx));
        adjacency.by_type.entry(edge.edge_type).or_default().push(edge_idx);

        *self.csr_dirty.write() = true;

        Ok(())
    }

    /// Add a neuron node in the micro-scale connectome.
    ///
    /// `mni` is the cell body coordinate in MNI152 space (used by the cross-scale
    /// spatial join against macro-scale region nodes). `neurotransmitter` is the
    /// primary transmitter (e.g. `"gaba"`, `"glutamate"`).
    pub fn add_neuron_node(
        &self,
        id: &str,
        mni: [f32; 3],
        neurotransmitter: Option<&str>,
        cell_subtype: Option<&str>,
    ) -> Result<()> {
        let node = ConnectomeNode {
            id: id.to_string(),
            node_type: NodeType::Neuron,
            label: id.to_string(),
            attributes: NodeAttributes {
                coordinates_mni: Some(mni),
                neurotransmitter: neurotransmitter.map(|s| s.to_string()),
                cell_type: cell_subtype.map(|s| s.to_string()),
                ..Default::default()
            },
            created_at: OffsetDateTime::now_utc(),
            updated_at: OffsetDateTime::now_utc(),
        };
        self.add_node(node)
    }

    /// Add a glial cell node in the micro-scale connectome (astrocyte, oligodendrocyte, microglia...).
    pub fn add_glial_node(&self, id: &str, mni: [f32; 3], glial_class: &str) -> Result<()> {
        let node = ConnectomeNode {
            id: id.to_string(),
            node_type: NodeType::GlialCell,
            label: id.to_string(),
            attributes: NodeAttributes {
                coordinates_mni: Some(mni),
                cell_type: Some(glial_class.to_string()),
                ..Default::default()
            },
            created_at: OffsetDateTime::now_utc(),
            updated_at: OffsetDateTime::now_utc(),
        };
        self.add_node(node)
    }

    /// Add a synapse edge between two micro-scale nodes (neurons or cells), weighted
    /// by connection strength and annotated with neurotransmitter identity, receptor
    /// density, and plasticity state — the extra attributes the custom graph engine
    /// exposes for circuit-level analysis (Phase 2 scale checkpoint).
    pub fn add_synapse_edge(
        &self,
        source: &str,
        target: &str,
        weight: f32,
        neurotransmitter: Option<&str>,
        receptor_density: Option<f32>,
        plasticity_state: Option<f32>,
    ) -> Result<()> {
        let edge = ConnectomeEdge {
            source: source.to_string(),
            target: target.to_string(),
            edge_type: EdgeType::Synapse,
            attributes: EdgeAttributes {
                weight,
                neurotransmitter: neurotransmitter.map(|s| s.to_string()),
                receptor_density,
                plasticity_state,
                ..Default::default()
            },
            created_at: OffsetDateTime::now_utc(),
            updated_at: OffsetDateTime::now_utc(),
        };
        self.add_edge(edge)
    }

    /// Get all synapse edges (optionally for one neurotransmitter class).
    pub fn get_synapses(&self, neurotransmitter: Option<&str>) -> Vec<ConnectomeEdge> {
        let edges = self.get_edges_by_type(EdgeType::Synapse);
        match neurotransmitter {
            Some(nt) => edges
                .into_iter()
                .filter(|e| e.attributes.neurotransmitter.as_deref() == Some(nt))
                .collect(),
            None => edges,
        }
    }

    /// Sum of synapse weights incident to a micro-scale node (proxy for its
    /// input/output synaptic budget). Used in load tests and circuit analysis.
    pub fn synapse_strength(&self, node_id: &str) -> Result<f32> {
        let outgoing = self.get_neighbors(node_id, Some(EdgeType::Synapse))?;
        Ok(outgoing.iter().map(|(_, e)| e.attributes.weight).sum())
    }

    /// Get edges by type
    pub fn get_edges_by_type(&self, edge_type: EdgeType) -> Vec<ConnectomeEdge> {
        let edges = self.edges.read();
        let adjacency = self.adjacency.read();

        adjacency
            .by_type
            .get(&edge_type)
            .map(|indices| indices.iter().filter_map(|&i| edges.get(i).cloned()).collect())
            .unwrap_or_default()
    }

    /// Get outgoing neighbors of a node
    pub fn get_neighbors(
        &self,
        node_id: &str,
        edge_type: Option<EdgeType>,
    ) -> Result<Vec<(ConnectomeNode, ConnectomeEdge)>> {
        let nodes = self.nodes.read();
        let edges = self.edges.read();
        let adjacency = self.adjacency.read();
        let index_map = self.index_map.read();

        let idx = index_map
            .get(node_id)
            .ok_or_else(|| ConnectomeError::NodeNotFound(node_id.to_string()))?;

        let mut results = Vec::new();
        if let Some(outgoing) = adjacency.outgoing.get(&idx) {
            for (target_idx, edge_idx) in outgoing {
                if let Some(edge) = edges.get(*edge_idx) {
                    if edge_type.is_some() && edge.edge_type != edge_type.unwrap() {
                        continue;
                    }
                    if let Some(target_id) = index_map.get_id(*target_idx) {
                        if let Some(target_node) = nodes.get(target_id) {
                            results.push((target_node.clone(), edge.clone()));
                        }
                    }
                }
            }
        }

        Ok(results)
    }

    /// Get incoming neighbors of a node
    pub fn get_incoming(
        &self,
        node_id: &str,
        edge_type: Option<EdgeType>,
    ) -> Result<Vec<(ConnectomeNode, ConnectomeEdge)>> {
        let nodes = self.nodes.read();
        let edges = self.edges.read();
        let adjacency = self.adjacency.read();
        let index_map = self.index_map.read();

        let idx = index_map
            .get(node_id)
            .ok_or_else(|| ConnectomeError::NodeNotFound(node_id.to_string()))?;

        let mut results = Vec::new();
        if let Some(incoming) = adjacency.incoming.get(&idx) {
            for (source_idx, edge_idx) in incoming {
                if let Some(edge) = edges.get(*edge_idx) {
                    if edge_type.is_some() && edge.edge_type != edge_type.unwrap() {
                        continue;
                    }
                    if let Some(source_id) = index_map.get_id(*source_idx) {
                        if let Some(source_node) = nodes.get(source_id) {
                            results.push((source_node.clone(), edge.clone()));
                        }
                    }
                }
            }
        }

        Ok(results)
    }

    /// K-hop neighborhood
    pub fn k_hop_neighborhood(
        &self,
        node_id: &str,
        k: usize,
        edge_type: Option<EdgeType>,
    ) -> Result<Vec<ConnectomeNode>> {
        let mut visited = HashSet::new();
        let mut current_level = vec![node_id.to_string()];
        visited.insert(node_id.to_string());

        for _ in 0..k {
            let mut next_level = Vec::new();
            for id in &current_level {
                let neighbors = self.get_neighbors(id, edge_type)?;
                for (neighbor, _) in neighbors {
                    if visited.insert(neighbor.id.clone()) {
                        next_level.push(neighbor.id.clone());
                    }
                }
            }
            current_level = next_level;
            if current_level.is_empty() {
                break;
            }
        }

        let nodes = self.nodes.read();
        Ok(visited.iter().filter_map(|id| nodes.get(id).cloned()).collect())
    }

    /// Subgraph extraction by node IDs
    pub fn extract_subgraph(&self, node_ids: &[String]) -> Result<Subgraph> {
        let nodes = self.nodes.read();
        let edges = self.edges.read();

        let id_set: HashSet<_> = node_ids.iter().collect();
        let mut subgraph_nodes = Vec::new();
        let mut subgraph_edges = Vec::new();

        for id in node_ids {
            if let Some(node) = nodes.get(id) {
                subgraph_nodes.push(node.clone());
            }
        }

        for edge in edges.iter() {
            if id_set.contains(&edge.source) && id_set.contains(&edge.target) {
                subgraph_edges.push(edge.clone());
            }
        }

        Ok(Subgraph { nodes: subgraph_nodes, edges: subgraph_edges })
    }

    /// Rebuild adjacency index from edges
    fn rebuild_adjacency(
        &self,
        edges: &[ConnectomeEdge],
        index_map: &NodeIndexMap,
        adjacency: &mut AdjacencyIndex,
    ) {
        adjacency.outgoing.clear();
        adjacency.incoming.clear();
        adjacency.by_type.clear();

        for (edge_idx, edge) in edges.iter().enumerate() {
            if let (Some(source_idx), Some(target_idx)) =
                (index_map.get(&edge.source), index_map.get(&edge.target))
            {
                adjacency.outgoing.entry(source_idx).or_default().push((target_idx, edge_idx));
                adjacency.incoming.entry(target_idx).or_default().push((source_idx, edge_idx));
                adjacency.by_type.entry(edge.edge_type).or_default().push(edge_idx);
            }
        }
    }

    /// Build or get CSR matrix for structural connectivity
    pub fn get_structural_csr(&self) -> Result<CsMat<f32>> {
        let mut csr_guard = self.structural_csr.write();
        if let Some(ref csr) = *csr_guard {
            return Ok(csr.clone());
        }

        // Build CSR from structural edges
        let edges = self.edges.read();
        let index_map = self.index_map.read();
        let n = index_map.len();

        use sprs::TriMat;
        let mut tri = TriMat::new((n, n));
        for edge in edges.iter() {
            if edge.edge_type == EdgeType::StructuralTract {
                if let (Some(s), Some(t)) =
                    (index_map.get(&edge.source), index_map.get(&edge.target))
                {
                    tri.add_triplet(s, t, edge.attributes.weight);
                }
            }
        }
        let csr = tri.to_csr();

        *csr_guard = Some(csr.clone());
        *self.csr_dirty.write() = false;

        Ok(csr)
    }

    /// Build or get CSR matrix for functional connectivity
    pub fn get_functional_csr(&self) -> Result<CsMat<f32>> {
        let mut csr_guard = self.functional_csr.write();
        if let Some(ref csr) = *csr_guard {
            return Ok(csr.clone());
        }

        let edges = self.edges.read();
        let index_map = self.index_map.read();
        let n = index_map.len();

        use sprs::TriMat;
        let mut tri = TriMat::new((n, n));
        for edge in edges.iter() {
            if edge.edge_type == EdgeType::FunctionalConnectivity {
                if let (Some(s), Some(t)) =
                    (index_map.get(&edge.source), index_map.get(&edge.target))
                {
                    tri.add_triplet(s, t, edge.attributes.weight);
                }
            }
        }
        let csr = tri.to_csr();

        *csr_guard = Some(csr.clone());
        *self.csr_dirty.write() = false;

        Ok(csr)
    }

    /// Compute graph theory metrics
    pub fn compute_metrics(&self) -> Result<GraphMetrics> {
        let structural_csr = self.get_structural_csr()?;
        let n = structural_csr.rows();

        if n == 0 {
            return Ok(GraphMetrics::default());
        }

        // Convert to petgraph for some algorithms
        let graph = self.to_petgraph(EdgeType::StructuralTract)?;

        let small_worldness = self.compute_small_worldness(&graph)?;
        let modularity = self.compute_modularity()?;
        let rich_club = self.compute_rich_club_coefficient(&structural_csr)?;

        Ok(GraphMetrics {
            node_count: n,
            edge_count: structural_csr.nnz(),
            small_worldness,
            modularity,
            rich_club_coefficient: rich_club,
            computed_at: OffsetDateTime::now_utc(),
        })
    }

    /// Convert to petgraph for algorithms
    fn to_petgraph(&self, edge_type: EdgeType) -> Result<UnGraph<String, f32>> {
        let nodes = self.nodes.read();
        let edges = self.edges.read();

        let mut graph = UnGraph::new_undirected();
        let mut node_indices = HashMap::new();

        for id in nodes.keys() {
            let idx = graph.add_node(id.clone());
            node_indices.insert(id.clone(), idx);
        }

        for edge in edges.iter() {
            if edge.edge_type == edge_type {
                if let (Some(&s), Some(&t)) =
                    (node_indices.get(&edge.source), node_indices.get(&edge.target))
                {
                    graph.add_edge(s, t, edge.attributes.weight);
                }
            }
        }

        Ok(graph)
    }

    /// Compute small-worldness (Watts-Strogatz)
    fn compute_small_worldness(&self, graph: &UnGraph<String, f32>) -> Result<f32> {
        use petgraph::algo::connected_components;

        let n = graph.node_count();
        if n < 3 {
            return Ok(0.0);
        }

        // Check if connected
        if connected_components(graph) > 1 {
            return Ok(0.0);
        }

        // Compute average path length (sample for large graphs)
        let sample_size = n.min(100);
        let mut total_path_length = 0.0;
        let mut path_count = 0;

        let node_indices: Vec<_> = graph.node_indices().collect();
        for i in 0..sample_size {
            for j in (i + 1)..sample_size {
                let dist_map =
                    petgraph::algo::dijkstra(graph, node_indices[i], Some(node_indices[j]), |e| {
                        *e.weight()
                    });
                if let Some(&dist) = dist_map.get(&node_indices[j]) {
                    total_path_length += dist;
                    path_count += 1;
                }
            }
        }

        let avg_path_length =
            if path_count > 0 { total_path_length / path_count as f32 } else { 0.0 };

        // Compute clustering coefficient
        let mut total_clustering = 0.0;
        for node in graph.node_indices() {
            let neighbors: Vec<_> = graph.neighbors(node).collect();
            let k = neighbors.len();
            if k < 2 {
                continue;
            }
            let mut triangles = 0;
            for i in 0..k {
                for j in (i + 1)..k {
                    if graph.contains_edge(neighbors[i], neighbors[j]) {
                        triangles += 1;
                    }
                }
            }
            let possible = k * (k - 1) / 2;
            total_clustering += triangles as f32 / possible as f32;
        }
        let avg_clustering = total_clustering / n as f32;

        // Small-worldness = (C/C_rand) / (L/L_rand)
        // Approximate: C_rand ~ p, L_rand ~ log(n)/log(k)
        let avg_degree = 2.0 * graph.edge_count() as f32 / n as f32;
        let c_rand = avg_degree / n as f32;
        let l_rand = (n as f32).ln() / avg_degree.ln();

        let small_worldness = if c_rand > 0.0 && l_rand > 0.0 && avg_path_length > 0.0 {
            (avg_clustering / c_rand) / (avg_path_length / l_rand)
        } else {
            0.0
        };

        Ok(small_worldness)
    }

    /// Compute modularity (Newman-Girvan) using label-propagation community detection.
    ///
    /// Returns the standard Newman modularity `Q = Σ_c [ e_c − a_c² ]`, where `e_c` is the
    /// fraction of total edge weight strictly inside community `c` and `a_c` is the fraction
    /// of total edge weight incident to nodes in `c`. Computed over `StructuralTract` edges.
    /// For graphs with clear community structure this yields a high positive value; for a
    /// single undifferentiated community it approaches 0.
    fn compute_modularity(&self) -> Result<f32> {
        let edges = self.edges.read();
        let index_map = self.index_map.read();
        let n = index_map.len();
        if n == 0 {
            return Ok(0.0);
        }

        // Per-node weighted degree and total undirected edge weight (each edge counted once).
        let mut degree = vec![0.0f32; n];
        let mut total_weight = 0.0f32;
        for e in edges.iter() {
            if e.edge_type != EdgeType::StructuralTract {
                continue;
            }
            if let (Some(s), Some(t)) = (index_map.get(&e.source), index_map.get(&e.target)) {
                degree[s] += e.attributes.weight;
                degree[t] += e.attributes.weight;
                total_weight += e.attributes.weight;
            }
        }
        if total_weight == 0.0 {
            return Ok(0.0);
        }

        let communities = self.detect_communities(&edges, &index_map, n)?;

        // e_c: internal edge weight per community (each edge counted once); a_c: degree sum.
        let mut internal = std::collections::HashMap::<usize, f32>::new();
        let mut tot = std::collections::HashMap::<usize, f32>::new();
        for e in edges.iter() {
            if e.edge_type != EdgeType::StructuralTract {
                continue;
            }
            if let (Some(s), Some(t)) = (index_map.get(&e.source), index_map.get(&e.target)) {
                if communities[s] == communities[t] {
                    *internal.entry(communities[s]).or_insert(0.0) += e.attributes.weight;
                }
            }
        }
        for &c in communities.iter() {
            *tot.entry(c).or_insert(0.0) += degree[c];
        }

        let two_m = 2.0 * total_weight;
        let mut q = 0.0;
        for (c, &e_c) in internal.iter() {
            let a_c = tot[c] / two_m;
            q += e_c / total_weight - a_c * a_c;
        }
        Ok(q)
    }

    /// Detect communities via asynchronous label propagation (deterministic tie-break).
    /// Returns a community id per node index. Each node adopts the most frequent label
    /// among its neighbours; ties are broken towards the smallest label id, which makes
    /// the result deterministic. Iteration is capped to avoid pathological oscillation.
    fn detect_communities(
        &self,
        edges: &[ConnectomeEdge],
        index_map: &NodeIndexMap,
        n: usize,
    ) -> Result<Vec<usize>> {
        // Undirected adjacency (neighbour node indices).
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
        for e in edges.iter() {
            if e.edge_type != EdgeType::StructuralTract {
                continue;
            }
            if let (Some(s), Some(t)) = (index_map.get(&e.source), index_map.get(&e.target)) {
                adj[s].push(t);
                adj[t].push(s);
            }
        }

        let mut labels: Vec<usize> = (0..n).collect();
        let mut changed = true;
        let mut iterations = 0;
        const MAX_ITERS: usize = 1000;
        while changed && iterations < MAX_ITERS {
            changed = false;
            iterations += 1;
            for i in 0..n {
                if adj[i].is_empty() {
                    continue;
                }
                let mut counts: std::collections::HashMap<usize, usize> =
                    std::collections::HashMap::new();
                for &nb in &adj[i] {
                    *counts.entry(labels[nb]).or_insert(0) += 1;
                }
                // Most frequent label; ties broken by smallest label id.
                let best = counts
                    .into_iter()
                    .max_by_key(|(lbl, cnt)| (*cnt, usize::MAX - *lbl))
                    .map(|(lbl, _)| lbl)
                    .unwrap();
                if best != labels[i] {
                    labels[i] = best;
                    changed = true;
                }
            }
        }
        Ok(labels)
    }

    /// Compute rich-club coefficient
    fn compute_rich_club_coefficient(&self, csr: &CsMat<f32>) -> Result<f32> {
        let n = csr.rows();
        if n == 0 {
            return Ok(0.0);
        }

        // Compute degree for each node
        let mut degrees = vec![0usize; n];
        for (_, (row, col)) in csr.iter() {
            degrees[row] += 1;
            if row != col {
                degrees[col] += 1;
            }
        }

        // Sort nodes by degree
        let mut sorted_nodes: Vec<_> = (0..n).collect();
        sorted_nodes.sort_by_key(|&i| degrees[i]);

        // Compute rich-club for top 10% of nodes
        let k = (n as f32 * 0.1).ceil() as usize;
        if k < 2 {
            return Ok(0.0);
        }

        let rich_nodes: HashSet<_> = sorted_nodes[n - k..].iter().copied().collect();
        let mut rich_edges = 0;

        for (_, (row, col)) in csr.iter() {
            if rich_nodes.contains(&row) && rich_nodes.contains(&col) {
                rich_edges += 1;
            }
        }

        let possible_rich_edges = k * (k - 1) / 2;
        if possible_rich_edges == 0 {
            return Ok(0.0);
        }

        Ok(rich_edges as f32 / possible_rich_edges as f32)
    }

    /// Get all nodes of a specific type
    pub fn get_nodes_by_type(&self, node_type: NodeType) -> Vec<ConnectomeNode> {
        let nodes = self.nodes.read();
        let index_map = self.index_map.read();

        index_map
            .nodes_of_type(node_type)
            .iter()
            .filter_map(|&idx| index_map.get_id(idx))
            .filter_map(|id| nodes.get(id).cloned())
            .collect()
    }

    /// Spatial cross-scale join (MSCG concept, spec §3): return every node of one
    /// of `target_types` whose MNI152 coordinate lies within `radius_mm` of
    /// `region_id`'s coordinate, paired with the euclidean distance in mm.
    ///
    /// Nodes that carry no coordinate fall back to hemisphere membership: a node
    /// in the same hemisphere as the region joins with distance `0.0`, otherwise
    /// it is excluded. This powers the Phase 2 cross-scale query
    /// (macro region -> micro cell/gene) without a separate spatial index.
    pub fn join_region(
        &self,
        region_id: &str,
        target_types: &[NodeType],
        radius_mm: f32,
    ) -> Result<Vec<(ConnectomeNode, f32)>> {
        let region = self
            .get_node(region_id)
            .ok_or_else(|| ConnectomeError::NodeNotFound(region_id.to_string()))?;
        let region_mni = region.attributes.coordinates_mni;
        let hemi = region.attributes.hemisphere.clone();

        let mut out = Vec::new();
        for ty in target_types {
            for n in self.get_nodes_by_type(*ty) {
                let dist = match (region_mni, n.attributes.coordinates_mni) {
                    (Some(r), Some(c)) => euclidean(r, c),
                    _ => {
                        if hemi.as_deref() == n.attributes.hemisphere.as_deref() {
                            0.0
                        } else {
                            f32::MAX
                        }
                    }
                };
                if dist <= radius_mm {
                    out.push((n, dist));
                }
            }
        }
        Ok(out)
    }

    /// Get node count
    pub fn node_count(&self) -> usize {
        self.nodes.read().len()
    }

    /// Return every node id in internal (CSR/index) order.
    ///
    /// This ordering is identical to the row/column indexing used by
    /// [`ConnectomeStore::get_structural_csr`] / [`ConnectomeStore::get_functional_csr`],
    /// so callers building an adjacency matrix from those CSR views can map a matrix
    /// index back to a node id. Orphan nodes (no incident edges) are included.
    pub fn node_ids(&self) -> Vec<String> {
        self.index_map.read().idx_to_id.clone()
    }

    /// Get edge count
    pub fn edge_count(&self) -> usize {
        self.edges.read().len()
    }

    /// Record which connectome nodes (and their incident edges) a simulation run
    /// touched. `node_ids` identifies the macro/micro nodes the run exercised
    /// (e.g. Jansen-Rit neural-mass regions); every edge incident to one of those
    /// nodes is captured automatically as an edge id of the form
    /// `"{source}|{target}|{edge_type}"`.
    ///
    /// This is the connectome-store half of simulation-output persistence: it
    /// makes "which nodes/edges did simulation X touch" a first-class, queryable
    /// fact rather than something only recoverable from the run's relational row.
    pub fn record_simulation_scope(&self, run_id: &str, node_ids: &[String]) -> Result<()> {
        if node_ids.is_empty() {
            let mut scopes = self.simulation_scopes.write();
            scopes.insert(
                run_id.to_string(),
                SimulationScope {
                    run_id: run_id.to_string(),
                    node_ids: Vec::new(),
                    edge_ids: Vec::new(),
                    recorded_at: OffsetDateTime::now_utc(),
                },
            );
            return Ok(());
        }

        let mut edge_ids = Vec::new();
        let mut node_set: AHashMap<&str, ()> = AHashMap::new();
        for n in node_ids {
            node_set.insert(n.as_str(), ());
        }

        // Capture edges incident to any touched node.
        let edges = self.edges.read();
        for e in edges.iter() {
            let incident = node_set.contains_key(e.source.as_str())
                || node_set.contains_key(e.target.as_str());
            if incident {
                edge_ids.push(format!("{}|{}|{}", e.source, e.target, e.edge_type));
            }
        }

        let mut scopes = self.simulation_scopes.write();
        scopes.insert(
            run_id.to_string(),
            SimulationScope {
                run_id: run_id.to_string(),
                node_ids: node_ids.to_vec(),
                edge_ids,
                recorded_at: OffsetDateTime::now_utc(),
            },
        );
        Ok(())
    }

    /// Get the connectome scope a simulation run touched, if recorded.
    pub fn get_simulation_scope(&self, run_id: &str) -> Option<SimulationScope> {
        self.simulation_scopes.read().get(run_id).cloned()
    }

    /// List the run ids that touched a given node (reverse lookup).
    ///
    /// A node is considered touched if it is in a run's `node_ids` *or* appears
    /// as an endpoint of any edge the run touched.
    pub fn simulation_scopes_for_node(&self, node_id: &str) -> Vec<String> {
        let scopes = self.simulation_scopes.read();
        let target = node_id.to_string();
        scopes
            .values()
            .filter(|s| {
                s.node_ids.iter().any(|n| n == &target)
                    || s.edge_ids.iter().any(|e| {
                        let parts: Vec<&str> = e.split('|').collect();
                        parts.first().is_some_and(|p| *p == target)
                            || parts.get(1).is_some_and(|p| *p == target)
                    })
            })
            .map(|s| s.run_id.clone())
            .collect()
    }

    /// Serialize the entire graph
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let nodes = self.nodes.read();
        let edges = self.edges.read();

        let data = GraphData {
            nodes: nodes.values().cloned().collect(),
            edges: edges.clone(),
            simulation_scopes: self.simulation_scopes.read().values().cloned().collect(),
        };

        to_stdvec(&data).context("Graph serialization")
    }

    /// Deserialize a graph
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let data: GraphData = from_bytes(bytes).context("Graph deserialization")?;
        let store = Self::new();

        for node in data.nodes {
            store.add_node(node)?;
        }
        for edge in data.edges {
            store.add_edge(edge)?;
        }
        for scope in data.simulation_scopes {
            store.simulation_scopes.write().insert(scope.run_id.clone(), scope);
        }

        Ok(store)
    }
}

impl Default for ConnectomeStore {
    fn default() -> Self {
        Self::new()
    }
}

/// Euclidean distance between two MNI152 coordinates (mm).
pub(crate) fn euclidean(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Graph data for serialization
#[derive(Debug, Clone, Serialize, Deserialize)]
struct GraphData {
    nodes: Vec<ConnectomeNode>,
    edges: Vec<ConnectomeEdge>,
    simulation_scopes: Vec<SimulationScope>,
}

/// Extracted subgraph
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Subgraph {
    pub nodes: Vec<ConnectomeNode>,
    pub edges: Vec<ConnectomeEdge>,
}

/// Graph theory metrics
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphMetrics {
    pub node_count: usize,
    pub edge_count: usize,
    pub small_worldness: f32,
    pub modularity: f32,
    pub rich_club_coefficient: f32,
    pub computed_at: OffsetDateTime,
}

impl Default for GraphMetrics {
    fn default() -> Self {
        // Matches the previous chrono default (Unix epoch).
        Self {
            node_count: 0,
            edge_count: 0,
            small_worldness: 0.0,
            modularity: 0.0,
            rich_club_coefficient: 0.0,
            computed_at: OffsetDateTime::UNIX_EPOCH,
        }
    }
}

/// Builder for creating standard atlas-based connectomes
pub struct ConnectomeBuilder {
    store: ConnectomeStore,
}

impl ConnectomeBuilder {
    pub fn new() -> Self {
        Self { store: ConnectomeStore::new() }
    }

    /// Add Desikan-Killiany atlas regions
    pub fn add_desikan_killiany_regions(&mut self) -> Result<&mut Self> {
        // Standard 68 regions (34 per hemisphere)
        let regions = [
            // Left hemisphere
            ("lh_bankssts", "bankssts", "left", [-42.0, -38.0, 12.0]),
            ("lh_caudalanteriorcingulate", "caudalanteriorcingulate", "left", [-6.0, 34.0, 18.0]),
            ("lh_caudalmiddlefrontal", "caudalmiddlefrontal", "left", [-38.0, 12.0, 42.0]),
            ("lh_cuneus", "cuneus", "left", [-10.0, -88.0, 28.0]),
            ("lh_entorhinal", "entorhinal", "left", [-28.0, -8.0, -22.0]),
            ("lh_fusiform", "fusiform", "left", [-34.0, -42.0, -18.0]),
            ("lh_inferiorparietal", "inferiorparietal", "left", [-48.0, -58.0, 42.0]),
            ("lh_inferiortemporal", "inferiortemporal", "left", [-54.0, -30.0, -18.0]),
            ("lh_isthmuscingulate", "isthmuscingulate", "left", [-8.0, -42.0, 22.0]),
            ("lh_lateraloccipital", "lateraloccipital", "left", [-38.0, -78.0, 12.0]),
            ("lh_lateralorbitofrontal", "lateralorbitofrontal", "left", [-30.0, 38.0, -12.0]),
            ("lh_lingual", "lingual", "left", [-14.0, -70.0, -8.0]),
            ("lh_medialorbitofrontal", "medialorbitofrontal", "left", [-8.0, 42.0, -10.0]),
            ("lh_middletemporal", "middletemporal", "left", [-56.0, -22.0, -10.0]),
            ("lh_parahippocampal", "parahippocampal", "left", [-24.0, -22.0, -18.0]),
            ("lh_paracentral", "paracentral", "left", [-8.0, -30.0, 62.0]),
            ("lh_parsopercularis", "parsopercularis", "left", [-50.0, 14.0, 10.0]),
            ("lh_parsorbitalis", "parsorbitalis", "left", [-38.0, 30.0, -10.0]),
            ("lh_parstriangularis", "parstriangularis", "left", [-46.0, 26.0, 10.0]),
            ("lh_pericalcarine", "pericalcarine", "left", [-12.0, -82.0, 10.0]),
            ("lh_postcentral", "postcentral", "left", [-42.0, -26.0, 54.0]),
            ("lh_posteriorcingulate", "posteriorcingulate", "left", [-6.0, -34.0, 26.0]),
            ("lh_precentral", "precentral", "left", [-44.0, -10.0, 50.0]),
            ("lh_precuneus", "precuneus", "left", [-8.0, -62.0, 38.0]),
            ("lh_rostralanteriorcingulate", "rostralanteriorcingulate", "left", [-6.0, 42.0, 10.0]),
            ("lh_rostralmiddlefrontal", "rostralmiddlefrontal", "left", [-34.0, 42.0, 26.0]),
            ("lh_superiorfrontal", "superiorfrontal", "left", [-18.0, 18.0, 54.0]),
            ("lh_superiorparietal", "superiorparietal", "left", [-24.0, -62.0, 54.0]),
            ("lh_superiortemporal", "superiortemporal", "left", [-54.0, -10.0, 2.0]),
            ("lh_supramarginal", "supramarginal", "left", [-52.0, -42.0, 30.0]),
            ("lh_frontalpole", "frontalpole", "left", [-24.0, 58.0, 4.0]),
            ("lh_temporalpole", "temporalpole", "left", [-42.0, 14.0, -30.0]),
            ("lh_transversetemporal", "transversetemporal", "left", [-50.0, -14.0, 8.0]),
            ("lh_insula", "insula", "left", [-36.0, 4.0, 4.0]),
            // Right hemisphere (mirrored x coordinates)
            ("rh_bankssts", "bankssts", "right", [42.0, -38.0, 12.0]),
            ("rh_caudalanteriorcingulate", "caudalanteriorcingulate", "right", [6.0, 34.0, 18.0]),
            ("rh_caudalmiddlefrontal", "caudalmiddlefrontal", "right", [38.0, 12.0, 42.0]),
            ("rh_cuneus", "cuneus", "right", [10.0, -88.0, 28.0]),
            ("rh_entorhinal", "entorhinal", "right", [28.0, -8.0, -22.0]),
            ("rh_fusiform", "fusiform", "right", [34.0, -42.0, -18.0]),
            ("rh_inferiorparietal", "inferiorparietal", "right", [48.0, -58.0, 42.0]),
            ("rh_inferiortemporal", "inferiortemporal", "right", [54.0, -30.0, -18.0]),
            ("rh_isthmuscingulate", "isthmuscingulate", "right", [8.0, -42.0, 22.0]),
            ("rh_lateraloccipital", "lateraloccipital", "right", [38.0, -78.0, 12.0]),
            ("rh_lateralorbitofrontal", "lateralorbitofrontal", "right", [30.0, 38.0, -12.0]),
            ("rh_lingual", "lingual", "right", [14.0, -70.0, -8.0]),
            ("rh_medialorbitofrontal", "medialorbitofrontal", "right", [8.0, 42.0, -10.0]),
            ("rh_middletemporal", "middletemporal", "right", [56.0, -22.0, -10.0]),
            ("rh_parahippocampal", "parahippocampal", "right", [24.0, -22.0, -18.0]),
            ("rh_paracentral", "paracentral", "right", [8.0, -30.0, 62.0]),
            ("rh_parsopercularis", "parsopercularis", "right", [50.0, 14.0, 10.0]),
            ("rh_parsorbitalis", "parsorbitalis", "right", [38.0, 30.0, -10.0]),
            ("rh_parstriangularis", "parstriangularis", "right", [46.0, 26.0, 10.0]),
            ("rh_pericalcarine", "pericalcarine", "right", [12.0, -82.0, 10.0]),
            ("rh_postcentral", "postcentral", "right", [42.0, -26.0, 54.0]),
            ("rh_posteriorcingulate", "posteriorcingulate", "right", [6.0, -34.0, 26.0]),
            ("rh_precentral", "precentral", "right", [44.0, -10.0, 50.0]),
            ("rh_precuneus", "precuneus", "right", [8.0, -62.0, 38.0]),
            ("rh_rostralanteriorcingulate", "rostralanteriorcingulate", "right", [6.0, 42.0, 10.0]),
            ("rh_rostralmiddlefrontal", "rostralmiddlefrontal", "right", [34.0, 42.0, 26.0]),
            ("rh_superiorfrontal", "superiorfrontal", "right", [18.0, 18.0, 54.0]),
            ("rh_superiorparietal", "superiorparietal", "right", [24.0, -62.0, 54.0]),
            ("rh_superiortemporal", "superiortemporal", "right", [54.0, -10.0, 2.0]),
            ("rh_supramarginal", "supramarginal", "right", [52.0, -42.0, 30.0]),
            ("rh_frontalpole", "frontalpole", "right", [24.0, 58.0, 4.0]),
            ("rh_temporalpole", "temporalpole", "right", [42.0, 14.0, -30.0]),
            ("rh_transversetemporal", "transversetemporal", "right", [50.0, -14.0, 8.0]),
            ("rh_insula", "insula", "right", [36.0, 4.0, 4.0]),
        ];

        for (id, label, hemisphere, coords) in regions {
            let node = ConnectomeNode {
                id: id.to_string(),
                node_type: NodeType::Region,
                label: label.to_string(),
                attributes: NodeAttributes {
                    atlas: Some("desikan-killiany".to_string()),
                    hemisphere: Some(hemisphere.to_string()),
                    coordinates_mni: Some(coords),
                    volume_mm3: None,
                    cell_type: None,
                    gene_symbol: None,
                    neurotransmitter: None,
                    custom: AHashMap::new(),
                },
                created_at: OffsetDateTime::now_utc(),
                updated_at: OffsetDateTime::now_utc(),
            };
            self.store.add_node(node)?;
        }

        Ok(self)
    }

    /// Add Schaefer atlas regions (placeholder - would load from file)
    pub fn add_schaefer_regions(&mut self, n_parcels: usize) -> Result<&mut Self> {
        // Placeholder - in practice would load from atlas file
        for i in 0..n_parcels {
            let hemi = if i < n_parcels / 2 { "left" } else { "right" };
            let node = ConnectomeNode {
                id: format!("schaefer_{}_{}", hemi, i),
                node_type: NodeType::Region,
                label: format!("Schaefer_{}_{}", hemi, i),
                attributes: NodeAttributes {
                    atlas: Some(format!("schaefer-{}", n_parcels)),
                    hemisphere: Some(hemi.to_string()),
                    coordinates_mni: None,
                    volume_mm3: None,
                    cell_type: None,
                    gene_symbol: None,
                    neurotransmitter: None,
                    custom: AHashMap::new(),
                },
                created_at: OffsetDateTime::now_utc(),
                updated_at: OffsetDateTime::now_utc(),
            };
            self.store.add_node(node)?;
        }
        Ok(self)
    }

    /// Add structural connectivity from a matrix
    pub fn add_structural_connectivity(
        &mut self,
        matrix: &DMatrix<f32>,
        node_ids: &[String],
    ) -> Result<&mut Self> {
        let n = matrix.nrows();
        assert_eq!(matrix.ncols(), n);
        assert_eq!(node_ids.len(), n);

        for i in 0..n {
            for j in 0..n {
                let weight = matrix[(i, j)];
                if weight > 0.001 {
                    // Threshold
                    let edge = ConnectomeEdge {
                        source: node_ids[i].clone(),
                        target: node_ids[j].clone(),
                        edge_type: EdgeType::StructuralTract,
                        attributes: EdgeAttributes {
                            weight,
                            myelin_integrity: None,
                            delay_ms: None,
                            neurotransmitter: None,
                            receptor_density: None,
                            plasticity_state: None,
                            p_value: None,
                            custom: AHashMap::new(),
                        },
                        created_at: OffsetDateTime::now_utc(),
                        updated_at: OffsetDateTime::now_utc(),
                    };
                    self.store.add_edge(edge)?;
                }
            }
        }
        Ok(self)
    }

    /// Add functional connectivity from a matrix
    pub fn add_functional_connectivity(
        &mut self,
        matrix: &DMatrix<f32>,
        node_ids: &[String],
    ) -> Result<&mut Self> {
        let n = matrix.nrows();
        assert_eq!(matrix.ncols(), n);
        assert_eq!(node_ids.len(), n);

        for i in 0..n {
            for j in 0..n {
                let weight = matrix[(i, j)];
                if weight.abs() > 0.1 {
                    // Threshold
                    let edge = ConnectomeEdge {
                        source: node_ids[i].clone(),
                        target: node_ids[j].clone(),
                        edge_type: EdgeType::FunctionalConnectivity,
                        attributes: EdgeAttributes {
                            weight: weight.abs(),
                            myelin_integrity: None,
                            delay_ms: None,
                            neurotransmitter: None,
                            receptor_density: None,
                            plasticity_state: None,
                            p_value: None,
                            custom: AHashMap::new(),
                        },
                        created_at: OffsetDateTime::now_utc(),
                        updated_at: OffsetDateTime::now_utc(),
                    };
                    self.store.add_edge(edge)?;
                }
            }
        }
        Ok(self)
    }

    /// List the region node ids currently held by the builder's store.
    ///
    /// Callers use this to obtain the ordered `node_ids` expected by
    /// `add_structural_connectivity` / `add_functional_connectivity` after
    /// populating atlas regions.
    pub fn region_node_ids(&self) -> Vec<String> {
        self.store.get_nodes_by_type(NodeType::Region).iter().map(|n| n.id.clone()).collect()
    }

    pub fn build(self) -> ConnectomeStore {
        self.store
    }
}

impl Default for ConnectomeBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tpt_math_linalg_dense::DMatrix;

    #[test]
    fn test_basic_node_edge_operations() {
        let store = ConnectomeStore::new();

        let node1 = ConnectomeNode {
            id: "node1".to_string(),
            node_type: NodeType::Region,
            label: "Region 1".to_string(),
            attributes: NodeAttributes::default(),
            created_at: OffsetDateTime::now_utc(),
            updated_at: OffsetDateTime::now_utc(),
        };
        let node2 = ConnectomeNode {
            id: "node2".to_string(),
            node_type: NodeType::Region,
            label: "Region 2".to_string(),
            attributes: NodeAttributes::default(),
            created_at: OffsetDateTime::now_utc(),
            updated_at: OffsetDateTime::now_utc(),
        };

        store.add_node(node1).unwrap();
        store.add_node(node2).unwrap();

        assert_eq!(store.node_count(), 2);
        assert!(store.get_node("node1").is_some());
        assert!(store.get_node("node3").is_none());

        let edge = ConnectomeEdge {
            source: "node1".to_string(),
            target: "node2".to_string(),
            edge_type: EdgeType::StructuralTract,
            attributes: EdgeAttributes { weight: 0.5, ..Default::default() },
            created_at: OffsetDateTime::now_utc(),
            updated_at: OffsetDateTime::now_utc(),
        };
        store.add_edge(edge).unwrap();

        assert_eq!(store.edge_count(), 1);

        let neighbors = store.get_neighbors("node1", None).unwrap();
        assert_eq!(neighbors.len(), 1);
        assert_eq!(neighbors[0].0.id, "node2");
    }

    #[test]
    fn test_desikan_killiany_builder() {
        let mut builder = ConnectomeBuilder::new();
        builder.add_desikan_killiany_regions().unwrap();
        let store = builder.build();

        assert_eq!(store.node_count(), 68);
        let regions = store.get_nodes_by_type(NodeType::Region);
        assert_eq!(regions.len(), 68);

        // Check hemispheres
        let left: Vec<_> = regions
            .iter()
            .filter(|n| n.attributes.hemisphere == Some("left".to_string()))
            .collect();
        let right: Vec<_> = regions
            .iter()
            .filter(|n| n.attributes.hemisphere == Some("right".to_string()))
            .collect();
        assert_eq!(left.len(), 34);
        assert_eq!(right.len(), 34);
    }

    #[test]
    fn test_structural_connectivity_matrix() {
        let mut builder = ConnectomeBuilder::new();
        builder.add_desikan_killiany_regions().unwrap();

        let node_ids: Vec<_> = builder
            .store
            .get_nodes_by_type(NodeType::Region)
            .iter()
            .map(|n| n.id.clone())
            .collect();

        // Create a simple ring connectivity
        let n = node_ids.len();
        let mut data = vec![0.0f32; n * n];
        for i in 0..n {
            data[i * n + (i + 1) % n] = 1.0;
            data[((i + 1) % n) * n + i] = 1.0;
        }
        let matrix = DMatrix::from_row_slice(n, n, &data);

        builder.add_structural_connectivity(&matrix, &node_ids).unwrap();
        let store = builder.build();

        assert_eq!(store.edge_count(), n * 2); // Bidirectional ring

        let metrics = store.compute_metrics().unwrap();
        assert_eq!(metrics.node_count, n);
        assert!(metrics.small_worldness >= 0.0);
    }

    #[test]
    fn test_k_hop_neighborhood() {
        let store = ConnectomeStore::new();

        // Create a chain: A -> B -> C -> D
        for id in ["A", "B", "C", "D"] {
            store
                .add_node(ConnectomeNode {
                    id: id.to_string(),
                    node_type: NodeType::Region,
                    label: id.to_string(),
                    attributes: NodeAttributes::default(),
                    created_at: OffsetDateTime::now_utc(),
                    updated_at: OffsetDateTime::now_utc(),
                })
                .unwrap();
        }

        for (s, t) in [("A", "B"), ("B", "C"), ("C", "D")] {
            store
                .add_edge(ConnectomeEdge {
                    source: s.to_string(),
                    target: t.to_string(),
                    edge_type: EdgeType::StructuralTract,
                    attributes: EdgeAttributes::default(),
                    created_at: OffsetDateTime::now_utc(),
                    updated_at: OffsetDateTime::now_utc(),
                })
                .unwrap();
        }

        // 1-hop from A
        let neighbors = store.k_hop_neighborhood("A", 1, None).unwrap();
        assert_eq!(neighbors.len(), 2); // A and B

        // 2-hop from A
        let neighbors = store.k_hop_neighborhood("A", 2, None).unwrap();
        assert_eq!(neighbors.len(), 3); // A, B, C

        // 3-hop from A
        let neighbors = store.k_hop_neighborhood("A", 3, None).unwrap();
        assert_eq!(neighbors.len(), 4); // A, B, C, D
    }

    #[test]
    fn test_subgraph_extraction() {
        let store = ConnectomeStore::new();

        for id in ["A", "B", "C", "D"] {
            store
                .add_node(ConnectomeNode {
                    id: id.to_string(),
                    node_type: NodeType::Region,
                    label: id.to_string(),
                    attributes: NodeAttributes::default(),
                    created_at: OffsetDateTime::now_utc(),
                    updated_at: OffsetDateTime::now_utc(),
                })
                .unwrap();
        }

        for (s, t) in [("A", "B"), ("B", "C"), ("C", "D"), ("A", "D")] {
            store
                .add_edge(ConnectomeEdge {
                    source: s.to_string(),
                    target: t.to_string(),
                    edge_type: EdgeType::StructuralTract,
                    attributes: EdgeAttributes::default(),
                    created_at: OffsetDateTime::now_utc(),
                    updated_at: OffsetDateTime::now_utc(),
                })
                .unwrap();
        }

        let subgraph =
            store.extract_subgraph(&["A".to_string(), "B".to_string(), "C".to_string()]).unwrap();
        assert_eq!(subgraph.nodes.len(), 3);
        assert_eq!(subgraph.edges.len(), 2); // A-B, B-C (not C-D or A-D)
    }

    #[test]
    fn test_serialization_roundtrip() {
        let mut builder = ConnectomeBuilder::new();
        builder.add_desikan_killiany_regions().unwrap();

        let node_ids: Vec<_> = builder
            .store
            .get_nodes_by_type(NodeType::Region)
            .iter()
            .map(|n| n.id.clone())
            .collect();

        let n = node_ids.len();
        let mut data = vec![0.0f32; n * n];
        for i in 0..n {
            data[i * n + (i + 1) % n] = 1.0;
        }
        let matrix = DMatrix::from_row_slice(n, n, &data);
        builder.add_structural_connectivity(&matrix, &node_ids).unwrap();

        let store = builder.build();
        let bytes = store.to_bytes().unwrap();
        let restored = ConnectomeStore::from_bytes(&bytes).unwrap();

        assert_eq!(restored.node_count(), store.node_count());
        assert_eq!(restored.edge_count(), store.edge_count());
    }

    /// Build an in-memory store from a list of undirected edges (node ids `n{i}`).
    fn build_store_with_edges(edges: &[(usize, usize)]) -> ConnectomeStore {
        let store = ConnectomeStore::new();
        let max_node = edges.iter().flat_map(|(a, b)| [*a, *b]).max().unwrap_or(0);
        for i in 0..=max_node {
            store
                .add_node(ConnectomeNode {
                    id: format!("n{i}"),
                    node_type: NodeType::Region,
                    label: format!("n{i}"),
                    attributes: NodeAttributes::default(),
                    created_at: OffsetDateTime::now_utc(),
                    updated_at: OffsetDateTime::now_utc(),
                })
                .unwrap();
        }
        for &(a, b) in edges {
            store
                .add_edge(ConnectomeEdge {
                    source: format!("n{a}"),
                    target: format!("n{b}"),
                    edge_type: EdgeType::StructuralTract,
                    attributes: EdgeAttributes { weight: 1.0, ..Default::default() },
                    created_at: OffsetDateTime::now_utc(),
                    updated_at: OffsetDateTime::now_utc(),
                })
                .unwrap();
        }
        store
    }

    /// Reference-graph test: two disjoint cliques have clear community structure,
    /// so Newman modularity must be substantially positive (≈0.5 for two equal cliques).
    #[test]
    fn test_modularity_detects_two_communities() {
        let mut edges = Vec::new();
        for c in 0..2usize {
            for i in 0..5 {
                for j in (i + 1)..5 {
                    edges.push((c * 5 + i, c * 5 + j));
                }
            }
        }
        let store = build_store_with_edges(&edges);
        let metrics = store.compute_metrics().unwrap();
        // Each K5 has degree 4; expected Q = 0.5. Allow tolerance for the
        // label-propagation community detection.
        assert!(
            metrics.modularity > 0.4,
            "expected high modularity for two disjoint cliques, got {}",
            metrics.modularity
        );
    }

    /// Reference-graph test: a single complete graph is one undifferentiated community,
    /// so modularity must be near zero (Q = 0 exactly in the Newman formulation).
    #[test]
    fn test_modularity_single_community_near_zero() {
        let mut edges = Vec::new();
        for i in 0..8 {
            for j in (i + 1)..8 {
                edges.push((i, j));
            }
        }
        let store = build_store_with_edges(&edges);
        let metrics = store.compute_metrics().unwrap();
        assert!(
            metrics.modularity < 0.1 && metrics.modularity > -0.01,
            "expected modularity near 0 for a single clique, got {}",
            metrics.modularity
        );
    }

    /// Reference-graph test: small-worldness is defined to be 0 for disconnected graphs.
    #[test]
    fn test_small_worldness_disconnected_is_zero() {
        let edges = [(0usize, 1usize), (2, 3)]; // two separate components
        let store = build_store_with_edges(&edges);
        let metrics = store.compute_metrics().unwrap();
        assert_eq!(metrics.small_worldness, 0.0);
    }

    /// Macro-scale correctness/performance checkpoint (TODO.md Phase 1 load/correctness
    /// test): a Schaefer-200 connectome (200 nodes) with a deterministic ring-lattice
    /// structural connectivity (degree-4). Validates node/edge counts, metrics
    /// stability, and serialization round-trip at a realistic atlas scale.
    #[test]
    fn test_macro_scale_schaefer200() {
        const N: usize = 200;
        const K: usize = 4; // degree (nearest K neighbors, undirected)

        let mut builder = ConnectomeBuilder::new();
        builder.add_schaefer_regions(N).unwrap();
        let node_ids: Vec<String> = builder
            .store
            .get_nodes_by_type(NodeType::Region)
            .iter()
            .map(|n| n.id.clone())
            .collect();
        assert_eq!(node_ids.len(), N);

        // Deterministic ring-lattice adjacency: connect node i to its K nearest
        // neighbors (±K/2) on the ring. Symmetric => K*N directed edges.
        let mut data = vec![0.0f32; N * N];
        for i in 0..N {
            for d in 1..=(K / 2) {
                let j = (i + d) % N;
                let l = (i + N - d) % N;
                data[i * N + j] = 1.0;
                data[j * N + i] = 1.0;
                data[i * N + l] = 1.0;
                data[l * N + i] = 1.0;
            }
        }
        let matrix = DMatrix::from_row_slice(N, N, &data);
        builder.add_structural_connectivity(&matrix, &node_ids).unwrap();
        let store = builder.build();

        assert_eq!(store.node_count(), N);
        assert_eq!(store.edge_count(), N * K, "ring lattice degree-{} => {} edges", K, N * K);

        let metrics = store.compute_metrics().unwrap();
        assert_eq!(metrics.node_count, N);
        assert_eq!(metrics.edge_count, N * K);
        assert!(metrics.small_worldness.is_finite());
        assert!(metrics.modularity.is_finite() && metrics.modularity < 1.0);
        assert!(metrics.rich_club_coefficient.is_finite());

        // 1-hop neighborhood of a node is exactly its K neighbors.
        let nb =
            store.k_hop_neighborhood(&node_ids[0], 1, Some(EdgeType::StructuralTract)).unwrap();
        assert_eq!(nb.len(), K + 1, "node + its K neighbors");

        // Serialization round-trip preserves the macro-scale graph.
        let bytes = store.to_bytes().unwrap();
        let restored = ConnectomeStore::from_bytes(&bytes).unwrap();
        assert_eq!(restored.node_count(), N);
        assert_eq!(restored.edge_count(), N * K);
    }

    /// Cross-scale join correctness test (TODO.md Phase 2 "Cross-scale join
    /// correctness test"): a macro region centroid must pull in the nearby micro
    /// neuron nodes and exclude a distant one, returning exact euclidean distances.
    #[test]
    fn test_join_region_spatial() {
        let store = ConnectomeStore::new();

        store
            .add_node(ConnectomeNode {
                id: "lh_hipp".to_string(),
                node_type: NodeType::Region,
                label: "Hippocampus".to_string(),
                attributes: NodeAttributes {
                    hemisphere: Some("left".to_string()),
                    coordinates_mni: Some([-24.0, -18.0, -18.0]),
                    ..Default::default()
                },
                created_at: OffsetDateTime::now_utc(),
                updated_at: OffsetDateTime::now_utc(),
            })
            .unwrap();

        // Nearby neurons (within ~3mm of the region centroid).
        store.add_neuron_node("n_near1", [-23.0, -17.0, -17.0], Some("glutamate"), None).unwrap();
        store.add_neuron_node("n_near2", [-25.0, -19.0, -19.0], Some("gaba"), None).unwrap();
        // Distant neuron (right hemisphere, far away).
        store.add_neuron_node("n_far", [40.0, 30.0, 20.0], Some("glutamate"), None).unwrap();

        let joined = store.join_region("lh_hipp", &[NodeType::Neuron], 8.0).unwrap();
        let ids: Vec<&str> = joined.iter().map(|(n, _)| n.id.as_str()).collect();
        assert_eq!(ids.len(), 2, "only the two nearby neurons join");
        assert!(ids.contains(&"n_near1"));
        assert!(ids.contains(&"n_near2"));
        assert!(!ids.contains(&"n_far"));

        // Distances are exact euclidean values.
        let d1 = joined.iter().find(|(n, _)| n.id == "n_near1").unwrap().1;
        let expected = ((1.0f32).powi(2) * 3.0).sqrt(); // sqrt(3) ~ 1.732
        assert!((d1 - expected).abs() < 1e-4);
    }

    /// Micro-scale synapse test: a small recurrent inhibitory circuit with typed
    /// synapses (GABA / glutamate) exercising the Phase 2 synapse attributes.
    #[test]
    fn test_micro_scale_synapse() {
        let store = ConnectomeStore::new();

        store.add_neuron_node("n1", [-40.0, -30.0, -10.0], Some("glutamate"), Some("PYN")).unwrap();
        store.add_neuron_node("n2", [-41.0, -31.0, -9.0], Some("gaba"), Some("INT")).unwrap();
        store.add_glial_node("g1", [-40.5, -30.5, -9.5], "astrocyte").unwrap();

        store.add_synapse_edge("n1", "n2", 0.8, Some("glutamate"), Some(1.0), Some(0.5)).unwrap();
        store.add_synapse_edge("n2", "n1", 0.4, Some("gaba"), Some(0.7), Some(0.2)).unwrap();

        assert_eq!(store.get_synapses(None).len(), 2);
        assert_eq!(store.get_synapses(Some("gaba")).len(), 1);
        assert!((store.synapse_strength("n1").unwrap() - 0.8).abs() < 1e-6);

        // The synapse edges must not pollute macro-scale structural edge queries.
        let metrics = store.compute_metrics().unwrap();
        assert_eq!(metrics.node_count, 3);
        assert_eq!(
            store.get_edges_by_type(EdgeType::StructuralTract).len(),
            0,
            "synapses are not StructuralTract edges"
        );
    }

    /// Phase 2 micro-scale load / scale-ceiling checkpoint (TODO.md cross-phase
    /// dependency #2). Builds a realistic micro-circuit: `N` neurons with a
    /// sparse, degree-`K` synapse graph, then validates counts and that
    /// neighbor traversal + serialization remain correct at that scale. This is
    /// the explicit risk checkpoint against the Phase 0 on-disk ADR.
    #[test]
    fn test_micro_scale_load_checkpoint() {
        const N: usize = 5_000; // neurons
        const K: usize = 20; // average synapse degree (directed)

        let store = ConnectomeStore::new();
        for i in 0..N {
            let mni = [
                (i as f32 * 0.01) - 50.0,
                ((i / 100) as f32 * 0.1) - 50.0,
                ((i % 50) as f32 * 0.2) - 5.0,
            ];
            let nt = if i % 4 == 0 { Some("gaba") } else { Some("glutamate") };
            store.add_neuron_node(&format!("n{i}"), mni, nt, None).unwrap();
        }

        let mut synapses = 0usize;
        for i in 0..N {
            for d in 1..=K {
                let j = ((i * 2654435761) ^ d.wrapping_mul(40503)) % N;
                if j != i {
                    let w = ((i + j) % 100) as f32 / 100.0 + 0.01;
                    let nt = if i % 4 == 0 { Some("gaba") } else { Some("glutamate") };
                    store
                        .add_synapse_edge(&format!("n{i}"), &format!("n{j}"), w, nt, None, None)
                        .unwrap();
                    synapses += 1;
                }
            }
        }

        assert_eq!(store.node_count(), N);
        assert_eq!(store.edge_count(), synapses, "synapse edge count must match");

        // Traversal correctness: a neuron's outgoing neighbors equal its degree.
        let out = store.get_neighbors("n0", Some(EdgeType::Synapse)).unwrap();
        assert_eq!(out.len(), K, "node 0 has exactly K outgoing synapses");

        // Serialization round-trip preserves the micro-scale graph.
        let gaba_before = store.get_synapses(Some("gaba")).len();
        let bytes = store.to_bytes().unwrap();
        let restored = ConnectomeStore::from_bytes(&bytes).unwrap();
        assert_eq!(restored.node_count(), N);
        assert_eq!(restored.edge_count(), synapses);
        assert_eq!(restored.get_synapses(Some("gaba")).len(), gaba_before);
    }

    #[test]
    fn test_simulation_scope_record_and_query() {
        let store = ConnectomeStore::new();
        store
            .add_node(ConnectomeNode {
                id: "ctx_l".to_string(),
                node_type: NodeType::Region,
                label: "ctx_l".to_string(),
                attributes: NodeAttributes::default(),
                created_at: OffsetDateTime::now_utc(),
                updated_at: OffsetDateTime::now_utc(),
            })
            .unwrap();
        store
            .add_node(ConnectomeNode {
                id: "hip_l".to_string(),
                node_type: NodeType::Region,
                label: "hip_l".to_string(),
                attributes: NodeAttributes::default(),
                created_at: OffsetDateTime::now_utc(),
                updated_at: OffsetDateTime::now_utc(),
            })
            .unwrap();
        store
            .add_edge(ConnectomeEdge {
                source: "ctx_l".to_string(),
                target: "hip_l".to_string(),
                edge_type: EdgeType::FunctionalConnectivity,
                attributes: EdgeAttributes::default(),
                created_at: OffsetDateTime::now_utc(),
                updated_at: OffsetDateTime::now_utc(),
            })
            .unwrap();

        // A neural-mass run over ctx_l should record the node and its incident edge.
        store.record_simulation_scope("run1", &["ctx_l".to_string()]).unwrap();
        let scope = store.get_simulation_scope("run1").unwrap();
        assert_eq!(scope.node_ids, vec!["ctx_l".to_string()]);
        assert_eq!(scope.edge_ids.len(), 1);
        assert!(scope.edge_ids[0].starts_with("ctx_l|hip_l|functional_connectivity"));

        // Reverse lookup: which runs touched hip_l via an incident edge?
        let runs = store.simulation_scopes_for_node("hip_l");
        assert!(runs.contains(&"run1".to_string()));

        // Empty scope is still recorded (e.g. abstract spiking network with no
        // connectome nodes).
        store.record_simulation_scope("run2", &[]).unwrap();
        let empty = store.get_simulation_scope("run2").unwrap();
        assert!(empty.node_ids.is_empty());

        // Scope survives serialization round-trip.
        let bytes = store.to_bytes().unwrap();
        let restored = ConnectomeStore::from_bytes(&bytes).unwrap();
        assert_eq!(
            restored.get_simulation_scope("run1").unwrap().node_ids,
            vec!["ctx_l".to_string()]
        );
        assert_eq!(restored.get_simulation_scope("run2").unwrap().node_ids.len(), 0);
    }
}
