-- Initial schema for tpt-cerebrum core data-access layer.
-- Mirrors the queries issued by the `CerebrumCore` helper methods.

CREATE TABLE IF NOT EXISTS subjects (
    id            TEXT PRIMARY KEY,
    external_id   TEXT,
    species       TEXT NOT NULL,
    strain        TEXT,
    sex           TEXT,
    date_of_birth TIMESTAMPTZ,
    genotype      TEXT,
    created_at    TIMESTAMPTZ NOT NULL,
    updated_at    TIMESTAMPTZ NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    id           TEXT PRIMARY KEY,
    subject_id   TEXT NOT NULL,
    session_type TEXT NOT NULL,
    start_time   TIMESTAMPTZ NOT NULL,
    end_time     TIMESTAMPTZ,
    description  TEXT,
    created_at   TIMESTAMPTZ NOT NULL,
    updated_at   TIMESTAMPTZ NOT NULL
);

CREATE TABLE IF NOT EXISTS cohorts (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    description TEXT,
    created_at  TIMESTAMPTZ NOT NULL,
    updated_at  TIMESTAMPTZ NOT NULL
);

CREATE TABLE IF NOT EXISTS cohort_memberships (
    cohort_id TEXT NOT NULL,
    subject_id TEXT NOT NULL,
    added_at   TIMESTAMPTZ NOT NULL,
    added_by   TEXT NOT NULL,
    PRIMARY KEY (cohort_id, subject_id)
);

CREATE TABLE IF NOT EXISTS data_class_registry (
    class_name     TEXT PRIMARY KEY,
    description    TEXT NOT NULL,
    requires_irb   BOOLEAN NOT NULL,
    retention_days INTEGER,
    created_at     TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_subjects_external_id ON subjects (external_id);
CREATE INDEX IF NOT EXISTS idx_sessions_subject_id ON sessions (subject_id);
CREATE INDEX IF NOT EXISTS idx_cohort_memberships_cohort_id ON cohort_memberships (cohort_id);
CREATE INDEX IF NOT EXISTS idx_cohort_memberships_subject_id ON cohort_memberships (subject_id);
