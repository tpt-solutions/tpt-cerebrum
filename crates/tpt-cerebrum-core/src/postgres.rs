//! PostgreSQL access: connection pool, TLS and schema migrations.
//!
//! Built on `tokio-postgres`, pooled by `deadpool-postgres`. Every connection that asks for TLS
//! is encrypted with tpt-crypto-rustls through `tpt-cerebrum-tls`.
//!
//! Connection settings come from the URL (`postgres://user:pass@host/db?sslmode=require`).
//! The `PGSSLROOTCERT` environment variable, as in libpq, names a PEM file of extra trusted CA
//! certificates, for servers that use a private CA.

use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::task::{Context as TaskContext, Poll};

use deadpool_postgres::{Manager, ManagerConfig, RecyclingMethod};
use rustls::pki_types::ServerName;
use sha2::{Digest, Sha384};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_postgres::tls::{ChannelBinding, MakeTlsConnect, TlsConnect, TlsStream};
use tpt_cerebrum_tls::{ClientTlsStream, TlsConnector};

use crate::CoreError;

/// Pool of PostgreSQL connections.
pub type PgPool = deadpool_postgres::Pool;
/// A connection checked out of [`PgPool`].
pub type PgClient = deadpool_postgres::Object;

/// Schema migrations, applied in order. Each file is idempotent. The SHA-384 of its bytes is
/// stored when it is applied, so an edited migration is detected on the next start.
const MIGRATIONS: &[(i64, &str, &str)] = &[
    (1, "init", include_str!("../migrations/0001_init.sql")),
    (2, "cytos", include_str!("../migrations/0002_cytos.sql")),
    (3, "phase3", include_str!("../migrations/0003_phase3.sql")),
];

/// Maximum connections in the pool.
const POOL_SIZE: usize = 16;

/// Open a pool for `database_url` and check that one connection works.
///
/// Connecting eagerly means a bad URL or an unreachable server fails here rather than on the
/// first request.
pub async fn connect_pool(database_url: &str) -> Result<PgPool, CoreError> {
    let config: tokio_postgres::Config =
        database_url.parse().map_err(|e: tokio_postgres::Error| {
            CoreError::ConfigError(format!("invalid DATABASE_URL: {e}"))
        })?;

    let extra_roots = std::env::var_os("PGSSLROOTCERT").map(PathBuf::from);
    let tls = MakeTpt { connector: tpt_cerebrum_tls::connector(extra_roots.as_deref())? };

    let manager = Manager::from_config(
        config,
        tls,
        ManagerConfig { recycling_method: RecyclingMethod::Fast },
    );
    let pool = PgPool::builder(manager)
        .max_size(POOL_SIZE)
        .build()
        .map_err(|e| CoreError::ConfigError(format!("cannot build connection pool: {e}")))?;

    // Check out one connection now, so a bad URL or unreachable server fails here.
    drop(pool.get().await?);
    Ok(pool)
}

/// Apply every pending migration.
///
/// The whole run happens in one transaction under an advisory lock, so API replicas that start
/// together do not race. Applied migrations are recorded in `schema_migrations`. A migration
/// whose recorded checksum differs from its file is an error and is not re-run.
pub async fn run_migrations(pool: &PgPool) -> Result<(), CoreError> {
    let mut client = pool.get().await?;
    let tx = client.transaction().await?;

    tx.execute("SELECT pg_advisory_xact_lock(hashtext('tpt-cerebrum-schema-migrations'))", &[])
        .await?;
    tx.batch_execute(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version     BIGINT PRIMARY KEY,
            description TEXT NOT NULL,
            checksum    TEXT NOT NULL,
            applied_at  TIMESTAMPTZ NOT NULL DEFAULT now()
        )",
    )
    .await?;

    for &(version, description, sql) in MIGRATIONS {
        let checksum = hex::encode(Sha384::digest(sql.as_bytes()));
        let recorded = tx
            .query_opt("SELECT checksum FROM schema_migrations WHERE version = $1", &[&version])
            .await?;
        match recorded {
            Some(row) => {
                let applied: String = row.try_get(0)?;
                if applied != checksum {
                    return Err(CoreError::MigrationChecksumMismatch {
                        version,
                        description: description.to_string(),
                    });
                }
            }
            None => {
                tx.batch_execute(sql).await?;
                tx.execute(
                    "INSERT INTO schema_migrations (version, description, checksum) VALUES ($1, $2, $3)",
                    &[&version, &description, &checksum],
                )
                .await?;
            }
        }
    }

    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// TLS adapter: lets tokio-postgres negotiate TLS with tpt-crypto-rustls.
// ---------------------------------------------------------------------------------------------

#[derive(Clone)]
struct MakeTpt {
    connector: TlsConnector,
}

impl<S> MakeTlsConnect<S> for MakeTpt
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    type Stream = TptStream<S>;
    type TlsConnect = TptConnect;
    type Error = io::Error;

    fn make_tls_connect(&mut self, domain: &str) -> Result<TptConnect, io::Error> {
        Ok(TptConnect { connector: self.connector.clone(), domain: domain.to_owned() })
    }
}

struct TptConnect {
    connector: TlsConnector,
    domain: String,
}

impl<S> TlsConnect<S> for TptConnect
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    type Stream = TptStream<S>;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = Result<TptStream<S>, io::Error>> + Send>>;

    fn connect(self, stream: S) -> Self::Future {
        Box::pin(async move {
            let name = ServerName::try_from(self.domain)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            let tls = self.connector.connect(name, stream).await?;
            Ok(TptStream(tls))
        })
    }
}

/// An encrypted Postgres stream.
pub struct TptStream<S>(ClientTlsStream<S>);

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for TptStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for TptStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> TlsStream for TptStream<S> {
    // Channel binding is not used: SCRAM-SHA-256 without -PLUS works over this stream.
    fn channel_binding(&self) -> ChannelBinding {
        ChannelBinding::none()
    }
}
