# Real Subject-Data Onboarding Runbook

**Phase:** Phase 4 — production real-subject onboarding (informed by the Phase 1
public-dataset pilot runbook `researcher-onboarding.md`).
**Goal:** bring consented real-subject data into `tpt-cerebrum` with the full
capability + audit + de-identification controls in place, and a reversible path.

## 1. Gating prerequisites (must all be green first)

- IRB package (`docs/compliance/irb-capability-audit.md`) **approved for each real data class**
  (`structural_mri`, `functional_mri`, `dti_tractography`, `eeg_raw`, `ecog_raw`,
  `neuropixels_raw`, plus Phase 2/3/4 classes `scrna_seq`, `spatial_transcriptomics`,
  `simulation_output`, `behavioral_tracking`, `psychometric`).
- Threat-model self pen-test (`docs/security/threat-model.md`) completed and green.
- Root signing key moved from the dev keyfile to **KMS/HSM** (the `SigningKey` trait seam in
  `tpt-cerebrum-capability` already abstracts this).
- Defacing pipeline (`tpt-cerebrum-dicom::deface`) wired into the structural-MRI ingestion
  path so faces are stripped **before** any volume reaches the store (preserves cortical
  surface; re-identification risk removed at the edge).

## 2. Ingest a real subject

1. **De-identify at the edge**: run `deface::deface_nifti_file(input, output, &config)` on
   every structural MRI before it enters `tpt-cerebrum-volumetric`. Confirm
   `DefaceReport::voxels_defaced > 0` and `voxels_defaced < voxels_total`.
2. **Quarantine on failure**: the existing `dicom::ingest` validation path moves malformed
   files to a quarantine area and never reaches the store.
3. **Register subject + cohort** in `tpt-cerebrum-core` (`/subjects`, `/cohorts/:id/members`).
4. **Register data classes** with `requires_irb = true` and `retention_days` set.
5. **Issue capability tokens** scoped to subject/cohort/data-class/action (admin CLI or
   frontend). For graph-traversal-scoped access (e.g. "read a tau-diffusion node but not the
   raw imaging"), attenuate to a `node_scope` and the API enforces it in
   `CerebrumCore::assert_connectome_node_scope`.

## 3. Query-time controls (automatic)

- Every query passes through `verify_and_audit` → capability check + hash-chained audit write
  in one choke point. No endpoint writes audit separately.
- `node_scope` is enforced on `query_neighbors`, `query_k_hop`, `extract_subgraph`,
  `cross_scale_query`.
- The ZK verified-export path (if used) is **offline/optional** and never blocks the
  standard query path.

## 4. Success criteria

- Real subject data is queryable only by token holders whose scope matches the data class,
  cohort, and (where applicable) node set.
- Every access produces an attributable, hash-chained audit row; `/audit/integrity` is
  `valid: true`.
- Structural MRIs are defaced; raw facial voxels are absent from the store.
- A compliance report for any subject/cohort is producible on demand.

## 5. Rollback / incident

1. **Revoke token by nonce** → rejected on next `verify`.
2. **Rotate root key** if compromised → all prior tokens invalid; re-issue.
3. **Data deletion**: for a subject withdraw, remove cohort membership and run the dev
   backup/restore + MinIO object deletion per retention policy; export the compliance report
   first.
4. **Audit freeze**: export the ledger *before* destructive actions; reconciliation still
   passes (`consistent: true`) after deletion since removed data is not an audit event.

## 6. Differences from the public-dataset pilot

The Phase 1 pilot validated the *operational* flow (issuance → verify → query → audit) with
no real-subject risk. Real-subject onboarding adds: IRB gating per data class, KMS/HSM root
key, edge defacing, and node-scoped attenuation. The mechanics are otherwise identical, so
the pilot runbook's rollback steps apply unchanged.
