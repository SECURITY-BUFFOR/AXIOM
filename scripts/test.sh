#!/usr/bin/env bash
# Formatting, clippy and all Rust tests, with a throwaway PostgreSQL, Redis and PDF service in Docker.
#
#   scripts/test.sh                              everything
#   scripts/test.sh -p axiom-http --test notes   arguments are passed to cargo test
#
# Builds what the tests need: the render bundle, and the demo plugin when it is missing. The containers are
# removed at the end, also after a failure. The tests that read PDFs need Chromium and pdftotext.
set -euo pipefail
cd "$(dirname "$0")/.."

for program in pdftotext docker npm; do
  command -v "$program" >/dev/null || { echo "$program is missing (pdftotext comes with poppler-utils)." >&2; exit 1; }
done

name="axiom-test-$$"
trap 'docker rm -f "$name-db" "$name-redis" "$name-pdf" >/dev/null 2>&1 || true' EXIT
[[ -d web/node_modules ]] || (cd web && PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 npm ci --no-audit --no-fund)
# Always: an old one would hide what was changed in it.
(cd web && npm run build -w rendering) > /dev/null
if [[ ! -s tests/plugins/demoplugin/backend/plugin.wasm ]]; then
  rustup target add wasm32-unknown-unknown
  sh tests/plugins/demoplugin/build.sh
fi
docker build -q -t axiom-pdf:test -f pdf-sidecar/Dockerfile . >/dev/null
docker run --rm --name "$name-pdf-tests" --network none --read-only --tmpfs /tmp --cap-drop ALL --init \
  -v "$PWD/pdf-sidecar/test_server.py:/app/test_server.py:ro" axiom-pdf:test python -m unittest test_server

docker run -d --name "$name-db" -e POSTGRES_PASSWORD=test -p 127.0.0.1::5432 \
  --tmpfs /var/lib/postgresql/data postgres:16-alpine -c fsync=off -c max_connections=400 >/dev/null
docker run -d --name "$name-redis" -p 127.0.0.1::6379 redis:7-alpine >/dev/null
docker run -d --name "$name-pdf" -p 127.0.0.1::8080 axiom-pdf:test >/dev/null
port() { docker port "$name-$1" "$2/tcp" | head -1 | sed 's/.*://'; }
ready() {
  # Over TCP: while a new database is set up, it answers on its socket only.
  docker exec "$name-db" pg_isready -q -h 127.0.0.1 -U postgres \
    && docker exec "$name-redis" redis-cli ping >/dev/null \
    && curl -fsS "http://127.0.0.1:$(port pdf 8080)/healthz" >/dev/null 2>&1
}
for _ in $(seq 120); do ready && break; sleep 0.5; done
ready || { echo "PostgreSQL, Redis or the PDF service did not start." >&2; exit 1; }

export DATABASE_URL="postgres://postgres:test@127.0.0.1:$(port db 5432)/postgres"
export REDIS_URL="redis://127.0.0.1:$(port redis 6379)/0" PDF_SIDECAR_URL="http://127.0.0.1:$(port pdf 8080)"
export PDF_RENDER_SCRIPT_PATH="$PWD/web/rendering/dist/bundle.js" BACKUP_KEY=only-for-these-tests-0123456789

cargo fmt --all --check
# Clippy has its own build folder, so it can run beside the tests instead of before them.
CARGO_TARGET_DIR=target/clippy cargo clippy --locked --workspace --all-targets --quiet -- -D warnings &
clippy=$!
tests=0
[[ $# -gt 0 ]] || set -- --workspace
cargo test --locked --no-fail-fast "$@" -- --include-ignored || tests=$?
wait "$clippy" || { echo "clippy found problems, see above" >&2; exit 1; }
exit "$tests"
