#!/usr/bin/env bash
# Tests the installation in Docker: installs AXIOM from source in throwaway copies of this folder,
# with the proxy in deploy/proxy and without it, and updates it.
#
#   scripts/install-test.sh
#   scripts/install-test.sh proxy     only the part with the proxy
#   scripts/install-test.sh update    only the part without it, with an update
#   scripts/install-test.sh checks    only what needs no Docker: what the scripts check, and what they would do (seconds)
#
# The two parts can run at the same time.
# Uses ports 18200 to 18202 and 18243 to 18249, and names of its own that begin with
# axiom-install-test. Containers, volumes, images and copies are removed at the end, also after a
# failure. Other installations of AXIOM on this machine are left alone.
set -euo pipefail
cd "$(dirname "$0")/.."

work="$(mktemp -d)"
name="axiom-install-test-$$"
export AXIOM_IMAGE="axiom-install-test:$$" AXIOM_PDF_IMAGE="axiom-pdf-install-test:$$"
siphon="$name-siphon" model="$name-model" other="$name-other"
listener=""
export AXIOM_ADMIN=firstadmin AXIOM_PASSWORD="Install-Test-Pass-$$"

clean_up() {
  local status=$? copy
  [[ -z "$listener" ]] || kill "$listener" 2> /dev/null || true
  docker rm -f "$siphon" "$model" "$other" > /dev/null 2>&1 || true
  for copy in one two three; do
    [[ -s "$work/$copy/deploy/proxy/.env" ]] || continue
    (
      export COMPOSE_PROJECT_NAME="$name-$copy-proxy"
      cd "$work/$copy/deploy/proxy"
      [[ $status -eq 0 ]] || docker compose logs --tail 30
      docker compose down --volumes
    ) 2> /dev/null || true
  done
  for copy in one two three; do
    [[ -s "$work/$copy/deploy/.env" ]] || continue
    (
      export COMPOSE_PROJECT_NAME="$name-$copy"
      cd "$work/$copy/deploy"
      [[ $status -eq 0 ]] || docker compose logs --tail 30 axiom
      docker compose down --volumes --remove-orphans
    ) 2> /dev/null || true
  done
  docker image rm "$AXIOM_IMAGE" "$AXIOM_PDF_IMAGE" > /dev/null 2>&1 || true
  rm -rf "$work"
  if [[ $status -eq 0 ]]; then echo "Installation test: passed"; else echo "Installation test: FAILED" >&2; fi
}
trap clean_up EXIT

step() { echo "== $* ($SECONDS s)"; }
fail() { echo "$*" >&2; exit 1; }

# An empty repository beside the copies knows what .gitignore leaves out, also where this folder
# is not a repository itself.
git init -q "$work/git"
in_git() { git --git-dir="$work/git/.git" --work-tree="$PWD" "$@"; }

# copy_of_repository <copy>: the installer never runs in this folder.
copy_of_repository() {
  mkdir "$work/$1"
  in_git ls-files -z --others --exclude-standard | tar --null -T - -c | tar -x -C "$work/$1"
}

# install <copy> <port> [arguments]
install() {
  local copy="$1" port="$2"
  shift 2
  COMPOSE_PROJECT_NAME="$name-$copy" "$work/$copy/deploy/install.sh" --port "127.0.0.1:$port" "$@"
}

compose() { (cd "$work/$1/deploy" && shift && docker compose "$@"); }

# request <base address> <method> <path> [curl arguments]: the answer, or a failure for an error status.
request() {
  local base="$1" method="$2" path="$3" jar="$work/cookies-${1##*:}"
  shift 3
  curl -sS --cacert "$work/authority.pem" --resolve axiom.test:18243:127.0.0.1 --resolve axiom.test:18245:127.0.0.1 --fail-with-body -b "$jar" -c "$jar" \
    -o "$work/answer" -X "$method" "$@" "$base$path" || { head -c 2000 "$work/answer" >&2; fail " <- $method $path"; }
  cat "$work/answer"
}
post() { request "$1" POST "$2" -H 'Content-Type: application/json' --data "$3"; }
# Twice: administrator rights need an identity confirmed a moment ago.
sign_in() {
  local login="{\"username\": \"$AXIOM_ADMIN\", \"password\": \"$AXIOM_PASSWORD\"}"
  post "$1" /api/v1/auth/login/ "$login" > /dev/null
  post "$1" /api/v1/auth/login/ "$login" > /dev/null
  post "$1" /api/v1/pentestusers/self/admin/enable/ '{}' > /dev/null
}
# project <base address>: a new project; prints its id.
project() {
  local design
  design="$(request "$1" GET '/api/v1/projecttypes/?scope=global' | field results.0.id)"
  post "$1" /api/v1/pentestprojects/ "{\"name\": \"Install test\", \"project_type\": \"$design\"}" | field id
}

# field <path>: one value of the JSON on standard input, such as id or results.0.id.
field() {
  python3 -I -c '
import json, sys
value = json.load(sys.stdin)
for part in sys.argv[1].split("."):
    value = value[int(part)] if isinstance(value, list) else value[part]
print(json.dumps(value) if isinstance(value, (bool, list, dict)) else value)' "$1"
}

# until_true <what> <command …>: waits up to half a minute.
until_true() {
  local what="$1"
  shift
  for _ in $(seq 60); do
    if "$@"; then return; fi
    sleep 0.5
  done
  fail "never happened: $what"
}

# ---- What the installer checks before it asks or writes anything ----

checks_part() {
  local fake="$work/fake" dir="$work/checks/deploy" said
  copy_of_repository checks
  # A Docker as FAKE_… describe it, root, and Docker's script for installing it.
  mkdir "$fake"
  cat > "$fake/docker" <<'SH'
#!/bin/sh
[ ! -e "$FAKE_DIR/installed" ] || { FAKE_VERSION=29.0.0 FAKE_WITHOUT=; }
case "$1 $2" in
  "version "*) [ -n "$FAKE_VERSION" ] || { echo "permission denied" >&2; exit 1; }; echo "$FAKE_VERSION" ;;
  "$FAKE_WITHOUT version") echo "docker: '$FAKE_WITHOUT' is not a docker command." >&2; exit 1 ;;
  "buildx version" | "compose version") echo v9.9.9 ;;
  *) echo "docker $*: not expected here" >&2; exit 1 ;;
esac
SH
  printf '#!/bin/sh\necho 0\n' > "$fake/id"
  cat > "$fake/curl" <<'SH'
#!/bin/sh
case "$*" in *https://get.docker.com*) ;; *) echo "curl $*: not expected here" >&2; exit 1 ;; esac
while [ "$1" != -o ]; do shift; done
echo 'touch "$FAKE_DIR/installed"' > "$2"
SH
  chmod +x "$fake"/*
  # check <version of Docker> <missing plugin> [arguments]: what the installer says.
  check() {
    local version="$1" without="$2"
    shift 2
    env -u AXIOM_ADMIN -u AXIOM_PASSWORD PATH="$fake:$PATH" FAKE_DIR="$fake" FAKE_VERSION="$version" \
      FAKE_WITHOUT="$without" "$dir/install.sh" --port 127.0.0.1:18249 "$@" < /dev/null 2>&1 || true
  }
  # answers <text to type> <arguments>: the same with somebody in front of it, and Docker 20.10.24 without buildx.
  answers() {
    local typed="$1"
    shift
    env -u AXIOM_ADMIN -u AXIOM_PASSWORD PATH="$fake:$PATH" FAKE_DIR="$fake" FAKE_VERSION=20.10.24+dfsg1 \
      FAKE_WITHOUT=buildx timeout 20 python3 -I -c '
import os, pty, sys
pid, fd = pty.fork()
if pid == 0:
    os.execvp(sys.argv[2], sys.argv[2:])
os.write(fd, sys.argv[1].encode())
try:
    while data := os.read(fd, 4096):
        os.write(1, data)
except OSError:
    pass
os.waitpid(pid, 0)' "$typed" "$dir/install.sh" --port 127.0.0.1:18249 "$@" || true
  }
  # says <text> …: whether all of it is in what the installer said.
  says() { local text; for text; do grep -qF -- "$text" <<< "$said" || fail "it does not say \"$text\": $said"; done; }
  written() { [[ -e "$dir/.env" || -e "$dir/app.env" || -e "$dir/proxy/.env" ]]; }

  step "A Docker that cannot do it is refused before anything is asked or written"
  said="$(check 20.10.24+dfsg1 buildx --host axiom.test --proxy)"
  says 'Docker 20.10.24 is too old' '25 or newer' buildx 'https://get.docker.com'
  said="$(check 29.0.0 buildx --host axiom.test --proxy)"
  says buildx 'https://get.docker.com'
  if grep -q 'too old' <<< "$said"; then fail "Docker 29 is new enough: $said"; fi
  said="$(check 29.0.0 compose --host axiom.test)"
  says 'Compose plugin'
  said="$(check '' '' --host axiom.test)"
  says 'does not answer' 'permission denied'
  mkdir "$work/no-docker"
  ln -s /usr/bin/* "$work/no-docker/"
  rm "$work/no-docker/docker"
  said="$(PATH="$work/no-docker" "$dir/install.sh" --host axiom.test < /dev/null 2>&1 || true)"
  says 'Docker is not installed' 'https://get.docker.com'
  if written; then fail "settings were written"; fi

  step "It installs Docker's own packages, but only when somebody says yes"
  said="$(answers $'n\n' --host axiom.test)"
  says '20.10.24 is too old' '[y/N]'
  [[ ! -e "$fake/installed" ]] || fail "it installed Docker without a yes"
  # What comes after the check: here AXIOM is installed.
  echo ALLOWED_HOSTS=axiom.test > "$dir/app.env"
  said="$(answers $'y\n' --host axiom.test)"
  [[ -e "$fake/installed" ]] || fail "it did not install Docker: $said"
  says 'AXIOM is installed'
  rm "$fake/installed"
  said="$(check 25.0.0 '' --host axiom.test)"
  says 'AXIOM is installed'
  # Nothing is built then.
  said="$(check 25.0.0 buildx --host axiom.test --image registry.test/axiom:1)"
  says 'AXIOM is installed'
  rm "$dir/app.env"

  step "The name from the guide is no name for an installation"
  said="$(check 29.0.0 '' --host axiom.example.com --proxy)"
  says 'example from the guide'
  said="$(check 29.0.0 '' --proxy)"
  says 'Pass --host'
  # A build that failed leaves empty settings. They are no installation.
  : > "$dir/app.env"
  touch "$fake/installed"
  said="$(answers $'\x04' --host axiom.test)"
  says 'Username of the first superuser'
  rm "$dir/app.env"
  # Somebody in front of it is asked again. Ctrl+D ends it at the next question.
  touch "$fake/installed"
  said="$(answers $'axiom.test\n\x04')"
  says 'Name under which people will open AXIOM' 'Username of the first superuser'
  said="$(answers $'axiom\naxiom.test\n\x04' --host axiom.example.com)"
  says 'example from the guide' 'Username of the first superuser'
  if written; then fail "settings were written"; fi

  step "It says how to get another example certificate, when an earlier try made one for another name"
  printf '%s\n' AXIOM_HOST=other.test HTTP_PORT=18247 HTTPS_PORT=18248 > "$dir/proxy/.env"
  "$dir/proxy/example-certs.sh" > /dev/null
  said="$(check 29.0.0 '' --host axiom.test --proxy)"
  says 'not for axiom.test' 'rm deploy/proxy/certs/axiom.pem'
  rm "$dir/proxy/certs/axiom.pem"
  said="$(answers $'\x04' --host axiom.test --proxy)"
  says 'Username of the first'
  rm -r "$fake"
}

# ---- What the scripts tell Docker and git ----

scripts_part() {
  # The copy of this check, its folder deploy, and what the Docker of this check knows.
  local number=0 copy dir server said programs="$work/programs"
  # Notes what it is asked. The files in $SERVER say how it answers.
  mkdir "$programs"
  cat > "$programs/docker" <<'SH'
#!/bin/sh
on() { [ -e "$SERVER/$1" ]; }
echo "$* image=$AXIOM_IMAGE packages=$SYSTEM_PACKAGES" >> "$SERVER/calls"
case "$*" in
  "version "*) echo 29.0.0 ;;
  "compose version" | "buildx version") echo v9.9.9 ;;
  "volume inspect "*) on volume ;;
  "compose run "*keygen) printf '%s\n' '# Secrets' SECRET_KEY=new ENCRYPTION_KEYS=new BACKUP_KEY=new ;;
  *" axiom user create "*) ! on refuses-berta || case "$*" in *berta*) ;; *) exit 1 ;; esac ;;
  *" axiom backup "*) echo "a backup"; ! on no-backup ;;
  *" axiom --version") echo "axiom $(cat "$SERVER/version")" ;;
  "compose pull "*axiom*) ! on no-image ;;
  "compose up "*) ! on no-start || exit 1; ! on next || cp "$SERVER/next" "$SERVER/version" ;;
esac
SH
  chmod +x "$programs/docker"
  asked() { grep -E -- "$1" "$server/calls"; }
  # begin <version> [installed]: a new copy and a new Docker, which runs this version.
  begin() {
    number=$((number + 1))
    copy="$work/scripts-$number" dir="$work/scripts-$number/deploy" server="$work/server-$number"
    copy_of_repository "scripts-$number"
    mkdir "$server"
    echo "$1" > "$server/version"
    : > "$server/calls"
    [[ "${2:-}" == installed ]] || return 0
    printf '%s\n' COMPOSE_PROJECT_NAME=axiom "AXIOM_IMAGE=registry.test/axiom:$1" \
      "AXIOM_PDF_IMAGE=registry.test/axiom-pdf:$1" > "$dir/.env"
    printf '%s\n' ALLOWED_HOSTS=axiom.test USE_X_FORWARDED_FOR=true > "$dir/app.env"
  }
  # with_server <command …>: with that Docker, and without the names that the other parts use.
  with_server() {
    env -u AXIOM_IMAGE -u AXIOM_PDF_IMAGE -u COMPOSE_PROJECT_NAME PATH="$programs:$PATH" SERVER="$server" timeout 60 "$@"
  }
  # run <script> [arguments]: its answer is in $said.
  run() { said="$(with_server "$copy/$1" "${@:2}" < /dev/null 2>&1)"; }
  says() { local text; for text; do grep -qF -- "$text" <<< "$said" || fail "it does not say \"$text\": $said"; done; }
  refused() { if run "$@"; then fail "it did not refuse: $said"; fi; }
  # as_git <folder> <arguments>
  as_git() { git -C "$1" -c user.name=Test -c user.email=test@axiom.test "${@:2}"; }

  updates_nothing_after_an_interrupted_installation() {
    begin 1.1.0
    : > "$dir/app.env"
    refused deploy/update.sh
    says 'install.sh first'
    [[ ! -s "$dir/app.env" ]] || fail "it wrote into the empty settings"
  }
  leaves_no_broken_backup() {
    begin 1.1.0 installed
    touch "$server/no-backup"
    refused deploy/update.sh
    says 'nothing was updated' '--no-backup'
    [[ -z "$(ls "$dir/backups")" ]] || fail "it left $(ls "$dir/backups")"
    if asked '^compose (pull|up)'; then fail "it went on without a backup"; fi
    begin 1.1.0 installed
    run deploy/update.sh
    [[ -s "$(ls "$dir"/backups/*.axiombak)" ]] || fail "no backup"
    [[ "$(stat -c %a "$dir/backups")" == 700 ]] || fail "others can read the backups"
  }
  keeps_the_settings_when_there_is_no_such_image() {
    begin 1.1.0 installed
    touch "$server/no-image"
    refused deploy/update.sh --image registry.test/axiom:1.2.0
    says 'registry.test/axiom:1.2.0' 'nothing was updated'
    grep -qx AXIOM_IMAGE=registry.test/axiom:1.1.0 "$dir/.env" || fail "the settings name an image that is not there"
    begin 1.1.0 installed
    echo 1.2.0 > "$server/next"
    run deploy/update.sh --image registry.test/axiom:1.2.0 || fail "$said"
    says 'Updated: axiom 1.2.0'
    asked '^compose pull .*image=registry.test/axiom:1.2.0' > /dev/null || fail "it did not get the new image"
    grep -qx AXIOM_IMAGE=registry.test/axiom:1.2.0 "$dir/.env" || fail "the settings name the old image"
  }
  says_when_the_version_is_the_same() {
    begin 1.1.0 installed
    run deploy/update.sh || fail "$said"
    if grep -q Updated <<< "$said"; then fail "nothing was updated: $said"; fi
    says 'still axiom 1.1.0' 'deploy/update.sh --image registry.test/axiom:'
  }
  gets_new_images_of_the_services_too() {
    begin 1.1.0 installed
    run deploy/update.sh
    asked '^compose pull .*db redis' > /dev/null || fail "PostgreSQL and Redis stay as they are"
    # From source: with new system packages every week.
    begin 1.1.0 installed
    sed -i /IMAGE/d "$dir/.env"
    run deploy/update.sh
    asked "^compose build --pull .*packages=$(date +%G-%V)" > /dev/null || fail "the packages in the image stay as they are"
  }
  says_how_to_go_back() {
    begin 1.1.0 installed
    touch "$server/no-start"
    refused deploy/update.sh --image registry.test/axiom:1.2.0
    says 'did not answer' 'docker compose down' 'docker volume rm axiom_db-data' '--image registry.test/axiom:1.1.0' \
      'axiom restore' "$(cd "$dir" && ls backups/*.axiombak)"
    begin 1.1.0 installed
    touch "$server/no-start"
    refused deploy/update.sh --no-backup
    if grep -q 'axiom restore' <<< "$said"; then fail "there is no backup to go back to: $said"; fi
  }
  leaves_the_settings_of_the_proxy_alone() {
    begin 1.1.0 installed
    sed -i /USE_X/d "$dir/app.env"
    run deploy/update.sh
    says USE_X_FORWARDED_FOR
    if grep -q USE_X "$dir/app.env"; then fail "without a proxy visitors choose their address now"; fi
  }
  # new_version <version>: the origin of this copy has it, with a new docker-compose.yml, and one more commit after it.
  new_version() {
    local origin="$work/origin-$number" ahead="$work/ahead-$number" what
    as_git "$copy" init -q -b main
    as_git "$copy" add .
    as_git "$copy" commit -qm installed
    git clone -q --bare "$copy" "$origin"
    as_git "$copy" remote add origin "$origin"
    as_git "$copy" fetch -q
    as_git "$copy" branch -q --set-upstream-to origin/main
    git clone -q "$origin" "$ahead"
    for what in "of $1" "after $1"; do
      echo "# $what" >> "$ahead/deploy/docker-compose.yml"
      as_git "$ahead" commit -qam "$what"
      [[ "$what" != of* ]] || as_git "$ahead" tag "v$1"
    done
    as_git "$ahead" push -q --tags origin main
  }
  gets_the_files_that_belong_to_the_image() {
    begin 1.1.0 installed
    new_version 1.2.0
    run deploy/update.sh --image registry.test/axiom:1.2.0 || fail "$said"
    [[ "$(tail -1 "$dir/docker-compose.yml")" == "# of 1.2.0" ]] || fail "docker-compose.yml is not of 1.2.0: $said"
    # Changes of the administrator go before.
    begin 1.1.0 installed
    new_version 1.2.0
    echo "# own" >> "$dir/docker-compose.yml"
    run deploy/update.sh --image registry.test/axiom:1.2.0 || fail "it stopped because of changed files: $said"
    says 'stay as they are'
    # Without git, as in the archive of a release. With a version that the files here never have.
    begin 1.1.0 installed
    run deploy/update.sh --image ghcr.io/security-buffor/axiom:99.0.0 || fail "$said"
    says 'releases/download/v99.0.0/axiom-99.0.0-deploy.tar.gz'
  }
  gets_the_source_only_from_its_own_repository() {
    local around before
    # AXIOM unpacked inside another repository, which has something new.
    begin 1.1.0
    new_version 1.2.0
    around="$copy" before="$(git -C "$copy" rev-parse HEAD)"
    begin 1.1.0 installed
    sed -i /IMAGE/d "$dir/.env"
    mv "$copy" "$around/inside"
    copy="$around/inside" run deploy/update.sh || fail "$said"
    [[ "$(git -C "$around" rev-parse HEAD)" == "$before" ]] || fail "it updated the repository around it"
    # A branch without a place for new versions.
    begin 1.1.0 installed
    sed -i /IMAGE/d "$dir/.env"
    as_git "$copy" init -q -b main
    as_git "$copy" add .
    as_git "$copy" commit -qm installed
    run deploy/update.sh || fail "$said"
    says 'as it is here'
  }
  asks_for_the_value_of_an_option() {
    local option
    begin 1.1.0
    for option in --host --port --image --pdf-image --keys; do
      refused deploy/install.sh "$option"
      says 'needs a'
    done
    refused deploy/update.sh --image
    says 'needs a'
  }
  # Installs without asking.
  installs() { AXIOM_ADMIN=anna AXIOM_PASSWORD=long-enough-for-this run deploy/install.sh --host axiom.test --port 127.0.0.1:18249 "$@"; }
  refuses_a_database_of_somebody_else() {
    begin 1.1.0
    touch "$server/volume"
    if installs; then fail "it took the database of another installation"; fi
    says axiom_db-data COMPOSE_PROJECT_NAME
    [[ ! -e "$dir/.env" ]] || fail "it wrote settings"
    # What an interrupted installation left here is no database yet.
    echo COMPOSE_PROJECT_NAME=axiom > "$dir/.env"
    : > "$dir/app.env"
    installs || fail "$said"
  }
  takes_only_a_name() {
    local host
    begin 1.1.0
    for host in axiom.test:8000 'axiom test' 'axiom.test"' 'a$b'; do
      refused deploy/install.sh --no-tls --host "$host"
      says 'Pass only the name'
    done
    # The port is checked before the images are built.
    python3 -I -c "import socket, time; s = socket.create_server(('127.0.0.1', 18249)); time.sleep(60)" &
    listener=$!
    until_true "the port is taken" bash -c ": <> /dev/tcp/127.0.0.1/18249" 2> /dev/null
    if installs --port 127.0.0.1:18249; then fail "it installed on a port that is taken"; fi
    says 'uses port 18249' '--port'
    kill "$listener"
    listener=""
    [[ ! -e "$dir/.env" ]] || fail "it wrote settings"
  }
  trusts_a_proxy_only_when_there_is_one() {
    begin 1.1.0
    installs --no-tls || fail "$said"
    grep -qx USE_X_FORWARDED_FOR=false "$dir/app.env" || fail "visitors choose their address"
    begin 1.1.0
    installs || fail "$said"
    grep -qx USE_X_FORWARDED_FOR=true "$dir/app.env" || fail "all visitors have the address of the proxy"
  }
  explains_the_settings_that_people_change() {
    begin 1.1.0
    installs || fail "$said"
    grep -q UPDATE_CHECK "$dir/app.env" || fail "nothing says how to switch off the question about new versions"
    grep -q EMAIL_USE_SSL "$dir/app.env" || fail "EMAIL_USE_SSL is missing"
    grep -qF "single quotes" "$dir/app.env" || fail "nothing says how to write a password with a dollar sign"
  }
  takes_the_keys_of_the_old_server() {
    local old="$work/old-app.env" line
    begin 1.1.0
    printf '%s\n' SECRET_KEY=s "ENCRYPTION_KEYS='[{\"id\": \"a\"}]'" DEFAULT_ENCRYPTION_KEY_ID=a \
      ENCRYPTION_PLAINTEXT_FALLBACK=true DATABASE_URL=postgres://old > "$old"
    if installs --keys "$old"; then fail "it went on without BACKUP_KEY"; fi
    says BACKUP_KEY
    [[ ! -e "$dir/.env" ]] || fail "it wrote settings"
    echo BACKUP_KEY=b >> "$old"
    installs --keys "$old" || fail "$said"
    for line in SECRET_KEY=new "ENCRYPTION_KEYS='[{\"id\": \"a\"}]'" DEFAULT_ENCRYPTION_KEY_ID=a ENCRYPTION_PLAINTEXT_FALLBACK=true BACKUP_KEY=b; do
      grep -qxF "$line" "$dir/app.env" || fail "not in app.env: $line"
    done
    for line in SECRET_KEY ENCRYPTION_KEYS BACKUP_KEY DATABASE_URL; do
      [[ "$(grep -c "^$line=" "$dir/app.env")" == 1 ]] || fail "app.env does not have one $line"
    done
    says 'ENCRYPTION_KEYS and BACKUP_KEY' '--keys'
  }
  installs_the_images_of_its_archive() {
    local version
    version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)"
    begin 1.1.0
    # What release.yml puts into it.
    mkdir "$work/archive"
    mv "$copy"/{deploy,plugins,README.md,CHANGELOG.md,LICENSE} "$work/archive/"
    copy="$work/archive" dir="$work/archive/deploy"
    installs || fail "$said"
    grep -qx "AXIOM_IMAGE=ghcr.io/security-buffor/axiom:$version" "$dir/.env" || fail "it does not install the images of $version: $said"
    if asked '^compose build'; then fail "there is nothing to build from"; fi
  }
  asks_twice_for_every_password() {
    begin 1.1.0
    touch "$server/refuses-berta"
    said="$(printf '%s\n' anna one-password-12 one-password-12 berta two-password-12 another-one-12 two-password-12 two-password-12 \
      | (unset AXIOM_ADMIN AXIOM_PASSWORD; with_server "$dir/install.sh" --host axiom.test --port 127.0.0.1:18249) 2>&1)" || fail "$said"
    says 'The passwords differ'
    asked 'user create --username berta' > /dev/null || fail "it did not create berta"
  }
  says_that_an_expired_certificate_is_an_example() {
    begin 1.1.0
    printf '%s\n' AXIOM_HOST=axiom.test HTTP_PORT=18247 HTTPS_PORT=18248 > "$dir/proxy/.env"
    "$dir/proxy/example-certs.sh" > /dev/null
    # The same key and authority, but with a certificate of 2020.
    (
      cd "$server"
      : > index
      echo 07 > serial
      printf '%s\n' [ca] default_ca=d [d] database=index new_certs_dir=. serial=serial default_md=sha256 policy=p [p] commonName=supplied > settings
      openssl req -new -key "$dir/proxy/certs/axiom.key" -subj /CN=axiom.test > request
      openssl ca -batch -notext -config settings -cert "$dir/proxy/authority/authority.pem" -keyfile "$dir/proxy/authority/authority.key" \
        -in request -startdate 20200101000000Z -enddate 20210101000000Z -extfile <(echo subjectAltName=DNS:axiom.test) \
        -out "$dir/proxy/certs/axiom.pem"
    ) > /dev/null 2>&1 || fail "no certificate of 2020"
    if installs --proxy; then fail "it installed with a certificate that has expired"; fi
    says 'has expired' 'It is an example'
  }
  keeps_secrets_out_of_git() {
    local file
    for file in deploy/backups/axiom-1.axiombak deploy/app.env deploy/app.env.new deploy/app.env.bak deploy/.env deploy/.env.old deploy/other.env x.axiombak; do
      in_git check-ignore -q "$file" || fail "git would take $file"
    done
    if in_git check-ignore -q deploy/app.env.example; then fail "git leaves out the example"; fi
  }
  leaves_an_installation_alone_during_development() {
    begin 1.1.0 installed
    run scripts/dev.sh --stop || fail "$said"
    asked '^compose -p axiom-dev ' > /dev/null || fail "it stops the database of the installation: $(cat "$server/calls")"
    if grep 'docker compose' "$copy/justfile" | grep -v -e '-p axiom-dev'; then fail "just takes the database of the installation"; fi
  }

  local check
  for check in updates_nothing_after_an_interrupted_installation leaves_no_broken_backup keeps_the_settings_when_there_is_no_such_image \
    says_when_the_version_is_the_same gets_new_images_of_the_services_too says_how_to_go_back leaves_the_settings_of_the_proxy_alone \
    gets_the_files_that_belong_to_the_image gets_the_source_only_from_its_own_repository asks_for_the_value_of_an_option \
    refuses_a_database_of_somebody_else takes_only_a_name trusts_a_proxy_only_when_there_is_one explains_the_settings_that_people_change \
    takes_the_keys_of_the_old_server installs_the_images_of_its_archive asks_twice_for_every_password \
    says_that_an_expired_certificate_is_an_example keeps_secrets_out_of_git leaves_an_installation_alone_during_development; do
    step "It ${check//_/ }"
    $check
  done
}

# ---- The proxy ----

proxy_part() {
  local host=axiom.test https=18243 http=18244 dir="$work/one/deploy/proxy"
  local settings="$dir/.env" own="$work/own" base="https://axiom.test:18243" said sums before from
  mkdir "$own" "$work/away"

  install_proxy() {
    local copy="$1" port="$2"
    shift 2
    install "$copy" "$port" --host "$host" --proxy "$@" < /dev/null
  }
  in_proxy() { (cd "$dir" && docker compose "$@"); }
  begin_anew() { in_proxy up -d --wait --force-recreate > /dev/null 2>&1; }
  through() { curl -sS --resolve "$host:$https:127.0.0.1" --resolve "$host:$http:127.0.0.1" "$@"; }
  answers_through() { through -fo /dev/null --cacert "$work/authority.pem" "$base/" 2> /dev/null; }

  # An authority of a company, with another one below it that signs the certificates.
  openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj "/CN=Acme root" -addext keyUsage=critical,keyCertSign \
    -keyout "$own/root.key" -out "$own/root.pem" 2> /dev/null
  openssl req -newkey rsa:2048 -nodes -subj "/CN=Acme servers" -keyout "$own/below.key" \
    -out "$own/below.csr" 2> /dev/null
  openssl x509 -req -in "$own/below.csr" -CA "$own/root.pem" -CAkey "$own/root.key" -days 30 \
    -set_serial 2 -extfile <(printf '%s\n' basicConstraints=critical,CA:TRUE keyUsage=critical,keyCertSign \
      subjectKeyIdentifier=hash authorityKeyIdentifier=keyid) -out "$own/below.pem" 2> /dev/null
  # own_certificate <host>: a new key and its certificate with the chain, as axiom.key and axiom.pem.
  own_certificate() {
    openssl req -newkey rsa:2048 -nodes -subj "/O=Acme" -keyout "$dir/certs/axiom.key" \
      -out "$own/server.csr" 2> /dev/null
    openssl x509 -req -in "$own/server.csr" -CA "$own/below.pem" -CAkey "$own/below.key" -days 30 \
      -set_serial "0x$(openssl rand -hex 8)" -extfile <(printf '%s\n' "subjectAltName=DNS:$1" \
      subjectKeyIdentifier=hash authorityKeyIdentifier=keyid) 2> /dev/null \
      | cat - "$own/below.pem" > "$dir/certs/axiom.pem"
  }

  step "A proxy that cannot work is refused before anything is written"
  copy_of_repository one
  for script in install.sh update.sh proxy/example-certs.sh proxy/check-certs.sh; do
    said="$(cd "$work/one" && "deploy/$script" --help)" || fail "$script does not explain itself"
    [[ "$said" == *"deploy/$script"* && "$said" != *'set -e'* ]] || fail "$script says: $said"
  done
  # refused <reason> [arguments]
  refused() {
    local reason="$1" said
    shift
    if said="$(install_proxy one 18200 "$@" 2>&1)"; then fail "installed, although: $reason"; fi
    grep -q -- "$reason" <<< "$said" || fail "no good reason, expected \"$reason\": $said"
    [[ ! -e "$work/one/deploy/app.env" && ! -e "$work/one/deploy/.env" ]] || fail "settings were written, although: $reason"
  }
  refused 'without --no-tls and --force-wildcard' --no-tls
  refused 'without --no-tls and --force-wildcard' --force-wildcard
  refused 'needs a full name' --host 192.0.2.7
  # Docker finds AXIOM's own services under such names.
  refused 'needs a full name' --host axiom
  refused 'needs a full name' --host https://axiom.test
  AXIOM_PASSWORD=short refused '12 or more characters'
  echo 'HTTPS_PORT=https' > "$settings"
  refused '"https" is not a port'
  # As people write it, also in an editor that leaves out the end of the last line.
  printf 'HTTP_PORT="%s"\r\nAXIOM_LETSENCRYPT=""\nHTTPS_PORT=%s # not the usual one' $http $https > "$settings"
  python3 -I -c "import socket, time; s = socket.create_server(('127.0.0.1', $https)); time.sleep(300)" &
  listener=$!
  until_true "the port is taken" bash -c ": <> /dev/tcp/127.0.0.1/$https" 2> /dev/null
  refused "Another program uses port $https"
  kill $listener
  wait $listener 2> /dev/null || true
  listener=""
  docker run -d --name "$siphon" -e SIPHON_HOST=siphon.test -p "127.0.0.1:$https:$https" caddy:2-alpine sleep 300 > /dev/null
  refused "SIPHON's proxy uses port $https.*$siphon.*siphon.test"
  refused 'Together with SIPHON'
  docker rm -f "$siphon" > /dev/null
  own_certificate other.test
  refused "not for $host"
  own_certificate "$host"
  openssl genpkey -algorithm RSA -out "$dir/certs/axiom.key" 2> /dev/null
  refused 'does not belong to'
  mv "$dir/certs/axiom.key" "$work/away/"
  refused 'axiom.key is missing'
  mv "$dir/certs/axiom.pem" "$work/away/"

  step "Install with the proxy: without a certificate it gets an example"
  install_proxy one 18200 | tee "$work/said"
  grep -qE "^  [0-9.]+ $host\$" "$work/said" || fail "it does not say how computers find $host"
  grep -q 'copy of deploy/proxy/certs' "$work/said" || fail "it does not say that no backup has the key of the proxy"
  for line in "ALLOWED_HOSTS=$host" SECURE_SSL_REDIRECT=true USE_X_FORWARDED_FOR=true; do
    grep -qx "$line" "$work/one/deploy/app.env" || fail "not in app.env: $line"
  done
  cp "$dir/authority/authority.pem" "$work/authority.pem"
  openssl verify -x509_strict -purpose sslserver -verify_hostname "$host" -CAfile "$work/authority.pem" \
    "$dir/certs/axiom.pem" || fail "not every program accepts the certificate"
  if through "$base/" > /dev/null 2>&1; then fail "the certificate is trusted without the authority"; fi
  request $base GET / | grep -q '<div id="app">' || fail "the web app is missing"
  to="$(through -o /dev/null -w '%{http_code} %{redirect_url}' "http://$host:$http/login?next=%2Fa")"
  [[ "$to" == "308 $base/login?next=%2Fa" ]] || fail "HTTP leads to: $to"
  sign_in $base
  project="$(project $base)"

  step "Under the address of this machine and under other names it says only that they are not allowed"
  # Browsers warn before they show the page: nobody has a certificate for such an address.
  elsewhere() { curl -sSk -w '\n%{http_code}' --resolve "other.test:$https:127.0.0.1" --resolve "other.test:$http:127.0.0.1" "$@"; }
  # tells <text>: whether it has the name that is allowed.
  tells() { grep -qiE "$host|axiom" <<< "$1"; }
  for from in "https://127.0.0.1:$https" "http://127.0.0.1:$http" "https://other.test:$https" "http://other.test:$http"; do
    said="$(elsewhere -i "$from/login?next=%2Fa")" || fail "no answer under $from"
    [[ "${said##*$'\n'}" == 421 ]] || fail "$from answers ${said##*$'\n'}"
    if tells "$said"; then fail "$from tells the name that is allowed: $said"; fi
    grep -q 'Address not allowed' <<< "$said" && grep -q 'app.env' <<< "$said" || fail "$from does not say what to do: $said"
    from="${from#*://}"
    grep -q "<b>${from%:*}</b>" <<< "$said" || fail "it does not say what is wrong: $said"
  done
  for from in -noservername "-servername other.test"; do
    said="$(openssl s_client -connect "127.0.0.1:$https" $from -showcerts < /dev/null 2> /dev/null)"
    said="$(openssl x509 -noout -text <<< "$said" 2> /dev/null)" || fail "no certificate with $from"
    if tells "$said"; then fail "the certificate with $from tells the name that is allowed"; fi
  done
  # Nothing of it reaches AXIOM, whatever it is, and nothing that a client writes is part of the page.
  said="$(elsewhere -X POST -d '{}' "https://127.0.0.1:$https/api/v1/auth/login")"
  [[ "${said##*$'\n'}" == 421 ]] || fail "a request under another address gets further: $said"
  said="$(elsewhere -H 'Host: <i>x' "http://127.0.0.1:$http/")"
  if grep -q '<i>' <<< "$said"; then fail "a client can put HTML into the page: $said"; fi
  said="$(elsewhere -H 'Host: [::1]' "http://127.0.0.1:$http/")"
  grep -q '<b>::1</b>\|<b>\[::1\]</b>' <<< "$said" || fail "no page under an IPv6 address: $said"

  step "Keys are for their owner only, and no file is written twice"
  for file in certs/axiom.key authority/authority.key; do
    [[ "$(stat -c %a "$dir/$file")" == 600 ]] || fail "$file can be read by others"
  done
  for file in .env certs/axiom.key certs/axiom.pem authority/authority.key; do
    in_git check-ignore -q "deploy/proxy/$file" || fail "$file could be committed"
    grep -qxE "deploy/proxy/(\.env|certs|authority)" <(grep -F "deploy/proxy/${file%%/*}" .dockerignore) \
      || fail "$file is sent to Docker with the source"
  done
  if in_proxy exec -T caddy sh -c 'touch /certs/axiom.pem' 2> /dev/null; then fail "the proxy can change certificates"; fi
  if in_proxy exec -T caddy sh -c 'cat /certs/*uthority* /certs/*/*uthority*' 2> /dev/null; then fail "the proxy sees the authority"; fi
  sums="$(cd "$dir" && sha256sum certs/* authority/*)"
  "$dir/example-certs.sh" > /dev/null
  [[ "$(cd "$dir" && sha256sum certs/* authority/*)" == "$sums" ]] || fail "a file was written again"

  step "AXIOM starts anew behind the proxy, as after an update"
  axiom_address() { docker inspect -f "{{(index .NetworkSettings.Networks \"$name-one_default\").IPAddress}}" "$(compose one ps -q axiom)"; }
  before="$(axiom_address)"
  compose one rm -sf axiom > /dev/null 2>&1
  # Something else gets the address that it had.
  docker run -d --name "$other" --network "$name-one_default" redis:7-alpine sleep infinity > /dev/null
  # From here on it would sign in whoever a proxy names (this proxy names nobody), and has a model for
  # the assistant.
  echo REMOTE_USER_AUTH_ENABLED=true >> "$work/one/deploy/app.env"
  echo "AI_AGENT_MODELS=[{\"id\":\"mock\",\"model\":\"mock-1\",\"base_url\":\"http://$model:8099/v1\"}]" >> "$work/one/deploy/app.env"
  docker run -d --name "$model" --network "$name-one_default" -v "$PWD/scripts/mock-llm.py:/mock-llm.py:ro" \
    python:3-alpine python /mock-llm.py --host 0.0.0.0 > /dev/null
  compose one up -d --wait > /dev/null 2>&1
  [[ "$(axiom_address)" != "$before" ]] || fail "it has its old address, so this proves nothing"
  until_true "the proxy finds it" answers_through

  said="$(through --cacert "$work/authority.pem" -H 'Content-Type: application/json' --data '{}' \
    -H "Remote-User: $AXIOM_ADMIN" "$base/api/v1/auth/login/remoteuser/")"
  grep -q 'did not identify a user' <<< "$said" || fail "people can say themselves who they are: $said"

  step "A plugin in the folder plugins runs as soon as app.env names it"
  local id=6f1f3c52-3a0e-4e57-9d1c-0c6a5e1b7f20 plugin="$work/one/plugins/install_test" key pin
  key="$(printf 'k%.0s' $(seq 40))"
  pin="$(openssl x509 -in "$dir/certs/axiom.pem" -noout -pubkey | openssl pkey -pubin -outform der | openssl dgst -sha256 -binary | base64)"
  mkdir "$plugin"
  # It asks AXIOM itself, by way of the proxy, whose certificate nobody vouches for.
  printf '%s\n' "id = \"$id\"" 'name = "install_test"' 'version = "1.0.0"' '[backend]' 'kind = "sidecar"' \
    "url = \"$base/api/public/utils\"" "secret = \"$key\"" > "$plugin/plugin.toml"
  in_git check-ignore -q plugins/install_test/plugin.toml || fail "plugins of this machine could be committed"
  if in_git check-ignore -q plugins/demoplugin/plugin.toml; then fail "the plugin of the repository is left out"; fi
  grep -qx '# ENABLED_PLUGINS=scanimport,mdexport' "$work/one/deploy/app.env" || fail "app.env does not say how to switch plugins on"
  echo ENABLED_PLUGINS=scanimport,mdexport,install_test,not_there >> "$work/one/deploy/app.env"
  compose one up -d --wait > /dev/null 2>&1
  for service in axiom axiom-worker; do
    said="$(compose one exec -T $service axiom plugin list < /dev/null 2>&1)"
    grep -qE '^scanimport +builtin +yes' <<< "$said" || fail "$service lost a plugin that it brings: $said"
    grep -qE '^install_test +sidecar +yes' <<< "$said" || fail "$service does not run the plugin: $said"
    grep -q 'ENABLED_PLUGINS names "not_there"' <<< "$said" || fail "$service does not say that a plugin is missing: $said"
    # The image has a copy of the ones in the repository. That is nothing to report.
    [[ "$(grep -c '^demoplugin ' <<< "$said")" == 1 ]] || fail "$service does not show every plugin once: $said"
    if grep -q 'defined twice' <<< "$said"; then fail "$service takes the copy for another plugin: $said"; fi
  done
  compose one logs axiom 2>&1 | grep -q 'ENABLED_PLUGINS names "not_there"' || fail "the log does not say that a plugin is missing"
  [[ "$(compose one exec -T axiom axiom plugin secret install_test < /dev/null 2> /dev/null)" == "$key" ]] || fail "it does not use the key of the plugin"
  # asks_plugin <status> [pin]: with this pin in plugin.toml.
  asks_plugin() {
    sed -i '/^pin = /d' "$plugin/plugin.toml"
    [[ -z "${2:-}" ]] || echo "pin = \"sha256//$2\"" >> "$plugin/plugin.toml"
    compose one restart axiom > /dev/null 2>&1
    until_true "the proxy finds it" answers_through
    said="$(through --cacert "$work/authority.pem" -b "$work/cookies-$https" -o "$work/answer" -w '%{http_code}' \
      "$base/api/plugins/$id/api/healthcheck/")"
    [[ "$said" == "$1" ]] || fail "the plugin answers $said instead of $1 with the pin \"${2:-}\": $(head -c 500 "$work/answer")"
  }
  asks_plugin 502
  asks_plugin 200 "$pin"
  asks_plugin 502 "$(head -c 32 /dev/zero | base64)"

  step "People write together: WebSockets"
  python3 -I - "$work/authority.pem" "$work/cookies-$https" "$host" "$https" << 'END' || fail "no WebSocket through the proxy"
import base64, json, os, socket, ssl, struct, sys
authority, jar, host, port = sys.argv[1:]
cookies = []
for line in open(jar):
    parts = line.rstrip("\n").removeprefix("#HttpOnly_").split("\t")
    if len(parts) == 7:
        cookies.append(f"{parts[5]}={parts[6]}")
def connect(origin):
    plain = socket.create_connection(("127.0.0.1", int(port)), timeout=10)
    s = ssl.create_default_context(cafile=authority).wrap_socket(plain, server_hostname=host)
    key = base64.b64encode(os.urandom(16)).decode()
    s.sendall((f"GET /api/ws/pentestusers/self/notes/ HTTP/1.1\r\nHost: {host}:{port}\r\nOrigin: {origin}\r\n"
               f"Cookie: {'; '.join(cookies)}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n"
               f"Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n\r\n").encode())
    f = s.makefile("rb")
    status = f.readline().decode().split()[1]
    while f.readline() not in (b"\r\n", b""):
        pass
    return s, f, status
def message(f):
    while True:
        first, second = f.read(2)
        size = second & 127
        if size >= 126:
            size = int.from_bytes(f.read(2 if size == 126 else 8), "big")
        data = f.read(size)
        if first & 15 == 1:
            return json.loads(data)
s, f, status = connect(f"https://{host}:{port}")
assert status == "101", status
print("  AXIOM says first:", message(f)["type"])
mask, text = os.urandom(4), b"not JSON"
s.sendall(struct.pack("!BB", 0x81, 0x80 | len(text)) + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(text)))
while (said := message(f)).get("message") != "Invalid JSON.":
    pass
# Another website cannot open one with somebody's cookies.
assert connect("https://other.test")[2] == "403"
END

  step "The assistant answers live"
  chat="$(post $base /api/v1/utils/chat/ "{\"agent\": \"project_ask\", \"model\": \"mock\", \"project\": \"$project\", \"messages\": [\"Be slow\"]}" | field thread_id)"
  # The model waits for 20 seconds. What there is so far has to arrive before that.
  said="$(through --cacert "$work/authority.pem" -b "$work/cookies-$https" -N --max-time 6 "$base/api/v1/utils/chat/$chat/stream/" 2> /dev/null || true)"
  grep -q '^data:' <<< "$said" || fail "the proxy holds back what the assistant writes: $said"
  # Only a chat that is still going can be ended, so this fails if the answer was finished already.
  post $base "/api/v1/utils/chat/$chat/cancel/" '{}' > /dev/null

  step "Uploads of up to 200 MB"
  # scan <bytes>: a result of Nmap of this size.
  scan() {
    local start='<?xml version="1.0"?><nmaprun scanner="nmap" version="7.95"><host><status state="up"/><address addr="192.0.2.1" addrtype="ipv4"/><ports><port protocol="tcp" portid="22"><state state="open"/><service name="ssh"/></port></ports></host><!--' end='--></nmaprun>'
    { printf '%s' "$start"; head -c "$(($1 - ${#start} - ${#end}))" /dev/zero | tr '\0' x; printf '%s' "$end"; } > "$work/scan.xml"
  }
  # upload [curl arguments]
  upload() {
    through --cacert "$work/authority.pem" -b "$work/cookies-$https" -H "X-CSRFToken: $(awk '$6 == "csrftoken" {print $7}' "$work/cookies-$https")" \
      -F "file=@$work/scan.xml" -w '%{http_code}' -o "$work/answer" "$base/api/plugins/5ab78421-488a-421b-90d1-9d7c67eac7a6/api/projects/$project/preview"
  }
  scan 200000000
  said="$(upload)"
  [[ "$said" == 200 ]] || fail "200 MB do not arrive: $said $(head -c 500 "$work/answer")"
  grep -q '192.0.2.1' "$work/answer" || fail "the scan was not read: $(head -c 500 "$work/answer")"
  scan 220000000
  said="$(upload || true)"
  [[ "$said" == 413 ]] || fail "there is no limit for uploads: $said"

  step "AXIOM sees the address of each person, and nobody can make one up"
  wrong='{"username": "nobody-here", "password": "wrong"}'
  # guess <number>: one of many guesses, each time from another invented address.
  guess() {
    through --cacert "$work/authority.pem" -o /dev/null -w '%{http_code}' -H "X-Forwarded-For: 192.0.2.$1" \
      -H 'Content-Type: application/json' --data "$wrong" "$base/api/v1/auth/login/"
  }
  for number in $(seq 10); do
    said="$(guess "$number")"
    [[ "$said" == 400 ]] || fail "guess $number is answered with $said"
  done
  [[ "$(guess 11)" == 429 ]] || fail "invented addresses avoid the limit for guesses"
  # Somebody elsewhere is not held up by that.
  said="$(compose one exec -T axiom curl -sk -o /dev/null -w '%{http_code}' -H 'Content-Type: application/json' \
    --data "$wrong" "$base/api/v1/auth/login/" < /dev/null)"
  [[ "$said" == 400 ]] || fail "all people have the same address for AXIOM: $said"

  step "A renewed certificate, then an own one"
  mv "$dir/certs/axiom.pem" "$work/away/renewed.pem"
  "$dir/example-certs.sh"
  if cmp -s "$dir/certs/axiom.pem" "$work/away/renewed.pem"; then fail "it is the old certificate"; fi
  begin_anew
  request $base GET / > /dev/null
  own_certificate "$host"
  # As the guide says: looked at before they are put in place.
  said="$(cd "$dir" && ./check-certs.sh certs/axiom.pem certs/axiom.key)" || fail "a good certificate is refused: $said"
  grep -q "is for $host" <<< "$said" || fail "the check does not say what it is for: $said"
  "$dir/example-certs.sh" | grep -q 'certs/axiom.pem is there and stays' || fail "it does not say what it leaves"
  begin_anew
  # Only the root is known here, so the proxy has to send the chain.
  cp "$own/root.pem" "$work/authority.pem"
  request $base GET / > /dev/null

  step "Without its certificate the proxy says what is missing"
  mv "$dir/certs/axiom.pem" "$work/away/own.pem"
  before="$(date +%s)"
  in_proxy restart > /dev/null 2>&1
  names_the_file() { in_proxy logs --since "$before" caddy 2>&1 | grep -q 'axiom.pem: no such file'; }
  until_true "the proxy names the file" names_the_file
  if answers_through; then fail "it answers without a certificate"; fi

  step "With a certificate for another name it asks nobody for a better one, and the check says what is wrong"
  "$dir/check-certs.sh" > /dev/null 2>&1 && fail "the check misses that there is no certificate"
  mv "$dir/certs/axiom.key" "$work/away/own.key"
  own_certificate other.test
  before="$(date +%s)"
  in_proxy restart > /dev/null 2>&1
  tried() { in_proxy logs --since "$before" caddy 2>&1 | grep -q 'https://127.0.0.1:1/'; }
  until_true "it looks for another certificate where nobody is" tried
  if in_proxy logs --since "$before" caddy 2>&1 | grep -qiE 'letsencrypt|zerossl'; then fail "it asks an authority on the internet"; fi
  if answers_through; then fail "browsers do not notice"; fi
  for check in check-certs example-certs; do
    if said="$("$dir/$check.sh" 2>&1)"; then fail "$check.sh finds nothing wrong"; fi
    grep -q "axiom.pem is not for $host" <<< "$said" || fail "$check.sh says: $said"
  done
  mv "$work/away/own.key" "$dir/certs/axiom.key"
  mv "$work/away/own.pem" "$dir/certs/axiom.pem"
  begin_anew
  request $base GET / > /dev/null
  "$dir/check-certs.sh" || fail "the check refuses the certificate in use"

  step "Let's Encrypt only with an email address, and nobody else then"
  read_by_caddy() { in_proxy run --rm --no-deps -T caddy caddy adapt --config /etc/caddy/Caddyfile 2> /dev/null; }
  said="$(read_by_caddy)"
  if grep -qiE 'letsencrypt|zerossl|email' <<< "$said"; then fail "it would ask Let's Encrypt without being told to"; fi
  # Some certificates name a server that knows whether they were withdrawn. Caddy would ask it.
  grep -q '"disable_ocsp_stapling":true' <<< "$said" || fail "it asks the authority of a certificate about it"
  said="$(AXIOM_LETSENCRYPT=anna@example.com read_by_caddy)"
  grep -q '"email":"anna@example.com"' <<< "$said" || fail "the email address is missing: $said"
  [[ "$(grep -oE 'https://[^"]+' <<< "$said" | grep -v "^https://$host" | sort -u)" == https://acme-v02.api.letsencrypt.org/directory ]] \
    || fail "it would ask somebody else: $said"
  if grep -q '/certs/' <<< "$said"; then fail "it needs the files, too: $said"; fi

  step "On another server with the files of this one, after an installation that was interrupted"
  in_proxy down
  docker rm -f "$other" "$model" > /dev/null
  compose one stop
  copy_of_repository two
  cp -a "$dir/.env" "$dir/certs" "$dir/authority" "$work/two/deploy/proxy/"
  # AXIOM itself refuses this password, because it is like the user name.
  if AXIOM_PASSWORD="$AXIOM_ADMIN-12" install_proxy two 18201; then fail "installed with a password like the user name"; fi
  if said="$(install_proxy two 18201 2>&1)"; then fail "installed over an installation"; fi
  # What it says is what helps.
  compose two up -d --wait
  compose two exec -T -e AXIOM_PASSWORD axiom axiom user create --username "$AXIOM_ADMIN" --superuser < /dev/null
  compose two exec -T axiom axiom seed --as "$AXIOM_ADMIN" < /dev/null
  said="$(sed -n 's/^ *\(cd deploy\/proxy && .*\)$/\1/p' <<< "$said")"
  [[ -n "$said" ]] || fail "it does not say how to start the proxy"
  (cd "$work/two" && bash -c "$said")
  rm "$work/cookies-$https"
  sign_in $base
  project $base > /dev/null
  cmp "$dir/certs/axiom.key" "$work/two/deploy/proxy/certs/axiom.key"
  (cd "$work/two/deploy/proxy" && docker compose down)
  compose two down --volumes
  compose one down --volumes
}

cp /dev/null "$work/authority.pem"
[[ "${1:-}" == proxy || "${1:-}" == update ]] || { checks_part; scripts_part; }
[[ "${1:-}" != checks ]] || exit 0
[[ "${1:-}" == update ]] || proxy_part
[[ "${1:-}" != proxy ]] || exit 0

# ---- Without the proxy ----

base=http://localhost:18202
step "Install without the proxy: the installer asks for the first user"
copy_of_repository three
admin="$AXIOM_ADMIN" password="$AXIOM_PASSWORD"
unset AXIOM_ADMIN AXIOM_PASSWORD
# The two passwords differ at first, so it asks again.
printf '%s\n' "$admin" "$password" "another-$password" "$password" "$password" \
  | install three 18202 --host localhost --no-tls | tee "$work/said"
export AXIOM_ADMIN="$admin" AXIOM_PASSWORD="$password"
grep -q 'AXIOM is running on 127.0.0.1:18202' "$work/said" || fail "it does not say where AXIOM runs"
for line in ALLOWED_HOSTS=localhost SECURE_SSL_REDIRECT=false USE_X_FORWARDED_FOR=false; do
  grep -qx "$line" "$work/three/deploy/app.env" || fail "not in app.env: $line"
done
[[ ! -e "$work/three/deploy/proxy/.env" && ! -e "$work/three/deploy/proxy/authority" ]] || fail "it set up the proxy, too"
[[ -z "$(docker ps -aq --filter "label=com.docker.compose.project=$name-three-proxy")" ]] || fail "the proxy runs, too"
sign_in $base
project="$(project $base)"

step "Secrets are only readable by the owner, and a second installation is refused"
for file in .env app.env; do
  [[ "$(stat -c %a "$work/three/deploy/$file")" == 600 ]] || fail "$file can be read by others"
done
if said="$(install three 18202 --host localhost < /dev/null 2>&1)"; then fail "installed over an installation"; fi
grep -q 'AXIOM is installed' <<< "$said" || fail "no good reason: $said"
if grep -q 'deploy/proxy' <<< "$said"; then fail "it names a proxy that is not there"; fi

step "Update"
"$work/three/deploy/update.sh"
[[ -s "$(ls "$work"/three/deploy/backups/*.axiombak)" ]] || fail "the update made no backup"
request $base GET "/api/v1/pentestprojects/$project/" | grep -q '"Install test"' || fail "the project is lost"

step "Reports are made in containers without extra rights"
for service in axiom axiom-worker axiom-pdf; do
  [[ "$(compose three exec -T $service sh -c 'sed -n "s/^CapBnd:\t//p; s/^NoNewPrivs:\t//p" /proc/self/status' < /dev/null | tr '\n' ' ')" == "0000000000000000 1 " ]] \
    || fail "$service has more rights than it needs"
done
# The answer is a file, which the shell cannot hold.
post $base "/api/v1/pentestprojects/$project/generate/" '{}' > "$work/report.pdf"
[[ "$(head -c 5 "$work/report.pdf")" == %PDF- ]] || fail "no PDF: $(head -c 500 "$work/report.pdf")"

step "An update that fails says how to go back, and that works"
settings="$work/three/deploy/app.env"
# A password with special characters, as the file says to write it.
echo "EMAIL_HOST_PASSWORD='pa\$word #1'" >> "$settings"
cp -p "$settings" "$work/good.env"
# With this AXIOM ends as soon as it starts.
sed -i 's|^DATABASE_URL=.*|DATABASE_URL=postgres://axiom:wrong@db:5432/axiom|' "$settings"
# Also when an administrator lets nobody else read their files.
if (umask 077 && "$work/three/deploy/update.sh") > "$work/said" 2>&1; then cat "$work/said"; fail "the update did not notice that AXIOM does not start"; fi
cp -p "$work/good.env" "$settings"
compose three up -d --wait
[[ "$(compose three exec -T axiom printenv EMAIL_HOST_PASSWORD < /dev/null)" == 'pa$word #1' ]] || fail "AXIOM got another password"
post $base "/api/v1/pentestprojects/$project/notes/" '{"title": "After the backup"}' > /dev/null
# Here is no git that could bring the version before.
sed -n '/this goes back to/,$p' "$work/said" | sed -n 's/^  //p' | sed 's/^git checkout .* && //' > "$work/way-back"
grep -q 'axiom restore' "$work/way-back" || { cat "$work/said"; fail "it does not say how to go back"; }
cat "$work/way-back"
(cd "$work/three" && bash -e "$work/way-back" < /dev/null)
until_true "AXIOM answers again" curl -fsS -o /dev/null $base/api/public/utils/healthcheck/
rm "$work/cookies-18202"
sign_in $base
request $base GET "/api/v1/pentestprojects/$project/" | grep -q '"Install test"' || fail "the project is not in the backup"
if request $base GET "/api/v1/pentestprojects/$project/notes/" | grep -q 'After the backup'; then fail "it is not the state of the backup"; fi

step "It asks GitHub for the newest version"
asked() { compose three logs axiom-worker 2>&1 | grep -qE 'periodic task check_updates: .*(is the newest version|is out)'; }
until_true "an answer about the newest version" asked

step "Add the proxy to it, as the guide says"
export COMPOSE_PROJECT_NAME="$name-three"
proxy="$work/three/deploy/proxy"
sed -e 's/^AXIOM_HOST=.*/AXIOM_HOST=axiom.test/' -e "s/^AXIOM_NETWORK=.*/AXIOM_NETWORK=$name-three_default/" \
  -e "s/^COMPOSE_PROJECT_NAME=.*/COMPOSE_PROJECT_NAME=$name-three-proxy/" "$proxy/.env.example" > "$proxy/.env"
printf 'HTTPS_PORT=18245\nHTTP_PORT=18246\n' >> "$proxy/.env"
"$proxy/example-certs.sh"
sed -i -e 's/^ALLOWED_HOSTS=.*/ALLOWED_HOSTS=axiom.test/' -e 's/^SECURE_SSL_REDIRECT=.*/SECURE_SSL_REDIRECT=true/' \
  -e 's/^USE_X_FORWARDED_FOR=.*/USE_X_FORWARDED_FOR=true/' "$work/three/deploy/app.env"
compose three up -d --wait
(unset COMPOSE_PROJECT_NAME && cd "$proxy" && docker compose up -d --wait)
cp "$proxy/authority/authority.pem" "$work/authority.pem"
base=https://axiom.test:18245
sign_in $base

step "An update starts the proxy anew, too"
elsewhere() { curl -sSk "https://127.0.0.1:18245/"; }
# As git does it: a new file in the place of the old one, which the container still has.
sed -i 's/<h1>Address not allowed/<h1>Changed by the update/' "$proxy/other-address.html"
if elsewhere | grep -q 'Changed by the update'; then fail "it is there already, so this proves nothing"; fi
"$work/three/deploy/update.sh"
elsewhere | grep -q 'Changed by the update' || fail "the proxy runs with its old files"
request $base GET / > /dev/null
request $base GET "/api/v1/pentestprojects/$project/" | grep -q '"Install test"' || fail "the project is not there through the proxy"
grep -q '^#HttpOnly_axiom.test.*TRUE' <(awk '$4 == "TRUE"' "$work/cookies-18245") || fail "the session would also be sent without HTTPS"
