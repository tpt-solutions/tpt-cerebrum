//! Binary entry point for the unified `tpt-cerebrum-api` server.
//!
//! This is the single runnable process that previously had no `[[bin]]` target:
//! the `deploy/Dockerfile.api` built a `tpt-cerebrum-api` binary that did not
//! exist, and the `connectome-store` / `tsdb` services were conceptual gRPC
//! services that were in fact in-process libraries embedded inside this crate.
//!
//! Startup wires every module's constructor from environment configuration and
//! serves the router produced by [`tpt_cerebrum_api::create_router`].

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use tracing::info;
use tracing_subscriber::EnvFilter;

use tpt_cerebrum_api::{serve, ApiConfig, AppState};
use tpt_cerebrum_audit::{AuditConfig, AuditLedger};
use tpt_cerebrum_capability::{CapabilityVerifier, RootKeyPair};
use tpt_cerebrum_chronos::{ChronosModule, ErpConfig, LfpAnalysisConfig, SpikeSortingConfig};
use tpt_cerebrum_connectome_store::ConnectomeStore;
use tpt_cerebrum_core::{CerebrumCore, CoreConfig};
use tpt_cerebrum_cytos::CytosModule;
use tpt_cerebrum_nexus::{FunctionalConnectivityConfig, NexusModule, TractographyConfig};
use tpt_cerebrum_tsdb::{TimeSeriesDb, TsdbConfig};
use tpt_cerebrum_volumetric::{VolumetricConfig, VolumetricStore};

fn env_or(var: &str, default: &str) -> String {
    std::env::var(var).unwrap_or_else(|_| default.to_string())
}

/// Build the volumetric (S3/MinIO) config from the `MINIO_*` variables documented
/// in `.env.example`. Unset variables keep the [`VolumetricConfig::default`] value.
///
/// `MINIO_ENDPOINT` may omit the scheme (as the compose file does, e.g. `minio:9000`);
/// the scheme is then taken from `MINIO_USE_SSL`. The lookup is a parameter so the
/// mapping can be tested without touching process environment.
fn volumetric_config_from_lookup(lookup: impl Fn(&str) -> Option<String>) -> VolumetricConfig {
    let mut config = VolumetricConfig::default();

    if let Some(bucket) = lookup("MINIO_BUCKET").filter(|b| !b.trim().is_empty()) {
        config.bucket = bucket.trim().to_string();
    }
    if let Some(flag) = lookup("MINIO_USE_SSL") {
        config.use_ssl = matches!(flag.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes");
    }
    if let Some(endpoint) = lookup("MINIO_ENDPOINT").filter(|e| !e.trim().is_empty()) {
        let endpoint = endpoint.trim().trim_end_matches('/');
        config.endpoint = Some(if endpoint.contains("://") {
            endpoint.to_string()
        } else {
            let scheme = if config.use_ssl { "https" } else { "http" };
            format!("{scheme}://{endpoint}")
        });
    }
    if let Some(key) = lookup("MINIO_ACCESS_KEY").filter(|k| !k.is_empty()) {
        config.access_key = Some(key);
    }
    if let Some(key) = lookup("MINIO_SECRET_KEY").filter(|k| !k.is_empty()) {
        config.secret_key = Some(key);
    }
    config
}


/// Build the PostgreSQL-backed [`CerebrumCore`], running migrations.
///
/// Kept as a standalone function so the startup retry loop in [`main`] can call
/// it repeatedly without moving the (non-`Clone`) connectome store.
async fn build_core(
    database_url: &str,
    capability_verifier: &CapabilityVerifier,
    tsdb_config: &TsdbConfig,
    volumetric_config: &VolumetricConfig,
    audit_config: &AuditConfig,
) -> Result<CerebrumCore> {
    let core_config = CoreConfig::new(
        database_url.to_string(),
        ConnectomeStore::new(),
        tsdb_config.clone(),
        volumetric_config.clone(),
        audit_config.clone(),
        capability_verifier.clone(),
    )
    .await?;
    CerebrumCore::new(core_config).await
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    // --- API bind configuration -------------------------------------------------
    let addr = env_or("API_ADDR", "0.0.0.0:8080");
    let cors_origins = env_or("API_CORS_ORIGINS", "http://localhost:3000")
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let config = ApiConfig {
        addr,
        cors_origins,
        request_timeout: Duration::from_secs(30),
        max_body_size: 100 * 1024 * 1024,
    };

    // --- Capability root key ----------------------------------------------------
    // Dev: generate an ephemeral key each start. Prod: load a persisted PEM via
    // CEREBRUM_ROOT_KEY (or swap the `CapabilityVerifier` for a KMS/HSM-backed
    // implementation behind the same trait).
    let root_key = match std::env::var("CEREBRUM_ROOT_KEY") {
        Ok(pem) => {
            info!("Loading capability root key from CEREBRUM_ROOT_KEY");
            RootKeyPair::from_pem(&pem)?
        }
        Err(_) => {
            info!("CEREBRUM_ROOT_KEY not set; generating ephemeral dev root key");
            RootKeyPair::generate()
        }
    };
    let capability_verifier = Arc::new(CapabilityVerifier::new(root_key));

    // --- Audit ledger -----------------------------------------------------------
    let audit_config = AuditConfig::new(env_or("AUDIT_DATA_DIR", "./data/audit.db"));
    let audit_ledger = Arc::new(AuditLedger::new(audit_config.clone()).await?);

    // --- Connectome store (in-memory sparse graph engine) -----------------------
    // Retained on `AppState` for parity. The API's connectome handlers route
    // through `core.connectome_store()`; the instance backing `CerebrumCore` is
    // built inside the core-init retry loop below.
    let connectome_store_arc = Arc::new(ConnectomeStore::new());

    // --- Time-series database ---------------------------------------------------
    let tsdb_config = TsdbConfig {
        data_dir: PathBuf::from(env_or("TSDB_DATA_DIR", "./data/tsdb")),
        ..Default::default()
    };
    let tsdb = Arc::new(TimeSeriesDb::new(tsdb_config.clone()).await?);

    // --- Volumetric / object store ----------------------------------------------
    let volumetric_config = volumetric_config_from_lookup(|key| std::env::var(key).ok());
    info!(
        "Volumetric object store: bucket {} at {}",
        volumetric_config.bucket,
        volumetric_config.endpoint.as_deref().unwrap_or("(AWS default endpoint)")
    );
    let volumetric = Arc::new(VolumetricStore::new(volumetric_config.clone()).await?);

    // --- Core data-access layer (PostgreSQL-backed) -----------------------------
    let database_url =
        env_or("DATABASE_URL", "postgres://postgres:postgres@localhost:5432/cerebrum");
    info!("Connecting to PostgreSQL at {}", database_url);

    // Retry core init so `docker compose up` / `helm install` doesn't lose the
    // race against the database becoming reachable. Each attempt rebuilds the
    // (cheap, in-memory) connectome store and clones the configs.
    let mut last_err: Option<anyhow::Error> = None;
    let mut core: Option<CerebrumCore> = None;
    for attempt in 1..=30 {
        match build_core(
            &database_url,
            capability_verifier.as_ref(),
            &tsdb_config,
            &volumetric_config,
            &audit_config,
        )
        .await
        {
            Ok(c) => {
                core = Some(c);
                break;
            }
            Err(e) => {
                info!("Core init failed (attempt {attempt}/30): {e:#}");
                last_err = Some(e);
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
    let core =
        Arc::new(core.ok_or_else(|| {
            anyhow::anyhow!("Core init failed after 30 attempts: {:?}", last_err)
        })?);

    // --- Domain modules ---------------------------------------------------------
    let nexus = Arc::new(NexusModule::new(
        core.clone(),
        TractographyConfig::default(),
        FunctionalConnectivityConfig::default(),
    ));
    let chronos = Arc::new(ChronosModule::new(
        core.clone(),
        SpikeSortingConfig::default(),
        LfpAnalysisConfig::default(),
        ErpConfig::default(),
    ));
    let cytos = Arc::new(CytosModule::new(core.clone()));

    let state = AppState::new(
        core,
        nexus,
        chronos,
        cytos,
        volumetric,
        tsdb,
        connectome_store_arc,
        capability_verifier,
        audit_ledger,
    );

    info!("Starting tpt-cerebrum-api on {}", config.addr);
    serve(config, state).await
}

#[cfg(test)]
mod volumetric_config_tests {
    use super::*;
    use std::collections::HashMap;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> =
            pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |key| map.get(key).cloned()
    }

    #[test]
    fn unset_variables_keep_defaults() {
        let config = volumetric_config_from_lookup(lookup(&[]));
        let default = VolumetricConfig::default();
        assert_eq!(config.bucket, default.bucket);
        assert_eq!(config.endpoint, default.endpoint);
        assert_eq!(config.access_key, default.access_key);
    }

    #[test]
    fn compose_style_values_are_applied() {
        let config = volumetric_config_from_lookup(lookup(&[
            ("MINIO_ENDPOINT", "minio:9000"),
            ("MINIO_ACCESS_KEY", "key"),
            ("MINIO_SECRET_KEY", "secret"),
            ("MINIO_BUCKET", "tpt-cerebrum"),
            ("MINIO_USE_SSL", "false"),
        ]));
        assert_eq!(config.endpoint.as_deref(), Some("http://minio:9000"));
        assert_eq!(config.access_key.as_deref(), Some("key"));
        assert_eq!(config.secret_key.as_deref(), Some("secret"));
        assert_eq!(config.bucket, "tpt-cerebrum");
        assert!(!config.use_ssl);
    }

    #[test]
    fn ssl_flag_selects_https_for_bare_host() {
        let config = volumetric_config_from_lookup(lookup(&[
            ("MINIO_ENDPOINT", "s3.internal:443/"),
            ("MINIO_USE_SSL", "true"),
        ]));
        assert_eq!(config.endpoint.as_deref(), Some("https://s3.internal:443"));
    }

    #[test]
    fn explicit_scheme_is_kept() {
        let config = volumetric_config_from_lookup(lookup(&[(
            "MINIO_ENDPOINT",
            "https://store.example:9000",
        )]));
        assert_eq!(config.endpoint.as_deref(), Some("https://store.example:9000"));
    }
}
