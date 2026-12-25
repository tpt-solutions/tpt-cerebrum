# tpt-cerebrum-zk

Zero-knowledge proof research for [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). The aim is to prove that a graph metric, such as modularity, small-worldness or rich-club coefficient, was computed correctly from a subject's connectome, without revealing the connectivity matrix. The circuits are written for [arkworks](https://arkworks.rs) and proved with Groth16.

This is a **parallel R&D track**. It is non-blocking, so it never gates Phase 1 delivery, and it is not used on the standard query path.

## Status

Research prototype. Four circuit types enforce their statements and are covered by tests that compare them with native computations. Small-worldness is not implemented, and `ZkSystem` refuses to set it up, prove or verify. The proofs have not been independently reviewed, so do not use them for anything that must be correct. See [Known limitations](#known-limitations).

## What it provides

**Proving system** (`ZkSystem`)

- `ZkSystem::new(ZkConfig)` creates a system for a chosen curve (`CurveType`: `Bn254` or `Bls12_381`).
- `setup` generates a Groth16 key pair (`KeyPair`).
- `prove` produces a `ZkProof`.
- `verify` checks a proof and returns `Result<bool>`.
- `load_keys` reads proving and verifying keys from disk. `get_proof` retrieves a stored proof by id.

**Circuits**

| Circuit                       | Intended statement                                                    | Status                |
|-------------------------------|-----------------------------------------------------------------------|-----------------------|
| `EdgeCountCircuit`            | The public edge count matches the private adjacency (entries are bits)              | Implemented |
| `ModularityCircuit`           | Public `M = 2m` and `T` match the private graph and partition, so `Q = T / M²`      | Implemented |
| `RichClubCircuit`             | Public `N_k` and `E_k` match the private graph at degree threshold `k`, so `φ(k) = 2E_k / (N_k(N_k−1))` | Implemented |
| `SimulationAggregateCircuit`  | Public `n`, sum and L2 energy match a private simulation trajectory of length `n`     | Implemented |
| `SmallWorldnessCircuit`       | Would need shortest paths inside the circuit                                          | Not implemented; refused |

Modularity and rich-club use exact integer arithmetic over the field. The verifier recovers the metric from the public values without fixed-point rounding. The partition, the adjacency matrix and the trajectory stay private.

`ZkSystem::prove` checks that the witness satisfies the circuit before proving. A false statement returns an error instead of a proof.

The `CircuitType` enum also lists `Connectedness` and `Custom`, which have no circuit here.

**Verified export** (`verified-export` feature). A `VerifiedExport` bundles a metric with its proof, and `verify_export` checks it. The standard query path does not call this code. It runs only when a consumer requests a verified export.

**Benchmarks and feasibility.** The `benchmark` module provides `benchmark_prove` and `benchmark_verify`, and `run_feasibility_spike` runs the feasibility spike. The `bench_scale` example needs the `verified-export` feature.

**Public inputs.** The `PublicInputs` trait gives the values a verifier sees. Everything else in a circuit stays private.

## Features

| Feature           | Default | Enables                                                                  |
|-------------------|---------|--------------------------------------------------------------------------|
| `verified-export` | off     | `verified_export` module, `VerifiedExport`, and the `bench_scale` example |

```bash
cargo run -p tpt-cerebrum-zk --example bench_scale --features verified-export
```

## Usage

```rust
use tpt_cerebrum_zk::{ZkConfig, ZkSystem};

let system = ZkSystem::new(ZkConfig::default());
```

Create a circuit, run `setup` for its shape, then `prove` and `verify`. `setup` runs again automatically when the verified-export helpers see a different size. Check `src/lib.rs` for the exact generic bounds.

## Dependencies

- Workspace: none.
- External: arkworks crates (`ark-bn254`, `ark-ec`, `ark-ff`, `ark-groth16`, `ark-r1cs-std`, `ark-relations`, `ark-serialize`, `ark-snark`, `ark-std`), `arkworks-gadgets`, `blake3`, `rand`, `parking_lot`, `hex`, `serde`, `chrono`, `uuid`.

## Testing

```bash
cargo test -p tpt-cerebrum-zk
```

Property tests use `proptest`.

## Known limitations

- **Small-worldness is not implemented.** It needs characteristic path length, which means verifying shortest paths in-circuit. Until that exists, the type is refused rather than given a placeholder.
- **Circuits are not independently reviewed.** The tests compare the circuits with native computations, including a known modularity value (two triangles give Q = 0.5). That is not an audit. Have the constraints reviewed before relying on the proofs.
- **One key per circuit type.** Keys are bound to the circuit's constraint count (node count, or series length for aggregates). A key for one size cannot prove another size, and `prove` refuses the mismatch. The verified-export helpers replace the key when the size changes, so proofs made under the previous key no longer verify with this `ZkSystem`.
- **Setup is not a trusted ceremony.** `setup` samples its randomness inside the calling process, so whoever runs it can in principle forge proofs for that key. Verified exports are therefore only as trustworthy as the party that ran setup. Do not present them as sound to an adversarial verifier until keys come from a multi-party ceremony or the system uses a transparent proof.
- **Key files are not managed.** `load_keys` reads keys from paths you supply. Store proving keys securely. The workspace `.gitignore` excludes proving-key artifacts.

## Related

- [`tpt-cerebrum-nexus`](../tpt-cerebrum-nexus/README.md): computes the graph metrics these circuits are meant to prove.
- [`tpt-cerebrum-simulacrum`](../tpt-cerebrum-simulacrum/README.md): produces the trajectories that the simulation-aggregate circuit covers.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
