#!/usr/bin/env bash
#
# sync-release.sh — Mirror OpenBitFun release assets from GitHub to a download mirror.
#
# Flow:
#   1. Fetch the selected channel's latest-v1.json from GitHub
#   2. Resolve that exact release via GitHub API (with ETag / If-None-Match so
#      unchanged 10-minute runs consume zero API quota and skip all downloads)
#   3. Mirror the Linux binary manifest FIRST (small trust metadata must not
#      queue behind ~700 MB of Desktop packages)
#   4. Stage and verify any new or replaced assets even when the version is
#      already mirrored (covering both in-place asset replacements and deleted/
#      recreated same-tag releases), atomically commit verified files, refresh
#      manifests, prune removed assets, and persist per-version mirror state
#
# The version string is not an asset revision: upstream can replace individual
# release assets or delete and recreate a release under the same tag/version.
# Recording the release id, ETag, manifest hashes, and per-asset metadata
# (id, size, updated_at, digest, local stat) lets unchanged runs finish in <1s
# while reliably detecting and refreshing any upstream or local drift.
#
# Desktop / CLI auto-update reads latest-v1.json and linux-binaries-v1.json.
# Those files always name the current version, so the updater never needs a
# retained older directory. downloads.json is website-only and substitutes
# each manual_installers entry (macOS .dmg, Windows Installer and Linux
# tarball) for the corresponding updater package, and describes each download
# (`fileName`, `format`, `kind`, and for archives the `entry` to start).
#
# Cron (every 10 minutes). Run the in-repo script from the OpenBitFun checkout so a
# new host only needs this repository, not a detached AutoUpdate copy:
#   */10 * * * * /root/repos/OpenBitFun/scripts/openbitfun-release-sync.sh \
#       >> /var/log/openbitfun-release-sync.log 2>&1
# Host-specific paths and mirror configuration belong to your deployment.
#
# Optional immediate trigger. The release workflow POSTs to
# ${OPENBITFUN_SYNC_WEBHOOK_URL} once assets are published (see the "Request
# openbitfun mirror sync" step in .github/workflows/desktop-package.yml) so a
# new release reaches the mirror in a couple of minutes rather than up to ten.
# Point that secret at any receiver that runs this script, for example:
#
#   while true; do
#     nc -l -p 8787 -q 1 >/dev/null \
#       && OPENBITFUN_RELEASE_CHANNEL=stable \
#            /root/repos/OpenBitFun/scripts/openbitfun-release-sync.sh \
#            >> /var/log/openbitfun-release-sync.log 2>&1
#   done
#
# The current production origin is cron-only. Do not invent a detached webhook
# listener unless OPENBITFUN_SYNC_WEBHOOK_URL is actually configured.
#
# Cron stays the source of truth: this script is idempotent and holds a flock,
# so a webhook run and a cron run cannot collide and a missed webhook only costs
# latency. Leaving the secret unset keeps the cron-only behaviour.
#
set -euo pipefail

# ── Configuration ──────────────────────────────────────────────
RELEASE_CHANNEL="${OPENBITFUN_RELEASE_CHANNEL:-stable}"
case "$RELEASE_CHANNEL" in
  stable)
    CHANNEL_PATH=""
    DEFAULT_GITHUB_RELEASE_ROOT="https://github.com/openBitFun/OpenBitFun/releases/latest/download"
    ;;
  beta)
    CHANNEL_PATH="/beta"
    DEFAULT_GITHUB_RELEASE_ROOT="https://github.com/openBitFun/OpenBitFun/releases/download/channel-v1-beta"
    ;;
  *)
    echo "Unsupported OPENBITFUN_RELEASE_CHANNEL: $RELEASE_CHANNEL" >&2
    exit 1
    ;;
esac
GITHUB_RELEASE_ROOT="${OPENBITFUN_GITHUB_RELEASE_ROOT:-$DEFAULT_GITHUB_RELEASE_ROOT}"
GITHUB_LATEST_JSON_URL="${GITHUB_RELEASE_ROOT}/latest-v1.json"
GITHUB_LINUX_BINARIES_URL="${GITHUB_RELEASE_ROOT}/linux-binaries-v1.json"
GITHUB_CLI_BINARIES_URL="${GITHUB_RELEASE_ROOT}/cli-binaries-v1.json"
OPENBITFUN_BASE_URL="${OPENBITFUN_MIRROR_BASE_URL:-https://openbitfun.com/release}${CHANNEL_PATH}"
# The mirror deliberately lives outside the website checkout. It used to be
# OpenBitFun-Website/dist/release, but `npm run build` empties dist/, so every
# website deploy silently deleted the mirrored installers and manifests —
# breaking downloads and the updater fallback until someone noticed. nginx
# serves this directory through a `location ^~ /release/` alias instead.
WEBSITE_RELEASE_ROOT="${WEBSITE_RELEASE_DIR:-/srv/openbitfun-release}"
WEBSITE_RELEASE_DIR="${WEBSITE_RELEASE_ROOT}${CHANNEL_PATH}"
# Keep the lock off the Nginx /release/ alias. Override with
# OPENBITFUN_RELEASE_SYNC_LOCK if a host must share a lock across checkouts.
LOCK_FILE="${OPENBITFUN_RELEASE_SYNC_LOCK:-/var/lock/openbitfun-release-sync.lock}"
WINDOWS_INSTALLER_FILENAME="openbitfun-installer.exe"
WINDOWS_INSTALLER_URL=""
WINDOWS_INSTALLER_SIGNATURE_URL=""
WEBSITE_DOWNLOADS_MANIFEST="downloads.json"
KEEP_VERSIONS=2
CONNECT_TIMEOUT=30
MAX_TIME=1800          # per-request ceiling (30 min; installer packages can be large)
MAX_RETRIES="${OPENBITFUN_MAX_RETRIES:-3}"
RETRY_DELAY="${OPENBITFUN_RETRY_DELAY:-5}"
PYTHON="${PYTHON:-python3}"
GITHUB_REPOSITORY="${OPENBITFUN_GITHUB_REPOSITORY:-openBitFun/OpenBitFun}"
GITHUB_API_URL="${OPENBITFUN_GITHUB_API_URL:-https://api.github.com}"
MIRROR_STATE_FILENAME=".openbitfun-release-assets.json"
RELEASE_ASSET_BASE_URL=""
RELEASE_TAG=""
GITHUB_RELEASE_ID=""
GITHUB_RELEASE_ETAG=""
RELEASE_METADATA_STATUS=""
GITHUB_ASSETS_FILE=""
RUN_WORK_DIR=""
ASSET_STAGE_DIR=""
MIRROR_REFRESH_ALL="${OPENBITFUN_RELEASE_FORCE_REFRESH:-0}"
INCOMPLETE_OPTIONAL_SYNC=0
MIRRORED_ASSET_NAMES=""
REFRESHED_ASSET_NAMES=""
LATEST_JSON_FILE=""
LATEST_JSON_SHA256=""
LINUX_MANIFEST_SHA256=""
LINUX_MANIFEST_PRESENT=0
CLI_MANIFEST_SHA256=""
CLI_MANIFEST_PRESENT=0
# Optional authentication raises the GitHub API rate limit for busy mirrors.
# GITHUB_TOKEN is intentionally not inherited implicitly from unrelated jobs.
MIRROR_GITHUB_TOKEN="${OPENBITFUN_GITHUB_TOKEN:-}"

# ── Helpers ────────────────────────────────────────────────────
log() { echo "[$(date -u +%Y-%m-%dT%H:%M:%SZ)] $*"; }

cleanup_run_artifacts() {
  if [ -n "${ASSET_STAGE_DIR:-}" ] && [ -d "$ASSET_STAGE_DIR" ]; then
    rm -rf "$ASSET_STAGE_DIR"
  fi
  if [ -n "${RUN_WORK_DIR:-}" ] && [ -d "$RUN_WORK_DIR" ]; then
    rm -rf "$RUN_WORK_DIR"
  fi
}

begin_asset_stage() {
  if [ -n "${ASSET_STAGE_DIR:-}" ] && [ -d "$ASSET_STAGE_DIR" ]; then
    rm -rf "$ASSET_STAGE_DIR"
  fi
  ASSET_STAGE_DIR="$(mktemp -d "${VERSION_DIR}/.staging-XXXXXX")"
}

discard_asset_stage() {
  if [ -n "${ASSET_STAGE_DIR:-}" ] && [ -d "$ASSET_STAGE_DIR" ]; then
    rm -rf "$ASSET_STAGE_DIR"
  fi
  ASSET_STAGE_DIR=""
}

commit_staged_assets() {
  local entry filename
  if [ -z "${ASSET_STAGE_DIR:-}" ] || [ ! -d "$ASSET_STAGE_DIR" ]; then
    ASSET_STAGE_DIR=""
    return 0
  fi
  for entry in "${ASSET_STAGE_DIR}"/*; do
    [ -e "$entry" ] || continue
    filename="$(basename "$entry")"
    case "$filename" in
      *.part) continue ;;
    esac
    mv "$entry" "${VERSION_DIR}/${filename}"
    mark_refreshed_asset "$filename"
  done
  rm -rf "$ASSET_STAGE_DIR"
  ASSET_STAGE_DIR=""
}

resolve_effective_asset_path() {
  local filename="$1"
  if [ -n "${ASSET_STAGE_DIR:-}" ] && [ -f "${ASSET_STAGE_DIR}/${filename}" ]; then
    printf '%s\n' "${ASSET_STAGE_DIR}/${filename}"
  else
    printf '%s\n' "${VERSION_DIR}/${filename}"
  fi
}

register_mirrored_asset() {
  local filename="${1##*/}"
  [ -n "$filename" ] || return 1
  case $'\n'"${MIRRORED_ASSET_NAMES:-}"$'\n' in
    *$'\n'"$filename"$'\n'*) ;;
    *) MIRRORED_ASSET_NAMES="${MIRRORED_ASSET_NAMES:-}${filename}"$'\n' ;;
  esac
}

mark_refreshed_asset() {
  local filename="${1##*/}"
  [ -n "$filename" ] || return 1
  case $'\n'"${REFRESHED_ASSET_NAMES:-}"$'\n' in
    *$'\n'"$filename"$'\n'*) ;;
    *) REFRESHED_ASSET_NAMES="${REFRESHED_ASSET_NAMES:-}${filename}"$'\n' ;;
  esac
}

# Derive owner/repo from the pinned release asset URL unless explicitly overridden.
resolve_release_repository() {
  if [ -n "${OPENBITFUN_GITHUB_REPOSITORY:-}" ]; then
    GITHUB_REPOSITORY="$OPENBITFUN_GITHUB_REPOSITORY"
    return 0
  fi
  local inferred
  inferred=$("$PYTHON" - "$RELEASE_ASSET_BASE_URL" <<'PY'
import re, sys
url = sys.argv[1]
m = re.fullmatch(r"https?://github\.com/([^/]+/[^/]+)/releases/download/[^/]+", url)
if m:
    print(m.group(1))
PY
)
  if [ -n "$inferred" ]; then
    GITHUB_REPOSITORY="$inferred"
  fi
}

# Determine whether the local mirror for $VERSION is intact and identical to
# the last recorded state, allowing a conditional If-None-Match request to
# GitHub's release API (304 Not Modified costs zero API quota).
resolve_conditional_etag() {
  if [ "$MIRROR_REFRESH_ALL" = "1" ]; then
    return 0
  fi
  if [ -z "${PUBLISHED_VERSION:-}" ] || [ "$PUBLISHED_VERSION" != "$VERSION" ]; then
    return 0
  fi
  "$PYTHON" - \
    "$WEBSITE_RELEASE_DIR" \
    "$VERSION_DIR" \
    "$MIRROR_STATE_FILENAME" \
    "$VERSION" \
    "$RELEASE_TAG" \
    "$RELEASE_ASSET_BASE_URL" \
    "$LATEST_JSON_SHA256" \
    "$RELEASE_CHANNEL" \
    "$WEBSITE_DOWNLOADS_MANIFEST" <<'PY'
import json, os, sys

(
    release_dir,
    version_dir,
    state_name,
    version,
    tag,
    release_base,
    latest_sha,
    channel,
    downloads_manifest,
) = sys.argv[1:]

for required_root in ("latest-v1.json", downloads_manifest):
    if not os.path.isfile(os.path.join(release_dir, required_root)):
        raise SystemExit(0)
    if not os.path.isfile(os.path.join(version_dir, required_root)):
        raise SystemExit(0)

state_path = os.path.join(version_dir, state_name)
try:
    with open(state_path, encoding="utf-8") as f:
        state = json.load(f)
except (FileNotFoundError, ValueError, TypeError, OSError):
    raise SystemExit(0)

if not isinstance(state, dict) or state.get("schemaVersion") != 1:
    raise SystemExit(0)
if state.get("version") != version:
    raise SystemExit(0)

release = state.get("release")
if not isinstance(release, dict):
    raise SystemExit(0)
etag = release.get("etag")
if not isinstance(etag, str) or not etag:
    raise SystemExit(0)
if release.get("tag") != tag or release.get("baseUrl") != release_base:
    raise SystemExit(0)
if not isinstance(release.get("id"), int):
    raise SystemExit(0)

manifests = state.get("manifests")
if not isinstance(manifests, dict):
    raise SystemExit(0)
latest_meta = manifests.get("latest-v1.json")
if not isinstance(latest_meta, dict) or latest_meta.get("upstream_sha256") != latest_sha:
    raise SystemExit(0)

if channel == "stable":
    for mname in ("linux-binaries-v1.json", "cli-binaries-v1.json"):
        mmeta = manifests.get(mname)
        if not isinstance(mmeta, dict):
            raise SystemExit(0)
        if mmeta.get("present"):
            if not os.path.isfile(os.path.join(release_dir, mname)):
                raise SystemExit(0)
            if not os.path.isfile(os.path.join(version_dir, mname)):
                raise SystemExit(0)

assets = state.get("assets")
if not isinstance(assets, dict) or not assets:
    raise SystemExit(0)

for name, meta in assets.items():
    if not isinstance(meta, dict):
        raise SystemExit(0)
    path = os.path.join(version_dir, name)
    try:
        st = os.stat(path)
    except OSError:
        raise SystemExit(0)
    if not os.path.isfile(path):
        raise SystemExit(0)
    expected_size = meta.get("size")
    if not isinstance(expected_size, int) or st.st_size != expected_size:
        raise SystemExit(0)
    if meta.get("local_size") != expected_size or meta.get("local_mtime_ns") != st.st_mtime_ns:
        raise SystemExit(0)

print(etag)
PY
}

# Fetch the exact GitHub release metadata and full asset list for $RELEASE_TAG.
# Stores slimmed asset metadata in $GITHUB_ASSETS_FILE (never an env var, so
# large releases cannot hit Linux's MAX_ARG_STRLEN / E2BIG limit).
# Sets RELEASE_METADATA_STATUS to "not_modified" (HTTP 304) or "ok" (HTTP 200).
fetch_release_assets() {
  local conditional_etag="${1:-}"
  local encoded_tag attempt status body_tmp hdr_tmp page page_tmp page_status page_count asset_total
  local curl_headers=()
  RELEASE_TAG="${RELEASE_ASSET_BASE_URL##*/}"
  [ -n "$RELEASE_TAG" ] && [ "$RELEASE_TAG" != "$RELEASE_ASSET_BASE_URL" ] || {
    log "ERROR: Cannot resolve a release tag from $RELEASE_ASSET_BASE_URL"
    return 1
  }
  resolve_release_repository
  encoded_tag=$("$PYTHON" -c 'import sys,urllib.parse; print(urllib.parse.quote(sys.argv[1], safe=""))' "$RELEASE_TAG")

  RELEASE_METADATA_STATUS=""
  GITHUB_RELEASE_ID=""
  GITHUB_RELEASE_ETAG=""
  GITHUB_ASSETS_FILE="${RUN_WORK_DIR}/github-assets.json"
  rm -f "$GITHUB_ASSETS_FILE"

  body_tmp="${RUN_WORK_DIR}/github-release.body.json"
  hdr_tmp="${RUN_WORK_DIR}/github-release.headers"
  page_tmp="${RUN_WORK_DIR}/github-assets-page.json"

  for attempt in $(seq 1 "$MAX_RETRIES"); do
    rm -f "$body_tmp" "$hdr_tmp" "$page_tmp"
    curl_headers=(
      -H 'Accept: application/vnd.github+json'
      -H 'X-GitHub-Api-Version: 2022-11-28'
    )
    if [ -n "${MIRROR_GITHUB_TOKEN:-}" ]; then
      curl_headers+=(-H "Authorization: Bearer ${MIRROR_GITHUB_TOKEN}")
    fi
    if [ -n "$conditional_etag" ]; then
      curl_headers+=(-H "If-None-Match: ${conditional_etag}")
    fi

    status="$(curl -sSL \
      --connect-timeout "$CONNECT_TIMEOUT" \
      --max-time "$MAX_TIME" \
      "${curl_headers[@]}" \
      -D "$hdr_tmp" \
      -o "$body_tmp" \
      -w '%{http_code}' \
      "${GITHUB_API_URL}/repos/${GITHUB_REPOSITORY}/releases/tags/${encoded_tag}" || echo "000")"

    if [ "$status" = "304" ] && [ -n "$conditional_etag" ]; then
      RELEASE_METADATA_STATUS="not_modified"
      rm -f "$body_tmp" "$hdr_tmp"
      return 0
    fi

    if [ "$status" = "200" ]; then
      local parsed_meta
      if parsed_meta=$("$PYTHON" - "$body_tmp" "$hdr_tmp" <<'PY'
import json, sys
body_path, hdr_path = sys.argv[1:]
with open(body_path, encoding="utf-8") as f:
    release = json.load(f)
if not isinstance(release, dict):
    raise SystemExit("GitHub release metadata is invalid")
release_id = release.get("id")
if not isinstance(release_id, int):
    raise SystemExit("GitHub release metadata is missing integer id")
if release.get("draft") is True:
    raise SystemExit("GitHub release is a draft")
assets = release.get("assets")
if not isinstance(assets, list):
    raise SystemExit("GitHub release metadata is missing assets list")
etag = ""
with open(hdr_path, encoding="utf-8", errors="replace") as f:
    for line in f:
        if ":" in line:
            k, v = line.split(":", 1)
            if k.strip().lower() == "etag":
                etag = v.strip()
print(release_id)
print(len(assets))
print(etag)
PY
      ); then
        GITHUB_RELEASE_ID="$(printf '%s\n' "$parsed_meta" | sed -n '1p')"
        local embedded_count
        embedded_count="$(printf '%s\n' "$parsed_meta" | sed -n '2p')"
        GITHUB_RELEASE_ETAG="$(printf '%s\n' "$parsed_meta" | sed -n '3p')"

        # GitHub embeds up to 100 assets on the release endpoint; if a release
        # ever reaches 100+ assets, paginate the dedicated assets endpoint.
        local pages_dir="${RUN_WORK_DIR}/asset-pages"
        rm -rf "$pages_dir"
        mkdir -p "$pages_dir"
        local pagination_ok=1
        if [ "$embedded_count" -ge 100 ]; then
          local auth_headers=(
            -H 'Accept: application/vnd.github+json'
            -H 'X-GitHub-Api-Version: 2022-11-28'
          )
          if [ -n "${MIRROR_GITHUB_TOKEN:-}" ]; then
            auth_headers+=(-H "Authorization: Bearer ${MIRROR_GITHUB_TOKEN}")
          fi
          page=1
          while [ "$page" -le 50 ]; do
            page_status="$(curl -sSL \
              --connect-timeout "$CONNECT_TIMEOUT" \
              --max-time "$MAX_TIME" \
              "${auth_headers[@]}" \
              -o "$page_tmp" \
              -w '%{http_code}' \
              "${GITHUB_API_URL}/repos/${GITHUB_REPOSITORY}/releases/${GITHUB_RELEASE_ID}/assets?per_page=100&page=${page}" || echo "000")"
            if [ "$page_status" != "200" ]; then
              pagination_ok=0
              break
            fi
            if ! page_count=$("$PYTHON" -c 'import json,sys; d=json.load(open(sys.argv[1], encoding="utf-8")); assert isinstance(d, list); print(len(d))' "$page_tmp" 2>/dev/null); then
              pagination_ok=0
              break
            fi
            mv "$page_tmp" "${pages_dir}/page-$(printf '%04d' "$page").json"
            if [ "$page_count" -lt 100 ]; then
              break
            fi
            page=$((page + 1))
          done
          if [ "$page" -gt 50 ]; then
            pagination_ok=0
          fi
        fi

        if [ "$pagination_ok" -eq 1 ] && asset_total=$("$PYTHON" - \
            "$body_tmp" \
            "$pages_dir" \
            "$RELEASE_ASSET_BASE_URL" \
            "$GITHUB_ASSETS_FILE" <<'PY'
import glob, json, os, sys
body_path, pages_dir, release_base, out_path = sys.argv[1:]
page_files = sorted(glob.glob(os.path.join(pages_dir, "page-*.json")))
if page_files:
    raw_assets = []
    for pf in page_files:
        with open(pf, encoding="utf-8") as f:
            raw_assets.extend(json.load(f))
else:
    with open(body_path, encoding="utf-8") as f:
        raw_assets = json.load(f).get("assets", [])

slim = []
seen = set()
for asset in raw_assets:
    if not isinstance(asset, dict):
        raise SystemExit("GitHub release contains non-object asset")
    name = asset.get("name")
    if not isinstance(name, str) or not name or name in seen:
        raise SystemExit("GitHub release contains an empty or duplicate asset name")
    seen.add(name)
    dl_url = asset.get("browser_download_url") or ""
    if dl_url.rsplit("/", 1)[0] != release_base:
        raise SystemExit(f"asset does not belong to the pinned release: {name}")
    slim.append({
        "id": asset.get("id"),
        "name": name,
        "size": asset.get("size"),
        "state": asset.get("state"),
        "updated_at": asset.get("updated_at"),
        "digest": asset.get("digest"),
        "browser_download_url": dl_url,
    })

tmp_out = out_path + ".part"
with open(tmp_out, "w", encoding="utf-8") as f:
    json.dump(slim, f)
os.replace(tmp_out, out_path)
print(len(slim))
PY
        ); then
          rm -rf "$body_tmp" "$hdr_tmp" "$page_tmp" "$pages_dir"
          RELEASE_METADATA_STATUS="ok"
          log "Resolved ${asset_total} GitHub release assets for ${RELEASE_TAG} (release id ${GITHUB_RELEASE_ID})"
          return 0
        fi
        rm -rf "$pages_dir"
      fi
    fi

    if [ "$status" = "403" ] || [ "$status" = "429" ]; then
      local rl_rem=""
      if [ -f "$hdr_tmp" ]; then
        rl_rem=$(awk -F': ' 'tolower($1)=="x-ratelimit-remaining"{gsub(/\r/,"",$2); print $2}' "$hdr_tmp" | tail -n 1 || true)
      fi
      if [ "$rl_rem" = "0" ]; then
        rm -f "$body_tmp" "$hdr_tmp" "$page_tmp" "$GITHUB_ASSETS_FILE"
        log "ERROR: GitHub API rate limit exhausted (HTTP $status); set OPENBITFUN_GITHUB_TOKEN or retry later; keeping published mirror unchanged"
        return 1
      fi
    fi

    log "  Retry $attempt/$MAX_RETRIES for GitHub release asset metadata (HTTP $status)"
    sleep "$RETRY_DELAY"
  done

  rm -f "$body_tmp" "$hdr_tmp" "$page_tmp" "$GITHUB_ASSETS_FILE"
  log "ERROR: GitHub release asset metadata is unavailable; keeping the published mirror unchanged"
  return 1
}

# Check whether a named asset is present in $GITHUB_ASSETS_FILE (even if still
# uploading), so a 404 during upload or CDN propagation is retried rather than
# mistaken for a permanently absent optional manifest.
release_mentions_asset() {
  local filename="$1"
  [ -n "${GITHUB_ASSETS_FILE:-}" ] && [ -f "$GITHUB_ASSETS_FILE" ] || return 1
  "$PYTHON" - "$GITHUB_ASSETS_FILE" "$filename" <<'PY'
import json, sys
assets_path, filename = sys.argv[1:]
with open(assets_path, encoding="utf-8") as f:
    assets = json.load(f)
raise SystemExit(0 if any(a.get("name") == filename for a in assets) else 1)
PY
}

# Check whether a named asset is present as uploaded in $GITHUB_ASSETS_FILE.
release_has_uploaded_asset() {
  local filename="$1"
  [ -n "${GITHUB_ASSETS_FILE:-}" ] && [ -f "$GITHUB_ASSETS_FILE" ] || return 1
  "$PYTHON" - "$GITHUB_ASSETS_FILE" "$filename" "$RELEASE_ASSET_BASE_URL" <<'PY'
import json, sys
assets_path, filename, release_base = sys.argv[1:]
with open(assets_path, encoding="utf-8") as f:
    assets = json.load(f)
matches = [a for a in assets if a.get("name") == filename]
if len(matches) != 1:
    raise SystemExit(1)
a = matches[0]
if a.get("state") != "uploaded":
    raise SystemExit(1)
if release_base and (a.get("browser_download_url") or "").rsplit("/", 1)[0] != release_base:
    raise SystemExit(1)
PY
}

# Validate a downloaded file's size and SHA-256 against the GitHub release
# metadata snapshot in $GITHUB_ASSETS_FILE.
validate_downloaded_asset() {
  local path="$1"
  local filename="$2"
  [ -n "${GITHUB_ASSETS_FILE:-}" ] && [ -f "$GITHUB_ASSETS_FILE" ] || return 0
  "$PYTHON" - "$GITHUB_ASSETS_FILE" "$path" "$filename" "$RELEASE_ASSET_BASE_URL" <<'PY'
import hashlib, json, os, sys

def sha256_file(p):
    h = hashlib.sha256()
    with open(p, "rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()

assets_path, path, filename, release_base = sys.argv[1:]
with open(assets_path, encoding="utf-8") as f:
    assets = json.load(f)
matches = [a for a in assets if a.get("name") == filename]
if len(matches) != 1:
    raise SystemExit(f"expected one GitHub asset named {filename}, got {len(matches)}")
asset = matches[0]
if asset.get("state") != "uploaded":
    raise SystemExit(f"release asset is still uploading: {filename}")
if release_base and (asset.get("browser_download_url") or "").rsplit("/", 1)[0] != release_base:
    raise SystemExit(f"asset does not belong to the pinned release: {filename}")
actual_size = os.path.getsize(path)
if actual_size != asset.get("size"):
    raise SystemExit(f"size mismatch for {filename}: expected {asset.get('size')}, got {actual_size}")
expected = asset.get("digest") or ""
if expected.startswith("sha256:"):
    actual = f"sha256:{sha256_file(path)}"
    if actual != expected:
        raise SystemExit(f"SHA-256 mismatch for {filename}: expected {expected}, got {actual}")
PY
}

# Decide whether an asset needs to be downloaded ("REFRESH") or is already
# verified and current ("UNCHANGED"). Exits non-zero on metadata errors
# (missing asset, still uploading, release mismatch) so callers abort cleanly
# instead of treating errors as unchanged.
asset_refresh_status() {
  local url="$1"
  local filename
  filename="${url##*/}"
  [ -n "$filename" ] && [ "$filename" != "$url" ] || {
    log "ERROR: Invalid release asset URL: $url"
    return 1
  }
  if [ -n "${RELEASE_ASSET_BASE_URL:-}" ] && [ "${url%/*}" != "$RELEASE_ASSET_BASE_URL" ]; then
    log "ERROR: Asset URL does not belong to pinned release: $url"
    return 1
  fi
  if [ -z "${GITHUB_ASSETS_FILE:-}" ] || [ ! -f "$GITHUB_ASSETS_FILE" ]; then
    if [ "$MIRROR_REFRESH_ALL" = "1" ] || [ ! -f "${VERSION_DIR}/${filename}" ]; then
      printf 'REFRESH\n'
    else
      printf 'UNCHANGED\n'
    fi
    return 0
  fi

  "$PYTHON" - \
    "$GITHUB_ASSETS_FILE" \
    "$VERSION_DIR" \
    "$MIRROR_STATE_FILENAME" \
    "$filename" \
    "$RELEASE_ASSET_BASE_URL" \
    "${GITHUB_RELEASE_ID:-}" \
    "${ASSET_STAGE_DIR:-}" \
    "$MIRROR_REFRESH_ALL" \
    "${REFRESHED_ASSET_NAMES:-}" <<'PY'
import hashlib, json, os, sys

def sha256_file(p):
    h = hashlib.sha256()
    with open(p, "rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            h.update(chunk)
    return "sha256:" + h.hexdigest()

(
    assets_path,
    version_dir,
    state_name,
    filename,
    release_base,
    release_id_raw,
    stage_dir,
    force_refresh,
    refreshed_raw,
) = sys.argv[1:]

with open(assets_path, encoding="utf-8") as f:
    assets = json.load(f)

matches = [a for a in assets if a.get("name") == filename]
if len(matches) != 1:
    raise SystemExit(f"expected one GitHub asset named {filename}, got {len(matches)}")
asset = matches[0]
if asset.get("state") != "uploaded":
    raise SystemExit(f"release asset is still uploading: {filename}")
if release_base and (asset.get("browser_download_url") or "").rsplit("/", 1)[0] != release_base:
    raise SystemExit(f"asset does not belong to the pinned release: {filename}")

expected_size = asset.get("size")
expected_digest = asset.get("digest") or ""
has_sha256 = expected_digest.startswith("sha256:")
release_id = int(release_id_raw) if release_id_raw.isdigit() else None
refreshed = {n for n in refreshed_raw.split("\n") if n}

# If already downloaded and validated earlier in this same run (e.g. duplicate
# platform entries, Linux tarballs shared between platforms and manual_installers,
# or macOS CLI archives), do not download it twice.
if stage_dir:
    staged_path = os.path.join(stage_dir, filename)
    if os.path.isfile(staged_path) and os.path.getsize(staged_path) == expected_size:
        print("UNCHANGED")
        raise SystemExit(0)

local_path = os.path.join(version_dir, filename)
if filename in refreshed and os.path.isfile(local_path) and os.path.getsize(local_path) == expected_size:
    print("UNCHANGED")
    raise SystemExit(0)

if force_refresh == "1":
    print("REFRESH")
    raise SystemExit(0)

if not os.path.isfile(local_path):
    print("REFRESH")
    raise SystemExit(0)

st = os.stat(local_path)
if st.st_size != expected_size:
    print("REFRESH")
    raise SystemExit(0)

state = None
try:
    with open(os.path.join(version_dir, state_name), encoding="utf-8") as f:
        loaded = json.load(f)
    if isinstance(loaded, dict) and loaded.get("schemaVersion") == 1:
        state = loaded
except (FileNotFoundError, ValueError, TypeError, OSError):
    state = None

prev_release_id = state.get("release", {}).get("id") if state else None
prev = state.get("assets", {}).get(filename) if state else None
upstream_matches_state = (
    isinstance(prev, dict)
    and release_id is not None
    and prev_release_id == release_id
    and prev.get("id") == asset.get("id")
    and prev.get("size") == expected_size
    and prev.get("updated_at") == asset.get("updated_at")
    and (prev.get("digest") or "") == expected_digest
)

if upstream_matches_state:
    if prev.get("local_size") == st.st_size and prev.get("local_mtime_ns") == st.st_mtime_ns:
        print("UNCHANGED")
        raise SystemExit(0)
    target_hash = expected_digest if has_sha256 else (prev.get("local_sha256") or "")
    if target_hash.startswith("sha256:") and sha256_file(local_path) == target_hash:
        print("UNCHANGED")
        raise SystemExit(0)
    print("REFRESH")
    raise SystemExit(0)

# Upstream metadata changed (in-place asset replacement, release deleted and
# recreated under the same tag, or first run migrating a pre-state mirror).
# If GitHub provides a SHA-256 digest and local bytes already match it exactly,
# adopt the existing file without re-downloading; otherwise refresh.
if has_sha256:
    if sha256_file(local_path) == expected_digest:
        print("UNCHANGED")
    else:
        print("REFRESH")
    raise SystemExit(0)

print("REFRESH")
PY
}

# Remove assets previously owned by this script for $VERSION that are no longer
# referenced by the current release, while preserving manifests, state, and any
# assets still referenced by live root CLI/Linux manifests for this version.
prune_unreferenced_assets() {
  if [ "$INCOMPLETE_OPTIONAL_SYNC" != "0" ]; then
    log "Skipping unreferenced asset cleanup because an optional manifest sync was incomplete"
    return 0
  fi
  "$PYTHON" - \
    "$WEBSITE_RELEASE_DIR" \
    "$VERSION_DIR" \
    "$MIRROR_STATE_FILENAME" \
    "$VERSION" \
    "$WEBSITE_DOWNLOADS_MANIFEST" \
    "${MIRRORED_ASSET_NAMES:-}" <<'PY'
import json, os, sys

release_dir, version_dir, state_name, version, downloads_manifest, selected_raw = sys.argv[1:]
selected = {n for n in selected_raw.split("\n") if n}
protected = {
    "latest-v1.json",
    "linux-binaries-v1.json",
    "cli-binaries-v1.json",
    downloads_manifest,
    state_name,
}

for mname in ("linux-binaries-v1.json", "cli-binaries-v1.json"):
    mpath = os.path.join(release_dir, mname)
    if not os.path.isfile(mpath):
        continue
    try:
        with open(mpath, encoding="utf-8") as f:
            mdata = json.load(f)
    except (ValueError, TypeError, OSError):
        continue
    if mdata.get("version") != version:
        continue
    for platform in mdata.get("platforms", {}).values():
        if not isinstance(platform, dict):
            continue
        for product in ("cli", "relay"):
            entry = platform.get(product)
            if not isinstance(entry, dict):
                continue
            for key in ("url", "sha256Url", "sha256SigUrl", "sigUrl"):
                url = entry.get(key)
                if isinstance(url, str) and url:
                    protected.add(url.rsplit("/", 1)[-1])

try:
    with open(os.path.join(version_dir, state_name), encoding="utf-8") as f:
        state = json.load(f)
    owned = set(state.get("assets", {}).keys()) if isinstance(state, dict) else set()
except (FileNotFoundError, ValueError, TypeError, OSError):
    owned = set()

for name in sorted(owned - selected - protected):
    path = os.path.join(version_dir, name)
    if os.path.isfile(path):
        os.remove(path)
        print(f"Removed release asset no longer published upstream: {name}")
PY
}

# Persist per-version mirror state atomically only after all required downloads,
# metadata validations, and checksum verifications succeed.
save_mirror_state() {
  [ -n "${GITHUB_ASSETS_FILE:-}" ] && [ -f "$GITHUB_ASSETS_FILE" ] || return 0
  "$PYTHON" - \
    "$GITHUB_ASSETS_FILE" \
    "$VERSION_DIR" \
    "$MIRROR_STATE_FILENAME" \
    "$VERSION" \
    "$RELEASE_TAG" \
    "$RELEASE_ASSET_BASE_URL" \
    "${GITHUB_RELEASE_ID:-}" \
    "${GITHUB_RELEASE_ETAG:-}" \
    "$INCOMPLETE_OPTIONAL_SYNC" \
    "$LATEST_JSON_SHA256" \
    "$LINUX_MANIFEST_PRESENT" \
    "$LINUX_MANIFEST_SHA256" \
    "$CLI_MANIFEST_PRESENT" \
    "$CLI_MANIFEST_SHA256" \
    "${MIRRORED_ASSET_NAMES:-}" \
    "${REFRESHED_ASSET_NAMES:-}" <<'PY'
import hashlib, json, os, sys

def sha256_file(p):
    h = hashlib.sha256()
    with open(p, "rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            h.update(chunk)
    return "sha256:" + h.hexdigest()

(
    assets_path,
    version_dir,
    state_name,
    version,
    tag,
    release_base,
    release_id_raw,
    etag,
    incomplete_optional,
    latest_sha,
    linux_present,
    linux_sha,
    cli_present,
    cli_sha,
    selected_raw,
    refreshed_raw,
) = sys.argv[1:]

with open(assets_path, encoding="utf-8") as f:
    assets = json.load(f)

selected = {n for n in selected_raw.split("\n") if n}
refreshed = {n for n in refreshed_raw.split("\n") if n}
release_id = int(release_id_raw) if release_id_raw.isdigit() else None

prev_assets = {}
prev_release_id = None
try:
    with open(os.path.join(version_dir, state_name), encoding="utf-8") as f:
        old = json.load(f)
    if isinstance(old, dict) and old.get("schemaVersion") == 1:
        prev_release_id = old.get("release", {}).get("id")
        if isinstance(old.get("assets"), dict):
            prev_assets = old["assets"]
except (FileNotFoundError, ValueError, TypeError, OSError):
    pass

by_name = {a.get("name"): a for a in assets}
recorded_assets = {}

for name in sorted(selected):
    asset = by_name.get(name)
    if asset is None:
        raise SystemExit(f"refusing to record asset absent from GitHub release: {name}")
    if asset.get("state") != "uploaded":
        raise SystemExit(f"asset is not uploaded: {name}")
    path = os.path.join(version_dir, name)
    if not os.path.isfile(path):
        raise SystemExit(f"refusing to record an asset missing from the mirror: {name}")
    st = os.stat(path)
    expected_size = asset.get("size")
    if st.st_size != expected_size:
        raise SystemExit(f"refusing to record an asset with the wrong size: {name}")

    expected_digest = asset.get("digest") or ""
    has_sha256 = expected_digest.startswith("sha256:")
    prev = prev_assets.get(name) if isinstance(prev_assets.get(name), dict) else None
    same_local_file = (
        name not in refreshed
        and prev is not None
        and prev_release_id == release_id
        and prev.get("id") == asset.get("id")
        and prev.get("size") == expected_size
        and prev.get("updated_at") == asset.get("updated_at")
        and (prev.get("digest") or "") == expected_digest
        and prev.get("local_size") == st.st_size
        and prev.get("local_mtime_ns") == st.st_mtime_ns
        and isinstance(prev.get("local_sha256"), str)
        and prev["local_sha256"].startswith("sha256:")
    )

    if same_local_file:
        local_sha = prev["local_sha256"]
    else:
        local_sha = sha256_file(path)
        if has_sha256 and local_sha != expected_digest:
            raise SystemExit(f"refusing to record an asset with the wrong SHA-256: {name}")

    recorded_assets[name] = {
        "id": asset.get("id"),
        "size": expected_size,
        "updated_at": asset.get("updated_at"),
        "digest": asset.get("digest"),
        "local_size": st.st_size,
        "local_mtime_ns": st.st_mtime_ns,
        "local_sha256": local_sha,
    }

state = {
    "schemaVersion": 1,
    "version": version,
    "release": {
        "id": release_id,
        "tag": tag,
        "baseUrl": release_base,
        # Do not cache ETag when an optional manifest failed transiently so the
        # next interval retries instead of taking the 304 fast-path.
        "etag": None if incomplete_optional == "1" else (etag or None),
    },
    "manifests": {
        "latest-v1.json": {
            "present": True,
            "upstream_sha256": latest_sha,
        },
        "linux-binaries-v1.json": {
            "present": linux_present == "1",
            "upstream_sha256": linux_sha if linux_present == "1" else "",
        },
        "cli-binaries-v1.json": {
            "present": cli_present == "1",
            "upstream_sha256": cli_sha if cli_present == "1" else "",
        },
    },
    "assets": recorded_assets,
}

temporary = os.path.join(version_dir, state_name + ".part")
with open(temporary, "w", encoding="utf-8") as f:
    json.dump(state, f, indent=2, sort_keys=True)
    f.write("\n")
os.replace(temporary, os.path.join(version_dir, state_name))
PY
}

# Download and validate an asset against GitHub release metadata. When
# ASSET_STAGE_DIR is active, validated files are staged there and atomically
# moved into VERSION_DIR together once the whole group passes verification,
# ensuring a partial failure never leaves live binaries out of sync with
# sidecars or manifests.
download_asset() {
  local url="$1"
  local dest="$2"
  local filename status target_dest tmp ok attempt
  filename="$(basename "$dest")"
  status="$(asset_refresh_status "$url")" || {
    log "ERROR: Failed to verify release asset metadata for $filename"
    return 1
  }
  if [ "$status" = "UNCHANGED" ]; then
    log "  Unchanged: $filename"
    return 0
  elif [ "$status" != "REFRESH" ]; then
    log "ERROR: Unexpected refresh status '${status}' for $filename"
    return 1
  fi

  if [ -n "${ASSET_STAGE_DIR:-}" ]; then
    target_dest="${ASSET_STAGE_DIR}/${filename}"
  else
    target_dest="$dest"
  fi
  tmp="${target_dest}.part"
  ok=0
  for attempt in $(seq 1 "$MAX_RETRIES"); do
    rm -f "$tmp"
    if curl -fsSL \
        --connect-timeout "$CONNECT_TIMEOUT" \
        --max-time "$MAX_TIME" \
        -o "$tmp" "$url"; then
      if validate_downloaded_asset "$tmp" "$filename"; then
        mv "$tmp" "$target_dest"
        ok=1
        break
      fi
      log "  Downloaded asset failed GitHub metadata validation: $filename"
    fi
    log "  Retry $attempt/$MAX_RETRIES for $filename"
    sleep "$RETRY_DELAY"
  done
  if [ "$ok" -ne 1 ]; then
    rm -f "$tmp"
    log "ERROR: Failed to download and validate $filename after $MAX_RETRIES attempts; keeping the previous mirror file"
    return 1
  fi
}

# Publish a root manifest without exposing a partially copied JSON file to
# Nginx. The flock around the full sync guarantees one writer, and rename is
# atomic because the temporary file lives beside its destination.
publish_file_atomically() {
  local source="$1"
  local dest="$2"
  local tmp="${dest}.part"
  cp "$source" "$tmp"
  mv "$tmp" "$dest"
}

# Mirror the Windows website download: Inno Setup, or the custom Tauri
# installer for an older release.
# RELEASE_ASSET_BASE_URL is derived from latest-v1.json rather than from
# /releases/latest/download so the installer and setup package cannot come from
# different releases while GitHub is advancing the latest-release pointer.
windows_installer_metadata() {
  printf '%s' "$1" | "$PYTHON" -c "
import json, sys
data = json.load(sys.stdin)
entry = data.get('platforms', {}).get('windows-x86_64-nsh', {}).get('setup') or data.get('manual_installers', {}).get('windows-x86_64')
if entry:
    print(entry['url'])
    print(entry.get('signature_url', entry['url'] + '.sig'))
"
}

mirror_windows_installer() {
  local installer_url signature_url metadata
  installer_url="${WINDOWS_INSTALLER_URL:-${RELEASE_ASSET_BASE_URL}/${WINDOWS_INSTALLER_FILENAME}}"
  signature_url="${WINDOWS_INSTALLER_SIGNATURE_URL:-${installer_url}.sig}"

  if [ -n "${LATEST_JSON:-}" ]; then
    metadata=$(windows_installer_metadata "$LATEST_JSON")
    if [ -n "$metadata" ]; then
      installer_url=$(printf '%s\n' "$metadata" | sed -n '1p')
      signature_url=$(printf '%s\n' "$metadata" | sed -n '2p')
      if [ "${installer_url%/*}" != "$RELEASE_ASSET_BASE_URL" ]; then
        log "ERROR: Manual installer URL does not belong to the updater release: $installer_url"
        return 1
      fi
      if [ "$signature_url" != "${installer_url}.sig" ]; then
        log "ERROR: Manual installer signature URL does not match the installer URL"
        return 1
      fi
      WINDOWS_INSTALLER_FILENAME="${installer_url##*/}"
    fi
  fi

  log "  Mirroring website Windows installer: ${WINDOWS_INSTALLER_FILENAME}"
  download_asset \
    "$installer_url" \
    "${VERSION_DIR}/${WINDOWS_INSTALLER_FILENAME}" || exit 1
  register_mirrored_asset "${WINDOWS_INSTALLER_FILENAME}"
  download_asset \
    "$signature_url" \
    "${VERSION_DIR}/${WINDOWS_INSTALLER_FILENAME}.sig" || exit 1
  register_mirrored_asset "${WINDOWS_INSTALLER_FILENAME}.sig"
}

# Build a website-only manifest from the already rewritten updater manifest.
# Every declared manual_installers entry replaces (or, for Windows and Linux
# native packages without an updater entry, adds) that platform's download;
# the rest keep the updater URL. The updater manifest is untouched.
write_website_download_manifest() {
  local output="${VERSION_DIR}/${WEBSITE_DOWNLOADS_MANIFEST}"
  local output_tmp="${output}.part"

  "$PYTHON" - \
    "${VERSION_DIR}/latest-v1.json" \
    "$output_tmp" \
    "$OPENBITFUN_BASE_URL" \
    "$WINDOWS_INSTALLER_FILENAME" <<'PY'
import json, sys

source, dest, base, windows_installer = sys.argv[1:]
with open(source, encoding="utf-8") as f:
    updater = json.load(f)

version = updater["version"]
version_base = f"{base}/{version}"
platforms = {}
for target, entry in updater.get("platforms", {}).items():
    url = entry.get("url")
    # `<os>-<arch>-nsh` keys are the native in-app update packages, already
    # offered through their `<os>-<arch>` twin; they are not website downloads.
    if url and not target.endswith("-nsh"):
        platforms[target] = {"url": url}

# Native desktop releases declare every website download, including Windows
# and Linux packages that have no updater entry, as a manual installer.
for target, manual in updater.get("manual_installers", {}).items():
    platforms[target] = {
        "url": manual["url"],
        "signatureUrl": manual.get("signature_url", manual["url"] + ".sig"),
    }

# Releases that carried both Windows packages exposed the ZIP as the manual
# download. Prefer their signed Installer as well when rebuilding downloads.json.
setup = updater.get("platforms", {}).get("windows-x86_64-nsh", {}).get("setup")
if setup:
    platforms["windows-x86_64"] = {"url": setup["url"], "signatureUrl": setup["url"] + ".sig"}

# Older Tauri manifests listed the Windows updater package without a declared
# manual installer; the website then offers the mirrored custom installer.
windows = platforms.get("windows-x86_64")
if windows is not None and "signatureUrl" not in windows:
    windows["url"] = f"{version_base}/{windows_installer}"
    windows["signatureUrl"] = f"{version_base}/{windows_installer}.sig"
if "windows-x86_64" not in platforms:
    raise SystemExit("latest-v1.json declares no Windows download")

# What the website tells the person downloading (additive fields of schema 1):
# `format` and `kind` ("installer" runs a setup; "archive" is extracted and its
# `entry` started in place: Linux tarballs and older Windows ZIPs;
# "update-package" is an in-app update archive).
def describe(url):
    name = url.rsplit("/", 1)[-1]
    lower = name.lower()
    if lower.endswith(".dmg"):
        return {"fileName": name, "format": "dmg", "kind": "installer"}
    if lower.endswith(".exe"):
        return {"fileName": name, "format": "exe", "kind": "installer"}
    if lower.endswith("-windows.zip"):
        root = name.split("-nsh_", 1)[0]
        return {"fileName": name, "format": "zip", "kind": "archive", "entry": f"{root}/openbitfun-desktop.exe"}
    if lower.endswith(("-linux.tar.gz", "-linux-x64.tar.gz", "-linux-arm64.tar.gz")):
        root = name.split("-nsh_", 1)[0].split("-Desktop-", 1)[0]
        return {"fileName": name, "format": "tar.gz", "kind": "archive", "entry": f"{root}/openbitfun-nsh"}
    if lower.endswith(".app.tar.gz"):
        return {"fileName": name, "format": "app.tar.gz", "kind": "update-package"}
    for suffix in (".appimage", ".deb", ".rpm", ".zip", ".tar.gz"):
        if lower.endswith(suffix):
            return {"fileName": name, "format": suffix[1:], "kind": "installer" if suffix in (".appimage", ".deb", ".rpm") else "archive"}
    return {"fileName": name}

for entry in platforms.values():
    entry.update(describe(entry["url"]))

website = {
    "schemaVersion": 1,
    "version": version,
    "platforms": platforms,
}
for optional_key in ("notes", "pub_date"):
    if optional_key in updater:
        website[optional_key] = updater[optional_key]

with open(dest, "w", encoding="utf-8") as f:
    json.dump(website, f, indent=2)
    f.write("\n")
PY
  mv "$output_tmp" "$output"
  log "Saved ${output}"
}

# Check the mirrored Linux/CLI archives against the `.sha256` sidecars mirrored
# with them. Reads the filename list on stdin, one per line.
#
# Scoped to the manifest's own assets rather than globbing `*.sha256`: the same
# directory also holds the Desktop packages, whose sidecars this script does not
# own and must not assume the format of.
#
# When ASSET_STAGE_DIR is active, checks the effective staged-or-live files so
# a mismatch aborts cleanly before any live file in VERSION_DIR is overwritten.
verify_mirrored_checksums() {
  local filename sidecar archive expected actual failed=0
  while IFS= read -r filename; do
    [ -n "$filename" ] || continue
    case "$filename" in
      *.sha256) ;;
      *) continue ;;
    esac
    sidecar="$(resolve_effective_asset_path "$filename")"
    archive="$(resolve_effective_asset_path "${filename%.sha256}")"
    if [ ! -f "$sidecar" ] || [ ! -f "$archive" ]; then
      continue
    fi
    expected="$(awk '{print tolower($1); exit}' "$sidecar")"
    actual="$(sha256sum "$archive" | awk '{print tolower($1)}')"
    if [ -z "$expected" ] || [ "$expected" != "$actual" ]; then
      log "ERROR: checksum mismatch for $(basename "$archive"): expected ${expected:-<empty>}, got $actual"
      if [ -n "${ASSET_STAGE_DIR:-}" ] && [ -f "${ASSET_STAGE_DIR}/${filename%.sha256}" ]; then
        rm -f "${ASSET_STAGE_DIR}/${filename%.sha256}"
      elif [ -z "${ASSET_STAGE_DIR:-}" ]; then
        rm -f "$archive"
      fi
      failed=1
    fi
  done
  if [ "$failed" -ne 0 ]; then
    log "ERROR: refusing to publish a manifest for unverified assets"
    return 1
  fi
  return 0
}

# Fetch linux-binaries-v1.json into $LINUX_MANIFEST_TMP, retrying transient
# failures. Sets LINUX_MANIFEST_STATE to one of:
#   ok        — downloaded
#   missing   — GitHub answered 404: the release genuinely has no manifest
#   unhealthy — network/5xx: unknown, so callers must keep the published mirror
fetch_linux_manifest() {
  local attempt status
  LINUX_MANIFEST_STATE="unhealthy"
  for attempt in $(seq 1 "$MAX_RETRIES"); do
    status="$(curl -sSL \
      --connect-timeout "$CONNECT_TIMEOUT" \
      --max-time "$MAX_TIME" \
      -o "$LINUX_MANIFEST_TMP" \
      -w '%{http_code}' \
      "$GITHUB_LINUX_BINARIES_URL" || echo "000")"
    if [ "$status" = "200" ]; then
      LINUX_MANIFEST_STATE="ok"
      return 0
    fi
    rm -f "$LINUX_MANIFEST_TMP"
    if [ "$status" = "404" ]; then
      if release_mentions_asset "linux-binaries-v1.json"; then
        log "  Retry $attempt/$MAX_RETRIES for linux-binaries-v1.json (HTTP 404 despite GitHub API listing it)"
        sleep "$RETRY_DELAY"
        continue
      fi
      LINUX_MANIFEST_STATE="missing"
      return 0
    fi
    log "  Retry $attempt/$MAX_RETRIES for linux-binaries-v1.json (HTTP $status)"
    sleep "$RETRY_DELAY"
  done
  return 0
}

# Mirror the CLI + Relay manifest and every asset it references.
#
# Runs BEFORE the Desktop packages on purpose. Desktop assets are ~700 MB per
# release; mirroring those first meant the window in which openbitfun advertised
# a release whose CLI/Relay bytes it could not yet serve was however long that
# took, not the 10-minute cron interval. These four archives are small, so
# publishing them first collapses that window to a couple of minutes.
mirror_linux_binaries() {
  LINUX_MANIFEST_TMP="${VERSION_DIR}/linux-binaries.github.json.part"
  LINUX_MANIFEST_STATE="missing"
  LINUX_MANIFEST_PRESENT=0
  LINUX_MANIFEST_SHA256=""
  fetch_linux_manifest
  if [ "$LINUX_MANIFEST_STATE" = "ok" ]; then
    if ! validate_downloaded_asset "$LINUX_MANIFEST_TMP" "linux-binaries-v1.json"; then
      log "ERROR: linux-binaries-v1.json failed GitHub metadata validation; keeping published mirror unchanged"
      rm -f "$LINUX_MANIFEST_TMP"
      exit 1
    fi
    LINUX_VERSION=$("$PYTHON" -c \
      "import json,sys;print(json.load(open(sys.argv[1], encoding='utf-8'))['version'])" \
      "$LINUX_MANIFEST_TMP")
    if [ "$LINUX_VERSION" != "$VERSION" ]; then
      log "ERROR: Linux manifest version $LINUX_VERSION does not match Desktop version $VERSION"
      rm -f "$LINUX_MANIFEST_TMP"
      exit 1
    fi

    LINUX_ASSET_LIST=$("$PYTHON" - "$LINUX_MANIFEST_TMP" "${RELEASE_ASSET_BASE_URL:-}" <<'PY'
import json, sys
path, release_base = sys.argv[1:]
with open(path, encoding="utf-8") as f:
    data = json.load(f)
seen = set()
for platform in data.get("platforms", {}).values():
    for product in ("cli", "relay"):
        entry = platform.get(product, {})
        # Signatures too: without them the mirrored copy cannot be verified as
        # anything stronger than "not corrupted in transit".
        for key in ("url", "sha256Url", "sha256SigUrl", "sigUrl"):
            url = entry.get(key)
            if not url:
                continue
            if release_base and url.rsplit("/", 1)[0] != release_base:
                raise SystemExit(f"Linux binary asset URL does not belong to pinned release: {url}")
            filename = url.rsplit("/", 1)[-1]
            if filename not in seen:
                seen.add(filename)
                print(f"{url}\t{filename}")
PY
)
    begin_asset_stage
    while IFS=$'\t' read -r url filename; do
      [ -z "$url" ] && continue
      log "  Mirroring Linux binary asset: $filename"
      download_asset "$url" "${VERSION_DIR}/${filename}" || exit 1
      register_mirrored_asset "$filename"
    done <<< "$LINUX_ASSET_LIST"

    # Verify before committing staged assets or publishing the manifest.
    cut -f2 <<< "$LINUX_ASSET_LIST" | verify_mirrored_checksums || exit 1
    commit_staged_assets

    LINUX_MANIFEST_SHA256="$(sha256sum "$LINUX_MANIFEST_TMP" | awk '{print $1}')"
    LINUX_MANIFEST_PRESENT=1

    local rewritten_tmp="${VERSION_DIR}/linux-binaries-v1.json.part"
    "$PYTHON" - "$LINUX_MANIFEST_TMP" "$rewritten_tmp" \
      "$OPENBITFUN_BASE_URL" <<'PY'
import json, sys
source, dest, base = sys.argv[1:]
with open(source, encoding="utf-8") as f:
    data = json.load(f)
version_base = f"{base}/{data['version']}"
for platform in data.get("platforms", {}).values():
    for product in ("cli", "relay"):
        entry = platform.get(product, {})
        for key in ("url", "sha256Url", "sha256SigUrl", "sigUrl"):
            if entry.get(key):
                entry[key] = f"{version_base}/{entry[key].rsplit('/', 1)[-1]}"
with open(dest, "w", encoding="utf-8") as f:
    json.dump(data, f, indent=2)
    f.write("\n")
PY
    mv "$rewritten_tmp" "${VERSION_DIR}/linux-binaries-v1.json"
    rm -f "$LINUX_MANIFEST_TMP"
    publish_file_atomically \
      "${VERSION_DIR}/linux-binaries-v1.json" \
      "${WEBSITE_RELEASE_DIR}/linux-binaries-v1.json"
    log "Updated ${WEBSITE_RELEASE_DIR}/linux-binaries-v1.json"
  elif [ "$LINUX_MANIFEST_STATE" = "missing" ]; then
    rm -f "${WEBSITE_RELEASE_DIR}/linux-binaries-v1.json" "${VERSION_DIR}/linux-binaries-v1.json"
    log "Linux binaries manifest is not present in the latest release yet; Desktop mirror only."
  else
    # Transient failure. Keep whatever is already published: CLI self-update
    # falls back to this file, so a single flaky run must not take it offline
    # for the next 10 minutes.
    INCOMPLETE_OPTIONAL_SYNC=1
    log "WARN: Linux binaries manifest unreachable this run; keeping the published mirror."
  fi
}

# Mirror the standalone macOS and Windows CLI manifest (`cli-binaries-v1.json`)
# and every archive/checksum/signature it references.
#
# Older releases published these files asynchronously. Retry a missing
# manifest on the next cron run, including when the desktop version is unchanged.
fetch_cli_manifest() {
  local attempt status
  CLI_MANIFEST_STATE="unhealthy"
  for attempt in $(seq 1 "$MAX_RETRIES"); do
    status="$(curl -sSL \
      --connect-timeout "$CONNECT_TIMEOUT" \
      --max-time "$MAX_TIME" \
      -o "$CLI_MANIFEST_TMP" \
      -w '%{http_code}' \
      "$GITHUB_CLI_BINARIES_URL" || echo "000")"
    if [ "$status" = "200" ]; then
      CLI_MANIFEST_STATE="ok"
      return 0
    fi
    rm -f "$CLI_MANIFEST_TMP"
    if [ "$status" = "404" ]; then
      if release_mentions_asset "cli-binaries-v1.json"; then
        log "  Retry $attempt/$MAX_RETRIES for cli-binaries-v1.json (HTTP 404 despite GitHub API listing it)"
        sleep "$RETRY_DELAY"
        continue
      fi
      CLI_MANIFEST_STATE="missing"
      return 0
    fi
    log "  Retry $attempt/$MAX_RETRIES for cli-binaries-v1.json (HTTP $status)"
    sleep "$RETRY_DELAY"
  done
  return 0
}

mirror_cli_binaries() {
  CLI_MANIFEST_TMP="${VERSION_DIR}/cli-binaries.github.json.part"
  CLI_MANIFEST_STATE="missing"
  CLI_MANIFEST_PRESENT=0
  CLI_MANIFEST_SHA256=""
  fetch_cli_manifest
  if [ "$CLI_MANIFEST_STATE" = "ok" ]; then
    if ! validate_downloaded_asset "$CLI_MANIFEST_TMP" "cli-binaries-v1.json"; then
      log "ERROR: cli-binaries-v1.json failed GitHub metadata validation; keeping published mirror unchanged"
      rm -f "$CLI_MANIFEST_TMP"
      exit 1
    fi
    CLI_VERSION=$("$PYTHON" -c \
      "import json,sys;print(json.load(open(sys.argv[1], encoding='utf-8'))['version'])" \
      "$CLI_MANIFEST_TMP")
    if [ "$CLI_VERSION" != "$VERSION" ]; then
      log "ERROR: CLI manifest version $CLI_VERSION does not match Desktop version $VERSION"
      rm -f "$CLI_MANIFEST_TMP"
      exit 1
    fi

    CLI_ASSET_LIST=$("$PYTHON" - "$CLI_MANIFEST_TMP" "${RELEASE_ASSET_BASE_URL:-}" <<'PY'
import json, sys
path, release_base = sys.argv[1:]
with open(path, encoding="utf-8") as f:
    data = json.load(f)
seen = set()
for platform in data.get("platforms", {}).values():
    entry = platform.get("cli", {})
    for key in ("url", "sha256Url", "sha256SigUrl", "sigUrl"):
        url = entry.get(key)
        if not url:
            continue
        if release_base and url.rsplit("/", 1)[0] != release_base:
            raise SystemExit(f"CLI binary asset URL does not belong to pinned release: {url}")
        filename = url.rsplit("/", 1)[-1]
        if filename not in seen:
            seen.add(filename)
            print(f"{url}\t{filename}")
PY
)
    begin_asset_stage
    while IFS=$'\t' read -r url filename; do
      [ -z "$url" ] && continue
      log "  Mirroring CLI binary asset: $filename"
      download_asset "$url" "${VERSION_DIR}/${filename}" || exit 1
      register_mirrored_asset "$filename"
    done <<< "$CLI_ASSET_LIST"

    cut -f2 <<< "$CLI_ASSET_LIST" | verify_mirrored_checksums || exit 1
    commit_staged_assets

    CLI_MANIFEST_SHA256="$(sha256sum "$CLI_MANIFEST_TMP" | awk '{print $1}')"
    CLI_MANIFEST_PRESENT=1

    local rewritten_tmp="${VERSION_DIR}/cli-binaries-v1.json.part"
    "$PYTHON" - "$CLI_MANIFEST_TMP" "$rewritten_tmp" \
      "$OPENBITFUN_BASE_URL" <<'PY'
import json, sys
source, dest, base = sys.argv[1:]
with open(source, encoding="utf-8") as f:
    data = json.load(f)
version_base = f"{base}/{data['version']}"
for platform in data.get("platforms", {}).values():
    entry = platform.get("cli", {})
    for key in ("url", "sha256Url", "sha256SigUrl", "sigUrl"):
        if entry.get(key):
            entry[key] = f"{version_base}/{entry[key].rsplit('/', 1)[-1]}"
with open(dest, "w", encoding="utf-8") as f:
    json.dump(data, f, indent=2)
    f.write("\n")
PY
    mv "$rewritten_tmp" "${VERSION_DIR}/cli-binaries-v1.json"
    rm -f "$CLI_MANIFEST_TMP"
    publish_file_atomically \
      "${VERSION_DIR}/cli-binaries-v1.json" \
      "${WEBSITE_RELEASE_DIR}/cli-binaries-v1.json"
    log "Updated ${WEBSITE_RELEASE_DIR}/cli-binaries-v1.json"
  elif [ "$CLI_MANIFEST_STATE" = "missing" ]; then
    log "CLI binaries manifest is not present in the latest release yet; keeping existing mirror."
  else
    INCOMPLETE_OPTIONAL_SYNC=1
    log "WARN: CLI binaries manifest unreachable this run; keeping the published mirror."
  fi
}

# Older releases without cli-binaries-v1.json used Rust target triples for
# macOS SSH Dispatch. Current releases list these files in their CLI manifest.
mirror_dispatch_macos_cli_archives() {
  local target filename base_url suffix ready failed checksum_list staged_names
  checksum_list=""
  staged_names=""
  begin_asset_stage
  for target in x86_64-apple-darwin aarch64-apple-darwin; do
    filename="openbitfun-cli-${VERSION}-${target}.tar.gz"
    base_url="${RELEASE_ASSET_BASE_URL}/${filename}"
    ready=1
    if [ -n "${GITHUB_ASSETS_FILE:-}" ] && [ -f "$GITHUB_ASSETS_FILE" ]; then
      for suffix in "" .sha256 .sha256.sig .sig; do
        if ! release_has_uploaded_asset "${filename}${suffix}"; then
          ready=0
          break
        fi
      done
    else
      for suffix in "" .sha256 .sha256.sig .sig; do
        if ! curl -fsSIL \
          --connect-timeout "$CONNECT_TIMEOUT" \
          --max-time "$MAX_TIME" \
          "${base_url}${suffix}" >/dev/null; then
          ready=0
          break
        fi
      done
    fi
    if [ "$ready" -ne 1 ]; then
      log "  macOS Dispatch CLI set is not complete yet: $filename"
      continue
    fi

    failed=0
    for suffix in "" .sha256 .sha256.sig .sig; do
      log "  Mirroring macOS Dispatch CLI asset: ${filename}${suffix}"
      if ! download_asset \
        "${base_url}${suffix}" \
        "${VERSION_DIR}/${filename}${suffix}"; then
        failed=1
        break
      fi
    done
    if [ "$failed" -ne 0 ]; then
      rm -f \
        "${ASSET_STAGE_DIR}/${filename}" \
        "${ASSET_STAGE_DIR}/${filename}.sha256" \
        "${ASSET_STAGE_DIR}/${filename}.sha256.sig" \
        "${ASSET_STAGE_DIR}/${filename}.sig"
      INCOMPLETE_OPTIONAL_SYNC=1
      log "WARN: incomplete macOS Dispatch CLI set discarded from staging; retrying next sync."
      continue
    fi
    for suffix in "" .sha256 .sha256.sig .sig; do
      staged_names="${staged_names}${filename}${suffix}"$'\n'
    done
    checksum_list="${checksum_list}${filename}.sha256"$'\n'
  done

  if [ -n "$checksum_list" ]; then
    printf '%s' "$checksum_list" | verify_mirrored_checksums || exit 1
  fi
  commit_staged_assets
  while IFS= read -r filename; do
    [ -n "$filename" ] || continue
    register_mirrored_asset "$filename"
  done <<< "$staged_names"
}

# ── Main ───────────────────────────────────────────────────────
main() {
  mkdir -p "$(dirname "$LOCK_FILE")"
  exec 9>"$LOCK_FILE"
  if command -v flock >/dev/null 2>&1 && ! flock -n 9; then
    log "Another release sync is still running; skipping this interval."
    exit 0
  fi

  RUN_WORK_DIR="$(mktemp -d)"
  trap cleanup_run_artifacts EXIT

  log "=== OpenBitFun ${RELEASE_CHANNEL} release sync started ==="

  mkdir -p "$WEBSITE_RELEASE_DIR"

  # 1. Fetch latest-v1.json from GitHub into a file (preserving exact bytes,
  #    including any trailing newline, for SHA-256 verification).
  log "Fetching latest-v1.json from GitHub..."
  LATEST_JSON_FILE="${RUN_WORK_DIR}/latest-v1.github.json"
  if ! curl -fsSL \
      --connect-timeout "$CONNECT_TIMEOUT" \
      --max-time "$MAX_TIME" \
      "$GITHUB_LATEST_JSON_URL" > "$LATEST_JSON_FILE"; then
    log "ERROR: Failed to fetch latest-v1.json from GitHub"
    exit 1
  fi
  LATEST_JSON="$(cat "$LATEST_JSON_FILE")"
  LATEST_JSON_SHA256="$(sha256sum "$LATEST_JSON_FILE" | awk '{print $1}')"

  # 2. Extract version and pinned release asset base URL
  VERSION=$("$PYTHON" -c \
    "import sys,json;print(json.load(open(sys.argv[1], encoding='utf-8'))['version'])" \
    "$LATEST_JSON_FILE") || {
    log "ERROR: Failed to parse version from latest-v1.json"
    exit 1
  }
  log "Latest version: $VERSION"

  PUBLISHED_VERSION=""
  if [ -f "${WEBSITE_RELEASE_DIR}/latest-v1.json" ]; then
    PUBLISHED_VERSION=$("$PYTHON" -c \
      "import json,sys;print(json.load(open(sys.argv[1], encoding='utf-8'))['version'])" \
      "${WEBSITE_RELEASE_DIR}/latest-v1.json") || PUBLISHED_VERSION=""
  fi

  # Resolve one immutable release directory for every artifact. Independent
  # latest/download requests can cross versions while a release is published.
  RELEASE_ASSET_BASE_URL=$("$PYTHON" - "$LATEST_JSON_FILE" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    data = json.load(f)
bases = {
    entry["url"].rsplit("/", 1)[0]
    for entry in data.get("platforms", {}).values()
    if isinstance(entry, dict) and entry.get("url")
}
if len(bases) != 1:
    raise SystemExit(f"expected one release asset base, got {sorted(bases)}")
print(bases.pop())
PY
  ) || {
    log "ERROR: Failed to resolve the release asset base from latest-v1.json"
    exit 1
  }
  RELEASE_TAG="${RELEASE_ASSET_BASE_URL##*/}"

  # 3. Ensure version directory exists and clean any leftover staging/part files
  #    from an earlier hard-killed run (safe because we hold flock 9).
  VERSION_DIR="${WEBSITE_RELEASE_DIR}/${VERSION}"
  mkdir -p "$VERSION_DIR"
  rm -rf "${VERSION_DIR}"/.staging-* "${VERSION_DIR}"/*.part

  # 4. Snapshot the exact GitHub release metadata. When the published version,
  #    latest-v1.json bytes, and all local mirrored files match our saved state,
  #    send If-None-Match so an unchanged release returns 304 Not Modified at
  #    zero API rate-limit cost and skips all downloads.
  local conditional_etag
  conditional_etag="$(resolve_conditional_etag)"
  fetch_release_assets "$conditional_etag" || exit 1
  if [ "$RELEASE_METADATA_STATUS" = "not_modified" ]; then
    log "Already mirroring $VERSION; nothing to fetch"
    prune_old_versions
    log "=== ${RELEASE_CHANNEL} sync complete: version $VERSION (unchanged) ==="
    exit 0
  fi

  # For stable releases, latest-v1.json lives on the same release tag as the
  # binaries. Verify that our downloaded latest-v1.json matches the release
  # snapshot (and is uploaded) so we never mix a stale CDN manifest with newly
  # uploaded assets.
  if [ "$RELEASE_CHANNEL" = "stable" ] && [ -n "${GITHUB_ASSETS_FILE:-}" ] && [ -f "$GITHUB_ASSETS_FILE" ]; then
    if ! validate_downloaded_asset "$LATEST_JSON_FILE" "latest-v1.json"; then
      log "ERROR: latest-v1.json does not match the resolved GitHub release snapshot; retrying next sync"
      exit 1
    fi
  fi

  GITHUB_LINUX_BINARIES_URL="${RELEASE_ASSET_BASE_URL}/linux-binaries-v1.json"
  GITHUB_CLI_BINARIES_URL="${RELEASE_ASSET_BASE_URL}/cli-binaries-v1.json"

  INSTALLER_METADATA=$(windows_installer_metadata "$LATEST_JSON") || {
    log "ERROR: Failed to resolve the manual Windows installer from latest-v1.json"
    exit 1
  }
  if [ -n "$INSTALLER_METADATA" ]; then
    WINDOWS_INSTALLER_URL=$(printf '%s\n' "$INSTALLER_METADATA" | sed -n '1p')
    WINDOWS_INSTALLER_SIGNATURE_URL=$(printf '%s\n' "$INSTALLER_METADATA" | sed -n '2p')
    if [ "${WINDOWS_INSTALLER_URL%/*}" != "$RELEASE_ASSET_BASE_URL" ]; then
      log "ERROR: Manual installer URL does not belong to release $VERSION"
      exit 1
    fi
    if [ "$WINDOWS_INSTALLER_SIGNATURE_URL" != "${WINDOWS_INSTALLER_URL}.sig" ]; then
      log "ERROR: Manual installer signature URL does not match the installer URL"
      exit 1
    fi
    WINDOWS_INSTALLER_FILENAME="${WINDOWS_INSTALLER_URL##*/}"
  else
    WINDOWS_INSTALLER_URL="${RELEASE_ASSET_BASE_URL}/${WINDOWS_INSTALLER_FILENAME}"
    WINDOWS_INSTALLER_SIGNATURE_URL="${WINDOWS_INSTALLER_URL}.sig"
  fi

  # 5. Stable owns the CLI floating manifests. The first beta slice only
  #    mirrors Desktop updater and installer assets under /release/beta.
  if [ "$RELEASE_CHANNEL" = "stable" ]; then
    mirror_linux_binaries
    mirror_cli_binaries
    # Pre-manifest releases used target triples in the download URL.
    if [ ! -f "${VERSION_DIR}/cli-binaries-v1.json" ]; then
      mirror_dispatch_macos_cli_archives
    fi
  else
    log "Skipping stable-only CLI metadata for the beta channel"
  fi

  # 6. Download all platform updater packages and manual installers into a stage
  #    directory so a failed download never leaves live binaries out of sync
  #    with latest-v1.json or downloads.json.
  ASSET_LIST=$("$PYTHON" - "$LATEST_JSON_FILE" "$RELEASE_ASSET_BASE_URL" <<'PY'
import json, sys
path, release_base = sys.argv[1:]
with open(path, encoding="utf-8") as f:
    data = json.load(f)
seen = {}
def emit(url):
    if url.rsplit("/", 1)[0] != release_base:
        raise SystemExit(f"Desktop asset URL does not belong to pinned release: {url}")
    fname = url.rsplit("/", 1)[-1]
    if fname in seen:
        if seen[fname] != url:
            raise SystemExit(f"Conflicting URLs for desktop asset {fname}")
        return
    seen[fname] = url
    print(f"{url}\t{fname}")

for _, info in data.get("platforms", {}).items():
    emit(info["url"])
    setup = info.get("setup")
    if isinstance(setup, dict) and setup.get("url"):
        emit(setup["url"])
PY
  ) || {
    log "ERROR: Failed to extract asset list from latest-v1.json"
    exit 1
  }

  EXTRA_INSTALLERS=$("$PYTHON" - "$LATEST_JSON_FILE" "$RELEASE_ASSET_BASE_URL" <<'PY'
import json, sys
path, release_base = sys.argv[1:]
with open(path, encoding="utf-8") as f:
    data = json.load(f)
seen = set()
for target, entry in data.get("manual_installers", {}).items():
    if target == "windows-x86_64":
        continue
    url = entry.get("url")
    if not url:
        continue
    sig_url = entry.get("signature_url", url + ".sig")
    for candidate in (url, sig_url):
        if candidate.rsplit("/", 1)[0] != release_base:
            raise SystemExit(f"Manual installer URL does not belong to pinned release: {candidate}")
        if candidate not in seen:
            seen.add(candidate)
            print(candidate)
PY
  ) || {
    log "ERROR: Failed to extract manual installer list from latest-v1.json"
    exit 1
  }

  begin_asset_stage
  while IFS=$'\t' read -r url filename; do
    [ -z "$url" ] && continue
    log "  Mirroring Desktop asset: $filename"
    download_asset "$url" "${VERSION_DIR}/${filename}" || exit 1
    register_mirrored_asset "$filename"
  done <<< "$ASSET_LIST"

  # Mirror declared installers separately; the updater URLs stay in platforms.
  mirror_windows_installer
  while IFS= read -r url; do
    [ -z "$url" ] && continue
    log "  Mirroring installer: ${url##*/}"
    download_asset "$url" "${VERSION_DIR}/${url##*/}" || exit 1
    register_mirrored_asset "${url##*/}"
  done <<< "$EXTRA_INSTALLERS"
  commit_staged_assets

  # 7. Rewrite URLs in latest-v1.json to point at openbitfun.com
  LATEST_MANIFEST_TMP="${VERSION_DIR}/latest-v1.json.part"
  "$PYTHON" - "$LATEST_JSON_FILE" "$OPENBITFUN_BASE_URL" > "$LATEST_MANIFEST_TMP" <<'PY'
import json, sys
source, mirror_base = sys.argv[1:]
with open(source, encoding="utf-8") as f:
    data = json.load(f)
version = data["version"]
base = f"{mirror_base}/{version}"
for _, info in data.get("platforms", {}).items():
    fname = info["url"].rsplit("/", 1)[-1]
    info["url"] = f"{base}/{fname}"
    if info.get("setup"):
        setup = info["setup"]
        setup["url"] = f"{base}/{setup['url'].rsplit('/', 1)[-1]}"
for _, info in data.get("manual_installers", {}).items():
    for key in ("url", "signature_url"):
        if info.get(key):
            info[key] = f"{base}/{info[key].rsplit('/', 1)[-1]}"
print(json.dumps(data, indent=2))
PY
  mv "$LATEST_MANIFEST_TMP" "${VERSION_DIR}/latest-v1.json"
  log "Saved ${VERSION_DIR}/latest-v1.json"

  # 8. Generate the website manifest, then atomically publish both root files.
  write_website_download_manifest
  publish_file_atomically \
    "${VERSION_DIR}/latest-v1.json" \
    "${WEBSITE_RELEASE_DIR}/latest-v1.json"
  log "Updated ${WEBSITE_RELEASE_DIR}/latest-v1.json"
  publish_file_atomically \
    "${VERSION_DIR}/${WEBSITE_DOWNLOADS_MANIFEST}" \
    "${WEBSITE_RELEASE_DIR}/${WEBSITE_DOWNLOADS_MANIFEST}"
  log "Updated ${WEBSITE_RELEASE_DIR}/${WEBSITE_DOWNLOADS_MANIFEST}"

  # 9. Reconcile removed assets, persist verified mirror state, and prune old versions.
  prune_unreferenced_assets
  save_mirror_state
  prune_old_versions
  log "=== ${RELEASE_CHANNEL} sync complete: version $VERSION ==="
}

prune_old_versions() {
  local dirs=() total remove_count i dir_name
  while IFS= read -r d; do
    dirs+=("$d")
  done < <("$PYTHON" - "$WEBSITE_RELEASE_DIR" <<'PY'
import os, re, sys
root = sys.argv[1]
names = [name for name in os.listdir(root) if os.path.isdir(os.path.join(root, name))]

def key(name):
    match = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-(.+))?", name)
    if not match:
        return (0, 0, 0, 0, name)
    pre = match.group(4)
    return (int(match.group(1)), int(match.group(2)), int(match.group(3)), 1 if pre is None else 0, pre or "")

for name in sorted(names, key=key):
    print(os.path.join(root, name))
PY
)
  total=${#dirs[@]}
  if [ "$total" -le "$KEEP_VERSIONS" ]; then
    return 0
  fi
  remove_count=$((total - KEEP_VERSIONS))
  for ((i = 0; i < remove_count; i++)); do
    dir_name="$(basename "${dirs[$i]}")"
    if [ -n "${VERSION:-}" ] && [ "$dir_name" = "$VERSION" ]; then
      continue
    fi
    log "Removing old version: $dir_name"
    rm -rf "${dirs[$i]}"
  done
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  main "$@"
fi
