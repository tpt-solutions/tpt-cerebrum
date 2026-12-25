# tpt-cerebrum-zk

Zero-knowledge proof research for [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). The aim is to prove that a graph metric, such as modularity, small-worldness or rich-club coefficient, was computed correctly from a subject's connectome, without revealing the connectivity matrix. The circuits are written for [arkworks](https://arkworks.rs) and proved with Groth16.

This is a **parallel R&D track**. It is non-blocking, so it never gates Phase 1 delivery, and it is not used on the standard query path.

## Status

Research prototype. The proving and verification plumbing works. Not every circuit enforces its metric yet, so **do not rely on the proofs for correctness until the circuits are completed**. See [Known limitations](#known-limitations).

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
| `EdgeCountCircuit`            | The public edge count matches the private adjacency                   | Present; constraints not yet reviewed |
| `ModularityCircuit`           | The public modularity Q matches the private adjacency and communities | Placeholder           |
| `SmallWorldnessCircuit`       | The public small-worldness matches the private adjacency              | Placeholder           |
| `RichClubCircuit`             | The public rich-club coefficient matches the private adjacency        | Placeholder           |
| `SimulationAggregateCircuit`  | A public aggregate matches a private simulation trajectory            | Present; constraints not yet reviewed |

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

Create a circuit, run `setup` once per circuit shape, then `prove` and `verify`. Check `src/lib.rs` for the exact generic bounds.

## Dependencies

- Workspace: none.
- External: arkworks crates (`ark-bn254`, `ark-ec`, `ark-ff`, `ark-groth16`, `ark-r1cs-std`, `ark-relations`, `ark-serialize`, `ark-snark`, `ark-std`), `arkworks-gadgets`, `blake3`, `rand`, `parking_lot`, `hex`, `serde`, `chrono`, `uuid`.

## Testing

```bash
cargo test -p tpt-cerebrum-zk
```

Property tests use `proptest`.

## Known limitations

- **Three circuits do not prove their metric.** `ModularityCircuit`, `SmallWorldnessCircuit` and `RichClubCircuit` enforce only a trivial constraint (`x == x`). They compute no metric, so a valid proof from these circuits does not show that the claimed value is correct. Do not use them to certify anything.
- **Circuit review is pending.** Treat every circuit as unreviewed until its constraints are checked against an independent reference implementation, including the two circuits marked above.
- **Key files are not managed.** `load_keys` reads keys from paths you supply. Store proving keys securely. The workspace `.gitignore` excludes proving-key artifacts.

## Related

- [`tpt-cerebrum-nexus`](../tpt-cerebrum-nexus/README.md): computes the graph metrics these circuits are meant to prove.
- [`tpt-cerebrum-simulacrum`](../tpt-cerebrum-simulacrum/README.md): produces the trajectories that the simulation-aggregate circuit covers.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
