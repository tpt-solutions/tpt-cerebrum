#!/usr/bin/env bash
#
# Seed a minimal demo dataset into a running tpt-cerebrum-api instance.
#
# Used by the docker-compose `demo` profile (see deploy/docker-compose.yml) and
# as a standalone onboarding helper. It issues a capability token and creates a
# demo subject so the frontend / API have something to show immediately.
#
# Environment:
#   SEED_API_URL   default http://api:8080 (compose service name) or
#                  http://localhost:8080 when run locally.

set -euo pipefail

API_URL="${SEED_API_URL:-http://api:8080}"

# Wait for the API to be healthy.
echo "==> waiting for $API_URL/health ..."
for i in $(seq 1 30); do
  if curl -fsS "$API_URL/health" >/dev/null 2>&1; then
    echo "    api is up"
    break
  fi
  sleep 2
done

echo "==> issuing demo capability token"
ISSUE='{"subject":"demo_researcher","resource_class":"eeg_raw","action":"read","expiry_hours":24}'
TOKEN=$(curl -fsS -X POST "$API_URL/auth/issue" \
  -H 'Content-Type: application/json' \
  -d "$ISSUE" | sed -n 's/.*"token":"\([^"]*\)".*/\1/p')

if [ -z "${TOKEN:-}" ]; then
  echo "FAILED: could not issue token" >&2
  exit 1
fi

echo "==> creating demo subject"
curl -fsS -X POST "$API_URL/subjects" \
  -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"species":"homo_sapiens","sex":"F","genotype":"demo"}' \
  || echo "    (subject may already exist)"

echo "==> demo seed complete"
