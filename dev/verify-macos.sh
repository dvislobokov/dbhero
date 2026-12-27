#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."

dmg=target/dbhero-macos-arm64.dmg
if [[ ${1:-} == --signed ]]; then
  codesign --verify --strict "$dmg"
  xcrun stapler validate "$dmg"
  spctl --assess --type open --context context:primary-signature --verbose "$dmg"
fi

mountpoint=$(mktemp -d)
hdiutil attach -nobrowse -readonly -mountpoint "$mountpoint" "$dmg"
trap 'hdiutil detach "$mountpoint"; rmdir "$mountpoint" 2>/dev/null || true' EXIT
app="$mountpoint/DB Hero.app"
bundle="$app/Contents"
test -f "$bundle/Resources/db-hero.icns"
test "$(readlink "$mountpoint/Applications")" = /Applications
test "$(lipo -archs "$bundle/MacOS/db-hero")" = arm64
if [[ ${1:-} == --signed ]]; then
  codesign --verify --deep --strict "$app"
  spctl --assess --type execute --verbose "$app"
fi
version="$("$bundle/MacOS/db-hero" --version)"
test "$version" = "DB Hero $(plutil -extract CFBundleShortVersionString raw -o - "$bundle/Info.plist")"
shasum -a 256 "$dmg"
