# GamePort

Turn Windows games into Mac apps you can open from Launchpad, the Dock, or Spotlight.

```
gameport install ~/Downloads/SomeGameSetup.exe
# → ~/Applications/GamePort/Some Game.app   (with the game's own icon)
```

## What this is (and isn't)

A real native port means recompiling the game's source code for macOS and Metal.
Only the game's developer can do that, because nobody else has the source.

GamePort does the next best thing. It works the same way as CrossOver, Whisky, and
Apple's own Game Porting Toolkit:

| Layer | Job |
|---|---|
| **Rosetta 2** | runs the game's x86/x64 CPU code on Apple Silicon |
| **Wine** | answers the game's Windows system calls (files, windows, input, audio) |
| **D3DMetal** (Apple, part of the Game Porting Toolkit) | turns DirectX 11/12 graphics into Metal |
| **wined3d / DXVK** | older DirectX, or a second option when D3DMetal has glitches |
| **GamePort** | scans the game, sets up an isolated Windows environment for it, and wraps it as a `.app` |

GamePort adds the parts the other tools leave out:

- a **compatibility scanner** that reads the `.exe` and its DLLs to find the DirectX
  version, 32/64-bit, the engine, and any anti-cheat, then picks a graphics backend;
- an **installer runner** that finds which program is the game after setup finishes;
- a **real `.app` per game**, with the icon taken from the `.exe`, the games
  category, and Game Mode support.

## Quick start

```bash
# 1. check the Mac
./gameport doctor

# 2. install the runtime (Wine + Apple's D3DMetal, via Homebrew; asks first)
./gameport setup

# 3. install a game from its Windows installer
./gameport install ~/Downloads/AlienShooterSetup.exe

# or add a game that's already installed or portable
./gameport add "/Volumes/USB/MyGame/MyGame.exe" --copy
```

To type `gameport` from anywhere: `ln -s "$PWD/gameport" /opt/homebrew/bin/gameport`

## Commands

| Command | What it does |
|---|---|
| `doctor` | checks macOS, Rosetta, the runtime, D3DMetal, and disk space |
| `setup` | `brew install --cask gcenx/wine/game-porting-toolkit` |
| `scan <exe>` | predicts how well a game will run, and how to run it |
| `install <setup.exe>` | new bottle → run the installer → find the game → make the `.app` |
| `add <game.exe> [--copy]` | register a game you already have |
| `run <id> [--debug]` | play from the terminal (logs go to `~/Library/Logs/GamePort`) |
| `config <id> ...` | `--backend d3dmetal\|dxvk\|wined3d`, `--hud on`, `--retina on`, `--args "-windowed"`, `--env K=V` (rebuilds the `.app`) |
| `wrap <id>` | rebuild the `.app` |
| `list` / `logs <id>` / `kill <id>` | the usual |
| `exec <id> regedit`, `winecfg <id>` | poke at the game's bottle |
| `tricks <id> vcrun2022 dotnet48` | install Windows runtimes (needs `brew install winetricks`) |
| `runtime --install devel` | download the newest Wine build (Wine 11) for older games (asks first) |
| `config <id> --runtime wine-devel --emulate-modes on` | run a game on that Wine and fake 640×480/800×600/1024×768 |
| `install/add --silent` | click through Inno Setup / NSIS / InstallShield installers for you |
| `gptk-import <mounted dmg>` | upgrade to the latest D3DMetal from Apple's official download |
| `dxvk-import <folder>` | register a DXVK-macOS build for `--backend dxvk` |
| `remove <id> [--purge]` | remove the app (and, with `--purge`, the bottle; asks first) |

## Picking a backend

`auto` uses the scanner's suggestion:

| Game uses | 64-bit | 32-bit |
|---|---|---|
| DirectX 12 / 11 | **d3dmetal** | dxvk (D3DMetal is 64-bit only) |
| DirectX 10 | d3dmetal | dxvk |
| DirectX 9 and older, OpenGL | wined3d | wined3d |

If a game shows black screens or glitches, try another backend:
`gameport config <id> --backend dxvk`

## Two runtimes: new games and old games

| Runtime | Based on | Best for |
|---|---|---|
| Game Porting Toolkit (`gameport setup`) | Wine 7.7 + Apple's D3DMetal | DirectX 11/12 games |
| `wine-devel-…` (`gameport runtime --install devel`) | current Wine (11.x) | DirectX 9 and older games |

**Why old games need the second one:** they ask for classic 4:3 screen sizes
like 640×480. MacBook screens only offer 16:10 sizes, so under the Game Porting
Toolkit these games quit with an "unsupported resolution" error. Wine 10 and
later can fake those sizes (the `EmulateModeset` setting). Once a modern runtime
is installed, GamePort uses it automatically, with emulation on, for any game
the scanner finds using DirectX 9, 8, or DirectDraw.

## What won't work

- **Online games with kernel anti-cheat** (Valorant, Fortnite, many battle royales,
  some EA titles). The scanner flags these.
- Games that need a Windows-only launcher's DRM can be fiddly. Install the launcher
  (Steam, for example) into a bottle with `gameport install SteamSetup.exe`, then
  add its games with `--bottle <that-bottle>`.
- Windows-on-ARM builds. Use the x64 build.

## Where things live

```
~/Library/Application Support/GamePort/
  config.json        runtime + DXVK settings
  games/<id>.json    one file per game
  bottles/<id>/      the game's Windows C: drive (saves often live here)
~/Applications/GamePort/<Game>.app
~/Library/Logs/GamePort/<id>.log
```

Each `.app` is a small launcher script plus the game's icon. It points at the game
and its bottle. Neither is copied into the app.

## Tests

```bash
python3 -m unittest discover -s tests -v
```

The tests build small synthetic Windows executables and use a fake Wine runtime.
They cover the full install → wrap → launch → reconfigure → remove flow without
installing Wine. No dependencies beyond the Python 3.9+ that comes with macOS.
