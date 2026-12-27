#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."

: "${MACOS_CERTIFICATE_BASE64:?Missing Developer ID certificate}"
: "${MACOS_CERTIFICATE_PASSWORD:?Missing PKCS#12 password}"
app="target/desktop/DB Hero.app"
dmg=target/dbhero-macos-arm64.dmg
bundle_id=$(plutil -extract CFBundleIdentifier raw -o - "$app/Contents/Info.plist")
test "$bundle_id" = app.dbhero.desktop
test "$(lipo -archs "$app/Contents/MacOS/db-hero")" = arm64

# Keep the signing identity out of the login keychain and the build cache.
umask 077
tmp=$(mktemp -d "$RUNNER_TEMP/dbhero-sign.XXXXXXXX")
keychain="$tmp/signing.keychain-db"
original=()
while IFS= read -r path; do
  original+=("$path")
done < <(security list-keychains -d user | sed -E 's/^[[:space:]]*"//; s/"$//')
cleanup() {
  security list-keychains -d user -s "${original[@]}" >/dev/null 2>&1 || true
  security delete-keychain "$keychain" >/dev/null 2>&1 || true
  rm -f "$tmp/identity.p12"
  rmdir "$tmp" 2>/dev/null || true
}
trap cleanup EXIT
echo "Importing Developer ID into a temporary keychain"
password=$(openssl rand -hex 32)
security create-keychain -p "$password" "$keychain"
security set-keychain-settings -lut 3600 "$keychain"
security unlock-keychain -p "$password" "$keychain"
printf '%s' "$MACOS_CERTIFICATE_BASE64" | base64 -D > "$tmp/identity.p12"
security import "$tmp/identity.p12" -k "$keychain" -f pkcs12 \
  -P "$MACOS_CERTIFICATE_PASSWORD" -T /usr/bin/codesign >/dev/null
rm -f "$tmp/identity.p12"
unset MACOS_CERTIFICATE_BASE64 MACOS_CERTIFICATE_PASSWORD
echo "Authorizing codesign and checking the keychain search list"
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$keychain" >/dev/null
unset password
# codesign also uses the user search list when resolving the certificate chain.
security list-keychains -d user -s "$keychain" "${original[@]}"
identity=$(security find-identity -v -p codesigning "$keychain" | awk '/"Developer ID Application: / {print $2}')
if [[ ! $identity =~ ^[0-9A-Fa-f]{40}$ ]]; then
  echo "Expected exactly one valid Developer ID Application identity." >&2
  exit 1
fi

security find-identity -v -p codesigning | grep -F "$identity" >/dev/null
echo "Signing the application with hardened runtime"
codesign --force --sign "$identity" --timestamp --options runtime "$app"
codesign --verify --strict "$app"
sh dev/create-macos-dmg.sh
echo "Signing the disk image"
codesign --sign "$identity" --timestamp --identifier "$bundle_id.dmg" "$dmg"
codesign --verify --strict "$dmg"
