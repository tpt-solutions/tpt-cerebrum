# ADR 005: Dual Docker Compose + Kubernetes/Helm Deployment from Day One

## Status
Accepted

## Context
The project needs to support both local development and production deployment. The sibling `tpt-soma` project established precedent for maintaining both paths. Phase 4's federated neuro-learning pilot literally requires "run the same Helm chart at a partner site."

## Decision
Maintain dual deployment paths from Phase 0:
- **Docker Compose**: Local development, CI integration, single-node testing
- **Kubernetes/Helm**: Production, staging, federated pilot deployment
- 1:1 service mapping between compose and Helm templates
- Both paths genuinely deployable every phase (not just skeletons)

### Services (Phase 0)
1. `minio` - S3-compatible object storage
2. `connectome-store` - Custom graph engine (gRPC + HTTP)
3. `tsdb` - Custom time-series engine (gRPC + HTTP)
4. `api` - Unified API gateway
5. `frontend` - React/TypeScript dev server (Compose) / static build (Helm)

### Configuration
- Compose: `.env.example` for secrets
- Helm: `values-secrets.yaml.example` + K8s `Secret` resources
- Shared environment variable conventions

## Consequences
### Positive
- Local dev matches production topology
- Phase 4 federated pilot = deploy existing Helm chart
- CI can test both paths
- No "works in compose, breaks in K8s" surprises

### Negative
- Maintaining parity = ongoing discipline
- Helm charts more complex than compose
- Secrets management differs between paths
- Resource limits/requests only meaningful in K8s

## Risk Mitigation
- Validate Helm on kind/minikube every phase
- Automated compose-to-Helm drift detection in CI
- Shared service definitions where possible
- Document deployment procedures for both paths

## Related
- Phase 0 deployment tasks in TODO.md
- Cross-phase dependency #9
- Phase 4 federated pilot