# tpt-cerebrum-api

The HTTP layer of [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum). It builds a router over every domain crate, using a small layer on [hyper](https://crates.io/crates/hyper) 1.x and ships the `tpt-cerebrum-api` binary, which constructs all modules from environment variables and serves the router.

## Status

Phase 1 and later. Every route is registered and every domain module is constructed at startup. Each endpoint is only as complete as the crate behind it, so read the [Known limitations](#known-limitations) before relying on a route.

## What it provides

- `create_router(&ApiConfig, AppState) -> Router`: builds the complete route table.
- `ApiConfig` and `AppState`: configuration and shared state handed to every handler.
- `ApiError`: the error type handlers return.
- Capability-token authentication middleware and audit logging, as described in the crate docs.
- The `tpt-cerebrum-api` binary (`src/main.rs`), which opens the audit ledger, capability verifier, connectome store, time-series database, volumetric store and core data layer, then serves HTTP.

## Running

```bash
cargo run -p tpt-cerebrum-api --bin tpt-cerebrum-api

# In another shell
curl -f http://localhost:8080/health
```

Configuration comes from environment variables:

| Variable            | Default                                                 | Purpose                                                |
|---------------------|---------------------------------------------------------|--------------------------------------------------------|
| `API_ADDR`          | `0.0.0.0:8080`                                          | Bind address                                           |
| `API_CORS_ORIGINS`  | `http://localhost:3000`                                 | Comma-separated list of allowed CORS origins           |
| `DATABASE_URL`      | `postgres://postgres:postgres@localhost:5432/cerebrum`  | PostgreSQL connection string for `tpt-cerebrum-core`   |
| `AUDIT_DATA_DIR`    | `./data/audit.db`                                       | Path of the hash-chained audit ledger                  |
| `TSDB_DATA_DIR`     | `./data/tsdb`                                           | Directory for time-series chunks                       |
| `CEREBRUM_ROOT_KEY` | unset, which generates an ephemeral dev key per start   | Base64-encoded Ed25519 root key used to sign capability tokens |

Because the default root key is ephemeral, tokens issued before a restart stop verifying after it. Set `CEREBRUM_ROOT_KEY` for anything that outlives one process.

## Routes

| Area              | Method and path                                                                                                                                                                  |
|-------------------|----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| Health and auth   | `GET /health`, `POST /auth/issue`, `POST /auth/verify`                                                                                                                           |
| Subjects          | `GET`/`POST /subjects`, `GET`/`PUT`/`DELETE /subjects/:id`, `GET /subjects/:id/sessions`                                                                                         |
| Sessions          | `POST /sessions`, `GET`/`PUT`/`DELETE /sessions/:id`                                                                                                                             |
| Cohorts           | `GET`/`POST /cohorts`, `GET`/`PUT`/`DELETE /cohorts/:id`, `GET`/`POST /cohorts/:id/members`                                                                                      |
| Connectome        | `GET /connectome/structural/:subject_id`, `GET /connectome/functional/:subject_id/:session_id`, `GET /connectome/metrics/:subject_id`, `GET /connectome/neighbors/:node_id`, `GET /connectome/k-hop/:node_id`, `POST /connectome/subgraph`, `POST /connectome/tractography`, `POST /connectome/functional-connectivity` |
| Electrophysiology | `POST /ephys/ingest`, `GET /ephys/spike-sorting/:subject_id/:session_id/:channel_id`, `GET /ephys/lfp/:subject_id/:session_id/:channel_id`, `POST /ephys/erp/:subject_id/:session_id/:channel_id`, `POST /ephys/cfc/:subject_id/:session_id`, `GET /ephys/synchrony/:subject_id/:session_id` |
| Cytology          | `POST /cytos/scrnaseq`, `POST /cytos/spatial`, `POST /cytos/annotate/:subject_id/:session_id/:dataset_id`, `POST /cytos/map-atlas/:subject_id/:session_id/:dataset_id`, `GET /cytos/cross-scale/:region_id`, `POST /cytos/gene-expression` |
| Volumetric        | `POST /volumetric/upload`, `GET /volumetric/:object_id`, `GET /volumetric/:object_id/download`, `POST /volumetric/:object_id/zarr`, `GET /volumetric/:object_id/subvolume`, `GET /volumetric/list/:subject_id` |
| Time series       | `GET`/`POST /tsdb/channels`, `POST /tsdb/write`, `POST /tsdb/query`, `POST /tsdb/query/aggregate`                                                                               |
| Data classes      | `GET`/`POST /data-classes`                                                                                                                                                       |
| Audit             | `POST /audit/query`, `GET /audit/integrity`, `POST /audit/report`                                                                                                                |
| Capabilities      | `POST /capability/verify`, `POST /capability/attenuate`                                                                                                                          |
| Federation        | `POST /federation/reconcile`                                                                                                                                                     |
| Soma interop      | `POST /soma/query`                                                                                                                                                               |
| Metrics           | `GET /metrics`                                                                                                                                                                   |

## Workspace dependencies

The API depends on every domain crate: `tpt-cerebrum-core`, `-capability`, `-audit`, `-nexus`, `-chronos`, `-cytos`, `-volumetric`, `-tsdb`, `-connectome-store`, `-federation`, `-soma` and `-stream`. It is the only crate that links them all together.

## Testing

```bash
cargo test -p tpt-cerebrum-api
```

Route tests call the router directly and over a local socket (see the `web` module), and property tests use `proptest`.

## Known limitations

- The subject, session, cohort and metadata routes go through `tpt-cerebrum-core`, which needs the PostgreSQL instance named by `DATABASE_URL`.
- The quick-start in the project README calls `POST /auth/issue` without credentials. Review that route's access control before exposing the service beyond a development machine.
- Handlers inherit the limitations of the crates they call. The most important are listed in [`tpt-cerebrum-capability`](../tpt-cerebrum-capability/README.md#known-limitations), [`tpt-cerebrum-volumetric`](../tpt-cerebrum-volumetric/README.md#known-limitations), and [`tpt-cerebrum-tsdb`](../tpt-cerebrum-tsdb/README.md#known-limitations).

## Related

- [Project README](https://github.com/tpt-solutions/tpt-cerebrum/blob/master/README.md): architecture, Docker Compose and Helm deployment, end-to-end example.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
