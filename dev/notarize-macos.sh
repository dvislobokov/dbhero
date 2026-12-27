#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."

: "${APPLE_API_KEY_BASE64:?Missing App Store Connect key}"
: "${APPLE_API_KEY_ID:?Missing App Store Connect key ID}"
: "${APPLE_API_ISSUER_ID:?Missing App Store Connect issuer ID}"
dmg=target/dbhero-macos-arm64.dmg
umask 077
tmp=$(mktemp -d "$RUNNER_TEMP/dbhero-notary.XXXXXXXX")
trap 'rm -f "$tmp/key.p8" "$tmp/result.json" "$tmp/log.json"; rmdir "$tmp"' EXIT
printf '%s' "$APPLE_API_KEY_BASE64" | base64 -D > "$tmp/key.p8"
unset APPLE_API_KEY_BASE64
auth=(--key "$tmp/key.p8" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER_ID")

# A completed submission can still have status Invalid.
result=0
xcrun notarytool submit "$dmg" "${auth[@]}" --wait --output-format json > "$tmp/result.json" || result=$?
if [[ -s "$tmp/result.json" ]]; then
  jq '{id, status, message}' "$tmp/result.json"
fi
if [[ $result -ne 0 ]] || ! jq -e '.status == "Accepted"' "$tmp/result.json" >/dev/null; then
  id=$(jq -r '.id // empty' "$tmp/result.json")
  if [[ -n $id ]] && xcrun notarytool log "$id" "${auth[@]}" "$tmp/log.json"; then
    jq '.issues[]? | {severity, path, message}' "$tmp/log.json"
  fi
  echo "Apple did not accept the disk image." >&2
  exit 1
fi
xcrun stapler staple "$dmg"
