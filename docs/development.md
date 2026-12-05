# Development

Prerequisites: Rust stable, Node.js 22+, Docker with Compose (your user must be in the `docker`
group or use `sudo`).

## Run it locally

`scripts/dev.sh` starts Postgres, Redis and the PDF renderer in Docker, creates `deploy/dev.env`
with new development secrets on the first run (readable only by you, ignored by git), builds the
web app if needed, applies migrations and runs the server on http://127.0.0.1:8000 together with
the background worker.

* `scripts/dev.sh --web` rebuilds the web app first.
* `scripts/dev.sh --stop` stops the containers.
* `scripts/dev.sh axiom <command>` runs any `axiom` command with the dev settings, for example
  `scripts/dev.sh axiom user create --username admin --superuser`.

For live reload of the interface run `cd web && npm run dev` next to it and open
http://localhost:3000 (it proxies `/api` to port 8000).

### The same steps by hand

```sh
# 1. Infrastructure: Postgres on 127.0.0.1:5432 and Redis on 127.0.0.1:6379
docker compose -f deploy/docker-compose.dev.yml up -d

# 2. Secrets
cargo run -p axiom -- keygen > deploy/dev.env
cat >> deploy/dev.env <<'EOF'
DATABASE_URL=postgres://axiom:axiom@127.0.0.1:5432/axiom
REDIS_URL=redis://127.0.0.1:6379/0
ALLOWED_HOSTS=localhost
EOF
set -a; . deploy/dev.env; set +a

# 3. Web app and render bundle
(cd web && npm ci && npm run build)

# 4. Schema, first superuser, server
cargo run -p axiom -- migrate
cargo run -p axiom -- user create --username admin --superuser
cargo run -p axiom -- serve
curl -s http://127.0.0.1:8000/api/public/utils/healthcheck/
```

`npm run build` produces `web/dist` and the render bundle `web/rendering/dist/bundle.js`, which
the backend serves (override with `FRONTEND_DIR` and `PDF_RENDER_SCRIPT_PATH`).

PDF rendering needs Chromium (`CHROMIUM_EXECUTABLE`, detected automatically) for the template and
the WeasyPrint sidecar for page layout. Outside Docker:

```sh
python -m venv .venv && .venv/bin/pip install -r pdf-sidecar/requirements.txt
PDF_SIDECAR_PORT=8090 .venv/bin/python pdf-sidecar/server.py
# then PDF_SIDECAR_URL=http://127.0.0.1:8090
```

The sidecar also reads `PDF_SIDECAR_WORKERS` (documents laid out at the same time, default 3) and
`PDF_SIDECAR_MAX_REQUEST_MB` (largest request, default 256).

## Tests

Integration tests create users and projects, so run them against a separate database, never your
development one.

The tests store data unencrypted (no `ENCRYPTION_KEYS`) and read everything an administrator can
see. If you also start `axiom serve` on the test database (for the browser tests, for example),
run it without `ENCRYPTION_KEYS` and with `ENCRYPTION_PLAINTEXT_FALLBACK=true`. Data that server
encrypts cannot be read by the tests, and their project lists then fail with a `crypto` error.

```sh
cargo test --workspace                                   # unit tests, no services needed

docker compose -f deploy/docker-compose.dev.yml exec db createdb -U axiom axiom_test   # once
DATABASE_URL=postgres://axiom:axiom@127.0.0.1:5432/axiom_test REDIS_URL=redis://127.0.0.1:6379/5 \
  BACKUP_KEY=… PDF_RENDER_SCRIPT_PATH=$PWD/web/rendering/dist/bundle.js \
  PDF_SIDECAR_URL=http://127.0.0.1:8090 \
  cargo test --workspace --no-fail-fast -- --include-ignored

cd web && E2E_USERNAME=… E2E_PASSWORD=… npx playwright test                      # browser, running server
cargo audit && cargo deny check && (cd web && npm audit --omit=dev)              # dependency checks
```

The suites live in `crates/axiom-http/tests/` (API, collaboration, notes, lifecycle, archiving,
backups, AI assistant, API tokens, login limits, route and format compatibility, starter content)
and `crates/axiom-plugins/tests/` (build `plugins/demoplugin` first). Browser tests are in
`web/e2e`.

## Layout

```
crates/axiom          binary: serve | worker | migrate | user | keygen | check | seed | plugin | backup | restore
crates/axiom-config   settings from the environment and the dynamic configuration registry
crates/axiom-crypto   encryption container, key ring, hashing
crates/axiom-fields   field definition types and validation
crates/axiom-db       database pool, migrations, repositories
crates/axiom-core     domain services
crates/axiom-http     HTTP API, websockets, middleware
crates/axiom-ot       collaborative text editing
crates/axiom-render   PDF rendering
crates/axiom-storage  file storage and image handling
crates/axiom-plugins  plugin loader and runtimes
crates/axiom-cvss     CVSS scoring
crates/axiom-ai       AI assistant
migrations/           SQL migrations
web/                  web app, render bundle, markdown pipeline, browser tests
pdf-sidecar/          WeasyPrint page layout service
designs/              starter design and finding templates
plugins/demoplugin    example WebAssembly plugin
deploy/               Docker Compose stacks, installer and update scripts
```
