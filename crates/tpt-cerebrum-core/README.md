# tpt-cerebrum-core

The shared data-access layer for [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). It owns the PostgreSQL schema for relational metadata, and it connects the three storage engines (connectome store, time-series database and volumetric store) behind one API for the domain crates and the HTTP layer.

## Status

Phase 1 through Phase 4 data model. Schema, migrations and the cross-scale join are in place. Some cross-scale joins are deferred; see [Known limitations](#known-limitations).

## What it provides

- **`CerebrumCore`**: the entry point. It holds the PostgreSQL pool, the time-series database, the volumetric store and the audit ledger, with in-memory caches for subjects, sessions and cohorts. It limits concurrent operations with a semaphore. Configure it with `CoreConfig`.
- **Relational records**: `Subject`, `Session`, `Cohort`, `CohortMembership`, and `DataClassRegistry`, the registry of data classes.
- **Migrations** in [`migrations/`](migrations/), applied by the built-in runner:
  - `0001_init.sql`: subjects, sessions, cohorts, cohort memberships, data-class registry.
  - `0002_cytos.sql`: expression matrices, spatial coordinates, cell annotations.
  - `0003_phase3.sql`: simulation runs and outputs, psychometric results, behavioural sessions.
- **Cross-scale queries** (`cross_scale` module): `cross_scale_join`, `UnifiedMscg`, `TauDiffusionModel`, `apply_tau_loads` and `affected_regions`. They link macro regions to the cells and genes that sit in them.
- **Simulation persistence**: `write_simulation_trajectories_to_tsdb` writes simulation output to the time-series store, and `SimulationPersistReceipt` records what was written.
- **Re-exports** of the audit and capability types, so callers can depend on this crate alone.
- **`CoreError`**: the error type.

## Usage

```rust
use tpt_cerebrum_core::{CerebrumCore, CoreConfig};

// Build CoreConfig from your environment (DATABASE_URL and the data directories),
// then construct the core. See src/lib.rs for the constructor and its arguments.
```

The API builds the core at startup. Use this crate directly when you write a new domain module or a batch job.

## Dependencies

- Workspace: `tpt-cerebrum-connectome-store`, `-tsdb`, `-volumetric`, `-capability`, `-audit`, `-tls`.
- External: `tokio-postgres` and `deadpool-postgres` (PostgreSQL), `object_store`, `dashmap`, `parking_lot`, `sprs`, `bytes`, `tokio`, `rustls`. TLS for PostgreSQL comes from `tpt-cerebrum-tls`.

## Testing

```bash
cargo test -p tpt-cerebrum-core
```

This crate requires a live PostgreSQL, so run its tests against one. `DATABASE_URL` points to that instance. The end-to-end tests in [`tpt-cerebrum-e2e`](../tpt-cerebrum-e2e/README.md) avoid this crate, so they run without a database.

## Known limitations

- **PostgreSQL is required** for the relational layer.
- **Some joins are deferred.** The cross-scale join links macro regions to micro-scale data. Joins against electrophysiology and clinical labels are deferred, as the module docs state.

## Related

- [`tpt-cerebrum-connectome-store`](../tpt-cerebrum-connectome-store/README.md), [`tpt-cerebrum-tsdb`](../tpt-cerebrum-tsdb/README.md), [`tpt-cerebrum-volumetric`](../tpt-cerebrum-volumetric/README.md): the storage engines this crate coordinates.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
