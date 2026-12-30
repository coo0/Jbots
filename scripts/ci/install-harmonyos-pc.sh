#!/usr/bin/env bash
# Huawei Command Line Tools 26.0.1.450, Linux x64. The pinned index supplies
# only a download URL. Verify the archive before executing any SDK tool.
set -euo pipefail
cd "$RUNNER_TEMP"
index=https://raw.githubusercontent.com/hhtczengjing/ohos_command_line_tools/a1718ad55585ec5ebb1b2f378792035cdb75086b/versions/26.0.1.450.json
url=$(curl -fsSL --retry 3 "$index" | jq -er '.platforms["linux-x64"].downloadUrl')
[[ "$url" == https://contentcenter-vali-drcn.dbankcdn.cn/* ]]
curl --proto '=https' -fsSL --retry 4 --retry-all-errors --connect-timeout 30 --max-time 1000 "$url" -o sdk.zip
echo 'a884ba67162d1678a352fbe4eddb233042953429b5bd93802232e0feeb2022c3  sdk.zip' | sha256sum -c -
# Hvigor validates both HMS and OpenHarmony native components even when
# the cross compiler uses only OpenHarmony.
unzip -q sdk.zip -x 'command-line-tools/emulator/*'
rm sdk.zip
tools="$RUNNER_TEMP/command-line-tools"
native="$tools/sdk/default/openharmony/native"
test -d "$tools/sdk/default/hms/native"
test -x "$native/llvm/bin/aarch64-unknown-linux-ohos-clang"
test -x "$tools/bin/hvigorw"
test -x "$tools/bin/ohpm"
echo "$tools/bin" >> "$GITHUB_PATH"
echo "$native/llvm/bin" >> "$GITHUB_PATH"
echo "DEVECO_SDK_HOME=$tools/sdk" >> "$GITHUB_ENV"
echo "OHOS_SDK_NATIVE=$native" >> "$GITHUB_ENV"
