#!/usr/bin/env bash
# Exercise the packaged hooks without touching fnOS or a real service.
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
if [[ $# == 0 ]]; then
    cp -a "${BASH_SOURCE[0]%/*}/../../../products/jbots/fnos/"{cmd,wizard,manifest} "$work/"
else
    tar xf "$1" -C "$work" cmd wizard/uninstall manifest
fi
cd "$work"
umask 077
mkdir -p var/state app
printf 'keep\n' > var/state/marker
printf '35731\n35730\n' > var/state/fnos-settings
printf 'fake-admin\n' > var/state/admin.json
printf 'fake-key\n' > var/state/issuer.key
export TRIM_PKGVAR=$PWD/var TRIM_APPDEST=$PWD/app TRIM_APPNAME=jbots-relay TRIM_UID=$EUID
unset TRIM_TEMP_LOGFILE wizard_jbots_purge
option=$(jq -er '.[] | .items[] | select(.type == "checkbox" and .field == "wizard_jbots_purge" and .initValue == "") | .options[0].value' wizard/uninstall)
[[ $option == purge ]]
TRIM_APP_STATUS=UPGRADE cmd/upgrade_init
TRIM_APP_STATUS=UPGRADE wizard_jbots_purge=$option cmd/uninstall_init
TRIM_APP_STATUS=UPGRADE cmd/upgrade_callback
store=var/state/.jbots-upgrades
snapshot=$store/$(cat "$store/latest")
[[ $(stat -c '%a' "$snapshot") == 700 && ! -e $snapshot/state/.jbots-upgrades ]]
cmp var/state/issuer.key "$snapshot/state/issuer.key"
printf 'migrated\n' > var/state/marker
cmd/main recover-copy > /dev/null
grep -qx keep "$store"/recovery.*/state/marker
grep -qx migrated var/state/marker
printf 'corrupt\n' > "$snapshot/state/marker"
if cmd/main recover-copy 2>error; then exit 1; fi
grep -qx migrated var/state/marker
printf 'keep\n' > var/state/marker
TRIM_APP_STATUS=UPGRADE cmd/upgrade_init
[[ ! -e $store/$(cat "$store/latest")/state/.jbots-upgrades ]]
TRIM_APP_STATUS=UNINSTALL cmd/uninstall_init
TRIM_APP_STATUS=UNINSTALL wizard_jbots_purge='[]' cmd/uninstall_init
# A checked box must reach the ownership/path checks and fail outside fnOS.
for value in "$option" '["purge"]' unknown; do
    if TRIM_APP_STATUS=UNINSTALL wizard_jbots_purge=$value cmd/uninstall_init 2>error; then exit 1; fi
    grep -q '数据' error
done
grep -qx keep var/state/marker
