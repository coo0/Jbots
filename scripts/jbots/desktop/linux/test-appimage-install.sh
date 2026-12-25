#!/bin/bash
# Exercise the real transaction in a throwaway tree. Never call system pkexec
# or load kernel policy, even if this test is run by root in CI.
set -euo pipefail
export LC_ALL=C
here=$(dirname "$(readlink -f "$0")")
work=$(mktemp -d /tmp/jbots-appimage-test.XXXXXXXX)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
umask 022
mkdir -p sys/{opt,usr/share/applications,etc/apparmor.d/abi} app/JBots bin
system=$work/sys
profile=$system/etc/apparmor.d/jbots-appimage
entry=$system/usr/share/applications/com.jbots.desktop.desktop
root=$system/opt/JBots
export log=$work/log profiles=$work/profiles
: > "$profiles"
: > "$system/etc/apparmor.d/abi/4.0"

# Only the sandbox copy changes privilege checks and paths. Leave the policy
# text, menu text, framing, backup and rollback code exactly as shipped.
sed -e 's/ || \$EUID == 0//' \
  -e "s/\$EUID == 0/\$EUID == $(id -u)/" \
  -e "s/0:0/$(id -u):$(id -g)/g" \
  -e "s|/usr/bin/pkexec|$work/bin/pkexec|g" \
  -e "s|/usr/sbin/apparmor_parser|$work/bin/apparmor_parser|g" \
  -e "s|^root=/opt/JBots|root=$root|" \
  -e "s|== /opt/JBots/JBots.AppImage |== $root/JBots.AppImage |" \
  -e "s|^entry=/usr|entry=$system/usr|" \
  -e "s|^policy=/etc|policy=$system/etc|" \
  -e "s|^restriction=.*|restriction=$work/restricted|" \
  -e "s|^profiles=.*|profiles=$profiles|" \
  -e "s|/ /opt /usr /usr/share /usr/share/applications;|$system $system/opt $system/usr $system/usr/share $system/usr/share/applications;|" \
  -e "s|/etc /etc/apparmor.d /etc/apparmor.d/abi;|$system/etc $system/etc/apparmor.d $system/etc/apparmor.d/abi;|" \
  -e "s|/etc/apparmor.d/abi/4.0|$system/etc/apparmor.d/abi/4.0|" \
  -e "s|exec 9< /opt|exec 9< $system/opt|" \
  "$here/install-appimage.sh" > app/install-appimage.sh
cat > bin/pkexec <<'MOCK'
#!/bin/bash
set -eu
[[ $# == 4 && $1 == /bin/bash && $2 == -p && $3 == -c ]]
echo pkexec >> "$log"
case ${mock_mode:-} in
  deny) exit 126 ;;
  truncate) head -c 24 | "$@" ;;
  *) exec "$@" ;;
esac
MOCK
cat > bin/apparmor_parser <<'MOCK'
#!/bin/bash
set -eu
[[ $# == 4 && $2 == -K && $3 == -- ]]
echo "parser $1" >> "$log"
case "$1" in
  -a)
    [[ ! -s $profiles && ${mock_mode:-} != parser-fail ]] || exit 1
    printf '%s\n' 'jbots-appimage (unconfined)' > "$profiles" ;;
  -R) : > "$profiles" ;;
  *) exit 2 ;;
esac
MOCK
chmod +x app/install-appimage.sh bin/*
export APPIMAGE="$work/JBots download with spaces.AppImage"
fixture() {
  printf '\177ELF\002\001\001\000AI\002%s\000' "$1" > "$APPIMAGE"
  printf '\211PNG\r\n\032\n%s\000' "$1" > app/jbots.png
}
run_install() { ./app/install-appimage.sh; }
reject() {
  local message=$1 status
  shift
  if "$@" > "$work/result" 2>&1; then
    echo "Unexpected success: $*" >&2
    exit 1
  else
    status=$?
  fi
  if [[ -n $message ]]; then
    grep -F "$message" "$work/result"
  else
    [[ $status == 126 ]]
  fi
}
clean_staging() {
  [[ -z $(find "$system" -name '.install.*' -o -name '.jbots.*') ]]
}

fixture first
printf '1\n' > restricted
mock_mode=deny reject '' run_install
[[ ! -e $root && ! -e $entry && ! -e $profile ]]
mock_mode=truncate reject 'truncated payload' run_install
[[ ! -e $root && ! -e $entry && ! -e $profile ]]
mock_mode=parser-fail reject 'could not add' run_install
[[ ! -e $root && ! -e $entry && ! -e $profile ]]
clean_staging
printf '%s\n' 'other profile' > "$profile"
reject 'conflicting AppArmor configuration' run_install
grep -Fxq 'other profile' "$profile"
rm "$profile"
printf 'jbots-appimage (enforce)\n' > "$profiles"
reject 'could not add' run_install
[[ ! -e $root && ! -e $entry && ! -e $profile ]]
grep -Fxq 'jbots-appimage (enforce)' "$profiles"
: > "$profiles"

mkdir "$root"
cp "$APPIMAGE" "$root/JBots.AppImage"
chmod 755 "$root/JBots.AppImage"
reject 'unrecognized existing image' run_install
cat > "$profile" <<'PROFILE'
abi <abi/4.0>,
include <tunables/global>
profile jbots-appimage /opt/JBots/JBots.AppImage flags=(unconfined) {
  userns,
}
PROFILE
cp "$profile" manual-policy
printf '%s\n' 'jbots-appimage (unconfined)' > "$profiles"
cp "$APPIMAGE" first-image
fixture second
cp app/jbots.png second-icon
run_install
cmp "$profile" manual-policy
cmp "$APPIMAGE" "$root/JBots.AppImage"
cmp app/jbots.png "$root/jbots.png"
cmp first-image "$root"/previous.*/JBots.AppImage
[[ $(stat -c %a "$root/JBots.AppImage") == 755 ]]
[[ $(stat -c %a "$root/jbots.png") == 644 ]]
grep -Fxq 'Exec=/opt/JBots/JBots.AppImage %U' "$entry"
grep -Fxq 'Icon=/opt/JBots/jbots.png' "$entry"
if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$entry"; fi
cp "$APPIMAGE" second-image
cp "$entry" managed-entry
fixture third
: > "$profiles"
mock_mode=parser-fail reject 'could not add' run_install
cmp second-image "$root/JBots.AppImage"
cmp second-icon "$root/jbots.png"
cmp managed-entry "$entry"
cmp manual-policy "$profile"
[[ $(find "$root" -maxdepth 1 -name 'previous.*' | wc -l) == 1 ]]
clean_staging
run_install
[[ $(find "$root" -maxdepth 1 -name 'previous.*' | wc -l) == 2 ]]
backup=$(find "$root" -mindepth 2 -name jbots.png)
cmp second-image "${backup%/*}/JBots.AppImage"
cmp second-icon "$backup"
cmp "$APPIMAGE" "$root/JBots.AppImage"

printf 'local desktop configuration\n' > "$entry"
reject 'conflicting desktop entry' run_install
grep -Fxq 'local desktop configuration' "$entry"
cp managed-entry "$entry"
mv "$root/jbots.png" saved-icon
ln -s "$work/saved-icon" "$root/jbots.png"
reject 'conflicting icon' run_install
[[ -L $root/jbots.png ]]
rm "$root/jbots.png"
mv saved-icon "$root/jbots.png"
chmod g+w "$root"
reject 'writable directory' run_install
chmod g-w "$root"
(
  flock -n 9
  reject 'another installation is in progress' run_install
) 9< "$system/opt"
clean_staging

# Explicit update: no downloaded code runs; even a well-formed AppImage with
# the wrong bytes must fail verification in the privileged staging directory.
cp "$root/JBots.AppImage" before-update
fixture fourth
update() { APPIMAGE="$root/JBots.AppImage" ./app/install-appimage.sh --update "$APPIMAGE" "$1"; }
expected=$(sha256sum < "$APPIMAGE")
expected=${expected%% *}
mock_mode=deny reject '' update "$expected"
reject 'staged AppImage digest mismatch' update "$(printf '%064d' 0)"
cmp before-update "$root/JBots.AppImage"
[[ $(find "$root" -maxdepth 1 -name 'previous.*' | wc -l) == 2 ]]
clean_staging
update "$expected"
cmp "$APPIMAGE" "$root/JBots.AppImage"
[[ $(find "$root" -maxdepth 1 -name 'previous.*' | wc -l) == 3 ]]
clean_staging

rm -r "$root"
rm "$entry" "$profile"
: > "$profiles"
reject 'invalid update request' update "$expected"
[[ ! -e $root && ! -e $entry && ! -e $profile ]]
run_install
cmp manual-policy "$profile"
grep -Fxq 'jbots-appimage (unconfined)' "$profiles"
rm -r "$root"
rm "$entry" "$profile"
: > "$profiles"
printf '0\n' > restricted
run_install
[[ -f $entry && -f $root/JBots.AppImage && ! -e $profile && ! -s $profiles ]]
clean_staging

# Test AppRun separately with user-side stubs; the installed image is never run.
sed -e "s|^installed=/opt/JBots/JBots.AppImage|installed=$work/installed|" \
  -e "s|/proc/sys/kernel/apparmor_restrict_unprivileged_userns|$work/restricted|" \
  "$here/AppRun" > app/AppRun
cat > app/install-appimage.sh <<'MOCK'
#!/bin/sh
printf 'install\n' >> "$log"
exit "${install_result:-0}"
MOCK
cat > app/JBots/openbitfun-nsh <<'MOCK'
#!/bin/sh
printf 'portable:%s\n' "$*" >> "$log"
MOCK
cat > installed <<'MOCK'
#!/bin/sh
printf 'installed:%s\n' "$*" >> "$log"
MOCK
cat > bin/unshare <<'MOCK'
#!/bin/sh
[ "$*" = '--user --map-root-user --mount --propagation unchanged -- /usr/bin/true' ] || exit 2
exit "${probe_result:-1}"
MOCK
cat > bin/zenity <<'MOCK'
#!/bin/sh
printf 'zenity:%s\n' "$1" >> "$log"
exit "${dialog_result:-1}"
MOCK
printf '#!/bin/sh\nexit 0\n' > bin/ldd
chmod +x app/AppRun app/install-appimage.sh app/JBots/openbitfun-nsh installed bin/*
export PATH="$work/bin:/usr/bin:/bin" DISPLAY=:fixture HOME="$work/home" XDG_DATA_HOME="$work/data"
unset JBOTS_APPIMAGE_PORTABLE
expect_calls() {
  local expected=$1
  shift
  : > "$log"
  "$@"
  diff -u <(printf '%s\n' "$expected") "$log"
}
expect_calls 'portable:document name' ./app/AppRun 'document name'
expect_calls install ./app/AppRun --install
reject 'Usage:' ./app/AppRun --install extra
printf '1\n' > restricted
expect_calls $'zenity:--question\nportable:document name' ./app/AppRun 'document name'
dialog_result=0 expect_calls $'zenity:--question\ninstall\ninstalled:document name' ./app/AppRun 'document name'
dialog_result=0 install_result=1 expect_calls $'zenity:--question\ninstall\nzenity:--warning\nportable:document name' ./app/AppRun 'document name'
probe_result=0 expect_calls 'portable:' ./app/AppRun
JBOTS_APPIMAGE_PORTABLE=1 expect_calls 'portable:' ./app/AppRun
JBOTS_APPIMAGE_PORTABLE=1 expect_calls install ./app/AppRun --install
DISPLAY= WAYLAND_DISPLAY= expect_calls 'portable:' ./app/AppRun
APPIMAGE= expect_calls 'portable:' ./app/AppRun
APPIMAGE="$work/installed" expect_calls 'portable:' ./app/AppRun
mkdir -p "$XDG_DATA_HOME/applications" "$HOME/.local/share/applications"
legacy="$XDG_DATA_HOME/applications/com.jbots.desktop.desktop"
printf 'legacy JBots menu\n' > "$legacy"
cp "$legacy" "$HOME/.local/share/applications/"
expect_calls install ./app/AppRun --install 2> menu-notice
grep -Fxq "$legacy" menu-notice
XDG_DATA_HOME=relative expect_calls install ./app/AppRun --install 2> menu-notice
grep -Fxq "$HOME/.local/share/applications/com.jbots.desktop.desktop" menu-notice
dialog_result=0 expect_calls $'zenity:--question\ninstall\nzenity:--warning\ninstalled:' ./app/AppRun
grep -Fxq 'legacy JBots menu' "$legacy"
grep -Fxq 'legacy JBots menu' "$HOME/.local/share/applications/com.jbots.desktop.desktop"
printf '%s\n' 'AppImage install and launch sandbox checks passed.'
