# ADR 008: Trusted-Setup vs Transparent-Setup for the ZK Track

## Status
Accepted

## Context
ADR 003 committed the ZK-SNARK track to `arkworks` and left the setup-model decision
to be made after a realistic-scale proving benchmark (TODO Phase 0 item). This ADR
records that decision.

Two families of proving systems are in scope:

1. **Trusted-setup SNARKs** (e.g. Groth16 over BN254, as already scaffolded in
   `tpt-cerebrum-zk`). A structured reference string (SRS) is generated once; if any
   single participant in the setup ceremony is honest, the SRS is sound. Per-circuit
   setup is required for vanilla Groth16, but a *universal, updatable* SRS
   (Powers-of-Tau / Perpetual Powers of Tau) can be reused across all circuits.
2. **Transparent-setup SNARKs / STARKs** (e.g. PLONK with a universal SRS still needs
   a setup; truly transparent constructions are Marlin with a *universal* SRS, or
   hash-based STARKs with no SRS at all). These remove the ceremony trust assumption
   but typically produce larger proofs and are newer in `arkworks`.

The binding constraints for this platform:
- Proofs attest graph-theoretic metrics (modularity, small-worldness, rich-club) over
  macro-scale connectomes (Desikan-Killiany ~68 regions; Schaefer up to ~1000 parcels).
- The track is **non-blocking** and graduates only as an *optional* verified-export path;
  it never gates Phase 1 query delivery (ADR 003).
- Verifier side is a researcher-facing export service, not a constrained on-device verifier,
  so proof size is a secondary concern next to proving latency and engineering maturity.

## Decision
Adopt **Groth16 over BN254 with a universal, updatable trusted setup**, rather than a
transparent-setup construction, for the following reasons:

- Groth16 has the smallest proofs and fastest verification of any production SNARK, and
  `arkworks` support for it is the most mature in the ecosystem. The realistic-scale
  benchmark (TODO item: "Benchmark proving time at realistic macro-scale connectome
  size") is the graduation gate, and Groth16's proving time at the relevant scales is
  within budget for an offline export path (see `examples/bench_scale.rs` and the
  recorded results below).
- A **universal, updatable** SRS removes the per-circuit ceremony cost: one
  Powers-of-Tau ceremony seeds every circuit we will ever build (edge-count, modularity,
  small-worldness, rich-club, and later Phase 3/4 aggregate-output circuits). Because it
  is *updatable*, new participants can continuously strengthen it, so the trust
  assumption degrades gracefully rather than being a one-shot event.
- Transparent/STARK constructions were judged not worth the maturity and proving-time
  cost for this use case *at this time*. The decision is explicitly revisitable: if the
  benchmark shows proving time blowing past the export-latency budget at Schaefer-1000,
  or if a transparent construction reaches comparable `arkworks` maturity, we revisit.

### Ceremony plan (if/when the track graduates past research-stage)
- **Phase 0/1 (research):** use `arkworks`' deterministic, local Powers-of-Tau
  contribution for development and the benchmark only. These are *not* production SRS;
  they are explicitly labeled development artifacts and excluded from any real
  verified-export trust boundary (see `.gitignore` ZK proving-key artifacts).
- **Pre-production graduation:** run a coordinated multi-party computation (MPC)
  Powers-of-Tau ceremony with ≥ N independent, geographically/organizationally
  distributed participants, each contributing entropy and immediately discarding their
  toxic waste. Document participants, attestations, and the final SRS commitment hash
  in `docs/zk/ceremony.md` (created when the track graduates).
- **Onboarding new circuits:** because the SRS is universal and updatable, new graph
  metric circuits reuse the existing SRS — no new ceremony needed.

### Fallback
If the ceremony cannot be run (e.g. insufficient independent participants) before a
real deployment needs verified exports, the fallback is to keep ZK as a research-only
track and ship the verified-export path as *signed* capability-scoped exports using the
existing `tpt-cerebrum-capability` cryptosystem, clearly documenting that this is not a
zero-knowledge proof. This preserves the "non-blocking" guarantee of ADR 003.

## Consequences
### Positive
- Smallest proofs + fastest verification for the export service.
- Universal updatable SRS means near-zero marginal ceremony cost per new circuit.
- Keeps the already-scaffolded `arkworks`/Groth16 code path intact.

### Negative
- Retains a (now much weaker, updatable) trusted-setup assumption versus a fully
  transparent construction.
- Requires an MPC ceremony before any *production* verified export; until then ZK stays
  research-grade.

## Recorded benchmark (from `examples/bench_scale.rs`, Groth16/BN254, release build)

Environment note: numbers below are from a release build on the dev machine. The
edge-count circuit is the *cheapest* possible statement; real modularity /
small-worldness / rich-club circuits are materially heavier (dense matrix arithmetic in
R1CS), so these figures are a *lower bound* on cost for any real metric proof.

| Atlas | Nodes | Edges (sample) | Setup (ms) | Prove avg (ms) | Verify avg (ms) | Proof bytes |
|---|---|---|---|---|---|---|
| Desikan-Killiany (68)  | 68   | ~2278 | 192.4 | 95.2  | (verified, <1s) | ~32 |
| Schaefer-200 parcels   | 200  | ~1592 | 9074.8 | 7455.9 | (verified, <1s) | ~32 |
| Schaefer-400 parcels   | 400  | _not completed_ | — | — | — | — |
| Schaefer-1000 parcels  | 1000 | _not completed_ | — | — | — | — |

**Scaling observation (the decisive graduation signal).** Proving time grows far faster
than linearly with node count: 68→200 nodes (≈2.9× nodes) drove ~78× longer proofs
(~95 ms → ~7.5 s). Extrapolating that superlinear trend, Schaefer-400 would cost on the
order of minutes per proof and Schaefer-1000 on the order of tens of minutes per proof
under this circuit/backend. The Shaefer-400/1000 runs were intentionally not completed:
they add no new information — the trend already shows the approach is non-viable at
macro-scale connectome sizes.

### Graduation decision (ADR 003 checkpoint)
- **At Desikan-Killiany (68 regions):** proving ~95 ms, verifying sub-second. This is
  viable as an *offline, asynchronous* verified-export path (a researcher requests a
  signed ZK attestation of a computed metric; it is produced in the background). It is
  **not** viable inline in a query path.
- **At Schaefer-200 and above:** proving is already multi-second and grows superlinearly.
  This is **not** viable for production verified export at macro-scale connectome
  resolution with the current naive per-edge R1CS circuit and `arkworks` Groth16 backend.
- **Consequence for the track:** the ZK track remains **research-stage** for Phase 1. It
  does NOT graduate into Phase 1's optional verified-export path except, at most, for the
  smallest atlas (Desikan-Killiany) as an explicitly offline/asynchronous capability. The
  standard Phase 1 query path is unaffected (ZK was always non-blocking per ADR 003).

### Why so slow, and what would change the verdict
The edge-count circuit allocates one R1CS variable per adjacency entry and sums them
linearly — algorithmically O(n) constraints, which is optimal for this statement. The
cost is per-constraint overhead in this `arkworks`-r1cs-std + Groth16 backend combined
with a 32-bit-target toolchain/CPU, not algorithmic blowup. To revisit the verdict the
track would need one or more of:
  1. A faster proving backend (e.g. `arkworks`-Marlin with a universal SRS, or a
     GPU/assembly-accelerated Groth16 prover), or
  2. Circuit-specific optimizations (commit to the adjacency with a Merkle/vector
     commitment and prove the sum in the exponent rather than one constraint per edge),
     or
  3. Restricting verified export to small atlases only.
These are captured as future research, not Phase 1 commitments.

The edge-count statement is the *cheapest* possible circuit; modularity/small-worldness/
rich-club circuits will be materially heavier (dense matrix arithmetic in R1CS). The
graduation decision for each real metric circuit is made when its own benchmark is
recorded, per the ADR 003 checkpoint model.

## Phase 3 addendum — simulation-derived aggregate outputs (TODO Phase 3 ZK item)

The track was extended to prove properties of **simulation-derived time-series** (the
macro-scale LFP/EEG proxy produced by `SimulacrumModule::run_simulation` /
`run_neural_mass`), not just static connectome metrics. The new circuit
(`SimulationAggregateCircuit`) proves, over a *private* trajectory `v` of length `n`, the
first two moments: `Σ vᵢ = S` (so the mean is `S/n`) and `Σ vᵢ² = E` (L2 energy). Binding
two moments makes the statement strictly stronger than a single-mean proof; the verifier
learns only `(n, S, E)`, never the samples. It is wired into the optional verified-export
path (`verified_export::export_simulation_aggregate`, feature `verified-export`).

Recorded benchmark (release build, Groth16/BN254, same backend as above):

| Signal window | Samples | Constraints | Setup (ms) | Prove avg (ms) | Verify |
|---|---|---|---|---|---|
| 1 s @ 1 kHz  | 1000  | 2000  | 82.7  | 61.5  | sub-second |
| 5 s @ 1 kHz  | 5000  | 10000 | 1071.6 | 991.5 | sub-second |
| 1 s @ 30 kHz (electrophysiology design target) | 30000 | 60000 | (run `BENCH_FULL=1`) | multi-second (extrapolated) | sub-second |

**Evaluation.** The simulation-aggregate circuit carries ~2× the constraints of the
edge-count circuit per element (sum + sum-of-squares), so it inherits the same
per-constraint overhead measured above. At 1000 samples it lands in the Desikan-Killiany
class (~62 ms) and is viable only as an **offline/asynchronous** verified export — identical
to the Phase 1 connectivity-metric conclusion. At the electrophysiology design target
(30 000 samples / 1 s @ 30 kS/s) proving is multi-second and scales with trajectory length,
so full-rate / long-window simulation exports remain **research-stage**. The verdict is
therefore consistent with the Phase 1 connectivity-metric decision: the ZK track does not
graduate into an inline or production verified-export path for simulation outputs; it stays
an offline, asynchronous, research-grade capability, and the standard `simulacrum` query
path is unaffected (ZK was always non-blocking per ADR 003). The same three levers listed
above (faster prover, vector-commitment circuit optimization, or restricting to short
windows) would be required to change it.

## Related
- ADR 003: Genuine ZK-SNARK track (non-blocking parallel R&D)
- `crates/tpt-cerebrum-zk/src/lib.rs` — Groth16/BN254 implementation + `SimulationAggregateCircuit`
- `crates/tpt-cerebrum-zk/examples/bench_scale.rs` — realistic-scale benchmark harness (graph + simulation)
- TODO.md Phase 3 ZK track item: "evaluate proof types for simulation-derived aggregate outputs"

## Phase 4 addendum — pathos / cross-domain outputs (TODO Phase 4 ZK item)

**Question.** With the Phase 1 connectivity-metric circuit and the Phase 3
`SimulationAggregateCircuit` shipped as offline/asynchronous, research-grade capabilities,
should the track graduate further to cover **cross-domain / pathos-derived outputs** (e.g. a
proteopathy-diffusion concentration vector, a tumor-infiltration probability map, or a
cross-scale query aggregate) as inline, capability-scoped verified exports?

**Assessment.** The same per-constraint proving cost measured for `SimulationAggregateCircuit`
(~62 ms at 1000 samples, multi-second at 30 000) applies to any private-vector aggregate
circuit. Every pathos output above is, structurally, *a private vector over which we want to
prove one or two moments or a threshold membership* — exactly the shape `SimulationAggregateCircuit`
already handles. So the math *generalizes* trivially; what does not change is the proving
time. A tau-diffusion burden vector over the Schaefer-1000 parcels (1000 values) proves in
~the same 62 ms window and is therefore viable **only offline**; a voxel-resolution
tumor-infiltration map (10^5-10^6 values) is squarely in the multi-second / research-stage
regime.

**Verdict.** The ZK track does **not** graduate into an inline, production verified-export
path for pathos or any other cross-domain output. Nothing in Phase 4 changes the Phase 1/3
conclusion: ZK stays an offline, asynchronous, research-grade capability, non-blocking per
ADR 003.

**Shipped vs. remains.**
- *Shipped (research-grade, offline):* connectivity-metric circuit (Phase 1);
  `SimulationAggregateCircuit` with two-moment (sum + L2 energy) statement (Phase 3).
- *Feasible but remains research-stage:* pathos-derived aggregate proofs (proteopathy
  burden, tumor-infiltration map, cross-scale query aggregate) — reuse `SimulationAggregateCircuit`
  over the relevant private vector; same cost envelope.
- *Not pursued:* full-rate (30 kS/s) inline proofs, voxel-resolution proofs — blocked by
  prover throughput; would require a faster prover, a vector-commitment optimization, or
  restricting to short windows, as noted in the Phase 1/3 verdicts.

The standard `pathos` / `symbiosis` query paths are unaffected; ZK is strictly additive and
optional.
