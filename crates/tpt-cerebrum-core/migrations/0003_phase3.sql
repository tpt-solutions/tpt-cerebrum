-- Phase 3 (simulacrum + praxis) schema extensions.
-- Adds the relational tables backing the Phase 3 theoretical/behavioral core:
--   * simulation_runs         -- metadata + parameter sets + calibration targets for biophysical/mean-field runs
--   * simulation_outputs      -- which connectome-store nodes/edges a run touched + trajectory storage pointer
--   * psychometric_results    -- longitudinal cognitive-testing scores + fitted drift-diffusion params
--   * behavioral_sessions     -- time-locked behavioral tracking sessions joined to tsdb neural recordings
-- Dense simulation trajectories are stored in tpt-cerebrum-tsdb; connectome scope
-- is stored as a connectome-store pointer so a run can be re-associated with the
-- exact graph it simulated.

CREATE TABLE IF NOT EXISTS simulation_runs (
    run_id          TEXT PRIMARY KEY,
    subject_id      TEXT NOT NULL,
    session_id      TEXT NOT NULL,
    model_type      TEXT NOT NULL,               -- 'hodgkin_huxley' | 'izhikevich' | 'neural_mass' | 'predictive_coding' | 'rl'
    solver          TEXT NOT NULL,               -- 'euler' | 'rk4' | 'adaptive'
    gpu_accelerated BOOLEAN NOT NULL DEFAULT FALSE,
    duration_ms     DOUBLE PRECISION NOT NULL,
    dt_ms           DOUBLE PRECISION NOT NULL,
    parameters      JSONB NOT NULL,              -- model parameter set (key/value)
    calibration_target TEXT,                     -- optional held-out empirical target identifier
    created_at      TIMESTAMPTZ NOT NULL
);

CREATE TABLE IF NOT EXISTS simulation_outputs (
    run_id          TEXT NOT NULL REFERENCES simulation_runs (run_id) ON DELETE CASCADE,
    subject_id      TEXT NOT NULL,
    session_id      TEXT NOT NULL,
    connectome_ref  TEXT,                        -- connectome-store pointer (subject/session graph)
    trajectory_key  TEXT,                        -- tsdb pointer for the simulated trajectories
    lfp_key         TEXT,                        -- tsdb pointer for the macro-scale LFP/EEG proxy
    mean_output     DOUBLE PRECISION,            -- mean of the macro-scale signal (summary metric)
    created_at      TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (run_id, subject_id, session_id)
);

CREATE TABLE IF NOT EXISTS psychometric_results (
    test_id         TEXT PRIMARY KEY,
    subject_id      TEXT NOT NULL,
    session_id      TEXT NOT NULL,
    test_type       TEXT NOT NULL,               -- 'n_back' | 'stroop' | 'flanker' | 'go_no_go' | 'digit_span' | 'trail_making'
    score           DOUBLE PRECISION NOT NULL,
    percentile      DOUBLE PRECISION,
    accuracy        DOUBLE PRECISION,
    reaction_times  JSONB,                       -- raw RT vector (seconds)
    drift_rate      DOUBLE PRECISION,            -- fitted DDM drift rate
    boundary_sep    DOUBLE PRECISION,            -- fitted DDM boundary separation
    non_decision_t  DOUBLE PRECISION,            -- fitted DDM non-decision time
    administered_at  TIMESTAMPTZ NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL
);

CREATE TABLE IF NOT EXISTS behavioral_sessions (
    behavioral_session_id TEXT PRIMARY KEY,
    subject_id      TEXT NOT NULL,
    session_id      TEXT NOT NULL,               -- linked neural recording session (time-lock key)
    tracking_type   TEXT NOT NULL,               -- 'deeplabcut' | 'eye_tracking' | 'motion_capture' | 'custom'
    frame_rate_hz   DOUBLE PRECISION NOT NULL,
    n_frames        INTEGER NOT NULL,
    feature_names   JSONB NOT NULL,              -- behavioral channel names
    tsdb_subject    TEXT NOT NULL,               -- tsdb namespace the tracking was written under
    tsdb_session    TEXT NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_simulation_runs_subject ON simulation_runs (subject_id, session_id);
CREATE INDEX IF NOT EXISTS idx_simulation_outputs_run ON simulation_outputs (run_id);
CREATE INDEX IF NOT EXISTS idx_psychometric_subject ON psychometric_results (subject_id, session_id);
CREATE INDEX IF NOT EXISTS idx_behavioral_sessions_session ON behavioral_sessions (session_id);
