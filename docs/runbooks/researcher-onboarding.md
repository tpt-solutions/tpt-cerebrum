# Pilot Researcher Onboarding Runbook & Rollback Plan

**Phase:** Phase 1 — public-dataset pilot first, then real-subject onboarding.
**Goal:** Get a researcher from "requested access" to "querying data through the platform"
with a documented, reversible path.

## 1. Prerequisites

- IRB package (`docs/compliance/irb-capability-audit.md`) approved for the target data class.
- Threat-model self pen-test (`docs/security/threat-model.md`) completed and green.
- Stack deployed via Helm on the pilot cluster (`docs/deployment/helm-kind-validation.md`).
- Root signing key provisioned (dev keyfile now; KMS/HSM before real subjects).

## 2. Onboarding steps

1. **Register the researcher** as a subject/actor in `tpt-cerebrum-core` (cohort membership
   via `/cohorts/:id/members`).
2. **Register the data class** if not already present: `/data-classes` `POST`
   (`register_data_class`) with `requires_irb` and `retention_days`.
3. **Issue a capability token** scoped to the researcher + data class + action:
   - CLI: `cerebrum-capability issue --subject <researcher> --resource <data_class> \
     --action read --cohort <cohort> --ttl 28800 --key_file <root.pem>`
   - Or the frontend admin-issued token flow (Login page).
4. **Verify the token** with `/auth/verify` — must return `valid: true`.
5. **Smoke test**: as the researcher, call a scoped endpoint (e.g. `/connectome/metrics/:id`)
   and confirm a `200` plus a corresponding `success` audit row.
6. **Confirm audit visibility**: run `/audit/report` scoped to the researcher and confirm the
   access appears.

## 3. Success criteria

- Researcher can authenticate and query only their granted data class/cohort.
- Every access produces an attributable, hash-chained audit row.
- No access outside scope is possible (verified by the pen-test checklist).

## 4. Rollback plan

If a researcher must be de-provisioned, or a token is suspected leaked:

1. **Revoke the token** by nonce: `cerebrum-capability revoke --token_id <id> --key_file <root.pem>`.
   The revocation list is checked on every `verify`, so the token is rejected immediately.
2. **Rotate the researcher's cohort membership** via `/cohorts/:id/members` removal (member
   removal endpoint) to drop future grants.
3. **If root-key doubt**: rotate the root signing key. All previously issued tokens become
   invalid (they verify against the old verifying key); re-issue to remaining researchers.
4. **Audit freeze**: export the compliance report for the affected researcher/cohort *before*
   any destructive action, for IRB record.
5. **Verify**: re-run `/auth/verify` with the revoked token → expect `valid: false`; confirm
   `/audit/integrity` still returns `valid: true` (revocation does not break the chain).

## 5. Pilot risk notes

- Public-dataset pilot carries no real-subject risk; use it to validate the *operational* flow
  (issuance → verify → query → audit) before repeating with consented data.
- TTL is 8h by default; researchers re-authenticate daily. A leaked token's blast radius is
  bounded by TTL + active revocation.
