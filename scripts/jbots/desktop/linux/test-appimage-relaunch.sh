#!/bin/bash
# Exercises the production desktop-user helper without AppImage, pkexec or /opt writes.
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")/../../../.." && pwd)
helper=$root/src/apps/desktop/src/update_maintenance/jbots_relaunch.sh
tmp=$(mktemp -d)
parent= helper_pid= launched=
cleanup() {
  for pid in "$parent" "$helper_pid" "$launched"; do
    if [[ -n $pid ]]; then kill "$pid" 2>/dev/null || :; fi
  done
  rm -rf -- "$tmp"
}
trap cleanup EXIT

image=$tmp/fake.AppImage
receipt=$tmp/install-result.json
backup=$tmp/previous.fixture
mkdir -- "$backup"
printf 'previous image\n' > "$backup/JBots.AppImage"
export TEST_LAUNCH="$tmp/launched" DBUS_SESSION_BUS_ADDRESS="unix:path=$tmp/no-bus"
cat > "$image" <<'IMAGE'
#!/bin/sh
printf '%s\n' "$$" > "$TEST_LAUNCH"
if [ "$TEST_EARLY_EXIT" = 1 ]; then exit 0; fi
exec /usr/bin/sleep 20
IMAGE
chmod 700 "$image"

success='{"version":"2.0.1","success":true}'
failed='{"version":"2.0.1","success":false,"errorCode":"restoreBackup"}'
timeout='{"version":"2.0.1","success":false,"errorCode":"restartFailed"}'
run_helper() {
  /bin/sh "$helper" "$1" "$image" "$receipt" "$success" "$failed" "$timeout" 'Restore the previous AppImage from backup.'
}

export TEST_EARLY_EXIT=0
/usr/bin/sleep 20 & parent=$!
/bin/sh "$helper" "$parent" "$image" "$receipt" "$success" "$failed" "$timeout" 'Restore the previous AppImage from backup.' & helper_pid=$!
/usr/bin/sleep 2
[[ ! -e $TEST_LAUNCH && ! -e $receipt ]]
kill "$parent"
wait "$parent" 2>/dev/null || :
exited_parent=$parent
parent=
wait "$helper_pid"
helper_pid=
launched=$(<"$TEST_LAUNCH")
[[ $(<"$receipt") == "$success" ]]
kill "$launched"
launched=

# Even a zero exit before the startup observation window is a restart failure.
export TEST_EARLY_EXIT=1
if run_helper "$exited_parent"; then
  echo 'The early-exit fixture was incorrectly reported as a successful restart.' >&2
  exit 1
fi
[[ $(<"$receipt") == "$failed" && $(<"$backup/JBots.AppImage") == 'previous image' ]]
