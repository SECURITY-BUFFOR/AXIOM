#!/usr/bin/env bash
# Install AXIOM with Docker Compose: generates secrets, builds or pulls the images, starts the
# stack, creates the first superuser and loads the starter content.
#
#   deploy/install.sh --host axiom.example.com [--port 127.0.0.1:8000]
#                     [--image registry.example.com/axiom:1.0.0 [--pdf-image registry.example.com/axiom-pdf:1.0.0]]
#                     [--no-tls] [--force-wildcard]
set -euo pipefail
cd "$(dirname "$0")"
source ./lib.sh

HOST="" PORT="127.0.0.1:8000" IMAGE="" PDF_IMAGE="" TLS=true FORCE=false
while [[ $# -gt 0 ]]; do
  case "$1" in
    --host) HOST="$2"; shift 2 ;;
    --port) PORT="$2"; shift 2 ;;
    --image) IMAGE="$2"; shift 2 ;;
    --pdf-image) PDF_IMAGE="$2"; shift 2 ;;
    --no-tls) TLS=false; shift ;;
    --force-wildcard) FORCE=true; shift ;;
    -h|--help) sed -n '2,8p' "$0"; exit 0 ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
done

command -v docker >/dev/null || { echo "Docker is required" >&2; exit 1; }
docker compose version >/dev/null 2>&1 || { echo "Docker Compose v2 is required" >&2; exit 1; }
if [[ -z "$HOST" ]]; then
  if ! $FORCE; then
    echo "Pass --host <name users reach AXIOM under>. A wildcard host disables origin checks, FIDO2 and password reset;" >&2
    echo "use --force-wildcard to install anyway." >&2
    exit 2
  fi
  HOST="*"
fi
if [[ -n "$IMAGE" && -z "$PDF_IMAGE" ]]; then
  PDF_IMAGE="$(pdf_image_for "$IMAGE")"
fi
if [[ -e app.env ]]; then
  echo "deploy/app.env exists: AXIOM is installed. Use deploy/update.sh to update." >&2
  echo "To finish an interrupted installation: docker compose up -d, then" >&2
  echo "  docker compose exec axiom axiom user create --username <name> --superuser" >&2
  echo "  docker compose exec axiom axiom seed --as <name>" >&2
  exit 1
fi

# The first superuser, asked up front so a typo does not leave a half-installed stack.
read -rp "Username of the first superuser: " ADMIN
while :; do
  read -rsp "Password (12+ characters, not similar to the username): " ADMIN_PASSWORD; echo
  read -rsp "Repeat the password: " ADMIN_PASSWORD2; echo
  [[ "$ADMIN_PASSWORD" == "$ADMIN_PASSWORD2" && ${#ADMIN_PASSWORD} -ge 12 ]] && break
  echo "The passwords differ or are shorter than 12 characters; try again." >&2
done

rand() { head -c 48 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c "${1:-32}"; }
umask 077
PG_PASSWORD="$(rand 32)" REDIS_PASSWORD="$(rand 32)"
{
  echo "COMPOSE_PROJECT_NAME=axiom"
  echo "POSTGRES_PASSWORD=$PG_PASSWORD"
  echo "REDIS_PASSWORD=$REDIS_PASSWORD"
  echo "BIND_PORT=$PORT"
  if [[ -n "$IMAGE" ]]; then
    echo "AXIOM_IMAGE=$IMAGE"
    echo "AXIOM_PDF_IMAGE=$PDF_IMAGE"
  fi
} > .env
# Compose needs app.env to exist before it can build or pull; it is completed below.
: > app.env

if [[ -n "$IMAGE" ]]; then
  docker compose pull axiom axiom-pdf
else
  docker compose build
fi

echo "Generating secrets…"
{
  docker compose run --rm --no-deps -T axiom keygen </dev/null | grep -v '^#'
  echo "ALLOWED_HOSTS=$HOST"
  echo "SECURE_SSL_REDIRECT=$TLS"
  echo "USE_X_FORWARDED_FOR=true"
  echo "DATABASE_URL=postgres://axiom:$PG_PASSWORD@db:5432/axiom"
  echo "REDIS_URL=redis://:$REDIS_PASSWORD@redis:6379/0"
  echo "PDF_SIDECAR_URL=http://axiom-pdf:8080"
  echo "MEDIA_ROOT=/data"
  sed -n '/^# Email/,$p' app.env.example
} > app.env.new
mv app.env.new app.env
chmod 600 app.env .env

docker compose up -d
echo "Waiting for AXIOM…"
wait_healthy 180

until docker compose exec -T -e AXIOM_PASSWORD="$ADMIN_PASSWORD" axiom axiom user create --username "$ADMIN" --superuser </dev/null; do
  echo "Creating the user failed (see the message above). Choose another password or user name." >&2
  read -rp "Username: " ADMIN
  read -rsp "Password: " ADMIN_PASSWORD; echo
done
unset ADMIN_PASSWORD ADMIN_PASSWORD2
docker compose exec -T axiom axiom seed --as "$ADMIN" </dev/null

cat <<MSG

AXIOM is running on $PORT. Put a TLS reverse proxy in front of it for https://$HOST.

Keep deploy/app.env safe and backed up separately: without ENCRYPTION_KEYS the data cannot be
decrypted, without BACKUP_KEY backups cannot be restored.
Next: docs/install.md (reverse proxy, email, SSO), docs/configuration.md.
MSG
