#!/usr/bin/env bash
# Exercise the packaged hooks without touching fnOS or a real service.
set -euo pipefail
work=$(mktemp -d)
shell_only=0
if [[ ${1:-} == --upgrade-shell ]]; then shell_only=1; shift; fi
fixture_pid=
cleanup() {
    if [[ -n $fixture_pid ]]; then
        kill "$fixture_pid" 2>/dev/null || true
        wait "$fixture_pid" 2>/dev/null || true
    fi
    if [[ -n ${TRIM_APPDEST:-} && $TRIM_APPDEST == "$work/app" ]]; then
        "$work/cmd/main" stop >/dev/null 2>&1 || true
    fi
    rm -rf -- "$work"
}
trap cleanup EXIT
if [[ $# == 0 ]]; then
    cp -a "${BASH_SOURCE[0]%/*}/../../../products/jbots/fnos/"{cmd,wizard,manifest} "$work/"
    mkdir -p "$work/app/ui"
    cp "${BASH_SOURCE[0]%/*}/../../../products/jbots/fnos/app/ui/config" "$work/app/ui/"
else
    tar xf "$1" -C "$work" cmd wizard manifest
    mkdir -p "$work/app"
    tar -xOf "$1" app.tgz | tar -xz -C "$work/app"
    # Do not run the actual packaged binaries in the lifecycle fixtures.
    rm -f -- "$work/app/bin/"{jbots-relay,jbots-link-node}
fi
cd "$work"
umask 077
mkdir -p var/state app/bin app/admin mocks
jq -e '.".url"["jbots-relay.admin"] |
    .type == "iframe" and .gatewayPrefix == "/app/jbots-relay" and .gatewaySocket == "app.sock" and
    .url == "/app/jbots-relay/" and .allUsers == false and .control.accessPerm == "readonly" and
    ((has("port") or has("protocol")) | not)' app/ui/config >/dev/null
jq -e '[.[] | .items[] | [.field, .initValue]] == [["wizard_jbots_relay_port", "35730"]]' wizard/install >/dev/null
jq -e '[.[] | .items[] | [.field, .initValue]] == [["wizard_jbots_relay_port", "35730"]]' wizard/config >/dev/null
grep -Exq 'service_port[[:blank:]]*=[[:blank:]]*\$\{wizard_jbots_relay_port\}[[:blank:]]*' manifest
printf '<html></html>\n' > app/admin/index.html
printf 'keep\n' > var/state/marker
printf '35731\n35730\n' > var/state/fnos-settings
printf 'fake-admin\n' > var/state/admin.json
printf 'fake-key\n' > var/state/issuer.key
export TRIM_PKGVAR=$PWD/var TRIM_APPDEST=$PWD/app TRIM_APPNAME=jbots-relay TRIM_UID=$EUID
unset TRIM_TEMP_LOGFILE wizard_jbots_purge
option=$(jq -er '.[] | .items[] | select(.type == "checkbox" and .field == "wizard_jbots_purge" and .initValue == "") | .options[0].value' wizard/uninstall)
[[ $option == purge ]]
# A legacy pre-hook could stop the service without creating a snapshot.
TRIM_APP_STATUS=UPGRADE cmd/upgrade_callback
[[ ! -e var/state/.jbots-upgrades ]]
grep -qx keep var/state/marker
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

# A record can refer even to the hook shell itself. argv/comm may look like
# JBots, but only the kernel executable identifies the service.
TRIM_APP_STATUS=UPGRADE bash -c '
    read -r stat < /proc/$$/stat
    read -ra fields <<< "${stat##*) }"
    printf "%s %s\n" "$$" "${fields[19]}" > var/state/relay.pid
    exec cmd/upgrade_init
'
snapshot=$store/$(cat "$store/latest")
grep -qx 0 "$snapshot/resume"
[[ ! -e var/state/relay.pid && ! -e var/state/.resume-upgrade ]]

sleep_bin=$(command -v sleep)
mkdir unrelated
cp -- "$sleep_bin" unrelated/jbots-relay
bash -c 'exec -a "$1" "$2" 60' _ "$TRIM_APPDEST/bin/jbots-relay" "$PWD/unrelated/jbots-relay" &
fixture_pid=$!
printf '%s 0\n' "$fixture_pid" > var/state/link.pid
TRIM_APP_STATUS=UPGRADE cmd/upgrade_init
kill -0 "$fixture_pid"
[[ ! -e var/state/link.pid ]]
kill "$fixture_pid"
wait "$fixture_pid" 2>/dev/null || true
fixture_pid=

# A process with no PID record (or an obsolete record) remains a blocker,
# including when the executable has been deleted under fnOS's target alias.
ln -s app target
cp -- "$sleep_bin" app/bin/jbots-relay
app/bin/jbots-relay 60 &
fixture_pid=$!
for ((i=0; i<100; i++)); do
    [[ /proc/$fixture_pid/exe -ef app/bin/jbots-relay ]] && break
    sleep 0.02
done
[[ /proc/$fixture_pid/exe -ef app/bin/jbots-relay ]]
latest=$(cat "$store/latest")
printf '%s 0\n' "$fixture_pid" > var/state/relay.pid
for phase in stop upgrade-backup verify-upgrade recover-copy; do
    if TRIM_APPDEST=$PWD/target cmd/main "$phase" 2>error; then exit 1; fi
    grep -Fq "PID $fixture_pid" error
    kill -0 "$fixture_pid"
done
rm app/bin/jbots-relay
cp -- "$sleep_bin" app/bin/jbots-relay
[[ $(readlink "/proc/$fixture_pid/exe") == "$PWD/app/bin/jbots-relay (deleted)" ]]
if TRIM_APPDEST=$PWD/target TRIM_APP_STATUS=UPGRADE cmd/upgrade_init 2>error; then exit 1; fi
grep -Fq "PID $fixture_pid" error
[[ $(cat "$store/latest") == "$latest" ]]
grep -qx keep var/state/marker

# With the real birth stamp, the deleted executable can be stopped safely.
# A failure after stopping must not lose the running intent on upgrade retry.
read -r stat < "/proc/$fixture_pid/stat"
read -ra fields <<< "${stat##*) }"
printf '%s %s\n' "$fixture_pid" "${fields[19]}" > var/state/relay.pid
cp var/state/fnos-settings saved-settings
printf 'invalid\n' > var/state/fnos-settings
if TRIM_APPDEST=$PWD/target TRIM_APP_STATUS=UPGRADE cmd/upgrade_init 2>error; then exit 1; fi
grep -q '设置' error
! kill -0 "$fixture_pid" 2>/dev/null
wait "$fixture_pid" 2>/dev/null || true
fixture_pid=
[[ $(cat "$store/latest") == "$latest" && -f var/state/.resume-upgrade ]]
mv saved-settings var/state/fnos-settings
TRIM_APP_STATUS=UPGRADE cmd/upgrade_init
grep -qx 1 "$store/$(cat "$store/latest")/resume"
TRIM_APP_STATUS=STOP cmd/main stop
TRIM_APP_STATUS=UPGRADE cmd/upgrade_init
snapshot=$store/$(cat "$store/latest")
grep -qx 0 "$snapshot/resume"
TRIM_APP_STATUS=UPGRADE cmd/upgrade_callback
TRIM_APP_STATUS=UPGRADE cmd/upgrade_callback
[[ -f $snapshot/completed && ! -e var/state/.resume-upgrade ]]
if cmd/main status; then exit 1; else [[ $? == 3 ]]; fi
rm app/bin/jbots-relay
if [[ $shell_only == 1 ]]; then
    printf '%s\n' 'fnOS shell upgrade checks passed'
    exit 0
fi

# Use real listeners so process/FD ownership checks are exercised. Only the
# TLS probe is stubbed; the Unix health probe reaches the fixture over curl.
cat > fixture.c <<'EOF'
#include <arpa/inet.h>
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

static void put(const char *name, const char *text) {
    FILE *file = fopen(name, "w");
    assert(file && fputs(text, file) >= 0 && fclose(file) == 0);
}

static void tcp_listener(int port) {
    int fd = socket(AF_INET, SOCK_STREAM, 0), yes = 1;
    struct sockaddr_in addr = { .sin_family = AF_INET, .sin_port = htons(port),
                                .sin_addr.s_addr = htonl(INADDR_LOOPBACK) };
    assert(fd >= 0 && setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof yes) == 0);
    assert(bind(fd, (void *)&addr, sizeof addr) == 0 && listen(fd, 8) == 0);
}

int main(int argc, char **argv) {
    assert(argc >= 2 && getuid() != 0 && umask(077) == 077);
    if (strcmp(argv[1], "--state") == 0) {
        assert(argc == 4 && strcmp(argv[3], "init-gateway") == 0 && chdir(argv[2]) == 0);
        if (access("issuer.key", F_OK) != 0) put("issuer.key", "new-issuer\n");
        put("gateway.key", "gateway\n");
        return 0;
    }
    if (strcmp(argv[1], "export-link-key") == 0) {
        assert(chdir(getenv("JBOTS_STATE_DIR")) == 0);
        put("join.pub", "join\n");
        return 0;
    }
    if (strcmp(argv[1], "--listeners") == 0) {
        assert(strcmp(argv[2], "ws://127.0.0.1:11011/") == 0);
        tcp_listener(11011);
        for (;;) pause();
    }
    assert(argc == 8 && strcmp(argv[1], "serve") == 0 && strcmp(argv[2], "--nas-socket") == 0);
    assert(strcmp(argv[4], "--port") == 0 && strcmp(argv[6], "--local-link-port") == 0);
    assert(strcmp(argv[7], "11011") == 0);
    if (strcmp(argv[5], "36743") == 0) return 1; /* Simulate a startup failure. */
    tcp_listener(atoi(argv[5]));
    struct sockaddr_un addr = { .sun_family = AF_UNIX };
    assert(strlen(argv[3]) < sizeof addr.sun_path);
    strcpy(addr.sun_path, argv[3]);
    unlink(addr.sun_path);
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    assert(fd >= 0 && bind(fd, (void *)&addr, sizeof addr) == 0 && listen(fd, 8) == 0);
    for (;;) {
        int peer = accept(fd, NULL, NULL);
        char request[1024] = {0};
        assert(peer >= 0 && read(peer, request, sizeof request - 1) > 0);
        const char *response = strncmp(request, "GET /healthz ", 13) == 0
            ? "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"
            : "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
        assert(write(peer, response, strlen(response)) == (ssize_t)strlen(response));
        close(peer);
    }
}
EOF
cc -o app/bin/jbots-relay fixture.c
cp app/bin/jbots-relay app/bin/jbots-link-node
export REAL_CURL
REAL_CURL=$(command -v curl)
cat > mocks/curl <<'EOF'
#!/bin/bash
case ${!#} in
    https://localhost:*/directory/health) printf 200 ;;
    *) exec "$REAL_CURL" "$@" ;;
esac
EOF
export REAL_MV
REAL_MV=$(command -v mv)
cat > mocks/mv <<'EOF'
#!/bin/bash
if [[ ${FAIL_SETTINGS_SAVE:-} == 1 && ${!#} == */fnos-settings ]]; then exit 1; fi
exec "$REAL_MV" "$@"
EOF
chmod +x mocks/{curl,mv}
export PATH=$PWD/mocks:$PATH JBOTS_NAS_LOOPBACK=1
unset wizard_jbots_relay_port
cmd/install_init
for invalid in '' 1023 11011 65536; do
    if wizard_jbots_relay_port=$invalid cmd/config_init 2>error; then exit 1; fi
done

# Retained install data wins over wizard defaults; neither old format is
# rewritten until there is a successful configuration change.
printf '36740\n36742\n' > var/state/fnos-settings
cp var/state/fnos-settings legacy-settings
mkdir -p var/state/relay-tls
printf 'fixture-cert\n' > var/state/relay-tls/cert.pem
cmd/install_callback
cmp legacy-settings var/state/fnos-settings
cmp var/state/admin.json "$snapshot/state/admin.json"
grep -qx fake-key var/state/issuer.key
grep -qx gateway var/state/gateway.key
chmod 775 app
cmd/main start
cmd/main status
[[ -S app/app.sock && $(stat -c %a app) == 755 ]]
# A busy lifecycle lock is not a stopped service.
(
    flock -x 8
    if timeout 2 cmd/main status; then exit 1; else [[ $? == 1 ]]; fi
) 8<var/state
assert_released() {
    awk '$4 == "0A" && ($2 == "0100007F:2B03" || $2 == "0100007F:8F86") { exit 1 }' /proc/net/tcp
}
for role in link relay; do
    before=$(cat var/state/relay.pid)
    read -r victim _ < "var/state/$role.pid"
    kill -TERM "$victim"
    for ((i=0; i<80; i++)); do
        if [[ -s var/state/relay.pid && $(<var/state/relay.pid) != "$before" ]] && cmd/main status; then break; fi
        sleep 0.2
    done
    (( i < 80 ))
    cmd/main status
    # A second failure within the cooldown must release both listeners.
    read -r victim _ < "var/state/$role.pid"
    kill -TERM "$victim"
    for ((i=0; i<80; i++)); do
        [[ -e var/state/relay.pid || -e var/state/link.pid ]] || break
        sleep 0.2
    done
    (( i < 80 ))
    assert_released
    if cmd/main status; then exit 1; else [[ $? == 3 ]]; fi
    cmd/main start
done
cmd/main stop
sleep 6
assert_released
if cmd/main status; then exit 1; else [[ $? == 3 ]]; fi
cmd/main start
if wizard_jbots_relay_port=36743 cmd/config_callback 2>error; then exit 1; fi
grep -q '已恢复原端口和服务' error
cmp legacy-settings var/state/fnos-settings
cmd/main status
if FAIL_SETTINGS_SAVE=1 wizard_jbots_relay_port=36744 cmd/config_callback 2>error; then exit 1; fi
grep -q '已恢复原端口和服务' error
cmp legacy-settings var/state/fnos-settings
cmd/main status
wizard_jbots_relay_port=36744 cmd/config_callback
grep -qx 'relay_port=36744' var/state/fnos-settings
cmd/main status
cmd/main stop

printf '19731\n' > var/state/fnos-settings
cmd/main start
printf -v legacy_listener '0100007F:%04X' 19730
awk -v addr="$legacy_listener" '$2 == addr && $4 == "0A" { found=1 } END { exit !found }' /proc/net/tcp
cmd/main stop

# A fresh install creates key-only native state and remains eligible for backup.
mv var/state var/legacy-state
mkdir -m 700 var/state
mkdir -p var/state/relay-tls
printf 'fixture-cert\n' > var/state/relay-tls/cert.pem
(umask 022; cmd/install_callback)
cmd/main status
before=$(cat var/state/relay.pid)
cmd/main start
[[ $(cat var/state/relay.pid) == "$before" ]]
TRIM_APP_STATUS=UPGRADE cmd/main stop
TRIM_APP_STATUS=UPGRADE cmd/upgrade_init
TRIM_APP_STATUS=UPGRADE cmd/upgrade_callback
cmd/main status
before=$(cat var/state/relay.pid)
TRIM_APP_STATUS=UPGRADE cmd/upgrade_callback
[[ $(cat var/state/relay.pid) == "$before" ]]
TRIM_APP_STATUS=UPGRADE cmd/upgrade_init
# Exercise the other ordering: fnOS starts the new service before callback.
TRIM_APP_STATUS=UPGRADE cmd/main start
before=$(cat var/state/relay.pid)
TRIM_APP_STATUS=UPGRADE cmd/upgrade_callback
[[ $(cat var/state/relay.pid) == "$before" ]]
cmd/main status
cmd/main stop
TRIM_APP_STATUS=UPGRADE cmd/upgrade_init
TRIM_APP_STATUS=UPGRADE cmd/upgrade_callback
if cmd/main status; then exit 1; fi
[[ $(stat -c '%a' var/state) == 700 && ! -e var/state/admin.json ]]
grep -qx 'relay_port=35730' var/state/fnos-settings
grep -qx new-issuer var/state/issuer.key
[[ $(stat -c '%a' var/state/gateway.key) == 600 ]]
TRIM_APP_STATUS=UPGRADE cmd/upgrade_init
native_snapshot=$store/$(cat "$store/latest")
cmp var/state/gateway.key "$native_snapshot/state/gateway.key"
TRIM_APP_STATUS=UNINSTALL cmd/uninstall_init
cmp var/state/gateway.key "$native_snapshot/state/gateway.key"

# Never reinitialize an established instance whose issuer key is missing.
mv var/state/issuer.key var/removed-issuer
if cmd/install_callback 2>error; then exit 1; fi
grep -q 'issuer.key' error
[[ ! -e var/state/issuer.key ]]
cmp var/state/gateway.key "$native_snapshot/state/gateway.key"
