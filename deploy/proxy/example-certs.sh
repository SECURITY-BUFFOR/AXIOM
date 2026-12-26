#!/usr/bin/env bash
# Makes a certificate for the proxy if there is none yet, to try it out or for a closed network: a
# small authority of its own, and a certificate from it for the name in .env.
#
#   deploy/proxy/example-certs.sh
#
# Files that are there stay as they are. To renew a certificate, take its .pem away and run this
# again: the new one is for the same key.
set -euo pipefail
cd "$(dirname "$0")"
source ../lib.sh

fail() { echo "$*" >&2; exit 1; }
case "${1:-}" in
  "") ;;
  -h|--help) sed -n '2,8s/^# \?//p' "${0##*/}"; exit 0 ;;
  *) echo "unknown option $1" >&2; exit 2 ;;
esac
command -v openssl > /dev/null || fail "openssl is required."
[[ -s .env ]] || fail "Copy .env.example to .env in deploy/proxy and set AXIOM_HOST there first."

umask 077
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
ca_key=authority/authority.key ca_pem=authority/authority.pem

# as_new <file> <place>: puts a finished file into its place, and never over another one.
as_new() {
  cp -np "$1" "$2" 2> /dev/null || true
  cmp -s "$1" "$2" || fail "deploy/proxy/$2 could not be written."
}

new_key() { openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$1" 2> "$work/said" || fail "$(cat "$work/said")"; }

authority() {
  if [[ -e $ca_key && -e $ca_pem ]]; then return; fi
  if [[ -e $ca_key || -e $ca_pem ]]; then
    fail "Only one of the two files in deploy/proxy/authority is there. Put the other one back, or move this one away to get a new authority."
  fi
  mkdir -p authority
  chmod 755 authority
  cat > "$work/authority.cnf" << END
[req]
prompt = no
distinguished_name = name
x509_extensions = extensions
[name]
CN = Example authority $(openssl rand -hex 4)
[extensions]
basicConstraints = critical, CA:TRUE, pathlen:0
keyUsage = critical, keyCertSign, cRLSign
subjectKeyIdentifier = hash
END
  new_key "$work/authority.key"
  openssl req -x509 -new -sha256 -days 3650 -config "$work/authority.cnf" \
    -key "$work/authority.key" -out "$work/authority.pem" 2> "$work/said" || fail "$(cat "$work/said")"
  chmod 644 "$work/authority.pem"
  as_new "$work/authority.key" $ca_key
  as_new "$work/authority.pem" $ca_pem
  echo "Made deploy/proxy/$ca_pem. Browsers and other programs trust the certificates when they know it."
}

# certificate <name> <host>: certs/<name>.pem and certs/<name>.key for this host.
certificate() {
  local pem="certs/$1.pem" key="certs/$1.key" host="$2" problem
  if [[ -e $pem ]]; then
    problem="$(certificate_problem "$pem" "$key" "$host")"
    [[ -z "$problem" ]] || fail "deploy/proxy/$pem is there and stays, but something is wrong: $problem To get an example instead, move it away and run this again."
    echo "deploy/proxy/$pem is there and stays."
    return
  fi
  is_name "$host" || fail "A certificate needs a name such as $1.example.com, not \"$host\"."
  authority
  if [[ ! -e $key ]]; then
    new_key "$work/$1.key"
    as_new "$work/$1.key" "$key"
  fi
  cat > "$work/$1.cnf" << END
[req]
prompt = no
distinguished_name = name
[name]
O = Example certificate
[extensions]
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature
extendedKeyUsage = serverAuth
subjectAltName = DNS:$host
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
END
  openssl req -new -sha256 -config "$work/$1.cnf" -key "$key" -out "$work/$1.csr" 2> "$work/said" \
    || fail "deploy/proxy/$key cannot be used: $(head -1 "$work/said")"
  openssl x509 -req -sha256 -days 365 -in "$work/$1.csr" -CA $ca_pem -CAkey $ca_key \
    -set_serial "0x$(openssl rand -hex 16)" -extfile "$work/$1.cnf" -extensions extensions \
    -out "$work/$1.pem" 2> "$work/said" || fail "$(cat "$work/said")"
  chmod 644 "$work/$1.pem"
  as_new "$work/$1.pem" "$pem"
  echo "Made deploy/proxy/$pem for $host. It is valid for one year."
}

host="$(get_env .env AXIOM_HOST)"
if [[ -n "$(get_env .env AXIOM_LETSENCRYPT)" ]]; then
  echo "The certificate for $host comes from Let's Encrypt, so it needs no example."
else
  certificate axiom "$host"
fi
