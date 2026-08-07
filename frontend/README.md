# tpt-cerebrum Frontend

React + TypeScript single-page app for exploring connectomic, electrophysiological,
transcriptomic, simulation, and translational data served by `tpt-cerebrum-api`.

Stack: Vite, React, TypeScript, deck.gl (multi-channel time-series + spatial
views), Three.js / react-three-fiber (3D tractography / cortical maps),
recharts (UMAP / behavioral dashboards).

## Prerequisites

- Node.js **20** + npm.

## Development

```bash
npm ci
npm run dev      # Vite dev server on http://localhost:3000
```

The dev server proxies `/api` to the backend:

```ts
// vite.config.ts
server: {
  port: 3000,
  proxy: {
    '/api': { target: 'http://localhost:8080', changeOrigin: true },
  },
},
```

So the frontend expects the API to be running locally on **port 8080**
(start it via `cargo run -p tpt-cerebrum-api --bin tpt-cerebrum-api` or
`docker compose up api`). A capability token must be supplied as a `Bearer`
credential on requests that hit protected endpoints (see the root
[README](../README.md) end-to-end example).

## Build

```bash
npm run build     # outputs to dist/
npm run preview   # serve the production build locally
npm test          # vitest unit tests
npm run lint      # eslint
npx tsc --noEmit  # type check
```

## Docker

- `Dockerfile.dev` — dev image used by `deploy/docker-compose.yml` (`frontend`
  service). Mounts the source for hot reload and runs `npm run dev -- --host 0.0.0.0`.

## Project layout

- `src/` — application source (components, pages, API client, state).
- `vite.config.ts` — dev server + `/api` proxy.
- `tailwind.config.js`, `tsconfig.json` — tooling config.

## Backend dependency

The UI is a thin client over `tpt-cerebrum-api`. If an endpoint returns
`403`/`401`, the request likely lacked a valid capability token, or the token's
resource-class / action / scope did not match the requested data class. Issue a
token via `POST /auth/issue` (see root README) and pass it as
`Authorization: Bearer <token>`.
