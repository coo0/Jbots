#!/usr/bin/env bash
# Exercise the packaged hooks without touching fnOS or a real service.
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
tar xf "$1" -C "$work" cmd wizard/uninstall manifest
cd "$work"
mkdir -p var/state app
printf 'keep\n' > var/state/marker
export TRIM_PKGVAR=$PWD/var TRIM_APPDEST=$PWD/app TRIM_APPNAME=jbots-relay TRIM_UID=$EUID
unset TRIM_TEMP_LOGFILE wizard_jbots_purge
option=$(jq -er '.[] | .items[] | select(.type == "checkbox" and .field == "wizard_jbots_purge" and .initValue == "") | .options[0].value' wizard/uninstall)
[[ $option == purge ]]
TRIM_APP_STATUS=UPGRADE cmd/upgrade_init
TRIM_APP_STATUS=UPGRADE wizard_jbots_purge=$option cmd/uninstall_init
TRIM_APP_STATUS=UPGRADE cmd/upgrade_callback
TRIM_APP_STATUS=UNINSTALL cmd/uninstall_init
TRIM_APP_STATUS=UNINSTALL wizard_jbots_purge='[]' cmd/uninstall_init
# A checked box must reach the ownership/path checks and fail outside fnOS.
for value in "$option" '["purge"]' unknown; do
    if TRIM_APP_STATUS=UNINSTALL wizard_jbots_purge=$value cmd/uninstall_init 2>error; then exit 1; fi
    grep -q '数据' error
done
grep -qx keep var/state/marker
