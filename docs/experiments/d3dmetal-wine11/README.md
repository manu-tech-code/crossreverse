# Experiment: Apple's D3DMetal on Wine 11.23

`shared-gs.patch` applies to Wine 11.23 (`git apply`). It is a change to Wine, so it is LGPL-2.1-or-later like Wine.

What it does:

- `CR_SHARED_GS=1` stops 64-bit processes swapping `%gs`, so Mac code called directly from Windows code keeps working. Off by default.
- Exports `ntdll.__wine_unix_call`, which Apple's DLLs import.
- Adds `macdrv_functions` to `winemac.so`: the table D3DMetal looks up to open a Metal view on a window.

## Reproduce

1. Build x86_64 Wine. Apple's bison is too old, so put a newer one first in `PATH`.

       arch -x86_64 /bin/sh -c '../wine/configure CC="clang -arch x86_64" CXX="clang++ -arch x86_64" \
           PKG_CONFIG=/usr/bin/false --enable-archs=i386,x86_64 --disable-tests \
           --without-freetype --without-gnutls --without-x && make -j10'

2. `make install DESTDIR=...`, then copy from your own Game Porting Toolkit app into the install:
   `lib/external/`, and the `d3d10`, `d3d11`, `d3d12`, `dxgi`, `atidxx64`, `nvapi64`, `nvngx` DLLs.
   In `lib/wine/x86_64-unix/`, link each `<name>.so` to `../../external/libd3dshared.dylib`.
   D3DMetal is Apple's and is never committed or shipped here.

3. Test programs (build with `x86_64-w64-mingw32-gcc`, run with `CR_SHARED_GS=1`):
   - `d3dprobe.c` (`-ld3d11 -ld3d12 -ldxgi -ldxguid -lgdi32`): off-screen DirectX 11 and 12.
   - `vt.c` (`-ld3d11 -ld3d12 -ldxguid`): shows that device methods are Mac code.
   - `sc.c` (`-ld3d11 -ld3d12 -ldxgi -ldxguid -lgdi32 -luser32`): a window, green (DirectX 11) then blue (DirectX 12).

## Status (17 December 2026)

See `../../research-graphics-runtimes-2026-12-17.md`. In short: off-screen tests pass, DirectX 12 draws to a
window, DirectX 11 does not yet, and no game has been tried.
