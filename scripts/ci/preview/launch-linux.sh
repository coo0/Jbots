#!/bin/sh
# 1.x restarts /usr/bin/openbitfun-desktop or the original AppImage. The
# native updater needs a writable parent for its atomic directory exchange.
set -eu
base=$(dirname "$(readlink -f "$0")")
root="${XDG_DATA_HOME:-"$HOME/.local/share"}/openbitfun-desktop/preview"
app="$root/OpenBitFun"
if [ ! -d "$app" ]; then
  (
    umask 077
    mkdir -p "$root"
    stage=$(mktemp -d "$root/.install.XXXXXXXX")
    trap 'rm -rf -- "$stage"' EXIT
    tar -xzf "$base/desktop.tar.gz" -C "$stage"
    test -x "$stage/OpenBitFun/openbitfun-nsh"
    # A competing launch may already have installed or updated the application.
    mv -Tn "$stage/OpenBitFun" "$app"
  )
fi
# dpkg -i and rpm -U cannot resolve missing GTK4/WebKitGTK 6 dependencies.
# Use bundled libraries only when native ones are unavailable.
if ldd "$app/openbitfun-nsh" "$app/libopenbitfun_desktop_lib.so" | grep -q 'not found'; then
  export LD_LIBRARY_PATH="$base/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
  export WEBKIT_EXEC_PATH="$base/webkit"
fi
exec "$app/openbitfun-nsh" "$@"
