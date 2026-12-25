# tpt-cerebrum-soma

The interop client surface for [`tpt-soma`](https://github.com/tpt-solutions), the sibling project whose capability model tpt-cerebrum shares. This crate mirrors the `tpt-soma` request and response types, translates a tpt-cerebrum capability token into a `tpt-soma` scope, and defines a `SomaClient` trait with a mock implementation and an optional HTTP client.

## Status

Phase 4 federation preparation. The types, the translation logic and the mock client are implemented and tested. The HTTP client compiles behind a feature flag but has not been run against a live `tpt-soma` server.

## What it provides

| Item                                   | Purpose                                                              |
|----------------------------------------|----------------------------------------------------------------------|
| `translate_capability(&CapabilityToken) -> SomaScope` | Maps a tpt-cerebrum token to the scope `tpt-soma` understands |
| `SomaScope`                            | The translated scope                                                 |
| `SomaCrossScaleQuery`                  | A cross-scale query expressed in `tpt-soma` terms                    |
| `SomaRequest`, `SomaResponse`          | Typed request and response pair                                      |
| `SomaClient` (trait)                   | Async interface: `query(&CapabilityToken, SomaRequest) -> SomaResponse` |
| `MockSomaClient`                       | Default client. Needs no server, so the boundary can be tested now   |
| `HttpSomaClient` (feature `http`)      | Posts queries to `{base_url}/query` with the token as a bearer credential |

The API exposes the boundary at `POST /soma/query`.

## Features

| Feature | Default | Enables                                                   |
|---------|---------|-----------------------------------------------------------|
| `http`  | off     | `HttpSomaClient`, using `reqwest` 0.11 and `tokio`        |

```bash
cargo build -p tpt-cerebrum-soma --features http
```

## Usage

```rust
use tpt_cerebrum_soma::{MockSomaClient, SomaClient};
```

Create a `MockSomaClient` for tests and development. To use the HTTP client, enable `http` and set `base_url` on `HttpSomaClient`. Check `src/lib.rs` for the request fields.

## Dependencies

- Workspace: `tpt-cerebrum-capability`.
- External: `async-trait`, `serde`, `serde_json`, `thiserror`, `anyhow`, `tracing`, and with `http`, `reqwest` and `tokio`.

## Testing

```bash
cargo test -p tpt-cerebrum-soma
```

## Known limitations

- **HTTP client is untested against a live server.** No `tpt-soma` server or partner site exists yet, so `HttpSomaClient` is compiled but not exercised end to end.
- **The mock is the default.** Code that depends on `tpt-soma` behaviour is tested only against the mock's responses.

## Related

- [`tpt-cerebrum-capability`](../tpt-cerebrum-capability/README.md): the tokens that get translated.
- [`tpt-cerebrum-federation`](../tpt-cerebrum-federation/README.md): the federation work this crate prepares for.
- [CHANGELOG](CHANGELOG.md)

## License

Dual-licensed under MIT OR Apache-2.0, as declared in the workspace `Cargo.toml`.
