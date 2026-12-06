# CrossOver 26.3 architecture (reverse-engineered)

Target: `~/Applications/CrossOver.app`, `CFBundleVersion 26.3.0.39832`,
`BuildTag cxoffice-26.3.0rc2`, `BuildTimestamp 20260715T103801Z`
(from `Contents/SharedSupport/CrossOver/etc/CrossOver.conf`).
Analysed on 2026-12-06 by static inspection only: file layout, plists, the
shipped Perl and shell scripts, `strings`/`otool`/`codesign` on binaries, and
symbol names in the compiled Python modules. I did not run CrossOver.

**Purpose and limits.** This document describes *design*: the parts, how they
talk, and the on-disk formats. It exists so crossreverse can build a compatible
*architecture* on top of upstream Wine (LGPL). It does not copy CodeWeavers code,
art, branding or data files (CrossTie database, compat DB, `cxfixes.xml`). It
also does not describe how to get around licensing, the demo timer, or signature
checks. Those are documented below only so we know where they sit.

Evidence notation: `SS/` = `Contents/SharedSupport/CrossOver/`.
**Observed** = read directly from a file. **Inferred** = deduced from names or
strings and not confirmed by running the app.

---

## 1. Big picture

CrossOver is four layers stacked on each other. Each layer talks to the one
below only through **command-line tools, environment variables and files on disk**.
No layer links to another layer's code.

```
┌──────────────────────────────────────────────────────────────┐
│ 1. GUI front end  Contents/MacOS/CrossOver (universal, ObjC) │
│    + embedded Python 3.13 (Frameworks/Python.framework)       │
│    + business logic in SS/lib/python/*.pyc                     │
│    + Sparkle 2 updater (Frameworks/Sparkle.framework)          │
└───────────────┬──────────────────────────────────────────────┘
                │ spawns CLI tools with --bottle <name>, reads plists/confs
┌───────────────▼──────────────────────────────────────────────┐
│ 2. "cx" CLI toolkit  SS/bin/*  (Perl 5 + SS/lib/perl/*.pm)    │
│    wine (launcher), cxbottle, cxmenu, cxassoc, cxstart, ...   │
│    bottle templates SS/share/crossover/bottle_templates/*     │
└───────────────┬──────────────────────────────────────────────┘
                │ sets WINEPREFIX, WINEDLLPATH, WINELOADER, CX_* env, execs
┌───────────────▼──────────────────────────────────────────────┐
│ 3. Patched Wine  SS/bin/wineloader, wineserver, SS/lib/wine/* │
│    x86_64 only, new-style WoW64 (no i386-unix)                │
│    + cxcompatdb.so (per-app rules + graphics backend picker)  │
└───────────────┬──────────────────────────────────────────────┘
                │ DLL redirection by backend
┌───────────────▼──────────────────────────────────────────────┐
│ 4. Graphics/media translation                                 │
│    wined3d (built in) | DXVK→MoltenVK | DXMT (D3D11→Metal)    │
│    | D3DMetal (Apple GPTK)    + GStreamer, SDL2, MoltenVK     │
└──────────────────────────────────────────────────────────────┘
```

Two extra moving parts sit beside the stack:

* **Launcher helper apps.** Per-shortcut `.app` bundles made from a template
  (`Resources/Menu Helper.cpbz2`). They host the Wine loader *in-process*, so a
  Windows program gets its own Dock icon and name. See §7.
* **Data-driven install engine (CrossTie / C4P).** A large signed XML catalogue
  of app recipes (`SS/share/crossover/data/crossover.tie`). The Python engine
  `cxaiengine`/`cxaiecore` runs these recipes. See §6.

---

## 2. App bundle layout

| Path | What it is | Evidence |
|---|---|---|
| `Contents/MacOS/CrossOver` | 2.4 MB universal (x86_64+arm64) Cocoa binary; `NSPrincipalClass = CXApplication` | `file`, Info.plist |
| `Contents/Frameworks/Python.framework` (3.13) | Embedded interpreter, linked by the GUI | `otool -L` → `@loader_path/../Frameworks/Python.framework/Versions/3.13/Python` |
| `Contents/Frameworks/Sparkle.framework` (2.4.1) | Auto-update | `otool -L`, `SUFeedURL` |
| `Contents/Resources/*.nib` | UI: `MainWindow`, `BottleView`, `NewBottle`, `InstallOptionsSheet`, `PackageView`, `RunCommand`, `Preferences`, `DemoNag`, `SerialCodeRegister`, `RosettaInstallation`, `LoadingCrossTieSheet`, … | `ls Resources/Base.lproj` |
| `Contents/Resources/libcxsetup.py` | Bridge class `CXSetup(Foundation.NSObject)` that imports the Python modules and exposes them to ObjC (PyObjC style) | file content |
| `Contents/Resources/{Menu,Bottle} Helper.cpbz2` | bzip2'd **odc cpio** of a template `.app` used to build launchers | `file`, `bzcat \| cpio -t` |
| `SS/bin -> CrossOver-Hosted Application/` | CLI toolkit + Wine binaries (§3) | symlink |
| `SS/lib/wine/{i386-windows,x86_64-windows,x86_64-unix}` | Wine PE and Unix modules | `ls` |
| `SS/lib/dxvk/{i386,x86_64}-windows` | DXVK `d3d9/10/10_1/10core/11.dll` | `ls` |
| `SS/lib/dxmt/{i386,x86_64}-windows, x86_64-unix` | DXMT `d3d11/d3d10core/dxgi/winemetal.dll` (+`nvapi64`, `nvngx` on 64-bit), `winemetal.so` | `ls` |
| `SS/lib64/apple_gptk/external/D3DMetal.framework`, `libd3dshared.dylib` | Apple D3DMetal | `ls` |
| `SS/lib64/apple_gptk/wine/x86_64-unix/atidxx64.so -> ../../external/libd3dshared.dylib` | GPTK glue | `ls -l` |
| `SS/lib64/*.dylib` | Host libraries: GStreamer, GLib, GnuTLS, FreeType, **libMoltenVK**, SDL2, libinotify | `ls` |
| `SS/lib/perl/*.pm` | Perl library: `CXBottle`, `CXConfig`, `CXRWConfig`, `CXMenu*`, `CXAssoc*`, `CXUpgrade`, … | `ls` |
| `SS/lib/python/*.pyc` | GUI logic: `bottlemanagement`, `bottlewrapper`, `installtask`, `cxaiengine`, `c4profiles`, `demoutils`, … | `ls` |
| `SS/share/crossover/bottle_templates/<winver>[_64]/` | One Perl module + `setup` script per Windows version (win98 … win11_64) | `ls` |
| `SS/share/crossover/bottle_data/` | `cxbottle.conf` (template config), `crossover.inf` (registry/DLL setup INF) | `ls` |
| `SS/share/crossover/data/` | `CrossOver.conf` defaults, `crossover.tie` (24 MB), `unknown.tie`, `cxfixes.xml`, `tie.pub` | `ls` |
| `SS/etc/CrossOver.conf` | Global product config (see §4.1) | file |

Info.plist registers document types `.cxarchive` (bottle archive), `.lnk`,
`com.microsoft.windows-executable`, `.c4p` (install profile), `.tie`/`.tie-CrossOver`
(CrossTie), `public.volume` (CDs). It also registers URL schemes
`com-codeweavers-crossover-crosstie` (web "Install with CrossOver" links) and
private `com.codeweavers.private-CrossOver-app-scheme`. Exported UTI:
`com.codeweavers.crossover.log` (`.cxlog`).

---

## 3. The CLI toolkit: the real core

All bottle operations go through `SS/bin`. Most tools are Perl. The binaries are:
`wineloader`, `wineserver`, `cxbounce`, `cxgettext`, `cabextract`, `unrar`,
`ps2pdf_gs` (all x86_64 Mach-O, `file`).

| Tool | Role |
|---|---|
| `wine` (Perl, 1247 lines) | **The single entry point for running anything in a bottle.** `cxstart`, `regedit`, `regsvr32` and `autorun` are symlinks to it and dispatch on `$0`. |
| `cxbottle` | Create, delete, copy, rename, archive (`--tar`/`--cpio`/`--deb`/`--rpm`), restore, set the default bottle, query status, manage UUIDs. |
| `cxmenu` | Mirror the Windows Start Menu into native menus (one back end per OS). |
| `cxassoc` | Mirror Windows file associations into native associations. |
| `wineshelllink` | Called *by Wine* when an app creates a `.lnk`; forwards to `cxmenu`. |
| `cxwinassoc`, `cxnativeopen` | Open documents in both directions (Windows → macOS and back). |
| `cxavscan` | Optional antivirus scan before launch (`AntiVirusScan` in config). |
| `cxuninstall`, `cxreboot`, `cxsu`, `cxtemplate`, `cxgetsysinfo`, `cxlogfilter`, `cxmessage` | Support tools. |

### 3.1 `wine` launcher: what it does on every launch (Observed, `SS/bin/wine`)

1. **Locate `CX_ROOT`** from its own path (`locate_cx_root`).
2. **Pick a bottle.** `--bottle NAME` or `$CX_BOTTLE`, else `default`.
   `default` is a **symlink** inside the bottles directory. Its target name
   becomes the real bottle name (`CXBottle::setup_bottle_wineprefix`).
3. **Find the bottle directory.** Search the colon-separated
   `CX_BOTTLE_PATH` (private, default `~/Library/Application Support/CrossOver/Bottles`)
   and then `CX_MANAGED_BOTTLE_PATH` (`/Library/Application Support/CrossOver/Bottles`).
   A directory counts as a bottle **if it contains `system.reg`** (`find_bottle`).
4. **Lock the bottle** with a named lock (`CXBottle::lock_bottle`), so that
   environment setup and upgrades are serialised.
5. **Upgrade check.** If `[CrossOver] BuildTimestamp` ≠ `[Bottle] Timestamp`
   in `cxbottle.conf`, run `<template>/setup --upgrade` before launching.
   Managed (multi-user) bottles instead run the `Updater` to refresh a per-user **stub**.
6. **Build the environment:**
   * Apply `[EnvironmentVariables]` from `cxbottle.conf` first
     (`CXBottle::set_environment`), so the computed values below win.
   * `WINEPREFIX` = realpath of the bottle.
   * `WINEDLLPATH` = `lib/wine/x86_64-windows` (when `WineArch=win64`), then
     `lib/wine/i386-windows`, then `lib/wine`. The script checks for
     `lib/wine/aarch64-unix/ntdll.so` to pick an `aarch64` host. That
     directory is absent in 26.3, so the host is always x86_64 (§9).
   * `WINELOADER`/`WINESERVER` = the bundled binaries; `WINEWRAPPER` = `winewrapper.exe`.
   * `PATH` prepended with `CX_ROOT/bin`.
   * `CX_APPLEGPTK_LIBD3DSHARED_PATH` = `lib64/apple_gptk/external/libd3dshared.dylib`.
   * `GST_PLUGIN_SYSTEM_PATH` = `lib64/gstreamer-1.0`; `GST_REGISTRY` in the user dir.
   * `DOTNET_EnableWriteXorExecute=0` (.NET 7/8 under Rosetta).
   * `ROSETTA_ADVERTISE_AVX=1` unless the user set it to `0`/empty, in which case it is unset.
   * `WINEDEBUG` from `--debugmsg`. When logging is on, the defaults are
     `+timestamp,+pid,+seh,+unwind,+process,+module,+loaddll,+threadname`.
   * `WINEDLLOVERRIDES` from `--dll`. `CX_WINDOWS_VERSION` from `--winver`.
   * `CX_INITIALIZED="$uid:$bottle"` guards against setting this up twice in child processes.
7. **Dispatch** to one of these mutually exclusive modes:
   * `--start <file|lnk>`: open through Windows associations (`start.exe`);
   * `--cx-app <exe>`: Windows app with CX hooks;
   * `--wl-app` / `--wl32-app`: plain Wine app, 64-bit or 32-bit;
   * `--ux-app <cmd>`: Unix command run inside the bottle environment
     (for example `wineserver -w`);
   * `--wait-all`, `--update-only`, `--demo-status`, `--demo-nag`.

   Modifiers: `--desktop` (virtual desktop), `--workdir`, `--wait-children`,
   `--new-console`, `--enable-alt-loader` (Dock helper, §7), `--untrusted`,
   `--cx-log FILE`.

**Design takeaway:** one launcher owns bottle resolution, locking, upgrade and
environment. The GUI, launchers, menus and associations all go through it.

### 3.2 Bottle creation: `cxbottle --create --template win10_64` (Observed)

From `bottle_templates/win10_64/CXBT_win10_64.pm::create`:

1. Copy `bottle_data/cxbottle.conf` and append to `[Bottle]`: `BottleID`
   (unique id), `Timestamp`, `Encoding`, `Template`, `Description`, `Updater`,
   `MenuRoot`/`MenuStrip` (from global `[BottleDefaults]`), `MenuMode=ignore`,
   `AssocMode=ignore`, `WineArch=win64|win32`.
2. Write a stub `system.reg` (`WINE REGISTRY Version 2` / `#arch=win64`) at
   once. This avoids a race, because bottle detection keys on `system.reg`
   and wineserver saves the real one late.
3. `wine --wl-app rundll32.exe setupapi.dll,InstallHinfSection Win10Install 128 crossover.inf`.
   The same runs through `--wl32-app` for 32-bit. Win10Install comes from
   `{win98|win2000|winxp|vista|win7|win8|win10|win11}Install`. The INF sets the
   Windows version info, DLL overrides (`[WineDllOverridesReg]`), colours, ODBC
   and shell registration.
4. Point `dosdevices/y:` at `$HOME`.
5. Pipe extra registry settings into `wine --wl-app regedit.exe -`. Example:
   the Outlook `DenyShellExecute` list from `[BottleDefaults] BlockedExtensions`.
6. `wine --ux-app wineserver -w` to flush the registry.
7. `run_bottle_hooks(["create", templatedir])`: run executables named
   `NN.name` in `CX_ROOT/support/scripts.d`, `~/Library/Application Support/CrossOver/scripts.d`
   and `<bottle>/scripts.d`, in sorted order.

**Upgrade** (`upgrade`) re-runs `[DefaultInstall]` from the INF, migrates
config keys, and removes old copied DXVK DLLs (`upgrade_dxvk`, checking MD5
hashes). It also migrates graphics settings:
`WINEDXVK=1 → CX_GRAPHICS_BACKEND=dxvk`, `WINED3DMETAL=1 → CX_GRAPHICS_BACKEND=d3dmetal`,
`WINEESYNC=1 → WINEMSYNC=1`.

### 3.3 Templates are plug-ins

Each template is a Perl package with a fixed interface:
`new`, `query("introspect") → {properties:{category:"crossover"}}`,
`create`, `upgrade`, `needs_resync`, and a `setup` script that takes
`--create | --upgrade [--description] [--updater] [--old-version]`.
The launcher finds the template through `[Bottle] Template`.

---

## 4. On-disk formats

### 4.1 Config file format (`CrossOver.conf`, `cxbottle.conf`)

An INI dialect parsed by `CXConfig`/`CXRWConfig`:
`[Section]`, then `"Key" = "Value"` with **both sides quoted**. `;;` starts a comment.
`${VAR}` expands environment variables. Several files are layered:
`SS/etc/CrossOver.conf` → `~/Library/Application Support/CrossOver/CrossOver.conf`
→ the bottle's `cxbottle.conf`. The read-write class keeps comments when it saves.

Global sections (Observed, `SS/etc/CrossOver.conf`):
`[CrossOver]` (`BottlePath`, `ManagedShortcutDirs`, `MenuIgnoreList`,
`MIMEIgnoreList`, `ExtIgnoreList`, `AntiVirus*`, proxies, `ProductVersion`,
`BuildTag`, `BuildTimestamp`), `[MIMEAliases]`, `[Wine]` (`BinPath`, `LibPath`,
`DllPath`, `LDPreload`), `[BottleDefaults]` (`MenuRoot="/Windows Applications"`,
`MenuStrip=1`, `OutlookSecurity`, `BlockedExtensions`).

### 4.2 Bottle directory

`~/Library/Application Support/CrossOver/Bottles/<Name>/`:

```
cxbottle.conf          bottle config (below)
system.reg user.reg userdef.reg   Wine registry hives (system.reg = "is a bottle" marker)
drive_c/               C: drive
dosdevices/            c: -> ../drive_c, y: -> $HOME, z: -> /
desktopdata/cxmenu/cxmenu_macosx.plist   menu entries mirrored for the GUI
desktopdata/cxassoc/cxassoc_macosx.plist association entries
windata/               Windows-side shared data
scripts.d/             optional per-bottle hooks
.wineserver            server socket dir (removed on managed sync)
Bottles/default -> <Name>   default-bottle symlink (one level up)
```
Evidence: `cxbottle.conf [ManagedUpdatePolicy]` patterns; GUI strings
`%@/desktopdata/cxmenu/cxmenu_macosx.plist`,
`%@/desktopdata/cxassoc/cxassoc_macosx.plist`; `CXBT_*::create`.

`cxbottle.conf` sections (Observed, `bottle_data/cxbottle.conf`):

* `[Bottle]`: `Version`, `Timestamp`, `BottleID`, `Encoding`, `Description`,
  `Template`, `WindowsVersion`, `WineArch`, `Updater`, `ManagedLinkType`,
  `MenuRoot`, `MenuStrip`, `MenuMode`, `AssocMode`, `AllowUntrusted`.
* `[EnvironmentVariables]`: **this is where per-bottle runtime choices live**:
  `CX_GRAPHICS_BACKEND`, `WINEMSYNC`, `D3DM_ENABLE_METALFX`, `ROSETTA_ADVERTISE_AVX`
  and others (`bottlewrapper.pyc` strings).
* `[ManagedUpdatePolicy]`: regex → `Delete | Ignore | Link | LinkDir | Copy | Registry`
  with modifiers `ReplaceFiles, ReplaceDirs, ReplaceConflicting`. This drives
  how a read-only *managed* bottle is copied into per-user *stub* bottles.

### 4.3 Bottle archive `.cxarchive`

A tar/cpio of the bottle produced by `cxbottle --tar/--cpio`. `--restore` unpacks
it and `--new-uuid` re-keys it (Observed: `cxbottle` options).

---

## 5. Graphics and runtime back ends: chosen per bottle

**Selection** (Observed):

1. The GUI writes `CX_GRAPHICS_BACKEND` into the bottle's `[EnvironmentVariables]`
   (`bottlewrapper.pyc`: `setGraphicsBackendD3DMetal`, `setGraphicsBackendDXVK`,
   `isD3DMetalAvailable`, `STATUS_GRAPHICS_BACKEND_*`). It writes `WINEMSYNC`
   too (`_enable_msync`).
2. The `wine` launcher exports it like any other bottle variable.
3. Inside Wine, **`lib/wine/x86_64-unix/cxcompatdb.so`** reads it.
   Strings: `CX_GRAPHICS_BACKEND`, `CX_ACTIVE_GRAPHICS_BACKEND`,
   `set_graphics_backend`, `using %s as the graphics backend`,
   `%s was set as the graphics backend but it is unusable`. Valid values are
   `wined3d | dxvk | dxmt | d3dmetal`. Each value maps to a DLL search root:
   `lib/dxvk`, `lib/dxmt`, `lib64/apple_gptk/wine`, or built-in Wine.
   Inferred: the module redirects the load path of `d3d9/10/11`, `dxgi` and
   `nvngx` to the matching directory, and exports `CX_ACTIVE_GRAPHICS_BACKEND`
   so child processes and the GUI can see the result.

| Back end | Components | APIs |
|---|---|---|
| `wined3d` | Wine's own D3D→OpenGL (in `lib/wine`) | D3D1–11 |
| `dxvk` | `lib/dxvk/*` + `winevulkan.so` → `lib64/libMoltenVK.dylib` (`CX_LIBVULKAN`, "Vulkan: MTLVK") | D3D9–11 |
| `dxmt` | `lib/dxmt/*` + `winemetal.so` (Metal bridge) | D3D10/11, NVAPI/NGX stubs |
| `d3dmetal` | Apple `D3DMetal.framework` + `libd3dshared.dylib`; `nvngx.dll` redirected for DLSS→MetalFX (`redirect_nvngx_to_d3dmetal`, `D3DM_ENABLE_METALFX`) | D3D11/12 |

`cxcompatdb.so` also runs a **per-app compatibility database**
(`%s/compatdb-%d.dat`, versioned, verified against `share/crossover/data/tie.pub`).
Rules match on an exe path suffix or a Steam game ID, and on the OS. Each rule
holds a list of *hacks*:

* `env_vars {vars:{…}}`
* `dll_overrides {overrides:[…]}`
* `graphics_backend {backend, force}`
* `replace_exe_path {substring, replacement}`
* `append_cmd_line {append, insert, required_args, forbidden_args}`

The first matching rule wins (`first_matching_hack`). The rules apply inside
the process at startup (`apply_in_process_hacks`).
Evidence: the strings listed in this section.

**Sync primitives:** `WINEMSYNC=1` (Mach-semaphore sync, `ntdll.so` contains `msync`).
Older `WINEESYNC` is migrated to it.

---

## 6. Installer engine: CrossTie / C4P

* **Format:** XML, root `<c4p>`. Each `<app appid="com.codeweavers.c4.N" timestamp=…>`
  holds `<name>`, `<cxversion>`, an `<appprofile>` (category, flags,
  `bottletemplate`, `steamid`, `installedkeypattern`,
  `installeddisplaypattern`, `predependency`/`postdependency`, `cxdiagcheck`,
  `defaulteassoc`/`alteassoc`, `skipmenu`/`skipassoc`, `appbottlegroup`) and an
  `<installprofile>` (`downloadurl`/`downloadglob`, `installerglob`, `cdglob`,
  `installerenvironment`, `installerdlloverrides`, `installerwinver`,
  `preinstallregistry`/`postinstallregistry`, `filestocopy`, `lnkfile`/`shortcut`,
  `postregisterdll`, `prermfakedll`, `postinstallreboot`, `useif` conditions).
  Counts in 26.3: 5,308 apps; the top tags are `medal` (ratings), `name`,
  `description` and `bottletemplate`.
* **Integrity:** a trailing `<!-- Signature … -->` comment, an RSA signature
  checked against `tie.pub` (Observed at file end; key in `data/tie.pub`).
* **Engine** (`installtask.pyc`, `cxaiengine.pyc`, `cxaiecore.pyc` symbols):
  1. resolve the profile and its dependency graph (`_getmissing_dependencies`,
     `_break_dependency_loops`);
  2. pick an existing bottle or create one from `bottletemplate`
     (`_pick_new_bottle`, `GetCreateNewBottle`);
  3. download or locate the installer (`create_download_task`, `find_installers`,
     media/CD scan);
  4. run the steps in `cxaiecore`: `setup_registry_pre`, `setup_winver`,
     `setup_drive_letter`, `run_installer_and_check`, `remove_fake_dlls`,
     `register_dlls`, `create_lnk_files`, `copy_files`, `setup_registry_post`,
     `collate_menus_and_assocs`, then cleanup steps.
* **Entry points:** drag an `.exe` onto the window, open a `.tie` file, or follow a
  `com-codeweavers-crossover-crosstie:` URL (`CrossTieURLHandler`).
* `unknown.tie` is the fallback profile for unlisted apps.
* `cxfixes.xml` maps missing host libraries to package commands for each distro.
  This matters for Linux and is mostly unused on macOS.

---

## 7. Launchers, menus and associations

Pipeline (Observed and Inferred):

1. A Windows installer creates a `.lnk`. Wine calls `wineshelllink`, which calls
   `cxmenu`.
2. `cxmenu`, through `CXMenuMacOSX.pm`, writes the entry into
   `<bottle>/desktopdata/cxmenu/cxmenu_macosx.plist`. Folder nesting follows the
   Start Menu, with `MenuStrip` levels removed.
3. The GUI watches that plist (`MostRecentCXMenuPlist`, `BottleMenuHandler`,
   `LauncherIconUtils`) and shows launchers in the bottle view.
4. To make a Dock/Finder launcher, the GUI unpacks
   `Resources/Menu Helper.cpbz2` (odc cpio + bzip2) with `ditto`. It then writes
   the Info.plist keys `CXHelperAppBottleName`, `CXHelperAppBottleTag` and
   `CXHelperAppVersion`, plus an icon taken from the exe.
5. **Launch.** The helper (`NSPrincipalClass CXFBHelperApp`, x86_64) runs
   `wine --bottle … --enable-alt-loader …`. `winewrapper` sends the wineserver
   socket back over `CX_ALT_LOADER_SOCKET`. The helper then `dlopen`s the Wine
   loader and calls `__wine_main` **inside its own process**. As a result, the
   Dock shows the helper's name and icon instead of "wine64-preloader".
   Strings: `WineLoaderClientConnection`, `readLengthPrefixedBuffer:`,
   `Failed to find symbol '__wine_main'`, `CX_LAUNCHER_BUNDLE_NAME`,
   `DisableWineIntegration`.
6. Associations follow the same path through `cxassoc` →
   `desktopdata/cxassoc/cxassoc_macosx.plist`, controlled by `AssocMode`
   and `[CrossOver] ExtIgnoreList`/`MIMEIgnoreList`/`[MIMEAliases]`.

Menu and association back ends are pluggable Perl modules per platform
(`CXMenuMacOSX`, `CXMenuXDG`, `CXMenuDebian`, `CXMenuCDE`, `CXMenuWindows`, …),
all behind the `CXMenu` interface: `detect/install/query/uninstall/removeall/finalize`.

---

## 8. GUI internals

* Cocoa/ObjC shell classes: `CXApplication`, `BottleViewController`,
  `PackageViewController`, `InstallOptionsSheetController`, `LauncherIconView`,
  `CXSourceList`, `CXUpdater`/`CXSparkleUserDriver`, `CrossTieURLHandler`,
  `DemoNagController`, `DemoRegisterController`.
* Model and logic in Python, called through `CXSetup`: `bottlecollection`
  (watches the bottles dir with `cxfsnotifier`), `bottlewrapper` (one object per
  bottle, an operation queue, `QuitBottleOperation`, `ForceQuitBottleOperation`,
  `RenameBottleOperation`, settings such as Windows version, msync, high
  resolution/`RetinaMode`, `LogPixels`, graphics back end), `bottlemanagement`
  (create, copy, archive by calling `cxbottle`), `installtask`, `c4profilesmanager`.
* The GUI never calls Wine directly. It spawns `SS/bin/*` with `--bottle %@`,
  and asks the bundled `wineserver -k` to quit a bottle (Inferred from
  `QuitBottleOperation` plus the CLI design).
* "Open Terminal in bottle" uses AppleScript to drive Terminal
  (`NSAppleEventsUsageDescription`, string `do script "exec /bin/bash -l"`).

---

## 9. Architecture, Rosetta, signing and entitlements

* **Wine is x86_64 only**: `wineloader`, `wineserver`, `lib/wine/x86_64-unix/*`.
  On Apple Silicon it **runs under Rosetta 2**. The GUI is universal. There is
  no `i386-unix`, so 32-bit Windows code runs through **new WoW64** (32-bit PE
  in `i386-windows` with the 64-bit Unix side). A `RosettaInstallation.nib`
  sheet offers to install Rosetta.
* **Signing:** Developer ID `CodeWeavers Inc. (9C6B7X7Z8E)`, hardened runtime
  (`flags=0x10000(runtime)`), notarised and stapled (`codesign -dvv`, `spctl`).
* **Entitlements:**
  * GUI: `cs.allow-unsigned-executable-memory`, `automation.apple-events`,
    `device.camera`, `device.audio-input`.
  * `wineloader` (identifier `com.codeweavers.CrossOver.wineloader`): adds
    `cs.disable-executable-page-protection` and `cs.disable-library-validation`.
    Wine needs W+X pages and must load unsigned PE-adjacent dylibs.
* Helper templates carry `NSUpdateSecurityPolicy.AllowProcesses` for the team
  ID, so CrossOver may update generated launchers.

---

## 10. Updates and licensing (documented, not to be copied or bypassed)

* **App updates:** Sparkle 2. `SUFeedURL https://www.codeweavers.com/xml/versions/cxmac.xml`,
  EdDSA key `SUPublicEDKey`, legacy DSA `dsa_pub_mac_upgrade.pem`, `CXSparkleUserDriver`.
* **Bottle upgrades** happen automatically on the next launch after an app
  update, triggered by the timestamp mismatch (§3.1 step 5).
* **CrossTie data** is downloaded and replaced, and checked by its signature
  against `tie.pub` (§6).
* **Licensing:** `demoutils.pyc` downloads a `license.txt` + `license.sig`
  (+ `license.sha256`) pair after a login or serial registration at
  `codeweavers.com/bin/register` and `/bin/serial`. It verifies the signature
  and computes demo status, expiry, licence ID and revocation. The `wine`
  launcher has `--demo-status`/`--demo-nag`, and the GUI shows `DemoNag`.
  **crossreverse will not reproduce, emulate or interact with any of this.**

---

## 11. What is worth adopting (summary)

1. **A launcher-centred core:** one `run` path owns bottle lookup, locking,
   upgrade-on-launch and environment building. Everything else calls it.
2. **Self-describing bottle directories:** a config file inside the prefix, a
   marker file, a `default` symlink, a search path of bottle roots.
3. **Per-bottle runtime choices as environment variables** in the bottle config
   (graphics back end, msync, Rosetta AVX, MetalFX), resolved at launch.
4. **A graphics back-end switch** that maps one value to a DLL search root
   (wined3d / DXVK+MoltenVK / DXMT / D3DMetal).
5. **Template plug-ins** per Windows version, built on a Wine INF run through
   `setupapi`, plus numbered hook scripts.
6. **Upgrade by timestamp:** each bottle records the build that last touched it.
7. **A data-driven recipe engine** (our own format) with dependency resolution,
   and a **per-app compat rule DB** (env, DLL overrides, back end, exe/arg rewrites).
8. **Launcher `.app` bundles** made from a template, with menu and association
   mirroring through an intermediate plist that the GUI watches.
9. **Thin GUI over a CLI**, so everything can be scripted and tested headlessly.
