# ADR 003: Genuine ZK-SNARK Track (Non-Blocking Parallel R&D)

## Status
Accepted

## Context
The spec claims "zero-knowledge proofs for cognitive data". Options considered:
1. **Differential privacy substitute** - simpler, but doesn't meet the spec's cryptographic claim
2. **Genuine ZK-SNARK circuits** - proves correctness of computed graph-theoretic metrics without revealing underlying connectivity matrix

The spec's ambition is genuine ZK-SNARKs for: modularity, small-worldness, rich-club coefficient proofs on connectome data.

## Decision
Pursue genuine ZK-SNARK circuit work as a **non-blocking parallel R&D track** starting in Phase 0:
- `tpt-cerebrum-zk` crate isolated from Phase 1 critical path
- Proof-system library: `arkworks` (BN254/BLS12-381, Groth16) evaluated against `halo2`
- Toy circuit first: prove "graph has exactly N edges" without revealing adjacency
- Real target: prove graph-theoretic metric correctness (modularity, small-worldness, rich-club)
- Benchmark at macro-scale (Desikan-Killiany 68 regions, Schaefer up to 1000 parcels)
- Trusted-setup vs transparent-setup decision based on proving time

## Consequences
### Positive
- Meets spec's "zero-knowledge proofs for cognitive data" claim authentically
- Non-blocking: Phase 1 delivers without ZK; ZK graduates as optional verified-export path
- Parallel track can be extended in Phase 3 (simulation outputs) and Phase 4 (cross-domain)
- Research value: feasibility data for future production use

### Negative
- R&D track may not graduate to production viability
- Proving time at realistic scale unknown until benchmarked
- Trusted-setup ceremony complexity if Groth16 chosen
- Circuit authoring ergonomics for graph statistics non-trivial

## Risk Mitigation
- Phase 0: Toy circuit feasibility spike (edge count proof)
- Phase 1: Real graph-metric proof as optional path (not required for standard queries)
- Phase 3/4: Extend proof types if track proves viable
- Explicit graduation checkpoints: each phase checks if track is ready to graduate further
- Document what shipped vs. research-stage at Phase 4

## Related
- ADR 001: Custom storage engines (ZK needs connectome-store data)
- ADR 002: Custom capability/audit (ZK proofs may be capability-gated)
- Phase 0 ZK tasks in TODO.md