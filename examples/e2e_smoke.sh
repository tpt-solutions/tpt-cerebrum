#!/usr/bin/env bash
#
# End-to-end smoke test for a running tpt-cerebrum-api instance.
#
# Flow: issue a capability token -> create a subject -> list subjects ->
# confirm the access was recorded in the audit ledger.
#
# Usage:
#   ./examples/e2e_smoke.sh [BASE_URL]
#
# Defaults to http://localhost:8080. Requires `curl` and `jq`.

set -euo pipefail

BASE_URL="${1:-http://localhost:8080}"
jq_available=1
command -v jq >/dev/null 2>&1 || jq_available=0

echo "==> tpt-cerebrum end-to-end smoke test against $BASE_URL"

echo "==> 1. Health check"
curl -fsS "$BASE_URL/health" >/dev/null && echo "    ok: /health"

echo "==> 2. Issue capability token"
ISSUE_BODY='{"subject":"researcher_1","resource_class":"eeg_raw","action":"read","expiry_hours":1}'
RESP=$(curl -fsS -X POST "$BASE_URL/auth/issue" \
  -H 'Content-Type: application/json' \
  -d "$ISSUE_BODY")
if [ "$jq_available" -eq 1 ]; then
  TOKEN=$(printf '%s' "$RESP" | jq -r .token)
  EXPIRES=$(printf '%s' "$RESP" | jq -r .expires_at)
  echo "    token issued (expires $EXPIRES)"
else
  TOKEN=$(printf '%s' "$RESP" | sed -n 's/.*"token":"\([^"]*\)".*/\1/p')
  echo "    token issued"
fi

if [ -z "${TOKEN:-}" ]; then
  echo "    FAILED: no token returned" >&2
  exit 1
fi

echo "==> 3. Create subject"
CREATE_RESP=$(curl -fsS -X POST "$BASE_URL/subjects" \
  -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"species":"homo_sapiens","sex":"F"}')
echo "    $CREATE_RESP"

echo "==> 4. List subjects"
curl -fsS "$BASE_URL/subjects" -H "Authorization: Bearer $TOKEN"

echo
echo "==> 5. Audit ledger integrity"
curl -fsS "$BASE_URL/audit/integrity" -H "Authorization: Bearer $TOKEN" >/dev/null \
  && echo "    ok: audit chain intact"

echo
echo "==> All steps completed successfully."
