# Contributing to tpt-cerebrum

Thanks for contributing! This document covers the local build/test/lint flow and
the expectations for pull requests.

## Prerequisites

- Rust toolchain **1.75.0** (pinned via `rust-toolchain.toml`).
- Node.js **20** + npm (for the `frontend/`).
- Docker + Docker Compose (for the full stack / integration tests).
- `cargo-deny`, `buf`, `helm`, and `kubectl`/`kind` are used in CI but are not
  required for everyday local work.

## Building

```bash
# All std crates (excludes the no_std edge-ingestion crate).
cargo build --workspace --exclude tpt-cerebrum-stream

# The single runnable API binary.
cargo build -p tpt-cerebrum-api --bin tpt-cerebrum-api --release

# no_std edge-ingestion crate: cross-compile, no default features.
cargo build --package tpt-cerebrum-stream --target thumbv7em-none-eabihf --no-default-features
```

## Testing

```bash
cargo test  --workspace --exclude tpt-cerebrum-stream
cargo test  --package tpt-cerebrum-stream   # unit tests that don't need the target

cd frontend && npm ci && npm test && npm run build
```

### Integration / end-to-end

```bash
docker compose up -d
./examples/e2e_smoke.sh            # exercises issue-token → create subject → query
docker compose --profile demo up -d  # brings up the stack and seeds a demo subject
docker compose down -v
```

## Linting & formatting

CI runs with `RUSTFLAGS="-D warnings"`, so warnings fail the build. Keep the
tree clean:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo deny check advisories licenses bans sources   # uses deny.toml
```

Frontend:

```bash
cd frontend
npm run lint
npx tsc --noEmit
```

A pre-commit hook mirrors these checks locally (see `.github/` / repo tooling).

## Pull requests

- Keep changes focused; one logical change per PR.
- Ensure `cargo fmt`, `cargo clippy -D warnings`, and `cargo test` all pass.
- Add or update unit tests for new behavior, especially for the custom
  `connectome-store`, `tsdb`, `capability`, and `audit` engines.
- Update `TODO.md` checkboxes for the phase/section your change belongs to.
- ADRs live in `docs/adr/`; introduce a new ADR for any non-trivial
  architecture decision (build-vs-buy, security, schema evolution).
- Do not commit secrets, `.env` files (use `.env.example`), or `*.pem`/`*.key`
  root keys. The ZK proving/verifying key artifacts (`*.pk`, `*.vk`, `*.srs`)
  are git-ignored by design.

## Storage engines are load-bearing

The two custom engines (`connectome-store`, `tsdb`) are the highest-risk parts
of the roadmap. Any change to their on-disk format, flush/compaction policy, or
hash-chaining must include a correctness test **and** (where relevant) a
throughput/load regression test. See the cross-phase dependency notes in
`TODO.md`.
