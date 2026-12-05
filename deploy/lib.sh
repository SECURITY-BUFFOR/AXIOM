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
    echo "$key=$value" >> "$file"
  fi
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
