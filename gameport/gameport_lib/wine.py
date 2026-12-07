"""Bottles (Wine prefixes), launch environments, and running Windows programs."""

import os
import shutil
import subprocess

from . import store
from .pe import PEError, PEFile
from .scan import INSTALLER_HINTS

BACKENDS = ("auto", "d3dmetal", "dxvk", "wined3d")
DXVK_DLLS = ("d3d11", "d3d10core", "dxgi", "d3d9")


class GamePortError(Exception):
    pass


def bottle_path(name):
    return os.path.join(store.bottles_dir(), name)


def drive_c(bottle):
    return os.path.join(bottle_path(bottle), "drive_c")


def base_env(rt, bottle, debug=False):
    env = {
        "WINEPREFIX": bottle_path(bottle),
        "WINEDEBUG": "fixme-all,err+all,warn+module" if debug else "-all",
        "WINEESYNC": "1",
        "WINEMSYNC": "1",
    }
    if rt is not None:
        env["PATH"] = rt.bin_dir + ":/usr/bin:/bin:/usr/sbin:/sbin"
    return env


def resolve_backend(rt, game):
    """The backend that will really be used, plus any warning."""
    wanted = game.get("backend", "auto")
    if wanted == "auto":
        wanted = game.get("detected_backend") or "d3dmetal"
    if wanted == "d3dmetal" and rt is not None and not rt.d3dmetal:
        return "wined3d", ("This Wine runtime has no D3DMetal, so DirectX runs on "
                           "Wine's OpenGL path instead. Run `gameport setup` for the "
                           "Game Porting Toolkit runtime.")
    if wanted == "dxvk" and not dxvk_dir():
        return "wined3d", ("DXVK isn't set up (`gameport dxvk-import <folder>`); "
                           "falling back to wined3d.")
    return wanted, None


def game_env(rt, game, debug=False):
    env = base_env(rt, game["bottle"], debug)
    backend, _ = resolve_backend(rt, game)
    overrides = []
    if backend == "dxvk":
        present = [d for d in DXVK_DLLS
                   if os.path.exists(os.path.join(dxvk_dir(), "x64", d + ".dll"))]
        overrides.append(",".join(present) + "=n,b")
        if game.get("hud"):
            env["DXVK_HUD"] = "fps,devinfo"
    elif backend == "wined3d":
        overrides.append("d3d12,d3d11,d3d10core,dxgi=b")
    if overrides:
        env["WINEDLLOVERRIDES"] = ";".join(overrides)
    if game.get("hud"):
        env["MTL_HUD_ENABLED"] = "1"
    if game.get("avx", True):
        env["ROSETTA_ADVERTISE_AVX"] = "1"
    env.update({k: str(v) for k, v in game.get("env", {}).items()})
    return env


def _run(cmd, env, cwd=None, log=None, wait=True):
    full = dict(os.environ)
    full.update(env)
    out = open(log, "ab") if log else subprocess.DEVNULL
    try:
        p = subprocess.Popen(cmd, env=full, cwd=cwd, stdout=out,
                             stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
        return p.wait() if wait else p
    finally:
        if log:
            out.close()


def require_runtime(rt):
    if rt is None or not rt.ok:
        raise GamePortError("No Wine runtime found. Run `gameport setup` first "
                            "(or `gameport runtime --set /path/to/wine/bin`).")


def wait_server(rt, bottle):
    _run([rt.wineserver, "-w"], base_env(rt, bottle))


def create_bottle(rt, bottle, windows_version="win10", log=None):
    require_runtime(rt)
    path = bottle_path(bottle)
    fresh = not os.path.isdir(os.path.join(path, "drive_c"))
    os.makedirs(path, exist_ok=True)
    env = base_env(rt, bottle)
    if fresh:
        # Skip the "install Wine Mono / Gecko?" dialogs during first boot.
        boot_env = dict(env, WINEDLLOVERRIDES="mscoree,mshtml=")
        _run([rt.wine, "wineboot", "--init"], boot_env, log=log)
        wait_server(rt, bottle)
        _run([rt.wine, "winecfg", "-v", windows_version], env, log=log)
        wait_server(rt, bottle)
    return fresh


def set_retina(rt, bottle, on):
    _run([rt.wine, "reg", "add", r"HKCU\Software\Wine\Mac Driver", "/v", "RetinaMode",
          "/t", "REG_SZ", "/d", "y" if on else "n", "/f"], base_env(rt, bottle))
    wait_server(rt, bottle)


def set_emulate_modes(rt, bottle, on):
    """Wine 10+: fake the classic display modes (640x480, 800x600, ...) instead
    of switching the real display. Needed for old 4:3 games on Mac screens."""
    _run([rt.wine, "reg", "add", r"HKCU\Software\Wine\X11 Driver", "/v",
          "EmulateModeset", "/t", "REG_SZ", "/d", "y" if on else "n", "/f"],
         base_env(rt, bottle))
    wait_server(rt, bottle)


def set_wine_setting(rt, bottle, section, name, value):
    """HKCU\\Software\\Wine\\<section> <name>=<value> (DWORD if numeric)."""
    kind, data = ("REG_DWORD", value) if value.isdigit() else ("REG_SZ", value)
    _run([rt.wine, "reg", "add", "HKCU\\Software\\Wine\\" + section, "/v", name,
          "/t", kind, "/d", data, "/f"], base_env(rt, bottle))
    wait_server(rt, bottle)


# ------------------------------------------------------------------ DXVK
def dxvk_dir():
    d = store.load_config().get("dxvk")
    return d if d and os.path.isdir(d) else None


def install_dxvk(bottle):
    """Copy the DXVK DLLs into the bottle (idempotent)."""
    src = dxvk_dir()
    if not src:
        return False
    windows = os.path.join(drive_c(bottle), "windows")
    for arch, dest in (("x64", "system32"), ("x32", "syswow64")):
        sdir, ddir = os.path.join(src, arch), os.path.join(windows, dest)
        if not os.path.isdir(sdir) or not os.path.isdir(ddir):
            continue
        for name in os.listdir(sdir):
            if name.endswith(".dll"):
                shutil.copy2(os.path.join(sdir, name), os.path.join(ddir, name))
    return True


# --------------------------------------------------------------- launching
def launch_command(rt, game):
    exe = game["exe"]
    return [rt.wine, exe] + list(game.get("args", [])), os.path.dirname(exe)


REPO_GPCLICK = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
                            "tools", "gpclick", "gpclick.exe")


def gpclick_path():
    """gpclick.exe copied into GamePort's data folder, so apps keep working
    even if this checkout moves."""
    dest = os.path.join(store.home_dir(), "tools", "gpclick.exe")
    if os.path.exists(REPO_GPCLICK):
        if (not os.path.exists(dest)
                or os.path.getmtime(dest) < os.path.getmtime(REPO_GPCLICK)):
            os.makedirs(os.path.dirname(dest), exist_ok=True)
            shutil.copy2(REPO_GPCLICK, dest)
    return dest if os.path.exists(dest) else None


def autoclick_command(rt, game):
    """Command that presses a game's startup-dialog button, or None."""
    ac = game.get("autoclick")
    tool = gpclick_path() if ac else None
    if not ac or not tool:
        return None
    cmd = [rt.wine, tool, ac["window"], ac["button"], "60"]
    if ac.get("pick"):
        cmd.append(ac["pick"])
    return cmd


def run_game(rt, game, debug=False, wait=True):
    require_runtime(rt)
    if not os.path.exists(game["exe"]):
        raise GamePortError("Game executable is missing: %s" % game["exe"])
    backend, _ = resolve_backend(rt, game)
    if backend == "dxvk":
        install_dxvk(game["bottle"])
    os.makedirs(store.logs_dir(), exist_ok=True)
    log = os.path.join(store.logs_dir(), game["id"] + ".log")
    cmd, cwd = launch_command(rt, game)
    env = game_env(rt, game, debug)
    clicker = autoclick_command(rt, game)
    if clicker:
        _run(clicker, env, wait=False)
    return _run(cmd, env, cwd=cwd, log=log, wait=wait), log


def run_in_bottle(rt, bottle, args, cwd=None):
    require_runtime(rt)
    return _run([rt.wine] + list(args), base_env(rt, bottle), cwd=cwd)


def kill_bottle(rt, bottle):
    require_runtime(rt)
    return _run([rt.wineserver, "-k"], base_env(rt, bottle))


# ------------------------------------------------------- finding installed games
SKIP_DIRS = ("/windows/", "/common files/", "/internet explorer/", "/windows nt/",
             "/windows media player/", "/microsoft.net/", "/windowspowershell/",
             "/steam/", "/users/")


def list_exes(root):
    out = {}
    for dirpath, _dirs, files in os.walk(root):
        # Match against the path inside drive_c only: the bottle itself lives
        # under /Users/..., which must not trip the "/users/" rule.
        low = "/" + os.path.relpath(dirpath, root).lower() + "/"
        if any(s in low for s in SKIP_DIRS):
            continue
        for f in files:
            if f.lower().endswith(".exe"):
                p = os.path.join(dirpath, f)
                try:
                    out[p] = os.path.getsize(p)
                except OSError:
                    pass
    return out


def rank_candidates(paths, hint=""):
    """Order new executables by how likely they are the game itself."""
    hint_words = [w for w in store.slugify(hint).split("-") if len(w) > 2]

    def score(p):
        name = os.path.basename(p).lower()
        s = 0.0
        if any(h in name for h in INSTALLER_HINTS):
            s -= 100
        try:
            pe = PEFile(p)
            if pe.subsystem == "gui":
                s += 20
            if pe.is_dll:
                s -= 100
            product = pe.version_strings().get("ProductName", "").lower()
            s += sum(15 for w in hint_words if w in product)
            if "shell" in name or "launcher" in name:
                s -= 5  # store wrappers (e.g. GameTop's game-shell.exe)
        except (PEError, OSError):
            s -= 50
        s += sum(10 for w in hint_words if w in name)
        s += sum(4 for w in hint_words if w in p.lower())
        try:
            s += min(os.path.getsize(p) / (1024 * 1024), 30)
        except OSError:
            pass
        s -= p.count(os.sep) * 0.5  # shallower is more likely the main exe
        return s

    return sorted(paths, key=score, reverse=True)


SILENT_ARGS = {
    "inno": ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"],
    "nsis": ["/S"],
    "installshield": ["/s"],
}


def installer_kind(path):
    """Guess the installer engine from marker strings in the file."""
    try:
        with open(path, "rb") as f:
            head = f.read(8 * 1024 * 1024)
    except OSError:
        return None
    if b"Inno Setup" in head:
        return "inno"
    if b"Nullsoft" in head or b"NSIS" in head:
        return "nsis"
    if b"InstallShield" in head:
        return "installshield"
    return None


def install(rt, bottle, installer, hint="", log=None, args=()):
    """Run an installer in the bottle and return ranked new executables."""
    require_runtime(rt)
    before = list_exes(drive_c(bottle))
    _run([rt.wine, installer] + list(args), base_env(rt, bottle),
         cwd=os.path.dirname(installer), log=log)
    wait_server(rt, bottle)
    after = list_exes(drive_c(bottle))
    new = [p for p in after if p not in before]
    return rank_candidates(new, hint)
