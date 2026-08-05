# IRB Documentation Package — Capability & Audit Mechanism

**Status:** Non-code deliverable required before any real patient/subject data flows.
**Phase:** Phase 1 (public/open-consent datasets may be used for platform validation without this).
**Scope:** Describes how `tpt-cerebrum` satisfies the data-use-agreement / IRB requirements of
spec §6 using the custom capability-token cryptosystem and the hash-chained audit ledger.

## 1. Mechanism summary

| Requirement | Mechanism | Implementation |
|---|---|---|
| Authenticated researcher access | Ed25519-signed, short-TTL capability tokens (`tpt-cerebrum-capability`) | `CapabilityToken`, `CapabilityVerifier::verify` |
| Least-privilege, per-data-class scoping | Data-class taxonomy + action rank + cohort/subject/dataset scope | `DataClass`, `Action::implies`, `Scope` |
| Non-repudiable access log | Append-only hash-chained audit ledger (`tpt-cerebrum-audit`) | `AuditLedger`, `row_hash = H(prev ‖ payload)` |
| Single choke-point logging | Audit write happens inside the capability-verification middleware | `tpt-cerebrum-api` `auth_middleware` |
| Revocation | Nonce-based revocation list with short TTL + no-revocation fallback | `RevocationList` |
| Compliance reporting | Queryable, IRB-ready report generator | `AuditLedger::generate_compliance_report` |

## 2. What is NOT logged

Per spec §6 and the audit ADR, **raw neural signal values are never written to the ledger.**
The ledger records: actor, resource/data-class, action, subject/cohort scope, timestamp, a
query fingerprint (not the query results), and outcome. This minimizes the audit trail's own
sensitivity while remaining sufficient for IRB review.

## 3. Data-class taxonomy (extensible)

Phase 1: `structural_mri`, `functional_mri`, `dti_tractography`, `eeg_raw`, `ecog_raw`,
`neuropixels_raw`.
Phase 2+: `scrna_seq`, `spatial_transcriptomics`, `simulation_output`, `behavioral_tracking`,
`psychometric`, `proteopathy_diffusion`, `tumor_infiltration`, `bci_decoding`,
`neuromodulation`, plus `Custom(String)`.

## 4. Researcher onboarding / token issuance

Tokens are issued by an admin (the platform, acting under IRB authorization) via the
`/auth/issue` endpoint or the `cerebrum-capability` CLI. The frontend "admin-issued token
flow" (Login page) requests a token scoped to the researcher (subject), a single data class,
and a single action with an 8-hour TTL. SSO/OAuth is deferred (see spec).

## 5. Reviewer instructions

1. Confirm the audit ledger integrity job (`/audit/integrity`, also run by the scheduled
   cron) returns `valid: true`.
2. Run `generate_compliance_report` scoped to the subject/cohort and date range of interest.
3. Verify every `access`/`query`/`export` outcome is attributable to a token whose scope
   matches the requested resource class and action.
4. Confirm no `denied` outcome lacks a corresponding legitimate grant.

## 6. Residual risks (tracked, not blocking)

- TTL + revocation-list design means a leaked token is valid until expiry unless actively
  revoked; the 8h TTL bounds blast radius. A KMS/HSM-backed root key is the planned prod swap
  (see `CapabilityVerifier` trait boundary).
- The audit ledger is authoritative only if the verification middleware is the sole data-plane
  entry point; any future direct store access MUST re-enter through the middleware.
