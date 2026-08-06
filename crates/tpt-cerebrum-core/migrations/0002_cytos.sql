-- Phase 2 (cytos) schema extensions.
-- Adds the relational tables backing scRNA-seq / spatial-transcriptomics ingestion:
--   * expression_matrices      -- metadata + storage pointer for the [cells x genes] matrix
--   * spatial_coordinates      -- per-spot / per-cell MNI152 (or tissue) coordinates
--   * cell_annotations         -- Scanpy-derived cell-type / cluster / marker-gene labels
-- The dense matrix itself is stored in the object store (MinIO/S3) as Parquet; these
-- tables hold the lookup metadata so cross-scale queries can resolve a region's cells
-- and their expression without scanning the raw matrix.

CREATE TABLE IF NOT EXISTS expression_matrices (
    dataset_id     TEXT PRIMARY KEY,
    subject_id     TEXT NOT NULL,
    session_id     TEXT NOT NULL,
    data_class     TEXT NOT NULL,              -- 'scrna_seq' | 'spatial_transcriptomics'
    format         TEXT NOT NULL,              -- 'dense' | 'csr' | 'parquet'
    storage_key    TEXT NOT NULL,              -- object-store key (MinIO/S3) for the matrix blob
    n_cells        INTEGER NOT NULL,
    n_genes        INTEGER NOT NULL,
    cell_node_ids  JSONB NOT NULL,             -- ordered list of connectome-store cell node ids (row index)
    gene_names     JSONB NOT NULL,             -- ordered list of (harmonized) gene symbols (column index)
    created_at     TIMESTAMPTZ NOT NULL
);

CREATE TABLE IF NOT EXISTS spatial_coordinates (
    spot_id        TEXT PRIMARY KEY,            -- connectome-store node id for the spot / cell
    subject_id     TEXT NOT NULL,
    session_id     TEXT NOT NULL,
    data_class     TEXT NOT NULL,              -- 'spatial_transcriptomics' | 'cytos'
    x              DOUBLE PRECISION NOT NULL,
    y              DOUBLE PRECISION NOT NULL,
    z              DOUBLE PRECISION NOT NULL,
    coordinate_space TEXT NOT NULL DEFAULT 'mni152',  -- 'mni152' | 'tissue'
    scale_factors  JSONB,                      -- Visium scalefactors, etc.
    created_at     TIMESTAMPTZ NOT NULL
);

CREATE TABLE IF NOT EXISTS cell_annotations (
    dataset_id     TEXT NOT NULL,
    cell_barcode   TEXT NOT NULL,
    cell_node_id   TEXT NOT NULL,
    cell_type      TEXT NOT NULL,
    cluster_id     INTEGER,
    confidence     DOUBLE PRECISION,
    marker_genes   JSONB,                      -- map of cell_type -> [gene_symbol]
    created_at     TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (dataset_id, cell_barcode)
);

CREATE INDEX IF NOT EXISTS idx_expression_matrices_subject ON expression_matrices (subject_id);
CREATE INDEX IF NOT EXISTS idx_spatial_coordinates_subject ON spatial_coordinates (subject_id, session_id);
CREATE INDEX IF NOT EXISTS idx_cell_annotations_dataset ON cell_annotations (dataset_id);
