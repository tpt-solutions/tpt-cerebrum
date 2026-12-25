# Changelog

All notable changes to `tpt-cerebrum-audit` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `AuditLedger`, `AuditEvent` and `AuditOutcome` for an append-only, SHA-256 hash-chained ledger with `verify_integrity`.
- `AuditConfig`, `AuditMiddleware` and `create_audit_event` for wiring the ledger into requests.
- `query_fingerprint` and `ComplianceReport` for grouping queries and producing compliance summaries.
- Persistence through sled.
- Security test for unauthorized query attempts, and a concurrency regression test for simultaneous appends.

### Changed

- Core ledger and capability/audit enhancements, including the Phase 1 audit path.
- Federation-related reconciliation support, so partner ledgers can be checked against a central ledger.
