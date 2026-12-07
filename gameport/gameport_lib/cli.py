"""gameport command-line interface."""

import argparse
import os
import platform
import re
import shlex
import shutil
import subprocess
import sys

from . import appbundle, runtime, scan, store, wine
from .pe import PEError, PEFile
from .wine import GamePortError

GPTK_CASK = "gcenx/wine/game-porting-toolkit"
OLD_APIS = ("DirectX 9", "DirectX 8", "DirectDraw (DirectX 7 or older)")


def say(msg=""):
    print(msg, flush=True)


def ok(msg):
    say("  \033[32m✓\033[0m " + msg)


def bad(msg):
    say("  \033[31m✗\033[0m " + msg)


def warn(msg):
    say("  \033[33m!\033[0m " + msg)


def confirm(question, assume_yes=False):
    if assume_yes:
        return True
    if not sys.stdin.isatty():
        return False
    return input(question + " [y/N] ").strip().lower() in ("y", "yes")


def get_game(game_id):
    try:
        return store.load_game(game_id)
    except KeyError:
        raise GamePortError("No game called '%s'. See `gameport list`." % game_id)


def guess_name(exe):
    try:
        v = PEFile(exe).version_strings()
    except (PEError, OSError):
        v = {}
    name = v.get("ProductName") or ""
    if not name or name.lower() in ("setup", "installer"):
        name = os.path.splitext(os.path.basename(exe))[0]
        name = re.sub(r"(?i)(installer|install|setup|-win64-shipping|[_.])", " ", name)
    return " ".join(name.split()) or "Game"


def installer_has_product_name(exe):
    try:
        pn = PEFile(exe).version_strings().get("ProductName", "")
    except (PEError, OSError):
        return False
    return bool(pn) and pn.lower() not in ("setup", "installer")


def unique_id(base):
    gid, n = base, 2
    while os.path.exists(store.game_path(gid)):
        gid = "%s-%d" % (base, n)
        n += 1
    return gid


# ------------------------------------------------------------------ doctor
def cmd_doctor(args):
    say("GamePort doctor")
    problems = 0
    mac = platform.mac_ver()[0]
    if mac and int(mac.split(".")[0]) >= 14:
        ok("macOS %s" % mac)
    else:
        bad("macOS %s (Game Porting Toolkit needs macOS 14 Sonoma or newer)" % mac)
        problems += 1
    arch = platform.machine()
    if arch == "arm64":
        ok("Apple Silicon")
        if subprocess.call(["arch", "-x86_64", "/usr/bin/true"],
                           stderr=subprocess.DEVNULL) == 0:
            ok("Rosetta 2 installed")
        else:
            bad("Rosetta 2 missing; install it with: softwareupdate --install-rosetta "
                "--agree-to-license")
            problems += 1
    else:
        warn("Intel Mac: Wine works, but Apple's D3DMetal needs Apple Silicon")
    rt = runtime.find_runtime()
    if rt:
        ok("Wine runtime: " + rt.describe())
        if rt.d3dmetal:
            ok("D3DMetal available (DirectX 11/12 to Metal)")
        else:
            warn("No D3DMetal in this runtime; DirectX 11/12 games will be slow or "
                 "broken. Run `gameport setup`.")
    else:
        bad("No Wine runtime. Run `gameport setup`.")
        problems += 1
    if shutil.which("brew"):
        ok("Homebrew")
    else:
        warn("Homebrew not found (needed only for `gameport setup`)")
    if wine.dxvk_dir():
        ok("DXVK: " + wine.dxvk_dir())
    else:
        say("  - DXVK not set up (optional; `gameport dxvk-import <folder>`)")
    if shutil.which("winetricks"):
        ok("winetricks")
    else:
        say("  - winetricks not installed (optional; `brew install winetricks`)")
    free = shutil.disk_usage(os.path.expanduser("~")).free / 1e9
    (ok if free > 30 else warn)("%.0f GB free disk space" % free)
    say("\nData: " + store.home_dir())
    say("Apps: " + store.apps_dir())
    return 1 if problems else 0


# ------------------------------------------------------------------- setup
def cmd_setup(args):
    rt = runtime.find_runtime()
    if rt and rt.d3dmetal and not args.force:
        say("Already set up: " + rt.describe())
        return 0
    if not shutil.which("brew"):
        raise GamePortError("Homebrew is required: https://brew.sh")
    if platform.machine() == "arm64" and subprocess.call(
            ["arch", "-x86_64", "/usr/bin/true"], stderr=subprocess.DEVNULL) != 0:
        say("Rosetta 2 is required first:")
        say("  softwareupdate --install-rosetta --agree-to-license")
        return 1
    cmd = ["brew", "install", "--cask", GPTK_CASK]
    say("This installs Wine with Apple's Game Porting Toolkit (D3DMetal),")
    say("packaged by Gcenx, into /Applications/Game Porting Toolkit.app:")
    say("  " + " ".join(cmd))
    say("It conflicts with other Wine casks (wine-stable, wine@staging, ...).")
    if not confirm("Install now?", args.yes):
        say("Not installed. Run the command above yourself, or `gameport setup --yes`.")
        return 1
    code = subprocess.call(cmd)
    if code != 0:
        return code
    rt = runtime.find_runtime()
    say("Runtime ready: " + rt.describe() if rt else "Install finished, but no runtime "
        "was found. Check `gameport doctor`.")
    return 0


def cmd_runtime(args):
    if args.install:
        try:
            version, asset, size, url = runtime.latest_build(args.install)
        except Exception as e:  # network/API problems
            raise GamePortError("Couldn't look up Wine builds: %s" % e)
        say("Download %s (%d MB) from %s" % (asset, size // 1000000, url))
        say("into %s ?" % runtime.managed_dir())
        if not confirm("Download now?", args.yes):
            say("Not downloaded.")
            return 1
        try:
            rt = runtime.install_managed(args.install, progress=say)
        except RuntimeError as e:
            raise GamePortError(str(e))
        ok("Installed %s" % rt.describe())
        say("Use it for a game: gameport config <id> --runtime %s" % rt.name)
        return 0
    cfg = store.load_config()
    if args.clear:
        cfg.pop("runtime", None)
        store.save_config(cfg)
    if args.set:
        rt = runtime._from_path_like(args.set)
        if not rt.ok:
            raise GamePortError("No wine/wineserver found at %s" % args.set)
        cfg["runtime"] = rt.bin_dir
        store.save_config(cfg)
    rt = runtime.find_runtime()
    say("Active:    " + (rt.describe() if rt else "none"))
    active = os.path.realpath(rt.wine) if rt else None
    others = [r for r in runtime.all_runtimes() if os.path.realpath(r.wine) != active]
    for r in others:
        say("Installed: " + r.describe())
    return 0


def cmd_gptk_import(args):
    """Copy D3DMetal from Apple's official GPTK download into the runtime."""
    rt = runtime.find_runtime()
    wine.require_runtime(rt)
    src = os.path.abspath(os.path.expanduser(args.path))
    for cand in (os.path.join(src, "redist", "lib"), os.path.join(src, "lib"), src):
        if os.path.isdir(os.path.join(cand, "external")):
            lib = cand
            break
    else:
        raise GamePortError("Couldn't find redist/lib/external in %s. Mount Apple's "
                            "'Evaluation environment for Windows games' .dmg and pass "
                            "its folder." % src)
    dest = os.path.join(rt.root, "lib")
    say("Copying %s -> %s" % (lib, dest))
    if subprocess.call(["ditto", lib, dest]) != 0:
        raise GamePortError("Copy failed (try with sudo if the runtime is read-only).")
    app = rt.bin_dir.split(".app/")[0] + ".app" if ".app/" in rt.bin_dir else None
    if app:
        subprocess.call(["codesign", "--force", "--deep", "--sign", "-", app],
                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    say("Done. D3DMetal present: %s" % runtime.find_runtime().d3dmetal)
    return 0


def cmd_dxvk_import(args):
    src = os.path.abspath(os.path.expanduser(args.path))
    if not os.path.exists(os.path.join(src, "x64", "d3d11.dll")):
        raise GamePortError("Expected %s/x64/d3d11.dll (an extracted DXVK-macOS "
                            "release)." % src)
    dest = os.path.join(store.home_dir(), "dxvk")
    if os.path.isdir(dest):
        shutil.rmtree(dest)
    shutil.copytree(src, dest)
    cfg = store.load_config()
    cfg["dxvk"] = dest
    store.save_config(cfg)
    say("DXVK stored at " + dest)
    return 0


# -------------------------------------------------------------------- scan
def cmd_scan(args):
    r = scan.scan(args.exe)
    say(scan.format_report(r))
    return 1 if "error" in r else 0


# ----------------------------------------------------------- install / add
def _register(rt, exe, gid, name, bottle, backend, assume_yes, do_wrap=True,
              runtime_spec=None, emulate_modes=False):
    report = scan.scan(exe)
    for w in report.get("warnings", []):
        warn(w)
    old_api = set(report.get("graphics") or []) & set(OLD_APIS)
    if old_api and runtime_spec is None:
        modern = runtime.newest_modern()
        if modern:
            # Old 4:3 games ask for 640x480 etc., which Mac screens don't have.
            # Wine 10+ can fake those modes; the GPTK runtime (Wine 7.7) can't.
            runtime_spec, emulate_modes = modern.name, True
            rt = modern
            ok("Older %s game: using %s with classic resolutions emulated"
               % (sorted(old_api)[0], modern.name))
        else:
            say("  - Old %s game. If it complains about the resolution, run "
                "`gameport runtime --install devel`, then "
                "`gameport config %s --runtime wine-devel --emulate-modes on`."
                % (sorted(old_api)[0], gid))
    game = dict(store.DEFAULT_GAME)
    game.update({
        "id": gid, "name": name, "bottle": bottle, "exe": os.path.abspath(exe),
        "backend": backend or "auto",
        "detected_backend": report.get("backend"),
        "scan": {k: report.get(k) for k in ("arch", "graphics", "engines", "verdict")},
        "runtime": runtime_spec,
        "emulate_modes": emulate_modes,
    })
    store.save_game(game)
    if emulate_modes:
        wine.set_emulate_modes(rt, bottle, True)
    real, note = wine.resolve_backend(rt, game)
    ok("Registered '%s' (id: %s, graphics: %s, backend: %s)" % (
        name, gid, ", ".join(report.get("graphics") or []) or "?", real))
    if note:
        warn(note)
    if do_wrap:
        app, icon = appbundle.wrap(rt, game)
        ok("Created %s%s" % (app, "" if icon else " (no icon found in the exe)"))
    say("\nPlay:  gameport run %s   (or open the app)" % gid)
    return game


def _pick_runtime(args):
    if getattr(args, "runtime", None):
        rt = runtime.resolve(args.runtime)
        if not rt:
            raise GamePortError("Unknown runtime '%s'. See `gameport runtime`." % args.runtime)
        return rt
    return runtime.find_runtime()


def cmd_install(args):
    rt = _pick_runtime(args)
    wine.require_runtime(rt)
    installer = os.path.abspath(os.path.expanduser(args.installer))
    if not os.path.isfile(installer):
        raise GamePortError("No such file: " + installer)
    name = args.name or guess_name(installer)
    gid = args.id or unique_id(store.slugify(name))
    bottle = args.bottle or gid
    say("Preparing bottle '%s' (first time takes a minute)..." % bottle)
    log = os.path.join(store.logs_dir(), gid + "-install.log")
    os.makedirs(store.logs_dir(), exist_ok=True)
    if wine.create_bottle(rt, bottle, args.windows_version, log=log):
        ok("Bottle created")
    inst_args = shlex.split(args.installer_args or "")
    if args.silent and not inst_args:
        kind = wine.installer_kind(installer)
        if kind:
            inst_args = wine.SILENT_ARGS[kind]
            say("Silent install (%s installer)..." % kind)
        else:
            warn("Unknown installer type; running it normally.")
    if not inst_args:
        say("Running the installer. Finish it in the window that opens...")
    candidates = wine.install(rt, bottle, installer, hint=name, log=log, args=inst_args)
    if not candidates:
        raise GamePortError("The installer didn't add any new .exe files. If the game "
                            "was installed elsewhere, register it with "
                            "`gameport add <path-to-game.exe> --bottle %s`." % bottle)
    exe = candidates[0]
    if len(candidates) > 1 and sys.stdin.isatty() and not args.yes:
        say("\nNew programs found:")
        for i, c in enumerate(candidates[:9], 1):
            say("  %d) %s" % (i, os.path.relpath(c, wine.drive_c(bottle))))
        pick = input("Which one is the game? [1] ").strip() or "1"
        if pick.isdigit() and 1 <= int(pick) <= len(candidates[:9]):
            exe = candidates[int(pick) - 1]
    if args.name is None and not installer_has_product_name(installer):
        try:
            # The installer only gave us its file name; the game's own
            # ProductName is a better guess.
            pn = PEFile(exe).version_strings().get("ProductName")
            if pn and "setup" not in pn.lower():
                name = " ".join(pn.split())
        except (PEError, OSError):
            pass
    _register(rt, exe, gid, name, bottle, args.backend, args.yes, not args.no_wrap,
              args.runtime, args.emulate_modes)
    return 0


def cmd_add(args):
    rt = _pick_runtime(args)
    wine.require_runtime(rt)
    exe = os.path.abspath(os.path.expanduser(args.exe))
    if not os.path.isfile(exe):
        raise GamePortError("No such file: " + exe)
    try:
        if scan.looks_like_installer(exe, PEFile(exe)) and not args.yes:
            raise GamePortError("%s looks like an installer. Use `gameport install %s` "
                                "(or pass --yes to add it anyway)." % (exe, args.exe))
    except (PEError, OSError):
        pass
    name = args.name or guess_name(exe)
    gid = args.id or unique_id(store.slugify(name))
    bottle = args.bottle or gid
    if wine.create_bottle(rt, bottle, args.windows_version):
        ok("Bottle '%s' created" % bottle)
    if args.copy:
        src_dir = os.path.dirname(exe)
        dest_dir = os.path.join(wine.drive_c(bottle), "Games", os.path.basename(src_dir))
        say("Copying %s into the bottle..." % src_dir)
        shutil.copytree(src_dir, dest_dir, dirs_exist_ok=True)
        exe = os.path.join(dest_dir, os.path.basename(exe))
    _register(rt, exe, gid, name, bottle, args.backend, args.yes, not args.no_wrap,
              args.runtime, args.emulate_modes)
    return 0


# --------------------------------------------------------- per-game commands
def cmd_run(args):
    game = get_game(args.id)
    rt = runtime.for_game(game)
    real, note = wine.resolve_backend(rt, game)
    if note:
        warn(note)
    say("Starting %s (backend: %s)..." % (game["name"], real))
    result, log = wine.run_game(rt, game, debug=args.debug, wait=not args.detach)
    if args.detach:
        say("Running in the background. Log: " + log)
        return 0
    if result != 0:
        warn("Exited with code %s. Log: %s" % (result, log))
    return 0


def cmd_wrap(args):
    game = get_game(args.id)
    rt = runtime.for_game(game)
    if args.name:
        game["name"] = args.name
    app, icon = appbundle.wrap(rt, game, args.dest)
    ok("Created %s%s" % (app, "" if icon else " (no icon found in the exe)"))
    return 0


def _on_off(v):
    return v in ("on", "yes", "true", "1")


def rt_needed(game):
    return runtime.for_game(game) is not None


def cmd_config(args):
    game = get_game(args.id)
    changed = False
    if args.backend:
        game["backend"] = args.backend
        changed = True
    for key in ("hud", "retina", "avx"):
        v = getattr(args, key)
        if v is not None:
            game[key] = _on_off(v)
            changed = True
    if args.args is not None:
        game["args"] = shlex.split(args.args)
        changed = True
    for kv in args.env or []:
        k, _, v = kv.partition("=")
        game.setdefault("env", {})[k] = v
        changed = True
    for k in args.unset_env or []:
        game.get("env", {}).pop(k, None)
        changed = True
    if args.exe:
        game["exe"] = os.path.abspath(os.path.expanduser(args.exe))
        changed = True
    if args.name:
        game["name"] = args.name
        changed = True
    if args.runtime:
        if not runtime.resolve(args.runtime):
            raise GamePortError("Unknown runtime '%s'. See `gameport runtime`." % args.runtime)
        game["runtime"] = None if args.runtime == "default" else args.runtime
        changed = True
    if args.emulate_modes is not None:
        game["emulate_modes"] = _on_off(args.emulate_modes)
        changed = True
    if args.autoclick:
        if args.autoclick == "off":
            game["autoclick"] = None
        else:
            parts = args.autoclick.split(":", 2)
            if len(parts) < 2:
                raise GamePortError('Use --autoclick "WINDOW TITLE:BUTTON[:LIST ITEM]"')
            game["autoclick"] = {"window": parts[0], "button": parts[1],
                                 "pick": parts[2] if len(parts) > 2 else None}
        changed = True
    for kv in args.wine_setting or []:
        key, _, value = kv.partition("=")
        if "\\" not in key or not value:
            raise GamePortError(r'Use --wine-setting "Direct3D\csmt=0"')
        section, _, name = key.rpartition("\\")
        game.setdefault("wine_settings", {})[key] = value
        if rt_needed(game):
            wine.set_wine_setting(runtime.for_game(game), game["bottle"], section, name, value)
        changed = True
    rt = runtime.for_game(game)
    if changed:
        store.save_game(game)
        if args.retina is not None and rt:
            wine.set_retina(rt, game["bottle"], game["retina"])
        if args.emulate_modes is not None and rt:
            wine.set_emulate_modes(rt, game["bottle"], game["emulate_modes"])
        if game.get("app") and rt:
            appbundle.wrap(rt, game)
            ok("Updated " + game["app"])
    real, note = wine.resolve_backend(rt, game)
    show = dict(game)
    show.pop("scan", None)
    for k in sorted(show):
        say("%-17s %s" % (k, show[k]))
    say("%-17s %s" % ("effective_backend", real))
    if note:
        warn(note)
    return 0


def cmd_list(args):
    games = store.list_games()
    if not games:
        say("No games yet. Try `gameport install ~/Downloads/SomeGameSetup.exe`.")
        return 0
    say("%-22s %-30s %-9s %s" % ("ID", "NAME", "BACKEND", "APP"))
    for g in games:
        real, _ = wine.resolve_backend(runtime.for_game(g), g)
        say("%-22s %-30s %-9s %s" % (g["id"], g["name"][:30], real,
                                     "yes" if g.get("app") and os.path.isdir(g["app"])
                                     else "-"))
    return 0


def cmd_exec(args):
    game = get_game(args.id)
    rt = runtime.for_game(game)
    cmd = args.command
    if cmd and cmd[0] == "--":
        cmd = cmd[1:]
    if not cmd:
        raise GamePortError("Nothing to run, e.g. `gameport exec %s regedit`" % args.id)
    return wine.run_in_bottle(rt, game["bottle"], cmd)


def cmd_winecfg(args):
    game = get_game(args.id)
    return wine.run_in_bottle(runtime.for_game(game), game["bottle"], ["winecfg"])


def cmd_tricks(args):
    game = get_game(args.id)
    rt = runtime.for_game(game)
    wine.require_runtime(rt)
    tricks = shutil.which("winetricks")
    if not tricks:
        raise GamePortError("winetricks isn't installed: brew install winetricks")
    env = dict(os.environ)
    env.update(wine.base_env(rt, game["bottle"]))
    env["WINE"] = rt.wine
    env["WINESERVER"] = rt.wineserver
    return subprocess.call([tricks, "-q"] + args.verbs, env=env)


def cmd_kill(args):
    game = get_game(args.id)
    wine.kill_bottle(runtime.for_game(game), game["bottle"])
    ok("Stopped everything in bottle '%s'" % get_game(args.id)["bottle"])
    return 0


def cmd_logs(args):
    get_game(args.id)
    log = os.path.join(store.logs_dir(), args.id + ".log")
    if not os.path.exists(log):
        say("No log yet: " + log)
        return 0
    with open(log, "rb") as f:
        lines = f.read().decode("utf-8", "replace").splitlines()
    say("\n".join(lines[-args.lines:]))
    say("\n(%s)" % log)
    return 0


def cmd_remove(args):
    game = get_game(args.id)
    if game.get("app") and os.path.isdir(game["app"]):
        shutil.rmtree(game["app"])
        ok("Removed " + game["app"])
    store.delete_game(args.id)
    ok("Forgot game '%s'" % args.id)
    if args.purge:
        users = [g["id"] for g in store.list_games() if g["bottle"] == game["bottle"]]
        path = wine.bottle_path(game["bottle"])
        if users:
            warn("Bottle '%s' is still used by: %s (kept)" % (game["bottle"],
                                                              ", ".join(users)))
        elif os.path.isdir(path):
            if confirm("Permanently delete bottle %s and everything installed in it "
                       "(including saves stored there)?" % path, args.yes):
                rt = runtime.for_game(game)
                if rt:
                    wine.kill_bottle(rt, game["bottle"])
                shutil.rmtree(path)
                ok("Deleted bottle " + path)
            else:
                say("Bottle kept at " + path)
    return 0


# -------------------------------------------------------------------- main
def build_parser():
    p = argparse.ArgumentParser(
        prog="gameport",
        description="Run Windows games on your Mac as native-feeling .app bundles "
                    "(Wine + Apple's D3DMetal under the hood).")
    sub = p.add_subparsers(dest="cmd", metavar="<command>")

    def add(name, fn, help_):
        sp = sub.add_parser(name, help=help_, description=help_)
        sp.set_defaults(fn=fn)
        return sp

    add("doctor", cmd_doctor, "check this Mac is ready")
    sp = add("setup", cmd_setup, "install the Wine + Game Porting Toolkit runtime")
    sp.add_argument("--yes", "-y", action="store_true")
    sp.add_argument("--force", action="store_true")
    sp = add("runtime", cmd_runtime, "show or choose the Wine runtime")
    sp.add_argument("--set", metavar="PATH", help="wine bin dir, wine binary, or .app")
    sp.add_argument("--clear", action="store_true", help="go back to auto-detect")
    sp.add_argument("--install", metavar="CHANNEL", choices=("devel", "staging"),
                    help="download the newest Wine build from Gcenx (asks first)")
    sp.add_argument("--yes", "-y", action="store_true")
    sp = add("gptk-import", cmd_gptk_import,
             "update D3DMetal from Apple's official Game Porting Toolkit download")
    sp.add_argument("path", help="mounted GPTK .dmg folder (or its redist folder)")
    sp = add("dxvk-import", cmd_dxvk_import, "register a DXVK-macOS build (optional)")
    sp.add_argument("path", help="extracted folder containing x64/ and x32/")

    sp = add("scan", cmd_scan, "predict how well a Windows .exe will run")
    sp.add_argument("exe")

    def common(sp):
        sp.add_argument("--name", help="display name (default: from the exe)")
        sp.add_argument("--id", help="short id (default: from the name)")
        sp.add_argument("--bottle", help="share an existing bottle (e.g. a Steam one)")
        sp.add_argument("--backend", choices=wine.BACKENDS)
        sp.add_argument("--windows-version", default="win10")
        sp.add_argument("--runtime", help="runtime name or path (see `gameport runtime`)")
        sp.add_argument("--emulate-modes", action="store_true",
                        help="fake 640x480/800x600/1024x768 for old games (Wine 10+)")
        sp.add_argument("--no-wrap", action="store_true", help="don't create a .app")
        sp.add_argument("--yes", "-y", action="store_true",
                        help="no questions; pick the most likely game exe")

    sp = add("install", cmd_install, "run a Windows installer, then wrap the game")
    sp.add_argument("installer")
    sp.add_argument("--silent", action="store_true",
                    help="no installer clicks (Inno Setup, NSIS, InstallShield)")
    sp.add_argument("--installer-args", help="extra arguments for the installer")
    common(sp)
    sp = add("add", cmd_add, "register an already-installed or portable game")
    sp.add_argument("exe")
    sp.add_argument("--copy", action="store_true",
                    help="copy the game's folder into its bottle")
    common(sp)

    sp = add("run", cmd_run, "play a game")
    sp.add_argument("id")
    sp.add_argument("--debug", action="store_true", help="verbose Wine logging")
    sp.add_argument("--detach", action="store_true", help="return immediately")
    sp = add("wrap", cmd_wrap, "(re)create a game's .app")
    sp.add_argument("id")
    sp.add_argument("--name")
    sp.add_argument("--dest", help="folder for the .app (default ~/Applications/GamePort)")
    sp = add("config", cmd_config, "show or change a game's settings")
    sp.add_argument("id")
    sp.add_argument("--backend", choices=wine.BACKENDS)
    sp.add_argument("--hud", choices=("on", "off"), help="Metal performance HUD")
    sp.add_argument("--retina", choices=("on", "off"), help="full-resolution rendering")
    sp.add_argument("--avx", choices=("on", "off"), help="advertise AVX via Rosetta")
    sp.add_argument("--args", help='launch arguments, e.g. "-windowed -dx11"')
    sp.add_argument("--env", action="append", metavar="KEY=VALUE")
    sp.add_argument("--unset-env", action="append", metavar="KEY")
    sp.add_argument("--exe", help="point at a different executable")
    sp.add_argument("--runtime", help="runtime for this game ('default' to clear)")
    sp.add_argument("--emulate-modes", choices=("on", "off"),
                    help="fake classic resolutions for old games (Wine 10+)")
    sp.add_argument("--autoclick", metavar="WINDOW:BUTTON[:ITEM]",
                    help='auto-confirm a startup dialog, e.g. "game:OK:1024 x 768" '
                         '(or "off")')
    sp.add_argument("--wine-setting", action="append", metavar=r"SECTION\NAME=VALUE",
                    help=r'set HKCU\Software\Wine\SECTION, e.g. "Direct3D\csmt=0"')
    sp.add_argument("--name")
    add("list", cmd_list, "list your games")
    sp = add("exec", cmd_exec, "run any Windows command in a game's bottle")
    sp.add_argument("id")
    sp.add_argument("command", nargs=argparse.REMAINDER)
    sp = add("winecfg", cmd_winecfg, "open Wine settings for a game's bottle")
    sp.add_argument("id")
    sp = add("tricks", cmd_tricks, "install Windows components with winetricks")
    sp.add_argument("id")
    sp.add_argument("verbs", nargs="+", help="e.g. vcrun2022 dotnet48 xact")
    sp = add("kill", cmd_kill, "force-quit a stuck game")
    sp.add_argument("id")
    sp = add("logs", cmd_logs, "show the end of a game's log")
    sp.add_argument("id")
    sp.add_argument("-n", "--lines", type=int, default=60)
    sp = add("remove", cmd_remove, "remove a game's app and record")
    sp.add_argument("id")
    sp.add_argument("--purge", action="store_true", help="also delete its bottle")
    sp.add_argument("--yes", "-y", action="store_true")
    return p


def main(argv=None):
    parser = build_parser()
    args = parser.parse_args(argv)
    if not getattr(args, "fn", None):
        parser.print_help()
        return 0
    try:
        return args.fn(args) or 0
    except GamePortError as e:
        say("error: %s" % e)
        return 1
    except KeyboardInterrupt:
        say()
        return 130
