#!/usr/bin/env bash
set -euo pipefail

usage() {
  echo "Usage: ENV=[staging|production] $0 <version>"
  echo ""
  echo "  version   Semver version string (e.g. 0.11.0)."
  echo ""
  echo "Example: $0 0.11.0"
  echo "Example: ENV=staging $0 0.11.0"
  exit 1
}

if [ $# -ne 1 ]; then
  usage
fi

VERSION="$1"

# Validate semver format (basic check)
if ! echo "$VERSION" | grep -qE '^[0-9]+\.[0-9]+\.[0-9]+$'; then
  echo "Error: Version must be in semver format (e.g. 0.11.0)"
  exit 1
fi

ROOT="$(cd "$(dirname "$0")/.." && pwd)"

TAURI_CONF="$ROOT/src-tauri/tauri.conf.json"
CARGO_TOML="$ROOT/src-tauri/Cargo.toml"
IOS_PLIST="$ROOT/src-tauri/gen/apple/dash-chat_iOS/Info.plist"
IOS_EXTENSION_PLIST="$ROOT/src-tauri/gen/apple/PushNotificationsExtension/Info.plist"
IOS_PROJECT_YML="$ROOT/src-tauri/gen/apple/project.yml"

# Check that all files exist
for f in "$TAURI_CONF" "$CARGO_TOML" "$IOS_PLIST" "$IOS_EXTENSION_PLIST" "$IOS_PROJECT_YML"; do
  if [ ! -f "$f" ]; then
    echo "Error: $f not found"
    exit 1
  fi
done

# 1. Update tauri.conf.json
sed -i "s/\"version\": \"[^\"]*\"/\"version\": \"$VERSION\"/" "$TAURI_CONF"
echo "  Updated $TAURI_CONF"

# 2. Update src-tauri/Cargo.toml (only the package version, not dependency versions)
sed -i "0,/^version = \"[^\"]*\"/s//version = \"$VERSION\"/" "$CARGO_TOML"
echo "  Updated $CARGO_TOML"

# 3. Update the iOS Info.plists (CFBundleShortVersionString and CFBundleVersion):
# App Store validation requires the push extension's to match the app's.
for plist in "$IOS_PLIST" "$IOS_EXTENSION_PLIST"; do
  sed -i "/<key>CFBundleShortVersionString<\/key>/{ n; s|<string>[^<]*</string>|<string>$VERSION</string>| }" "$plist"
  sed -i "/<key>CFBundleVersion<\/key>/{ n; s|<string>[^<]*</string>|<string>$VERSION</string>| }" "$plist"
  echo "  Updated $plist"
done

# 4. Update the xcodegen spec the Xcode project is regenerated from
sed -i "s/^\(\s*CFBundleShortVersionString:\).*/\1 $VERSION/" "$IOS_PROJECT_YML"
sed -i "s/^\(\s*CFBundleVersion:\).*/\1 \"$VERSION\"/" "$IOS_PROJECT_YML"
echo "  Updated $IOS_PROJECT_YML"

# 5. Update Cargo.lock to reflect the new version
(cd "$ROOT" && cargo update --workspace)
echo "  Updated Cargo.lock"
