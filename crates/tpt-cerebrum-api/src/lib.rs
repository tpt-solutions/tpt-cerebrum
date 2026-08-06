//! tpt-cerebrum-api: Unified API layer for tpt-cerebrum (Phase 1+)
//!
//! This crate provides:
//! - RESTful API endpoints for all domain modules
//! - Capability-token authentication middleware
//! - Audit logging integration
//! - Request/response types with OpenAPI documentation

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    middleware,
    response::{IntoResponse, Json},
    routing::{get, post},
    Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tower::ServiceBuilder;
use tower_http::{
    cors::{Any, CorsLayer},
    trace::TraceLayer,
};
use tracing::{error, info, warn};
use uuid::Uuid;

use tpt_cerebrum_core::{CerebrumCore, CapabilityToken, CoreError};
use tpt_cerebrum_capability::{CapabilityVerifier, ResourceClass, Action, Scope};
use tpt_cerebrum_audit::{AuditEvent, AuditLedger, AuditOutcome, create_audit_event, query_fingerprint};
use tpt_cerebrum_nexus::{NexusModule, TractographyConfig, FunctionalConnectivityConfig, TractographyResult, FunctionalConnectivityResult, GraphMetrics};
use tpt_cerebrum_chronos::{ChronosModule, SpikeSortingConfig, LfpAnalysisConfig, ErpConfig, SpikeSortingResult, LfpAnalysisResult, ErpResult};
use tpt_cerebrum_cytos::{CytosModule, ScRnaSeqData, SpatialTranscriptomicsData, SpatialFormat, CellAnnotationResult, CrossScaleTarget, CrossScaleResult};
use tpt_cerebrum_volumetric::{VolumetricStore, VolumetricMetadata, VolumetricFormat};
use tpt_cerebrum_tsdb::{TimeSeriesDb, ChannelMetadata, QueryResult, ChannelType};
use tpt_cerebrum_connectome_store::{ConnectomeStore, ConnectomeNode, ConnectomeEdge, NodeType, EdgeType, GraphMetrics as StoreGraphMetrics, Subgraph};
use tpt_cerebrum_federation::{FederatedAuditReconciler, ReconciliationReport};
use tpt_cerebrum_soma::{MockSomaClient, SomaClient, SomaCrossScaleQuery, SomaRequest, SomaResponse};

/// API configuration
#[derive(Debug, Clone)]
pub struct ApiConfig {
    pub addr: String,
    pub cors_origins: Vec<String>,
    pub request_timeout: Duration,
    pub max_body_size: usize,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            addr: "0.0.0.0:8080".to_string(),
            cors_origins: vec!["http://localhost:3000".to_string()],
            request_timeout: Duration::from_secs(30),
            max_body_size: 100 * 1024 * 1024, // 100MB
        }
    }
}

/// Shared application state
#[derive(Clone)]
pub struct AppState {
    pub core: Arc<CerebrumCore>,
    pub nexus: Arc<NexusModule>,
    pub chronos: Arc<ChronosModule>,
    pub cytos: Arc<CytosModule>,
    pub volumetric: Arc<VolumetricStore>,
    pub tsdb: Arc<TimeSeriesDb>,
    pub connectome_store: Arc<ConnectomeStore>,
    pub capability_verifier: Arc<CapabilityVerifier>,
    pub audit_ledger: Arc<AuditLedger>,
    /// `tpt-soma` interop client. Defaults to [`MockSomaClient`] (no server); swap for
    /// `HttpSomaClient` once a real `tpt-soma` partner server exists.
    pub soma_client: Arc<dyn SomaClient + Send + Sync>,
}

impl AppState {
    /// Construct an `AppState` with the default (mock) `tpt-soma` client.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        core: Arc<CerebrumCore>,
        nexus: Arc<NexusModule>,
        chronos: Arc<ChronosModule>,
        cytos: Arc<CytosModule>,
        volumetric: Arc<VolumetricStore>,
        tsdb: Arc<TimeSeriesDb>,
        connectome_store: Arc<ConnectomeStore>,
        capability_verifier: Arc<CapabilityVerifier>,
        audit_ledger: Arc<AuditLedger>,
    ) -> Self {
        Self {
            core,
            nexus,
            chronos,
            cytos,
            volumetric,
            tsdb,
            connectome_store,
            capability_verifier,
            audit_ledger,
            soma_client: Arc::new(MockSomaClient::default()),
        }
    }
}

/// Create the API router
pub fn create_router(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(state.core.config().cors_origins.clone().into_iter().map(|o| o.parse().unwrap()).collect::<Vec<_>>())
        .allow_methods(Any)
        .allow_headers(Any)
        .allow_credentials(true);

    Router::new()
        // Health check
        .route("/health", get(health_check))
        // Authentication
        .route("/auth/verify", post(verify_token))
        .route("/auth/issue", post(issue_token))
        // Subjects
        .route("/subjects", get(list_subjects).post(create_subject))
        .route("/subjects/:id", get(get_subject).put(update_subject).delete(delete_subject))
        .route("/subjects/:id/sessions", get(list_sessions))
        // Sessions
        .route("/sessions", post(create_session))
        .route("/sessions/:id", get(get_session).put(update_session).delete(delete_session))
        // Cohorts
        .route("/cohorts", get(list_cohorts).post(create_cohort))
        .route("/cohorts/:id", get(get_cohort).put(update_cohort).delete(delete_cohort))
        .route("/cohorts/:id/members", get(get_cohort_members).post(add_cohort_member))
        // Connectome (Nexus)
        .route("/connectome/structural/:subject_id", get(get_structural_connectome))
        .route("/connectome/functional/:subject_id/:session_id", get(get_functional_connectome))
        .route("/connectome/metrics/:subject_id", get(get_graph_metrics))
        .route("/connectome/neighbors/:node_id", get(query_neighbors))
        .route("/connectome/k-hop/:node_id", get(query_k_hop))
        .route("/connectome/subgraph", post(extract_subgraph))
        .route("/connectome/tractography", post(run_tractography))
        .route("/connectome/functional-connectivity", post(compute_functional_connectivity))
        // Electrophysiology (Chronos)
        .route("/ephys/ingest", post(ingest_ephys_data))
        .route("/ephys/spike-sorting/:subject_id/:session_id/:channel_id", get(run_spike_sorting))
        .route("/ephys/lfp/:subject_id/:session_id/:channel_id", get(run_lfp_analysis))
        .route("/ephys/erp/:subject_id/:session_id/:channel_id", post(extract_erp))
        .route("/ephys/cfc/:subject_id/:session_id", post(compute_cfc))
        .route("/ephys/synchrony/:subject_id/:session_id", get(compute_synchrony))
        // Cellular/Molecular (Cytos)
        .route("/cytos/scrnaseq", post(ingest_scrnaseq))
        .route("/cytos/spatial", post(ingest_spatial_transcriptomics))
        .route("/cytos/annotate/:subject_id/:session_id/:dataset_id", post(run_cell_annotation))
        .route("/cytos/map-atlas/:subject_id/:session_id/:dataset_id", post(map_to_atlas))
        .route("/cytos/cross-scale/:region_id", get(cross_scale_query))
        .route("/cytos/gene-expression", post(get_gene_expression))
        // Volumetric
        .route("/volumetric/upload", post(upload_volumetric))
        .route("/volumetric/:object_id", get(get_volumetric_metadata))
        .route("/volumetric/:object_id/download", get(download_volumetric))
        .route("/volumetric/:object_id/zarr", post(convert_to_zarr))
        .route("/volumetric/:object_id/subvolume", get(read_subvolume))
        .route("/volumetric/list/:subject_id", get(list_volumetric))
        // Time-series
        .route("/tsdb/channels", get(list_channels).post(register_channel))
        .route("/tsdb/write", post(write_time_series))
        .route("/tsdb/query", post(query_time_series))
        .route("/tsdb/query/aggregate", post(query_time_series_aggregate))
        // Data classes
        .route("/data-classes", get(list_data_classes).post(register_data_class))
        // Audit
        .route("/audit/query", post(query_audit))
        .route("/audit/integrity", get(check_audit_integrity))
        .route("/audit/report", post(generate_compliance_report))
        // Capability
        .route("/capability/verify", post(verify_capability))
        .route("/capability/attenuate", post(attenuate_token))
        // Federation (Phase 4 prep): audit-ledger reconciliation
        .route("/federation/reconcile", post(reconcile_federation))
        // tpt-soma interop (Phase 4 prep)
        .route("/soma/query", post(soma_query))
        // Metrics
        .route("/metrics", get(prometheus_metrics))
        .layer(middleware::from_fn_with_state(state.clone(), auth_middleware))
        .layer(ServiceBuilder::new().layer(TraceLayer::new_for_http()).layer(cors))
        .with_state(state)
}

/// Health check endpoint
async fn health_check() -> impl IntoResponse {
    Json(serde_json::json!({
        "status": "healthy",
        "timestamp": Utc::now(),
        "version": env!("CARGO_PKG_VERSION")
    }))
}

/// Authentication middleware
async fn auth_middleware(
    State(state): State<AppState>,
    headers: HeaderMap,
    mut request: axum::http::Request<axum::body::Body>,
    next: axum::middleware::Next,
) -> Result<axum::response::Response, StatusCode> {
    // Internal monitoring/health endpoints are reachable without a capability
    // token so the scheduled audit-integrity job and Prometheus scraper can poll
    // them. All data-plane routes still require a valid token.
    match request.uri().path() {
        "/health" | "/metrics" | "/audit/integrity" => {
            return Ok(next.run(request).await);
        }
        _ => {}
    }

    // Extract capability token from Authorization header
    let auth_header = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "));

    let token = match auth_header {
        Some(token_str) => {
            // Parse token (in practice, would deserialize from base64/JSON)
            match CapabilityToken::from_base64(token_str) {
                Ok(t) => t,
                Err(_) => {
                    log_denied(&state, "parse_error");
                    return Err(StatusCode::UNAUTHORIZED);
                }
            }
        }
        None => {
            log_denied(&state, "missing_token");
            return Err(StatusCode::UNAUTHORIZED);
        }
    };

    // Verify token
    if let Err(_) = state.capability_verifier.verify(&token) {
        log_denied(&state, "invalid_token");
        return Err(StatusCode::UNAUTHORIZED);
    }

    // Add token to request extensions
    request.extensions_mut().insert(token);

    Ok(next.run(request).await)
}

/// Extract token from request extensions
fn get_token(request: &axum::http::Request<axum::body::Body>) -> Option<CapabilityToken> {
    request.extensions().get::<CapabilityToken>().cloned()
}

/// Single choke-point audit write for a denied authentication attempt. Every
/// unauthorized query is recorded here (with a `denied` outcome) before the
/// 401 is returned, so the audit ledger is the authoritative record of access
/// attempts regardless of which endpoint was targeted.
fn log_denied(state: &AppState, reason: &str) {
    let _ = state.audit_ledger.append(
        "unknown".to_string(),
        "authentication".to_string(),
        format!("authenticate/{reason}"),
        None,
        None,
        None,
        "denied".to_string(),
    );
}

/// Verify token endpoint
async fn verify_token(
    State(state): State<AppState>,
    Json(payload): Json<VerifyTokenRequest>,
) -> Result<Json<VerifyTokenResponse>, ApiError> {
    let token = CapabilityToken::from_base64(&payload.token)?;
    state.capability_verifier.verify(&token)?;

    Ok(Json(VerifyTokenResponse {
        valid: true,
        subject: token.subject,
        resource_class: token.effective_resource_class().to_string(),
        action: format!("{:?}", token.effective_action()),
        expires_at: token.expiry,
    }))
}

/// Issue token endpoint (admin only)
async fn issue_token(
    State(state): State<AppState>,
    Json(payload): Json<IssueTokenRequest>,
) -> Result<Json<IssueTokenResponse>, ApiError> {
    // In practice, would verify admin capability
    let token = state.capability_verifier.issue_token(
        &payload.subject,
        ResourceClass::from_str(&payload.resource_class),
        Action::from_str(&payload.action),
        Scope {
            cohort: payload.cohort,
            subject: payload.subject_id,
            dataset: None,
        },
        payload.expiry_hours,
    )?;

    Ok(Json(IssueTokenResponse {
        token: token.to_base64()?,
        expires_at: token.expiry,
    }))
}

// ========================================================================
// Subject endpoints
// ========================================================================

async fn list_subjects(
    State(state): State<AppState>,
    Query(params): Query<ListSubjectsParams>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<SubjectResponse>>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let subjects = state.core.list_subjects(&token, params.cohort_id.as_deref(), params.limit, params.offset).await?;
    Ok(Json(subjects.into_iter().map(Into::into).collect()))
}

async fn create_subject(
    State(state): State<AppState>,
    Json(payload): Json<CreateSubjectRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<SubjectResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let subject = tpt_cerebrum_core::Subject {
        id: Uuid::new_v4().to_string(),
        external_id: payload.external_id,
        species: payload.species,
        strain: payload.strain,
        sex: payload.sex,
        date_of_birth: payload.date_of_birth,
        genotype: payload.genotype,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let created = state.core.create_subject(&token, subject).await?;
    Ok(Json(created.into()))
}

async fn get_subject(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<SubjectResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let subject = state.core.get_subject(&token, &id).await?
        .ok_or(ApiError::NotFound("Subject not found".to_string()))?;
    Ok(Json(subject.into()))
}

async fn update_subject(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(payload): Json<UpdateSubjectRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<SubjectResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let mut subject = state.core.get_subject(&token, &id).await?
        .ok_or(ApiError::NotFound("Subject not found".to_string()))?;

    if let Some(v) = payload.external_id { subject.external_id = Some(v); }
    if let Some(v) = payload.species { subject.species = v; }
    if let Some(v) = payload.strain { subject.strain = Some(v); }
    if let Some(v) = payload.sex { subject.sex = Some(v); }
    if let Some(v) = payload.date_of_birth { subject.date_of_birth = Some(v); }
    if let Some(v) = payload.genotype { subject.genotype = Some(v); }
    subject.updated_at = Utc::now();

    // In practice, would update in database
    Ok(Json(subject.into()))
}

async fn delete_subject(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<StatusCode, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    // In practice, would delete from database
    Ok(StatusCode::NO_CONTENT)
}

async fn list_sessions(
    State(state): State<AppState>,
    Path(subject_id): Path<String>,
    Query(params): Query<ListSessionsParams>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<SessionResponse>>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let sessions = state.core.list_sessions(&token, &subject_id, params.limit, params.offset).await?;
    Ok(Json(sessions.into_iter().map(Into::into).collect()))
}

// ========================================================================
// Session endpoints
// ========================================================================

async fn create_session(
    State(state): State<AppState>,
    Json(payload): Json<CreateSessionRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<SessionResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let session = tpt_cerebrum_core::Session {
        id: Uuid::new_v4().to_string(),
        subject_id: payload.subject_id,
        session_type: payload.session_type,
        start_time: payload.start_time,
        end_time: payload.end_time,
        description: payload.description,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let created = state.core.create_session(&token, session).await?;
    Ok(Json(created.into()))
}

async fn get_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<SessionResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let session = state.core.get_session(&token, &id).await?
        .ok_or(ApiError::NotFound("Session not found".to_string()))?;
    Ok(Json(session.into()))
}

async fn update_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(payload): Json<UpdateSessionRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<SessionResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    // In practice, would update in database
    Ok(Json(SessionResponse::default()))
}

async fn delete_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<StatusCode, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    Ok(StatusCode::NO_CONTENT)
}

// ========================================================================
// Cohort endpoints
// ========================================================================

async fn list_cohorts(
    State(state): State<AppState>,
    Query(params): Query<ListCohortsParams>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<CohortResponse>>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    // In practice, would query database
    Ok(Json(vec![]))
}

async fn create_cohort(
    State(state): State<AppState>,
    Json(payload): Json<CreateCohortRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<CohortResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let cohort = tpt_cerebrum_core::Cohort {
        id: Uuid::new_v4().to_string(),
        name: payload.name,
        description: payload.description,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let created = state.core.create_cohort(&token, cohort).await?;
    Ok(Json(created.into()))
}

async fn get_cohort(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<CohortResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    // In practice, would query database
    Ok(Json(CohortResponse::default()))
}

async fn update_cohort(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(payload): Json<UpdateCohortRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<CohortResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    Ok(Json(CohortResponse::default()))
}

async fn delete_cohort(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<StatusCode, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_cohort_members(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<SubjectResponse>>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let subjects = state.core.get_cohort_members(&token, &id).await?;
    Ok(Json(subjects.into_iter().map(Into::into).collect()))
}

async fn add_cohort_member(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(payload): Json<AddCohortMemberRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<CohortMembershipResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let membership = state.core.add_subject_to_cohort(&token, &id, &payload.subject_id, &payload.added_by).await?;
    Ok(Json(membership.into()))
}

// ========================================================================
// Connectome (Nexus) endpoints
// ========================================================================

async fn get_structural_connectome(
    State(state): State<AppState>,
    Path(subject_id): Path<String>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<GraphMetricsResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let metrics = state.nexus.get_structural_connectome(&token, &subject_id).await?;
    Ok(Json(metrics.into()))
}

async fn get_functional_connectome(
    State(state): State<AppState>,
    Path((subject_id, session_id)): Path<(String, String)>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<GraphMetricsResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let metrics = state.nexus.get_functional_connectome(&token, &subject_id, &session_id).await?;
    Ok(Json(metrics.into()))
}

async fn get_graph_metrics(
    State(state): State<AppState>,
    Path(subject_id): Path<String>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<GraphMetricsResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let metrics = state.nexus.compute_graph_metrics(&token, &subject_id).await?;
    Ok(Json(metrics.into()))
}

async fn query_neighbors(
    State(state): State<AppState>,
    Path(node_id): Path<String>,
    Query(params): Query<QueryNeighborsParams>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<NeighborResponse>>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let neighbors = state.nexus.query_neighbors(&token, &node_id, params.edge_type).await?;
    Ok(Json(neighbors.into_iter().map(Into::into).collect()))
}

async fn query_k_hop(
    State(state): State<AppState>,
    Path(node_id): Path<String>,
    Query(params): Query<QueryKHopParams>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<ConnectomeNodeResponse>>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let neighborhood = state.nexus.query_k_hop(&token, &node_id, params.k, params.edge_type).await?;
    Ok(Json(neighborhood.into_iter().map(Into::into).collect()))
}

async fn extract_subgraph(
    State(state): State<AppState>,
    Json(payload): Json<ExtractSubgraphRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<SubgraphResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let subgraph = state.nexus.extract_subgraph(&token, &payload.node_ids).await?;
    Ok(Json(subgraph.into()))
}

async fn run_tractography(
    State(state): State<AppState>,
    Json(payload): Json<RunTractographyRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<TractographyResultResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let result = state.nexus.run_tractography(
        &token,
        &payload.subject_id,
        &payload.session_id,
        &payload.dwi_path,
        &payload.output_dir,
    ).await?;
    Ok(Json(result.into()))
}

async fn compute_functional_connectivity(
    State(state): State<AppState>,
    Json(payload): Json<ComputeFcRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<FunctionalConnectivityResultResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    // In practice, would load fMRI data from volumetric store
    let fmri_data = nalgebra::DMatrix::zeros(payload.n_timepoints, payload.n_regions);
    let result = state.nexus.compute_functional_connectivity(
        &token,
        &payload.subject_id,
        &payload.session_id,
        &fmri_data,
        &payload.region_labels,
    ).await?;
    Ok(Json(result.into()))
}

// ========================================================================
// Electrophysiology (Chronos) endpoints
// ========================================================================

async fn ingest_ephys_data(
    State(state): State<AppState>,
    Json(payload): Json<IngestEphysRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<StatusCode, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    // Convert payload to channel configs and sample packets
    let channel_configs: Vec<tpt_cerebrum_stream::ChannelConfig> = payload.channels.into_iter().map(Into::into).collect();
    let sample_data: Vec<tpt_cerebrum_stream::SamplePacket> = payload.samples.into_iter().map(Into::into).collect();
    
    state.chronos.ingest_ephys_data(
        &token,
        &payload.subject_id,
        &payload.session_id,
        channel_configs,
        &sample_data,
    ).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn run_spike_sorting(
    State(state): State<AppState>,
    Path((subject_id, session_id, channel_id)): Path<(String, String, String)>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<SpikeSortingResultResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let result = state.chronos.run_spike_sorting(&token, &subject_id, &session_id, &channel_id).await?;
    Ok(Json(result.into()))
}

async fn run_lfp_analysis(
    State(state): State<AppState>,
    Path((subject_id, session_id, channel_id)): Path<(String, String, String)>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<LfpAnalysisResultResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let result = state.chronos.run_lfp_analysis(&token, &subject_id, &session_id, &channel_id).await?;
    Ok(Json(result.into()))
}

async fn extract_erp(
    State(state): State<AppState>,
    Path((subject_id, session_id, channel_id)): Path<(String, String, String)>,
    Json(payload): Json<ExtractErpRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<ErpResultResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let result = state.chronos.extract_erp(
        &token,
        &subject_id,
        &session_id,
        &channel_id,
        &payload.event_timestamps,
        &payload.condition,
    ).await?;
    Ok(Json(result.into()))
}

async fn compute_cfc(
    State(state): State<AppState>,
    Path((subject_id, session_id)): Path<(String, String)>,
    Json(payload): Json<ComputeCfcRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<PhaseAmplitudeCouplingResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let result = state.chronos.compute_cfc(
        &token,
        &subject_id,
        &session_id,
        &payload.phase_channel,
        &payload.amp_channel,
        payload.phase_band,
        payload.amp_band,
    ).await?;
    Ok(Json(result.into()))
}

async fn compute_synchrony(
    State(state): State<AppState>,
    Path((subject_id, session_id)): Path<(String, String)>,
    Query(params): Query<ComputeSynchronyParams>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let result = state.chronos.compute_synchrony(&token, &subject_id, &session_id, &params.channel_ids).await?;
    Ok(Json(serde_json::to_value(result)?))
}

// ========================================================================
// Cellular/Molecular (Cytos) endpoints
// ========================================================================

async fn ingest_scrnaseq(
    State(state): State<AppState>,
    Json(payload): Json<IngestScRnaSeqRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<ScRnaSeqDataResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let result = state.cytos.ingest_scrnaseq(
        &token,
        &payload.subject_id,
        &payload.session_id,
        &payload.file_path,
    ).await?;
    Ok(Json(result.into()))
}

async fn ingest_spatial_transcriptomics(
    State(state): State<AppState>,
    Json(payload): Json<IngestSpatialRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<SpatialTranscriptomicsDataResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let result = state.cytos.ingest_spatial_transcriptomics(
        &token,
        &payload.subject_id,
        &payload.session_id,
        &payload.file_path,
        payload.format,
    ).await?;
    Ok(Json(result.into()))
}

async fn run_cell_annotation(
    State(state): State<AppState>,
    Path((subject_id, session_id, dataset_id)): Path<(String, String, String)>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<CellAnnotationResultResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let result = state.cytos.run_cell_annotation(&token, &subject_id, &session_id, &dataset_id).await?;
    Ok(Json(result.into()))
}

async fn map_to_atlas(
    State(state): State<AppState>,
    Path((subject_id, session_id, dataset_id)): Path<(String, String, String)>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<StatusCode, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    state.cytos.map_to_atlas(&token, &subject_id, &session_id, &dataset_id).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn cross_scale_query(
    State(state): State<AppState>,
    Path(region_id): Path<String>,
    Query(params): Query<CrossScaleQueryParams>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<CrossScaleResultResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let result = state.cytos.cross_scale_query(&token, &region_id, params.target).await?;
    Ok(Json(result.into()))
}

async fn get_gene_expression(
    State(state): State<AppState>,
    Json(payload): Json<GetGeneExpressionRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let result = state.cytos.get_gene_expression(
        &token,
        &payload.subject_id,
        &payload.region_id,
        &payload.cell_type,
        &payload.gene_symbols,
    ).await?;
    Ok(Json(serde_json::to_value(result)?))
}

// ========================================================================
// Volumetric endpoints
// ========================================================================

async fn upload_volumetric(
    State(state): State<AppState>,
    Json(payload): Json<UploadVolumetricRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<VolumetricMetadataResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let metadata = state.core.upload_volumetric(
        &token,
        &payload.subject_id,
        &payload.session_id,
        payload.format,
        &payload.modality,
        &payload.file_path,
    ).await?;
    Ok(Json(metadata.into()))
}

async fn get_volumetric_metadata(
    State(state): State<AppState>,
    Path(object_id): Path<String>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<VolumetricMetadataResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let metadata = state.volumetric.get_metadata(&object_id)
        .ok_or(ApiError::NotFound("Volumetric object not found".to_string()))?;
    Ok(Json(metadata.into()))
}

async fn download_volumetric(
    State(state): State<AppState>,
    Path(object_id): Path<String>,
    Query(params): Query<DownloadVolumetricParams>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<axum::response::Response, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let metadata = state.volumetric.get_metadata(&object_id)
        .ok_or(ApiError::NotFound("Volumetric object not found".to_string()))?;
    
    // Verify capability
    state.core.verify_and_audit(
        &token,
        "structural_mri",
        "read",
        None,
        Some(&metadata.subject_id),
        None,
        AuditOutcome::Success,
    ).await?;

    // In practice, would stream the file
    Ok(StatusCode::OK.into_response())
}

async fn convert_to_zarr(
    State(state): State<AppState>,
    Path(object_id): Path<String>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<ConvertToZarrResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let zarr_id = state.core.convert_to_zarr(&token, &object_id).await?;
    Ok(Json(ConvertToZarrResponse { zarr_id }))
}

async fn read_subvolume(
    State(state): State<AppState>,
    Path(object_id): Path<String>,
    Query(params): Query<ReadSubvolumeParams>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<SubvolumeResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let data = state.core.read_subvolume(
        &token,
        &object_id,
        params.x_range,
        params.y_range,
        params.z_range,
    ).await?;
    Ok(Json(SubvolumeResponse { data }))
}

async fn list_volumetric(
    State(state): State<AppState>,
    Path(subject_id): Path<String>,
    Query(params): Query<ListVolumetricParams>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<VolumetricMetadataResponse>>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let objects = state.volumetric.list_objects(&subject_id, params.session_id.as_deref());
    Ok(Json(objects.into_iter().map(Into::into).collect()))
}

// ========================================================================
// Time-series endpoints
// ========================================================================

async fn list_channels(
    State(state): State<AppState>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<ChannelMetadataResponse>>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let channels = state.tsdb.list_channels();
    Ok(Json(channels.into_iter().map(Into::into).collect()))
}

async fn register_channel(
    State(state): State<AppState>,
    Json(payload): Json<RegisterChannelRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<StatusCode, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    state.core.register_channel(&token, payload.into()).await?;
    Ok(StatusCode::CREATED)
}

async fn write_time_series(
    State(state): State<AppState>,
    Json(payload): Json<WriteTimeSeriesRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<StatusCode, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    state.core.write_time_series(
        &token,
        &payload.subject_id,
        &payload.session_id,
        &payload.channel_id,
        &payload.timestamps,
        &payload.values,
    ).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn query_time_series(
    State(state): State<AppState>,
    Json(payload): Json<QueryTimeSeriesRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<QueryResultResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let result = state.core.query_time_series(
        &token,
        &payload.subject_id,
        &payload.session_id,
        &payload.channel_ids,
        payload.start_time,
        payload.end_time,
    ).await?;
    Ok(Json(result.into()))
}

async fn query_time_series_aggregate(
    State(state): State<AppState>,
    Json(payload): Json<QueryTimeSeriesAggregateRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<QueryResultResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let result = state.core.query_time_series_aggregate(
        &token,
        &payload.subject_id,
        &payload.session_id,
        &payload.channel_ids,
        payload.start_time,
        payload.end_time,
        payload.window_ms,
    ).await?;
    Ok(Json(result.into()))
}

// ========================================================================
// Data class endpoints
// ========================================================================

async fn list_data_classes(
    State(state): State<AppState>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<DataClassRegistryResponse>>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let classes = state.core.list_data_classes(&token).await?;
    Ok(Json(classes.into_iter().map(Into::into).collect()))
}

async fn register_data_class(
    State(state): State<AppState>,
    Json(payload): Json<RegisterDataClassRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<DataClassRegistryResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let class = tpt_cerebrum_core::DataClassRegistry {
        class_name: payload.class_name,
        description: payload.description,
        requires_irb: payload.requires_irb,
        retention_days: payload.retention_days,
        created_at: Utc::now(),
    };
    let created = state.core.register_data_class(&token, class).await?;
    Ok(Json(created.into()))
}

// ========================================================================
// Audit endpoints
// ========================================================================

async fn query_audit(
    State(state): State<AppState>,
    Json(payload): Json<QueryAuditRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<Vec<AuditEventResponse>>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    // In practice, would query audit ledger
    Ok(Json(vec![]))
}

async fn check_audit_integrity(
    State(state): State<AppState>,
    _request: axum::http::Request<axum::body::Body>,
) -> Result<Json<AuditIntegrityResponse>, ApiError> {
    let valid = state.audit_ledger.verify_chain().await?;
    if valid {
        Ok(Json(AuditIntegrityResponse { valid }))
    } else {
        // Surface a 500 so monitoring (curl -f / alertmanager) flags a broken chain.
        Err(ApiError::Internal("audit ledger integrity violation".to_string()))
    }
}

async fn generate_compliance_report(
    State(state): State<AppState>,
    Json(payload): Json<GenerateComplianceReportRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<ComplianceReportResponse>, ApiError> {
    let token = get_token(&request).ok_or(ApiError::Unauthorized)?;
    let report = state.audit_ledger.generate_compliance_report(
        payload.subject_id.as_deref(),
        payload.cohort_id.as_deref(),
        payload.start_time,
        payload.end_time,
    ).await?;
    Ok(Json(report.into()))
}

// ========================================================================
// Capability endpoints
// ========================================================================

async fn verify_capability(
    State(state): State<AppState>,
    Json(payload): Json<VerifyCapabilityRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<VerifyCapabilityResponse>, ApiError> {
    let token = CapabilityToken::from_base64(&payload.token)?;
    let result = state.capability_verifier.verify(&token);
    Ok(Json(VerifyCapabilityResponse {
        valid: result.is_ok(),
        error: result.err().map(|e| e.to_string()),
    }))
}

async fn attenuate_token(
    State(state): State<AppState>,
    Json(payload): Json<AttenuateTokenRequest>,
    request: axum::http::Request<axum::body::Body>,
) -> Result<Json<AttenuateTokenResponse>, ApiError> {
    let token = CapabilityToken::from_base64(&payload.token)?;
    let attenuated = state.capability_verifier.attenuate(
        &token,
        ResourceClass::from_str(&payload.resource_class),
        Action::from_str(&payload.action),
        Scope {
            cohort: payload.cohort,
            subject: payload.subject,
            dataset: payload.dataset,
        },
    )?;
    Ok(Json(AttenuateTokenResponse {
        token: attenuated.to_base64()?,
    }))
}

// ========================================================================
// Federation endpoints (Phase 4 prep)
// ========================================================================

async fn reconcile_federation(
    State(_state): State<AppState>,
    Json(payload): Json<FederationReconcileRequest>,
) -> Result<Json<ReconciliationReport>, ApiError> {
    // Parse the two JSONL exports into event vectors, then run the sled-free
    // reconciliation (the same logic `FederatedAuditReconciler::reconcile` uses
    // against on-disk ledgers). Each line is an `AuditEvent` (the format
    // `AuditLedger` exports via `export_jsonl`).
    let local = parse_jsonl_ledger(&payload.local_ledger_jsonl)
        .map_err(|e| ApiError::BadRequest(format!("invalid local ledger JSONL: {e}")))?;
    let central = parse_jsonl_ledger(&payload.central_ledger_jsonl)
        .map_err(|e| ApiError::BadRequest(format!("invalid central ledger JSONL: {e}")))?;

    let report = FederatedAuditReconciler::reconcile_events(&local, &central);
    Ok(Json(report))
}

/// Parse a JSONL string (one `AuditEvent` per line) into a vector of events.
fn parse_jsonl_ledger(jsonl: &str) -> std::result::Result<Vec<AuditEvent>, serde_json::Error> {
    let mut events = Vec::new();
    for line in jsonl.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        events.push(serde_json::from_str::<AuditEvent>(trimmed)?);
    }
    Ok(events)
}

// ========================================================================
// tpt-soma interop endpoints (Phase 4 prep)
// ========================================================================

async fn soma_query(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<SomaQueryRequest>,
) -> Result<Json<SomaResponse>, ApiError> {
    // Capability token as bearer credential (same scheme as the rest of the API).
    let token_str = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "));
    let token = match token_str {
        Some(s) => CapabilityToken::from_base64(s)?,
        None => return Err(ApiError::Unauthorized),
    };

    let req = SomaRequest {
        subject: payload.subject,
        session: payload.session,
        cross_scale_query: payload.cross_scale_query,
        simulation: payload.simulation,
    };

    let resp = state.soma_client.query(&token, req).await?;
    Ok(Json(resp))
}

// ========================================================================
// Metrics endpoint
// ========================================================================

async fn prometheus_metrics(
    State(state): State<AppState>,
) -> impl IntoResponse {
    // In practice, would use prometheus crate to gather metrics
    let metrics = format!(
        "# HELP tpt_cerebrum_uptime_seconds Uptime in seconds\n\
         # TYPE tpt_cerebrum_uptime_seconds gauge\n\
         tpt_cerebrum_uptime_seconds {}\n\
         # HELP tpt_cerebrum_requests_total Total requests\n\
         # TYPE tpt_cerebrum_requests_total counter\n\
         tpt_cerebrum_requests_total 0\n",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    );
    axum::response::Response::builder()
        .header("Content-Type", "text/plain; version=0.0.4")
        .body(metrics)
        .unwrap()
}

// ========================================================================
// Request/Response types
// ========================================================================

#[derive(Debug, Deserialize)]
struct VerifyTokenRequest {
    token: String,
}

#[derive(Debug, Serialize)]
struct VerifyTokenResponse {
    valid: bool,
    subject: String,
    resource_class: String,
    action: String,
    expires_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct IssueTokenRequest {
    subject: String,
    resource_class: String,
    action: String,
    cohort: Option<String>,
    subject_id: Option<String>,
    expiry_hours: u64,
}

#[derive(Debug, Serialize)]
struct IssueTokenResponse {
    token: String,
    expires_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct ListSubjectsParams {
    cohort_id: Option<String>,
    limit: i64,
    offset: i64,
}

#[derive(Debug, Deserialize)]
struct CreateSubjectRequest {
    external_id: Option<String>,
    species: String,
    strain: Option<String>,
    sex: Option<String>,
    date_of_birth: Option<DateTime<Utc>>,
    genotype: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpdateSubjectRequest {
    external_id: Option<String>,
    species: Option<String>,
    strain: Option<String>,
    sex: Option<String>,
    date_of_birth: Option<DateTime<Utc>>,
    genotype: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ListSessionsParams {
    limit: i64,
    offset: i64,
}

#[derive(Debug, Deserialize)]
struct CreateSessionRequest {
    subject_id: String,
    session_type: String,
    start_time: DateTime<Utc>,
    end_time: Option<DateTime<Utc>>,
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpdateSessionRequest {
    session_type: Option<String>,
    start_time: Option<DateTime<Utc>>,
    end_time: Option<DateTime<Utc>>,
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ListCohortsParams {
    limit: i64,
    offset: i64,
}

#[derive(Debug, Deserialize)]
struct CreateCohortRequest {
    name: String,
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpdateCohortRequest {
    name: Option<String>,
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AddCohortMemberRequest {
    subject_id: String,
    added_by: String,
}

#[derive(Debug, Deserialize)]
struct QueryNeighborsParams {
    edge_type: Option<EdgeType>,
}

#[derive(Debug, Deserialize)]
struct QueryKHopParams {
    k: usize,
    edge_type: Option<EdgeType>,
}

#[derive(Debug, Deserialize)]
struct ExtractSubgraphRequest {
    node_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RunTractographyRequest {
    subject_id: String,
    session_id: String,
    dwi_path: String,
    output_dir: String,
}

#[derive(Debug, Deserialize)]
struct ComputeFcRequest {
    subject_id: String,
    session_id: String,
    n_timepoints: usize,
    n_regions: usize,
    region_labels: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct IngestEphysRequest {
    subject_id: String,
    session_id: String,
    channels: Vec<ChannelConfigRequest>,
    samples: Vec<SamplePacketRequest>,
}

#[derive(Debug, Deserialize)]
struct ChannelConfigRequest {
    channel_id: u16,
    sample_rate: u32,
    gain: f32,
    offset: f32,
    unit: String,
    enabled: bool,
}

#[derive(Debug, Deserialize)]
struct SamplePacketRequest {
    timestamp_ns: u64,
    channel_id: u16,
    sample: i32,
    flags: u16,
}

#[derive(Debug, Deserialize)]
struct ExtractErpRequest {
    event_timestamps: Vec<i64>,
    condition: String,
}

#[derive(Debug, Deserialize)]
struct ComputeCfcRequest {
    phase_channel: String,
    amp_channel: String,
    phase_band: (f32, f32),
    amp_band: (f32, f32),
}

#[derive(Debug, Deserialize)]
struct ComputeSynchronyParams {
    channel_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct IngestScRnaSeqRequest {
    subject_id: String,
    session_id: String,
    file_path: String,
}

#[derive(Debug, Deserialize)]
struct IngestSpatialRequest {
    subject_id: String,
    session_id: String,
    file_path: String,
    format: SpatialFormat,
}

#[derive(Debug, Deserialize)]
struct CrossScaleQueryParams {
    target: CrossScaleTarget,
}

#[derive(Debug, Deserialize)]
struct GetGeneExpressionRequest {
    subject_id: String,
    region_id: String,
    cell_type: String,
    gene_symbols: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct UploadVolumetricRequest {
    subject_id: String,
    session_id: String,
    format: VolumetricFormat,
    modality: String,
    file_path: String,
}

#[derive(Debug, Deserialize)]
struct DownloadVolumetricParams {
    // Optional: range requests
}

#[derive(Debug, Deserialize)]
struct ReadSubvolumeParams {
    x_range: (usize, usize),
    y_range: (usize, usize),
    z_range: (usize, usize),
}

#[derive(Debug, Deserialize)]
struct ListVolumetricParams {
    session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RegisterChannelRequest {
    id: String,
    name: String,
    unit: String,
    sample_rate: f64,
    montage: Option<String>,
    location: Option<[f32; 3]>,
    channel_type: ChannelType,
    custom: std::collections::HashMap<String, String>,
}

impl From<RegisterChannelRequest> for ChannelMetadata {
    fn from(req: RegisterChannelRequest) -> Self {
        Self {
            id: req.id,
            name: req.name,
            unit: req.unit,
            sample_rate: req.sample_rate,
            montage: req.montage,
            location: req.location,
            channel_type: req.channel_type,
            custom: req.custom,
        }
    }
}

#[derive(Debug, Deserialize)]
struct WriteTimeSeriesRequest {
    subject_id: String,
    session_id: String,
    channel_id: String,
    timestamps: Vec<i64>,
    values: Vec<f32>,
}

#[derive(Debug, Deserialize)]
struct QueryTimeSeriesRequest {
    subject_id: String,
    session_id: String,
    channel_ids: Vec<String>,
    start_time: DateTime<Utc>,
    end_time: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct QueryTimeSeriesAggregateRequest {
    subject_id: String,
    session_id: String,
    channel_ids: Vec<String>,
    start_time: DateTime<Utc>,
    end_time: DateTime<Utc>,
    window_ms: u64,
}

#[derive(Debug, Deserialize)]
struct RegisterDataClassRequest {
    class_name: String,
    description: String,
    requires_irb: bool,
    retention_days: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct QueryAuditRequest {
    actor: Option<String>,
    resource_class: Option<String>,
    action: Option<String>,
    subject_id: Option<String>,
    cohort_id: Option<String>,
    start_time: DateTime<Utc>,
    end_time: DateTime<Utc>,
    limit: usize,
}

#[derive(Debug, Deserialize)]
struct GenerateComplianceReportRequest {
    subject_id: Option<String>,
    cohort_id: Option<String>,
    start_time: DateTime<Utc>,
    end_time: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct VerifyCapabilityRequest {
    token: String,
}

#[derive(Debug, Serialize)]
struct VerifyCapabilityResponse {
    valid: bool,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AttenuateTokenRequest {
    token: String,
    resource_class: String,
    action: String,
    cohort: Option<String>,
    subject: Option<String>,
    dataset: Option<String>,
}

#[derive(Debug, Serialize)]
struct AttenuateTokenResponse {
    token: String,
}

// Federation (Phase 4 prep) request types
#[derive(Debug, Deserialize)]
struct FederationReconcileRequest {
    /// JSONL export of the local (partner-site) audit ledger.
    local_ledger_jsonl: String,
    /// JSONL export of the central audit ledger.
    central_ledger_jsonl: String,
}

// tpt-soma interop (Phase 4 prep) request types
#[derive(Debug, Deserialize)]
struct SomaQueryRequest {
    subject: String,
    session: Option<String>,
    cross_scale_query: Option<SomaCrossScaleQuery>,
    simulation: Option<std::collections::HashMap<String, f64>>,
}

// Response types
#[derive(Debug, Serialize)]
struct SubjectResponse {
    id: String,
    external_id: Option<String>,
    species: String,
    strain: Option<String>,
    sex: Option<String>,
    date_of_birth: Option<DateTime<Utc>>,
    genotype: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<tpt_cerebrum_core::Subject> for SubjectResponse {
    fn from(s: tpt_cerebrum_core::Subject) -> Self {
        Self {
            id: s.id,
            external_id: s.external_id,
            species: s.species,
            strain: s.strain,
            sex: s.sex,
            date_of_birth: s.date_of_birth,
            genotype: s.genotype,
            created_at: s.created_at,
            updated_at: s.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct SessionResponse {
    id: String,
    subject_id: String,
    session_type: String,
    start_time: DateTime<Utc>,
    end_time: Option<DateTime<Utc>>,
    description: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl Default for SessionResponse {
    fn default() -> Self {
        Self {
            id: String::new(),
            subject_id: String::new(),
            session_type: String::new(),
            start_time: Utc::now(),
            end_time: None,
            description: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }
}

impl From<tpt_cerebrum_core::Session> for SessionResponse {
    fn from(s: tpt_cerebrum_core::Session) -> Self {
        Self {
            id: s.id,
            subject_id: s.subject_id,
            session_type: s.session_type,
            start_time: s.start_time,
            end_time: s.end_time,
            description: s.description,
            created_at: s.created_at,
            updated_at: s.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct CohortResponse {
    id: String,
    name: String,
    description: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl Default for CohortResponse {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            description: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }
}

impl From<tpt_cerebrum_core::Cohort> for CohortResponse {
    fn from(c: tpt_cerebrum_core::Cohort) -> Self {
        Self {
            id: c.id,
            name: c.name,
            description: c.description,
            created_at: c.created_at,
            updated_at: c.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct CohortMembershipResponse {
    cohort_id: String,
    subject_id: String,
    added_at: DateTime<Utc>,
    added_by: String,
}

impl From<tpt_cerebrum_core::CohortMembership> for CohortMembershipResponse {
    fn from(m: tpt_cerebrum_core::CohortMembership) -> Self {
        Self {
            cohort_id: m.cohort_id,
            subject_id: m.subject_id,
            added_at: m.added_at,
            added_by: m.added_by,
        }
    }
}

#[derive(Debug, Serialize)]
struct GraphMetricsResponse {
    node_count: usize,
    edge_count: usize,
    small_worldness: f32,
    modularity: f32,
    rich_club_coefficient: f32,
    computed_at: DateTime<Utc>,
}

impl From<GraphMetrics> for GraphMetricsResponse {
    fn from(m: GraphMetrics) -> Self {
        Self {
            node_count: m.node_count,
            edge_count: m.edge_count,
            small_worldness: m.small_worldness,
            modularity: m.modularity,
            rich_club_coefficient: m.rich_club_coefficient,
            computed_at: m.computed_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct NeighborResponse {
    node: ConnectomeNodeResponse,
    edge: ConnectomeEdgeResponse,
}

impl From<(ConnectomeNode, ConnectomeEdge)> for NeighborResponse {
    fn from((node, edge): (ConnectomeNode, ConnectomeEdge)) -> Self {
        Self {
            node: node.into(),
            edge: edge.into(),
        }
    }
}

#[derive(Debug, Serialize)]
struct ConnectomeNodeResponse {
    id: String,
    node_type: NodeType,
    label: String,
    attributes: NodeAttributesResponse,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<ConnectomeNode> for ConnectomeNodeResponse {
    fn from(n: ConnectomeNode) -> Self {
        Self {
            id: n.id,
            node_type: n.node_type,
            label: n.label,
            attributes: n.attributes.into(),
            created_at: n.created_at,
            updated_at: n.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct NodeAttributesResponse {
    atlas: Option<String>,
    hemisphere: Option<String>,
    coordinates_mni: Option<[f32; 3]>,
    volume_mm3: Option<f32>,
    cell_type: Option<String>,
    gene_symbol: Option<String>,
    neurotransmitter: Option<String>,
    custom: std::collections::HashMap<String, String>,
}

impl From<tpt_cerebrum_connectome_store::NodeAttributes> for NodeAttributesResponse {
    fn from(a: tpt_cerebrum_connectome_store::NodeAttributes) -> Self {
        Self {
            atlas: a.atlas,
            hemisphere: a.hemisphere,
            coordinates_mni: a.coordinates_mni,
            volume_mm3: a.volume_mm3,
            cell_type: a.cell_type,
            gene_symbol: a.gene_symbol,
            neurotransmitter: a.neurotransmitter,
            custom: a.custom.into_iter().collect(),
        }
    }
}

#[derive(Debug, Serialize)]
struct ConnectomeEdgeResponse {
    source: String,
    target: String,
    edge_type: EdgeType,
    attributes: EdgeAttributesResponse,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<ConnectomeEdge> for ConnectomeEdgeResponse {
    fn from(e: ConnectomeEdge) -> Self {
        Self {
            source: e.source,
            target: e.target,
            edge_type: e.edge_type,
            attributes: e.attributes.into(),
            created_at: e.created_at,
            updated_at: e.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct EdgeAttributesResponse {
    weight: f32,
    myelin_integrity: Option<f32>,
    delay_ms: Option<f32>,
    neurotransmitter: Option<String>,
    receptor_density: Option<f32>,
    plasticity_state: Option<f32>,
    p_value: Option<f32>,
    custom: std::collections::HashMap<String, String>,
}

impl From<tpt_cerebrum_connectome_store::EdgeAttributes> for EdgeAttributesResponse {
    fn from(a: tpt_cerebrum_connectome_store::EdgeAttributes) -> Self {
        Self {
            weight: a.weight,
            myelin_integrity: a.myelin_integrity,
            delay_ms: a.delay_ms,
            neurotransmitter: a.neurotransmitter,
            receptor_density: a.receptor_density,
            plasticity_state: a.plasticity_state,
            p_value: a.p_value,
            custom: a.custom.into_iter().collect(),
        }
    }
}

#[derive(Debug, Serialize)]
struct SubgraphResponse {
    nodes: Vec<ConnectomeNodeResponse>,
    edges: Vec<ConnectomeEdgeResponse>,
}

impl From<Subgraph> for SubgraphResponse {
    fn from(s: Subgraph) -> Self {
        Self {
            nodes: s.nodes.into_iter().map(Into::into).collect(),
            edges: s.edges.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
struct TractographyResultResponse {
    subject_id: String,
    session_id: String,
    tract_count: usize,
    total_length_mm: f32,
    mean_length_mm: f32,
    bundles: Vec<BundleInfoResponse>,
    tractogram_path: String,
    computed_at: DateTime<Utc>,
}

impl From<TractographyResult> for TractographyResultResponse {
    fn from(t: TractographyResult) -> Self {
        Self {
            subject_id: t.subject_id,
            session_id: t.session_id,
            tract_count: t.tract_count,
            total_length_mm: t.total_length_mm,
            mean_length_mm: t.mean_length_mm,
            bundles: t.bundles.into_iter().map(Into::into).collect(),
            tractogram_path: t.tractogram_path,
            computed_at: t.computed_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct BundleInfoResponse {
    name: String,
    tract_count: usize,
    mean_length_mm: f32,
    mean_fa: f32,
    mean_md: f32,
    volume_mm3: f32,
    laterality_index: Option<f32>,
}

impl From<tpt_cerebrum_nexus::BundleInfo> for BundleInfoResponse {
    fn from(b: tpt_cerebrum_nexus::BundleInfo) -> Self {
        Self {
            name: b.name,
            tract_count: b.tract_count,
            mean_length_mm: b.mean_length_mm,
            mean_fa: b.mean_fa,
            mean_md: b.mean_md,
            volume_mm3: b.volume_mm3,
            laterality_index: b.laterality_index,
        }
    }
}

#[derive(Debug, Serialize)]
struct FunctionalConnectivityResultResponse {
    subject_id: String,
    session_id: String,
    matrix: Vec<Vec<f32>>,
    node_labels: Vec<String>,
    method: String,
    dynamic_fc: Option<DynamicFunctionalConnectivityResponse>,
    computed_at: DateTime<Utc>,
}

impl From<FunctionalConnectivityResult> for FunctionalConnectivityResultResponse {
    fn from(f: FunctionalConnectivityResult) -> Self {
        Self {
            subject_id: f.subject_id,
            session_id: f.session_id,
            matrix: f.matrix,
            node_labels: f.node_labels,
            method: format!("{:?}", f.method),
            dynamic_fc: f.dynamic_fc.map(Into::into),
            computed_at: f.computed_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct DynamicFunctionalConnectivityResponse {
    window_size_tr: usize,
    step_size_tr: usize,
    windows: Vec<Vec<Vec<f32>>>,
    window_timestamps: Vec<f32>,
}

impl From<tpt_cerebrum_nexus::DynamicFunctionalConnectivity> for DynamicFunctionalConnectivityResponse {
    fn from(d: tpt_cerebrum_nexus::DynamicFunctionalConnectivity) -> Self {
        Self {
            window_size_tr: d.window_size_tr,
            step_size_tr: d.step_size_tr,
            windows: d.windows,
            window_timestamps: d.window_timestamps,
        }
    }
}

#[derive(Debug, Serialize)]
struct SpikeSortingResultResponse {
    channel_id: String,
    unit_count: usize,
    units: Vec<UnitInfoResponse>,
    total_spikes: usize,
    sorting_quality: std::collections::HashMap<String, f32>,
    computed_at: DateTime<Utc>,
}

impl From<SpikeSortingResult> for SpikeSortingResultResponse {
    fn from(s: SpikeSortingResult) -> Self {
        Self {
            channel_id: s.channel_id,
            unit_count: s.unit_count,
            units: s.units.into_iter().map(Into::into).collect(),
            total_spikes: s.total_spikes,
            sorting_quality: s.sorting_quality,
            computed_at: s.computed_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct UnitInfoResponse {
    unit_id: u8,
    spike_count: usize,
    mean_waveform: Vec<f32>,
    firing_rate_hz: f32,
    isi_violation_rate: f32,
    snr: f32,
    isolation_distance: Option<f32>,
    l_ratio: Option<f32>,
}

impl From<tpt_cerebrum_chronos::UnitInfo> for UnitInfoResponse {
    fn from(u: tpt_cerebrum_chronos::UnitInfo) -> Self {
        Self {
            unit_id: u.unit_id,
            spike_count: u.spike_count,
            mean_waveform: u.mean_waveform,
            firing_rate_hz: u.firing_rate_hz,
            isi_violation_rate: u.isi_violation_rate,
            snr: u.snr,
            isolation_distance: u.isolation_distance,
            l_ratio: u.l_ratio,
        }
    }
}

#[derive(Debug, Serialize)]
struct LfpAnalysisResultResponse {
    channel_id: String,
    psd: Option<PowerSpectralDensityResponse>,
    band_power: std::collections::HashMap<String, f32>,
    coherence: Option<CoherenceResultResponse>,
    pac: Option<PhaseAmplitudeCouplingResponse>,
    computed_at: DateTime<Utc>,
}

impl From<LfpAnalysisResult> for LfpAnalysisResultResponse {
    fn from(l: LfpAnalysisResult) -> Self {
        Self {
            channel_id: l.channel_id,
            psd: l.psd.map(Into::into),
            band_power: l.band_power,
            coherence: l.coherence.map(Into::into),
            pac: l.pac.map(Into::into),
            computed_at: l.computed_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct PowerSpectralDensityResponse {
    frequencies: Vec<f32>,
    power: Vec<f32>,
}

impl From<tpt_cerebrum_chronos::PowerSpectralDensity> for PowerSpectralDensityResponse {
    fn from(p: tpt_cerebrum_chronos::PowerSpectralDensity) -> Self {
        Self {
            frequencies: p.frequencies,
            power: p.power,
        }
    }
}

#[derive(Debug, Serialize)]
struct CoherenceResultResponse {
    target_channel: String,
    frequencies: Vec<f32>,
    coherence: Vec<f32>,
}

impl From<tpt_cerebrum_chronos::CoherenceResult> for CoherenceResultResponse {
    fn from(c: tpt_cerebrum_chronos::CoherenceResult) -> Self {
        Self {
            target_channel: c.target_channel,
            frequencies: c.frequencies,
            coherence: c.coherence,
        }
    }
}

#[derive(Debug, Serialize)]
struct PhaseAmplitudeCouplingResponse {
    phase_freq: (f32, f32),
    amp_freq: (f32, f32),
    comodulogram: Vec<Vec<f32>>,
    mi: f32,
}

impl From<tpt_cerebrum_chronos::PhaseAmplitudeCoupling> for PhaseAmplitudeCouplingResponse {
    fn from(p: tpt_cerebrum_chronos::PhaseAmplitudeCoupling) -> Self {
        Self {
            phase_freq: p.phase_freq,
            amp_freq: p.amp_freq,
            comodulogram: p.comodulogram,
            mi: p.mi,
        }
    }
}

#[derive(Debug, Serialize)]
struct ErpResultResponse {
    channel_id: String,
    condition: String,
    time_axis: Vec<f32>,
    erp: Vec<f32>,
    sem: Vec<f32>,
    n_trials: usize,
    peak_latencies: std::collections::HashMap<String, f32>,
    computed_at: DateTime<Utc>,
}

impl From<ErpResult> for ErpResultResponse {
    fn from(e: ErpResult) -> Self {
        Self {
            channel_id: e.channel_id,
            condition: e.condition,
            time_axis: e.time_axis,
            erp: e.erp,
            sem: e.sem,
            n_trials: e.n_trials,
            peak_latencies: e.peak_latencies,
            computed_at: e.computed_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct ScRnaSeqDataResponse {
    dataset_id: String,
    subject_id: String,
    session_id: String,
    n_cells: usize,
    n_genes: usize,
    gene_names: Vec<String>,
    cell_barcodes: Vec<String>,
    computed_at: DateTime<Utc>,
}

impl From<ScRnaSeqData> for ScRnaSeqDataResponse {
    fn from(s: ScRnaSeqData) -> Self {
        Self {
            dataset_id: s.dataset_id,
            subject_id: s.subject_id,
            session_id: s.session_id,
            n_cells: s.n_cells,
            n_genes: s.n_genes,
            gene_names: s.gene_names,
            cell_barcodes: s.cell_barcodes,
            computed_at: s.computed_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct SpatialTranscriptomicsDataResponse {
    dataset_id: String,
    subject_id: String,
    session_id: String,
    format: SpatialFormat,
    n_spots: usize,
    n_genes: usize,
    gene_names: Vec<String>,
    spot_barcodes: Vec<String>,
    tissue_image_path: Option<String>,
    scale_factors: std::collections::HashMap<String, f32>,
    computed_at: DateTime<Utc>,
}

impl From<SpatialTranscriptomicsData> for SpatialTranscriptomicsDataResponse {
    fn from(s: SpatialTranscriptomicsData) -> Self {
        Self {
            dataset_id: s.dataset_id,
            subject_id: s.subject_id,
            session_id: s.session_id,
            format: s.format,
            n_spots: s.n_spots,
            n_genes: s.n_genes,
            gene_names: s.gene_names,
            spot_barcodes: s.spot_barcodes,
            tissue_image_path: s.tissue_image_path,
            scale_factors: s.scale_factors,
            computed_at: s.computed_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct CellAnnotationResultResponse {
    dataset_id: String,
    cell_annotations: Vec<CellAnnotationResponse>,
    marker_genes: std::collections::HashMap<String, Vec<String>>,
    computed_at: DateTime<Utc>,
}

impl From<CellAnnotationResult> for CellAnnotationResultResponse {
    fn from(c: CellAnnotationResult) -> Self {
        Self {
            dataset_id: c.dataset_id,
            cell_annotations: c.cell_annotations.into_iter().map(Into::into).collect(),
            marker_genes: c.marker_genes,
            computed_at: c.computed_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct CellAnnotationResponse {
    cell_barcode: String,
    cell_type: String,
    confidence: f32,
    cluster_id: Option<usize>,
}

impl From<tpt_cerebrum_cytos::CellAnnotation> for CellAnnotationResponse {
    fn from(c: tpt_cerebrum_cytos::CellAnnotation) -> Self {
        Self {
            cell_barcode: c.cell_barcode,
            cell_type: c.cell_type,
            confidence: c.confidence,
            cluster_id: c.cluster_id,
        }
    }
}

#[derive(Debug, Serialize)]
struct CrossScaleResultResponse {
    region_id: String,
    target: CrossScaleTarget,
    nodes: Vec<ConnectomeNodeResponse>,
}

impl From<CrossScaleResult> for CrossScaleResultResponse {
    fn from(c: CrossScaleResult) -> Self {
        Self {
            region_id: c.region_id,
            target: c.target,
            nodes: c.nodes.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
struct VolumetricMetadataResponse {
    object_id: String,
    subject_id: String,
    session_id: String,
    format: VolumetricFormat,
    modality: String,
    shape: [usize; 3],
    voxel_size: [f32; 3],
    affine: [[f32; 4]; 4],
    checksum: String,
    size_bytes: u64,
    stored_at: DateTime<Utc>,
    custom: std::collections::HashMap<String, String>,
}

impl From<VolumetricMetadata> for VolumetricMetadataResponse {
    fn from(v: VolumetricMetadata) -> Self {
        Self {
            object_id: v.object_id,
            subject_id: v.subject_id,
            session_id: v.session_id,
            format: v.format,
            modality: v.modality,
            shape: v.shape,
            voxel_size: v.voxel_size,
            affine: v.affine,
            checksum: v.checksum,
            size_bytes: v.size_bytes,
            stored_at: v.stored_at,
            custom: v.custom,
        }
    }
}

#[derive(Debug, Serialize)]
struct ConvertToZarrResponse {
    zarr_id: String,
}

#[derive(Debug, Serialize)]
struct SubvolumeResponse {
    data: Vec<f32>,
}

#[derive(Debug, Serialize)]
struct ChannelMetadataResponse {
    id: String,
    name: String,
    unit: String,
    sample_rate: f64,
    montage: Option<String>,
    location: Option<[f32; 3]>,
    channel_type: ChannelType,
    custom: std::collections::HashMap<String, String>,
}

impl From<ChannelMetadata> for ChannelMetadataResponse {
    fn from(c: ChannelMetadata) -> Self {
        Self {
            id: c.id,
            name: c.name,
            unit: c.unit,
            sample_rate: c.sample_rate,
            montage: c.montage,
            location: c.location,
            channel_type: c.channel_type,
            custom: c.custom,
        }
    }
}

#[derive(Debug, Serialize)]
struct QueryResultResponse {
    subject_id: String,
    session_id: String,
    start_time: DateTime<Utc>,
    end_time: DateTime<Utc>,
    channels: std::collections::HashMap<String, ChannelDataResponse>,
}

#[derive(Debug, Serialize)]
struct ChannelDataResponse {
    timestamps: Vec<i64>,
    values: Vec<f32>,
}

impl From<QueryResult> for QueryResultResponse {
    fn from(q: QueryResult) -> Self {
        Self {
            subject_id: q.subject_id,
            session_id: q.session_id,
            start_time: q.start_time,
            end_time: q.end_time,
            channels: q.channels.into_iter()
                .map(|(k, (ts, vals))| (k, ChannelDataResponse { timestamps: ts, values: vals }))
                .collect(),
        }
    }
}

#[derive(Debug, Serialize)]
struct DataClassRegistryResponse {
    class_name: String,
    description: String,
    requires_irb: bool,
    retention_days: Option<i32>,
    created_at: DateTime<Utc>,
}

impl From<tpt_cerebrum_core::DataClassRegistry> for DataClassRegistryResponse {
    fn from(d: tpt_cerebrum_core::DataClassRegistry) -> Self {
        Self {
            class_name: d.class_name,
            description: d.description,
            requires_irb: d.requires_irb,
            retention_days: d.retention_days,
            created_at: d.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct AuditEventResponse {
    id: String,
    actor: String,
    resource_class: String,
    action: String,
    subject_id: Option<String>,
    cohort_id: Option<String>,
    query_fingerprint: Option<String>,
    outcome: String,
    timestamp: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
struct AuditIntegrityResponse {
    valid: bool,
}

#[derive(Debug, Serialize)]
struct ComplianceReportResponse {
    subject_id: Option<String>,
    cohort_id: Option<String>,
    start_time: DateTime<Utc>,
    end_time: DateTime<Utc>,
    events: Vec<AuditEventResponse>,
    generated_at: DateTime<Utc>,
}

impl From<tpt_cerebrum_audit::ComplianceReport> for ComplianceReportResponse {
    fn from(r: tpt_cerebrum_audit::ComplianceReport) -> Self {
        Self {
            subject_id: r.subject_id,
            cohort_id: r.cohort_id,
            start_time: r.start_time,
            end_time: r.end_time,
            events: r.events.into_iter().map(Into::into).collect(),
            generated_at: r.generated_at,
        }
    }
}

// Error type
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("Unauthorized")]
    Unauthorized,
    #[error("Forbidden: {0}")]
    Forbidden(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Bad request: {0}")]
    BadRequest(String),
    #[error("Internal error: {0}")]
    Internal(String),
    #[error("Core error: {0}")]
    Core(#[from] CoreError),
    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("Capability error: {0}")]
    Capability(#[from] tpt_cerebrum_capability::CapabilityError),
    #[error("Audit error: {0}")]
    Audit(#[from] tpt_cerebrum_audit::AuditError),
    #[error("Soma interop error: {0}")]
    Soma(#[from] anyhow::Error),
}

impl IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        let (status, message) = match self {
            ApiError::Unauthorized => (StatusCode::UNAUTHORIZED, "Unauthorized"),
            ApiError::Forbidden(msg) => (StatusCode::FORBIDDEN, msg.as_str()),
            ApiError::NotFound(msg) => (StatusCode::NOT_FOUND, msg.as_str()),
            ApiError::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg.as_str()),
            ApiError::Internal(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg.as_str()),
            ApiError::Core(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string().as_str()),
            ApiError::Serialization(e) => (StatusCode::BAD_REQUEST, e.to_string().as_str()),
            ApiError::Capability(e) => (StatusCode::FORBIDDEN, e.to_string().as_str()),
            ApiError::Audit(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string().as_str()),
            ApiError::Soma(e) => (StatusCode::BAD_GATEWAY, e.to_string().as_str()),
        };

        let body = Json(serde_json::json!({
            "error": message,
            "timestamp": Utc::now(),
        }));

        (status, body).into_response()
    }
}

// Extension trait for CapabilityToken
impl CapabilityToken {
    fn from_base64(s: &str) -> Result<Self, ApiError> {
        let bytes = base64::decode(s).map_err(|_| ApiError::BadRequest("Invalid base64".to_string()))?;
        postcard::from_bytes(&bytes).map_err(|_| ApiError::BadRequest("Invalid token format".to_string()))
    }

    fn to_base64(&self) -> Result<String, ApiError> {
        let bytes = postcard::to_stdvec(self).map_err(|_| ApiError::Internal("Token serialization failed".to_string()))?;
        Ok(base64::encode(bytes))
    }
}

// Extension trait for CoreConfig
impl CoreConfig {
    fn cors_origins(&self) -> &[String] {
        &[] // Would be configurable
    }
}

// Main entry point
pub async fn serve(config: ApiConfig, state: AppState) -> Result<()> {
    let app = create_router(state);
    let listener = tokio::net::TcpListener::bind(&config.addr).await?;
    info!("API server listening on {}", config.addr);
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_api_error_response() {
        let err = ApiError::Unauthorized;
        let response = err.into_response();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}