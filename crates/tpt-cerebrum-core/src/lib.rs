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
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, Transaction};
use thiserror::Error;
use tokio::sync::Semaphore;
use tracing::{debug, info, warn};
use uuid::Uuid;

use tpt_cerebrum_connectome_store::{ConnectomeStore, ConnectomeNode, ConnectomeEdge, NodeType, EdgeType, GraphMetrics, Subgraph};
use tpt_cerebrum_tsdb::{TimeSeriesDb, ChannelMetadata, QueryResult, TsdbConfig, CompressionType};
use tpt_cerebrum_volumetric::{VolumetricStore, VolumetricMetadata, VolumetricFormat, VolumetricConfig};

// Re-exported façade: every domain crate (`nexus`, `chronos`, `cytos`, ...)
// depends on `tpt-cerebrum-core` for the security primitives rather than
// pinning `capability`/`audit` independently, so the choke-point stays single.
pub use tpt_cerebrum_audit::{
    create_audit_event, query_fingerprint, AuditEvent, AuditLedger, AuditOutcome,
};
pub use tpt_cerebrum_capability::{
    Action, CapabilityToken, CapabilityVerifier, ResourceClass, Scope,
};

/// Errors for core data access operations
#[derive(Error, Debug)]
pub enum CoreError {
    #[error("Database error: {0}")]
    DatabaseError(#[from] sqlx::Error),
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
        let pool = PgPool::connect(&self.database_url).await?;
        sqlx::migrate!("./migrations").run(&pool).await?;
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
    // Semaphore for limiting concurrent operations
    operation_semaphore: Arc<Semaphore>,
}

/// Subject entity
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Subject {
    pub id: String,
    pub external_id: Option<String>,
    pub species: String,
    pub strain: Option<String>,
    pub sex: Option<String>,
    pub date_of_birth: Option<DateTime<Utc>>,
    pub genotype: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Session entity
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Session {
    pub id: String,
    pub subject_id: String,
    pub session_type: String,
    pub start_time: DateTime<Utc>,
    pub end_time: Option<DateTime<Utc>>,
    pub description: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Cohort entity
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Cohort {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Cohort membership
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct CohortMembership {
    pub cohort_id: String,
    pub subject_id: String,
    pub added_at: DateTime<Utc>,
    pub added_by: String,
}

/// Data class registry entry
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct DataClassRegistry {
    pub class_name: String,
    pub description: String,
    pub requires_irb: bool,
    pub retention_days: Option<i32>,
    pub created_at: DateTime<Utc>,
}

impl CerebrumCore {
    /// Create a new core data access layer
    pub async fn new(config: CoreConfig) -> Result<Self> {
        let pg_pool = PgPool::connect(&config.database_url).await?;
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
                token.effective_resource_class().as_str(), resource_class
            )).into());
        }

        // Check action is allowed
        let token_action = token.effective_action();
        let action_enum = Action::from_str(action);
        if !token_action_allows(&token_action, &action_enum) {
            return Err(CoreError::Unauthorized(format!(
                "Token action {:?} doesn't allow {:?}", token_action, action_enum
            )).into());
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
        self.verify_and_audit(token, "subject", "write", None, None, None, AuditOutcome::Success).await?;

        let mut tx = self.pg_pool.begin().await?;
        let subject = sqlx::query_as::<_, Subject>(
            r#"
            INSERT INTO subjects (id, external_id, species, strain, sex, date_of_birth, genotype, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
            RETURNING id, external_id, species, strain, sex, date_of_birth, genotype, created_at, updated_at
            "#,
        )
        .bind(&subject.id)
        .bind(&subject.external_id)
        .bind(&subject.species)
        .bind(&subject.strain)
        .bind(&subject.sex)
        .bind(subject.date_of_birth)
        .bind(&subject.genotype)
        .bind(subject.created_at)
        .bind(subject.updated_at)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        self.subject_cache.insert(subject.id.clone(), subject.clone());
        Ok(subject)
    }

    /// Get a subject by ID
    pub async fn get_subject(&self, token: &CapabilityToken, subject_id: &str) -> Result<Option<Subject>> {
        self.verify_and_audit(token, "subject", "read", None, Some(subject_id), None, AuditOutcome::Success).await?;

        // Check cache first
        if let Some(subject) = self.subject_cache.get(subject_id) {
            return Ok(Some(subject.clone()));
        }

        let subject = sqlx::query_as::<_, Subject>(
            "SELECT id, external_id, species, strain, sex, date_of_birth, genotype, created_at, updated_at FROM subjects WHERE id = $1",
        )
        .bind(subject_id)
        .fetch_optional(&self.pg_pool)
        .await?;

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
        self.verify_and_audit(token, "subject", "read", cohort_id, None, None, AuditOutcome::Success).await?;

        let subjects = if let Some(cohort) = cohort_id {
            sqlx::query_as::<_, Subject>(
                r#"
                SELECT s.id, s.external_id, s.species, s.strain, s.sex, s.date_of_birth, s.genotype, s.created_at, s.updated_at
                FROM subjects s
                JOIN cohort_memberships cm ON s.id = cm.subject_id
                WHERE cm.cohort_id = $1
                ORDER BY s.created_at DESC
                LIMIT $2 OFFSET $3
                "#,
            )
            .bind(cohort)
            .bind(limit)
            .bind(offset)
            .fetch_all(&self.pg_pool)
            .await?
        } else {
            sqlx::query_as::<_, Subject>(
                "SELECT id, external_id, species, strain, sex, date_of_birth, genotype, created_at, updated_at FROM subjects ORDER BY created_at DESC LIMIT $1 OFFSET $2",
            )
            .bind(limit)
            .bind(offset)
            .fetch_all(&self.pg_pool)
            .await?
        };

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
        self.verify_and_audit(token, "session", "write", None, Some(&session.subject_id), None, AuditOutcome::Success).await?;

        let mut tx = self.pg_pool.begin().await?;
        let session = sqlx::query_as::<_, Session>(
            r#"
            INSERT INTO sessions (id, subject_id, session_type, start_time, end_time, description, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            RETURNING id, subject_id, session_type, start_time, end_time, description, created_at, updated_at
            "#,
        )
        .bind(&session.id)
        .bind(&session.subject_id)
        .bind(&session.session_type)
        .bind(session.start_time)
        .bind(session.end_time)
        .bind(&session.description)
        .bind(session.created_at)
        .bind(session.updated_at)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        self.session_cache.insert(session.id.clone(), session.clone());
        Ok(session)
    }

    /// Get a session by ID
    pub async fn get_session(&self, token: &CapabilityToken, session_id: &str) -> Result<Option<Session>> {
        self.verify_and_audit(token, "session", "read", None, None, None, AuditOutcome::Success).await?;

        if let Some(session) = self.session_cache.get(session_id) {
            return Ok(Some(session.clone()));
        }

        let session = sqlx::query_as::<_, Session>(
            "SELECT id, subject_id, session_type, start_time, end_time, description, created_at, updated_at FROM sessions WHERE id = $1",
        )
        .bind(session_id)
        .fetch_optional(&self.pg_pool)
        .await?;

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
        self.verify_and_audit(token, "session", "read", None, Some(subject_id), None, AuditOutcome::Success).await?;

        let sessions = sqlx::query_as::<_, Session>(
            "SELECT id, subject_id, session_type, start_time, end_time, description, created_at, updated_at FROM sessions WHERE subject_id = $1 ORDER BY start_time DESC LIMIT $2 OFFSET $3",
        )
        .bind(subject_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&self.pg_pool)
        .await?;

        Ok(sessions)
    }

    // ========================================================================
    // Cohort management
    // ========================================================================

    /// Create a new cohort
    pub async fn create_cohort(
        &self,
        token: &CapabilityToken,
        cohort: Cohort,
    ) -> Result<Cohort> {
        self.verify_and_audit(token, "cohort", "write", None, None, None, AuditOutcome::Success).await?;

        let mut tx = self.pg_pool.begin().await?;
        let cohort = sqlx::query_as::<_, Cohort>(
            r#"
            INSERT INTO cohorts (id, name, description, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING id, name, description, created_at, updated_at
            "#,
        )
        .bind(&cohort.id)
        .bind(&cohort.name)
        .bind(&cohort.description)
        .bind(cohort.created_at)
        .bind(cohort.updated_at)
        .fetch_one(&mut *tx)
        .await?;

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
        self.verify_and_audit(token, "cohort", "write", Some(cohort_id), Some(subject_id), None, AuditOutcome::Success).await?;

        let membership = sqlx::query_as::<_, CohortMembership>(
            r#"
            INSERT INTO cohort_memberships (cohort_id, subject_id, added_at, added_by)
            VALUES ($1, $2, $3, $4)
            RETURNING cohort_id, subject_id, added_at, added_by
            "#,
        )
        .bind(cohort_id)
        .bind(subject_id)
        .bind(Utc::now())
        .bind(added_by)
        .fetch_one(&self.pg_pool)
        .await?;

        Ok(membership)
    }

    /// Get cohort members
    pub async fn get_cohort_members(
        &self,
        token: &CapabilityToken,
        cohort_id: &str,
    ) -> Result<Vec<Subject>> {
        self.verify_and_audit(token, "cohort", "read", Some(cohort_id), None, None, AuditOutcome::Success).await?;

        let subjects = sqlx::query_as::<_, Subject>(
            r#"
            SELECT s.id, s.external_id, s.species, s.strain, s.sex, s.date_of_birth, s.genotype, s.created_at, s.updated_at
            FROM subjects s
            JOIN cohort_memberships cm ON s.id = cm.subject_id
            WHERE cm.cohort_id = $1
            ORDER BY s.created_at DESC
            "#,
        )
        .bind(cohort_id)
        .fetch_all(&self.pg_pool)
        .await?;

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
        self.verify_and_audit(token, "data_class_registry", "write", None, None, None, AuditOutcome::Success).await?;

        let class = sqlx::query_as::<_, DataClassRegistry>(
            r#"
            INSERT INTO data_class_registry (class_name, description, requires_irb, retention_days, created_at)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING class_name, description, requires_irb, retention_days, created_at
            "#,
        )
        .bind(&class.class_name)
        .bind(&class.description)
        .bind(class.requires_irb)
        .bind(class.retention_days)
        .bind(class.created_at)
        .fetch_one(&self.pg_pool)
        .await?;

        Ok(class)
    }

    /// List data classes
    pub async fn list_data_classes(&self, token: &CapabilityToken) -> Result<Vec<DataClassRegistry>> {
        self.verify_and_audit(token, "data_class_registry", "read", None, None, None, AuditOutcome::Success).await?;

        let classes = sqlx::query_as::<_, DataClassRegistry>(
            "SELECT class_name, description, requires_irb, retention_days, created_at FROM data_class_registry ORDER BY class_name",
        )
        .fetch_all(&self.pg_pool)
        .await?;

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
        self.verify_and_audit(token, "structural_mri", "read", None, Some(subject_id), None, AuditOutcome::Success).await?;

        let metrics = self.config.connectome_store.compute_metrics()?;
        Ok(metrics)
    }

    /// Get functional connectome for a subject/session
    pub async fn get_functional_connectome(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
    ) -> Result<GraphMetrics> {
        self.verify_and_audit(token, "functional_mri", "read", None, Some(subject_id), None, AuditOutcome::Success).await?;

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
        self.verify_and_audit(token, "connectome", "query", None, None, Some(node_id), AuditOutcome::Success).await?;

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
        self.verify_and_audit(token, "connectome", "query", None, None, Some(node_id), AuditOutcome::Success).await?;

        let neighborhood = self.config.connectome_store.k_hop_neighborhood(node_id, k, edge_type)?;
        Ok(neighborhood)
    }

    /// Subgraph extraction
    pub async fn extract_subgraph(
        &self,
        token: &CapabilityToken,
        node_ids: &[String],
    ) -> Result<Subgraph> {
        self.verify_and_audit(token, "connectome", "query", None, None, None, AuditOutcome::Success).await?;

        let subgraph = self.config.connectome_store.extract_subgraph(node_ids)?;
        Ok(subgraph)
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
        self.verify_and_audit(token, "eeg_raw", "write", None, None, None, AuditOutcome::Success).await?;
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
        self.verify_and_audit(token, "eeg_raw", "write", None, Some(subject_id), None, AuditOutcome::Success).await?;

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
        start_time: DateTime<Utc>,
        end_time: DateTime<Utc>,
    ) -> Result<QueryResult> {
        self.verify_and_audit(token, "eeg_raw", "read", None, Some(subject_id), None, AuditOutcome::Success).await?;

        let result = self.tsdb.query(subject_id, session_id, channel_ids, start_time, end_time, false).await?;
        Ok(result)
    }

    /// Query aggregated time-series for dashboards
    pub async fn query_time_series_aggregate(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
        session_id: &str,
        channel_ids: &[String],
        start_time: DateTime<Utc>,
        end_time: DateTime<Utc>,
        window_ms: u64,
    ) -> Result<QueryResult> {
        self.verify_and_audit(token, "eeg_raw", "read", None, Some(subject_id), None, AuditOutcome::Success).await?;

        let result = self.tsdb.query_aggregate(subject_id, session_id, channel_ids, start_time, end_time, window_ms).await?;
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
        self.verify_and_audit(token, "structural_mri", "write", None, Some(subject_id), None, AuditOutcome::Success).await?;

        let metadata = self.volumetric.upload(subject_id, session_id, format, modality, file_path).await?;
        Ok(metadata)
    }

    /// Download volumetric data
    pub async fn download_volumetric(
        &self,
        token: &CapabilityToken,
        object_id: &str,
        dest_path: &Path,
    ) -> Result<()> {
        let metadata = self.volumetric.get_metadata(object_id)
            .ok_or_else(|| CoreError::NotFound(object_id.to_string()))?;

        self.verify_and_audit(token, "structural_mri", "read", None, Some(&metadata.subject_id), None, AuditOutcome::Success).await?;

        self.volumetric.download(object_id, dest_path).await
    }

    /// Convert volumetric to Zarr
    pub async fn convert_to_zarr(
        &self,
        token: &CapabilityToken,
        object_id: &str,
    ) -> Result<String> {
        let metadata = self.volumetric.get_metadata(object_id)
            .ok_or_else(|| CoreError::NotFound(object_id.to_string()))?;

        self.verify_and_audit(token, "structural_mri", "write", None, Some(&metadata.subject_id), None, AuditOutcome::Success).await?;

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
        let metadata = self.volumetric.get_metadata(object_id)
            .ok_or_else(|| CoreError::NotFound(object_id.to_string()))?;

        self.verify_and_audit(token, "structural_mri", "read", None, Some(&metadata.subject_id), None, AuditOutcome::Success).await?;

        let data = self.volumetric.read_subvolume(object_id, x_range, y_range, z_range).await?;
        Ok(data)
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
        self.verify_and_audit(token, "connectome", "query", None, None, Some(region_id), AuditOutcome::Success).await?;

        // Get region node
        let region = self.config.connectome_store.get_node(region_id)
            .ok_or_else(|| CoreError::NotFound(region_id.to_string()))?;

        // For now, return all nodes of target type in the same hemisphere
        // Full implementation would use spatial coordinates and atlas mapping
        let hemisphere = region.attributes.hemisphere.clone();
        let nodes = self.config.connectome_store.get_nodes_by_type(target_node_type);

        let filtered: Vec<_> = if let Some(hemi) = hemisphere {
            nodes.into_iter()
                .filter(|n| n.attributes.hemisphere == Some(hemi.clone()))
                .collect()
        } else {
            nodes
        };

        Ok(filtered)
    }

    /// Get graph metrics for a subject
    pub async fn get_graph_metrics(
        &self,
        token: &CapabilityToken,
        subject_id: &str,
    ) -> Result<GraphMetrics> {
        self.verify_and_audit(token, "connectome", "read", None, Some(subject_id), None, AuditOutcome::Success).await?;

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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use tpt_cerebrum_capability::{RootKeyPair, CapabilityVerifier, ResourceClass, Action, Scope};
    use tpt_cerebrum_connectome_store::ConnectomeStore;
    use tpt_cerebrum_tsdb::TsdbConfig;
    use tpt_cerebrum_volumetric::VolumetricConfig;
    use tpt_cerebrum_audit::AuditConfig;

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
}