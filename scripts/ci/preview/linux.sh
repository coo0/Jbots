#!/usr/bin/env bash
# Produce packages for the three formats recognized by the 1.x Linux updater.
set -euo pipefail
case "$(uname -m)" in
  x86_64) arch=x64; debarch=amd64; runtime=617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46 ;;
  aarch64) arch=arm64; debarch=arm64; runtime=9a72a744d221576c9347ec074243acc5c3c7568896b12714e0e82e9f0bf47900 ;;
  *) exit 1 ;;
esac
machine=$(uname -m)
stem=OpenBitFun-Desktop-2.0.0-preview.2-linux-$arch
out="$PWD/preview-assets"
mkdir -p "$out"
mapfile -t files < <(find release-assets -type f -name "$stem.tar.gz")
test "${#files[@]}" = 1
archive="${files[0]}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app="$work/OpenBitFun"
tar -xzf "$archive" -C "$work"
jq -e '.version == "2.0.0-preview.2"' "$app/openbitfun-package.json"
test -x "$app/openbitfun-nsh"
sudo apt-get update
sudo apt-get install -y --no-install-recommends rpm squashfs-tools libgtk-4-1 libadwaita-1-0 \
  libwebkitgtk-6.0-4 libxdo3 libtesseract5 libasound2t64 libgstreamer1.0-0 \
  libgstreamer-plugins-base1.0-0 xvfb xauth dbus-x11
# Use the real installed package identities and test upgrade transactions.
for type in deb rpm; do
  name="OpenBitFun_1.0.13_linux-$machine-$type.$type"
  curl -fsSL --retry 4 "https://github.com/openBitFun/OpenBitFun/releases/download/v1.0.13/$name" -o "$work/old.$type"
  hash=$(jq -er --arg name "$name" '.[$name]' scripts/ci/preview/legacy-hashes.json)
  echo "$hash  $work/old.$type" | sha256sum -c -
done
debname=$(dpkg-deb -f "$work/old.deb" Package)
rpmname=$(rpm -qp --queryformat '%{NAME}' "$work/old.rpm")
[[ "$debname" =~ ^[a-z0-9][a-z0-9.+-]*$ && "$rpmname" =~ ^[a-zA-Z0-9][a-zA-Z0-9.+-]*$ ]]
test "$(dpkg-deb -f "$work/old.deb" Architecture)" = "$debarch"
test "$(rpm -qp --queryformat '%{ARCH}' "$work/old.rpm")" = "$machine"
root="$work/root"
bundle="$root/opt/openbitfun-preview"
mkdir -p "$bundle"/{lib,webkit,licenses} "$root"/usr/{bin,share/applications,share/pixmaps}
cp "$archive" "$bundle/desktop.tar.gz"
install -m755 scripts/ci/preview/launch-linux.sh "$bundle/launch"
ln -s /opt/openbitfun-preview/launch "$root/usr/bin/openbitfun-desktop"
sed -e 's|^Exec=.*|Exec=/usr/bin/openbitfun-desktop %U|' -e 's/^Icon=.*/Icon=openbitfun-desktop/' \
  "$app/"*.desktop > "$root/usr/share/applications/OpenBitFun.desktop"
cp "$app/"*.png "$root/usr/share/pixmaps/openbitfun-desktop.png"
# Keep the shared runtime external to the replaceable app. Never ship the
# host's dynamic loader, glibc, or hardware drivers.
cp /usr/lib/*/webkitgtk-6.0/WebKit*Process "$bundle/webkit/"
ldd "$app/openbitfun-nsh" "$app/libopenbitfun_desktop_lib.so" "$bundle/webkit/"* > "$work/deps"
if grep -F 'not found' "$work/deps"; then exit 1; fi
while read -r file; do
  lib=${file##*/}
  case "$lib" in
    libc.so.*|libm.so.*|libpthread.so.*|libresolv.so.*|libdl.so.*|librt.so.*|libGL*.so.*|libEGL*.so.*|libdrm*.so.*) continue ;;
  esac
  cp -L "$file" "$bundle/lib/$lib"
  real=$(realpath "$file")
  # Ubuntu's merged /usr paths may differ in the dpkg database.
  owner=$(dpkg-query -S "$real" 2>/dev/null || dpkg-query -S "${real#/usr}")
  pkg=${owner%%:*}
  cp -L "/usr/share/doc/$pkg/copyright" "$bundle/licenses/$pkg"
done < <(awk '$2=="=>" && $3~/^\// {print $3}' "$work/deps" | sort -u)
cp LICENSE "$bundle/licenses/OpenBitFun"
cp -r /usr/share/common-licenses "$bundle/licenses/"
# The AppImage embeds the same launcher and payload as the system packages.
dir="$work/AppDir"
mkdir "$dir"
cp -al "$bundle/." "$dir/"
mv "$dir/launch" "$dir/AppRun"
cp "$app/"*.png "$dir/OpenBitFun.png"
ln -s OpenBitFun.png "$dir/.DirIcon"
sed -e 's/^Exec=.*/Exec=AppRun %U/' -e 's/^Icon=.*/Icon=OpenBitFun/' "$app/"*.desktop > "$dir/OpenBitFun.desktop"
image="$out/$stem.AppImage"
curl -fsSL --retry 4 "https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-$machine" -o "$image"
echo "$runtime  $image" | sha256sum -c -
mksquashfs "$dir" "$work/app.squashfs" -noappend -all-root -no-progress
cat "$work/app.squashfs" >>"$image"
chmod +x "$image"
(cd "$work" && "$image" --appimage-extract >/dev/null)
# RPM has no installer hooks. Test the previous and new packages in a
# separate RPM database so the Debian runner's own package manager is untouched.
mkdir -p "$work/rpmbuild/BUILD"
cat > "$work/preview.spec" <<SPEC
Name: $rpmname
Version: 2.0.0~preview.2
Release: 1
Summary: OpenBitFun Desktop Preview
License: MIT
AutoReqProv: no
%global __os_install_post %{nil}
%description
OpenBitFun Desktop Preview
%install
mkdir -p "%{buildroot}"
cp -a "$root/." "%{buildroot}/"
%files
/opt/openbitfun-preview
/usr/bin/openbitfun-desktop
/usr/share/applications/OpenBitFun.desktop
/usr/share/pixmaps/openbitfun-desktop.png
SPEC
rpmbuild -bb --quiet --define "_topdir $work/rpmbuild" "$work/preview.spec"
cp "$work"/rpmbuild/RPMS/*/*.rpm "$out/$stem.rpm"
mkdir "$work/rpmroot"
sudo rpm --root "$work/rpmroot" --nodeps --noscripts -i "$work/old.rpm"
sudo rpm --root "$work/rpmroot" -U "$out/$stem.rpm"
sudo rpm --root "$work/rpmroot" -q "$rpmname" --queryformat '%{VERSION}' | grep -Fx '2.0.0~preview.2'
sudo chown -R "$(id -u):$(id -g)" "$work/rpmroot"
mkdir "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<DEB
Package: $debname
Version: 2.0.0~preview.2
Architecture: $debarch
Maintainer: OpenBitFun <noreply@github.com>
Description: OpenBitFun Desktop Preview
DEB
dpkg-deb --root-owner-group -Zgzip -z2 -b "$root" "$out/$stem.deb"
sudo apt-get install -y --no-install-recommends "$work/old.deb"
test -x /usr/bin/openbitfun-desktop
sudo dpkg -i "$out/$stem.deb"
test "$(dpkg-query -W -f='${Version}' "$debname")" = '2.0.0~preview.2'
test "$(readlink -f /usr/bin/openbitfun-desktop)" = /opt/openbitfun-preview/launch
for entry in /usr/bin/openbitfun-desktop "$work/rpmroot/opt/openbitfun-preview/launch" "$work/squashfs-root/AppRun"; do
  test -x "$entry"
  cmp "$archive" "$(dirname "$(realpath "$entry")")/desktop.tar.gz"
done
# Exercise both system libraries and the fallback runtime, using clean profiles.
xvfb-run -a dbus-run-session -- node tests/e2e/native/smoke.mjs --app /usr/bin/openbitfun-desktop
LD_LIBRARY_PATH="$work/squashfs-root/lib" ldd "$app/openbitfun-nsh" "$app/libopenbitfun_desktop_lib.so" > "$work/portable-deps"
if grep -F 'not found' "$work/portable-deps"; then exit 1; fi
xvfb-run -a dbus-run-session -- node tests/e2e/native/smoke.mjs --app "$work/squashfs-root/AppRun"
