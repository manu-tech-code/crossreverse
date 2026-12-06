# Gap analysis: crossreverse vs CrossOver's architecture

Date: 2026-12-06. Reference: [crossover-architecture.md](crossover-architecture.md).

## Starting point

* The original target, `~/dev/crossunder`, **does not exist on disk**. It is not
  in the Trash and Spotlight cannot find it. The only trace is a stale entry in
  Craft Anything's `config.toml` project list. The user asked for a new project,
  `crossreverse`, instead, so this analysis compares an **empty repository**
  against CrossOver.
* What this Mac already has that crossreverse can use:
  * `/Applications/Game Porting Toolkit.app` → `wine64` = *wine-7.7 (Game Porting
    Toolkit 1.1)*, symlinked from `/opt/homebrew/bin`. It is old-style
    (`wine64` + `wine64-preloader`, not new WoW64), and it is usable as a first
    "runtime" for testing.
  * Toolchains: Swift 6.4 (arm64), Cargo 1.99, Python 3 (Homebrew).
  * CrossOver itself (for side-by-side behaviour checks only; we do not run our
    bottles on its binaries or ship anything from it).

> **Update 2026-12-06:** every row below has now been built. See the status
> table in [adoption-plan.md](adoption-plan.md) and the mapping in the README.

## Component-by-component

| CrossOver component (§ in report) | crossreverse today | Gap / what to build | Phase |
|---|---|---|---|
| Launcher-centred core: bottle resolution, lock, env, dispatch (§3.1) | — | `BottleLauncher`: resolve bottle → lock → upgrade check → build env → exec through the selected runtime | 1 |
| Bottle store: search path, `system.reg` marker, `default` symlink (§3.1, §4.2) | — | `BottleStore` over `~/Library/Application Support/crossreverse/Bottles` (+ optional extra roots) | 1 |
| Config format with layering and `${VAR}` expansion (§4.1) | — | Our own INI-style `bottle.conf` / `crossreverse.conf` with a reader/writer that keeps comments; layering global → user → bottle | 1 |
| Per-bottle `[EnvironmentVariables]` (§4.2, §5) | — | Same idea: bottle env section applied before computed env | 1 |
| Graphics back-end switch (§5) | — | `GraphicsBackend` enum (`wined3d`, `dxvk`, `dxmt`, `d3dmetal`). The launcher maps it to `WINEDLLPATH` prefixes and `WINEDLLOVERRIDES=…=n,b` from a **runtime manifest**. It is done launcher-side because we have no patched `cxcompatdb.so` | 1 (selection + plumbing), 5 (bundled back ends) |
| Runtime abstraction (CrossOver ships one Wine) | — | `WineRuntime`: a directory with `bin/wine64`/`wine`, `wineserver`, `lib/wine`, plus optional back-end dirs. Detects GPTK and user-supplied builds. Lets new WoW64 and old wine64 builds sit side by side | 1 |
| Templates per Windows version + INF setup (§3.2, §3.3) | — | `BottleTemplate` protocol. Phase 1 ships `win10_64` / `win11_64` / `win7_64` / `win10` built on `wineboot -i` + `winecfg /v` (Wine's own mechanism), plus our own `.reg` overlay. Our own INF comes later | 1 (basic), 3 (INF/hook scripts) |
| Upgrade-on-launch by timestamp (§3.1 step 5) | — | `[Bottle] RuntimeStamp`; when the runtime changes, run `wineboot -u` before launch | 1 |
| Hook scripts `scripts.d/NN.name` (§3.2 step 7) | — | Same convention, in user dir and per bottle | 3 |
| `cxbottle` ops: copy/rename/archive/restore/default/uuid (§3) | — | Phase 1: create/list/delete/default/rename/info. Archive (`.crbottle` tar.zst) and copy later | 1 / 2 |
| Quit/force-quit bottle | — | `wineserver -k` / `-w` through the launcher's `--ux` mode | 1 |
| Menus: `.lnk` → menu plist → launchers (§7) | — | Use upstream `winemenubuilder` output (XDG `.desktop` files) redirected into the bottle via `XDG_DATA_HOME`, then mirror it into `desktopdata/menus.json` | 2 |
| Launcher `.app` bundles (§7) | — | Template `.app` with a tiny launcher executable plus Info.plist keys (`CRBottle`, `CRCommand`) and an icon taken from the exe (`wrestool`/icoutils or our own PE icon parser). The in-process "alt loader" Dock trick needs a patched Wine, so it is deferred | 2 (basic), later (Dock name) |
| File associations (§7) | — | Mirror `HKCR` associations to LaunchServices via the generated launchers' `CFBundleDocumentTypes` | 2 |
| Recipe engine (CrossTie/C4P, §6) | — | Our own open recipe format (YAML/JSON): profile, dependencies, downloads with checksums, installer args, registry pre/post, winver, DLL overrides. We will **not** reuse CodeWeavers' CrossTie data | 3 |
| Per-app compat rule DB (§5, `cxcompatdb`) | — | Our own JSON rules (match exe suffix / Steam ID → env, DLL overrides, back end, arg rewrite), applied **in the launcher** before exec | 3 |
| GUI (Cocoa + embedded Python, §8) | — | GUI over the same core crate (no Python layer needed) | 4 |
| Bundled runtime and back ends (§2, §5) | — | Build or fetch upstream Wine (LGPL), DXVK + MoltenVK, DXMT (open source). **D3DMetal is not redistributable**: detect it in the user's own GPTK install instead of bundling it | 5 |
| Signing/entitlements/Rosetta (§9) | — | Hardened runtime with `allow-unsigned-executable-memory`, `disable-executable-page-protection`, `disable-library-validation` on the loader. Detect Rosetta and prompt to install it | 5 |
| App updates (Sparkle, §10) | — | Optional: Sparkle with our own feed and EdDSA key | 6 |
| Licensing / demo (§10) | — | **Out of scope by design.** crossreverse is the user's own tool; no licensing layer | — |

## What should change to match CrossOver's design

There is no existing code to change. The design decisions that carry over:

1. **The CLI comes first and the GUI is a client of it.** CrossOver's GUI only
   shells out to `SS/bin/*`. crossreverse will put everything in a library
   (`crossreverse-core`, Rust) with a CLI on top. The GUI later links the same library.
2. **One launch path.** Every way of starting a program (CLI, launcher app, file
   association, recipe step) goes through `BottleLauncher`.
3. **The bottle directory is the source of truth.** No central database. The
   bottle list is a directory scan, and bottle settings live in the bottle's own
   `bottle.conf`.
4. **Runtime choices are environment.** The graphics back end, msync and
   Rosetta AVX are stored as bottle environment variables and resolved at launch.

Two places where we differ on purpose:

* No patched Wine, so CrossOver's in-Wine `cxcompatdb.so` turns into
  launcher-side rules.
* Rust instead of Perl+Python, and a pluggable runtime instead of one bundled Wine.
