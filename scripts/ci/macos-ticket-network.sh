#!/usr/bin/env bash

# Only retry the observed CloudKit transport loss. Missing/invalid tickets and
# every other exit code remain failures in both verification and recovery.
stapler_with_network_retry() {
  local attempt output exit_code
  for attempt in 1 2 3; do
    if output="$(xcrun stapler "$@" 2>&1)"; then
      printf '%s\n' "${output}"
      return 0
    else
      exit_code=$?
    fi
    printf '%s\n' "${output}" >&2
    if [[ "${exit_code}" -ne 68 || "${attempt}" -eq 3 ]] || \
       ! grep -Fq 'Error Domain=NSURLErrorDomain Code=-1005' <<<"${output}"; then
      return "${exit_code}"
    fi
    echo "Apple ticket service connection was lost; retrying stapler ${1} (${attempt}/3)." >&2
    sleep "$((attempt * 10))"
  done
}

# Separate upload from polling so a lost connection never re-submits the signed archive.
# Keep the receipt with the bundle for a verification-only recovery run.
notarize_archive() {
  local archive="$1" receipt="${1}.notary-submission.json" submission_id output exit_code attempt
  local auth=(--issuer "${APPLE_API_ISSUER}" --key-id "${APPLE_API_KEY}" --key "${APPLE_API_KEY_PATH}")
  if [[ -f "${receipt}" ]]; then
    submission_id="$(node -e '
      const fs = require("node:fs"), crypto = require("node:crypto");
      const [archive, receipt] = process.argv.slice(1);
      const saved = JSON.parse(fs.readFileSync(receipt, "utf8"));
      if (!/^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(saved.id) ||
          saved.sha256 !== crypto.createHash("sha256").update(fs.readFileSync(archive)).digest("hex")) {
        throw new Error("Notary receipt does not match this archive; refusing to reuse its submission");
      }
      console.log(saved.id);
    ' "${archive}" "${receipt}")"
  else
    if output="$(xcrun notarytool submit "${archive}" "${auth[@]}" --no-wait --output-format json 2>&1)"; then
      printf '%s\n' "${output}"
    else
      exit_code=$?
      printf '%s\n' "${output}" >&2
      return "${exit_code}"
    fi
    submission_id="$(printf '%s' "${output}" | node -e '
      const fs = require("node:fs"), crypto = require("node:crypto");
      const [archive, receipt] = process.argv.slice(1);
      const { id } = JSON.parse(fs.readFileSync(0, "utf8"));
      if (typeof id !== "string" || !/^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(id)) {
        throw new Error("Apple did not return a valid submission ID; refusing to resubmit");
      }
      const sha256 = crypto.createHash("sha256").update(fs.readFileSync(archive)).digest("hex");
      fs.writeFileSync(receipt + ".part", JSON.stringify({ id, sha256 }) + "\n", { mode: 0o600 });
      fs.renameSync(receipt + ".part", receipt);
      console.log(id);
    ' "${archive}" "${receipt}")"
  fi
  for attempt in 1 2 3; do
    if output="$(xcrun notarytool wait "${submission_id}" "${auth[@]}" --output-format json 2>&1)"; then
      printf '%s\n' "${output}"
      printf '%s' "${output}" | node -e '
        const result = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
        if (result.id !== process.argv[1] || result.status !== "Accepted") {
          throw new Error("Apple notarization was not accepted: " + result.status);
        }
      ' "${submission_id}"
      return
    else
      exit_code=$?
    fi
    printf '%s\n' "${output}" >&2
    if [[ "${attempt}" -eq 3 ]] ||
       ! grep -Eq 'Error Domain=NSURLErrorDomain Code=-(1005|1009)([^0-9]|$)' <<<"${output}"; then
      return "${exit_code}"
    fi
    echo "Apple notary connection was lost; waiting again on submission ${submission_id} (${attempt}/3)." >&2
    sleep "$((attempt * 10))"
  done
}

# Require Apple's time stamp on every attempt. A missing response can be
# transient, but certificate, identity and entitlement failures are terminal.
codesign_with_timestamp() {
  local attempt output exit_code
  for attempt in 1 2 3; do
    if output="$(codesign --force --timestamp --sign "${APPLE_SIGNING_IDENTITY}" "$@" 2>&1)"; then
      printf '%s\n' "$output"
      return 0
    else
      exit_code=$?
    fi
    printf '%s\n' "$output" >&2
    if [[ "$attempt" -eq 3 || "$output" != *"A timestamp was expected but was not found."* ]]; then
      return "$exit_code"
    fi
    echo "Apple signing timestamp missing. Retrying ($attempt/3)." >&2
    sleep "$((attempt * 10))"
  done
}
