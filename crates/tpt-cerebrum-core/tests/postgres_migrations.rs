//! Opt-in check of the migration runner against a real Postgres.
//!
//! Needs `DATABASE_URL`. The runner is run twice: the second run must apply nothing and must not
//! fail. All three migrations must be recorded.
//!
//! ```text
//! DATABASE_URL="postgres://user:pass@localhost:5432/scratch" \
//!     cargo test -p tpt-cerebrum-core --test postgres_migrations -- --ignored
//! ```

use tpt_cerebrum_core::postgres::{connect_pool, run_migrations};

#[tokio::test]
#[ignore = "needs a reachable Postgres server; set DATABASE_URL"]
async fn migrations_apply_once_and_are_idempotent() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");
    let pool = connect_pool(&url).await.expect("connect to Postgres");

    run_migrations(&pool).await.expect("first migration run");
    run_migrations(&pool).await.expect("second migration run must be a no-op");

    let client = pool.get().await.expect("check out a connection");
    let recorded: i64 = client
        .query_one("SELECT count(*) FROM schema_migrations", &[])
        .await
        .expect("count recorded migrations")
        .get(0);
    assert_eq!(recorded, 3);

    let table: Option<String> = client
        .query_one("SELECT to_regclass('subjects')::text", &[])
        .await
        .expect("look up subjects table")
        .get(0);
    assert_eq!(table.as_deref(), Some("subjects"));
}
