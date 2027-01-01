#!/usr/bin/env bash
# Update AXIOM: back up, fetch the new version, migrate, restart it and its proxy, and check.
#
#   deploy/update.sh                                 # installed from source: git pull and build; from images: the same ones again
#   deploy/update.sh --image registry.example.com/axiom:1.1.0 [--pdf-image registry.example.com/axiom-pdf:1.1.0]
#   deploy/update.sh --no-backup
set -euo pipefail
cd "$(dirname "$0")"
source ./lib.sh

IMAGE="" PDF_IMAGE="" BACKUP=true
while [[ $# -gt 0 ]]; do
  case "$1" in
    --image) IMAGE="${2:?--image needs a name}"; shift 2 ;;
    --pdf-image) PDF_IMAGE="${2:?--pdf-image needs a name}"; shift 2 ;;
    --no-backup) BACKUP=false; shift ;;
    -h|--help) sed -n '2,6p' "${0##*/}"; exit 0 ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
done
[[ -s app.env ]] || { echo "AXIOM is not installed here: run deploy/install.sh first." >&2; exit 1; }
if [[ -n "$IMAGE" && -z "$PDF_IMAGE" ]]; then
  PDF_IMAGE="$(pdf_image_for "$IMAGE")"
fi
old_image="$(get_env .env AXIOM_IMAGE)" old_pdf_image="$(get_env .env AXIOM_PDF_IMAGE)"
# Installed from images: never build over them.
from_images=true
[[ -n "$IMAGE$old_image" ]] || from_images=false
if $from_images; then require_docker; else require_docker build; fi

running() { docker compose exec -T axiom axiom --version </dev/null 2>/dev/null || true; }
old_version="$(running)" old_commit="" file=""

if ! grep -q '^USE_X_FORWARDED_FOR=' app.env; then
  echo "deploy/app.env does not say whether a reverse proxy is in front of AXIOM. If there is one, add"
  echo "USE_X_FORWARDED_FOR=true, so that the limit of sign-ins counts the address of each visitor, and make sure that"
  echo "the proxy sets X-Forwarded-For (Caddy does; nginx: proxy_set_header X-Forwarded-For \$remote_addr;)."
fi

if $BACKUP; then
  # The folder keeps others out. The rights of a file go with "docker compose cp", and AXIOM has to read it to restore it.
  [[ -d backups ]] || mkdir -m 700 backups
  file="backups/axiom-$(date +%Y%m%d-%H%M%S).axiombak"
  echo "Backup to deploy/$file…"
  # Logs go to stderr, so stdout is only the backup.
  if ! docker compose exec -T axiom axiom backup --output - </dev/null > "$file.part" || [[ ! -s "$file.part" ]]; then
    rm -f "$file.part"
    echo "The backup failed (see above), so nothing was updated. (--no-backup updates without one.)" >&2
    exit 1
  fi
  mv "$file.part" "$file"
fi

# Whether git can bring something new here. AXIOM may also lie unpacked inside a repository of somebody else.
has_origin() {
  [[ -e ../.git ]] && git -C .. rev-parse --git-dir > /dev/null \
    && git -C .. rev-parse --verify --quiet '@{upstream}' > /dev/null
}

# docker-compose.yml, the scripts and the proxy of the same version as the image.
get_files_of_image() {
  local tag="v${IMAGE##*:}"
  has_origin || return 0
  if ! { git -C .. fetch --quiet --tags && git -C .. merge --quiet --ff-only "$tag"; }; then
    echo "git could not bring the files of $tag (see above), so docker-compose.yml and the others stay as they are." >&2
  fi
}

if $from_images; then
  if [[ -n "$IMAGE" ]]; then
    export AXIOM_IMAGE="$IMAGE" AXIOM_PDF_IMAGE="$PDF_IMAGE"
  fi
  if ! docker compose pull axiom axiom-worker axiom-pdf; then
    echo "${IMAGE:-$old_image} could not be fetched (see above), so nothing was updated." >&2
    exit 1
  fi
  if [[ -n "$IMAGE" ]]; then
    set_env .env AXIOM_IMAGE "$IMAGE"
    set_env .env AXIOM_PDF_IMAGE "$PDF_IMAGE"
    get_files_of_image
  fi
else
  if has_origin; then
    old_commit="$(git -C .. rev-parse --short HEAD)"
    git -C .. pull --ff-only
  else
    echo "Nothing here says where a new version comes from, so the source is used as it is here."
  fi
  build_images
fi
docker compose pull --quiet db redis \
  || echo "No newer PostgreSQL and Redis could be fetched (see above), so they stay as they are." >&2

# After a migration the old version does not start on this database, so it gets an empty one for the backup.
how_to_go_back() {
  local project again
  $BACKUP || return 0
  project="${COMPOSE_PROJECT_NAME:-$(get_env .env COMPOSE_PROJECT_NAME)}"
  if ! $from_images; then
    again="git checkout ${old_commit:-<the version before>} && deploy/update.sh --no-backup"
  elif [[ -n "$IMAGE" && -n "$old_image" && "$IMAGE" != "$old_image" ]]; then
    again="deploy/update.sh --no-backup --image $old_image --pdf-image $old_pdf_image"
  else
    again="deploy/update.sh --no-backup --image <the image of the version before>"
  fi
  cat >&2 <<MSG

If nothing else helps, this goes back to ${old_version:-the version before} with the data of the backup. What was entered after it is lost.
  (cd deploy && docker compose down && docker volume rm ${project:-axiom}_db-data)
  $again
  cd deploy
  docker compose stop axiom-worker
  docker compose exec -T axiom sh -c 'cat > /tmp/restore.axiombak' < $file
  docker compose exec axiom axiom restore --input /tmp/restore.axiombak --yes
  docker compose restart
MSG
}

# `serve --migrate` applies migrations on start, which takes a while with much data.
start 600 || { how_to_go_back; exit 1; }
update_proxy
if ! docker compose exec -T axiom axiom check </dev/null; then
  echo "AXIOM was updated, but the check found problems (see above)." >&2
  how_to_go_back
  exit 1
fi

version="$(running)"
if [[ "$version" != "$old_version" ]]; then
  echo "Updated: $version"
elif $from_images; then
  image="${IMAGE:-$old_image}"
  echo "This is still $version. Another version needs its name: deploy/update.sh --image ${image%:*}:<version>"
else
  echo "This is still $version."
fi
number="${IMAGE##*:}"
if $from_images && [[ ! -e ../.git && "$number" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ && "$number" != "$(version_here)" ]]; then
  echo "The files in deploy are still those of $(version_here). To get those of $number, in the folder above deploy:"
  echo "  curl -fsSL https://github.com/SECURITY-BUFFOR/AXIOM/releases/download/v$number/axiom-$number-deploy.tar.gz | tar -xz --strip-components=1"
  echo "  deploy/update.sh --no-backup"
fi
