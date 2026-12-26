#!/usr/bin/env bash
# Says whether the proxy can use a certificate: whether it is for the right name and fits its key.
# Changes nothing.
#
#   deploy/proxy/check-certs.sh                                    those in certs/
#   deploy/proxy/check-certs.sh <certificate> <key> [<host name>]  others, by default for the name in .env
set -euo pipefail
here="$(dirname "$0")"
source "$here/../lib.sh"

# check <certificate> <key> <host>
check() {
  local problem until
  problem="$(certificate_problem "$@")"
  if [[ -n "$problem" ]]; then
    echo "$problem" >&2
    return 1
  fi
  until="$(openssl x509 -in "$1" -noout -enddate)"
  echo "$1 is for $3, fits its key, and is valid until ${until#*=}."
}

command -v openssl > /dev/null || { echo "openssl is required." >&2; exit 1; }
case "${1:-}" in
  -h|--help) sed -n '2,6s/^# \?//p' "$0"; exit 0 ;;
  "") ;;
  *)
    host="${3:-$(get_env "$here/.env" AXIOM_HOST)}"
    [[ -n "${2:-}" && -n "$host" ]] || { echo "Pass a certificate, its key and the host name." >&2; exit 2; }
    check "$1" "$2" "$host"
    exit
    ;;
esac

host="$(get_env "$here/.env" AXIOM_HOST)"
[[ -n "$host" ]] || { echo "There is no AXIOM_HOST in deploy/proxy/.env." >&2; exit 1; }
if [[ -n "$(get_env "$here/.env" AXIOM_LETSENCRYPT)" ]]; then
  echo "The certificate for $host comes from Let's Encrypt."
else
  check "$here/certs/axiom.pem" "$here/certs/axiom.key" "$host"
fi
