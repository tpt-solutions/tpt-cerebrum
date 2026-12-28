//! tpt-cerebrum-core: Shared data-access layer over connectome-store, tsdb, and volumetric stores
//!
//! This crate provides:
//! - Connection pooling and schema/index migration runner
//! - Thin query-builder helpers for common graph traversal / time-range-scan patterns
//! - Object-store client wrapper for raw blob upload/download with checksum-on-write
//! - Unified data access API for all domain crates

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use time::OffsetDateTime;
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::Semaphore;
use tokio_postgres::Row;

pub mod postgres;
use postgres::{connect_pool, run_migrations, PgClient, PgPool};

use tpt_cerebrum_connectome_store::{
    ConnectomeEdge, ConnectomeNode, EdgeType, GraphMetrics, NodeType, Subgraph,
};
pub mod cross_scale;
use tpt_cerebrum_tsdb::{ChannelMetadata, ChannelType, QueryResult, TimeSeriesDb, TsdbConfig};
use tpt_cerebrum_volumetric::{
    VolumetricConfig, VolumetricFormat, VolumetricMetadata, VolumetricStore,
};

// Re-exported façade: every domain crate (`nexus`, `chronos`, `cytos`, ...)
// depends on `tpt-cerebrum-core` for the security primitives rather than
// pinning `capability`/`audit` independently, so the choke-point stays single.
pub use tpt_cerebrum_audit::{
    create_audit_event, query_fingerprint, AuditEvent, AuditLedger, AuditOutcome,
};
pub use tpt_cerebrum_capability::{
    Action, CapabilityToken, CapabilityVerifier, ResourceClass, Scope,
};

/// Receipt returned by [`CerebrumCore::persist_simulation`].
#[derive(Debug, Clone)]
pub struct SimulationPersistReceipt {
    pub run_id: String,
    /// TSDB pointer (subject/session/channel namespace) for the per-neuron
    /// voltage trajectories.
    pub trajectory_key: String,
    /// TSDB pointer for the macro-scale LFP/EEG proxy.
    pub lfp_key: String,
    /// Connectome-store pointer identifying the graph the run was built on.
    pub connectome_ref: String,
}

/// Errors for core data access operations
#[derive(Error, Debug)]
pub enum CoreError {
    #[error("Database error: {0}")]
    DatabaseError(#[from] tokio_postgres::Error),
    #[error("Connection pool error: {0}")]
    PoolError(#[from] deadpool_postgres::PoolError),
    #[error("TLS configuration error: {0}")]
    TlsError(#[from] tpt_cerebrum_tls::TlsError),
    #[error("Migration {version} ({description}) was changed after it was applied")]
    MigrationChecksumMismatch { version: i64, description: String },
    #[error("Capability error: {0}")]
    CapabilityError(#[from] tpt_cerebrum_capability::CapabilityError),
    #[error("Audit error: {0}")]
    AuditError(#[from] tpt_cerebrum_audit::AuditError),
    #[error("Connectome store error: {0}")]
    ConnectomeError(#[from] tpt_cerebrum_connectome_store::ConnectomeError),
    #[error("TSDB error: {0}")]
    TsdbError(#[from] tpt_cerebrum_tsdb::TsdbError),
    #[error("Volumetric error: {0}")]
    VolumetricError(#[from] tpt_cerebrum_volumetric::VolumetricError),
    #[error("Unauthorized: {0}")]
    Unauthorized(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Configuration error: {0}")]
    ConfigError(String),
}

/// Configuration for the core data access layer
pub struct CoreConfig {
    pub database_url: String,
    pub max_connections: u32,
    pub connectome_store: tpt_cerebrum_connectome_store::ConnectomeStore,
    pub tsdb_config: TsdbConfig,
    pub volumetric_config: VolumetricConfig,
    pub audit_config: tpt_cerebrum_audit::AuditConfig,
    pub capability_verifier: CapabilityVerifier,
}

impl CoreConfig {
    pub async fn new(
        database_url: String,
        connectome_store: tpt_cerebrum_connectome_store::ConnectomeStore,
        tsdb_config: TsdbConfig,
        volumetric_config: VolumetricConfig,
        audit_config: tpt_cerebrum_audit::AuditConfig,
        capability_verifier: CapabilityVerifier,
    ) -> Result<Self> {
        let config = Self {
            database_url,
            max_connections: 20,
            connectome_store,
            tsdb_config,
            volumetric_config,
            audit_config,
            capability_verifier,
        };

        // Run migrations
        config.run_migrations().await?;

        Ok(config)
    }

    async fn run_migrations(&self) -> Result<()> {
        let pool = connect_pool(&self.database_url).await?;
        run_migrations(&pool).await?;
        Ok(())
    }
}

/// The core data access layer
pub struct CerebrumCore {
    config: CoreConfig,
    pg_pool: PgPool,
    tsdb: TimeSeriesDb,
    volumetric: VolumetricStore,
    audit_ledger: AuditLedger,
    // In-memory caches for frequently accessed data
    subject_cache: DashMap<String, Subject>,
    session_cache: DashMap<String, Session>,
    cohort_cache: DashMap<String, Cohort>,
    // Semaphore for limiting concurrent operations (reserved; not yet wired into
    // the request paths)
    #[allow(dead_code)]
    operation_semaphore: Arc<Semaphore>,
}

/// Subject entity
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Subject {
    pub id: String,
    pub external_id: Option<String>,
    pub species: String,
    pub strain: Option<String>,
    pub sex: Option<String>,
    pub date_of_birth: Option<OffsetDateTime>,
    pub genotype: Option<String>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

/// Session entity
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub subject_id: String,
    pub session_type: String,
    pub start_time: OffsetDateTime,
    pub end_time: Option<OffsetDateTime>,
    pub description: Option<String>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

/// Cohort entity
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cohort {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

/// Cohort membership
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CohortMembership {
    pub cohort_id: String,
    pub subject_id: String,
    pub added_at: OffsetDateTime,
    pub added_by: String,
}

/// Data class registry entry
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataClassRegistry {
    pub class_name: String,
    pub description: String,
    pub requires_irb: bool,
    pub retention_days: Option<i32>,
    pub created_at: OffsetDateTime,
}

// Row mapping: column names must match the SELECT/RETURNING lists in the queries below.

fn subject_from_row(row: &Row) -> Result<Subject, tokio_postgres::Error> {
    Ok(Subject {
        id: row.try_get("id")?,
        external_id: row.try_get("external_id")?,
        species: row.try_get("species")?,
        strain: row.try_get("strain")?,
        sex: row.try_get("sex")?,
        date_of_birth: row.try_get("date_of_birth")?,
        genotype: row.try_get("genotype")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn session_from_row(row: &Row) -> Result<Session, tokio_postgres::Error> {
    Ok(Session {
        id: row.try_get("id")?,
        subject_id: row.try_get("subject_id")?,
        session_type: row.try_get("session_type")?,
        start_time: row.try_get("start_time")?,
        end_time: row.try_get("end_time")?,
        description: row.try_get("description")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn cohort_from_row(row: &Row) -> Result<Cohort, tokio_postgres::Error> {
    Ok(Cohort {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn cohort_membership_from_row(row: &Row) -> Result<CohortMembership, tokio_postgres::Error> {
    Ok(CohortMembership {
        cohort_id: row.try_get("cohort_id")?,
        subject_id: row.try_get("subject_id")?,
        added_at: row.try_get("added_at")?,
        added_by: row.try_get("added_by")?,
    })
}

fn data_class_from_row(row: &Row) -> Result<DataClassRegistry, tokio_postgres::Error> {
    Ok(DataClassRegistry {
        class_name: row.try_get("class_name")?,
        description: row.try_get("description")?,
        requires_irb: row.try_get("requires_irb")?,
        retention_days: row.try_get("retention_days")?,
        created_at: row.try_get("created_at")?,
    })
}

impl CerebrumCore {
    /// Create a new core data access layer
    pub async fn new(config: CoreConfig) -> Result<Self> {
        let pg_pool = connect_pool(&config.database_url).await?;
        let tsdb = TimeSeriesDb::new(config.tsdb_config.clone()).await?;
        let volumetric = VolumetricStore::new(config.volumetric_config.clone()).await?;
        let audit_ledger = AuditLedger::new(config.audit_config.clone()).await?;

        Ok(Self {
            config,
            pg_pool,
            tsdb,
            volumetric,
            audit_ledger,
            subject_cache: DashMap::new(),
            session_cache: DashMap::new(),
            cohort_cache: DashMap::new(),
            operation_semaphore: Arc::new(Semaphore::new(100)),
        })
    }

    /// Get the PostgreSQL pool
    pub fn pg_pool(&self) -> &PgPool {
        &self.pg_pool
    }

    /// Check out a pooled connection.
    async fn client(&self) -> Result<PgClient, CoreError> {
        Ok(self.pg_pool.get().await?)
    }

    /// Get the connectome store
    pub fn connectome_store(&self) -> &tpt_cerebrum_connectome_store::ConnectomeStore {
        &self.config.connectome_store
    }

    /// Get the TSDB
    pub fn tsdb(&self) -> &TimeSeriesDb {
        &self.tsdb
    }

    /// Get the volumetric store
    pub fn volumetric(&self) -> &VolumetricStore {
        &self.volumetric
    }

    /// Get the audit ledger
    pub fn audit_ledger(&self) -> &AuditLedger {
        &self.audit_ledger
    }

    /// Get the capability verifier
    pub fn capability_verifier(&self) -> &CapabilityVerifier {
        &self.config.capability_verifier
    }

    /// Verify a capability token and write the corresponding audit record.
    ///
    /// This is the single choke point for access control: every domain crate
    /// (`nexus`, `chronos`, `cytos`, ...) routes its query entry points
    /// through here so that capability verification and audit logging can
    /// never drift apart per-endpoint.
    #[allow(clippy::too_many_arguments)]
    pub async fn verify_and_audit(
        &self,
        token: &CapabilityToken,
        resource_class: &str,
        action: &str,
        scope_cohort: Option<&str>,
        scope_subject: Option<&str>,
        query: Option<&str>,
        outcome: AuditOutcome,
    ) -> Result<()> {
        // Verify capability
        self.config.capability_verifier.verify(token)?;

        // Check resource class matches
        if token.effective_resource_class().as_str() != resource_class {
            return Err(CoreError::Unauthorized(format!(
                "Token resource class {} doesn't match requested {}",
                token.effective_resource_class().as_str(),
                resource_class
            ))
            .into());
        }

        // Check action is allowed
        let token_action = token.effective_action();
        let action_enum = Action::from_str(action);
        if !token_action_allows(&token_action, &action_enum) {
            return Err(CoreError::Unauthorized(format!(
                "Token action {:?} doesn't allow {:?}",
                token_action, action_enum
            ))
            .into());
        }

        // Check scope
        let token_scope = token.effective_scope();
        if let Some(cohort) = scope_cohort {
            if token_scope.cohort.as_deref() != Some(cohort) && token_scope.cohort.is_some() {
                return Err(CoreError::Unauthorized("Cohort scope mismatch".to_string()).into());
            }
        }
        if let Some(subject) = scope_subject {
            if token_scope.subject.as_deref() != Some(subject) && token_scope.subject.is_some() {
                return Err(CoreError::Unauthorized("Subject scope mismatch".to_string()).into());
            }
        }

        // Audit the access
        let actor = token.subject.clone();
        let query_fp = query.map(query_fingerprint);
        let event = create_audit_event(
            actor,
            resource_class.to_string(),
            action.to_string(),
            scope_cohort.map(|s| s.to_string()),
            scope_subject.map(|s| s.to_string()),
            query_fp,
            outcome,
        );
        self.audit_ledger.append_event(&event).await?;

        Ok(())
    }

    // ========================================================================
    // Subject management
    // ========================================================================

    /// Create a new subject
    pub async fn create_subject(
        &self,
        token: &CapabilityToken,
        subject: Subject,
    ) -> Result<Subject> {
        self.verify_and_audit(token, "subject", "write", None, None, None, AuditOutcome::Success)
            .await?;

        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let row = tx
            .query_one(
                r#"
            INSERT INTO subjects (id, external_id, species, strain, sex, date_of_birth, genotype, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
            RETURNING id, external_id, species, strain, sex, date_of_birth, genotype, created_at, updated_at
            "#,
                &[
                    &subject.id,
                    &subject.external_id,
                    &subject.species,
                    &subject.strain,
                    &subject.sex,
                    &subject.date_of_birth,
                    &subject.genotype,
                    &subject.created_at,
                    &subject.updated_at,
                ],
            )
            .await?;
        let subject = subject_from_row(&row)?;

        tx.commit().await?;
        self.subject_cache.insert(subject.id.clone(), subject.clone());
        Ok(subject)
    }

    /// Get a subject by ID
    pub async fn get_subject(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
    ) -> Result<Option<Subject>> {
        self.verify_and_audit(
            token,
            "subject",
            "read",
            None,
            Some(subject_id),
            None,
            AuditOutcome::Success,
        )
        .await?;

        // Check cache first
        if let Some(subject) = self.subject_cache.get(subject_id) {
            return Ok(Some(subject.clone()));
        }

        let client = self.client().await?;
        let subject = client
            .query_opt(
                "SELECT id, external_id, species, strain, sex, date_of_birth, genotype, created_at, updated_at FROM subjects WHERE id = $1",
                &[&subject_id],
            )
            .await?
            .map(|row| subject_from_row(&row))
            .transpose()?;

        if let Some(ref s) = subject {
            self.subject_cache.insert(s.id.clone(), s.clone());
        }

        Ok(subject)
    }

    /// List subjects with optional cohort filter
    pub async fn list_subjects(
        &self,
        token: &CapabilityToken,
        cohort_id: Option<&str>,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<Subject>> {
        self.verify_and_audit(
            token,
            "subject",
            "read",
            cohort_id,
            None,
            None,
            AuditOutcome::Success,
        )
        .await?;

        let client = self.client().await?;
        let rows = if let Some(cohort) = cohort_id {
            client
                .query(
                    r#"
                SELECT s.id, s.external_id, s.species, s.strain, s.sex, s.date_of_birth, s.genotype, s.created_at, s.updated_at
                FROM subjects s
                JOIN cohort_memberships cm ON s.id = cm.subject_id
                WHERE cm.cohort_id = $1
                ORDER BY s.created_at DESC
                LIMIT $2 OFFSET $3
                "#,
                    &[&cohort, &limit, &offset],
                )
                .await?
        } else {
            client
                .query(
                    "SELECT id, external_id, species, strain, sex, date_of_birth, genotype, created_at, updated_at FROM subjects ORDER BY created_at DESC LIMIT $1 OFFSET $2",
                    &[&limit, &offset],
                )
                .await?
        };

        let subjects = rows.iter().map(subject_from_row).collect::<Result<Vec<_>, _>>()?;
        Ok(subjects)
    }

    // ========================================================================
    // Session management
    // ========================================================================

    /// Create a new session
    pub async fn create_session(
        &self,
        token: &CapabilityToken,
        session: Session,
    ) -> Result<Session> {
        self.verify_and_audit(
            token,
            "session",
            "write",
            None,
            Some(&session.subject_id),
            None,
            AuditOutcome::Success,
        )
        .await?;

        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let row = tx
            .query_one(
                r#"
            INSERT INTO sessions (id, subject_id, session_type, start_time, end_time, description, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            RETURNING id, subject_id, session_type, start_time, end_time, description, created_at, updated_at
            "#,
                &[
                    &session.id,
                    &session.subject_id,
                    &session.session_type,
                    &session.start_time,
                    &session.end_time,
                    &session.description,
                    &session.created_at,
                    &session.updated_at,
                ],
            )
            .await?;
        let session = session_from_row(&row)?;

        tx.commit().await?;
        self.session_cache.insert(session.id.clone(), session.clone());
        Ok(session)
    }

    /// Get a session by ID
    pub async fn get_session(
        &self,
        token: &CapabilityToken,
        session_id: &str,
    ) -> Result<Option<Session>> {
        self.verify_and_audit(token, "session", "read", None, None, None, AuditOutcome::Success)
            .await?;

        if let Some(session) = self.session_cache.get(session_id) {
            return Ok(Some(session.clone()));
        }

        let client = self.client().await?;
        let session = client
            .query_opt(
                "SELECT id, subject_id, session_type, start_time, end_time, description, created_at, updated_at FROM sessions WHERE id = $1",
                &[&session_id],
            )
            .await?
            .map(|row| session_from_row(&row))
            .transpose()?;

        if let Some(ref s) = session {
            self.session_cache.insert(s.id.clone(), s.clone());
        }

        Ok(session)
    }

    /// List sessions for a subject
    pub async fn list_sessions(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<Session>> {
        self.verify_and_audit(
            token,
            "session",
            "read",
            None,
            Some(subject_id),
            None,
            AuditOutcome::Success,
        )
        .await?;

        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT id, subject_id, session_type, start_time, end_time, description, created_at, updated_at FROM sessions WHERE subject_id = $1 ORDER BY start_time DESC LIMIT $2 OFFSET $3",
                &[&subject_id, &limit, &offset],
            )
            .await?;
        let sessions = rows.iter().map(session_from_row).collect::<Result<Vec<_>, _>>()?;
        Ok(sessions)
    }

    // ========================================================================
    // Cohort management
    // ========================================================================

    /// Create a new cohort
    pub async fn create_cohort(&self, token: &CapabilityToken, cohort: Cohort) -> Result<Cohort> {
        self.verify_and_audit(token, "cohort", "write", None, None, None, AuditOutcome::Success)
            .await?;

        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        let row = tx
            .query_one(
                r#"
            INSERT INTO cohorts (id, name, description, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING id, name, description, created_at, updated_at
            "#,
                &[
                    &cohort.id,
                    &cohort.name,
                    &cohort.description,
                    &cohort.created_at,
                    &cohort.updated_at,
                ],
            )
            .await?;
        let cohort = cohort_from_row(&row)?;

        tx.commit().await?;
        self.cohort_cache.insert(cohort.id.clone(), cohort.clone());
        Ok(cohort)
    }

    /// Add subject to cohort
    pub async fn add_subject_to_cohort(
        &self,
        token: &CapabilityToken,
        cohort_id: &str,
        subject_id: &str,
        added_by: &str,
    ) -> Result<CohortMembership> {
        self.verify_and_audit(
            token,
            "cohort",
            "write",
            Some(cohort_id),
            Some(subject_id),
            None,
            AuditOutcome::Success,
        )
        .await?;

        let added_at = OffsetDateTime::now_utc();
        let client = self.client().await?;
        let row = client
            .query_one(
                r#"
            INSERT INTO cohort_memberships (cohort_id, subject_id, added_at, added_by)
            VALUES ($1, $2, $3, $4)
            RETURNING cohort_id, subject_id, added_at, added_by
            "#,
                &[&cohort_id, &subject_id, &added_at, &added_by],
            )
            .await?;
        let membership = cohort_membership_from_row(&row)?;

        Ok(membership)
    }

    /// Get cohort members
    pub async fn get_cohort_members(
        &self,
        token: &CapabilityToken,
        cohort_id: &str,
    ) -> Result<Vec<Subject>> {
        self.verify_and_audit(
            token,
            "cohort",
            "read",
            Some(cohort_id),
            None,
            None,
            AuditOutcome::Success,
        )
        .await?;

        let client = self.client().await?;
        let rows = client
            .query(
                r#"
            SELECT s.id, s.external_id, s.species, s.strain, s.sex, s.date_of_birth, s.genotype, s.created_at, s.updated_at
            FROM subjects s
            JOIN cohort_memberships cm ON s.id = cm.subject_id
            WHERE cm.cohort_id = $1
            ORDER BY s.created_at DESC
            "#,
                &[&cohort_id],
            )
            .await?;
        let subjects = rows.iter().map(subject_from_row).collect::<Result<Vec<_>, _>>()?;
        Ok(subjects)
    }

    // ========================================================================
    // Data class registry
    // ========================================================================

    /// Register a data class
    pub async fn register_data_class(
        &self,
        token: &CapabilityToken,
        class: DataClassRegistry,
    ) -> Result<DataClassRegistry> {
        self.verify_and_audit(
            token,
            "data_class_registry",
            "write",
            None,
            None,
            None,
            AuditOutcome::Success,
        )
        .await?;

        let client = self.client().await?;
        let row = client
            .query_one(
                r#"
            INSERT INTO data_class_registry (class_name, description, requires_irb, retention_days, created_at)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING class_name, description, requires_irb, retention_days, created_at
            "#,
                &[
                    &class.class_name,
                    &class.description,
                    &class.requires_irb,
                    &class.retention_days,
                    &class.created_at,
                ],
            )
            .await?;
        let class = data_class_from_row(&row)?;

        Ok(class)
    }

    /// List data classes
    pub async fn list_data_classes(
        &self,
        token: &CapabilityToken,
    ) -> Result<Vec<DataClassRegistry>> {
        self.verify_and_audit(
            token,
            "data_class_registry",
            "read",
            None,
            None,
            None,
            AuditOutcome::Success,
        )
        .await?;

        let client = self.client().await?;
        let rows = client
            .query(
                "SELECT class_name, description, requires_irb, retention_days, created_at FROM data_class_registry ORDER BY class_name",
                &[],
            )
            .await?;
        let classes = rows.iter().map(data_class_from_row).collect::<Result<Vec<_>, _>>()?;
        Ok(classes)
    }

    // ========================================================================
    // Connectome query helpers
    // ========================================================================

    /// Get structural connectome for a subject
    pub async fn get_structural_connectome(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
    ) -> Result<GraphMetrics> {
        self.verify_and_audit(
            token,
            "structural_mri",
            "read",
            None,
            Some(subject_id),
            None,
            AuditOutcome::Success,
        )
        .await?;

        let metrics = self.config.connectome_store.compute_metrics()?;
        Ok(metrics)
    }

    /// Get functional connectome for a subject/session
    pub async fn get_functional_connectome(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        _session_id: &str,
    ) -> Result<GraphMetrics> {
        self.verify_and_audit(
            token,
            "functional_mri",
            "read",
            None,
            Some(subject_id),
            None,
            AuditOutcome::Success,
        )
        .await?;

        // In practice, would load session-specific functional connectivity
        let metrics = self.config.connectome_store.compute_metrics()?;
        Ok(metrics)
    }

    /// Query graph neighbors
    pub async fn query_neighbors(
        &self,
        token: &CapabilityToken,
        node_id: &str,
        edge_type: Option<EdgeType>,
    ) -> Result<Vec<(ConnectomeNode, ConnectomeEdge)>> {
        self.verify_and_audit(
            token,
            "connectome",
            "query",
            None,
            None,
            Some(node_id),
            AuditOutcome::Success,
        )
        .await?;
        self.assert_connectome_node_scope(token, node_id)?;

        let neighbors = self.config.connectome_store.get_neighbors(node_id, edge_type)?;
        Ok(neighbors)
    }

    /// K-hop neighborhood query
    pub async fn query_k_hop(
        &self,
        token: &CapabilityToken,
        node_id: &str,
        k: usize,
        edge_type: Option<EdgeType>,
    ) -> Result<Vec<ConnectomeNode>> {
        self.verify_and_audit(
            token,
            "connectome",
            "query",
            None,
            None,
            Some(node_id),
            AuditOutcome::Success,
        )
        .await?;
        self.assert_connectome_node_scope(token, node_id)?;

        let neighborhood =
            self.config.connectome_store.k_hop_neighborhood(node_id, k, edge_type)?;
        Ok(neighborhood)
    }

    /// Subgraph extraction
    pub async fn extract_subgraph(
        &self,
        token: &CapabilityToken,
        node_ids: &[String],
    ) -> Result<Subgraph> {
        self.verify_and_audit(
            token,
            "connectome",
            "query",
            None,
            None,
            None,
            AuditOutcome::Success,
        )
        .await?;

        // Phase 4 graph-traversal scoping: if the token carries a node scope, every
        // requested node must be inside it (e.g. a derived tau-diffusion node but not
        // the raw imaging it was computed from).
        for n in node_ids {
            self.assert_connectome_node_scope(token, n)?;
        }

        let subgraph = self.config.connectome_store.extract_subgraph(node_ids)?;
        Ok(subgraph)
    }

    /// Enforce a token's graph-traversal (`node_scope`) restriction for a single
    /// connectome node. Tokens without a node scope are unrestricted at the node
    /// level (subject/cohort scoping still applies via `verify_and_audit`).
    pub fn assert_connectome_node_scope(
        &self,
        token: &CapabilityToken,
        node_id: &str,
    ) -> Result<()> {
        if !token.can_access_node(node_id) {
            return Err(CoreError::Unauthorized(format!(
                "node '{node_id}' is outside the token's graph-traversal scope"
            ))
            .into());
        }
        Ok(())
    }

    // ========================================================================
    // Time-series query helpers
    // ========================================================================

    /// Register a channel for time-series data
    pub async fn register_channel(
        &self,
        token: &CapabilityToken,
        metadata: ChannelMetadata,
    ) -> Result<()> {
        self.verify_and_audit(token, "eeg_raw", "write", None, None, None, AuditOutcome::Success)
            .await?;
        self.tsdb.register_channel(metadata)
    }

    /// Write time-series data
    pub async fn write_time_series(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        channel_id: &str,
        timestamps: &[i64],
        values: &[f32],
    ) -> Result<()> {
        self.verify_and_audit(
            token,
            "eeg_raw",
            "write",
            None,
            Some(subject_id),
            None,
            AuditOutcome::Success,
        )
        .await?;

        let session = self.tsdb.start_write(subject_id.to_string(), session_id.to_string())?;
        session.write(channel_id, timestamps, values)?;
        session.commit()
    }

    /// Query time-series data
    pub async fn query_time_series(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        channel_ids: &[String],
        start_time: OffsetDateTime,
        end_time: OffsetDateTime,
    ) -> Result<QueryResult> {
        self.verify_and_audit(
            token,
            "eeg_raw",
            "read",
            None,
            Some(subject_id),
            None,
            AuditOutcome::Success,
        )
        .await?;

        let result = self
            .tsdb
            .query(subject_id, session_id, channel_ids, start_time, end_time, false)
            .await?;
        Ok(result)
    }

    /// Query aggregated time-series for dashboards
    #[allow(clippy::too_many_arguments)]
    pub async fn query_time_series_aggregate(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        channel_ids: &[String],
        start_time: OffsetDateTime,
        end_time: OffsetDateTime,
        window_ms: u64,
    ) -> Result<QueryResult> {
        self.verify_and_audit(
            token,
            "eeg_raw",
            "read",
            None,
            Some(subject_id),
            None,
            AuditOutcome::Success,
        )
        .await?;

        let result = self
            .tsdb
            .query_aggregate(subject_id, session_id, channel_ids, start_time, end_time, window_ms)
            .await?;
        Ok(result)
    }

    // ========================================================================
    // Volumetric query helpers
    // ========================================================================

    /// Upload volumetric data
    pub async fn upload_volumetric(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        format: VolumetricFormat,
        modality: &str,
        file_path: &Path,
    ) -> Result<VolumetricMetadata> {
        self.verify_and_audit(
            token,
            "structural_mri",
            "write",
            None,
            Some(subject_id),
            None,
            AuditOutcome::Success,
        )
        .await?;

        let metadata =
            self.volumetric.upload(subject_id, session_id, format, modality, file_path).await?;
        Ok(metadata)
    }

    /// Download volumetric data
    pub async fn download_volumetric(
        &self,
        token: &CapabilityToken,
        object_id: &str,
        dest_path: &Path,
    ) -> Result<()> {
        let metadata = self
            .volumetric
            .get_metadata(object_id)
            .ok_or_else(|| CoreError::NotFound(object_id.to_string()))?;

        self.verify_and_audit(
            token,
            "structural_mri",
            "read",
            None,
            Some(&metadata.subject_id),
            None,
            AuditOutcome::Success,
        )
        .await?;

        self.volumetric.download(object_id, dest_path).await
    }

    /// Convert volumetric to Zarr
    pub async fn convert_to_zarr(
        &self,
        token: &CapabilityToken,
        object_id: &str,
    ) -> Result<String> {
        let metadata = self
            .volumetric
            .get_metadata(object_id)
            .ok_or_else(|| CoreError::NotFound(object_id.to_string()))?;

        self.verify_and_audit(
            token,
            "structural_mri",
            "write",
            None,
            Some(&metadata.subject_id),
            None,
            AuditOutcome::Success,
        )
        .await?;

        let zarr_id = self.volumetric.convert_to_zarr(object_id).await?;
        Ok(zarr_id)
    }

    /// Read sub-volume from Zarr
    pub async fn read_subvolume(
        &self,
        token: &CapabilityToken,
        object_id: &str,
        x_range: (usize, usize),
        y_range: (usize, usize),
        z_range: (usize, usize),
    ) -> Result<Vec<f32>> {
        let metadata = self
            .volumetric
            .get_metadata(object_id)
            .ok_or_else(|| CoreError::NotFound(object_id.to_string()))?;

        self.verify_and_audit(
            token,
            "structural_mri",
            "read",
            None,
            Some(&metadata.subject_id),
            None,
            AuditOutcome::Success,
        )
        .await?;

        let data = self.volumetric.read_subvolume(object_id, x_range, y_range, z_range).await?;
        Ok(data)
    }

    // ========================================================================
    // Simulation output persistence (Phase 3 write-back)
    // ========================================================================

    /// Write simulation trajectories into the TSDB and record the run metadata
    /// (and its connectome scope) relationally.
    ///
    /// This is the Phase 3 follow-up wiring: `tpt-cerebrum-simulacrum`'s
    /// `run_simulation` / `run_neural_mass` produce in-memory `SimulationResult`s;
    /// this method lands them durably so the trajectories are queryable through
    /// the same time-series path as raw electrophysiology, and the exact
    /// connectome nodes/edges a run touched are recorded in the connectome-store.
    ///
    /// # Security
    ///
    /// Must only be called from within an already capability-audited simulation
    /// action (the caller in `simulacrum` has already written a `simulation_output`
    /// audit record). It does not re-audit, to avoid a second ledger row for the
    /// same logical operation.
    #[allow(clippy::too_many_arguments)]
    pub async fn persist_simulation(
        &self,
        subject_id: &str,
        session_id: &str,
        run_id: &str,
        model_type: &str,
        solver: &str,
        gpu_accelerated: bool,
        duration_ms: f32,
        dt_ms: f32,
        parameters: &HashMap<String, f32>,
        computed_at: OffsetDateTime,
        neuron_voltage_traces: &[Vec<f32>], // [neuron][time]
        lfp: Option<&[f32]>,
        mean_output: Option<f64>,
        touched_node_ids: &[String],
    ) -> Result<SimulationPersistReceipt> {
        let (trajectory_key, lfp_key) = self.write_simulation_trajectories(
            subject_id,
            session_id,
            run_id,
            dt_ms,
            duration_ms,
            computed_at,
            neuron_voltage_traces,
            lfp,
        )?;

        let connectome_ref = format!("connectome:{subject_id}");

        let parameters_json =
            serde_json::to_value(parameters).context("parameter serialization")?;
        let duration_ms = duration_ms as f64;
        let dt_ms = dt_ms as f64;
        let output_created_at = OffsetDateTime::now_utc();

        let mut client = self.client().await?;
        let tx = client.transaction().await?;
        tx.execute(
            r#"
            INSERT INTO simulation_runs
                (run_id, subject_id, session_id, model_type, solver, gpu_accelerated,
                 duration_ms, dt_ms, parameters, created_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            "#,
            &[
                &run_id,
                &subject_id,
                &session_id,
                &model_type,
                &solver,
                &gpu_accelerated,
                &duration_ms,
                &dt_ms,
                &parameters_json,
                &computed_at,
            ],
        )
        .await?;

        tx.execute(
            r#"
            INSERT INTO simulation_outputs
                (run_id, subject_id, session_id, connectome_ref, trajectory_key,
                 lfp_key, mean_output, created_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            "#,
            &[
                &run_id,
                &subject_id,
                &session_id,
                &connectome_ref,
                &trajectory_key,
                &lfp_key,
                &mean_output,
                &output_created_at,
            ],
        )
        .await?;
        tx.commit().await?;

        // Connectome-store half: record which nodes/edges this run exercised.
        self.config.connectome_store.record_simulation_scope(run_id, touched_node_ids)?;

        Ok(SimulationPersistReceipt {
            run_id: run_id.to_string(),
            trajectory_key,
            lfp_key,
            connectome_ref,
        })
    }

    /// Write per-neuron voltage trajectories and the LFP proxy into the TSDB.
    ///
    /// Returns the trajectory namespace pointer and the LFP channel pointer. This
    /// is the TSDB-only half of simulation persistence and is isolated from the
    /// relational write so it can be exercised without a PostgreSQL instance.
    #[allow(clippy::too_many_arguments)]
    pub fn write_simulation_trajectories(
        &self,
        subject_id: &str,
        session_id: &str,
        run_id: &str,
        dt_ms: f32,
        duration_ms: f32,
        computed_at: OffsetDateTime,
        neuron_voltage_traces: &[Vec<f32>],
        lfp: Option<&[f32]>,
    ) -> Result<(String, String)> {
        write_simulation_trajectories_to_tsdb(
            &self.tsdb,
            subject_id,
            session_id,
            run_id,
            dt_ms,
            duration_ms,
            computed_at,
            neuron_voltage_traces,
            lfp,
        )
    }

    // ========================================================================
    // Cross-scale query helpers (MSCG)
    // ========================================================================

    /// Cross-scale query: macro region -> micro cells/genes
    pub async fn cross_scale_query(
        &self,
        token: &CapabilityToken,
        region_id: &str,
        target_node_type: NodeType,
    ) -> Result<Vec<ConnectomeNode>> {
        self.verify_and_audit(
            token,
            "connectome",
            "query",
            None,
            None,
            Some(region_id),
            AuditOutcome::Success,
        )
        .await?;
        self.assert_connectome_node_scope(token, region_id)?;

        // True cross-scale join: return `target_node_type` nodes within k-hop of the
        // region over the full connectome graph (structural + synapse + ... edges).
        // This is the Phase 4 "consolidation core" live seam (replacing the old
        // same-hemisphere stub) — see `crate::cross_scale::cross_scale_join`.
        let joined = cross_scale::cross_scale_join(
            &self.config.connectome_store,
            region_id,
            target_node_type,
            1,
        );
        Ok(joined)
    }

    /// Get graph metrics for a subject
    pub async fn get_graph_metrics(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
    ) -> Result<GraphMetrics> {
        self.verify_and_audit(
            token,
            "connectome",
            "read",
            None,
            Some(subject_id),
            None,
            AuditOutcome::Success,
        )
        .await?;

        let metrics = self.config.connectome_store.compute_metrics()?;
        Ok(metrics)
    }
}

/// Helper to check if token action allows requested action
fn token_action_allows(token_action: &Action, requested: &Option<Action>) -> bool {
    match requested {
        Some(req) => token_action.implies(req),
        None => false,
    }
}

/// Write per-neuron voltage trajectories and the LFP proxy into a TSDB.
///
/// This is the storage-layer primitive behind [`CerebrumCore::persist_simulation`].
/// It is a free function (taking `&TimeSeriesDb` rather than `&CerebrumCore`) so it
/// can be unit-tested without spinning up the relational/audit stack. Trajectories
/// are written as one TSDB channel per neuron plus a single LFP channel, with
/// timestamps evenly spanning `[computed_at, computed_at + duration_ms]` and a
/// sample rate derived from `dt_ms`.
#[allow(clippy::too_many_arguments)]
pub fn write_simulation_trajectories_to_tsdb(
    tsdb: &TimeSeriesDb,
    subject_id: &str,
    session_id: &str,
    run_id: &str,
    dt_ms: f32,
    duration_ms: f32,
    computed_at: OffsetDateTime,
    neuron_voltage_traces: &[Vec<f32>],
    lfp: Option<&[f32]>,
) -> Result<(String, String)> {
    let sample_rate = if dt_ms > 0.0 { 1000.0 / dt_ms as f64 } else { 1000.0 };

    let session = tsdb.start_write(subject_id.to_string(), session_id.to_string())?;

    let base_ns = i64::try_from(computed_at.unix_timestamp_nanos()).unwrap_or(0);
    let duration_ns = (duration_ms * 1_000_000.0) as i64;

    let mut trajectory_channel_ids = Vec::new();
    for (j, trace) in neuron_voltage_traces.iter().enumerate() {
        if trace.is_empty() {
            continue;
        }
        let channel_id = format!("sim.{run_id}.v.{j}");
        tsdb.register_channel(ChannelMetadata {
            id: channel_id.clone(),
            name: format!("Simulation {run_id} neuron {j}"),
            unit: "mV".to_string(),
            sample_rate,
            channel_type: ChannelType::Custom,
            ..Default::default()
        })?;

        let n = trace.len();
        let dt_ns = if n > 1 { duration_ns / (n as i64 - 1) } else { 0 };
        let timestamps: Vec<i64> = (0..n).map(|i| base_ns + i as i64 * dt_ns).collect();
        session.write(&channel_id, &timestamps, trace)?;
        trajectory_channel_ids.push(channel_id);
    }

    let lfp_key = if let Some(lfp) = lfp {
        if !lfp.is_empty() {
            let channel_id = format!("sim.{run_id}.lfp");
            tsdb.register_channel(ChannelMetadata {
                id: channel_id.clone(),
                name: format!("Simulation {run_id} LFP proxy"),
                unit: "mV".to_string(),
                sample_rate,
                channel_type: ChannelType::Lfp,
                ..Default::default()
            })?;
            let n = lfp.len();
            let dt_ns = if n > 1 { duration_ns / (n as i64 - 1) } else { 0 };
            let timestamps: Vec<i64> = (0..n).map(|i| base_ns + i as i64 * dt_ns).collect();
            session.write(&channel_id, &timestamps, lfp)?;
            format!("tsdb://{subject_id}/{session_id}/{channel_id}")
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    session.commit()?;

    let trajectory_key = if trajectory_channel_ids.is_empty() {
        String::new()
    } else {
        format!("tsdb://{subject_id}/{session_id}/sim.{run_id}.v.*")
    };

    Ok((trajectory_key, lfp_key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use tpt_cerebrum_audit::AuditConfig;
    use tpt_cerebrum_capability::{CapabilityVerifier, RootKeyPair};
    use tpt_cerebrum_connectome_store::ConnectomeStore;
    use tpt_cerebrum_tsdb::TsdbConfig;
    use tpt_cerebrum_volumetric::VolumetricConfig;

    #[tokio::test]
    async fn test_core_creation() {
        // This test would require a running PostgreSQL instance
        // For now, just test that the types compile
        let _config = CoreConfig {
            database_url: "postgresql://localhost/test".to_string(),
            max_connections: 10,
            connectome_store: ConnectomeStore::new(),
            tsdb_config: TsdbConfig::default(),
            volumetric_config: VolumetricConfig::default(),
            audit_config: AuditConfig::default(),
            capability_verifier: CapabilityVerifier::new(RootKeyPair::generate()),
        };
    }

    #[tokio::test]
    async fn test_write_simulation_trajectories_roundtrip() {
        use tpt_cerebrum_tsdb::TimeSeriesDb;

        let dir = tempdir().unwrap();
        let tsdb = TimeSeriesDb::new(TsdbConfig {
            data_dir: dir.path().to_path_buf(),
            chunk_duration_ms: 100,
            ..Default::default()
        })
        .await
        .unwrap();

        let computed_at = OffsetDateTime::now_utc();
        // 2 neurons, 11 samples each (1.0 s @ 100 Hz), plus an LFP proxy of length 11.
        let traces = vec![
            (0..11).map(|i| (i as f32 * 0.1).sin()).collect::<Vec<f32>>(),
            (0..11).map(|i| (i as f32 * 0.2).cos()).collect::<Vec<f32>>(),
        ];
        let lfp: Vec<f32> = (0..11).map(|i| i as f32 * 0.01).collect();

        let (trajectory_key, lfp_key) = write_simulation_trajectories_to_tsdb(
            &tsdb,
            "subj1",
            "sim.run1",
            "run1",
            10.0,   // dt_ms -> 100 Hz
            1000.0, // duration_ms
            computed_at,
            &traces,
            Some(&lfp),
        )
        .unwrap();

        assert!(trajectory_key.contains("sim.run1.v.*"));
        assert!(lfp_key.contains("sim.run1.lfp"));

        // Round-trip: query both neuron channels and the LFP channel back.
        let start = computed_at - time::Duration::seconds(5);
        let end = computed_at + time::Duration::seconds(5);
        let result = tsdb
            .query(
                "subj1",
                "sim.run1",
                &[
                    "sim.run1.v.0".to_string(),
                    "sim.run1.v.1".to_string(),
                    "sim.run1.lfp".to_string(),
                ],
                start,
                end,
                false,
            )
            .await
            .unwrap();

        assert_eq!(result.channel_count(), 3);
        let (_, v0) = result.get_channel("sim.run1.v.0").unwrap();
        assert_eq!(v0.len(), 11);
        assert!((v0[3] - (0.3f32).sin()).abs() < 1e-3);
        let (_, lfp_back) = result.get_channel("sim.run1.lfp").unwrap();
        assert_eq!(lfp_back.len(), 11);
        assert!((lfp_back[5] - 0.05).abs() < 1e-3);
    }
}
