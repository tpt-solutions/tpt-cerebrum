# Helm Chart Validation on kind / minikube (Phase 1)

**Goal:** Prove the Phase 1 Helm chart is *genuinely deployable* (per the Phase 0 dual-path
mandate) on a local Kubernetes before promoting to a shared environment.

## 1. Prerequisites

- Docker (for the k8s node image) or a local container runtime.
- `kind` ≥ 0.20 or `minikube` ≥ 1.30.
- `helm` ≥ 3.12.
- Built images for `connectome-store`, `tsdb`, `api`, `frontend` (see `deploy/Dockerfile.*`).

## 2. Spin up a cluster

```bash
# kind (recommended for CI parity)
kind create cluster --name tpt-cerebrum-p1

# or minikube
minikube start --profile tpt-cerebrum-p1
```

## 3. Build & load images

```bash
# Build the std service images
docker build -f deploy/Dockerfile.connectome-store -t tpt-cerebrum/connectome-store:local .
docker build -f deploy/Dockerfile.tsdb            -t tpt-cerebrum/tsdb:local .
docker build -f deploy/Dockerfile.api             -t tpt-cerebrum/api:local .
docker build -f frontend/Dockerfile.dev           -t tpt-cerebrum/frontend:local .

# kind: load into the cluster node
kind load docker-image tpt-cerebrum/connectome-store:local \
                       tpt-cerebrum/tsdb:local \
                       tpt-cerebrum/api:local \
                       tpt-cerebrum/frontend:local --name tpt-cerebrum-p1
# minikube: point docker env at the minikube daemon, then rebuild, or use `minikube cache add`
```

## 4. Render & lint

```bash
helm lint deploy/helm/tpt-cerebrum
helm template tpt-cerebrum deploy/helm/tpt-cerebrum \
  --values deploy/helm/tpt-cerebrum/values-secrets.yaml.example \
  > /tmp/rendered.yaml   # inspect for obvious errors
```

## 5. Install the Phase 1 stack

```bash
helm upgrade --install tpt-cerebrum deploy/helm/tpt-cerebrum \
  --namespace tpt-cerebrum --create-namespace \
  --values deploy/helm/tpt-cerebrum/values-secrets.yaml.example \
  --set connectome-store.image.tag=local \
  --set tsdb.image.tag=local \
  --set api.image.tag=local \
  --set frontend.image.tag=local
```

## 6. Validate

```bash
kubectl -n tpt-cerebrum get pods
kubectl -n tpt-cerebrum rollout status deploy/api
kubectl -n tpt-cerebrum rollout status deploy/connectome-store
kubectl -n tpt-cerebrum rollout status deploy/tsdb
```

- Port-forward the API: `kubectl -n tpt-cerebrum port-forward svc/api 8080:8080`.
- Health: `curl -f localhost:8080/health` → `{"status":"healthy",...}`.
- Metrics: `curl -f localhost:8080/metrics` → Prometheus text.
- Audit integrity: `curl -f localhost:8080/audit/integrity` → `{"valid":true}`.
- Issue + verify a token, then run `cargo test -p tpt-cerebrum-e2e` style smoke calls.

## 7. Teardown

```bash
helm uninstall tpt-cerebrum -n tpt-cerebrum
kind delete cluster --name tpt-cerebrum-p1   # or: minikube delete -p tpt-cerebrum-p1
```

## 8. Known gaps / follow-ups

- MinIO is deployed as a single Pod for the pilot; promote to a tenant bucket before real data.
- The no_std `tpt-cerebrum-stream` firmware artifact is built by a separate toolchain image and
  is **not** part of this k8s stack (it targets edge devices, not the cluster).
- Phase 2 ingestion services (AnnData / spatial transcriptomics) are added to the same chart in
  the Phase 2 deployment task; re-run this validation then.
