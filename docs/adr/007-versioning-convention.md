# ADR 007: Versioning Convention (Workspace-Wide)

## Status
Accepted

## Context
The Cargo workspace contains 20+ crates that need a coherent versioning strategy. Options:
1. **Workspace-wide version** - single version for all crates (simpler, but forces lockstep releases)
2. **Per-crate version** - independent versions (flexible, but complex dependency management)
3. **Hybrid** - workspace version for core crates, per-crate for domain crates

## Decision
**Workspace-wide version** for all crates in the monorepo.

### Rationale
- Single Cargo workspace = single logical project
- All crates released together (Phase 0/1/2/3/4 milestones)
- Simplifies dependency management (no version conflicts)
- Matches `tpt-soma` precedent
- Easier CI/CD (one version tag = one release)

### Implementation
- Root `Cargo.toml` defines `version = "0.1.0"` (workspace)
- Member crates use `version = { workspace = true }`
- Version bumped at phase milestones:
  - Phase 0 complete: `0.1.0`
  - Phase 1 complete: `0.2.0`
  - Phase 2 complete: `0.3.0`
  - Phase 3 complete: `0.4.0`
  - Phase 4 complete: `1.0.0` (first stable)

### Pre-release versions
- Development: `0.1.0-dev.1`, `0.1.0-dev.2`
- Release candidates: `0.1.0-rc.1`, `0.1.0-rc.2`
- Use `cargo release` or manual version bump

### Breaking changes
- Major version bump only at Phase 4 (`1.0.0`)
- Before 1.0.0, breaking changes allowed in minor versions
- Document breaking changes in CHANGELOG.md

## Consequences
### Positive
- Simple, predictable versioning
- No diamond dependency issues
- Clear milestone mapping

### Negative
- All crates version-locked (even if unchanged)
- Can't release hotfix for single crate independently

## Risk Mitigation
- Acceptable for pre-1.0.0 development phase
- Post-1.0.0, can migrate to per-crate if needed
- Use feature flags for optional functionality instead of version splits

## Related
- Phase 0 versioning task in TODO.md
- Cargo workspace configuration