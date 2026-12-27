#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

test -x "target/desktop/DB Hero.app/Contents/MacOS/db-hero"
ln -sfn /Applications target/desktop/Applications
hdiutil create -quiet -ov -format UDZO -fs HFS+ -volname "DB Hero" \
  -srcfolder target/desktop target/dbhero-macos-arm64.dmg
hdiutil verify target/dbhero-macos-arm64.dmg
