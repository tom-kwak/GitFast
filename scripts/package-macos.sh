#!/usr/bin/env bash
# Builds gf.app and a .dmg for it into dist/.
#
#   scripts/package-macos.sh [version]   # this Mac's architecture
#
# Apple silicon and Intel are built on their own Macs (see release.yml).
#
# The app is ad-hoc signed, not notarized: a copy downloaded with a browser
# is quarantined and macOS refuses to open it until that is cleared
# (scripts/install.sh downloads with curl, which does not quarantine).
set -euo pipefail

cd "$(dirname "$0")/.."
VERSION="${1:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}"
NAME=gf
BUNDLE_ID=io.github.tom-kwak.gf
DIST=dist
APP="$DIST/$NAME.app"

ARCH="$(uname -m)"
# gf, and the hook bridge AI agents run (docs/AI_INTEGRATION.md §3.3).
cargo build --release --locked -p gf-app -p gf-agent
BIN="target/release/$NAME"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/$NAME"
cp target/release/gf-agent-hook "$APP/Contents/MacOS/gf-agent-hook"
cp packaging/macos/gf.icns "$APP/Contents/Resources/gf.icns"
cp LICENSE NOTICE "$APP/Contents/Resources/"
cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$NAME</string>
  <key>CFBundleDisplayName</key><string>$NAME</string>
  <key>CFBundleExecutable</key><string>$NAME</string>
  <key>CFBundleIconFile</key><string>gf.icns</string>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF
# Sign the helper first: the bundle's signature covers it, and codesign
# refuses a bundle with an unsigned executable inside. The arm64 linker
# ad-hoc signs what it links, the x86_64 one does not.
codesign --force --sign - "$APP/Contents/MacOS/gf-agent-hook"
codesign --force --sign - "$APP"
codesign --verify --strict "$APP"

DMG="$DIST/$NAME-$VERSION-macos-$ARCH.dmg"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
cp LICENSE NOTICE "$STAGE/"
rm -f "$DMG"
# hdiutil on CI Macs now and then fails with "Resource busy" while the
# disk image service is still settling; it works when tried again.
for attempt in 1 2 3 4 5; do
  if hdiutil create -quiet -volname "$NAME $VERSION" -srcfolder "$STAGE" \
    -fs HFS+ -format UDZO "$DMG" >&2; then
    break
  fi
  if [ "$attempt" = 5 ]; then
    echo "hdiutil create failed $attempt times" >&2
    exit 1
  fi
  rm -f "$DMG"
  sleep $((attempt * 10))
done
echo "$DMG"
