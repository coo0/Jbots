# HarmonyOS PC (arm64)

## GitHub Actions

Both workflows build the arm64 Stage app for HarmonyOS `2in1` devices on
GitHub-hosted Linux. They can run independently of macOS, Windows and Linux
desktop packaging.

- **HarmonyOS PC package** produces the unsigned HAP for inspection.
- **HarmonyOS PC Release** builds, signs and verifies the installer. In
  Actions, select **Run workflow** on `main`. Leave `tag_name` blank for
  the selected main commit or enter a version tag such as `v2.0.0` or
  `v2.0.1-beta.1` from main history. Approve the protected environment
  after reviewing the resolved commit. The `harmonyos-pc-arm64-signed`
  artifact contains the signed `.app`.
- To publish, provide the tag and enable **publish**. This attaches a
  single-file `.app.zip` to an existing published GitHub Release. Extract
  the ZIP and install the signed `.app` manually. The workflow checks
  that the version matches, the tag has not moved and the installer is
  absent. It never creates a release or replaces an existing asset.

When signing is enabled, **Desktop Package** dispatches **HarmonyOS PC
Release** after a successful full release upload. It does not wait for
compilation, approval or publication. Single-platform, recovery and
artifact-only runs skip dispatch. If dispatch fails, run **HarmonyOS PC
Release** directly with the same tag and **publish** enabled.

## Local build

For a local build, install Rust with the `aarch64-unknown-linux-ohos`
target, Huawei Command Line Tools 26.0.1.450, Java 21, Node 22, pnpm
and Bun. Put `ohpm` and `hvigorw` on PATH. Set `DEVECO_SDK_HOME` to the
SDK directory and `OHOS_SDK_NATIVE` to its `default/openharmony/native`
subdirectory. From the repository root run

```sh
pnpm install --frozen-lockfile
bun install --cwd src/apps/extension-host --frozen-lockfile
node scripts/desktop-nsh-package.mjs --target aarch64-unknown-linux-ohos \
  --work-dir "$PWD/target/harmonyos-pc"
```

## Release signing

Configure the GitHub environment `harmonyos-pc-release` with required
reviewers, restrict deployments to the main branch and version tags, and
disable admin bypass. Store the base64-encoded Developer ID certificate,
release profile and PKCS#12 keystore in `HARMONYOS_PC_CERT_BASE64`,
`HARMONYOS_PC_PROFILE_BASE64` and `HARMONYOS_PC_P12_BASE64`. Use
`HARMONYOS_PC_PASSWORD` for the shared store and key password. The key
alias is `openbitfun-desktop` and the bundle ID is `com.openbitfun.desktop`.
Enable the repository variable `HARMONYOS_PC_SIGNING=true` once configured.

The signing job verifies the signed HAP and the outer Developer ID
installer. Only the upload job has release write access. The desktop
updater feed does not distribute this installer.
