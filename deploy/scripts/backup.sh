#!/usr/bin/env bash
#
# Backup the tpt-cerebrum persistent data volumes.
#
# Backs up the three custom/object stores declared in deploy/docker-compose.yml:
#   - connectome_store_data   (custom connectome graph engine)
#   - tsdb_data               (custom high-frequency time-series engine)
#   - minio_data              (MinIO S3-compatible object storage; NIfTI/DICOM/Zarr)
#
# Each is snapshotted as a standalone timestamped tarball so any single store can
# be restored independently. Volumes are read directly from the docker volume
# mount (not via the running service) so the snapshot is consistent even if a
# service is stopped. For a crash-consistent snapshot of a live service, stop
# the stack first (`docker compose stop`) and restart after backup.
#
# Usage: ./backup.sh [BACKUP_DIR]
#   BACKUP_DIR  destination directory (default: ./backups)

set -euo pipefail

PROJECT_NAME="${COMPOSE_PROJECT_NAME:-tpt_cerebrum}"
BACKUP_DIR="${1:-./backups}"
TIMESTAMP="$(date +%Y%m%d-%H%M%S)"

VOLUMES=(
  "${PROJECT_NAME}_connectome_store_data"
  "${PROJECT_NAME}_tsdb_data"
  "${PROJECT_NAME}_minio_data"
)

mkdir -p "$BACKUP_DIR"

for vol in "${VOLUMES[@]}"; do
  out="$BACKUP_DIR/tpt-cerebrum-${vol}-${TIMESTAMP}.tar.gz"
  echo "Backing up volume '${vol}' -> ${out}"
  docker run --rm \
    -v "${vol}:/data" \
    -v "${BACKUP_DIR}:/backup" \
    alpine tar czf "/backup/$(basename "$out")" -C /data .
done

echo "Backup complete. Artifacts in ${BACKUP_DIR}"
