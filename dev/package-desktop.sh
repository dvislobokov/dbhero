#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release --target-dir target
case "$(uname -s)" in
  Darwin)
    dir="target/desktop/DB Hero.app/Contents"
    mkdir -p "$dir/MacOS" "$dir/Resources"
    install -m755 target/release/db-hero "$dir/MacOS/db-hero"
    install -m644 assets/app/Info.plist "$dir/Info.plist"
    install -m644 assets/app/db-hero.icns "$dir/Resources/db-hero.icns"
    version=$(target/release/db-hero --version)
    plutil -replace CFBundleShortVersionString -string "${version#DB Hero }" "$dir/Info.plist"
    plutil -lint "$dir/Info.plist"
    ln -sfn /Applications target/desktop/Applications
    hdiutil create -quiet -ov -format UDZO -fs HFS+ -volname "DB Hero" \
      -srcfolder target/desktop target/dbhero-macos-arm64.dmg
    hdiutil verify target/dbhero-macos-arm64.dmg
    ;;
  Linux)
    dir=target/desktop/usr
    install -Dm755 target/release/db-hero "$dir/bin/db-hero"
    install -Dm644 assets/app/db-hero.desktop "$dir/share/applications/db-hero.desktop"
    install -Dm644 assets/app/db-hero.png "$dir/share/icons/hicolor/512x512/apps/db-hero.png"
    ;;
  *) exit 1 ;;
esac
