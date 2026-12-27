#!/usr/bin/env bash
# Install AXIOM with Docker Compose: generates secrets, builds or pulls the images, starts the
# stack, creates the first superuser and loads the starter content.
#
#   deploy/install.sh [--host axiom.example.com] [--port 127.0.0.1:8000]
#                     [--image registry.example.com/axiom:1.0.0 [--pdf-image registry.example.com/axiom-pdf:1.0.0]]
#                     [--proxy | --no-tls] [--force-wildcard]
#
# Asks for the name under which people open AXIOM, unless --host has it. Offers to install Docker when
# it is missing or too old.
# --proxy also sets up HTTPS in front of AXIOM (deploy/proxy), with the certificate in
# deploy/proxy/certs or an example. Without it, use your own reverse proxy.
# The first superuser is asked for, or read from AXIOM_ADMIN and AXIOM_PASSWORD.
set -euo pipefail
cd "$(dirname "$0")"
source ./lib.sh

HOST="" PORT="127.0.0.1:8000" IMAGE="" PDF_IMAGE="" TLS=true FORCE=false PROXY=false
while [[ $# -gt 0 ]]; do
  case "$1" in
    --host) HOST="$2"; shift 2 ;;
    --port) PORT="$2"; shift 2 ;;
    --image) IMAGE="$2"; shift 2 ;;
    --pdf-image) PDF_IMAGE="$2"; shift 2 ;;
    --no-tls) TLS=false; shift ;;
    --force-wildcard) FORCE=true; shift ;;
    --proxy) PROXY=true; shift ;;
    -h|--help) sed -n '2,13p' "${0##*/}"; exit 0 ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
done

if $PROXY && { $FORCE || ! $TLS; }; then
  echo "Pass --proxy without --no-tls and --force-wildcard: the proxy answers HTTPS under one name." >&2
  exit 2
fi
[[ -n "$HOST" ]] || ! $FORCE || HOST="*"
# host_problem: why AXIOM cannot be opened under $HOST, or nothing.
host_problem() {
  if [[ -z "$HOST" ]]; then
    echo "Pass --host <name users reach AXIOM under>. A wildcard host disables origin checks, FIDO2 and password reset;"
    echo "use --force-wildcard to install anyway."
  elif $PROXY && ! is_name "$HOST"; then
    echo "The proxy needs a full name such as axiom.example.com, not \"$HOST\"."
  elif [[ "$HOST" == */* ]]; then
    echo "Pass only the name, without https:// and without a path: --host axiom.example.com"
  elif [[ "$HOST" == example.com || "$HOST" == *.example.com ]]; then
    echo "$HOST is the example from the guide. Pass the name under which people will open AXIOM."
  fi
}
if [[ ! -t 0 && -n "$(host_problem)" ]]; then
  host_problem >&2
  exit 2
fi
if [[ -n "$IMAGE" ]]; then require_docker; else require_docker build; fi
if [[ -n "$IMAGE" && -z "$PDF_IMAGE" ]]; then
  PDF_IMAGE="$(pdf_image_for "$IMAGE")"
fi
if [[ -s app.env ]]; then
  echo "deploy/app.env exists: AXIOM is installed. Use deploy/update.sh to update." >&2
  echo "To finish an interrupted installation: docker compose up -d, then" >&2
  echo "  docker compose exec axiom axiom user create --username <name> --superuser" >&2
  echo "  docker compose exec axiom axiom seed --as <name>" >&2
  if [[ -e proxy/.env ]]; then
    echo "and for the proxy in front of it:" >&2
    echo "  cd deploy/proxy && docker compose up -d --wait" >&2
  fi
  exit 1
fi
project="${COMPOSE_PROJECT_NAME:-axiom}"
while [[ -n "$(host_problem)" ]]; do
  [[ -z "$HOST" ]] || host_problem >&2
  read -rp "Name under which people will open AXIOM, such as axiom.your-company.com: " HOST
done

# The proxy uses what is in deploy/proxy/.env and deploy/proxy/certs already.
HTTP_PORT="$(get_env proxy/.env HTTP_PORT)" HTTPS_PORT="$(get_env proxy/.env HTTPS_PORT)"
HTTP_PORT="${HTTP_PORT:-80}" HTTPS_PORT="${HTTPS_PORT:-443}"
# with_proxy <arguments of docker compose>
with_proxy() { (cd proxy && COMPOSE_PROJECT_NAME="$project-proxy" docker compose "$@"); }

# Everything that can go wrong with the proxy later, while nothing is written yet.
check_proxy() {
  local number problem siphon
  command -v openssl >/dev/null || { echo "openssl is required for --proxy." >&2; exit 1; }
  for number in "$HTTP_PORT" "$HTTPS_PORT"; do
    if [[ ! "$number" =~ ^[0-9]{1,5}$ ]]; then
      echo "\"$number\" is not a port. Change it in deploy/proxy/.env." >&2
      exit 1
    fi
    port_taken "$number" "$(get_env proxy/.env BIND)" || continue
    siphon="$(siphon_proxy_on "$number")"
    if [[ -n "$siphon" ]]; then
      echo "SIPHON's proxy uses port $number on this machine (container $siphon). It can serve AXIOM, too:" >&2
      echo "install AXIOM without --proxy, then see \"Together with SIPHON\":" >&2
      echo "https://axiom.securitybuffor.com/docs/setup/https/#together-with-siphon" >&2
    else
      echo "Another program uses port $number, which the proxy needs. End it, or set HTTP_PORT and" >&2
      echo "HTTPS_PORT in deploy/proxy/.env (see .env.example there)." >&2
    fi
    exit 1
  done
  # Without a .pem it gets an example certificate, also for a key that is there.
  if [[ -z "$(get_env proxy/.env AXIOM_LETSENCRYPT)" && -e proxy/certs/axiom.pem ]]; then
    problem="$(certificate_problem proxy/certs/axiom.pem proxy/certs/axiom.key "$HOST")"
    if [[ -n "$problem" ]]; then
      echo "The proxy cannot use this certificate: deploy/$problem" >&2
      if openssl verify -CAfile proxy/authority/authority.pem "proxy/certs/axiom.pem" > /dev/null 2>&1; then
        echo "It is an example. Remove it and start this again to get a new one for the same key:" >&2
        echo "  rm deploy/proxy/certs/axiom.pem" >&2
      fi
      exit 1
    fi
  fi
}
if $PROXY; then check_proxy; fi

# The first superuser, asked up front so a typo does not leave a half-installed stack.
asked=false
if [[ -z "${AXIOM_ADMIN:-}" ]]; then
  asked=true
  read -rp "Username of the first superuser: " AXIOM_ADMIN
  while :; do
    read -rsp "Password (12+ characters, not similar to the username): " AXIOM_PASSWORD; echo
    read -rsp "Repeat the password: " repeated; echo
    [[ "$AXIOM_PASSWORD" == "$repeated" && ${#AXIOM_PASSWORD} -ge 12 ]] && break
    echo "The passwords differ or are shorter than 12 characters; try again." >&2
  done
  unset repeated
elif [[ -z "${AXIOM_PASSWORD:-}" || ${#AXIOM_PASSWORD} -lt 12 ]]; then
  echo "Set AXIOM_PASSWORD together with AXIOM_ADMIN, with 12 or more characters." >&2
  exit 2
fi
export AXIOM_PASSWORD

rand() { head -c 48 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c "${1:-32}"; }
umask 077
PG_PASSWORD="$(rand 32)" REDIS_PASSWORD="$(rand 32)"
{
  echo "COMPOSE_PROJECT_NAME=$project"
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

if $PROXY; then
  [[ -e proxy/.env ]] || cp proxy/.env.example proxy/.env
  set_env proxy/.env COMPOSE_PROJECT_NAME "$project-proxy"
  set_env proxy/.env AXIOM_HOST "$HOST"
  set_env proxy/.env AXIOM_NETWORK "${project}_default"
  proxy/example-certs.sh
  with_proxy pull --quiet --policy missing
fi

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

until docker compose exec -T -e AXIOM_PASSWORD axiom axiom user create --username "$AXIOM_ADMIN" --superuser </dev/null; do
  echo "Creating the user failed (see the message above). Choose another password or user name." >&2
  $asked || exit 1
  read -rp "Username: " AXIOM_ADMIN
  read -rsp "Password: " AXIOM_PASSWORD; echo
done
unset AXIOM_PASSWORD
docker compose exec -T axiom axiom seed --as "$AXIOM_ADMIN" </dev/null

if $PROXY; then
  echo "Starting the proxy…"
  if ! with_proxy up -d --wait --wait-timeout 180; then
    echo "AXIOM runs, but the proxy in front of it does not answer. See what it says, then start it again:" >&2
    echo "  cd deploy/proxy && docker compose logs && docker compose up -d" >&2
    exit 1
  fi
  URL="https://$HOST"
  [[ "$HTTPS_PORT" == 443 ]] || URL="$URL:$HTTPS_PORT"
  echo
  echo "AXIOM is running on $URL, behind the proxy in deploy/proxy."
  echo "How to replace its certificate: https://axiom.securitybuffor.com/docs/setup/https/"
  if openssl verify -CAfile proxy/authority/authority.pem proxy/certs/axiom.pem >/dev/null 2>&1; then
    echo "Browsers warn until they trust deploy/proxy/authority/authority.pem, the authority of the example."
  fi
  echo "Keep a copy of deploy/proxy/certs and deploy/proxy/authority: no backup of AXIOM has them."
else
  echo
  echo "AXIOM is running on $PORT. Put a TLS reverse proxy in front of it for https://$HOST."
fi
[[ "$HOST" == "*" ]] || how_to_find "$HOST"
cat <<MSG

Keep deploy/app.env safe and backed up separately: without ENCRYPTION_KEYS the data cannot be
decrypted, without BACKUP_KEY backups cannot be restored.
Next (reverse proxy, email, single sign-on): https://axiom.securitybuffor.com/docs/
MSG
