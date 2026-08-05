# ADR 002: Custom Capability/Audit over tpt-archon/Keystone Mirror

## Status
Accepted

## Context
The spec mentions "built on tpt-archon principles" for access control. However, investigation confirmed:
- tpt-archon is kernel/IPC-scoped, not researcher/data-class-scoped
- Keystone's Mirror provides audit but is tied to Keystone's storage model
- tpt-cerebrum needs capability tokens scoped to: researcher, resource class, cohort/dataset, action, expiry
- Requires attenuation (derive narrower child tokens without root re-signing)
- Requires hash-chained audit ledger with single choke-point write path

## Decision
Build custom capability-token cryptosystem and audit ledger:
- `tpt-cerebrum-capability`: Ed25519-signed tokens with HMAC-chained caveats for attenuation
- `tpt-cerebrum-audit`: Append-only hash-chained ledger (`row_hash = H(prev_row_hash || event_payload)`)
- Single choke-point: audit logging inside capability-verification middleware
- Resource/data-class taxonomy extensible across all phases

## Consequences
### Positive
- Purpose-built for neuroscience data-class scoping (structural_mri, functional_mri, eeg_raw, etc.)
- Attenuation enables delegation without root key access
- Hash-chained audit provides tamper detection
- Compliance report generator for IRB/data-use-agreement requirements
- Independent of sibling project scope changes

### Negative
- Custom crypto implementation = security review burden
- Must maintain compatibility if tpt-archon evolves
- Key lifecycle management (dev=local file, prod=KMS/HSM abstraction)

## Risk Mitigation
- Comprehensive unit tests: forged signatures, expiry, attenuation bounds, revocation
- Threat model review before real subject data onboarding
- Abstracted key management trait for future KMS/HSM integration
- Short TTL + revocation list as v1 compromise

## Related
- ADR 001: Custom storage engines
- ADR 003: ZK-SNARK track
- Phase 0 capability/audit tasks in TODO.md