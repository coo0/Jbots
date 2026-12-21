#!/usr/bin/env bash
# Exercise both installed payloads without touching the real desktop or user data.
set -euo pipefail
if [[ $# != 2 ]]; then echo 'Usage: test-linux-instance.sh IMAGE DEB' >&2; exit 2; fi
image=$(realpath "$1")
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
dpkg-deb -x "$2" "$work/deb"
runner="$work/deb/opt/jbots/openbitfun-nsh"
cd "$work"
mkdir -m700 home config data cache state run
export HOME="$work/home" XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data"
export XDG_CACHE_HOME="$work/cache" XDG_STATE_HOME="$work/state" XDG_RUNTIME_DIR="$work/run"
unset OPENBITFUN_HOME OPENBITFUN_USER_ROOT OPENBITFUN_E2E_HOME OPENBITFUN_E2E_USER_ROOT
unset OPENBITFUN_BACKEND_LIB OPENBITFUN_E2E_STORAGE_GUARD NSH_APP_DIR
mkdir -p home/.openbitfun config/openbitfun data/OpenBitFun/ssh
printf 'upstream fixture\n' > data/OpenBitFun/ssh/sentinel
printf '{}\n' > config/openbitfun/app.json
printf 'upstream fixture\n' > home/.openbitfun/sentinel
snapshot() { find home/.openbitfun config/openbitfun data/OpenBitFun -type f -exec sha256sum {} + | sort; }
snapshot > before
xvfb-run -a dbus-run-session -- bash -seu -- "$image" "$runner" <<'TEST'
owner() {
  gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
    --method org.freedesktop.DBus.GetConnectionUnixProcessID com.jbots.desktop
}
for first in "$1" "$2"; do
  "$first" >primary.log 2>&1 & pid=$!
  trap 'kill -TERM "$pid" 2>/dev/null || true' EXIT
  for _ in {1..100}; do
    kill -0 "$pid" || { tail primary.log; exit 1; }
    if [[ $(owner 2>/dev/null) == "(uint32 $pid,)" && -s config/jbots/config/app.json && -s home/.jbots/device_identity.json ]] &&
      grep -rqi 'backend ready' config/jbots/logs 2>/dev/null; then break; fi
    sleep .2
  done
  test "$(owner)" = "(uint32 $pid,)"
  grep -rqi 'backend ready' config/jbots/logs
  test -f config/jbots/config/app.json
  test -s home/.jbots/device_identity.json
  if [[ -f first-device ]]; then
    cmp first-device home/.jbots/device_identity.json
  else
    cp home/.jbots/device_identity.json first-device
  fi
  for next in "$1" "$2"; do
    timeout 15 "$next" >secondary.log 2>&1 || { tail secondary.log; exit 1; }
    if grep -q 'Desktop Starting' secondary.log; then echo 'Duplicate backend started' >&2; exit 1; fi
    test "$(owner)" = "(uint32 $pid,)"
  done
  echo "Primary $pid retained after AppImage and DEB launches"
  kill -TERM "$pid"
  wait "$pid" || true
  trap - EXIT
  mv config/jbots/logs "logs-$pid"
done
TEST
snapshot > after
diff -u before after
