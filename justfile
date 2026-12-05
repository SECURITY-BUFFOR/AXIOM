# Developer entry points. Install `just` (cargo install just) or run the commands directly.

set dotenv-load := true

default:
    @just --list

# Start Postgres and Redis for local development
dev-infra:
    docker compose -f deploy/docker-compose.dev.yml up -d

dev-infra-down:
    docker compose -f deploy/docker-compose.dev.yml down

# Apply migrations against DATABASE_URL
migrate:
    cargo run -p axiom -- migrate

# Run the API server with debug logging
serve:
    RUST_LOG=info,axiom=debug cargo run -p axiom -- serve

# Run the background worker
worker:
    RUST_LOG=info,axiom=debug cargo run -p axiom -- worker

# Create the first superuser interactively
user-create username:
    cargo run -p axiom -- user create --username {{username}} --superuser

fmt:
    cargo fmt --all

lint:
    cargo clippy --workspace --all-targets -- -D warnings

test:
    cargo test --workspace

# Unit + integration tests (integration tests need DATABASE_URL and REDIS_URL)
test-all:
    cargo test --workspace -- --include-ignored

check: fmt lint test
