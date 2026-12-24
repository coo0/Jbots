#!/usr/bin/env bash
# Exercise trusted release payloads with synthetic user data and a private desktop session.
set -euo pipefail
if (( $# < 1 || $# > 2 )); then echo 'Usage: test-linux-instance.sh IMAGE [DEB]' >&2; exit 2; fi
image=$(realpath "$1")
if [[ $# == 2 ]]; then deb=$(realpath "$2"); fi
work=$(mktemp -d /tmp/jbots-instance.XXXXXXXX)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
mkdir -m700 home config data cache state run tmp

# Do not inherit session addresses, product path overrides, proxy or credential settings.
# Use a synthetic local catalog instead of the unrelated public models.dev refresh.
clean=(env -i PATH=/usr/bin:/bin LC_ALL=C HOME="$work/home" TMPDIR="$work/tmp"
  XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data" XDG_CACHE_HOME="$work/cache"
  XDG_STATE_HOME="$work/state" XDG_RUNTIME_DIR="$work/run"
  OPENBITFUN_MODELS_DEV_PATH="$work/models-dev.json" JBOTS_APPIMAGE_PORTABLE=1
  OPENBITFUN_MESH=off OPENBITFUN_OBP_LISTENER=off)
runners=("$image")
if [[ $# == 2 ]]; then
  "${clean[@]}" dpkg-deb -x "$deb" "$work/deb"
  runners+=("$work/deb/opt/jbots/openbitfun-nsh")
fi
printf '%s\n' '{"openai":{"id":"openai","name":"OpenAI","models":{"gpt-test":{"id":"gpt-test","name":"GPT Test"}}}}' > models-dev.json

"${clean[@]}" xvfb-run -a dbus-run-session -- bash -seu -o pipefail -- "${runners[@]}" <<'TEST'
marker=jbots-test-upstream-only
upstream=(home/.openbitfun config/openbitfun data/OpenBitFun)
session="home/.openbitfun/projects/$marker/sessions/$marker"
mkdir -p "$session" config/openbitfun/{config,data/models} data/OpenBitFun/ssh
cat > config/openbitfun/config/app.json <<'JSON'
{"ai":{"models":[{"id":"jbots-test-upstream-only","name":"Upstream fixture model","provider":"openai","model_name":"fixture-model","base_url":"https://fixture.invalid/v1","enabled":false}]}}
JSON
printf '%s\n' "$marker" > config/openbitfun/data/models/sentinel
printf '{"id":"%s","title":"Upstream fixture session"}\n' "$marker" > "$session/metadata.json"
printf '%s\n' '{"device_id":"0123456789abcdef0123456789abcdef","device_name":"jbots-test-upstream-only","mac_address":"02:00:00:00:00:01"}' > home/.openbitfun/device_identity.json
printf '# %s\n' "$marker" > data/OpenBitFun/ssh/known_hosts

snapshot() {
  find "${upstream[@]}" -printf '%y %m %p %l\n' | sort
  find "${upstream[@]}" -type f -exec sha256sum {} + | sort
}
snapshot > before

check_isolation() {
  snapshot > after
  diff -u before after || return 1
  # An unchanged source does not rule out copying its contents into JBots state.
  local dir result
  for dir in home/.jbots config/jbots data/jbots cache/jbots state/jbots; do
    [[ -d $dir ]] || continue
    if grep -rlaF -- "$marker" "$dir"; then
      echo 'Upstream fixture marker found in JBots state' >&2
      return 1
    else
      result=$?
      [[ $result == 1 ]] || return "$result"
    fi
  done
}
owner() {
  gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
    --method org.freedesktop.DBus.GetConnectionUnixProcessID com.jbots.desktop
}
ready() {
  [[ $(owner 2>/dev/null) == "(uint32 $pid,)" && -s config/jbots/config/app.json && -s home/.jbots/device_identity.json ]] &&
    grep -rqi 'backend ready' config/jbots/logs 2>/dev/null
}

for first in "$@"; do
  "$first" >primary.log 2>&1 & pid=$!
  trap 'kill -TERM "$pid" 2>/dev/null || true' EXIT
  for _ in {1..100}; do
    kill -0 "$pid" || { tail primary.log; exit 1; }
    if ready; then break; fi
    sleep .2
  done
  ready || { echo "JBots did not become ready: $first" >&2; tail primary.log >&2; exit 1; }
  # Positive branch markers verify the explicit switches, not product defaults or network traffic.
  for message in 'OBP listener disabled by OPENBITFUN_OBP_LISTENER' 'Device network disabled by OPENBITFUN_MESH'; do
    grep -rqF -- "$message" config/jbots/logs || { echo "Missing startup marker: $message" >&2; exit 1; }
  done
  if [[ -f first-device ]]; then
    cmp first-device home/.jbots/device_identity.json
  else
    cp home/.jbots/device_identity.json first-device
  fi
  for next in "$@"; do
    timeout 15 "$next" >secondary.log 2>&1 || { tail secondary.log; exit 1; }
    if grep -q 'Desktop Starting' secondary.log; then echo 'Duplicate backend started' >&2; exit 1; fi
    test "$(owner)" = "(uint32 $pid,)"
  done
  kill -TERM "$pid"
  wait "$pid" || true
  trap - EXIT
  check_isolation
  mv config/jbots/logs "logs-$pid"
  echo "Primary $pid retained after repeated launches; upstream fixtures unchanged"
done
echo 'Verified explicit startup disable switches only; no network traffic was measured.'
TEST
