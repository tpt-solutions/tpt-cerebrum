# rustls-webpki (local fork)

This is a copy of `rustls-webpki` 0.103.17 from crates.io (ISC), used through
`[patch.crates-io]` in the workspace `Cargo.toml`.

The only change: the optional `ring` feature is removed, along with the
`ring` dependency and the `ring_algs` module that used it. `ring` is
Apache-2.0 AND ISC, which the workspace policy does not allow.

Signature verification in this workspace comes from `tpt-crypto-rustls`, which
supplies its own `WebPkiSupportedAlgorithms` built on `tpt-crypto`. The
`aws-lc-rs` feature is left unchanged and is not enabled here.
