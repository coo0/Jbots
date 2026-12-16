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
  bash "$(dirname "$0")/verify-macos-microphone.sh" "${app}"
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
