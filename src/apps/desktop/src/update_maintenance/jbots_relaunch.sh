# Handoff runs as the desktop user, never as the authorized installer.
set -u
attempt=0
while kill -0 "$1" 2>/dev/null; do
    [ "$attempt" -lt 60 ] || exit 1
    attempt=$((attempt + 1))
    /usr/bin/sleep 1
done
"$2" &
app=$!
/usr/bin/sleep 2
if kill -0 "$app" 2>/dev/null || wait "$app"; then
    exit 0
fi
# The backup is root-owned. Never silently request fresh privileges or run
# the new AppImage as root to recover from an early startup failure.
if [ -x /usr/bin/notify-send ]; then
    /usr/bin/notify-send JBots 'Update failed to start. An administrator can restore the previous AppImage from /opt/JBots/previous.*.'
fi
exit 1
