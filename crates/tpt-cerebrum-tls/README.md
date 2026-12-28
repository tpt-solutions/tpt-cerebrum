# tpt-cerebrum-tls

TLS client configuration shared by the [tpt-cerebrum](https://github.com/tpt-solutions/tpt-cerebrum)
crates that open outbound TLS connections (PostgreSQL in `tpt-cerebrum-core`, S3 in
`tpt-cerebrum-volumetric`).

- **Provider:** [tpt-crypto-rustls](https://github.com/tpt-solutions/tpt-crypto-rustls), pure Rust.
  No `ring` or `aws-lc-rs`.
- **Roots:** the OS trust store, plus an optional PEM bundle of private CA certificates.
- **Client certificates:** not supported.

The provider is passed into each config directly. Nothing is installed process-wide.

## API

| Item | Purpose |
| --- | --- |
| `client_config(extra_roots: Option<&Path>) -> Result<Arc<ClientConfig>, TlsError>` | rustls client config |
| `connector(extra_roots: Option<&Path>) -> Result<TlsConnector, TlsError>` | Ready-to-use `tokio-rustls` connector |

`TlsError` covers a failed CA bundle read or parse.

## Status

tpt-crypto has not had an independent security audit. Its README describes the code as
reference material. Treat this crate as unaudited.

## Known limitations

- **Unaudited provider.** See Status above.
- **No client certificates.** Mutual TLS is not supported.

## Related

- [`tpt-cerebrum-core`](../tpt-cerebrum-core/README.md): uses this config for PostgreSQL connections.
- [`tpt-cerebrum-volumetric`](../tpt-cerebrum-volumetric/README.md): uses this config for S3 connections.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
