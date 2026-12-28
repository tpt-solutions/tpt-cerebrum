//! Opt-in round trip through every PostgreSQL-backed query in `CerebrumCore`.
//!
//! Needs `DATABASE_URL`. Each run uses fresh random identifiers, so it can be repeated against
//! the same database. Reads go through a second `CerebrumCore` with empty caches, so they hit
//! the database rather than the in-process cache.
//!
//! ```text
//! DATABASE_URL="postgres://user:pass@localhost:5432/scratch" \
//!     cargo test -p tpt-cerebrum-core --test postgres_queries -- --ignored
//! ```

use std::collections::HashMap;
use std::time::Duration;

use time::OffsetDateTime;
use tpt_cerebrum_audit::AuditConfig;
use tpt_cerebrum_capability::{
    Action, CapabilityToken, CapabilityVerifier, DataClass, RootKeyPair,
};
use tpt_cerebrum_connectome_store::ConnectomeStore;
use tpt_cerebrum_core::{CerebrumCore, Cohort, CoreConfig, DataClassRegistry, Session, Subject};
use tpt_cerebrum_tsdb::TsdbConfig;
use tpt_cerebrum_volumetric::VolumetricConfig;
use uuid::Uuid;

fn token(verifier: &CapabilityVerifier, class: &str) -> CapabilityToken {
    verifier
        .issue_token(
            "postgres-queries-test".to_string(),
            DataClass::Custom(class.to_string()),
            Action::Admin,
            None,
            None,
            Some(Duration::from_secs(600)),
        )
        .expect("issue token")
}

#[tokio::test]
#[ignore = "needs a reachable Postgres server; set DATABASE_URL"]
async fn every_postgres_query_round_trips() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");
    let dir = tempfile::tempdir().unwrap();
    let verifier = CapabilityVerifier::new(RootKeyPair::generate());
    let subject_tok = token(&verifier, "subject");
    let session_tok = token(&verifier, "session");
    let cohort_tok = token(&verifier, "cohort");
    let class_tok = token(&verifier, "data_class_registry");

    let core = CerebrumCore::new(
        CoreConfig::new(
            url.clone(),
            ConnectomeStore::new(),
            TsdbConfig {
                data_dir: dir.path().join("tsdb"),
                chunk_duration_ms: 100,
                ..Default::default()
            },
            VolumetricConfig {
                endpoint: Some("http://127.0.0.1:9".to_string()),
                ..Default::default()
            },
            AuditConfig::new(dir.path().join("audit")),
            verifier.clone(),
        )
        .await
        .expect("migrations and config"),
    )
    .await
    .expect("core");

    let run = Uuid::new_v4().simple().to_string();
    let now = OffsetDateTime::now_utc();
    let subject_id = format!("sub-{run}");
    let session_id = format!("ses-{run}");
    let cohort_id = format!("coh-{run}");
    let class_name = format!("class-{run}");

    // Subjects: insert (transaction + RETURNING), then read back through a cold cache.
    let subject = Subject {
        id: subject_id.clone(),
        external_id: Some(format!("ext-{run}")),
        species: "mouse".to_string(),
        strain: Some("C57BL/6J".to_string()),
        sex: Some("F".to_string()),
        date_of_birth: None,
        genotype: None,
        created_at: now,
        updated_at: now,
    };
    let created = core.create_subject(&subject_tok, subject.clone()).await.expect("create_subject");
    assert_eq!(created.id, subject_id);
    assert_eq!(created.external_id, subject.external_id);

    // Sessions reference the subject.
    let session = Session {
        id: session_id.clone(),
        subject_id: subject_id.clone(),
        session_type: "resting_state".to_string(),
        start_time: now,
        end_time: None,
        description: Some("round-trip".to_string()),
        created_at: now,
        updated_at: now,
    };
    core.create_session(&session_tok, session.clone()).await.expect("create_session");

    // Cohorts and membership.
    let cohort = Cohort {
        id: cohort_id.clone(),
        name: format!("cohort {run}"),
        description: None,
        created_at: now,
        updated_at: now,
    };
    core.create_cohort(&cohort_tok, cohort.clone()).await.expect("create_cohort");
    core.add_subject_to_cohort(&cohort_tok, &cohort_id, &subject_id, "tester")
        .await
        .expect("add_subject_to_cohort");

    // Data class registry.
    let class = DataClassRegistry {
        class_name: class_name.clone(),
        description: "round trip".to_string(),
        requires_irb: true,
        retention_days: Some(30),
        created_at: now,
    };
    core.register_data_class(&class_tok, class.clone()).await.expect("register_data_class");

    // Simulation persistence (transaction over two inserts, plus TSDB writes).
    let mut parameters = HashMap::new();
    parameters.insert("tau".to_string(), 10.0_f32);
    let run_id = format!("run-{run}");
    core.persist_simulation(
        &subject_id,
        &session_id,
        &run_id,
        "izhikevich",
        "euler",
        false,
        10.0,
        0.1,
        &parameters,
        now,
        &[vec![0.0_f32; 100]],
        None,
        Some(0.5),
        &[],
    )
    .await
    .expect("persist_simulation");

    // Cold-cache core: every read below must come from PostgreSQL.
    let cold_dir = tempfile::tempdir().unwrap();
    let cold = CerebrumCore::new(
        CoreConfig::new(
            url.clone(),
            ConnectomeStore::new(),
            TsdbConfig {
                data_dir: cold_dir.path().join("tsdb"),
                chunk_duration_ms: 100,
                ..Default::default()
            },
            VolumetricConfig {
                endpoint: Some("http://127.0.0.1:9".to_string()),
                ..Default::default()
            },
            AuditConfig::new(cold_dir.path().join("audit")),
            verifier.clone(),
        )
        .await
        .expect("cold config"),
    )
    .await
    .expect("cold core");

    let got = cold
        .get_subject(&subject_tok, &subject_id)
        .await
        .expect("get_subject")
        .expect("subject exists");
    assert_eq!(got.species, "mouse");
    assert_eq!(got.date_of_birth, None);

    let all = cold.list_subjects(&subject_tok, None, 1000, 0).await.expect("list_subjects");
    assert!(all.iter().any(|s| s.id == subject_id));

    let in_cohort = cold
        .list_subjects(&subject_tok, Some(&cohort_id), 100, 0)
        .await
        .expect("list_subjects by cohort");
    assert_eq!(in_cohort.len(), 1);

    let members =
        cold.get_cohort_members(&cohort_tok, &cohort_id).await.expect("get_cohort_members");
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].id, subject_id);

    let got_session = cold
        .get_session(&session_tok, &session_id)
        .await
        .expect("get_session")
        .expect("session exists");
    assert_eq!(got_session.subject_id, subject_id);

    let sessions =
        cold.list_sessions(&session_tok, &subject_id, 100, 0).await.expect("list_sessions");
    assert_eq!(sessions.len(), 1);

    let classes = cold.list_data_classes(&class_tok).await.expect("list_data_classes");
    let found =
        classes.iter().find(|c| c.class_name == class_name).expect("registered class listed");
    assert_eq!(found.retention_days, Some(30));
    assert!(found.requires_irb);
}
