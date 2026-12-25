# tpt-cerebrum-connectome-store

A sparse-graph engine for connectomic data in [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). It holds macro-scale connectomes (regions and their tracts) and micro-scale ones (columns, cells, genes), with typed nodes and edges, and provides graph-theory measures directly on the stored data.

## Status

Phase 1 and Phase 2. The graph model, traversal and metrics are in place. The Schaefer atlas loader is a placeholder, and incremental adjacency updates are not implemented. See [Known limitations](#known-limitations).

## What it provides

- **Typed nodes** (`NodeType`): `Region`, `Column`, `Nucleus`, `Cell`, `Neuron`, `GlialCell`, `Gene`.
- **Typed edges** (`EdgeType`): `StructuralTract`, `FunctionalConnectivity`, `Synapse`, `Microcircuit`, `IntraRegional`, `GeneRegulation`.
- **Sparse adjacency** in CSR/CSC form via [`sprs`](https://crates.io/crates/sprs), for structural and functional connectivity.
- **Traversal.** Neighbours in either direction (`get_neighbors`, `get_incoming`), k-hop neighbourhoods, and subgraph extraction.
- **Metrics.** `compute_metrics` returns a `GraphMetrics` report covering small-worldness, modularity and rich-club coefficient.
- **Synapses.** Neuron and glial helpers (`add_neuron_node`, `add_glial_node`), synapse edges (`add_synapse_edge`), and lookup by neurotransmitter (`get_synapses`).
- **Simulation scopes.** `record_simulation_scope` and `get_simulation_scope` link a simulation run to the nodes it covered.
- **Serialisation.** `to_bytes` and `from_bytes` snapshot the whole store.

| Item                                          | Purpose                                              |
|-----------------------------------------------|------------------------------------------------------|
| `ConnectomeStore`                             | The graph: add, update, remove, query and measure    |
| `ConnectomeBuilder`                           | Builder for standard atlas-based connectomes         |
| `ConnectomeNode`, `ConnectomeEdge`            | Node and edge records                                |
| `NodeAttributes`, `EdgeAttributes`            | Attribute bags, including the edge `weight` and `p_value` |
| `Subgraph`, `GraphMetrics`, `SimulationScope` | Query and analysis outputs                           |
| `ConnectomeError`                             | Error type                                           |

## Usage

```rust
use tpt_cerebrum_connectome_store::ConnectomeStore;

let store = ConnectomeStore::new();
let regions = store.get_nodes_by_type(tpt_cerebrum_connectome_store::NodeType::Region);
let metrics = store.compute_metrics()?;
```

`ConnectomeNode` and `ConnectomeEdge` are constructed with their attribute structs, so see `src/lib.rs` for the fields before writing records by hand.

## Dependencies

- Workspace: none.
- External: `sprs`, `petgraph`, `nalgebra`, `ndarray`, `sled`, `arrow`/`parquet`, `tonic`/`prost`, `blake3`, `lz4_flex`, `postcard`, `bincode`, `indexmap`, `smallvec`.

## Testing

```bash
cargo test -p tpt-cerebrum-connectome-store
```

The tests include macro-scale correctness and performance checkpoints, a cross-scale join correctness test, and a micro-scale load and scale-ceiling check. Property tests use `proptest`, and benchmarks use `criterion`.

## Known limitations

- **Atlas loading is a placeholder.** The helper that adds Schaefer atlas regions creates them in code. It does not read an atlas file.
- **Adjacency is rebuilt, not updated incrementally.** After a change, the adjacency matrices are rebuilt in full. The source notes this as simplified, and it will not scale to very large graphs.
- **Edge `p_value` is not set by this crate.** Some producers, such as the functional-connectivity path in `tpt-cerebrum-nexus`, currently write a fixed placeholder value. Do not treat `p_value` as a real statistic until those producers are fixed.

## Related

- [`tpt-cerebrum-core`](../tpt-cerebrum-core/README.md): the data-access layer that persists these graphs alongside relational metadata.
- [`tpt-cerebrum-nexus`](../tpt-cerebrum-nexus/README.md): builds macro-scale connectomes from imaging data.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
