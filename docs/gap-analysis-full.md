# CrossOver 26.3 → CrossReverse: Complete Feature Gap Analysis

Evidence: REA-style inspection of the installed `~/Applications/CrossOver.app` (26.3.0) — GUI binary strings, `SharedSupport/CrossOver/bin` CLI inventory, `lib/python/*.pyc` module constants, `etc/CrossOver.conf`, `share/crossover/` data files (bottle templates, `crossover.tie`) — mapped against the CrossReverse source tree (`crates/*`).

Legend: ✅ present · 🟡 partial · ❌ missing

## 1. App catalog & recipes

| Feature | CrossOver evidence | CrossReverse | Gap |
|---|---|---|---|
| App compatibility database | `crossover.tie`: **5,308 app profiles**, 90,890 medals, categories, screenshots, contributor data | 6 TOML recipes (`steam`, `7zip`, `dotnet48`, `notepadplusplus`, `vcrun*`) | ❌ ~5,300 apps of coverage |
| CrossTie/C4P recipe format | XML `c4p` with signed `tie.pub` verification | own TOML format | ❌ cannot consume existing `.tie`/`.c4p` ecosystem |
| Community ratings (gold/silver/bronze medals per version/platform) | `<medal rating= platform= version= num= last=>` | none | ❌ |
| "Runs Great / Runs Well / Will Not Install" install-time gating | `CAT_COMPATIBLE/RECOMMENDED/INCOMPATIBLE` in `installtask` | `compat.rs` local rules only | 🟡 |
| Rating submission back to CodeWeavers | `ratingutils.pyc` → `codeweavers.com/bin/rest` | none | ❌ |
| Auto-update of recipes | `AutoUpdateCrossTies` pref + "recipes last updated on %@" | `update.rs` updates the *app*, not recipes | ❌ |
| Highlighted/featured apps | `<highlightedapps>` in `crossover.tie` | none | ❌ |
| Revoked apps / disabled licenses list | `<revokelist>`, `<disabledlicenses>` | n/a (no DRM by design) | — |
| Search & install from online catalog (Steam etc.) | `NSSearchField` + download profiles | `recipes search` over 6 local entries | 🟡 |
| `cxversion` min-version guard per recipe | `<cxversion product="cxoffice">` | none | ❌ |

## 2. Install engine

| Feature | CrossOver | CrossReverse | Gap |
|---|---|---|---|
| AIEngine (Application Installation Engine) | `cxaiengine.pyc`: task scheduler, env expansion, wineboot orchestration | `install.rs` linear install | 🟡 simpler |
| Dependency graph with cycle detection | `AIETask`/`AIETaskGroup`/`AIEScheduler`, `AddDependencyOverrides` | dependencies list per recipe, no override UI | 🟡 |
| Installer auto-detection in `~/Downloads` | `downloaddetector.pyc` (`download_globs`) | none — user must point at file | ❌ |
| CD/DVD install detection | `cddetector.pyc`, `CrossOver CD Helper.app`, `autorun` script | none | ❌ |
| Installed-app detection (registry Uninstall keys + file globs) | `appdetector.pyc` (`CurrentVersion\Uninstall`, `InstalledApplication`) | none — install result inferred from exit code | ❌ |
| `preinstallregistry` / `postinstallreboot` recipe steps | 2,680 preinstallregistry entries in tie | `import_registry` exists; no postinstall reboot | 🟡 |
| `installedkeypattern` / `installeddisplaypattern` (post-install verification) | 2,332/1,944 entries | none | ❌ |
| CrossTie URL scheme handler (`crossover://`) | `CrossTieURLHandler` | none (CLI-only installs) | ❌ |
| Untrusted recipe warning + sandboxed alt-loader execution | "Load untrusted CrossTie file?", `--enable-alt-loader … --untrusted` | none | ❌ |
| Steam install flow ("configured the bottle for installing via Steam") | `Installing via Steam` states | steam recipe exists, no guided flow | 🟡 |
| Missing-dependency fix-up dialog | `installMissingDependencies:withWindow:` | `doctor` reports, doesn't offer one-click fix | 🟡 |

## 3. Bottles

| Feature | CrossOver | CrossReverse | Gap |
|---|---|---|---|
| Bottle templates | 13 (win98→win11_64) as Perl modules with per-template associations, DXVK hash verification, upgrade logic (`upgrade_dxvk`, `upgrade_graphics_settings`, `needs_resync`) | `template.rs` (winver/arch based) | 🟡 no upgrade/migration logic |
| Bottle archive/export `.cxarchive` | GUI "Restore Bottle Archive", `cxbottle --tar/--cpio/--restore` | `bottle archive/restore` | ✅ |
| Bottle copy | `cxbottle --copy` | `bottle copy` | ✅ |
| Package as deb/rpm | `cxbottle --deb/--rpm` (Linux) | none | ❌ (macOS: minor) |
| Managed vs private bottles, `--default` selection, publish | `CX_MANAGED_BOTTLE_PATH`, "Bottle publish failed" | default bottle symlink only | 🟡 |
| UUID management | `cxbottle --new-uuid/--set-uuid/--get-uuid` | BottleID generated at create | 🟡 no re-uuid |
| Bottle repair (anti-virus quarantine) | "CrossOver will attempt to repair bottles damaged by anti-virus" | none | ❌ |
| Reboot bottle | `cxreboot`, "Reboot Bottle and …" toggles | `run wineboot` presumably; no explicit command | 🟡 |
| Force-quit bottle / kill all processes | "Force Quit Bottle", `ShutdownController` | `quit [--wait]` | 🟡 |

## 4. Graphics & performance

| Feature | CrossOver | CrossReverse | Gap |
|---|---|---|---|
| D3DMetal / DXVK / DXMT backends | yes | `graphics.rs` D3DMetal/Dxvk/Dxmt | ✅ |
| MoltenVK (MTLVK) Vulkan backend | "MoltenVK Vulkan backend" | not in `GraphicsBackend` enum | ❌ |
| DLSS for D3DMetal & DXMT | "DLSS for D3DMetal and DXMT. Requires Apple Silicon and macOS Tahoe/Sonoma" | none | ❌ |
| MSync toggle | "Enable/Disable MSync" + reboot | `sync msync/esync` env vars | ✅ |
| Auto best-graphics-backend | "Automatically use the best graphics backend" | not found | ❌ |
| Metal HUD toggle | `MTL_HUD_ENABLED=1`, `metalHudSelected:` | none | ❌ |
| Retina/high-resolution mode | "Enable/Disable High Resolution Mode" per bottle | none (only `EmulateModes` classic-resolution emulation) | ❌ |
| DXVK built-in hash verification per bottle template | `%builtin_dxvk_hashes` | sha256 of downloads only | 🟡 |
| GPTK detection & `ROSETTA_ADVERTISE_AVX=0` | yes | `doctor` detects GPTK | ✅ |

## 5. Desktop integration

| Feature | CrossOver | CrossReverse | Gap |
|---|---|---|---|
| Start Menu → Mac launcher apps | `cxmenu`/`CXMenuMacOSX.pm` | `desktop.rs` launcher sync | ✅ |
| File associations (double-click `.doc` → bottle app) | `cxassoc`, `cxwinassoc`, associations helper app bundles | `registry::associations` read; generates document-open helper | 🟡 |
| Menu Helper / Bottle Helper apps | `Menu Helper.cpbz2`, `Bottle Helper.cpbz2` | custom `open` applets | ✅ |
| Dock badge / launcher feedback | `LaunchFeedbackInfo` | none | ❌ (cosmetic) |
| Terminal-in-bottle | `cxgarcon-terminal` | `open_in_terminal` (GUI) + `shell` (CLI) | ✅ |

## 6. Control panels & runtimes

| Feature | CrossOver | CrossReverse | Gap |
|---|---|---|---|
| Built-in control panel DB (winecfg, taskmgr, cxcplinfo, wineboot) | `ControlPanelDB`, `control-panel.db` | `run winecfg` presumably possible; no curated panel list | 🟡 |
| Runtime component install (corefonts, d3dx9, vcrun, dotnet…) via recipes | dependency profiles in tie (4,368 predependency edges) | `component add/install` (DXVK/DXMT) + 6 recipes | 🟡 |
| Runtime engine updates (Wine versions) | product Sparkle updates | `runtime install/add` pluggable | ✅ (different model) |

## 7. Diagnostics & support

| Feature | CrossOver | CrossReverse | Gap |
|---|---|---|---|
| Rosetta auto-install sheet | runs `softwareupdate --install-rosetta --agree-to-license` | `doctor` prints the command | 🟡 |
| System diagnostics (`cxdiag`) | checks 32/64-bit libs, OpenGL, disk, perl, packaging | `doctor` (Rosetta, runtimes, D3DMetal, components, bottles) | 🟡 different checks |
| Linux distro fixes database | `cxfixes.xml` + parser/objects/dialog | none (macOS-only target) | — |
| Debug log channels & viewer | `--debugmsg`, `CX_DEBUGMSG`, `cxlogfilter`, log viewer links | env-var based only | 🟡 |
| Send support diagnostics | `cxgetsysinfo`, support/ticket/phone links in GUI | none | ❌ |
| Antivirus scanning of Windows files | `cxavscan`, `AntiVirusScan`/`AntiVirusCommand` conf | none | ❌ |

## 8. Product & licensing

| Feature | CrossOver | CrossReverse | Gap |
|---|---|---|---|
| License/registration, demo mode, buy-support nag | `RegistrationController`, `DemoRegisterController`, `BuySupportNagController` | deliberately out of scope | — |
| Sparkle auto-update with license renewal | `CXSparkleUserDriver`, `SUAppcastItem` | JSON update feed + `update download` | ✅ (manual check only 🟡) |
| sudo helper for admin bottles | `cxsu`, `/etc/sudoers.d/10-cros-nopasswd` | none | ❌ |
| i18n | 35+ languages (`.lproj`, localized strings in tie) | English only | ❌ |

## Priority shortlist (impact × effort)

1. **Installer auto-detection in `~/Downloads`** — biggest UX gap for the "install a game" flow that motivated this project.
2. **Post-install detection** (`installedkeypattern`): registry Uninstall-key scan → know an install actually succeeded (the exact failure we hit with FitGirl).
3. **App catalog**: import/convert CrossTie profiles (converter `.tie`→TOML) to inherit 5,308 apps, plus recipe auto-update feed.
4. **Graphics parity**: MoltenVK backend, Retina high-res mode, Metal HUD, DLSS toggles, auto-backend.
5. **Rosetta one-click install** in `doctor --fix`.
6. **Control panel launchers** (winecfg/taskmgr/regedit) in GUI bottle view.
7. **Bottle repair** (re-run template `setup` to restore quarantine-deleted files).
8. **i18n** once feature set stabilizes.
