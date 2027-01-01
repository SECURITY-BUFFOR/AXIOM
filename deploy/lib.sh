# Shared helpers of deploy/install.sh and deploy/update.sh.

# PDF sidecar image for an AXIOM image reference: `<repo>-pdf:<tag>`. Needs an explicit tag
# (`registry[:port]/path/axiom:1.2.3`); digests and untagged references need --pdf-image.
pdf_image_for() {
  local image="$1" last="${1##*/}"
  if [[ "$image" == *@* || "$last" != *:* ]]; then
    echo "cannot derive the PDF image from '$image': give a tagged image or pass --pdf-image" >&2
    return 1
  fi
  echo "${image%:*}-pdf:${last##*:}"
}

# The version that these files came with: the newest one that the changelog describes.
version_here() { sed -n '/^## \[[0-9]/{s/^## \[\([0-9.]*\)\].*/\1/p;q}' ../CHANGELOG.md; }

set_env() {
  local file="$1" key="$2" value="$3"
  if grep -q "^$key=" "$file" 2>/dev/null; then
    sed -i "s|^$key=.*|$key=$value|" "$file"
  else
    # Somebody's editor may have left out the end of the last line.
    [[ ! -s "$file" || -z "$(tail -c 1 "$file")" ]] || echo >> "$file"
    echo "$key=$value" >> "$file"
  fi
}

# get_env <file> <key>: the value as Compose reads it, or nothing, also when there is no such file.
get_env() {
  local value
  [[ -e "$1" ]] || return 0
  value="$(sed -n "s/^[[:space:]]*$2[[:space:]]*=[[:space:]]*//p" "$1" | tail -1)"
  case "$value" in
    \"*) value="${value#\"}" value="${value%%\"*}" ;;
    \'*) value="${value#\'}" value="${value%%\'*}" ;;
    *) value="${value%%[[:space:]]#*}" value="${value%"${value##*[![:space:]]}"}" ;;
  esac
  printf '%s\n' "$value"
}

# Whether this is a full name, such as axiom.example.com. Names without a dot belong to the
# services in Docker's networks, and an address cannot be the name of a site.
is_name() { [[ "$1" =~ ^[A-Za-z0-9]([A-Za-z0-9.-]*[A-Za-z0-9])?$ && "$1" == *.* && ! "$1" =~ ^[0-9.]+$ ]]; }

# docker_problem [build]: what the Docker of this machine lacks, or nothing. With "build", for building images, too.
docker_problem() {
  local version
  command -v docker > /dev/null || { echo "Docker is not installed."; return; }
  version="$(docker version --format '{{.Server.Version}}' 2> /dev/null)" || version=""
  # The Compose files use start_interval, which came with 25.
  if [[ "$version" =~ ^([0-9]+)\. && "${BASH_REMATCH[1]}" -lt 25 ]]; then
    echo "Docker ${version%%+*} is too old: 25 or newer is needed."
  fi
  docker compose version > /dev/null 2>&1 || echo "Docker's Compose plugin is missing."
  [[ "${1:-}" != build ]] || docker buildx version > /dev/null 2>&1 \
    || echo "Docker's buildx plugin is missing, which builds the images."
}

# require_docker [build]: goes on with a Docker that has everything, which it offers to install.
require_docker() {
  local problem answer="" script
  if command -v docker > /dev/null && ! problem="$(docker version --format '{{.Server.Version}}' 2>&1)"; then
    echo "Docker does not answer: $problem" >&2
    echo "Start it (systemctl start docker), and run this as root or as a member of the group docker." >&2
    exit 1
  fi
  problem="$(docker_problem "$@")"
  [[ -n "$problem" ]] || return 0
  printf '%s\n' "$problem" >&2
  if [[ -t 0 && "$(id -u)" == 0 ]] && command -v curl > /dev/null; then
    echo "Docker's own packages have everything. Docker's script from https://get.docker.com can install them" >&2
    echo "now, in place of what is here. Containers that run on this machine stop meanwhile." >&2
    read -rp "Install Docker's own packages? [y/N] " answer
  fi
  if [[ "$answer" == [yY]* ]]; then
    script="$(mktemp)"
    if ! { curl -fsSL https://get.docker.com -o "$script" && sh "$script" < /dev/null; }; then
      echo "Docker's script failed, see above." >&2
    fi
    rm -f "$script"
    problem="$(docker_problem "$@")"
    [[ -n "$problem" ]] || return 0
    printf '%s\n' "$problem" >&2
  fi
  echo "Install Docker's own packages, then start this again:" >&2
  echo "  curl -fsSL https://get.docker.com | sudo sh" >&2
  echo "Other ways: https://docs.docker.com/engine/install/" >&2
  exit 1
}

# how_to_find <name>: what to do when no DNS server knows the name.
how_to_find() {
  local address
  if timeout 5 getent ahosts "$1" > /dev/null; then return; fi
  # The address with which this machine goes to others. Nothing is sent.
  address="$(ip -4 route get 192.0.2.1 2> /dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p')" || true
  echo "No DNS server knows $1 yet. Add it there, or to the hosts file of every computer that opens it:"
  echo "  ${address:-<address of this machine>} $1"
}

# port_taken <port> [address]: whether a program on this machine listens there, by default on any address.
port_taken() {
  if [[ -n "${2:-}" ]]; then
    timeout 5 bash -c ': <> "/dev/tcp/$1/$2"' _ "$2" "$1" 2> /dev/null
  else
    grep -qE "^ *[0-9]+: [0-9A-F]+:$(printf %04X "$1") [0-9A-F]+:0000 0A" /proc/net/tcp /proc/net/tcp6 2> /dev/null
  fi
}

# certificate_problem <certificate> <key> <name>: why a server cannot use them, or nothing.
certificate_problem() {
  local pem="$1" key="$2" host="$3" of_pem of_key
  [[ -e "$pem" ]] || { echo "$pem is missing."; return; }
  [[ -e "$key" ]] || { echo "$key is missing."; return; }
  if ! of_pem="$(openssl x509 -in "$pem" -noout -pubkey 2> /dev/null)"; then
    echo "$pem has no certificate in PEM format."
  elif ! of_key="$(openssl pkey -in "$key" -pubout -passin pass: 2> /dev/null)"; then
    echo "$key has no key in PEM format, or the key has a password."
  elif [[ "$of_pem" != "$of_key" ]]; then
    echo "$key does not belong to $pem. The certificate of the server comes first in that file, then its chain."
  elif ! openssl x509 -in "$pem" -noout -checkhost "$host" | grep -q 'does match'; then
    echo "$pem is not for $host."
  elif ! openssl x509 -in "$pem" -noout -checkend 0 > /dev/null; then
    echo "$pem has expired."
  fi
}

# siphon_proxy_on <port>: the container and the host name of SIPHON's proxy if that has the port, or nothing.
siphon_proxy_on() {
  local container host
  for container in $(docker ps --filter "publish=$1" --format '{{.Names}}'); do
    host="$(docker inspect -f '{{range .Config.Env}}{{println .}}{{end}}' "$container" | sed -n 's/^SIPHON_HOST=//p')"
    [[ -z "$host" ]] || echo "$container, for $host"
  done
}

# Builds the images from the source here. SYSTEM_PACKAGES is new every week, and so are the packages of
# Debian in them, such as Chromium. Without it Docker would take those of the first build for ever.
build_images() { SYSTEM_PACKAGES="$(date +%G-%V)" docker compose build --pull; }

# start <seconds>: starts everything and waits until AXIOM answers.
start() {
  if ! docker compose up -d --wait --wait-timeout "$1" < /dev/null; then
    echo "AXIOM did not start, or did not answer within $(($1 / 60)) minutes. See what it does: cd deploy && docker compose logs --tail 50 axiom" >&2
    echo "When it still changes the database, let it finish, then start the rest: docker compose up -d --wait" >&2
    return 1
  fi
}

# Starts the proxy in deploy/proxy anew if it runs, so that it has what an update changed there.
update_proxy() {
  # deploy/proxy/.env has a project name of its own, which one in the environment would replace.
  in_proxy() { (cd proxy && env -u COMPOSE_PROJECT_NAME docker compose "$@"); }
  [[ -s proxy/.env && -n "$(in_proxy ps -q caddy)" ]] || return 0
  in_proxy pull --quiet caddy || echo "No newer proxy could be fetched (see above), so it stays as it is." >&2
  echo "Starting the proxy anew…"
  if ! in_proxy up -d --force-recreate --wait --wait-timeout 180; then
    echo "AXIOM was updated, but the proxy in front of it does not answer. See what it says:" >&2
    echo "  cd deploy/proxy && docker compose logs caddy && ./check-certs.sh" >&2
    return 1
  fi
}
