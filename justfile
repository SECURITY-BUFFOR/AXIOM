# Developer entry points. Install `just` (cargo install just) or run the commands directly.

default:
    @just --list

# Start Postgres and Redis for local development
dev-infra:
    docker compose -p axiom-dev -f deploy/docker-compose.dev.yml up -d

dev-infra-down:
    docker compose -p axiom-dev -f deploy/docker-compose.dev.yml down

# Everything for development, with the settings in deploy/dev.env
dev:
    scripts/dev.sh

# Bring the development database up to date
migrate:
    scripts/dev.sh axiom migrate

# Run only the server
serve:
    scripts/dev.sh axiom serve

# Run only the background worker
worker:
    scripts/dev.sh axiom worker

# Create the first superuser interactively
user-create username:
    scripts/dev.sh axiom user create --username {{username}} --superuser

fmt:
    cargo fmt --all

lint:
    cargo clippy --workspace --all-targets -- -D warnings

test:
    cargo test --workspace

# All tests, with a throwaway PostgreSQL, Redis and PDF service in Docker
test-all:
    scripts/test.sh

check: fmt lint test
