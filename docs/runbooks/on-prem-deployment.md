# On-Prem Deployment — Ingest + Sim Stack

**Phase:** Phase 4 — federated / on-prem packaging.
**Goal:** deploy the full `tpt-cerebrum` ingest + simulation stack at a partner site by
reusing the Helm chart maintained since Phase 0 (no bespoke per-site manifests).

## 1. What is packaged

The chart (`deploy/helm/tpt-cerebrum`) now mirrors the docker-compose stack 1:1 and adds the
Phase 4 ingest + sim services:

| Service | Template | Default | Purpose |
|---|---|---|---|
| minio | `minio.yaml` | on | S3-compatible object store |
| connectome-store | `connectome-store.yaml` | on | custom graph engine |
| tsdb | `tsdb.yaml` | on | custom high-frequency TSDB |
| api | `api.yaml` | on | capability + audit gated API |
| frontend | `frontend.yaml` | on | React/TS viewer |
| ingest | `ingest.yaml` | **on** | Phase 1 edge-stream host ingestion (new) |
| simulation | `simulation.yaml` | off (Job) | Phase 3 simulacrum batch (new) |
| cytos-ingest | `cytos-ingest.yaml` | off | Phase 2 single-cell/spatial |

The `ingest` service runs `tpt-cerebrum-stream` host ingestion; the `simulation` service is a
`Job` that runs `tpt-cerebrum-simulacrum` and persists to tsdb/connectome-store. Both are
capability + audit gated exactly like every other service.

## 2. Deploy

```bash
# Pin a release and render to sanity-check
helm template tpt-cerebrum ./deploy/helm/tpt-cerebrum \
  --set ingest.enabled=true --set simulation.enabled=true > rendered.yaml

# Install into a fresh namespace
helm upgrade --install tpt-cerebrum ./deploy/helm/tpt-cerebrum \
  --namespace tpt-cerebrum --create-namespace \
  --set ingest.enabled=true --set simulation.enabled=true \
  -f deploy/helm/tpt-cerebrum/values-secrets.yaml.example   # after filling secrets

# Validate on kind/minikube (mirrors CI)
kind create cluster --name tpt-cerebrum
helm upgrade --install tpt-cerebrum ./deploy/helm/tpt-cerebrum --namespace tpt-cerebrum --create-namespace
kubectl -n tpt-cerebrum rollout status deploy/tpt-cerebrum-ingest
kubectl -n tpt-cerebrum rollout status deploy/tpt-cerebrum-api
```

## 3. Federation wiring (partner pilot)

For a partner-site pilot (see `partner-site-pilot.md`), the *same* chart is installed at the
partner. The only site-specific inputs are:

- a **pre-shared `FederatedKey`** for the encrypted weight-return protocol
  (`tpt-cerebrum-federation::weight`), distributed out-of-band (not in the chart);
- the **root capability verifying key** (or a delegated federation issuer) so the partner's
  tokens verify against central's expectations;
- `values-secrets.yaml` with the partner's MinIO / store credentials.

No code changes are required to federate — the chart is the deployment unit.

## 4. Rollback

`helm rollback tpt-cerebrum <revision> -n tpt-cerebrum`. Persisted volumes
(`connectome-store`, `tsdb`, `ingest`, `minio`) are retained across rollback, so data is not
lost; only the running image/args change.
