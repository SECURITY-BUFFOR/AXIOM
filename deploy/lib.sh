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

# Wait until the API answers its health check (stdin detached: callers may read user input).
wait_healthy() {
  local seconds="${1:-180}"
  for _ in $(seq 1 $((seconds / 2))); do
    if docker compose exec -T axiom curl -fsS http://localhost:8000/api/public/utils/healthcheck/ </dev/null >/dev/null 2>&1; then
      return 0
    fi
    sleep 2
  done
  echo "AXIOM did not become healthy within ${seconds}s; see: docker compose logs axiom" >&2
  return 1
}
