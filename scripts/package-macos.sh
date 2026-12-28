#!/usr/bin/env bash
# Builds gf.app and a .dmg for it into dist/.
#
#   scripts/package-macos.sh [version]   # this Mac's architecture
#
# scripts/install-dev.sh sets the GF_PACKAGE_* variables below to make
# "gf Dev.app" from the same steps; a release sets none of them.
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
APP_NAME="${GF_PACKAGE_NAME:-$NAME}"
BUNDLE_ID="${GF_PACKAGE_BUNDLE_ID:-io.github.tom-kwak.gf}"
ICON="${GF_PACKAGE_ICON:-packaging/macos/gf.icns}"
# The GF_HOME the app starts with, an absolute path. Empty: the usual folders.
APP_HOME="${GF_PACKAGE_HOME:-}"
DIST=dist
APP="$DIST/$APP_NAME.app"

xml() { sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' <<<"$1"; }
ENVIRONMENT=
if [[ -n "$APP_HOME" ]]; then
  ENVIRONMENT="<key>LSEnvironment</key><dict><key>GF_HOME</key><string>$(xml "$APP_HOME")</string></dict>"
fi

ARCH="$(uname -m)"
# gf, and what AI agents run: the hook bridge and the MCP server
# (docs/AI_INTEGRATION.md §3.3, §12).
cargo build --release --locked -p gf-app -p gf-agent
BIN="target/release/$NAME"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/$NAME"
cp target/release/gf-agent-hook target/release/gf-agent-mcp "$APP/Contents/MacOS/"
cp "$ICON" "$APP/Contents/Resources/gf.icns"
cp LICENSE NOTICE "$APP/Contents/Resources/"
cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$(xml "$APP_NAME")</string>
  <key>CFBundleDisplayName</key><string>$(xml "$APP_NAME")</string>
  <key>CFBundleExecutable</key><string>$NAME</string>
  <key>CFBundleIconFile</key><string>gf.icns</string>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$(xml "$VERSION")</string>
  <key>CFBundleVersion</key><string>$(xml "$VERSION")</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  $ENVIRONMENT
</dict>
</plist>
EOF
# Sign the helpers first: the bundle's signature covers it, and codesign
# refuses a bundle with an unsigned executable inside. The arm64 linker
# ad-hoc signs what it links, the x86_64 one does not.
codesign --force --sign - "$APP/Contents/MacOS/gf-agent-hook" "$APP/Contents/MacOS/gf-agent-mcp"
codesign --force --sign - "$APP"
codesign --verify --strict "$APP"

if [[ -n "${GF_PACKAGE_NO_DMG:-}" ]]; then
  echo "$APP"
  exit 0
fi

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
