#!/usr/bin/env bash
# Read-only second pass: historical artifacts never receive signing credentials.
set -euo pipefail
apk=$1
tools=${ANDROID_HOME:?}/build-tools/35.0.0
cert=cd07487d0450be79bf9498e091faa0eb61511e8c348502cee791784436a0bdcb
versions=$(node scripts/jbots/release/version.mjs)
version=$(sed -n 's/^android=//p' <<< "$versions")
build=$(sed -n 's/^build=//p' <<< "$versions")
info=$("$tools/aapt" dump badging "$apk")
grep -Fq "package: name='com.jbots.mobile' versionCode='$build' versionName='$version'" <<< "$info"
grep -Fxq "native-code: 'arm64-v8a'" <<< "$info"
"$tools/zipalign" -c -P 16 4 "$apk"
signers=$("$tools/apksigner" verify --verbose --print-certs "$apk")
grep -Fxq 'Number of signers: 1' <<< "$signers"
grep -Fxq "Signer #1 certificate SHA-256 digest: $cert" <<< "$signers"
grep -Eq '^Verified using v2 scheme .*: true$' <<< "$signers"
grep -Eq '^Verified using v3 scheme .*: true$' <<< "$signers"
