#!/usr/bin/env bash
#
# Restore a tpt-cerebrum data volume from a backup tarball.
#
# Restores one volume at a time from a tarball produced by backup.sh. The target
# volume must already exist (bring the stack up once with `docker compose up -d`
# if it does not). The restore overwrites the volume contents, so only run this
# against a stack you intend to reset.
#
# Usage: ./restore.sh <VOLUME_NAME> <TARBALL>
#   VOLUME_NAME  full docker volume name, e.g. tpt_cerebrum_tsdb_data
#   TARBALL      path to the backup tarball (produced by backup.sh)

set -euo pipefail

if [ "$#" -ne 2 ]; then
  echo "Usage: $0 <VOLUME_NAME> <TARBALL>" >&2
  exit 1
fi

VOLUME_NAME="$1"
TARBALL="$2"

if [ ! -f "$TARBALL" ]; then
  echo "Error: tarball not found: $TARBALL" >&2
  exit 1
fi

if ! docker volume inspect "$VOLUME_NAME" >/dev/null 2>&1; then
  echo "Error: volume '$VOLUME_NAME' does not exist. Bring the stack up once to create it." >&2
  exit 1
fi

echo "Restoring '${VOLUME_NAME}' from ${TARBALL}"
docker run --rm \
  -v "${VOLUME_NAME}:/data" \
  -v "$(cd "$(dirname "$TARBALL")" && pwd):/backup" \
  alpine sh -c "cd /data && rm -rf ./* && tar xzf \"/backup/$(basename "$TARBALL")\""

echo "Restore complete for ${VOLUME_NAME}. Restart the affected service(s)."
