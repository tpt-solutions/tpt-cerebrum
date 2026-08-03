"""
Shared Arrow schema definitions for tpt-cerebrum.

This module defines the canonical Arrow schemas used across all crates
for cross-language data interchange (Rust, Python, TypeScript via Arrow JS).

Versioning policy: ADDITIVE ONLY. Fields can be added with new field IDs,
but existing fields must never be removed or reordered.
"""

import pyarrow as pa

# =============================================================================
# CONNECTOME SCHEMAS
# =============================================================================

# Node schema for connectome graphs
# Field IDs are stable identifiers for schema evolution
CONNECTOME_NODE_SCHEMA = pa.schema([
    pa.field("id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("label", pa.string(), nullable=True, metadata={b"field_id": b"2"}),
    pa.field("type", pa.int32(), nullable=False, metadata={b"field_id": b"3"}),  # NodeType enum
    pa.field("attributes", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"4"}),
    pa.field("x", pa.float64(), nullable=True, metadata={b"field_id": b"5"}),
    pa.field("y", pa.float64(), nullable=True, metadata={b"field_id": b"6"}),
    pa.field("z", pa.float64(), nullable=True, metadata={b"field_id": b"7"}),
], metadata={b"schema_name": b"connectome_node", b"version": b"1"})

# Edge schema for connectome graphs
CONNECTOME_EDGE_SCHEMA = pa.schema([
    pa.field("id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("source", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("target", pa.string(), nullable=False, metadata={b"field_id": b"3"}),
    pa.field("type", pa.int32(), nullable=False, metadata={b"field_id": b"4"}),  # EdgeType enum
    pa.field("weight", pa.float64(), nullable=False, metadata={b"field_id": b"5"}),
    pa.field("attributes", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"6"}),
], metadata={b"schema_name": b"connectome_edge", b"version": b"1"})

# Graph metadata schema
CONNECTOME_GRAPH_SCHEMA = pa.schema([
    pa.field("id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("subject_id", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("session_id", pa.string(), nullable=False, metadata={b"field_id": b"3"}),
    pa.field("atlas", pa.string(), nullable=False, metadata={b"field_id": b"4"}),
    pa.field("created_at", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"5"}),
    pa.field("metadata", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"6"}),
], metadata={b"schema_name": b"connectome_graph", b"version": b"1"})

# Graph metrics schema
CONNECTOME_METRICS_SCHEMA = pa.schema([
    pa.field("graph_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("small_worldness", pa.float64(), nullable=True, metadata={b"field_id": b"2"}),
    pa.field("modularity", pa.float64(), nullable=True, metadata={b"field_id": b"3"}),
    pa.field("rich_club_coefficient", pa.float64(), nullable=True, metadata={b"field_id": b"4"}),
    pa.field("global_efficiency", pa.float64(), nullable=True, metadata={b"field_id": b"5"}),
    pa.field("local_efficiency", pa.float64(), nullable=True, metadata={b"field_id": b"6"}),
    pa.field("clustering_coefficient", pa.float64(), nullable=True, metadata={b"field_id": b"7"}),
    pa.field("characteristic_path_length", pa.float64(), nullable=True, metadata={b"field_id": b"8"}),
    pa.field("computed_at", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"9"}),
], metadata={b"schema_name": b"connectome_metrics", b"version": b"1"})

# Node-level metrics (for per-node graph metrics)
CONNECTOME_NODE_METRICS_SCHEMA = pa.schema([
    pa.field("graph_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("node_id", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("degree", pa.int32(), nullable=True, metadata={b"field_id": b"3"}),
    pa.field("betweenness_centrality", pa.float64(), nullable=True, metadata={b"field_id": b"4"}),
    pa.field("closeness_centrality", pa.float64(), nullable=True, metadata={b"field_id": b"5"}),
    pa.field("eigenvector_centrality", pa.float64(), nullable=True, metadata={b"field_id": b"6"}),
    pa.field("clustering_coefficient", pa.float64(), nullable=True, metadata={b"field_id": b"7"}),
    pa.field("local_efficiency", pa.float64(), nullable=True, metadata={b"field_id": b"8"}),
    pa.field("computed_at", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"9"}),
], metadata={b"schema_name": b"connectome_node_metrics", b"version": b"1"})

# =============================================================================
# TIME-SERIES SCHEMAS
# =============================================================================

# Channel metadata schema
TIMESERIES_CHANNEL_SCHEMA = pa.schema([
    pa.field("id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("name", pa.string(), nullable=True, metadata={b"field_id": b"2"}),
    pa.field("montage", pa.string(), nullable=True, metadata={b"field_id": b"3"}),
    pa.field("sample_rate", pa.float64(), nullable=False, metadata={b"field_id": b"4"}),
    pa.field("units", pa.string(), nullable=True, metadata={b"field_id": b"5"}),
    pa.field("type", pa.int32(), nullable=False, metadata={b"field_id": b"6"}),  # ChannelType enum
    pa.field("x", pa.float64(), nullable=True, metadata={b"field_id": b"7"}),
    pa.field("y", pa.float64(), nullable=True, metadata={b"field_id": b"8"}),
    pa.field("z", pa.float64(), nullable=True, metadata={b"field_id": b"9"}),
    pa.field("attributes", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"10"}),
], metadata={b"schema_name": b"timeseries_channel", b"version": b"1"})

# Waveform chunk schema (for high-frequency data)
# Uses a compact representation: samples are stored as a list of lists (channel-major)
TIMESERIES_CHUNK_SCHEMA = pa.schema([
    pa.field("chunk_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("subject_id", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("session_id", pa.string(), nullable=False, metadata={b"field_id": b"3"}),
    pa.field("channel_ids", pa.list_(pa.string()), nullable=False, metadata={b"field_id": b"4"}),
    pa.field("start_ns", pa.int64(), nullable=False, metadata={b"field_id": b"5"}),
    pa.field("end_ns", pa.int64(), nullable=False, metadata={b"field_id": b"6"}),
    # Samples stored as List<List<Float64>> - outer list is channels, inner is time samples
    pa.field("samples", pa.list_(pa.list_(pa.float64())), nullable=False, metadata={b"field_id": b"7"}),
    pa.field("compression", pa.int32(), nullable=False, metadata={b"field_id": b"8"}),  # CompressionType enum
    pa.field("written_at", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"9"}),
], metadata={b"schema_name": b"timeseries_chunk", b"version": b"1"})

# Session info schema
TIMESERIES_SESSION_SCHEMA = pa.schema([
    pa.field("session_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("subject_id", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("start_time", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"3"}),
    pa.field("end_time", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"4"}),
    pa.field("channels", pa.list_(TIMESERIES_CHANNEL_SCHEMA), nullable=True, metadata={b"field_id": b"5"}),
    pa.field("metadata", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"6"}),
], metadata={b"schema_name": b"timeseries_session", b"version": b"1"})

# =============================================================================
# VOLUMETRIC SCHEMAS
# =============================================================================

# Volume metadata schema
VOLUMETRIC_METADATA_SCHEMA = pa.schema([
    pa.field("volume_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("subject_id", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("session_id", pa.string(), nullable=False, metadata={b"field_id": b"3"}),
    pa.field("modality", pa.string(), nullable=False, metadata={b"field_id": b"4"}),
    pa.field("format", pa.string(), nullable=False, metadata={b"field_id": b"5"}),
    pa.field("file_path", pa.string(), nullable=False, metadata={b"field_id": b"6"}),
    pa.field("file_size_bytes", pa.int64(), nullable=False, metadata={b"field_id": b"7"}),
    pa.field("checksum_sha256", pa.string(), nullable=False, metadata={b"field_id": b"8"}),
    pa.field("voxel_size_mm", pa.list_(pa.float64(), 3), nullable=False, metadata={b"field_id": b"9"}),
    pa.field("dimensions", pa.list_(pa.int32(), 4), nullable=False, metadata={b"field_id": b"10"}),
    pa.field("coordinate_space", pa.string(), nullable=False, metadata={b"field_id": b"11"}),
    pa.field("affine_matrix", pa.list_(pa.float64(), 16), nullable=False, metadata={b"field_id": b"12"}),
    pa.field("acquired_at", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"13"}),
    pa.field("metadata", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"14"}),
], metadata={b"schema_name": b"volumetric_metadata", b"version": b"1"})

# Derivative volume schema
VOLUMETRIC_DERIVATIVE_SCHEMA = pa.schema([
    pa.field("derivative_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("source_volume_id", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("type", pa.int32(), nullable=False, metadata={b"field_id": b"3"}),  # DerivativeType enum
    pa.field("file_path", pa.string(), nullable=False, metadata={b"field_id": b"4"}),
    pa.field("file_size_bytes", pa.int64(), nullable=False, metadata={b"field_id": b"5"}),
    pa.field("checksum_sha256", pa.string(), nullable=False, metadata={b"field_id": b"6"}),
    pa.field("parameters", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"7"}),
    pa.field("created_at", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"8"}),
], metadata={b"schema_name": b"volumetric_derivative", b"version": b"1"})

# Zarr array metadata schema
VOLUMETRIC_ZARR_ARRAY_SCHEMA = pa.schema([
    pa.field("array_path", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("shape", pa.list_(pa.int64()), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("chunks", pa.list_(pa.int64()), nullable=False, metadata={b"field_id": b"3"}),
    pa.field("dtype", pa.string(), nullable=False, metadata={b"field_id": b"4"}),
    pa.field("compressor", pa.string(), nullable=True, metadata={b"field_id": b"5"}),
    pa.field("compression_level", pa.int32(), nullable=True, metadata={b"field_id": b"6"}),
    pa.field("attributes", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"7"}),
], metadata={b"schema_name": b"volumetric_zarr_array", b"version": b"1"})

# =============================================================================
# CORE METADATA SCHEMAS (subjects, sessions, cohorts)
# =============================================================================

# Subject schema
SUBJECT_SCHEMA = pa.schema([
    pa.field("subject_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("species", pa.string(), nullable=True, metadata={b"field_id": b"2"}),
    pa.field("strain", pa.string(), nullable=True, metadata={b"field_id": b"3"}),
    pa.field("sex", pa.string(), nullable=True, metadata={b"field_id": b"4"}),
    pa.field("date_of_birth", pa.date32(), nullable=True, metadata={b"field_id": b"5"}),
    pa.field("genotype", pa.string(), nullable=True, metadata={b"field_id": b"6"}),
    pa.field("metadata", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"7"}),
    pa.field("created_at", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"8"}),
    pa.field("updated_at", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"9"}),
], metadata={b"schema_name": b"subject", b"version": b"1"})

# Session schema
SESSION_SCHEMA = pa.schema([
    pa.field("session_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("subject_id", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("cohort_id", pa.string(), nullable=True, metadata={b"field_id": b"3"}),
    pa.field("session_type", pa.string(), nullable=True, metadata={b"field_id": b"4"}),  # "imaging", "electrophysiology", "behavioral"
    pa.field("start_time", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"5"}),
    pa.field("end_time", pa.timestamp("ns"), nullable=True, metadata={b"field_id": b"6"}),
    pa.field("metadata", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"7"}),
    pa.field("created_at", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"8"}),
], metadata={b"schema_name": b"session", b"version": b"1"})

# Cohort schema
COHORT_SCHEMA = pa.schema([
    pa.field("cohort_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("name", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("description", pa.string(), nullable=True, metadata={b"field_id": b"3"}),
    pa.field("metadata", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"4"}),
    pa.field("created_at", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"5"}),
], metadata={b"schema_name": b"cohort", b"version": b"1"})

# Cohort membership schema
COHORT_MEMBERSHIP_SCHEMA = pa.schema([
    pa.field("cohort_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("subject_id", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("joined_at", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"3"}),
    pa.field("metadata", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"4"}),
], metadata={b"schema_name": b"cohort_membership", b"version": b"1"})

# Data class registry schema
DATA_CLASS_SCHEMA = pa.schema([
    pa.field("data_class", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("description", pa.string(), nullable=True, metadata={b"field_id": b"2"}),
    pa.field("storage_backend", pa.string(), nullable=False, metadata={b"field_id": b"3"}),  # "connectome-store", "tsdb", "volumetric"
    pa.field("schema_name", pa.string(), nullable=False, metadata={b"field_id": b"4"}),  # References Arrow schema name
    pa.field("retention_policy", pa.string(), nullable=True, metadata={b"field_id": b"5"}),
    pa.field("created_at", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"6"}),
], metadata={b"schema_name": b"data_class", b"version": b"1"})

# =============================================================================
# SECURITY SCHEMAS
# =============================================================================

# Capability token schema
CAPABILITY_TOKEN_SCHEMA = pa.schema([
    pa.field("token_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("subject", pa.string(), nullable=False, metadata={b"field_id": b"2"}),  # Researcher ID
    pa.field("resource_class", pa.string(), nullable=False, metadata={b"field_id": b"3"}),  # Data class
    pa.field("cohort_scope", pa.string(), nullable=True, metadata={b"field_id": b"4"}),
    pa.field("dataset_scope", pa.string(), nullable=True, metadata={b"field_id": b"5"}),
    pa.field("action", pa.string(), nullable=False, metadata={b"field_id": b"6"}),  # "read", "write", "admin"
    pa.field("expiry", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"7"}),
    pa.field("nonce", pa.string(), nullable=False, metadata={b"field_id": b"8"}),
    pa.field("parent_token_id", pa.string(), nullable=True, metadata={b"field_id": b"9"}),  # For attenuation
    pa.field("issued_at", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"10"}),
    pa.field("revoked", pa.bool_(), nullable=False, metadata={b"field_id": b"11"}),
], metadata={b"schema_name": b"capability_token", b"version": b"1"})

# Audit event schema
AUDIT_EVENT_SCHEMA = pa.schema([
    pa.field("event_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("actor", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("resource_class", pa.string(), nullable=False, metadata={b"field_id": b"3"}),
    pa.field("action", pa.string(), nullable=False, metadata={b"field_id": b"4"}),
    pa.field("subject_scope", pa.string(), nullable=True, metadata={b"field_id": b"5"}),
    pa.field("cohort_scope", pa.string(), nullable=True, metadata={b"field_id": b"6"}),
    pa.field("timestamp", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"7"}),
    pa.field("query_fingerprint", pa.string(), nullable=True, metadata={b"field_id": b"8"}),
    pa.field("outcome", pa.string(), nullable=False, metadata={b"field_id": b"9"}),  # "success", "denied", "error"
    pa.field("prev_row_hash", pa.string(), nullable=True, metadata={b"field_id": b"10"}),
    pa.field("row_hash", pa.string(), nullable=False, metadata={b"field_id": b"11"}),
], metadata={b"schema_name": b"audit_event", b"version": b"1"})

# =============================================================================
# SIMULATION SCHEMAS (Phase 3)
# =============================================================================

# Simulation run metadata
SIMULATION_RUN_SCHEMA = pa.schema([
    pa.field("run_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("model_type", pa.string(), nullable=False, metadata={b"field_id": b"2"}),  # "hh", "izhikevich", "neural-mass", "mean-field"
    pa.field("parameters", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"3"}),
    pa.field("duration_ms", pa.float64(), nullable=False, metadata={b"field_id": b"4"}),
    pa.field("dt_ms", pa.float64(), nullable=False, metadata={b"field_id": b"5"}),
    pa.field("solver", pa.string(), nullable=True, metadata={b"field_id": b"6"}),
    pa.field("subject_id", pa.string(), nullable=True, metadata={b"field_id": b"7"}),
    pa.field("session_id", pa.string(), nullable=True, metadata={b"field_id": b"8"}),
    pa.field("status", pa.string(), nullable=False, metadata={b"field_id": b"9"}),  # "pending", "running", "completed", "failed"
    pa.field("started_at", pa.timestamp("ns"), nullable=True, metadata={b"field_id": b"10"}),
    pa.field("completed_at", pa.timestamp("ns"), nullable=True, metadata={b"field_id": b"11"}),
    pa.field("created_at", pa.timestamp("ns"), nullable=False, metadata={b"field_id": b"12"}),
], metadata={b"schema_name": b"simulation_run", b"version": b"1"})

# Simulation output (stored in TSDB as time-series)
SIMULATION_OUTPUT_SCHEMA = pa.schema([
    pa.field("run_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("node_id", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("variable", pa.string(), nullable=False, metadata={b"field_id": b"3"}),  # "voltage", "current", "calcium", etc.
    pa.field("time_ms", pa.float64(), nullable=False, metadata={b"field_id": b"4"}),
    pa.field("value", pa.float64(), nullable=False, metadata={b"field_id": b"5"}),
], metadata={b"schema_name": b"simulation_output", b"version": b"1"})

# =============================================================================
# BEHAVIORAL SCHEMAS (Phase 3)
# =============================================================================

# Behavioral tracking data
BEHAVIORAL_TRACKING_SCHEMA = pa.schema([
    pa.field("session_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("subject_id", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("timestamp_ns", pa.int64(), nullable=False, metadata={b"field_id": b"3"}),
    pa.field("tracking_type", pa.string(), nullable=False, metadata={b"field_id": b"4"}),  # "deeplabcut", "eye_tracking", "motion_capture"
    pa.field("body_parts", pa.list_(pa.string()), nullable=True, metadata={b"field_id": b"5"}),
    pa.field("positions", pa.list_(pa.list_(pa.float64())), nullable=True, metadata={b"field_id": b"6"}),  # [body_part][x,y,z]
    pa.field("confidence", pa.list_(pa.float64()), nullable=True, metadata={b"field_id": b"7"}),
    pa.field("metadata", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"8"}),
], metadata={b"schema_name": b"behavioral_tracking", b"version": b"1"})

# Psychometric data
PSYCHOMETRIC_SCHEMA = pa.schema([
    pa.field("session_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("subject_id", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("test_name", pa.string(), nullable=False, metadata={b"field_id": b"3"}),
    pa.field("timestamp_ns", pa.int64(), nullable=False, metadata={b"field_id": b"4"}),
    pa.field("score", pa.float64(), nullable=True, metadata={b"field_id": b"5"}),
    pa.field("reaction_time_ms", pa.float64(), nullable=True, metadata={b"field_id": b"6"}),
    pa.field("trial_data", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"7"}),
    pa.field("metadata", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"8"}),
], metadata={b"schema_name": b"psychometric", b"version": b"1"})

# =============================================================================
# PATHOLOGY SCHEMAS (Phase 4)
# =============================================================================

# Proteopathy diffusion (tau/amyloid)
PROTEOPATHY_DIFFUSION_SCHEMA = pa.schema([
    pa.field("subject_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("session_id", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("protein_type", pa.string(), nullable=False, metadata={b"field_id": b"3"}),  # "tau", "amyloid_beta", "alpha_synuclein"
    pa.field("region_id", pa.string(), nullable=False, metadata={b"field_id": b"4"}),
    pa.field("concentration", pa.float64(), nullable=False, metadata={b"field_id": b"5"}),
    pa.field("time_point", pa.float64(), nullable=False, metadata={b"field_id": b"6"}),  # Years from baseline
    pa.field("metadata", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"7"}),
], metadata={b"schema_name": b"proteopathy_diffusion", b"version": b"1"})

# Tumor infiltration
TUMOR_INFILTRATION_SCHEMA = pa.schema([
    pa.field("subject_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("session_id", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("tumor_type", pa.string(), nullable=False, metadata={b"field_id": b"3"}),
    pa.field("region_id", pa.string(), nullable=False, metadata={b"field_id": b"4"}),
    pa.field("infiltration_score", pa.float64(), nullable=False, metadata={b"field_id": b"5"}),
    pa.field("bbb_permeability", pa.float64(), nullable=True, metadata={b"field_id": b"6"}),
    pa.field("metadata", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"7"}),
], metadata={b"schema_name": b"tumor_infiltration", b"version": b"1"})

# =============================================================================
# SYMBIOSIS SCHEMAS (Phase 4)
# =============================================================================

# BCI decoding output
BCI_DECODING_SCHEMA = pa.schema([
    pa.field("session_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("subject_id", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("timestamp_ns", pa.int64(), nullable=False, metadata={b"field_id": b"3"}),
    pa.field("decoder_type", pa.string(), nullable=False, metadata={b"field_id": b"4"}),  # "kalman", "rnn", "transformer"
    pa.field("predicted_kinematics", pa.list_(pa.float64()), nullable=False, metadata={b"field_id": b"5"}),  # [x, y, z, vx, vy, vz]
    pa.field("confidence", pa.float64(), nullable=True, metadata={b"field_id": b"6"}),
    pa.field("metadata", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"7"}),
], metadata={b"schema_name": b"bci_decoding", b"version": b"1"})

# Neuromodulation simulation
NEUROMODULATION_SCHEMA = pa.schema([
    pa.field("subject_id", pa.string(), nullable=False, metadata={b"field_id": b"1"}),
    pa.field("session_id", pa.string(), nullable=False, metadata={b"field_id": b"2"}),
    pa.field("modality", pa.string(), nullable=False, metadata={b"field_id": b"3"}),  # "DBS", "TMS", "tDCS"
    pa.field("target_region", pa.string(), nullable=False, metadata={b"field_id": b"4"}),
    pa.field("parameters", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"5"}),
    pa.field("electric_field", pa.list_(pa.float64()), nullable=True, metadata={b"field_id": b"6"}),  # V/m at each region
    pa.field("metadata", pa.map_(pa.string(), pa.string()), nullable=True, metadata={b"field_id": b"7"}),
], metadata={b"schema_name": b"neuromodulation", b"version": b"1"})

# =============================================================================
# SCHEMA REGISTRY
# =============================================================================

# All schemas registered by name for easy lookup
SCHEMA_REGISTRY = {
    # Connectome
    "connectome_node": CONNECTOME_NODE_SCHEMA,
    "connectome_edge": CONNECTOME_EDGE_SCHEMA,
    "connectome_graph": CONNECTOME_GRAPH_SCHEMA,
    "connectome_metrics": CONNECTOME_METRICS_SCHEMA,
    "connectome_node_metrics": CONNECTOME_NODE_METRICS_SCHEMA,
    # Time-series
    "timeseries_channel": TIMESERIES_CHANNEL_SCHEMA,
    "timeseries_chunk": TIMESERIES_CHUNK_SCHEMA,
    "timeseries_session": TIMESERIES_SESSION_SCHEMA,
    # Volumetric
    "volumetric_metadata": VOLUMETRIC_METADATA_SCHEMA,
    "volumetric_derivative": VOLUMETRIC_DERIVATIVE_SCHEMA,
    "volumetric_zarr_array": VOLUMETRIC_ZARR_ARRAY_SCHEMA,
    # Core metadata
    "subject": SUBJECT_SCHEMA,
    "session": SESSION_SCHEMA,
    "cohort": COHORT_SCHEMA,
    "cohort_membership": COHORT_MEMBERSHIP_SCHEMA,
    "data_class": DATA_CLASS_SCHEMA,
    # Security
    "capability_token": CAPABILITY_TOKEN_SCHEMA,
    "audit_event": AUDIT_EVENT_SCHEMA,
    # Simulation (Phase 3)
    "simulation_run": SIMULATION_RUN_SCHEMA,
    "simulation_output": SIMULATION_OUTPUT_SCHEMA,
    # Behavioral (Phase 3)
    "behavioral_tracking": BEHAVIORAL_TRACKING_SCHEMA,
    "psychometric": PSYCHOMETRIC_SCHEMA,
    # Pathology (Phase 4)
    "proteopathy_diffusion": PROTEOPATHY_DIFFUSION_SCHEMA,
    "tumor_infiltration": TUMOR_INFILTRATION_SCHEMA,
    # Symbiosis (Phase 4)
    "bci_decoding": BCI_DECODING_SCHEMA,
    "neuromodulation": NEUROMODULATION_SCHEMA,
}


def get_schema(name: str) -> pa.Schema:
    """Get a schema by name."""
    if name not in SCHEMA_REGISTRY:
        raise KeyError(f"Schema '{name}' not found in registry")
    return SCHEMA_REGISTRY[name]


def validate_record_batch(batch: pa.RecordBatch, schema_name: str) -> bool:
    """Validate a record batch against a registered schema."""
    schema = get_schema(schema_name)
    return batch.schema.equals(schema)


def serialize_schema(schema: pa.Schema) -> bytes:
    """Serialize a schema to bytes for transport."""
    return schema.serialize()


def deserialize_schema(data: bytes) -> pa.Schema:
    """Deserialize a schema from bytes."""
    return pa.ipc.read_schema(pa.py_buffer(data))


if __name__ == "__main__":
    # Print all registered schemas
    print("Registered Arrow Schemas:")
    print("=" * 60)
    for name, schema in SCHEMA_REGISTRY.items():
        print(f"\n{name} (v{schema.metadata.get(b'version', b'1').decode()})")
        for field in schema:
            print(f"  {field.name}: {field.type} (nullable={field.nullable})")