# CrossReverse

A CrossOver-style app for running Windows software on macOS, built on
upstream Wine.

CrossReverse adopts the *architecture* of CodeWeavers' CrossOver:
bottles, templates, a single launcher, per-bottle graphics back ends,
upgrade on launch, Start Menu → Mac launchers, install recipes,
compatibility rules and hook scripts. It contains no CodeWeavers code,
art or data. Licensing and DRM are out of scope.

* [docs/crossover-architecture.md](docs/crossover-architecture.md): how CrossOver 26.3 is put together, with the evidence for each claim
* [docs/gap-analysis.md](docs/gap-analysis.md): how each CrossOver component maps onto CrossReverse
* [docs/adoption-plan.md](docs/adoption-plan.md): the phased plan (all phases built)

## What's in the box

| Part | Where |
|---|---|
| Core engine (Rust library) | `crates/crossreverse-core` |
| `crossreverse` command-line tool | `crates/crossreverse-cli` |
| CrossReverse desktop app (egui) | `crates/crossreverse-gui` |
| Built-in install recipes | `crates/crossreverse-core/recipes/*.toml` |
| App bundle, icon, signing | `scripts/bundle.sh`, `packaging/` |
| Live test against real Wine | `scripts/smoke-gptk.sh` |

### How it maps to CrossOver

| CrossOver | CrossReverse |
|---|---|
| `bin/wine` Perl launcher | `Launcher::prepare` / `execute` (one launch path for CLI, GUI and launchers) |
| `cxbottle --create --template` | `crossreverse bottle create --template` |
| `cxbottle.conf` | `bottle.conf` (`[Bottle]`, `[EnvironmentVariables]`, `[DllOverrides]`, `[BackendFiles]`, `[Recipes]`) |
| `~/Library/Application Support/CrossOver/Bottles`, `default` symlink, `system.reg` marker | `~/Library/Application Support/crossreverse/Bottles`, same conventions |
| `CX_GRAPHICS_BACKEND` + patched `cxcompatdb.so` | `CR_GRAPHICS_BACKEND`, resolved by the launcher into DLL links + overrides (wined3d, DXVK, DXMT, D3DMetal) |
| `cxcompatdb` per-app hacks | TOML compat rules (exe/Steam id → env, DLL overrides, back end, exe/arg rewrites) |
| `[Bottle] Timestamp` vs `BuildTimestamp` → template upgrade | `RuntimeStamp` vs runtime → `wineboot -u` |
| `cxmenu` → `cxmenu_macosx.plist` → "Menu Helper" launcher apps | Start Menu scan → `desktopdata/menus.json` → AppleScript launcher apps with the program's icon |
| `cxassoc` | registry associations → launcher document types |
| CrossTie / C4P recipes + `cxaiengine` | TOML recipes + install engine (dependencies, downloads with SHA-256, registry, winver, shortcuts) |
| `scripts.d/NN.name` hooks | same convention (`create`, `upgrade`, `install`, `pre-delete`) |
| `.cxarchive` | `.crbottle` archive / restore, APFS-clone copy |
| Rosetta installation sheet | `crossreverse doctor` / Runtimes view, which shows the exact command |
| Sparkle updates | JSON update feed (`crossreverse update`) |
| one bundled Wine | pluggable runtimes: Game Porting Toolkit, Wine Stable/Devel/Staging, any build (`runtime add` / `runtime install`) |

## Build

```bash
cargo build --release
```

```bash
scripts/bundle.sh
```

`bundle.sh` produces `dist/CrossReverse.app`, which contains the GUI, the CLI
and an embedded Wine with DXVK and DXMT (about 1 GB; the dmg is about 470 MB), and a `.dmg` installer.
`WINE_APP="/path/to/Wine Devel.app"` picks the build to embed; by default it
uses the newest one it finds. `WINE_APP=none` skips it. `DXVK_DIR` and
`DXMT_DIR` (unpacked release folders) embed DXVK and DXMT the same way, so
DirectX 9, 10 and 11 games work without D3DMetal. It signs ad hoc unless you set `CODESIGN_IDENTITY`; set
`NOTARY_PROFILE` too to notarise. `UNIVERSAL=1` builds arm64 + x86_64.

## Wine runtimes

The app ships with its own Wine, so it works with nothing else installed
except Rosetta 2 on Apple silicon (the app shows the one-line install command
if it's missing). To add more, or for DirectX 11/12 through D3DMetal, any of
these also works:

* Apple's **Game Porting Toolkit**, found automatically in `/Applications`.
  It brings **D3DMetal** (DirectX 11/12 → Metal). D3DMetal can't be
  redistributed, so CrossReverse only uses an install you already have.
* A Wine Stable/Devel/Staging app in `/Applications`, found automatically.
* Any other build: `crossreverse runtime add NAME PATH`, or let
  `crossreverse runtime install NAME URL|ARCHIVE` download and unpack it.

`crossreverse doctor` checks Rosetta, runtimes, D3DMetal, components and
bottles, and prints a fix for anything missing.

## Using it

From the app: create a bottle with **+**, install from **Install** (or drop
a `setup.exe` on the window), then open programs from the bottle's launcher
grid, from `~/Applications/crossreverse/<bottle>/`, Launchpad or Spotlight.

From the terminal:

```bash
crossreverse install steam
```

```bash
crossreverse install --installer ~/Downloads/Setup.exe --new-bottle "My App"
```

```bash
crossreverse run --bottle "My App" "C:\\Program Files\\App\\app.exe"
```

Other commands (see `crossreverse --help`):

* Bottles: `bottle list | create | info | rename | copy | archive | restore | delete --yes | default`
* Settings: `bottle set NAME graphics auto|wined3d|dxvk|dxmt|d3dmetal`, `bottle set NAME sync msync|esync|none`, `bottle set NAME emulate-modes on|off|auto`, `bottle env-var`, `bottle dll`
* Launchers: `bottle sync`, `bottle menus`, `bottle launcher NAME EXE`
* Recipes: `recipes list | search | show`, `install ID|FILE.toml`
* Compat rules: `compat list | check` (your rules go in `compat.d/*.toml`)
* Runtimes: `runtime list | add | install | uninstall | default`, `component add | install` (DXVK/DXMT)
* Running: `start DOC`, `shell`, `quit [--wait]`, `env`, `run --dry-run`
* Other: `doctor`, `update check | download | feed URL`

## Windows dependencies in new bottles

A new bottle has Wine Mono (for .NET programs) when the runtime ships it.
Once you accept Microsoft's license terms (the box in **New Bottle**, or
`bottle create NAME --accept-microsoft-terms`), new bottles also have
Visual C++ 2015-2022, 32-bit and 64-bit.

The first bottle for a runtime installs these into a hidden base bottle
(`Bottles/.base`); later ones are APFS clones of it, made in about a second.
The base is rebuilt when the runtime changes. If it cannot be built, you get
the bottle without Microsoft's packages and a message saying why.

.NET Framework 4.8 is optional (`--dotnet48`): it is slow to install and
turns Wine Mono off in that bottle. `bottle create --bare` skips
Microsoft's packages. Delete `Bottles/.base` to download them afresh.

## Old games and "unsupported resolution"

Old 4:3 games (DirectX 9, 8 or DirectDraw) ask for display modes such as
640×480 that Mac screens don't offer, and quit with an "unsupported
resolution" error. Wine 10 and later can fake those modes (`EmulateModeset`
in `HKCU\Software\Wine\X11 Driver`). The Game Porting Toolkit's Wine 7.7
can't.

* CrossReverse finds Wine builds that GamePort downloaded into
  `~/Library/Application Support/GamePort/runtimes/` (for example
  `wine-devel-11.23`), as well as `Wine Devel.app`, `Wine Stable.app` and
  `Wine Staging.app` in `/Applications`. `runtime list` marks the ones that can
  fake modes with `classic-modes`.
* `bottle set NAME emulate-modes auto` is the default. When a program that
  imports only DirectX 9, 8 or DirectDraw is launched on a runtime that
  supports emulation, it is turned on. On a runtime that doesn't, the launch
  prints a warning with the fix.
* `bottle set NAME emulate-modes on` turns it on. If the bottle's runtime is
  too old, this also moves the bottle to a Wine 10+ runtime, and the prefix is
  upgraded on its next launch. Moving a bottle back to an older Wine afterwards
  isn't supported, so keep DirectX 11/12 games, which need D3DMetal, in a
  separate GPTK bottle.

The app's bottle page has the same setting, labelled "Classic resolutions".

## Data folder

`~/Library/Application Support/crossreverse/`, or `$CROSSREVERSE_HOME` if set:

```
crossreverse.conf   defaults (runtime, template), paths, update feed
runtimes.conf       registered runtimes and components
Bottles/<name>/     one Wine prefix per bottle + bottle.conf, compat.toml, desktopdata/
Runtimes/ Components/ Cache/   things CrossReverse downloaded
recipes/*.toml      your own recipes (override built-ins by id)
compat.d/*.toml     your compatibility rules
scripts.d/NN.name   hook scripts
```

Launcher apps go in `~/Applications/crossreverse/<bottle>/`. Deleting a
bottle moves it to the Trash and removes its launchers.

## Tests

```bash
cargo test
```

```bash
scripts/smoke-gptk.sh
```

`cargo test` runs the unit tests plus end-to-end CLI tests against a fake
Wine. The smoke script creates a real bottle with the Game Porting Toolkit
Wine in a temporary data folder. For the GUI, `CROSSREVERSE_GUI_SCREENSHOT=out.png`
saves one frame and quits. `CROSSREVERSE_GUI_VIEW` (`install`, `runtimes`,
`settings`, `tools`, `bottle-settings`) and `CROSSREVERSE_GUI_RECIPE` preselect a
view or recipe, `CROSSREVERSE_GUI_DIALOG=1` opens the New Bottle dialog,
`CROSSREVERSE_GUI_CREATE` creates a bottle, and `CROSSREVERSE_GUI_THEME=light|dark`
overrides the system appearance, for that shot.

## Licences

CrossReverse's own code is MIT OR Apache-2.0. It drives Wine (LGPL) and,
when you add them, DXVK (zlib), MoltenVK (Apache-2.0) and DXMT (LGPL-2.1+). The app bundle includes
their licence texts in `Contents/Resources/licenses`. It uses
Apple's D3DMetal only from your own Game Porting Toolkit install.
