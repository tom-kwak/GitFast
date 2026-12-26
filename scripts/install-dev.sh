#!/usr/bin/env bash
# Builds this checkout and installs it as "gf Dev.app", beside the released
# gf.app, to use it for real before a release (docs/RELEASING.md):
#
#   scripts/install-dev.sh
#
# gf Dev has its own bundle id, icon and settings folder. The settings start
# as a copy of gf's, with the check for updates off: updating gf Dev would
# replace it with the released gf.
set -euo pipefail

[[ "$(uname -s)" == Darwin ]] || { echo "install-dev.sh: macOS only" >&2; exit 1; }
cd "$(dirname "$0")/.."

NAME="gf Dev"
BUNDLE_ID=io.github.tom-kwak.gf.dev
SUPPORT="$HOME/Library/Application Support"
DEV_HOME="$SUPPORT/dev.gf.gf-dev"
DEST="$HOME/Applications"
APP="$DEST/$NAME.app"

version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
branch="$(git symbolic-ref --quiet --short HEAD || echo detached)"
commit="$(git rev-parse --short HEAD)"
[[ -z "$(git status --porcelain)" ]] || commit="$commit, modified"

GF_PACKAGE_NAME="$NAME" GF_PACKAGE_BUNDLE_ID="$BUNDLE_ID" \
  GF_PACKAGE_ICON=packaging/macos/gf-dev.icns GF_PACKAGE_HOME="$DEV_HOME" \
  GF_PACKAGE_NO_DMG=1 scripts/package-macos.sh "$version ($branch $commit)"

settings="$DEV_HOME/config/settings.toml"
if [[ ! -e "$settings" ]]; then
  mkdir -p "$DEV_HOME/config"
  released="$SUPPORT/dev.gf.gf/settings.toml"
  [[ -f "$released" ]] || released=/dev/null
  awk '
    /^\[/ { updates = ($0 == "[updates]") }
    updates && /^check *=/ { next }
    { print }
    $0 == "[updates]" { print "check = false"; found = 1 }
    END { if (!found) print "\n[updates]\ncheck = false" }
  ' "$released" > "$settings.new"
  mv "$settings.new" "$settings"
fi

running() { pgrep -f "^$APP/Contents/MacOS/gf\$" >/dev/null; }

# Ask gf Dev to quit, as ⌘Q does: it may ask about unfinished work. From one
# of its own terminals that would end this script too, so it is left running.
if running && [[ "${GF_HOME:-}" != "$DEV_HOME" ]]; then
  echo "Quitting $NAME"
  osascript -e "ignoring application responses" \
    -e "tell application id \"$BUNDLE_ID\" to quit" -e "end ignoring" || true
  for _ in {1..30}; do
    running || break
    sleep 1
  done
fi

# Copied beside the old one, then swapped: a running gf Dev keeps its files.
mkdir -p "$DEST"
staged="$DEST/.gf-dev-new.app"
rm -rf "$staged"
ditto "dist/$NAME.app" "$staged"
rm -rf "$APP"
mv "$staged" "$APP"
# Launch Services caches Info.plist, GF_HOME in it included.
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$APP"
echo "Installed $APP: $version ($branch $commit)"

if running; then
  echo "$NAME is still running: quit and open it again to use the new build."
else
  open "$APP"
fi
