#!/usr/bin/env bash
set -euo pipefail

target="${1:?usage: verify-macos-signing.sh <target-triple>}"
if [[ "${OPENBITFUN_APPLE_SIGNING_CONFIGURED:-false}" != "true" ]]; then
  echo "Apple signing is not configured; skipping macOS signature verification."
  exit 0
fi

bundle_dir="target/${target}/release/bundle"

shopt -s nullglob
apps=("${bundle_dir}/macos/"*.app)
dmgs=("${bundle_dir}/dmg/"*.dmg)

if [[ "${#apps[@]}" -eq 0 || "${#dmgs[@]}" -eq 0 ]]; then
  echo "Expected one or more macOS app and DMG bundles under ${bundle_dir}." >&2
  exit 1
fi

source "$(dirname "$0")/macos-ticket-network.sh"

for app in "${apps[@]}"; do
  codesign --verify --deep --strict --verbose=2 "${app}"
  while IFS= read -r nested; do
    [[ -z "${nested}" ]] && continue
    codesign --verify --deep --strict --verbose=2 "${nested}"
  done < <(find "${app}/Contents" -mindepth 1 \( -name '*.app' -o -name '*.framework' \) -type d | sort)
  bash "$(dirname "$0")/verify-macos-microphone.sh" "${app}"
  # Verify Apple TN2206 nested-code placement for remote-desktop helpers: no Mach-O binaries or
  # nested bundles under `Contents/Resources/remote-desktop`, and verify `Contents/Helpers/openbitfun-rd.app`
  # carries OpenBitFun's bundle ID without `rustdesk://` URL scheme registration or `get-task-allow`.
  if [[ -d "${app}/Contents/Resources/remote-desktop" ]]; then
    if find "${app}/Contents/Resources/remote-desktop" \( -name '*.app' -o -name '*.framework' \) -type d | grep -q .; then
      echo "Unexpected nested bundle under Contents/Resources/remote-desktop (must be under Contents/Helpers)" >&2
      exit 1
    fi
    while IFS= read -r -d '' res_file; do
      if file -b "${res_file}" | grep -q 'Mach-O'; then
        echo "Unexpected Mach-O binary under Contents/Resources/remote-desktop: ${res_file}" >&2
        exit 1
      fi
    done < <(find "${app}/Contents/Resources/remote-desktop" -type f -print0)
  fi
  for rd_helper_app in "${app}/Contents/Helpers/openbitfun-rd.app" "${app}/Contents/Helpers/RustDesk.app"; do
    [[ -d "${rd_helper_app}" ]] || continue
    rd_bundle_id="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "${rd_helper_app}/Contents/Info.plist" 2>/dev/null || true)"
    if [[ -z "${rd_bundle_id}" || "${rd_bundle_id}" == "com.carriez.rustdesk" || "${rd_bundle_id}" == "com.carriez.flutterHbb" ]]; then
      echo "Nested remote-desktop app must use an OpenBitFun bundle identifier (found: ${rd_bundle_id:-<empty>})" >&2
      exit 1
    fi
    if /usr/libexec/PlistBuddy -c 'Print :CFBundleURLTypes' "${rd_helper_app}/Contents/Info.plist" >/dev/null 2>&1; then
      echo "Nested remote-desktop app must not register CFBundleURLTypes (rustdesk:// URL scheme collision)" >&2
      exit 1
    fi
    if codesign --display --entitlements - --xml "${rd_helper_app}" 2>/dev/null | grep -q 'com.apple.security.get-task-allow'; then
      echo "Nested remote-desktop app must not retain com.apple.security.get-task-allow entitlement" >&2
      exit 1
    fi
  done
  while IFS= read -r -d '' candidate; do
    if ! file -b "${candidate}" | grep -q 'Mach-O'; then
      continue
    fi
    signature_details="$(codesign -dv --verbose=4 "${candidate}" 2>&1)"
    grep -Fq 'Authority=Developer ID Application:' <<<"${signature_details}"
    grep -Eq 'flags=.*\(runtime\)' <<<"${signature_details}"
    grep -Fq 'Timestamp=' <<<"${signature_details}"
  done < <(find "${app}" -type f -print0)
  stapler_with_network_retry validate "${app}"
  spctl --assess --type execute --verbose=4 "${app}"
done

for dmg in "${dmgs[@]}"; do
  notarize_archive "${dmg}"
  stapler_with_network_retry staple "${dmg}"
  # Stapling legitimately changes the accepted DMG. Bind a retained receipt to
  # those exact bytes before validation, so recovery can safely reuse its ID.
  node -e '
    const fs = require("node:fs"), crypto = require("node:crypto");
    const dmg = process.argv[1], receipt = dmg + ".notary-submission.json";
    const saved = JSON.parse(fs.readFileSync(receipt, "utf8"));
    saved.sha256 = crypto.createHash("sha256").update(fs.readFileSync(dmg)).digest("hex");
    fs.writeFileSync(receipt + ".part", JSON.stringify(saved) + "\n", { mode: 0o600 });
    fs.renameSync(receipt + ".part", receipt);
  ' "${dmg}"
  stapler_with_network_retry validate "${dmg}"
  spctl --assess --type open --context context:primary-signature --verbose=4 "${dmg}"
done

echo "Verified Developer ID signatures, notarization tickets, and Gatekeeper acceptance."
