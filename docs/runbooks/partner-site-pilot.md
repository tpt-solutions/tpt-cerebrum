# Partner-Site Federation Pilot Runbook

**Phase:** Phase 4 — federated neuro-learning (single friendly partner site).
**Goal:** run the documented federated pilot as a *manually-orchestrated* single-site
deployment of the existing Helm chart, with encrypted, capability-scoped model-weight returns
and audit-ledger reconciliation. This is explicitly **not** a general federation framework
(see Descoping table — that is a multi-year systems project and is out of scope).

## 1. Prerequisites

- Central site stack deployed and validated (see `on-prem-deployment.md`).
- Partner site provisioned with the *same* Helm chart (partner values + secrets).
- IRB / data-use agreements signed for both sites covering the shared task.
- `tpt-soma` interop, if used, is the mock client only for this pilot (real `tpt-soma` server
  is not yet available — see Phase 4 prep status note).

## 2. Federation secrets (out-of-band)

1. Generate a pre-shared federation key at central:
   `FederatedKey::from_secret(<high-entropy KMS output>)` and distribute to the partner
   out-of-band (never committed; not in `values-secrets.yaml`).
2. Exchange the capability **verifying** key (or a delegated federation issuer) so each site
   can verify the other's tokens. A partner token attenuated to a node-scoped subject yields
   a narrowed `SomaScope` via `translate_capability`.

## 3. Training + encrypted weight return

Per round, on the partner site:

1. Train locally on partner data (e.g. a `simulacrum` model or a decoding weight matrix).
2. Serialize the weight vector and seal it:
   `federation::weight::seal_weights(key, scope, &weights, model_id, round, site, signing_key)`.
   - `scope` = the capability scope the partner is authorized under (`resource_class`,
     `cohort`, `dataset`).
   - The envelope is encrypted (BLAKE3 keystream), MAC'd, and Ed25519-signed binding MAC +
     scope.
3. POST the envelope to central's `/federation/weights` (capability-scoped endpoint).

Central, on receipt:

1. `open_weights(envelope, key, verifying_key, expected_scope)` — rejects if the signature,
   MAC, or **scope** does not match the capability the partner is delegated. A compromised
   site cannot push weights outside its scope.
2. Aggregate into the global model; return the next round's weights (sealed the same way).

## 4. Audit-ledger reconciliation

Run `FederatedAuditReconciler::reconcile(local_ledger, central_ledger)` (or the API route
`POST /federation/reconcile` with two JSONL exports). Expect `consistent: true`: every local
event present + un-tampered in central, and central itself verifies its hash chain. A
divergent hash or a missing-in-central event fails the pilot gate.

## 5. Success criteria / exit

- One full training round completes with an encrypted, scope-checked weight exchange.
- Ledgers reconcile `consistent: true` both ways.
- No raw neural signal values cross site boundaries (only model weights + audit metadata).

## 6. Rollback / abort

- Revoke the partner's capability token (by nonce) → all its future weight envelopes fail
  `open_weights` scope/signature checks.
- Rotate the `FederatedKey` → outstanding sealed envelopes become undecryptable.
- Freeze and export both sites' compliance reports before any destructive action.
