//! Federated audit-ledger reconciliation.
//!
//! Reference implementation for the Phase 4 "federation core" prep. A partner site
//! keeps a local `AuditLedger` and periodically reconciles it against the central
//! ledger. [`FederatedAuditReconciler::reconcile`] performs a pure diff: every local
//! event (`event_id`/`row_hash`) must appear in the central ledger, and the central
//! ledger must still pass [`AuditLedger::verify_integrity`].
//!
//! The `reconcile_events` sled-free variant operates on plain `&[AuditEvent]` vectors
//! so the same logic is unit-testable without any on-disk ledger.

pub mod weight;

use std::collections::HashMap;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tpt_cerebrum_audit::{AuditEvent, AuditLedger};

/// Outcome of a reconciliation between a local and a central audit ledger.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReconciliationReport {
    /// True iff every local event is present (and un-tampered) in central AND the
    /// central ledger itself verifies its hash chain.
    pub consistent: bool,
    pub local_event_count: usize,
    pub central_event_count: usize,
    /// Event ids present in the local ledger but missing from the central ledger.
    pub missing_in_central: Vec<String>,
    /// (sequence, local_row_hash, central_row_hash) for events with the same id but a
    /// divergent hash — i.e. present but tampered/divergent.
    pub divergent_hashes: Vec<(u64, String, String)>,
    /// Row hash of the latest local event (`None` if the local ledger is empty).
    pub local_tip: Option<String>,
    /// Row hash of the latest central event (`None` if the central ledger is empty).
    pub central_tip: Option<String>,
}

/// Reconciler between a partner-site (local) ledger and the central ledger.
pub struct FederatedAuditReconciler;

impl FederatedAuditReconciler {
    /// Reconcile two on-disk audit ledgers. The central ledger must additionally pass
    /// [`AuditLedger::verify_integrity`]; if it does not, `consistent` is forced false.
    pub fn reconcile(local: &AuditLedger, central: &AuditLedger) -> Result<ReconciliationReport> {
        let local_events = local.range(1, local.count() as u64 + 1).unwrap_or_default();
        let central_events = central.range(1, central.count() as u64 + 1).unwrap_or_default();

        let mut report = Self::reconcile_events(&local_events, &central_events);

        // Central ledger itself must be internally consistent.
        if central.verify_integrity().is_err() {
            report.consistent = false;
        }

        Ok(report)
    }

    /// Sled-free reconciliation over plain event vectors (the same logic used by
    /// [`FederatedAuditReconciler::reconcile`], exercised directly in unit tests and
    /// by the API route which parses JSONL exports into `AuditEvent`s).
    pub fn reconcile_events(local: &[AuditEvent], central: &[AuditEvent]) -> ReconciliationReport {
        let local_event_count = local.len();
        let central_event_count = central.len();

        let central_by_id: HashMap<&str, &AuditEvent> =
            central.iter().map(|e| (e.event_id.as_str(), e)).collect();

        let mut missing_in_central = Vec::new();
        let mut divergent_hashes = Vec::new();
        for e in local {
            match central_by_id.get(e.event_id.as_str()) {
                None => missing_in_central.push(e.event_id.clone()),
                Some(c) => {
                    if c.row_hash != e.row_hash {
                        divergent_hashes.push((e.sequence, e.row_hash.clone(), c.row_hash.clone()));
                    }
                }
            }
        }

        let consistent = missing_in_central.is_empty() && divergent_hashes.is_empty();

        let local_tip = local.iter().max_by_key(|e| e.sequence).map(|e| e.row_hash.clone());
        let central_tip = central.iter().max_by_key(|e| e.sequence).map(|e| e.row_hash.clone());

        ReconciliationReport {
            consistent,
            local_event_count,
            central_event_count,
            missing_in_central,
            divergent_hashes,
            local_tip,
            central_tip,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use tpt_cerebrum_audit::AuditOutcome;

    /// Build `n` audit events forming a valid hash chain (each event's `prev_row_hash`
    /// is the previous event's `row_hash`). The same `Vec` is imported into both ledgers
    /// so they are byte-identical (the real federation semantic: a partner site mirrors
    /// central's events, preserving their identity).
    fn make_events(n: usize) -> Vec<AuditEvent> {
        let mut events = Vec::with_capacity(n);
        let mut prev: Option<String> = None;
        for i in 0..n {
            let e = AuditEvent::new(
                format!("actor_{i}"),
                "eeg_raw".to_string(),
                "read".to_string(),
                Some("subject_1".to_string()),
                Some("cohort_1".to_string()),
                None,
                "success".to_string(),
                prev.clone(),
                (i + 1) as u64,
            );
            prev = Some(e.row_hash.clone());
            events.push(e);
        }
        events
    }

    #[test]
    fn reconcile_identical_ledgers_is_consistent() {
        let dir_l = tempdir().unwrap();
        let dir_c = tempdir().unwrap();
        let local = AuditLedger::open(dir_l.path()).unwrap();
        let central = AuditLedger::open(dir_c.path()).unwrap();

        // Both ledgers receive the exact same set of events (mirrored, identity preserved).
        let events = make_events(3);
        for e in &events {
            central.import_event(e).unwrap();
            local.import_event(e).unwrap();
        }

        let report = FederatedAuditReconciler::reconcile(&local, &central).unwrap();
        assert!(report.consistent);
        assert_eq!(report.local_event_count, 3);
        assert_eq!(report.central_event_count, 3);
        assert!(report.missing_in_central.is_empty());
        assert!(report.divergent_hashes.is_empty());
    }

    #[test]
    fn reconcile_tampered_local_is_inconsistent() {
        let dir_l = tempdir().unwrap();
        let dir_c = tempdir().unwrap();
        let local = AuditLedger::open(dir_l.path()).unwrap();
        let central = AuditLedger::open(dir_c.path()).unwrap();

        // Central has 3 events; local has those 3 *plus* an extra event that was never
        // recorded centrally.
        let events = make_events(3);
        for e in &events {
            central.import_event(e).unwrap();
            local.import_event(e).unwrap();
        }
        local
            .import_event(&AuditEvent::new(
                "actor_x".to_string(),
                "eeg_raw".to_string(),
                "read".to_string(),
                None,
                None,
                None,
                "success".to_string(),
                None,
                4,
            ))
            .unwrap();

        let report = FederatedAuditReconciler::reconcile(&local, &central).unwrap();
        assert!(!report.consistent);
        assert!(!report.missing_in_central.is_empty());
        assert_eq!(report.missing_in_central.len(), 1);
    }

    #[test]
    fn reconcile_pure_vectors_divergent_hash() {
        let a = AuditEvent::new(
            "actor".to_string(),
            "eeg_raw".to_string(),
            "read".to_string(),
            None,
            None,
            None,
            "success".to_string(),
            None,
            1,
        );
        let mut b = a.clone();
        // Diverge the central copy's hash + outcome to simulate tampering.
        b.row_hash = "deadbeef".to_string();
        b.outcome = "tampered".to_string();

        let report = FederatedAuditReconciler::reconcile_events(
            std::slice::from_ref(&a),
            std::slice::from_ref(&b),
        );
        assert!(!report.consistent);
        assert_eq!(report.divergent_hashes.len(), 1);
        assert_eq!(report.divergent_hashes[0].0, 1);
        assert_eq!(report.divergent_hashes[0].1, a.row_hash);
        assert_eq!(report.divergent_hashes[0].2, b.row_hash);
    }

    #[test]
    fn reconcile_pure_vectors_consistent() {
        let e = AuditEvent::new(
            "actor".to_string(),
            "eeg_raw".to_string(),
            "read".to_string(),
            None,
            None,
            None,
            AuditOutcome::Success.as_str().to_string(),
            None,
            1,
        );
        let ev = e.clone();
        let report = FederatedAuditReconciler::reconcile_events(&[ev], &[e]);
        assert!(report.consistent);
        assert_eq!(report.local_event_count, 1);
        assert_eq!(report.central_event_count, 1);
    }
}
