//! tpt-cerebrum-audit: Append-only hash-chained audit ledger
//!
//! Implements an immutable audit log with hash-chaining for tamper detection.
//! Each entry: row_hash = H(prev_row_hash || event_payload)
//! Single choke-point write path through capability-verification middleware.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use parking_lot::{Mutex, RwLock};
use redb::{Database, ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use time::OffsetDateTime;
use tracing::{debug, info};
use uuid::Uuid;

/// One JSON-encoded event per sequence number. `u64` keys sort numerically,
/// so range and full scans return events in sequence order.
const EVENTS: TableDefinition<u64, &[u8]> = TableDefinition::new("events");

/// File name of the ledger database inside the configured storage directory.
const LEDGER_FILE: &str = "ledger.redb";

/// Errors for audit operations
#[derive(Error, Debug)]
pub enum AuditError {
    #[error("Database error: {0}")]
    Database(#[from] redb::Error),
    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("Chain integrity violation at index {index}: expected {expected}, got {actual}")]
    ChainIntegrity { index: u64, expected: String, actual: String },
    #[error("Entry not found: {0}")]
    NotFound(String),
    #[error("Invalid entry format: {0}")]
    InvalidFormat(String),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

/// Audit event schema
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    /// Unique event identifier
    pub event_id: String,
    /// Actor (researcher/service identity)
    pub actor: String,
    /// Resource/data class accessed
    pub resource_class: String,
    /// Action performed
    pub action: String,
    /// Subject/cohort scope
    pub subject_scope: Option<String>,
    /// Cohort scope
    pub cohort_scope: Option<String>,
    /// Timestamp (nanoseconds since epoch)
    pub timestamp_ns: i64,
    /// Query fingerprint (hash of query parameters)
    pub query_fingerprint: Option<String>,
    /// Outcome: success, denied, error
    pub outcome: String,
    /// Previous row hash (for chaining)
    pub prev_row_hash: Option<String>,
    /// This row's hash
    pub row_hash: String,
    /// Sequence number
    pub sequence: u64,
}

impl AuditEvent {
    /// Create a new audit event
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        actor: String,
        resource_class: String,
        action: String,
        subject_scope: Option<String>,
        cohort_scope: Option<String>,
        query_fingerprint: Option<String>,
        outcome: String,
        prev_row_hash: Option<String>,
        sequence: u64,
    ) -> Self {
        let timestamp_ns =
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as i64;

        let event_id = Uuid::new_v4().to_string();

        // Compute row hash
        let row_hash = Self::compute_hash(
            &prev_row_hash,
            &event_id,
            &actor,
            &resource_class,
            &action,
            &subject_scope,
            &cohort_scope,
            timestamp_ns,
            &query_fingerprint,
            &outcome,
            sequence,
        );

        Self {
            event_id,
            actor,
            resource_class,
            action,
            subject_scope,
            cohort_scope,
            timestamp_ns,
            query_fingerprint,
            outcome,
            prev_row_hash,
            row_hash,
            sequence,
        }
    }

    /// Compute hash for chaining: H(prev_hash || payload)
    #[allow(clippy::too_many_arguments)]
    fn compute_hash(
        prev_hash: &Option<String>,
        event_id: &str,
        actor: &str,
        resource_class: &str,
        action: &str,
        subject_scope: &Option<String>,
        cohort_scope: &Option<String>,
        timestamp_ns: i64,
        query_fingerprint: &Option<String>,
        outcome: &str,
        sequence: u64,
    ) -> String {
        let mut hasher = Sha256::new();

        // Include previous hash
        if let Some(prev) = prev_hash {
            hasher.update(prev.as_bytes());
        } else {
            hasher.update(b"GENESIS");
        }

        // Include event payload
        hasher.update(event_id.as_bytes());
        hasher.update(actor.as_bytes());
        hasher.update(resource_class.as_bytes());
        hasher.update(action.as_bytes());
        if let Some(s) = subject_scope {
            hasher.update(s.as_bytes());
        }
        if let Some(c) = cohort_scope {
            hasher.update(c.as_bytes());
        }
        hasher.update(timestamp_ns.to_le_bytes());
        if let Some(q) = query_fingerprint {
            hasher.update(q.as_bytes());
        }
        hasher.update(outcome.as_bytes());
        hasher.update(sequence.to_le_bytes());

        hex::encode(hasher.finalize())
    }

    /// Verify this event's hash matches its contents
    pub fn verify_hash(&self) -> bool {
        let computed = Self::compute_hash(
            &self.prev_row_hash,
            &self.event_id,
            &self.actor,
            &self.resource_class,
            &self.action,
            &self.subject_scope,
            &self.cohort_scope,
            self.timestamp_ns,
            &self.query_fingerprint,
            &self.outcome,
            self.sequence,
        );
        computed == self.row_hash
    }

    /// Get timestamp as DateTime
    pub fn timestamp(&self) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(self.timestamp_ns))
            .expect("i64 nanoseconds are always in range")
    }
}

/// Insert one serialized event at `sequence` and commit durably.
fn store_put(db: &Database, sequence: u64, value: &[u8]) -> Result<()> {
    let txn = db.begin_write()?;
    {
        let mut table = txn.open_table(EVENTS)?;
        table.insert(sequence, value)?;
    }
    txn.commit()?;
    Ok(())
}

/// Fetch the serialized event stored at `sequence`, if any.
fn store_get(db: &Database, sequence: u64) -> Result<Option<Vec<u8>>> {
    let txn = db.begin_read()?;
    let table = txn.open_table(EVENTS)?;
    let value = table.get(sequence)?.map(|guard| guard.value().to_vec());
    Ok(value)
}

/// Serialized events with sequence numbers in `start..=end`, in sequence order.
fn scan_range(db: &Database, start: u64, end: u64) -> Result<Vec<Vec<u8>>> {
    let txn = db.begin_read()?;
    let table = txn.open_table(EVENTS)?;
    let mut values = Vec::new();
    for entry in table.range(start..=end)? {
        let (_, value) = entry?;
        values.push(value.value().to_vec());
    }
    Ok(values)
}

/// Number of stored events.
fn store_len(db: &Database) -> Result<usize> {
    let txn = db.begin_read()?;
    let table = txn.open_table(EVENTS)?;
    Ok(table.len()? as usize)
}

/// Audit ledger with hash-chained storage
pub struct AuditLedger {
    db: Database,
    latest_hash: Arc<RwLock<Option<String>>>,
    latest_sequence: Arc<RwLock<u64>>,
    // Serializes the whole append critical section so concurrent callers cannot
    // read the same prev_hash and fork/overwrite the chain head.
    append_lock: Mutex<()>,
}

impl AuditLedger {
    /// Construct a ledger from [`AuditConfig`]
    pub async fn new(config: AuditConfig) -> Result<Self> {
        Self::open(&config.storage_path)
    }

    /// Open or create an audit ledger at the given path
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        // The storage path is a directory that holds the ledger file.
        std::fs::create_dir_all(path.as_ref())?;
        let db = Database::create(path.as_ref().join(LEDGER_FILE))?;
        {
            // Create the events table up front so read transactions can open it.
            let txn = db.begin_write()?;
            txn.open_table(EVENTS)?;
            txn.commit()?;
        }

        // Initialize state from existing data
        let (latest_hash, latest_sequence) = Self::load_state(&db)?;

        Ok(Self {
            db,
            latest_hash: Arc::new(RwLock::new(latest_hash)),
            latest_sequence: Arc::new(RwLock::new(latest_sequence)),
            append_lock: Mutex::new(()),
        })
    }

    /// Load latest state from database
    fn load_state(db: &Database) -> Result<(Option<String>, u64)> {
        let mut latest_hash = None;
        let mut latest_sequence = 0;

        // Scan for the highest sequence number
        for value in scan_range(db, 0, u64::MAX)? {
            let event: AuditEvent = serde_json::from_slice(&value)?;
            if event.sequence > latest_sequence {
                latest_sequence = event.sequence;
                latest_hash = Some(event.row_hash.clone());
            }
        }

        Ok((latest_hash, latest_sequence))
    }

    /// Append an audit event (single choke-point write path)
    #[allow(clippy::too_many_arguments)]
    pub fn append(
        &self,
        actor: String,
        resource_class: String,
        action: String,
        subject_scope: Option<String>,
        cohort_scope: Option<String>,
        query_fingerprint: Option<String>,
        outcome: String,
    ) -> Result<AuditEvent> {
        // Single critical section: read the chain head, allocate the next
        // sequence number, build the chained event, persist it, and advance the
        // chain head — all while holding `append_lock`. Without this, two
        // concurrent appends could read the same `prev_hash` and produce a
        // forked or overwritten chain head, breaking the hash chain.
        let _guard = self.append_lock.lock();

        let prev_hash = self.latest_hash.read().clone();
        let sequence = {
            let mut seq = self.latest_sequence.write();
            *seq += 1;
            *seq
        };

        let event = AuditEvent::new(
            actor,
            resource_class,
            action,
            subject_scope,
            cohort_scope,
            query_fingerprint,
            outcome,
            prev_hash,
            sequence,
        );

        // Serialize and store
        let value = serde_json::to_vec(&event)?;
        store_put(&self.db, sequence, &value)?;

        // Update latest state atomically with the persisted row.
        *self.latest_hash.write() = Some(event.row_hash.clone());
        *self.latest_sequence.write() = sequence;

        debug!("Appended audit event {} (seq={})", event.event_id, sequence);
        Ok(event)
    }

    /// Get an event by sequence number
    pub fn get(&self, sequence: u64) -> Result<Option<AuditEvent>> {
        match store_get(&self.db, sequence)? {
            Some(value) => {
                let event: AuditEvent = serde_json::from_slice(&value)?;
                Ok(Some(event))
            }
            None => Ok(None),
        }
    }

    /// Get events in a range
    pub fn range(&self, start: u64, end: u64) -> Result<Vec<AuditEvent>> {
        let mut events = Vec::new();
        for value in scan_range(&self.db, start, end)? {
            let event: AuditEvent = serde_json::from_slice(&value)?;
            events.push(event);
        }

        Ok(events)
    }

    /// Get events by actor
    pub fn by_actor(&self, actor: &str) -> Result<Vec<AuditEvent>> {
        let mut events = Vec::new();
        for value in scan_range(&self.db, 0, u64::MAX)? {
            let event: AuditEvent = serde_json::from_slice(&value)?;
            if event.actor == actor {
                events.push(event);
            }
        }
        Ok(events)
    }

    /// Get events by resource class
    pub fn by_resource(&self, resource_class: &str) -> Result<Vec<AuditEvent>> {
        let mut events = Vec::new();
        for value in scan_range(&self.db, 0, u64::MAX)? {
            let event: AuditEvent = serde_json::from_slice(&value)?;
            if event.resource_class == resource_class {
                events.push(event);
            }
        }
        Ok(events)
    }

    /// Get events by subject/cohort scope
    pub fn by_scope(&self, subject: Option<&str>, cohort: Option<&str>) -> Result<Vec<AuditEvent>> {
        let mut events = Vec::new();
        for value in scan_range(&self.db, 0, u64::MAX)? {
            let event: AuditEvent = serde_json::from_slice(&value)?;
            let subject_match = subject.is_none_or(|s| event.subject_scope.as_deref() == Some(s));
            let cohort_match = cohort.is_none_or(|c| event.cohort_scope.as_deref() == Some(c));
            if subject_match && cohort_match {
                events.push(event);
            }
        }
        Ok(events)
    }

    /// Get events in time range
    pub fn by_time_range(&self, start_ns: i64, end_ns: i64) -> Result<Vec<AuditEvent>> {
        let mut events = Vec::new();
        for value in scan_range(&self.db, 0, u64::MAX)? {
            let event: AuditEvent = serde_json::from_slice(&value)?;
            if event.timestamp_ns >= start_ns && event.timestamp_ns <= end_ns {
                events.push(event);
            }
        }
        Ok(events)
    }

    /// Verify chain integrity from start to end
    pub fn verify_integrity(&self) -> Result<()> {
        let mut prev_hash: Option<String> = None;
        let mut expected_sequence = 1;

        for value in scan_range(&self.db, 0, u64::MAX)? {
            let event: AuditEvent = serde_json::from_slice(&value)?;

            // Check sequence continuity
            if event.sequence != expected_sequence {
                return Err(AuditError::ChainIntegrity {
                    index: event.sequence,
                    expected: expected_sequence.to_string(),
                    actual: event.sequence.to_string(),
                }
                .into());
            }

            // Verify hash chain
            if event.prev_row_hash != prev_hash {
                return Err(AuditError::ChainIntegrity {
                    index: event.sequence,
                    expected: prev_hash.unwrap_or_else(|| "GENESIS".to_string()),
                    actual: event.prev_row_hash.unwrap_or_else(|| "GENESIS".to_string()),
                }
                .into());
            }

            // Verify event's own hash
            if !event.verify_hash() {
                return Err(AuditError::ChainIntegrity {
                    index: event.sequence,
                    expected: event.row_hash.clone(),
                    actual: "HASH_MISMATCH".to_string(),
                }
                .into());
            }

            prev_hash = Some(event.row_hash.clone());
            expected_sequence += 1;
        }

        info!("Audit chain integrity verified: {} events", expected_sequence - 1);
        Ok(())
    }

    /// Get latest sequence number
    pub fn latest_sequence(&self) -> u64 {
        *self.latest_sequence.read()
    }

    /// Get latest hash
    pub fn latest_hash(&self) -> Option<String> {
        self.latest_hash.read().clone()
    }

    /// Get total event count
    pub fn count(&self) -> Result<usize> {
        store_len(&self.db)
    }

    /// Append a pre-built audit event draft, finalizing its sequence number and chain hash.
    /// This is the single choke-point write path used by the integration layer.
    pub async fn append_event(&self, draft: &AuditEvent) -> Result<AuditEvent> {
        let prev_hash = self.latest_hash.read().clone();
        let sequence = {
            let mut seq = self.latest_sequence.write();
            *seq += 1;
            *seq
        };

        let event = AuditEvent::new(
            draft.actor.clone(),
            draft.resource_class.clone(),
            draft.action.clone(),
            draft.subject_scope.clone(),
            draft.cohort_scope.clone(),
            draft.query_fingerprint.clone(),
            draft.outcome.clone(),
            prev_hash,
            sequence,
        );

        let value = serde_json::to_vec(&event)?;
        store_put(&self.db, sequence, &value)?;

        *self.latest_hash.write() = Some(event.row_hash.clone());
        *self.latest_sequence.write() = sequence;

        debug!("Appended audit event {} (seq={})", event.event_id, sequence);
        Ok(event)
    }

    /// Replicate a pre-existing audit event into this ledger (used by federation to
    /// mirror a partner site's events that originated elsewhere). Unlike `append`, this
    /// preserves the event's `event_id` / `sequence` / `row_hash` exactly, so the
    /// replicated event is byte-identical to the one in the source ledger — which is
    /// what makes local/central reconciliation by event id + row hash meaningful.
    pub fn import_event(&self, event: &AuditEvent) -> Result<()> {
        let value = serde_json::to_vec(event)?;
        store_put(&self.db, event.sequence, &value)?;

        let mut ls = self.latest_sequence.write();
        if event.sequence > *ls {
            *ls = event.sequence;
            *self.latest_hash.write() = Some(event.row_hash.clone());
        }

        debug!("Imported audit event {} (seq={})", event.event_id, event.sequence);
        Ok(())
    }

    /// Verify the full hash chain. Returns `true` if integrity holds.
    pub async fn verify_chain(&self) -> Result<bool> {
        Ok(self.verify_integrity().is_ok())
    }

    /// Generate a compliance report for a subject/cohort within a date range.
    pub async fn generate_compliance_report(
        &self,
        subject: Option<&str>,
        cohort: Option<&str>,
        start: OffsetDateTime,
        end: OffsetDateTime,
    ) -> Result<ComplianceReport> {
        self.compliance_report(subject, cohort, start, end)
    }

    /// Export events to JSONL for compliance reporting
    pub fn export_jsonl<P: AsRef<Path>>(&self, path: P) -> Result<usize> {
        use std::io::{BufWriter, Write};
        let file = std::fs::File::create(path)?;
        let mut writer = BufWriter::new(file);
        let mut count = 0;

        for value in scan_range(&self.db, 0, u64::MAX)? {
            writer.write_all(&value)?;
            writer.write_all(b"\n")?;
            count += 1;
        }

        writer.flush()?;
        info!("Exported {} audit events to JSONL", count);
        Ok(count)
    }

    /// Generate compliance report for a subject/cohort in date range
    pub fn compliance_report(
        &self,
        subject: Option<&str>,
        cohort: Option<&str>,
        start: OffsetDateTime,
        end: OffsetDateTime,
    ) -> Result<ComplianceReport> {
        let start_ns = i64::try_from(start.unix_timestamp_nanos()).unwrap_or(0);
        let end_ns = i64::try_from(end.unix_timestamp_nanos()).unwrap_or(i64::MAX);

        let events = self.by_time_range(start_ns, end_ns)?;
        let filtered: Vec<_> = events
            .into_iter()
            .filter(|e| {
                let subject_match = subject.is_none_or(|s| e.subject_scope.as_deref() == Some(s));
                let cohort_match = cohort.is_none_or(|c| e.cohort_scope.as_deref() == Some(c));
                subject_match && cohort_match
            })
            .collect();

        let mut by_action: HashMap<String, usize> = HashMap::new();
        let mut by_resource: HashMap<String, usize> = HashMap::new();
        let mut by_outcome: HashMap<String, usize> = HashMap::new();

        for event in &filtered {
            *by_action.entry(event.action.clone()).or_insert(0) += 1;
            *by_resource.entry(event.resource_class.clone()).or_insert(0) += 1;
            *by_outcome.entry(event.outcome.clone()).or_insert(0) += 1;
        }

        Ok(ComplianceReport {
            subject: subject.map(|s| s.to_string()),
            cohort: cohort.map(|c| c.to_string()),
            start,
            end,
            total_events: filtered.len(),
            by_action,
            by_resource,
            by_outcome,
            events: filtered,
        })
    }
}

/// Compliance report structure
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComplianceReport {
    pub subject: Option<String>,
    pub cohort: Option<String>,
    pub start: OffsetDateTime,
    pub end: OffsetDateTime,
    pub total_events: usize,
    pub by_action: HashMap<String, usize>,
    pub by_resource: HashMap<String, usize>,
    pub by_outcome: HashMap<String, usize>,
    pub events: Vec<AuditEvent>,
}

/// Outcome of an audited access
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuditOutcome {
    Success,
    Denied,
    Failure,
    Error,
}

impl AuditOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            AuditOutcome::Success => "success",
            AuditOutcome::Denied => "denied",
            AuditOutcome::Failure => "failure",
            AuditOutcome::Error => "error",
        }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s {
            "success" => AuditOutcome::Success,
            "denied" => AuditOutcome::Denied,
            "failure" => AuditOutcome::Failure,
            _ => AuditOutcome::Error,
        }
    }
}

/// Configuration for the audit ledger
#[derive(Debug, Clone)]
pub struct AuditConfig {
    pub storage_path: std::path::PathBuf,
}

impl AuditConfig {
    pub fn new(storage_path: impl Into<std::path::PathBuf>) -> Self {
        Self { storage_path: storage_path.into() }
    }
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self { storage_path: std::path::PathBuf::from("./audit.db") }
    }
}

/// Compute a stable fingerprint (SHA-256 hex) of a query string for tamper-evident audit logs
pub fn query_fingerprint(query: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(query.as_bytes());
    hex::encode(hasher.finalize())
}

/// Construct an audit event draft (the ledger assigns sequence number + chain hash on append)
pub fn create_audit_event(
    actor: String,
    resource_class: String,
    action: String,
    cohort_scope: Option<String>,
    subject_scope: Option<String>,
    query_fingerprint: Option<String>,
    outcome: AuditOutcome,
) -> AuditEvent {
    AuditEvent::new(
        actor,
        resource_class,
        action,
        subject_scope,
        cohort_scope,
        query_fingerprint,
        outcome.as_str().to_string(),
        None,
        0,
    )
}

/// Middleware for capability-verified audit logging
pub struct AuditMiddleware {
    ledger: Arc<AuditLedger>,
    capability_service: Arc<tpt_cerebrum_capability::CapabilityService>,
}

impl AuditMiddleware {
    pub fn new(
        ledger: Arc<AuditLedger>,
        capability_service: Arc<tpt_cerebrum_capability::CapabilityService>,
    ) -> Self {
        Self { ledger, capability_service }
    }

    /// Verify capability and log audit event atomically
    pub async fn verify_and_log(
        &self,
        token: &tpt_cerebrum_capability::CapabilityToken,
        resource_class: &tpt_cerebrum_capability::DataClass,
        action: tpt_cerebrum_capability::Action,
        subject_scope: Option<&str>,
        cohort_scope: Option<&str>,
        query_fingerprint: Option<String>,
    ) -> Result<()> {
        // Verify capability
        self.capability_service.verify_token(token)?;

        // Check scope
        if !token.has_scope(resource_class, action.clone(), subject_scope, cohort_scope) {
            // Log denied access
            self.ledger.append(
                token.subject.clone(),
                resource_class.as_str().to_string(),
                action.as_str().to_string(),
                subject_scope.map(|s| s.to_string()),
                cohort_scope.map(|s| s.to_string()),
                query_fingerprint,
                "denied".to_string(),
            )?;
            return Err(tpt_cerebrum_capability::CapabilityError::InsufficientScope {
                required: format!("{:?} on {:?}", action, resource_class),
                actual: format!("{:?} on {:?}", token.action, token.resource_class),
            }
            .into());
        }

        // Log successful access
        self.ledger.append(
            token.subject.clone(),
            resource_class.as_str().to_string(),
            action.as_str().to_string(),
            subject_scope.map(|s| s.to_string()),
            cohort_scope.map(|s| s.to_string()),
            query_fingerprint,
            "success".to_string(),
        )?;

        Ok(())
    }
}

/// CLI for audit operations
#[derive(clap::Parser)]
#[command(name = "cerebrum-audit", about = "Audit ledger management")]
pub struct Cli {
    #[arg(long, default_value = "./audit.db")]
    db_path: String,

    #[command(subcommand)]
    command: Commands,
}

#[derive(clap::Subcommand)]
enum Commands {
    /// Verify chain integrity
    Verify,
    /// Export to JSONL
    Export {
        #[arg(long)]
        output: String,
    },
    /// Generate compliance report
    Report {
        #[arg(long)]
        subject: Option<String>,
        #[arg(long)]
        cohort: Option<String>,
        #[arg(long)]
        start: String, // RFC3339
        #[arg(long)]
        end: String, // RFC3339
        #[arg(long)]
        output: Option<String>,
    },
    /// Show latest events
    Tail {
        #[arg(long, default_value = "10")]
        count: usize,
    },
}

impl Cli {
    pub async fn run(self) -> Result<()> {
        let ledger = AuditLedger::open(&self.db_path)?;

        match self.command {
            Commands::Verify => {
                ledger.verify_integrity()?;
                println!("Chain integrity verified");
            }
            Commands::Export { output } => {
                let count = ledger.export_jsonl(&output)?;
                println!("Exported {} events to {}", count, output);
            }
            Commands::Report { subject, cohort, start, end, output } => {
                let start_dt =
                    OffsetDateTime::parse(&start, &time::format_description::well_known::Rfc3339)?;
                let end_dt =
                    OffsetDateTime::parse(&end, &time::format_description::well_known::Rfc3339)?;

                let report = ledger.compliance_report(
                    subject.as_deref(),
                    cohort.as_deref(),
                    start_dt,
                    end_dt,
                )?;

                let json = serde_json::to_string_pretty(&report)?;
                if let Some(path) = output {
                    std::fs::write(path, json)?;
                } else {
                    println!("{}", json);
                }
            }
            Commands::Tail { count } => {
                let seq = ledger.latest_sequence();
                let start = seq.saturating_sub(count as u64);
                let events = ledger.range(start, seq)?;
                for event in events {
                    println!(
                        "{} [{}] {} {} -> {}",
                        event
                            .timestamp()
                            .format(&time::macros::format_description!(
                                "[year]-[month]-[day] [hour]:[minute]:[second]"
                            ))
                            .unwrap_or_default(),
                        event.sequence,
                        event.actor,
                        event.action,
                        event.outcome
                    );
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_audit_event_creation_and_verification() {
        let event = AuditEvent::new(
            "researcher_1".to_string(),
            "eeg_raw".to_string(),
            "read".to_string(),
            Some("subject_1".to_string()),
            Some("cohort_1".to_string()),
            Some("query_hash_123".to_string()),
            "success".to_string(),
            None,
            1,
        );

        assert!(event.verify_hash());
        assert_eq!(event.sequence, 1);
        assert_eq!(event.prev_row_hash, None);
    }

    #[test]
    fn test_hash_chaining() {
        let event1 = AuditEvent::new(
            "researcher_1".to_string(),
            "eeg_raw".to_string(),
            "read".to_string(),
            None,
            None,
            None,
            "success".to_string(),
            None,
            1,
        );

        let event2 = AuditEvent::new(
            "researcher_1".to_string(),
            "eeg_raw".to_string(),
            "write".to_string(),
            None,
            None,
            None,
            "success".to_string(),
            Some(event1.row_hash.clone()),
            2,
        );

        assert_eq!(event2.prev_row_hash, Some(event1.row_hash));
        assert!(event2.verify_hash());
    }

    #[test]
    fn test_ledger_append_and_retrieve() {
        let dir = tempdir().unwrap();
        let ledger = AuditLedger::open(dir.path()).unwrap();

        let event = ledger
            .append(
                "researcher_1".to_string(),
                "eeg_raw".to_string(),
                "read".to_string(),
                Some("subject_1".to_string()),
                Some("cohort_1".to_string()),
                Some("query_123".to_string()),
                "success".to_string(),
            )
            .unwrap();

        assert_eq!(event.sequence, 1);
        assert_eq!(ledger.latest_sequence(), 1);

        let retrieved = ledger.get(1).unwrap().unwrap();
        assert_eq!(retrieved.event_id, event.event_id);
        assert_eq!(retrieved.actor, "researcher_1");
    }

    #[test]
    fn test_ledger_integrity_verification() {
        let dir = tempdir().unwrap();
        let ledger = AuditLedger::open(dir.path()).unwrap();

        // Add several events
        for _ in 1..=5 {
            ledger
                .append(
                    "researcher_1".to_string(),
                    "eeg_raw".to_string(),
                    "read".to_string(),
                    None,
                    None,
                    None,
                    "success".to_string(),
                )
                .unwrap();
        }

        // Verify integrity
        assert!(ledger.verify_integrity().is_ok());
    }

    #[test]
    fn test_ledger_integrity_detection() {
        let dir = tempdir().unwrap();
        let ledger = AuditLedger::open(dir.path()).unwrap();

        ledger
            .append(
                "researcher_1".to_string(),
                "eeg_raw".to_string(),
                "read".to_string(),
                None,
                None,
                None,
                "success".to_string(),
            )
            .unwrap();

        // Corrupt the database directly
        let mut event: AuditEvent =
            serde_json::from_slice(&store_get(&ledger.db, 1).unwrap().unwrap()).unwrap();
        event.actor = "tampered".to_string();
        store_put(&ledger.db, 1, &serde_json::to_vec(&event).unwrap()).unwrap();

        // Verification should fail
        assert!(ledger.verify_integrity().is_err());
    }

    #[test]
    fn test_compliance_report() {
        let dir = tempdir().unwrap();
        let ledger = AuditLedger::open(dir.path()).unwrap();

        let now = OffsetDateTime::now_utc();
        let start = now - time::Duration::hours(1);
        let end = now + time::Duration::hours(1);

        ledger
            .append(
                "researcher_1".to_string(),
                "eeg_raw".to_string(),
                "read".to_string(),
                Some("subject_1".to_string()),
                Some("cohort_1".to_string()),
                None,
                "success".to_string(),
            )
            .unwrap();

        ledger
            .append(
                "researcher_1".to_string(),
                "eeg_raw".to_string(),
                "write".to_string(),
                Some("subject_1".to_string()),
                Some("cohort_1".to_string()),
                None,
                "denied".to_string(),
            )
            .unwrap();

        let report =
            ledger.compliance_report(Some("subject_1"), Some("cohort_1"), start, end).unwrap();

        assert_eq!(report.total_events, 2);
        assert_eq!(report.by_action.get("read"), Some(&1));
        assert_eq!(report.by_action.get("write"), Some(&1));
        assert_eq!(report.by_outcome.get("success"), Some(&1));
        assert_eq!(report.by_outcome.get("denied"), Some(&1));
    }

    #[test]
    fn test_export_jsonl() {
        let dir = tempdir().unwrap();
        let ledger = AuditLedger::open(dir.path()).unwrap();

        ledger
            .append(
                "researcher_1".to_string(),
                "eeg_raw".to_string(),
                "read".to_string(),
                None,
                None,
                None,
                "success".to_string(),
            )
            .unwrap();

        let export_path = dir.path().join("export.jsonl");
        let count = ledger.export_jsonl(&export_path).unwrap();
        assert_eq!(count, 1);

        // Verify export content
        let content = std::fs::read_to_string(&export_path).unwrap();
        assert!(content.contains("researcher_1"));
        assert!(content.contains("eeg_raw"));
    }

    /// Security test (TODO.md Phase 1): an *unauthorized* query attempt must be
    /// recorded in the audit ledger (the single choke-point write path) with a
    /// `denied` outcome, and the chain must remain verifiable.
    #[test]
    fn test_unauthorized_access_is_logged() {
        let dir = tempdir().unwrap();
        let ledger = AuditLedger::open(dir.path()).unwrap();

        // A denied authentication/authorization attempt at the API boundary.
        let denied = ledger
            .append(
                "unknown".to_string(),
                "authentication".to_string(),
                "authenticate/invalid_token".to_string(),
                None,
                None,
                Some(query_fingerprint("GET /connectome/metrics/subj-1")),
                "denied".to_string(),
            )
            .unwrap();

        assert_eq!(denied.outcome, "denied");
        assert!(!denied.event_id.is_empty());

        // The denied event is retrievable and chain integrity holds.
        let retrieved = ledger.get(1).unwrap().unwrap();
        assert_eq!(retrieved.outcome, "denied");
        assert!(retrieved.verify_hash());
        assert!(ledger.verify_integrity().is_ok());
    }

    /// Regression test (TODO.md Platform review remediation): concurrent appends
    /// must not fork or overwrite the hash-chain head. With the append critical
    /// section, the chain stays contiguous and verifiable.
    #[test]
    fn test_concurrent_append_preserves_chain() {
        use std::sync::Arc;
        use std::thread;

        let dir = tempdir().unwrap();
        let ledger = Arc::new(AuditLedger::open(dir.path()).unwrap());

        let threads = 8;
        let per_thread = 200;
        let mut handles = Vec::new();
        for t in 0..threads {
            let ledger = Arc::clone(&ledger);
            handles.push(thread::spawn(move || {
                for i in 0..per_thread {
                    ledger
                        .append(
                            format!("researcher_{t}"),
                            "eeg_raw".to_string(),
                            "read".to_string(),
                            None,
                            None,
                            None,
                            format!("success_{t}_{i}"),
                        )
                        .unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        let expected = (threads * per_thread) as u64;
        assert_eq!(*ledger.latest_sequence.read(), expected);
        assert!(ledger.verify_integrity().is_ok());

        // Durability + integrity must survive a reopen (chain head persisted).
        drop(ledger);
        let reopened = AuditLedger::open(dir.path()).unwrap();
        assert_eq!(*reopened.latest_sequence.read(), expected);
        assert!(reopened.verify_integrity().is_ok());
    }
}
