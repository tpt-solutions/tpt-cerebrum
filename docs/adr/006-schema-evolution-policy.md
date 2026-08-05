# ADR 006: Schema Evolution Policy (Additive-Only Versioning)

## Status
Accepted

## Context
Cross-crate and cross-language data contracts (Arrow schemas, Protobuf) need a clear evolution policy. The project uses:
- `schemas/connectome.proto` - Connectome graph data
- `schemas/timeseries.proto` - Time-series data
- `schemas/volumetric.proto` - Volumetric imaging data
- `schemas/arrow_schemas.py` - Arrow/Parquet schemas for analytics

## Decision
**Additive-only versioning policy** for all schema definitions:

### Rules
1. **Never remove fields** - mark deprecated instead
2. **Never change field types** - add new fields with new types
3. **Never change field numbers** (Protobuf) or names (Arrow)
4. **Optional fields only** - new fields must be optional with sensible defaults
5. **Version in package name** - e.g., `tpt.cerebrum.connectome.v1`
6. **Document breaking changes** in separate major version packages

### Protobuf Specific
- Use `optional` keyword (proto3 optional)
- Reserve deleted field numbers: `reserved 5, 10;`
- Add new fields at end with next available number
- Use `google.protobuf.Timestamp` for time fields

### Arrow Specific
- Add new columns at end of schema
- Use nullable types for new columns
- Maintain field metadata for documentation
- Parquet writer version compatibility

### Migration Strategy
- Readers handle missing optional fields gracefully
- Writers populate all fields (old + new)
- Schema registry tracks versions per data class
- Automated compatibility checks in CI

## Consequences
### Positive
- Backward/forward compatibility guaranteed
- No coordinated deployments needed
- Safe rolling upgrades
- Clear contract for consumers

### Negative
- Schema bloat over time (mitigated by periodic major versions)
- Deprecated fields accumulate
- Requires discipline in code reviews

## Risk Mitigation
- CI check: `buf breaking` for Protobuf, custom Arrow compatibility check
- Code review requirement for schema changes
- Periodic major version cleanup (v1 → v2) with migration tooling
- Documentation of deprecated fields with removal timeline

## Related
- Phase 0 schemas tasks in TODO.md
- Cross-crate data contracts
- `schemas/` directory structure