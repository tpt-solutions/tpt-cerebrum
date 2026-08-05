# Threat Model & Self Pen-Test Checklist

**Phase:** Phase 1 — to be completed before any real subject data onboarding.
**Owner:** Platform security lead (currently the lead engineer, pending dedicated role).
**Review cadence:** Re-run the checklist on every Phase boundary and after any auth/audit change.

## 1. Assets

- Raw neural data: EEG/ECoG/Neuropixels waveforms, DTI/fMRI volumes, scRNA-seq, spatial
  transcriptomics (Phase 2+).
- The hash-chained audit ledger (its integrity *is* the compliance guarantee).
- The Ed25519 root signing key (capability tokens).

## 2. Trust boundaries

1. **Browser ⟷ API** — bearer capability token over HTTPS; middleware rejects missing/expired/
   forged tokens (`auth_middleware`).
2. **API ⟷ custom stores** — in-process; access is gated by `CerebrumCore` verify+audit calls.
3. **Edge device ⟷ host** — no_std parser; untrusted wire bytes; checksum + bounded buffers.
4. **Admin ⟷ token issuance** — the only path that mints tokens; currently the platform itself.

## 3. Threats (STRIDE-lite)

| Threat | Vector | Mitigation | Status |
|---|---|---|---|
| Spoofed researcher | Forged capability token | Ed25519 signature + caveat chain; verified on every request | Implemented |
| Replay | Captured token | Short TTL (default 1h, issued 8h) + nonce revocation list | Implemented |
| Privilege escalation | Attenuated token exceeds parent | `Action::implies` + scope-subset checks in `attenuate` | Implemented |
| Tampered audit log | Edit a past row | Hash chain `row_hash = H(prev ‖ payload)`; `verify_chain` | Implemented |
| Exfiltration via query | Over-broad query | Per-data-class + per-subject/cohort scope enforced pre-query | Implemented |
| Edge buffer overflow | Malformed stream packet | `heapless` bounded `RingBuffer`, checksum validation | Implemented |
| Key compromise | Root key leak | Key behind a trait; prod swaps to KMS/HSM | Planned |

## 4. Self pen-test checklist (run before onboarding real data)

- [ ] `cargo test -p tpt-cerebrum-capability` passes, including `test_forged_signature_rejected`
      and `test_expired` / `test_revocation`.
- [ ] Send a request with **no** `Authorization` header → expect `401` and a `denied` audit row.
- [ ] Send a request with a **tampered** (base64-corrupted) token → expect `401`.
- [ ] Send a request with an **expired** token → expect `401`.
- [ ] Issue a token scoped to `eeg_raw`/read, then call `/connectome/metrics` (different class)
      → expect `401`/denied.
- [ ] Issue a read token, attenuate to `write` → expect attenuation rejected (action not implied).
- [ ] Corrupt one byte in a persisted audit chunk, run `/audit/integrity` → expect `valid:false`
      (and a `500` so monitoring alerts).
- [ ] Query a subject the token's scope does not cover → expect denied.
- [ ] Confirm the audit ledger contains **no** raw signal values (grep the serialized rows).
- [ ] Run `cargo test -p tpt-cerebrum-e2e` to confirm both data planes round-trip end-to-end.
- [ ] Run the scheduled audit-integrity job manually and confirm it exits non-zero on breakage.

## 5. Out of scope for this review

- Full third-party penetration test (engage a vendor before PHI/real-subject go-live).
- Federated-ledger reconciliation (Phase 4).
- WebGPU threat surface of the browser viewers (treated as untrusted rendering only).
