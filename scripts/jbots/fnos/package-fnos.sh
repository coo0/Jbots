#!/usr/bin/env bash
set -euo pipefail
[[ $(uname -sm) == 'Linux x86_64' ]] || exit 1
fnpack=$(realpath "$(command -v "${FNPACK:-fnpack}")")
CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.."
root=$PWD
[[ -x $fnpack ]] || { echo '需要 fnpack 1.3.4' >&2; exit 1; }
version=$(node scripts/jbots/release/version.mjs | sed -n 's/^fnos=//p')
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo '飞牛套件版本无效' >&2; exit 1; }
node scripts/jbots/build.mjs check >/dev/null
# Both validated values are single tokens or empty; do not evaluate shell code.
catalog=$(node --input-type=module -e '
  import { readCatalogEnvironment } from "./scripts/jbots/shared/services.mjs";
  const { JBOTS_CATALOG_URL, JBOTS_CATALOG_PUBKEY } = readCatalogEnvironment(process.cwd());
  console.log(`${JBOTS_CATALOG_URL} ${JBOTS_CATALOG_PUBKEY}`);
')
IFS=' ' read -r catalog_url catalog_pubkey <<< "$catalog"
export CARGO_PROFILE_DEV_DEBUG=0
JBOTS_CATALOG_URL="$catalog_url" JBOTS_CATALOG_PUBKEY="$catalog_pubkey" JBOTS_FNOS_VERSION="$version" \
  cargo build --locked -j 1 --features jbots-updates -p openbitfun-link-node --bin openbitfun-link-node -p openbitfun-relay-server --bin jbots-relay
(cd src/apps/relay-server/jbots-admin && npm ci --ignore-scripts --no-audit --no-fund && npm run build)
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
pkg=$work/jbots-relay
cp -R products/jbots/fnos "$pkg"
sed -i "s/^version=@JBOTS_VERSION@$/version=$version/" "$pkg/manifest"
grep -Fxq "version=$version" "$pkg/manifest"
mkdir -p "$pkg/app/bin" "$pkg/app/ui/images" "$pkg/app/licenses"
cp LICENSE "$pkg/"
cp THIRD_PARTY_NOTICES.md "$pkg/app/licenses/"
cp third_party/easytier/LICENSE "$pkg/app/licenses/EasyTier-LICENSE"
cp -R src/apps/relay-server/jbots-admin/dist "$pkg/app/admin"
bin=${CARGO_TARGET_DIR:-target}/debug
install -s "$bin/jbots-relay" "$pkg/app/bin/jbots-relay"
install -s "$bin/openbitfun-link-node" "$pkg/app/bin/jbots-link-node"
for size in 64 256; do
    convert products/jbots/icons/app.png -resize "${size}x${size}" "$pkg/app/ui/images/icon_$size.png"
done
cp "$pkg/app/ui/images/icon_64.png" "$pkg/ICON.PNG"
cp "$pkg/app/ui/images/icon_256.png" "$pkg/app/admin/assets/icon.png"
cp "$pkg/app/ui/images/icon_256.png" "$pkg/ICON_256.PNG"
out=$root/dist/jbots/fnos
mkdir -p "$out"
cd "$work"
"$fnpack" build --nosign -d "$pkg"
file=JBots-Server-$version-x86_64-debug.fpk
install -m 644 jbots-relay.fpk "$out/$file"
cd "$out"
sha256sum "$file" > "$file.sha256"
sha256sum -c "$file.sha256"
