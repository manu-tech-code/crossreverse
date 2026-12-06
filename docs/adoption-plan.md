# Adoption plan (approved)

Each phase ends with something that can be tested. Everything is built on
upstream, open-source parts: Wine (LGPL), DXVK, MoltenVK and DXMT. Nothing is
copied from CodeWeavers.

Language: **Rust** (Cargo workspace), chosen by the user on 2026-12-06. It
matches Craft Anything. The GUI in phase 4 links `crossreverse-core` directly
(egui) or through a C ABI from SwiftUI.

Status: plan approved on 2026-12-06. **All phases are built** (2026-12-06):

| Phase | Status | Verified on real Wine (GPTK 1.1 / wine-7.7) |
|---|---|---|
| 1 Core + CLI | done | bottle create, `cmd /c ver` → Windows 10 |
| 2 Desktop integration | done | Wine-made `.lnk` → launcher app with icon → opening it starts Notepad |
| 3 Recipes, compat, hooks | done | recipe set winver (→ 6.1.7601), imported registry, our `.lnk` opened by Wine |
| 4 GUI | done | bottle created from the app; bottle, install and runtimes views rendered |
| 5 Runtimes, doctor, signing | done | `doctor` all green; bundled app built and ad-hoc signed |
| 6 Updates | done | file-feed tests; no public feed configured yet |

Not done, and why:
- **Dock name via an in-process loader**: needs a patched Wine. Launchers
  are AppleScript applets, so the Dock shows Wine's process name.
- **Developer ID signing and notarisation**: needs the user's Apple
  Developer account. `scripts/bundle.sh` supports both through
  `CODESIGN_IDENTITY` / `NOTARY_PROFILE`.
- **A bundled Wine build**: CrossReverse installs runtimes on request
  (`runtime install`) instead of shipping one.

## Phase 1: Core engine + `crossreverse` CLI
* `crossreverse-core` crate:
  * `ConfigFile`: an INI reader/writer that keeps comments, with layering and
    `${VAR}` expansion.
  * `BottleStore`: bottle roots, `system.reg` marker, `default` symlink.
  * `Bottle` + `bottle.conf` schema (`[Bottle]`, `[EnvironmentVariables]`).
  * `WineRuntime` detection: GPTK and custom paths, both old `wine64` and new
    WoW64 layouts.
  * `GraphicsBackend` and its resolution into `WINEDLLPATH`/`WINEDLLOVERRIDES`.
  * `BottleLock`: per-bottle `flock`.
  * `BottleLauncher`: environment build, upgrade-on-runtime-change, and run
    modes `exe`, `start` (document), `unix` (command inside the bottle env),
    `wineserver -k/-w`.
  * `BottleTemplate`: win7_64, win10_64, win11_64 and win10 (32-bit), built on
    `wineboot -i` + `winecfg /v` + a `.reg` overlay.
* `crossreverse` CLI: `runtime list|add`, `bottle create|list|info|delete|rename|default|set|env`,
  `run`, `start`, `shell`, `quit [--force]`.
* Tests: unit tests for config, store, env building and back-end resolution
  (no Wine needed), plus a live smoke test that creates a bottle with the GPTK
  `wine64` and runs `cmd /c ver`.

## Phase 2: Desktop integration
Mirror the Start Menu through `winemenubuilder` (`XDG_DATA_HOME` redirected into
the bottle) into `desktopdata/menus.json`. Generate launcher `.app` bundles with
exe icons, file associations through the launchers' document types, and bottle
archive/restore/copy.

## Phase 3: Recipes + compat rules
Our own open recipe format (dependencies, downloads with SHA-256, installer
args, registry pre/post, winver, DLL overrides), a dependency resolver, and an
install runner. Also a compat rules JSON applied in the launcher, and
`scripts.d` hooks.

## Phase 4: GUI (egui, or SwiftUI over a C ABI)
A bottle list, a bottle view showing launchers and settings (Windows version,
graphics back end, msync, high resolution), an install flow over recipes,
drag-and-drop of `.exe` files, logs, and "Open Terminal in bottle".

## Phase 5: Runtime packaging, signing, Rosetta
Build or bundle an upstream Wine runtime with new WoW64, DXVK+MoltenVK and DXMT.
Detect D3DMetal in the user's GPTK install (it is not redistributable). Hardened
runtime entitlements, notarisation, and a Rosetta check and prompt.

## Phase 6 (optional): Updates
Sparkle with our own appcast and EdDSA key, and a runtime/recipe update channel.
