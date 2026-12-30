#!/usr/bin/env bash
# Sign in a clean job. Never execute code from the build artifact with release credentials.
set -euo pipefail
umask 077
input=$1
output=$2
tools="$ANDROID_HOME/build-tools/36.0.0"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
expected=38e3a39bd7faf8ff94c46e6003427baab289c9c75b73c2bfe4e65ec6aff111b5
printf '%s' "$ANDROID_KEYSTORE_BASE64" | base64 -d > "$scratch/key.p12"
unset ANDROID_KEYSTORE_BASE64
"$tools/apksigner" sign --ks "$scratch/key.p12" --ks-key-alias openbitfun-mobile \
  --ks-pass env:ANDROID_KEYSTORE_PASSWORD --v4-signing-enabled false \
  --out "$scratch/release.apk" "$input"
unset ANDROID_KEYSTORE_PASSWORD
"$tools/apksigner" verify --verbose --print-certs "$scratch/release.apk" > "$scratch/verification"
grep -Fx "Signer #1 certificate SHA-256 digest: $expected" "$scratch/verification"
grep -Fx 'Number of signers: 1' "$scratch/verification"
"$tools/aapt" dump badging "$scratch/release.apk" > "$scratch/info"
grep -F "package: name='com.openbitfun.mobile' versionCode='$VERSION_CODE' versionName='$RELEASE_VERSION'" "$scratch/info"
if grep -q '^application-debuggable' "$scratch/info"; then
  echo 'Refusing debuggable Android release' >&2
  exit 1
fi
unzip -Z1 "$scratch/release.apk" > "$scratch/files"
for entry in classes.dex assets/nsh/bundle.nshc lib/{arm64-v8a,armeabi-v7a}/libnsh.so res/xml/openbitfun_loopback.xml; do
  grep -Fx "$entry" "$scratch/files"
done
"$tools/aapt" dump xmltree "$scratch/release.apk" AndroidManifest.xml > "$scratch/manifest"
grep -F 'android:networkSecurityConfig' "$scratch/manifest"
mkdir -p "$output"
cp "$scratch/release.apk" "$output/OpenBitFun-Mobile-$RELEASE_VERSION-android.apk"
