//! TLS client configuration for tpt-cerebrum.
//!
//! Every outbound TLS connection in the workspace (Postgres, S3) uses the same setup:
//!
//! - Crypto provider: [`tpt-crypto-rustls`](https://github.com/tpt-solutions/tpt-crypto-rustls),
//!   pure Rust (tpt-crypto). No `ring`, no `aws-lc-rs`, no C code.
//! - Trust roots: the operating system's certificate store, plus an optional PEM bundle for
//!   private certificate authorities.
//! - No client certificates.
//!
//! The provider is passed to the config directly, so nothing is installed process-wide.

use std::path::Path;
use std::sync::Arc;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::CertificateDer;
use rustls::{ClientConfig, RootCertStore};
use tracing::warn;

pub use tokio_rustls::client::TlsStream as ClientTlsStream;
pub use tokio_rustls::TlsConnector;

/// Errors building a TLS client configuration.
#[derive(Debug, thiserror::Error)]
pub enum TlsError {
    #[error("no trusted root certificates: the OS trust store is empty and no extra CA bundle was given")]
    NoRoots,
    #[error("cannot read CA bundle {path}: {reason}")]
    CaBundle { path: String, reason: String },
    #[error("TLS configuration failed: {0}")]
    Config(String),
}

/// Build a client config with the tpt-crypto-rustls provider.
///
/// `extra_roots` is an optional PEM file of additional trusted CA certificates, for private CAs.
pub fn client_config(extra_roots: Option<&Path>) -> Result<Arc<ClientConfig>, TlsError> {
    let mut roots = RootCertStore::empty();

    let loaded = rustls_native_certs::load_native_certs();
    for err in &loaded.errors {
        warn!("error loading an OS trust store certificate: {err}");
    }
    for cert in loaded.certs {
        // A certificate the TLS library cannot parse is skipped, as in every other TLS stack.
        let _ = roots.add(cert);
    }

    if let Some(path) = extra_roots {
        let display = path.display().to_string();
        let iter = CertificateDer::pem_file_iter(path)
            .map_err(|e| TlsError::CaBundle { path: display.clone(), reason: e.to_string() })?;
        let mut added = 0usize;
        for cert in iter {
            let cert = cert.map_err(|e| TlsError::CaBundle {
                path: display.clone(),
                reason: e.to_string(),
            })?;
            roots
                .add(cert)
                .map_err(|e| TlsError::CaBundle { path: display.clone(), reason: e.to_string() })?;
            added += 1;
        }
        if added == 0 {
            return Err(TlsError::CaBundle {
                path: display,
                reason: "no PEM certificates found".to_string(),
            });
        }
    }

    if roots.is_empty() {
        return Err(TlsError::NoRoots);
    }

    let config = ClientConfig::builder_with_provider(Arc::new(tpt_crypto_rustls::provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| TlsError::Config(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// A [`TlsConnector`] over [`client_config`].
pub fn connector(extra_roots: Option<&Path>) -> Result<TlsConnector, TlsError> {
    Ok(TlsConnector::from(client_config(extra_roots)?))
}

