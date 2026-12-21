# Getting more games to run: graphics layer and old runtimes

17 December 2026. Anti-cheat and DRM are out of scope.

## Answer

The missing piece is a **modern Wine that can drive Apple's D3DMetal**.

The Game Porting Toolkit runtime, which most bottles use, pairs a current graphics layer (D3DMetal 3.0) with a Windows engine built from 2022 sources (CrossOver 22.1.1, Wine 7.7). The newest CrossOver pairs the same D3DMetal 3.0 with Wine 11.0. So games can fail on Windows functions the old engine lacks, however good the graphics layer is.

## What your Mac shows

M5, 24 GB, macOS 27.3.

- **Pragmata**, 16 Dec 07:03: died calling `GDI32.dll.D3DKMTQueryAdapterInfo`, which the toolkit lacks. Its crash reporter was still running a day later.
- **Another game log**: hit `mfplat.dll.MFInitAMMediaTypeFromMFMediaType` (video playback), a stub in the toolkit and implemented in Wine 11.23.
- I checked both functions against the toolkit's files and the bundled Wine 11.23.

This does not show that either game will run once those functions exist. It shows the next blocker is the engine.

Whether Pragmata would run on the bundled Wine 11.23 is untested. That runtime has no D3DMetal and DXMT does not do DirectX 12; its remaining DirectX 12 path is Wine's own (over Vulkan), which passed the trivial test below but has not been tried with the game. Community projects report that D3DMetal crashes on unpatched Wine and needs Apple's or CodeWeavers' build.

## Local experiment, 17 December

A small program creates DirectX 11 and 12 devices, runs one GPU job with each, then calls the function Pragmata died on. All runs used throwaway prefixes and copies.

| Engine | DirectX | The function |
|---|---|---|
| Toolkit (Wine 7.7) | 11 and 12 work (D3DMetal) | Missing |
| Wine 11.23 as shipped | DirectX 11 passes but only at level 9_3 (old OpenGL path). DirectX 12 device and GPU sync pass (Wine's Vulkan path) | Present |
| Wine 11.23 + DXMT 0.81 | DirectX 11 passes at level 11_0. DirectX 12 device fails in this setup | Present |
| Wine 11.23 + toolkit D3DMetal files | Will not load: `ntdll.__wine_unix_call` missing | Not reached |
| Same, with that one function added to Wine's `ntdll.dll` | Loads, then crashes in macOS's `libsystem_pthread` | Not reached |

The first blocker is small: one function, the same in all seven of Apple's DLLs, added on the Wine side without touching Apple's files.

The second is in Wine's Mac-specific code. D3DMetal also expects `macdrv_functions` from Wine's display driver, which the toolkit has and Wine 11.23 does not. My reading is that the crash is D3DMetal's code running without the thread setup Apple's Wine provides. That is an inference from the trace, not proven. It fits community reports that D3DMetal needs Apple's or CodeWeavers' changes. Those changes are in the CrossOver source, so building from it is still the route.

The test draws no shaders, so it says nothing yet about real games.

**What this gives us now:** DirectX 11 games have a modern path without D3DMetal: Wine 11.23 with DXMT 0.81 (CrossOver 26.0 shipped DXMT 0.72). Because DXMT broke the DirectX 12 device, the app must choose the graphics layer per game, from its DirectX version. The D3DMetal-on-new-Wine gap matters mainly for DirectX 12 games.

**First build, if approved:** a minimal one, since this Mac has no x86 Homebrew: Xcode clang for x86_64 plus the MinGW, bison and flex already installed, without FreeType or GnuTLS. Enough to see whether D3DMetal loads and Pragmata gets further; text may not render and Steam will not work. A full build needs x86 libraries installed, a separate step. If shipped, the Wine source must be published (LGPL), the CrossOver name must not be used, and D3DMetal stays user-supplied.

## D3DMetal on Wine 11.23: DirectX 12 draws to a window, 17 December

**Cause.** D3DMetal's methods are Mac code that Windows code calls directly. Wine 11.23 keeps the `%gs` register on Windows' thread data at that moment, so Apple's code reads the wrong memory. The toolkit's Wine 7.7 never swaps it.

**Our fix** (`experiments/d3dmetal-wine11/shared-gs.patch`, against Wine 11.23): with `CR_SHARED_GS=1`, 64-bit processes keep `%gs` on the Mac thread data and reach Windows' data through `%gs:0x30`. Off by default. It also exports `ntdll.__wine_unix_call`, which Apple's DLLs import. Built locally from an existing Wine source copy; no download.

| Test on our build | Switch off | Switch on |
|---|---|---|
| DirectX 11 and 12, off-screen | Crashes in Apple's code | Pass (level 11_0, correct pixel, GPU round trip) |
| `D3DKMTQueryAdapterInfo` (Pragmata's crash) | Not reached | Present |
| New prefix and `cmd /c ver` | not run | Pass |
| DirectX 12 in a real window | not run | **Draws** (captured the window: solid blue) |
| DirectX 11 in a real window | not run | **Stays blank**, though every call succeeds (the toolkit shows green) |

The window needed a second addition: `macdrv_functions` in Wine's Mac driver. We recovered its 24 entries from the toolkit's own `winemac.drv.so` and wrote them against Wine 11.23. The registry entries and the calls that move or resize windows are stubs.

**Matches Apple's model.** The toolkit's `ntdll.so` also stores Windows' data at `%gs:0x30` and `%gs:0x58` and does not swap the register, so games already run that way on the toolkit.

**Still open.** DirectX 11 window drawing. No game has been tried. Fullscreen and resize rely on the stubs. No Vulkan, FreeType or GnuTLS in this build, so text may not show and Steam will not work. Not wired into CrossReverse.

## About the 99% goal

No layer we control decides this alone. Anti-cheat and DRM games are excluded for now, D3DMetal is Apple's closed code, and Rosetta shrinks after macOS 27. I have no data that supports any percentage. Measure it instead: keep a list of games, record which launch and play, and raise that number release by release.

Where CrossReverse can realistically beat CrossOver: newer engine and graphics versions sooner, automatic per-game settings, and crash reports that name the cause and apply the fix.

## Where each layer stands

| Layer | You have | Latest | Action |
|---|---|---|---|
| Wine under D3DMetal | 7.7 | CrossOver 26.3.0 sources, Wine 11.0 | **Replace** |
| D3DMetal (DirectX 11/12) | 3.0 | Toolkit 4 (4.0, reported beta) | Later, opt-in |
| Gcenx toolkit package | 3.0-3 | 3.0-3, no toolkit 4 build | None |
| DXMT (DirectX 10/11) | 0.81 | 0.81, DirectX 12 not shipped | None |
| DXVK on macOS (DirectX 9-11) | 1.10.3 | Newer needs a different Vulkan driver (KosmicKrisp) | Later |

## Plan (written before the experiment below)

1. **Build one new runtime** from CodeWeavers' published CrossOver 26.3.0 sources (149 MB), and attach the D3DMetal 3.0 already in your toolkit app. Never ship D3DMetal inside CrossReverse.
   - Take the framework and its Windows DLLs from the same version, and keep the `.so` files as links to `libd3dshared.dylib`.
   - Test: Pragmata gets past the missing function.
2. **Move toolkit bottles only after that passes.** Keep the old runtime as a fallback.
3. **Make the app choose for you:** pick the graphics layer from the game's DirectX version, and add Wine Mono to new bottles.
4. **Fix the label** so it shows the D3DMetal version instead of "Game Porting Toolkit 1.1".
5. **Try D3DMetal 4** as an opt-in once step 1 works. It needs its own matching DLLs.

### Risks to step 1

- Nobody I found confirms this exact build on this macOS. Treat it as an experiment.
- An x86 Wine build needs x86 support libraries, and this Mac has no x86 Homebrew.
- If it fails, community prebuilt engines exist, but they are unreviewed third-party binaries. CrossOver's own trial is the cheapest way to check whether a given game runs on the new pairing at all.

## The deadline behind this

Apple says macOS 27 is the last release with full Rosetta; from macOS 28 it covers only certain older, unmaintained games. This plan is x86, so treat it as good through macOS 27.

The long-term route is native ARM Wine (your `wine-arm64` runtime, blocked on a provisioning profile). CodeWeavers has an ARM preview that reportedly has no D3DMetal yet, with the finished version due early 2027.

## Sources

Official or primary:

- [Apple: Intel apps and Rosetta](https://support.apple.com/en-us/102527)
- [Apple: Game Porting Toolkit](https://developer.apple.com/games/game-porting-toolkit/)
- [Apple's toolkit build recipe](https://raw.githubusercontent.com/apple/homebrew-apple/main/Formula/game-porting-toolkit.rb)
- [CrossOver changelog](https://www.codeweavers.com/crossover/changelog) and [source downloads](https://www.codeweavers.com/crossover/source)
- [DXMT releases](https://github.com/3Shain/dxmt/releases)
- [Gcenx toolkit releases](https://github.com/Gcenx/game-porting-toolkit/releases)

Community or news, not independently verified:

- [TUAW: CrossOver ARM preview](https://www.tuaw.com/2026/08/02/crossover-goes-native-on-apple-silicon/)
- [cx-wine-builds](https://github.com/ohaiibuzzle/cx-wine-builds) (Wine built from CrossOver sources)
- [BEER-runtimes](https://github.com/JarJarJames/BEER-runtimes/releases/tag/4.0b3-winecx-26.3.0-2) (CrossOver 26.3 Wine with D3DMetal 4 beta)
