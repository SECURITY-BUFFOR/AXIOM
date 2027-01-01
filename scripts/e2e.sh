#!/usr/bin/env bash
# Browser tests: checks and builds the web app and the server, starts the server with a throwaway
# database, the demo plugin and a scripted model, creates a superuser and runs Playwright.
#
#   scripts/e2e.sh                    everything
#   scripts/e2e.sh account -g token   arguments are passed to playwright test
#
# Uses /usr/bin/chromium, or the browser in CHROMIUM_PATH. Stops only what it started.
# Do not start or stop other containers meanwhile (scripts/test.sh, scripts/install-test.sh):
# Chromium drops its connections when a network interface appears.
set -euo pipefail
cd "$(dirname "$0")/.."

export CHROMIUM_PATH="${CHROMIUM_PATH:-/usr/bin/chromium}"
[[ -x "$CHROMIUM_PATH" ]] || { echo "Chromium not found: set CHROMIUM_PATH" >&2; exit 1; }
work="$(mktemp -d)" name="axiom-e2e-$$" started=()
clean_up() {
  local status=$?
  for pid in "${started[@]}"; do
    kill "$pid" 2>/dev/null && wait "$pid" 2>/dev/null || true
  done
  if [[ $status -ne 0 && -s "$work/server.log" ]]; then
    echo "---- end of the server's log" >&2
    tail -20 "$work/server.log" >&2
  fi
  docker rm -f "$name-db" "$name-redis" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap clean_up EXIT

docker run -d --name "$name-db" -e POSTGRES_PASSWORD=test -p 127.0.0.1::5432 \
  --tmpfs /var/lib/postgresql/data postgres:16-alpine -c fsync=off >/dev/null
docker run -d --name "$name-redis" -p 127.0.0.1::6379 redis:7-alpine >/dev/null
cargo build -q -p axiom &
build=$!
[[ -d web/node_modules ]] || (cd web && npm ci --no-audit --no-fund)
if [[ ! -s tests/plugins/demoplugin/backend/plugin.wasm ]]; then
  rustup target add wasm32-unknown-unknown
  sh tests/plugins/demoplugin/build.sh
fi
# The types of the web app come from the rendering bundle, too, so that is built first.
(cd web && npm run build && npm run typecheck) >"$work/web.log" 2>&1 \
  || { cat "$work/web.log" >&2; echo "The web app could not be built." >&2; exit 1; }
wait "$build"
axiom="${CARGO_TARGET_DIR:-target}/debug/axiom"

port_of() { docker port "$name-$1" "$2/tcp" | head -1 | sed 's/.*://'; }
for _ in $(seq 60); do
  # Over TCP: while the image sets up a new database it answers on its socket only.
  docker exec "$name-db" pg_isready -q -h 127.0.0.1 -U postgres && break
  sleep 0.5
done
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
port="$(free_port)" model="$(free_port)"
python3 scripts/mock-llm.py --port "$model" >"$work/model.log" 2>&1 &
started+=($!)
"$axiom" keygen | grep -v '^#' > "$work/env"
set -a
# shellcheck source=/dev/null
source "$work/env"
DATABASE_URL="postgres://postgres:test@127.0.0.1:$(port_of db 5432)/postgres"
REDIS_URL="redis://127.0.0.1:$(port_of redis 6379)/0"
BIND_ADDRESS="127.0.0.1:$port" ALLOWED_HOSTS=127.0.0.1 MEDIA_ROOT="$work/files" FRONTEND_DIR="$PWD/web/dist"
UPDATE_CHECK=false RUST_LOG=info PLUGIN_DIRS=./tests/plugins ENABLED_PLUGINS=demoplugin
AI_AGENT_MODELS='[{"id":"mock","model":"mock-1","base_url":"http://127.0.0.1:'"$model"'/v1"}]'
AXIOM_E2E_URL="http://127.0.0.1:$port"
E2E_USERNAME=admin E2E_PASSWORD="Browser-Test-$(head -c 6 /dev/urandom | od -An -tx1 | tr -d ' \n')"
set +a

"$axiom" serve --migrate >"$work/server.log" 2>&1 &
started+=($!)
for _ in $(seq 60); do
  curl -fsS "$AXIOM_E2E_URL/api/public/utils/healthcheck/" >/dev/null 2>&1 && break
  kill -0 "${started[1]}" 2>/dev/null || { echo "The server did not start." >&2; exit 1; }
  sleep 0.5
done
AXIOM_PASSWORD="$E2E_PASSWORD" "$axiom" user create --username "$E2E_USERNAME" --superuser >/dev/null
"$axiom" seed >/dev/null

cd web
npx playwright test "$@"
