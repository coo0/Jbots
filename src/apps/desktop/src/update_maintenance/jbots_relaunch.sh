# Handoff runs as the desktop user, never as the authorized installer.
set -u
pid=$1
image=$2
receipt=$3
umask 077

write_receipt() {
    temporary=$(/usr/bin/mktemp -- "$receipt.XXXXXXXX") || return 1
    if printf '%s\n' "$1" > "$temporary" && /usr/bin/mv -fT -- "$temporary" "$receipt"; then
        return 0
    fi
    /usr/bin/rm -f -- "$temporary"
    return 1
}

attempt=0
while kill -0 "$pid" 2>/dev/null; do
    if [ "$attempt" -ge 60 ]; then
        write_receipt "$6"
        exit 1
    fi
    attempt=$((attempt + 1))
    /usr/bin/sleep 1
done
"$image" &
app=$!
/usr/bin/sleep 2
if kill -0 "$app" 2>/dev/null; then
    # This only rules out an immediate exit, not an unhealthy new version.
    write_receipt "$4"
    exit $?
fi
wait "$app" || :
write_receipt "$5"
# Never request privilege or remove a backup during restart recovery.
if [ -x /usr/bin/notify-send ]; then
    /usr/bin/notify-send JBots "$7"
fi
exit 1
