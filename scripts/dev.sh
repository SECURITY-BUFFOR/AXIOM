#!/usr/bin/env bash
# Development environment: Postgres, Redis and the PDF renderer in Docker, then the AXIOM server
# on http://127.0.0.1:8000 and the background worker.
#
#   scripts/dev.sh                 start everything (builds the web app the first time)
#   scripts/dev.sh --web           rebuild the web app first
#   scripts/dev.sh --stop          stop the Docker services
#   scripts/dev.sh axiom <args>    run an axiom command with the dev settings,
#                                  e.g. scripts/dev.sh axiom user create --username admin --superuser
#
# Settings live in deploy/dev.env (created on the first run, readable only by you, never
# committed). It is deliberately not a .env in the repository root: that file would also be
# loaded by test runs and point them at the dev database.
# For live reload of the interface run `cd web && npm run dev` next to it (port 3000).
set -euo pipefail
cd "$(dirname "$0")/.."
# With its name: deploy/.env of an installation in this folder has another one, which Compose would take.
compose=(docker compose -p axiom-dev -f deploy/docker-compose.dev.yml)
envfile=deploy/dev.env

if [[ "${1:-}" == "--stop" ]]; then
  "${compose[@]}" stop
  exit 0
fi

cargo build -q -p axiom
axiom="${CARGO_TARGET_DIR:-target}/debug/axiom"

created=false
if [[ ! -f "$envfile" ]]; then
  echo "Creating $envfile with new development secrets"
  umask 077
  tmp="$envfile.tmp"
  {
    "$axiom" keygen | grep -v -e '^#' -e '^ENCRYPTION_PLAINTEXT_FALLBACK='
    cat <<'ENV'
ENCRYPTION_PLAINTEXT_FALLBACK=true
DATABASE_URL=postgres://axiom:axiom@127.0.0.1:5432/axiom
REDIS_URL=redis://127.0.0.1:6379/0
BIND_ADDRESS=127.0.0.1:8000
ALLOWED_HOSTS=localhost,127.0.0.1
MEDIA_ROOT=./data
FRONTEND_DIR=./web/dist
PDF_RENDER_SCRIPT_PATH=./web/rendering/dist/bundle.js
PDF_SIDECAR_URL=http://127.0.0.1:8090
PLUGIN_DIRS=./plugins
RUST_LOG=info,axiom=debug
ENV
  } > "$tmp"
  mv "$tmp" "$envfile"
  umask 022
  created=true
fi
set -a
# shellcheck source=/dev/null
source "$envfile"
set +a

"${compose[@]}" up -d --wait

"$axiom" migrate >&2
if $created; then
  # Stored in the database (not in dev.env), so the settings page can still change it.
  for p in scanimport mdexport numbering branding demoplugin; do
    "$axiom" plugin enable "$p" > /dev/null
  done
fi

if [[ "${1:-}" == "axiom" ]]; then
  shift
  exec "$axiom" "$@"
fi

if [[ "${1:-}" == "--web" || ! -f web/dist/index.html || ! -f web/rendering/dist/bundle.js ]]; then
  (cd web && { [[ -d node_modules ]] || npm ci; } && npm run build)
fi

"$axiom" worker &
worker=$!
trap 'kill "$worker" 2>/dev/null; wait "$worker" 2>/dev/null' EXIT INT TERM
echo "AXIOM on http://127.0.0.1:8000 (no account yet? scripts/dev.sh axiom user create --username admin --superuser)"
"$axiom" serve
