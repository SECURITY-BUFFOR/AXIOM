#!/usr/bin/env bash
# Update AXIOM: back up, fetch the new version, migrate, restart it and its proxy, and check.
#
#   deploy/update.sh                                 # same images again (image installs) or rebuild (source)
#   deploy/update.sh --image registry.example.com/axiom:1.1.0 [--pdf-image registry.example.com/axiom-pdf:1.1.0]
#   deploy/update.sh --no-backup
set -euo pipefail
cd "$(dirname "$0")"
source ./lib.sh

IMAGE="" PDF_IMAGE="" BACKUP=true
while [[ $# -gt 0 ]]; do
  case "$1" in
    --image) IMAGE="$2"; shift 2 ;;
    --pdf-image) PDF_IMAGE="$2"; shift 2 ;;
    --no-backup) BACKUP=false; shift ;;
    -h|--help) sed -n '2,6p' "${0##*/}"; exit 0 ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
done
[[ -e app.env ]] || { echo "deploy/app.env missing: run deploy/install.sh first" >&2; exit 1; }
if [[ -n "$IMAGE" && -z "$PDF_IMAGE" ]]; then
  PDF_IMAGE="$(pdf_image_for "$IMAGE")"
fi

if ! grep -q '^USE_X_FORWARDED_FOR=' app.env; then
  # Older installs lack it: login limits per client address need the address the proxy reports.
  set_env app.env USE_X_FORWARDED_FOR true
  echo "Set USE_X_FORWARDED_FOR=true in deploy/app.env; make sure the reverse proxy sets"
  echo "X-Forwarded-For (Caddy does by default; nginx: proxy_set_header X-Forwarded-For \$remote_addr;)."
fi

if $BACKUP; then
  mkdir -p backups
  file="backups/axiom-$(date +%Y%m%d-%H%M%S).axiombak"
  echo "Backup to deploy/$file…"
  # Logs go to stderr, so stdout is only the backup.
  docker compose exec -T axiom axiom backup --output - </dev/null > "$file"
  [[ -s "$file" ]] || { echo "backup failed; aborting update" >&2; exit 1; }
fi

if [[ -n "$IMAGE" ]]; then
  set_env .env AXIOM_IMAGE "$IMAGE"
  set_env .env AXIOM_PDF_IMAGE "$PDF_IMAGE"
  docker compose pull axiom axiom-worker axiom-pdf
elif grep -q '^AXIOM_IMAGE=' .env 2>/dev/null; then
  # Installed from release images: never build over them.
  echo "Installed from images; pulling the configured tags again (pass --image to change version)."
  docker compose pull axiom axiom-worker axiom-pdf
else
  if git -C .. rev-parse --git-dir >/dev/null 2>&1; then
    git -C .. pull --ff-only
  fi
  docker compose build
fi

# `serve --migrate` applies migrations on start.
docker compose up -d
wait_healthy 300
update_proxy
if ! docker compose exec -T axiom axiom check </dev/null; then
  echo "axiom check reported problems (above). The backup made before the update is in deploy/backups/." >&2
  exit 1
fi
echo "Updated: $(docker compose exec -T axiom axiom --version </dev/null)"
