#!/bin/sh
# Builds dist/CrossReverse.app (GUI + bundled `crossreverse` CLI) and a .dmg.
#
# Signing: ad hoc by default. For distribution set
#   CODESIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)"
# and optionally NOTARY_PROFILE=<notarytool keychain profile> to notarize and staple.
# UNIVERSAL=1 builds arm64 + x86_64 (needs `rustup target add x86_64-apple-darwin`).
#
# Bundled Wine: the app embeds a Wine build so nothing else has to be installed.
#   WINE_APP="/path/to/Wine Devel.app"   which build to embed (default: the newest
#                                        GamePort download, else Wine Stable/Devel/
#                                        Staging in /Applications)
#   WINE_APP=none                        build without a Wine (smaller, dev only)
#
# Bundled graphics layers (unpacked release folders):
#   DXVK_DIR=/path/to/dxvk-macOS-async-v1.10.3-20230507   (has x64/ and x32/; zlib).
#     Use the macOS build (github.com/Gcenx/DXVK-macOS): upstream DXVK 2.x and 3.x
#     need geometryShader, which MoltenVK lacks, so they do not start on a Mac.
#   DXMT_DIR=/path/to/v0.81        (has x86_64-windows/, x86_64-unix/ ...; LGPL-2.1+)
# DXMT's winemetal.so/.dll are also copied into the embedded Wine, which it needs.
# Apple's Game Porting Toolkit / D3DMetal is not redistributable and is never embedded.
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
if [ ! -f "$BUILD/AppIcon.icns" ] || [ packaging/make-icon.swift -nt "$BUILD/AppIcon.icns" ]; then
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

# Embed Wine at Contents/Resources/runtimes/<name>/<Wine>.app (found first at run time).
if [ -z "${WINE_APP:-}" ]; then
  for cand in "$HOME"/Library/Application\ Support/GamePort/runtimes/wine-*/*.app \
              "/Applications/Wine Stable.app" "/Applications/Wine Devel.app" "/Applications/Wine Staging.app"; do
    [ -d "$cand" ] && WINE_APP="$cand"
  done
fi
WINE_NAME=""
if [ -n "${WINE_APP:-}" ] && [ "$WINE_APP" != "none" ]; then
  [ -d "$WINE_APP/Contents/Resources/wine/bin" ] || { echo "WINE_APP is not a Wine app: $WINE_APP" >&2; exit 1; }
  WINE_NAME="$(basename "$(dirname "$WINE_APP")")"
  case "$WINE_NAME" in wine-*) ;; *) WINE_NAME="wine-bundled" ;; esac
  mkdir -p "$APP/Contents/Resources/runtimes/$WINE_NAME"
  ditto "$WINE_APP" "$APP/Contents/Resources/runtimes/$WINE_NAME/$(basename "$WINE_APP")"
  echo "Embedded Wine: $WINE_NAME"
else
  echo "warning: building without an embedded Wine" >&2
fi

# Embed DXVK and DXMT at Contents/Resources/components/<name>.
mkdir -p "$APP/Contents/Resources/licenses"
cp packaging/licenses/*.txt "$APP/Contents/Resources/licenses/"
EMBEDDED=""
for pair in "dxvk:${DXVK_DIR:-}" "dxmt:${DXMT_DIR:-}"; do
  name="${pair%%:*}"; dir="${pair#*:}"
  if [ -z "$dir" ]; then echo "warning: $(echo $name | tr a-z A-Z)_DIR not set; $name not embedded" >&2; continue; fi
  [ -d "$dir" ] || { echo "not a directory: $dir" >&2; exit 1; }
  mkdir -p "$APP/Contents/Resources/components"
  ditto "$dir" "$APP/Contents/Resources/components/$name"
  EMBEDDED="$EMBEDDED $name"
done
case "$EMBEDDED" in *dxmt*)
  if [ -n "$WINE_NAME" ]; then
    # DXMT needs winemetal inside Wine's own lib folders.
    W="$(echo "$APP"/Contents/Resources/runtimes/"$WINE_NAME"/*.app/Contents/Resources/wine/lib/wine)"
    C="$APP/Contents/Resources/components/dxmt"
    cp "$C/x86_64-unix/winemetal.so" "$W/x86_64-unix/"
    cp "$C/x86_64-windows/winemetal.dll" "$W/x86_64-windows/"
    [ -f "$C/i386-windows/winemetal.dll" ] && [ -d "$W/i386-windows" ] && cp "$C/i386-windows/winemetal.dll" "$W/i386-windows/"
  fi
  # DXMT's d3d11/dxgi/d3d10core are tagged "Wine builtin DLL". For a copy placed in a
  # bottle, Wine reads that tag as "a placeholder" and loads its own d3d11/dxgi instead,
  # so DXMT never runs (programs then see wined3d, feature level 9_3). Blank the tag so
  # they load as ordinary native DLLs, like DXVK's. winemetal.dll stays a builtin.
  python3 - "$APP/Contents/Resources/components/dxmt" <<'PY'
import glob, os, sys
tag = b"Wine builtin DLL"
n = 0
for arch in ("x86_64-windows", "i386-windows"):
    for name in ("d3d11", "dxgi", "d3d10core"):
        p = os.path.join(sys.argv[1], arch, name + ".dll")
        if not os.path.isfile(p):
            continue
        data = open(p, "rb").read()
        i = data.find(tag, 0, 0x200)
        if i >= 0:
            open(p, "wb").write(data[:i] + b"\0" * len(tag) + data[i + len(tag):])
            n += 1
print("DXMT: blanked the builtin tag in %d DLLs" % n)
PY
  ;;
esac
# Record file hashes for the bundled components, so `doctor` can verify them.
for name in $EMBEDDED; do
  CROSSREVERSE_HOME="$BUILD/tmp-home" CROSSREVERSE_BUNDLED_COMPONENTS="$APP/Contents/Resources/components" \
    "$BUILD/crossreverse" component verify "$name" --update
done
rm -rf "$BUILD/tmp-home"
cp LICENSE-NOTICE.md "$APP/Contents/Resources/" 2>/dev/null || true

IDENTITY="${CODESIGN_IDENTITY:--}"
# Sign every Mach-O inside the embedded Wine first (inner code before the app).
# Wine needs JIT-style memory and must load its own unsigned-by-us helper dylibs.
if [ -n "$WINE_NAME" ] || [ -n "$EMBEDDED" ]; then
  WINE_ENT="packaging/Wine.entitlements"
  find "$APP/Contents/Resources" -type f \( -perm +111 -o -name '*.so' -o -name '*.dylib' \) -print0 |
    xargs -0 file | grep 'Mach-O' | cut -d: -f1 | sed 's/ (for architecture .*)$//' | sort -u | tr '\n' '\0' |
    if [ "$IDENTITY" = "-" ]; then
      xargs -0 -n 50 -P 8 codesign --force --sign - --entitlements "$WINE_ENT"
    else
      xargs -0 -n 50 -P 8 codesign --force --options runtime --timestamp --entitlements "$WINE_ENT" --sign "$IDENTITY"
    fi
fi
if [ "$IDENTITY" = "-" ]; then
  codesign --force --sign - "$APP/Contents/MacOS/crossreverse"
  codesign --force --sign - --entitlements packaging/CrossReverse.entitlements "$APP"
else
  codesign --force --options runtime --timestamp --sign "$IDENTITY" "$APP/Contents/MacOS/crossreverse"
  codesign --force --options runtime --timestamp --entitlements packaging/CrossReverse.entitlements --sign "$IDENTITY" "$APP"
fi
codesign --verify --strict --verbose=1 "$APP"

# Disk image: the app next to an Applications shortcut, to drag it across.
DMG="dist/CrossReverse-$VERSION.dmg"
STAGE="$BUILD/dmg"
rm -rf "$STAGE" "$DMG"
mkdir -p "$STAGE"
ditto "$APP" "$STAGE/CrossReverse.app"
ln -s /Applications "$STAGE/Applications"
hdiutil create -quiet -volname "CrossReverse" -srcfolder "$STAGE" -format UDZO -imagekey zlib-level=9 -ov "$DMG"
rm -rf "$STAGE"
if [ "$IDENTITY" != "-" ]; then
  codesign --force --timestamp --sign "$IDENTITY" "$DMG"
fi

if [ -n "${NOTARY_PROFILE:-}" ] && [ "$IDENTITY" != "-" ]; then
  xcrun notarytool submit "$DMG" --keychain-profile "$NOTARY_PROFILE" --wait
  xcrun stapler staple "$DMG"
  xcrun stapler staple "$APP"
fi
echo "Built $APP and $DMG (signed: $IDENTITY)"
