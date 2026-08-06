# Phase 4 preparation (no hardware) — plan

## Goal
Prepare the Phase 4 surface that does **not** require GPUs, real imaging, real
behavioral/clinical datasets, or a partner site. We build the *software scaffolding*
(traits / interfaces + reference CPU implementations + synthetic-data integration
tests) so that, when hardware and real data arrive, they drop in via the same seams.
Everything below runs in CI with only in-memory / temp-dir stores (no Postgres, no
external services, no CUDA).

Scope chosen: **"Consolidation + federation core"** — i.e. cross-scale MSCG
consolidation + the tau-diffusion (proteopathy) reference model + its end-to-end
cross-scale query test (the spec §3 worked example), federated audit-ledger
reconciliation, and a mockable `tpt-soma` interop client. Pathology/BCI/
neuromodulation *math* is explicitly deferred to a later slice.

## Workstream 1 — Cross-scale MSCG consolidation + tau-diffusion model
Location: new module `tpt-cerebrum-core::cross_scale` (operates on the existing
`ConnectomeStore`; no new crate, queryable through the existing API).

Add to `crates/tpt-cerebrum-core/src/cross_scale.rs`:
- `pub struct UnifiedMscg { node_ids: Vec<String>, node_types: HashMap<String, NodeType>, structural_adj: CsMat<f64> }`
  - `pub fn build(store: &ConnectomeStore) -> Result<UnifiedMscg>` — extract the
    structural-tract adjacency among all nodes (weights from `EdgeAttributes::weight`).
- `pub struct TauDiffusionModel { adjacency: CsMat<f64>, node_ids: Vec<String>, beta: f64 }`
  - `pub fn from_mscg(mscg: &UnifiedMscg, beta: f64) -> Self` — degree-normalized
    adjacency `A_norm` (row-stochastic).
  - `pub fn simulate(&self, seed: &[String], steps: usize) -> HashMap<String, f64>` —
    susceptibility-weighted network diffusion `x' = (1-beta)*x + beta*A_norm*x`,
    returns per-node pathology load.
  - `pub fn affected_regions(loads: &HashMap<String, f64>, threshold: f64) -> Vec<String>`.
- `pub fn apply_tau_loads(store: &ConnectomeStore, loads: &HashMap<String, f64>) -> Result<()>`
  — write each load into the node's `attributes.custom["tau_load"]` via `update_node`
  so it is queryable through the existing node API.
- `pub fn cross_scale_join(store: &ConnectomeStore, region_id: &str, target: NodeType, k: usize) -> Vec<ConnectomeNode>`
  — **true** cross-scale join: return `target`-type nodes within k-hop of `region_id`
  (not the current same-hemisphere stub).

Wire `CerebrumCore::cross_scale_query` (in `core`) to call `cross_scale_join` instead
of the hemisphere stub, so the consolidation is live.

Test (`core` unit test, synthetic connectome — no pg):
`test_tau_diffusion_cross_scale` — build an in-memory `ConnectomeStore` with a small
lattice of `Region` nodes joined by `StructuralTract` edges plus a couple of `Cell`
nodes attached to one region via `Synapse` edges; seed tau at one region; run
`simulate` for N steps; assert (a) load propagates to structural neighbors,
(b) `apply_tau_loads` lands in node attributes, (c) `cross_scale_join` from an
affected region returns the attached micro `Cell` node. This is the spec §3
tau-diffusion worked example and the Phase 4 "end-to-end MSCG cross-scale query test".

## Workstream 2 — Federated audit-ledger reconciliation
New crate `crates/tpt-cerebrum-federation` (deps: `tpt-cerebrum-audit`, anyhow,
serde, thiserror, tracing).

- `pub struct ReconciliationReport { pub consistent: bool, pub local_event_count: usize,
  pub central_event_count: usize, pub missing_in_central: Vec<String>,
  pub divergent_hashes: Vec<(u64, String, String)>, pub local_tip: Option<String>,
  pub central_tip: Option<String> }`
- `pub struct FederatedAuditReconciler;`
  - `pub fn reconcile(local: &AuditLedger, central: &AuditLedger) -> Result<ReconciliationReport>`
    — pure diff: every local `event_id`/`row_hash` must appear in central; central must
    pass `verify_integrity()`.
  - `pub fn reconcile_events(local: &[AuditEvent], central: &[AuditEvent]) -> ReconciliationReport`
    — sled-free variant for direct unit testing.
- Tests: build two `AuditLedger`s in temp dirs, append identical events -> `consistent`
  true; append an extra/tampered event to the local ledger -> `missing_in_central`
  non-empty and `consistent` false. Pure `reconcile_events` unit test with vectors.

## Workstream 3 — `tpt-soma` interop client surface
New crate `crates/tpt-cerebrum-soma` (deps: `tpt-cerebrum-capability`, anyhow,
serde, serde_json, thiserror, tracing; `reqwest` + `tokio` behind `feature = "http"`).

- Typed mirror of the domain boundary: `SomaRequest` / `SomaResponse` (subject, session,
  cross-scale query, simulation passthrough), and `SomaScope`.
- `pub trait SomaClient { async fn query(&self, cap: &CapabilityToken, req: SomaRequest) -> Result<SomaResponse>; }`
- `pub struct MockSomaClient { ... }` (default, no server) returning canned/echoed
  responses — makes the boundary testable now.
- `#[cfg(feature = "http")] pub struct HttpSomaClient { base_url, client }` implementing
  `SomaClient` against a real soma (deferred; feature off by default).
- `pub fn translate_capability(token: &CapabilityToken) -> SomaScope` — the
  capability cross-recognition boundary (maps our resource_class/action/`node_scope`
  to soma's expected scope; an attenuated node-scoped token yields a restricted scope).
- Tests: `MockSomaClient` returns the expected response; `translate_capability` maps an
  attenuated (node-scoped) token to a narrowed `SomaScope`.

## Workstream 4 — API wiring (prep)
In `crates/tpt-cerebrum-api`:
- Add `tpt-cerebrum-federation` + `tpt-cerebrum-soma` to Cargo deps.
- `AppState` gains `soma_client: Arc<dyn SomaClient>` (default `MockSomaClient`).
- `POST /federation/reconcile` — accepts two ledger JSONL exports (local + central),
  parses via `AuditLedger` and returns `ReconciliationReport`.
- `POST /soma/query` — accepts `SomaRequest` + bearer capability token, calls
  `translate_capability` then `soma_client.query`, returns `SomaResponse`.
- Add `federation` and `soma` request/response types.

## What remains genuinely blocked (explicitly NOT in this plan)
- Fitting/validating the tau / pathology / BCI / neuromodulation models against real
  subjects (needs real imaging, electrophysiology, clinical labels).
- CUDA GPU offload onto `tpt-gpu` (seam already documented via `gpu_accelerated`).
- Real `tpt-soma` server + partner-site federation pilot (we ship the mock + trait now).
- Cryptographic defacing (needs volumetric voxel R/W) and the broader `pathos`/
  `symbiosis` *math* suites — deferred to the next slice per the chosen scope.

## Tests (all hardware-free, CI-runnable)
- `core`: `test_tau_diffusion_cross_scale` (+ wire `cross_scale_query` to the real join).
- `tpt-cerebrum-federation`: reconcile consistent / inconsistent / pure-vector.
- `tpt-cerebrum-soma`: mock client + capability translation.
- `api`: route handlers compile and are exercised via the mock client.

## Files
Create: `crates/tpt-cerebrum-core/src/cross_scale.rs`, `crates/tpt-cerebrum-federation/`
(crate: `Cargo.toml`, `src/lib.rs`), `crates/tpt-cerebrum-soma/` (crate: `Cargo.toml`,
`src/lib.rs`).
Modify: `Cargo.toml` (workspace members), `crates/tpt-cerebrum-core/src/lib.rs`
(declare `pub mod cross_scale;`, reroute `cross_scale_query`), `crates/tpt-cerebrum-api/Cargo.toml`
+ `src/lib.rs` (deps, `AppState`, two routes, request/response types), `TODO.md`
(check off the three prep items, add a "fourth pass" status note).
