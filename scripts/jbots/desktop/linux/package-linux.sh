#!/usr/bin/env bash
# Called by build.mjs after the product-scoped native desktop build.
set -euo pipefail
export LC_ALL=C
umask 022
format=$1
output=$2
digest=$3
profile=$4
case "$format" in linux|deb|appimage) ;; *) exit 2 ;; esac
if [[ $format != appimage ]]; then
  maintainer=$(jq -er '.maintainerEmail | strings | select(test("^[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+([.][A-Za-z0-9-]+)+$") and (contains("\n") | not))' products/jbots/desktop/linux.json) || {
    echo 'Invalid JBots DEB maintainer email' >&2; exit 1
  }
  if [[ ${maintainer,,} == *.invalid ]]; then
    echo 'Development-only DEB maintainer; configure products/jbots/desktop/linux.json before release' >&2
    if [[ $profile == release ]]; then exit 1; fi
  fi
fi
machine=$(uname -m)
# Same Type 2 runtime pins as scripts/ci/preview/linux.sh.
case "$machine" in
  x86_64) arch=x64; debarch=amd64; pin=617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46 ;;
  aarch64) arch=arm64; debarch=arm64; pin=9a72a744d221576c9347ec074243acc5c3c7568896b12714e0e82e9f0bf47900 ;;
  *) echo "Unsupported architecture: $machine" >&2; exit 1 ;;
esac
version=$(node scripts/jbots/release/version.mjs | sed -n 's/^desktop=//p')
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[a-zA-Z0-9.-]+)?$ ]]
archive="JBots-Desktop-$version-linux-$arch.tar.gz"
app="$output/linux/JBots"
jq -e --arg digest "$digest" --arg version "$version" --arg profile "$profile" '
  .productId == "jbots" and .bundleId == "com.jbots.desktop" and .displayName == "JBots" and
  .assemblyDigest == $digest and .version == $version and .profile == $profile and
  .executable == "openbitfun-nsh" and .target == null' "$app/openbitfun-package.json" >/dev/null
cmp products/jbots/icons/app.png "$app/jbots.png"
test -x "$app/openbitfun-nsh"
test -s "$app/THIRD_PARTY_NOTICES.md"
grep -Fxq 'StartupWMClass=com.jbots.desktop' "$app/jbots.desktop"
legacy="$PWD/dist/jbots"
out="$legacy/desktop"
mkdir -p "$out"
work=$(mktemp -d "$out/.stage.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
cp "$output/$archive" "$work/$archive"
tar -C "$output/linux" -dzf "$work/$archive"
files=("$archive")

# Bundle only the fallback libraries and WebKit helpers used by the preview launcher.
bundle_runtime() {
  local dir=$1 file lib real owner pkg
  mkdir -p "$dir"/{lib,webkit,licenses}
  cp /usr/lib/"$machine"-linux-gnu/webkitgtk-6.0/WebKit*Process "$dir/webkit/"
  ldd "$app/openbitfun-nsh" "$app/libopenbitfun_desktop_lib.so" "$dir/webkit/"* > "$work/deps"
  if grep -F 'not found' "$work/deps"; then exit 1; fi
  awk '$2=="=>" && $3~/^\// {print $3}' "$work/deps" | sort -u > "$work/libs"
  while read -r file; do
    lib=${file##*/}
    case "$lib" in
      libc.so.*|libm.so.*|libpthread.so.*|libresolv.so.*|libdl.so.*|librt.so.*|libGL*.so.*|libEGL*.so.*|libdrm*.so.*) continue ;;
    esac
    real=$(realpath "$file")
    owner=$(dpkg-query -S "$real" 2>/dev/null || dpkg-query -S "${real#/usr}")
    pkg=${owner%%:*}
    cp -L "$file" "$dir/lib/$lib"
    cp -L "/usr/share/doc/$pkg/copyright" "$dir/licenses/$pkg"
  done < "$work/libs"
  cp LICENSE "$dir/licenses/OpenBitFun"
  cp -r /usr/share/common-licenses "$dir/licenses/"
}

make_image() {
  local dir="$work/AppDir" name="JBots-$version-$machine.AppImage"
  if [[ -n ${JBOTS_APPIMAGE_RUNTIME:-} ]]; then
    cp "$JBOTS_APPIMAGE_RUNTIME" "$work/runtime"
  else
    curl -fsSL --retry 3 "https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-$machine" -o "$work/runtime"
  fi
  echo "$pin  $work/runtime" | sha256sum -c -
  bundle_runtime "$dir"
  cp -a "$app" "$dir/JBots"
  install -m755 scripts/jbots/desktop/linux/AppRun "$dir/AppRun"
  install -m755 scripts/jbots/desktop/linux/install-appimage.sh "$dir/install-appimage.sh"
  cp "$app/jbots.png" "$dir/"
  ln -s jbots.png "$dir/.DirIcon"
  sed 's/^Exec=.*/Exec=AppRun %U/' "$app/jbots.desktop" > "$dir/jbots.desktop"
  desktop-file-validate "$dir/jbots.desktop"
  mksquashfs "$dir" "$work/app.squashfs" -noappend -all-root -no-progress
  cat "$work/runtime" "$work/app.squashfs" > "$work/$name"
  chmod 755 "$work/$name"
  (cd "$work" && "./$name" --appimage-extract >/dev/null)
  diff -qr "$dir" "$work/squashfs-root"
  files+=("$name")
}

make_deb() {
  local root="$work/debian/jbots-desktop" name="JBots-$version-$debarch.deb" deps
  local share="$root/usr/share" dest="$root/opt/jbots"
  mkdir -p "$root/DEBIAN" "$root/usr/bin" "$root/opt" "$share/applications"
  cp -a "$app" "$dest"
  chmod -R go-w "$dest"
  ln -s /opt/jbots/openbitfun-nsh "$root/usr/bin/jbots-desktop"
  install -Dm644 LICENSE "$share/doc/jbots-desktop/copyright"
  install -Dm644 "$app/jbots.png" "$share/icons/hicolor/1024x1024/apps/jbots.png"
  local entry="$share/applications/com.jbots.desktop.desktop"
  sed 's|^Exec=.*|Exec=/usr/bin/jbots-desktop %U|' "$app/jbots.desktop" > "$entry"
  desktop-file-validate "$entry"
  printf 'Source: jbots-desktop\n\nPackage: jbots-desktop\nArchitecture: any\n' > "$work/debian/control"
  deps=$(cd "$work" && dpkg-shlibdeps -O debian/jbots-desktop/opt/jbots/{openbitfun-nsh,libopenbitfun_desktop_lib.so})
  [[ $deps == shlibs:Depends=?* ]]
  # WebKit and other dynamically loaded components are not inferred by dpkg-shlibdeps.
  cat > "$root/DEBIAN/control" <<EOF
Package: jbots-desktop
Version: ${version/-/\~}
Architecture: $debarch
Section: devel
Priority: optional
Maintainer: JBots <$maintainer>
Installed-Size: $(du -sk "$dest" "$share" | awk '{n+=$1} END{print n}')
Depends: ${deps#shlibs:Depends=}, libwebkitgtk-6.0-4, libadwaita-1-0, libxdo3, libtesseract5, libasound2t64, libgstreamer1.0-0, libgstreamer-plugins-base1.0-0
Description: JBots desktop application
EOF
  dpkg-deb --root-owner-group -Zxz -z3 --build "$root" "$work/$name"
  dpkg-deb -x "$work/$name" "$work/extracted"
  diff -qr --no-dereference --exclude=DEBIAN "$root" "$work/extracted"
  files+=("$name")
}

if [[ $format != deb ]]; then make_image; fi
if [[ $format != appimage ]]; then make_deb; fi
(cd "$work" && sha256sum "${files[@]}" > SHA256SUMS && sha256sum -c SHA256SUMS)
for file in "${files[@]}" SHA256SUMS; do
  mv -T "$work/$file" "$out/$file"
  # Keep legacy downloads and their checksum file available without duplicating large archives.
  ln "$out/$file" "$work/legacy-$file" || cp -p "$out/$file" "$work/legacy-$file"
  mv -T "$work/legacy-$file" "$legacy/$file"
  echo "packaged $out/$file"
done
