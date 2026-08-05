# tpt-cerebrum — Platform Review & Remediation Plan

**Scope:** Review of bugs, missing/TODO items, innovative additions, usability, automation, and adoption (examples/templates).
**Date:** 2026-08-05
**Method:** Static review of all implemented crates (`capability`, `audit`, `tsdb`, `connectome-store`, `core`, `api`, `stream`, domain modules) + TODO.md + deploy/frontend layout.

---

## 0. Headline finding — the workspace does not compile (blocks everything)

The whole integration layer references an API surface that the `capability`/`audit` crates never implemented.

- `crates/tpt-cerebrum-core/src/lib.rs:25-26` and `crates/tpt-cerebrum-api/src/lib.rs:32-33` import `CapabilityVerifier`, `ResourceClass`, `Scope`, `AuditOutcome`, `create_audit_event`, `query_fingerprint`, `AuditConfig`.
- Same imports appear in **every** domain crate: `nexus`, `chronos`, `cytos`, `praxis`, `simulacrum`, `pathos`, `symbiosis` (98 matches across the tree).
- The `capability`/`audit` crates actually expose the *older* API: `CapabilityService`, `CapabilityToken` (with `to_string`/`from_string`), `DataClass`, `Action`, `AuditLedger`, `AuditMiddleware`. **None** of `CapabilityVerifier`/`ResourceClass`/`Scope`/`from_base64`/`to_base64`/`effective_resource_class`/`verify_chain`/`AuditOutcome`/`AuditConfig` exist.
- `core` also calls `sqlx::migrate!("./migrations")` at `crates/tpt-cerebrum-core/src/lib.rs:93`, but **no `crates/tpt-cerebrum-core/migrations/` directory exists** → compile error.
- TODO.md marks large swaths of Phase 0 as `[x] done`; in reality the crates compile *individually* (capability/audit/tsdb/connectome-store are self-consistent) but the workspace **fails to link/build** as a whole. CI's `cargo build` is therefore not actually passing — verify this is not being masked.

**Decision required (recommendation A):** Reconcile toward the *intended* layered API the domain crates already assume. Implement the missing types in `capability`/`audit`:
- `capability`: `CapabilityVerifier` (thin wrapper over `CapabilityService` + verifying key), `ResourceClass` (rename/re-export of `DataClass`), `Scope { cohort, subject, dataset }`, `CapabilityToken::from_base64`/`to_base64`, `effective_resource_class()`, `effective_action()`.
- `audit`: `AuditOutcome` enum, `AuditConfig`, `create_audit_event(...)`, `query_fingerprint(...)`, `AuditLedger::verify_chain() -> Result<bool>` (async wrapper), `generate_compliance_report(...)` (async wrapper).
- Create `crates/tpt-cerebrum-core/migrations/` (at least an initial `subjects/sessions/cohorts/...` schema) or switch to an embedded-once migration so `sqlx::migrate!` resolves.

Alternative (B): rewrite `core`/`api`/domain crates to use the existing `CapabilityService`/`DataClass` API. More churn across 9 crates; not recommended.

---

## 1. Security bugs in the `capability` crate (critical before any real data)

**1.1 Tokens are forgeable — no signature is ever verified.**
- `CapabilityToken` has **no signature field**. `verify()` (`crates/tpt-cerebrum-capability/src/lib.rs:310`) only checks expiry, `revoked`, and `verify_caveat_chain`.
- `verify_caveat_chain` (`lib.rs:330-345`) is a **no-op**: it only `URL_SAFE_NO_PAD.decode`s the caveat to confirm it is valid base64. It does not recompute or compare any HMAC.
- The HMAC caveat is keyed with the **public verifying key** (`compute_caveat` uses `key.as_bytes()` of a `VerifyingKey`, `lib.rs:296-307`). The verifying key is, by design, distributed to all verifiers — so anyone can recompute a valid caveat. Combined with no signature, **anyone can mint valid tokens** for any subject/resource/action.
- Fix: add `signature: Vec<u8>` (Ed25519 over the canonical token payload minus `signature`), set it in `new_root`/`attenuate`, and verify it in `verify()` against the root `VerifyingKey`. Drop the public-key-HMAC caveat or replace it with an HMAC keyed by a *secret* only the issuer holds. Attenuation must re-sign (or carry the parent signature chain) — current attenuation produces a token whose only "binding" is the forgeable caveat.

**1.2 `attenuate` does not actually bind to the parent cryptographically.** `self.verify(...)` inside `attenuate` (`lib.rs:233`) calls the no-op caveat check, so a child can be detached/altered freely. Tie attenuation to a real signature chain.

**1.3 Revocation is non-functional / non-persistent.**
- `RevocationList` is `Arc<RwLock<HashMap<...>>>` in memory only (`lib.rs:436-469`). On process restart revocations are lost.
- The CLI `Revoke` (`lib.rs:611-617`) builds a *fresh* empty `RevocationList`, revokes into it, then drops it — **the revocation never persists anywhere**. Revocation via CLI does nothing.
- Fix: back `RevocationList` by the audit sled DB (or a dedicated sled tree) and have `CapabilityService::verify_token` load from a shared, persisted list. Document that short-TTL tokens are the primary revocation mechanism.

**1.4 Key/PEM round-trip is broken.** `RootKeyPair::from_pem` (`lib.rs:409-415`) uses standard `base64::decode`, but `verifying_key_b64` exports with `URL_SAFE_NO_PAD` (`lib.rs:428-430`). CLI issue/verify/revoke key files won't round-trip. Standardize on one encoding.

**1.5 `RootKeyPair::generate` (`lib.rs:401-406`)** declares `let mut csprng = OsRng;` then never uses it (uses `OsRng.gen()` directly) → dead-code/unused warning; with `clippy -D warnings` this fails CI.

---

## 2. Audit ledger correctness

**2.1 `append` is not concurrency-safe — can break the chain.** `crates/tpt-cerebrum-audit/src/lib.rs:218-259`: `latest_hash` is read under one lock, `latest_sequence` is incremented under a *separate* lock, then `insert`/`flush`. Two concurrent `append`s can (a) read the same `prev_hash`, (b) both claim the same `sequence` number. Result: duplicate sequence numbers and a broken hash chain. Fix: guard the entire critical section (read prev → bump seq → build → insert → update) under a single `Mutex`, or use an atomic sequence + a single append lock.

**2.2 Verification mismatch (part of compile fix).** `core`/`api` call `audit_ledger.verify_chain().await` and `generate_compliance_report(...).await`; the audit crate provides only synchronous `verify_integrity()` / `compliance_report(...)`. Provide the async wrappers.

**2.3 No raw neural values in ledger — good** (per spec §6). Keep that invariant; ensure `query_fingerprint` hashing is implemented and used (currently missing).

---

## 3. TSDB correctness & performance

**3.1 Time-based auto-flush destroys the write session (continuous ingest broken).** `write_samples_internal` (`crates/tpt-cerebrum-tsdb/src/lib.rs:353-358`): when `elapsed >= chunk_duration_ms` it `drop(buffer)` and `flush_chunk()` which `take()`s the buffer to `None`. The next `session.write()` then fails with `"No active write session"`. The existing test only writes *before* the threshold, so it passes; real continuous streaming fails after one chunk duration. Fix: after flushing, start a new `ChunkBuffer` (preserve `subject_id`/`session_id`) instead of leaving the buffer empty, or document that callers must `start_write` per chunk.

**3.2 Single global writer.** `start_write` (`lib.rs:297-314`) uses `Mutex<Option<ChunkBuffer>>` → only **one** write session across the entire DB. Concurrent multi-subject/multi-session ingest is impossible. Use a `HashMap<(subject,session), ChunkBuffer>` (or per-session buffer handles) keyed by session.

**3.3 Compression is misleading.** The enum advertises `Lz4`/`Zstd`/`Snap`, but `compress_channel_data` returns `CompressionType::None` for them (`lib.rs:539-542`) — no chunk-level compression is applied; chunks are serialized raw via postcard. `config.compression` is effectively unused. Either implement real chunk-level compression in the serialize path (e.g. compress the postcard blob) or remove the dead options. Note: `Delta`/`Gorilla`/`PhysioDelta` *are* applied per-channel correctly.

**3.4 Aggregate views are dead I/O.** `generate_aggregate_views` writes `.view` files (`lib.rs:601-630`) but `query_aggregate` (`lib.rs:794-821`) never reads them — it re-queries raw and re-aggregates in memory. Either serve dashboards from the on-disk views (the stated purpose) or delete the code.

**3.5 `register_channel` returns the wrong error variant** (`ChannelNotFound` on duplicate, `lib.rs:280`) — should be a "already exists"/conflict error.

---

## 4. TODO alignment / genuinely missing features

- **Phase 0 integration is not actually done** (see §0) — the `[x]` markers overstate completion. Recommend auditing TODO.md against a `cargo build` + `cargo test` green run; only then mark items done.
- **Phase 1 unchecked items are the real remaining work:** `tpt-cerebrum-stream` no_std edge parser (largely placeholder), `tsdb` schema/persistence of channel metadata + sessions, `volumetric` MinIO/S3 bucket layout, DTI tractography / fMRI functional connectivity, GPU spike-sorting, 3D tractography + electrophysiology frontend viewers, end-to-end integration test, **the two load tests** (the single highest-risk validation per the storage build-vs-buy note), security pen-test checklist, pilot onboarding runbook.
- **No examples/templates** anywhere in the repo (no `examples/`, no quickstart, no sample-dataset fixtures beyond a couple of unit tests). This is the biggest adoption gap.
- **No top-level README / getting-started** beyond ADRs; a new user cannot stand the system up from the docs.

---

## 5. Innovation / usability / automation suggestions

1. **One-command demo (`cerebrum demo`):** spin up an in-memory stack (capability issuer → synthetic EEG ingest → tsdb query → graph metric) so a reviewer sees value in < 1 minute without Postgres/MinIO/K8s.
2. **Examples & templates repo/content:** a minimal end-to-end example (issue token → upload sample NIfTI/EEG → query) as a runnable binary + a Docker Compose "quickstart" with seed data. This directly answers "how do we make adoption easier."
3. **Client SDK + OpenAPI:** generate an OpenAPI spec from the axum router and ship a TypeScript and Python client; the frontend and external integrators currently hard-code endpoints.
4. **Synthetic sample datasets committed** (small NIfTI, synthetic EEG/ECoG) + golden tests in CI — the TODO defers public-dataset golden tests, but synthetic fixtures can de-risk parsers now.
5. **Make the ZK track tangible:** expose an *optional* `/zk/prove` + `/zk/verify` endpoint and a notebook showing "prove graph metric without revealing connectome" — currently the ZK crate is isolated and invisible to users.
6. **CI hardening:** add a `cargo build --workspace` canary (today it cannot pass) and keep `no_std` target check for `stream`. Gate merges on it. Add a scheduled audit-integrity job and a tsdb load-test benchmark in CI (criterion) so the riskiest engine is continuously measured.
7. **Helm one-liner + HTTPie/Postman collection** for the API, and a hosted demo deployment, to lower the first-run barrier.
8. **Automation of token lifecycle:** a small admin web flow or `cerebrum token issue/verify/revoke` CLI that actually persists revocations (ties to §1.3).

---

## 6. Recommended execution order

1. **Reconcile the capability/audit API** (§0) so `cargo build --workspace` is green. *Unblocks all other work and CI.*
2. **Security fixes** (§1.1–1.3): sign tokens, real caveat binding, persisted revocation. Required before any subject data.
3. **Correctness fixes** (§2.1 audit race; §3.1/§3.2 tsdb flush + concurrent sessions).
4. **CI build + tsdb load test + connectome micro/macro correctness tests** (de-risk the two from-scratch engines per the build-vs-buy note).
5. **Adoption** (§5): examples, templates, quickstart README, client SDK, `cerebrum demo`.
6. **TSDB compression cleanup + aggregate-view decision** (§3.3/§3.4) — lower priority, mostly correctness-of-claims.

---

## 7. Open questions for the user

- **Q1 (API reconciliation):** Proceed with recommendation A (implement the intended `CapabilityVerifier`/`ResourceClass`/`Scope`/`AuditOutcome` API in `capability`/`audit`)? This is the recommended path since 9 crates already assume it.
- **Q2 (Revocation model):** Accept short-TTL as the primary revocation mechanism and make persisted revocation best-effort, or require hard revocation before Phase 1 real-data onboarding?
- **Q3 (Adoption priority):** Which adoption artifact matters most first — runnable examples/templates, a client SDK, or a hosted demo? (This plan assumes examples/templates + `cerebrum demo` first, per the request.)
- **Q4 (TSDB compression):** Should we implement real Lz4/Zstd chunk compression, or trim the misleading options for now?

## 8. Validation

- `cargo build --workspace` and `cargo test --workspace` pass.
- A token minted without the root key is rejected (negative test added to `capability` tests).
- Concurrent `audit.append` (e.g. 16 threads × N) keeps `verify_integrity()` passing.
- TSDB: a write session spanning > `chunk_duration_ms` with continuous samples succeeds and is queryable.
- `cerebrum demo` runs end-to-end on a clean checkout with no external services.
