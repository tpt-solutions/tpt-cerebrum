# ADR 001: Custom Connectome Store + TSDB over tpt-keystone-db Consolidation

## Status
Accepted

## Context
The tpt-cerebrum project requires two specialized storage engines:
1. A sparse-graph engine for connectomic data (macro-scale regions to micro-scale synapses)
2. A high-frequency columnar time-series engine for electrophysiology (millions of samples/sec, multi-channel)

The sibling project `tpt-keystone-db` provides Plexus (graph extension) and Chronos (time-series extension), but:
- Both are unbenchmarked, single-node components
- Keystone's README explicitly states: "no benchmark harness (every throughput/latency figure in the specs is unverified)"
- Chronos targets low-frequency metric/IoT workloads (framed as "InfluxDB Killer" for scalar metrics)
- Nowhere near the millions-of-samples/sec multi-channel electrophysiology requirements

## Decision
Build two custom storage engines from scratch:
- `tpt-cerebrum-connectome-store`: Purpose-built sparse-graph engine with CSR/CSC adjacency, typed nodes/edges, native graph-theory primitives
- `tpt-cerebrum-tsdb`: Purpose-built columnar time-series engine with chunked ingest, multiple compression schemes (Delta, Gorilla, PhysioDelta), aggregate views

## Consequences
### Positive
- Tailored to exact workload requirements
- No dependency on unproven sibling components
- Full control over on-disk format, query APIs, and performance characteristics
- Can optimize for specific access patterns (macro-scale first, micro-scale incremental)

### Negative
- Materially heavier Phase 0/1 scope than tpt-soma's approach
- Two production-grade storage engines = significant engineering investment
- Must validate at Phase 1 load test (TSDB) and Phase 2 micro-scale checkpoint (connectome-store)
- Risk of re-platforming mid-roadmap if engines don't meet requirements

## Risk Mitigation
- Phase 1 TSDB load test at target ingest rate/channel count (highest-risk validation)
- Phase 2 connectome-store micro-scale checkpoint
- Explicit ADR revisit triggers if either validation fails
- Documented trade-off accepted upfront rather than discovered mid-Phase-1

## Related
- ADR 002: Custom capability/audit over tpt-archon/Keystone Mirror
- ADR 003: Genuine ZK-SNARK track
- Cross-phase dependency #2 in TODO.md