#!/bin/bash
# Run from AppRun as the desktop user. The original image and icon are data,
# streamed through stdin; no path in the download or AppDir is opened by root.
set -euo pipefail
export PATH=/usr/bin:/bin
# Only the running AppDir's helper is executed. The replacement image stays
# non-executable download data until the root-owned stage passes verification.
expected=-
if [[ $# == 3 && $1 == --update ]]; then
  [[ ${APPIMAGE:-} == /opt/JBots/JBots.AppImage && $2 == /* && ! -L $2 && -f $2 && $3 =~ ^[0-9a-f]{64}$ ]] || exit 2
  APPIMAGE=$2
  expected=$3
  shift 3
fi
if [[ $# != 0 || $EUID == 0 ]]; then
  echo 'Run JBots.AppImage --install as a regular desktop user.' >&2
  exit 2
fi
if [[ ! -x /usr/bin/pkexec ]]; then
  echo 'JBots installation requires pkexec. Portable launch is still available.' >&2
  exit 1
fi

icon=${0%/*}/jbots.png
if [[ ! -f ${APPIMAGE:-} || ! -f $icon ]]; then
  echo 'Run --install from the original single-file JBots AppImage, not an extracted AppDir.' >&2
  exit 1
fi
exec 3< "$icon" 4< "$APPIMAGE"
icon_size=$(stat -Lc %s /proc/self/fd/3)
image_size=$(stat -Lc %s /proc/self/fd/4)
if [[ ! -f /proc/self/fd/3 || ! -f /proc/self/fd/4 ||
      $(od -An -tx1 -N4 /proc/self/fd/4) != ' 7f 45 4c 46' ||
      $(od -An -tx1 -j8 -N3 /proc/self/fd/4) != ' 41 49 02' ]]; then
  echo 'The source is not a regular Type 2 AppImage.' >&2
  exit 1
fi

# This is a literal command, with no source paths, arguments, environment or
# payload bytes interpolated into it. Never pkexec a helper from the AppDir or
# invoke the AppImage as root. Bash -p ignores startup hooks and imported functions.
IFS= read -r -d '' transaction <<'TRANSACTION' || :
set -euo pipefail
export PATH=/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C
cd /
umask 077
fail() { printf 'JBots installation: %s\n' "$*" >&2; exit 1; }
[[ $EUID == 0 && $# == 0 ]] || fail 'administrator authorization required'
exists() { [[ -e $1 || -L $1 ]]; }
safe_dir() {
  local mode
  [[ ! -L $1 && -d $1 && $(stat -c %u:%g -- "$1") == 0:0 ]] || fail "unsafe directory: $1"
  mode=$(stat -c %a -- "$1")
  (( (8#$mode & 022) == 0 )) || fail "writable directory: $1"
}
owned_file() {
  [[ ! -L $1 && -f $1 && $(stat -c %u:%g:%a:%h -- "$1") == "0:0:$2:1" ]]
}
image_header() {
  [[ $(od -An -tx1 -N4 -- "$1") == ' 7f 45 4c 46' &&
     $(od -An -tx1 -j8 -N3 -- "$1") == ' 41 49 02' ]]
}

root=/opt/JBots
image=$root/JBots.AppImage
icon=$root/jbots.png
entry=/usr/share/applications/com.jbots.desktop.desktop
policy=/etc/apparmor.d/jbots-appimage
restriction=/proc/sys/kernel/apparmor_restrict_unprivileged_userns
profiles=/sys/kernel/security/apparmor/profiles
for dir in / /opt /usr /usr/share /usr/share/applications; do safe_dir "$dir"; done
# Lock a trusted directory without opening or creating a user-controlled file.
exec 9< /opt
flock -n 9 || fail 'another installation is in progress'

restricted=0
if [[ -e $restriction ]]; then
  IFS= read -r restricted < "$restriction" || fail 'cannot read the AppArmor restriction'
fi
if [[ $restricted == 1 ]]; then
  for dir in /etc /etc/apparmor.d /etc/apparmor.d/abi; do safe_dir "$dir"; done
  [[ -x /usr/sbin/apparmor_parser && -r /etc/apparmor.d/abi/4.0 ]] ||
    fail 'AppArmor parser and ABI 4.0 are required on this host'
fi

menu_text() {
  cat <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=JBots
Exec=/opt/JBots/JBots.AppImage %U
Icon=/opt/JBots/jbots.png
Terminal=false
Categories=Development;
StartupWMClass=com.jbots.desktop
DESKTOP
}
policy_text() {
  cat <<'PROFILE'
abi <abi/4.0>,
include <tunables/global>
profile jbots-appimage /opt/JBots/JBots.AppImage flags=(unconfined) {
  userns,
}
PROFILE
}
known_policy() {
  owned_file "$policy" 644 && cmp -s -- "$policy" <(policy_text)
}

managed=0
if exists "$entry"; then
  owned_file "$entry" 644 && cmp -s "$entry" <(menu_text) || fail "conflicting desktop entry: $entry"
  managed=1
fi
if [[ $restricted == 1 ]] && exists "$policy"; then
  known_policy || fail "conflicting AppArmor configuration: $policy"
  managed=1
fi
had_image=0 had_icon=0
if exists "$root"; then
  safe_dir "$root"
  if exists "$image"; then
    owned_file "$image" 755 && image_header "$image" && ((managed)) || fail "unrecognized existing image: $image"
    had_image=1
  fi
  if exists "$icon"; then
    ((had_image)) && owned_file "$icon" 644 || fail "conflicting icon: $icon"
    had_icon=1
  fi
fi

# Frame the input so a truncated producer can never publish a partial image.
IFS= read -r -n 65 expected || fail 'missing digest'
if [[ $expected != - ]]; then
  [[ $expected =~ ^[0-9a-f]{64}$ && $had_image == 1 ]] || fail 'invalid update request'
fi
IFS= read -r -n 8 icon_size || fail 'missing icon size'
IFS= read -r -n 11 image_size || fail 'missing image size'
[[ $icon_size =~ ^[1-9][0-9]{0,6}$ && $image_size =~ ^[1-9][0-9]{0,9}$ ]] || fail 'invalid payload sizes'
((icon_size <= 4194304 && image_size <= 8589934592)) || fail 'payload too large'

stage= backup= menu_tmp= policy_tmp= created=0 committed=0 loaded=0 restore_failed=0
restore() {
  local name=$1 had=$2
  if [[ ! -e $stage/$name ]]; then
    if ((had)); then
      mv -fT -- "$backup/$name" "$root/$name" || restore_failed=1
    else
      rm -f -- "$root/$name" || restore_failed=1
    fi
  fi
}
cleanup() {
  local status=$?
  trap - EXIT
  trap '' HUP INT TERM
  set +e
  if ((!committed)); then
    if ((loaded)); then /usr/sbin/apparmor_parser -R -K -- "$policy" || restore_failed=1; fi
    if [[ -n $policy_tmp && $policy_tmp -ef $policy ]]; then rm -f -- "$policy" || restore_failed=1; fi
    if [[ -n $menu_tmp && $menu_tmp -ef $entry ]]; then rm -f -- "$entry" || restore_failed=1; fi
    if [[ -n $stage && -e $stage/publish ]]; then
      restore JBots.AppImage "$had_image"
      restore jbots.png "$had_icon"
    fi
    if [[ -n $backup ]] && ((!restore_failed)); then rm -rf -- "$backup"; fi
  fi
  if [[ -n $stage ]]; then rm -rf -- "$stage"; fi
  if [[ -n $menu_tmp ]]; then rm -f -- "$menu_tmp"; fi
  if [[ -n $policy_tmp ]]; then rm -f -- "$policy_tmp"; fi
  if ((!committed && created)); then rmdir -- "$root"; fi
  if ((restore_failed)); then
    printf 'JBots rollback incomplete; inspect %s and %s before retrying.\n' "$root" "$policy" >&2
  fi
  exit "$status"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
if ! exists "$root"; then
  mkdir -m755 -- "$root"
  created=1
fi
stage=$(mktemp -d "$root/.install.XXXXXXXX")
read_payload() {
  dd iflag=fullblock,count_bytes bs=1M count="$2" status=none of="$1" || fail 'could not stage payload'
  [[ $(stat -c %s -- "$1") == "$2" ]] || fail 'truncated payload'
}
read_payload "$stage/jbots.png" "$icon_size"
read_payload "$stage/JBots.AppImage" "$image_size"
dd bs=1 count=1 status=none of="$stage/trailing"
[[ ! -s $stage/trailing ]] || fail 'unexpected trailing payload'
[[ $(od -An -tx1 -N8 -- "$stage/jbots.png") == ' 89 50 4e 47 0d 0a 1a 0a' ]] || fail 'invalid icon'
image_header "$stage/JBots.AppImage" || fail 'invalid Type 2 AppImage'
if [[ $expected != - ]]; then
  actual=$(sha256sum -- "$stage/JBots.AppImage")
  [[ ${actual%% *} == "$expected" ]] || fail 'staged AppImage digest mismatch'
fi
sync -d -- "$stage/JBots.AppImage" "$stage/jbots.png" || fail 'could not flush payload'
chmod 644 "$stage/jbots.png"
chmod 755 "$stage/JBots.AppImage"

if ! exists "$entry"; then
  menu_tmp=$(mktemp "${entry%/*}/.jbots.XXXXXXXX")
  menu_text > "$menu_tmp"
  chmod 644 "$menu_tmp"
fi
if [[ $restricted == 1 ]] && ! exists "$policy"; then
  policy_tmp=$(mktemp "${policy%/*}/.jbots.XXXXXXXX")
  policy_text > "$policy_tmp"
  chmod 644 "$policy_tmp"
fi
if ((had_image)); then
  backup=$(mktemp -d "$root/previous.XXXXXXXX")
  ln -T -- "$image" "$backup/JBots.AppImage"
  if ((had_icon)); then ln -T -- "$icon" "$backup/jbots.png"; fi
fi

# The live image is replaced atomically. Retain links to the old inodes until
# the menu and policy are in place. No menu, icon, or policy is used as code.
touch "$stage/publish"
mv -fT -- "$stage/JBots.AppImage" "$image"
mv -fT -- "$stage/jbots.png" "$icon"
if [[ -n $menu_tmp ]]; then ln -T -- "$menu_tmp" "$entry"; fi
if [[ -n $policy_tmp ]]; then ln -T -- "$policy_tmp" "$policy"; fi
if [[ $restricted == 1 ]]; then
  if [[ -z $policy_tmp && -r $profiles ]] && grep -Fxq 'jbots-appimage (unconfined)' "$profiles"; then
    : # The identical on-disk policy is already loaded.
  else
    # Add, never replace: an unrelated same-name kernel profile is a conflict.
    /usr/sbin/apparmor_parser -a -K -- "$policy" || fail 'could not add the JBots AppArmor profile'
    loaded=1
  fi
fi
committed=1
printf 'Installed JBots: %s\n' "$image"
if [[ -n $backup ]]; then printf 'Previous version: %s\n' "$backup"; fi
TRANSACTION

{
  printf '%s\n' "$expected" "$icon_size" "$image_size"
  cat <&3
  cat <&4
} | /usr/bin/pkexec /bin/bash -p -c "$transaction" 3<&- 4<&-
