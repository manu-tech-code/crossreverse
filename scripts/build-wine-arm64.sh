#!/bin/sh
# Builds an arm64-native Wine for macOS plus FEX's x86 modules into
#   $OUT/wine-arm64   (register with: crossreverse runtime add wine-arm64 $OUT/wine-arm64)
#
# Needs: Xcode 27+, cmake, ninja, python3, bison >= 3 (brew install bison ninja),
# and llvm-mingw (github.com/mstorsjo/llvm-mingw, ucrt macos-universal) at $LLVM_MINGW.
# Sources are cloned into $WORK: Wine (gitlab.winehq.org/wine/wine) and
# FEX (github.com/FEX-Emu/FEX).
#
# Signing: Wine's loader app carries the restricted
# com.apple.developer.cross-architecture-support entitlement, so macOS kills it
# unless it is signed with a provisioning profile for this Mac:
#   PROVISIONING_PROFILE=/path/to/profile CODESIGN_IDENTITY="Apple Development: ..."
# Without them the build succeeds but crashes on launch.
set -eu
WORK="${WORK:-$HOME/dev/wine-arm64-build}"
OUT="${OUT:-$WORK/out}"
WINE_TAG="${WINE_TAG:-wine-11.23}"
LLVM_MINGW="${LLVM_MINGW:?set LLVM_MINGW to the llvm-mingw directory}"
export PATH="/opt/homebrew/opt/bison/bin:$LLVM_MINGW/bin:/opt/homebrew/bin:$PATH"
mkdir -p "$WORK/src" "$WORK/build" "$OUT"

[ -d "$WORK/src/wine" ] || git clone --depth 1 --branch "$WINE_TAG" https://gitlab.winehq.org/wine/wine.git "$WORK/src/wine"
[ -d "$WORK/src/FEX" ] || git clone --depth 1 --recurse-submodules --shallow-submodules https://github.com/FEX-Emu/FEX.git "$WORK/src/FEX"

mkdir -p "$WORK/build/wine"
(cd "$WORK/build/wine" &&
  "$WORK/src/wine/configure" --enable-archs=arm64ec,aarch64,i386 --prefix="$OUT/wine-arm64" &&
  make -j"$(sysctl -n hw.ncpu)" && make install)

# TUNE_CPU=generic: FEX's "native" detection reads /proc/cpuinfo, which macOS lacks.
for triple in arm64ec aarch64; do
  cmake -S "$WORK/src/FEX" -B "$WORK/build/fex-$triple" -G Ninja \
    -DCMAKE_TOOLCHAIN_FILE="$WORK/src/FEX/Data/CMake/toolchain_mingw.cmake" \
    -DMINGW_TRIPLE="$triple-w64-mingw32" -DCMAKE_BUILD_TYPE=Release \
    -DTUNE_CPU=generic -DTUNE_ARCH=generic -DBUILD_TESTING=OFF -DENABLE_LTO=OFF
  ninja -C "$WORK/build/fex-$triple"
done
cp "$WORK/build/fex-arm64ec/Bin/libarm64ecfex.dll" "$WORK/build/fex-aarch64/Bin/libwow64fex.dll" \
  "$OUT/wine-arm64/lib/wine/aarch64-windows/"
echo "Built $OUT/wine-arm64"
