# tpt-cerebrum — Roadmap Suggestions (not scheduled)

This document captures **future suggestions** that are *not* on the committed
roadmap in `TODO.md`. They are documented so they are not lost, but none are
scheduled, scoped, or resourced. They are candidates for a later planning pass,
not commitments.

## API & developer experience

- **OpenAPI / generated client SDKs.** The `tpt-cerebrum-api` router is described
  with the router's route definitions but does not yet emit an OpenAPI document. Adding
  `utoipa` (or a hand-written `openapi.json`) would let us generate typed
  TypeScript/Python clients and a Swagger UI, replacing the hand-written curl
  examples in the README.
- **Structured data export.** Add first-class exporters for BIDS, CSV, and
  Parquet so researchers can pull connectome matrices, time-series windows, and
  expression tables into standard tools. Currently data leaves only via JSON API
  responses.

## Long-running work

- **Async job queue.** Ingestion / tractography / Scanpy / simulation jobs are
  effectively synchronous-or-fire-and-forget today. A durable job queue (e.g.
  backed by `tpt-workflow`, which already orchestrates the Scanpy pipeline)
  would give status, cancellation, and retry for heavy operations and unlock
  proper progress reporting in the UI.

## Data & model governance

- **Model / pipeline versioning metadata.** Record the exact code/container
  version, parameters, and input hashes for every tractography / simulation /
  pipeline run, so derived data is reproducible and attributable.
- **RBAC role hierarchy.** The capability system today issues flat
  subject/resource-class/action/scope tokens. A role hierarchy (researcher,
  PI, IRB, admin) mapping to attenuated token templates would make onboarding and
  audit review ergonomic without changing the token crypto.

## Observability & operations

- **Real `/metrics` pipeline.** The deployment wires Prometheus scrape config and
  an `audit-integrity` poller, but the API does not yet export application
  metrics (request latency, ingest throughput, chain-length). Instrument the
  router and stores with `metrics`/`prometheus` and expose `/metrics`.
- **`/zk/prove` + `/zk/verify` API exposure.** The `tpt-cerebrum-zk` track has a
  genuine Groth16/BN254 circuit for connectivity and simulation-aggregate
  statements. Exposing it behind API endpoints (feature-gated, offline) would let
  clients request verified exports. Per ADR 008 the track remains research-stage
  / offline and is *not* on the inline query path.
- **Persisted capability-token revocation.** Revocation currently lives in an
  in-memory list (`RevocationList`) inside each `CapabilityVerifier`. For a
  multi-replica deployment this should be persisted (e.g. in the audit/relational
  store) so revocation survives restarts and is consistent across replicas.

## Notes

These are intentionally *not* on the Phase 0–4 checklist. They should each get
their own ADR and scoping pass before being committed to a phase.
