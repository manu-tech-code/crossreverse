#!/bin/sh
# Builds dist/CrossReverse.app (GUI + bundled `crossreverse` CLI) and a zip.
#
# Signing: ad hoc by default. For distribution set
#   CODESIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)"
# and optionally NOTARY_PROFILE=<notarytool keychain profile> to notarize and staple.
# UNIVERSAL=1 builds arm64 + x86_64 (needs `rustup target add x86_64-apple-darwin`).
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
VERSION="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
APP="dist/CrossReverse.app"
BUILD="target/bundle"
mkdir -p "$BUILD" dist

if [ "${UNIVERSAL:-0}" = "1" ]; then
  cargo build --release -p crossreverse-cli -p crossreverse-gui --target aarch64-apple-darwin
  cargo build --release -p crossreverse-cli -p crossreverse-gui --target x86_64-apple-darwin
  for b in crossreverse crossreverse-gui; do
    lipo -create -output "$BUILD/$b" "target/aarch64-apple-darwin/release/$b" "target/x86_64-apple-darwin/release/$b"
  done
else
  cargo build --release -p crossreverse-cli -p crossreverse-gui
  cp target/release/crossreverse target/release/crossreverse-gui "$BUILD/"
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BUILD/crossreverse-gui" "$BUILD/crossreverse" "$APP/Contents/MacOS/"
# Drop local symbols (Cargo's strip is off; see Cargo.toml). Must run before codesign.
strip -x "$APP/Contents/MacOS/crossreverse-gui" "$APP/Contents/MacOS/crossreverse"
sed "s/@VERSION@/$VERSION/g" packaging/Info.plist > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"

# App icon (drawn by packaging/make-icon.swift).
if [ ! -f "$BUILD/AppIcon.icns" ]; then
  swift packaging/make-icon.swift "$BUILD/AppIcon.png" >/dev/null
  SET="$BUILD/AppIcon.iconset"
  rm -rf "$SET"; mkdir -p "$SET"
  for s in 16 32 128 256 512; do
    sips -z $s $s "$BUILD/AppIcon.png" --out "$SET/icon_${s}x${s}.png" >/dev/null
    d=$((s * 2))
    sips -z $d $d "$BUILD/AppIcon.png" --out "$SET/icon_${s}x${s}@2x.png" >/dev/null
  done
  iconutil -c icns "$SET" -o "$BUILD/AppIcon.icns"
fi
cp "$BUILD/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"
cp LICENSE-NOTICE.md "$APP/Contents/Resources/" 2>/dev/null || true

IDENTITY="${CODESIGN_IDENTITY:--}"
if [ "$IDENTITY" = "-" ]; then
  codesign --force --sign - "$APP/Contents/MacOS/crossreverse"
  codesign --force --sign - --entitlements packaging/CrossReverse.entitlements "$APP"
else
  codesign --force --options runtime --timestamp --sign "$IDENTITY" "$APP/Contents/MacOS/crossreverse"
  codesign --force --options runtime --timestamp --entitlements packaging/CrossReverse.entitlements --sign "$IDENTITY" "$APP"
fi
codesign --verify --strict --verbose=1 "$APP"

ZIP="dist/CrossReverse-$VERSION.zip"
rm -f "$ZIP"
ditto -c -k --keepParent "$APP" "$ZIP"

if [ -n "${NOTARY_PROFILE:-}" ] && [ "$IDENTITY" != "-" ]; then
  xcrun notarytool submit "$ZIP" --keychain-profile "$NOTARY_PROFILE" --wait
  xcrun stapler staple "$APP"
  rm -f "$ZIP"
  ditto -c -k --keepParent "$APP" "$ZIP"
fi
echo "Built $APP and $ZIP (signed: $IDENTITY)"
