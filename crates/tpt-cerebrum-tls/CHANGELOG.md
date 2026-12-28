# Changelog

All notable changes to `tpt-cerebrum-tls` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). While the version is `0.x`, minor releases may contain breaking changes.

## [Unreleased]

No release has been tagged yet. Entries below describe the crate's state on `master`.

### Added

- `client_config` and `connector`, which build a rustls client configuration and a `tokio-rustls` connector for outbound TLS.
- Trust roots from the operating system store, plus an optional PEM bundle of private CA certificates.
- Pure-Rust crypto through `tpt-crypto-rustls`, with no `ring` or `aws-lc-rs`.
- `TlsError` for CA bundle failures.

### Known gaps

- The `tpt-crypto` provider has not had an independent security audit.
- Client certificates are not supported.
