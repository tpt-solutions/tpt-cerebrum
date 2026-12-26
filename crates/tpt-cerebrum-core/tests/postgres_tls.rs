//! Opt-in check that Postgres sessions are encrypted with tpt-crypto-rustls.
//!
//! Needs a reachable Postgres server with TLS enabled. Set `DATABASE_URL` with
//! `sslmode=require`, so the test fails rather than falling back to plaintext. Only read-only
//! queries are run. A private CA can be trusted with `PGSSLROOTCERT`.
//!
//! ```text
//! DATABASE_URL="postgres://user:pass@localhost:5432/postgres?sslmode=require" \
//!     cargo test -p tpt-cerebrum-core --test postgres_tls -- --ignored
//! ```

use tpt_cerebrum_core::postgres::connect_pool;

#[tokio::test]
#[ignore = "needs a reachable Postgres server with TLS; set DATABASE_URL"]
async fn postgres_session_is_encrypted_with_tpt_crypto() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");
    let pool = connect_pool(&url).await.expect("connect to Postgres");
    let client = pool.get().await.expect("check out a connection");

    let row = client
        .query_one("SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()", &[])
        .await
        .expect("query pg_stat_ssl");
    let encrypted: bool = row.get(0);
    assert!(encrypted, "the session is not encrypted");
}
