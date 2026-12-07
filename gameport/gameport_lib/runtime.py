"""Finding and describing the Wine runtime that runs the games.

GamePort does not translate Windows code itself. It drives a Wine build for
macOS, ideally one with Apple's D3DMetal (the Game Porting Toolkit), which
turns DirectX 11/12 calls into Metal.
"""

import json
import os
import shutil
import subprocess
import urllib.request

from . import store

CANDIDATES = [
    # Gcenx's packaging of Apple's Game Porting Toolkit (brew cask game-porting-toolkit)
    "/Applications/Game Porting Toolkit.app/Contents/Resources/wine/bin",
    # Gcenx's Wine builds (CrossOver sources / upstream Wine)
    "/Applications/Wine Crossover.app/Contents/Resources/wine/bin",
    "/Applications/Wine Stable.app/Contents/Resources/wine/bin",
    "/Applications/Wine Staging.app/Contents/Resources/wine/bin",
    "/Applications/Wine Devel.app/Contents/Resources/wine/bin",
    # Apple's original GPTK Homebrew formula (x86_64 Homebrew)
    "/usr/local/opt/game-porting-toolkit/bin",
    # Whisky's bundled runtime (Whisky itself is no longer maintained)
    os.path.join(store.HOME, "Library", "Application Support",
                 "com.isaacmarovitz.Whisky", "Libraries", "Wine", "bin"),
    "/opt/homebrew/bin",
    "/usr/local/bin",
]


class Runtime:
    def __init__(self, bin_dir):
        self.name = None
        self.bin_dir = os.path.abspath(bin_dir)
        self.root = os.path.dirname(self.bin_dir)
        self.wine = _first_exe(self.bin_dir, ["wine64", "wine"])
        self.wineserver = _first_exe(self.bin_dir, ["wineserver"])

    @property
    def ok(self):
        return bool(self.wine and self.wineserver)

    @property
    def d3dmetal(self):
        ext = os.path.join(self.root, "lib", "external")
        return (os.path.isdir(os.path.join(ext, "D3DMetal.framework"))
                or os.path.exists(os.path.join(ext, "libd3dshared.dylib")))

    @property
    def label(self):
        if self.name:
            return self.name
        if "Game Porting Toolkit" in self.bin_dir or "game-porting-toolkit" in self.bin_dir:
            return "Game Porting Toolkit"
        if "Whisky" in self.bin_dir:
            return "Whisky Wine"
        for name in ("Crossover", "Stable", "Staging", "Devel"):
            if "Wine %s.app" % name in self.bin_dir:
                return "Wine " + name
        return "Wine"

    def describe(self):
        return "%s (%s)%s" % (self.label, self.bin_dir,
                              ", D3DMetal" if self.d3dmetal else "")


def _first_exe(d, names):
    for n in names:
        p = os.path.join(d, n)
        if os.path.isfile(p) and os.access(p, os.X_OK):
            return p
    return None


def _from_path_like(p):
    p = os.path.expanduser(p)
    if os.path.isfile(p):
        p = os.path.dirname(p)
    if os.path.isdir(os.path.join(p, "Contents", "Resources", "wine", "bin")):
        p = os.path.join(p, "Contents", "Resources", "wine", "bin")
    elif os.path.isdir(os.path.join(p, "bin")) and not _first_exe(p, ["wine64", "wine"]):
        p = os.path.join(p, "bin")
    return Runtime(p)


# ---------------------------------------------------------- managed runtimes
WINE_BUILDS_API = "https://api.github.com/repos/Gcenx/macOS_Wine_builds/releases/latest"


def managed_dir():
    return os.path.join(store.home_dir(), "runtimes")


def _locate_bin(top, depth=7):
    """Find the wine bin directory somewhere inside an extracted runtime."""
    for root, dirs, _files in os.walk(top):
        if root[len(top):].count(os.sep) >= depth:
            dirs[:] = []
            continue
        if os.path.basename(root) == "bin" and _first_exe(root, ["wine64", "wine"]):
            return root
    return None


def managed_runtimes():
    """{name: Runtime} for runtimes GamePort downloaded itself."""
    out = {}
    try:
        names = sorted(os.listdir(managed_dir()))
    except FileNotFoundError:
        return out
    for n in names:
        b = _locate_bin(os.path.join(managed_dir(), n))
        if b:
            rt = Runtime(b)
            if rt.ok:
                rt.name = n
                out[n] = rt
    return out


def resolve(spec):
    """A runtime from a managed name (e.g. wine-devel-11.23) or a path."""
    managed = managed_runtimes()
    if spec in managed:
        return managed[spec]
    # allow a prefix such as "wine-devel" -> newest wine-devel-*
    matches = sorted((n for n in managed if n.startswith(spec)), key=_version_key)
    if matches:
        return managed[matches[-1]]
    if spec in ("gptk", "game-porting-toolkit"):
        rt = Runtime(CANDIDATES[0])
        return rt if rt.ok else None
    rt = _from_path_like(spec)
    return rt if rt.ok else None


def _version_key(name):
    nums = [int(x) for x in name.replace("-", ".").split(".") if x.isdigit()]
    return nums


def for_game(game):
    """The runtime a game should use: its own choice, else the default."""
    if os.environ.get("GAMEPORT_RUNTIME"):
        return find_runtime()
    spec = game.get("runtime") if game else None
    if spec:
        return resolve(spec)
    return find_runtime()


def newest_modern():
    """Newest GamePort-managed runtime on Wine 10+ (has mode emulation)."""
    best = None
    for n, rt in managed_runtimes().items():
        nums = _version_key(n)
        if nums and nums[0] >= 10 and (best is None or nums > _version_key(best.name)):
            best = rt
    return best


def latest_build(channel):
    """(version, asset name, size, url) of Gcenx's newest macOS Wine build."""
    req = urllib.request.Request(WINE_BUILDS_API, headers={"User-Agent": "gameport"})
    with urllib.request.urlopen(req, timeout=30) as r:
        rel = json.load(r)
    want = "wine-%s-" % channel
    for a in rel.get("assets", []):
        if a["name"].startswith(want) and a["name"].endswith("-macos-x64.tar.xz"):
            return rel["tag_name"], a["name"], a["size"], a["browser_download_url"]
    raise RuntimeError("no %s build in the latest release" % channel)


def install_managed(channel, progress=print):
    version, asset, size, url = latest_build(channel)
    name = "wine-%s-%s" % (channel, version)
    dest = os.path.join(managed_dir(), name)
    if name in managed_runtimes():
        progress("%s is already installed." % name)
        return managed_runtimes()[name]
    os.makedirs(managed_dir(), exist_ok=True)
    tarball = os.path.join(managed_dir(), asset)
    progress("Downloading %s (%d MB)..." % (asset, size // 1000000))
    if subprocess.call(["curl", "-fL", "--progress-bar", "-o", tarball, url]) != 0:
        raise RuntimeError("download failed")
    progress("Unpacking...")
    tmp = dest + ".partial"
    shutil.rmtree(tmp, ignore_errors=True)
    os.makedirs(tmp)
    # tar(1) keeps the symlinks and permissions the runtime needs
    if subprocess.call(["tar", "-xJf", tarball, "-C", tmp]) != 0:
        raise RuntimeError("unpacking failed")
    os.remove(tarball)
    subprocess.call(["xattr", "-dr", "com.apple.quarantine", tmp],
                    stderr=subprocess.DEVNULL)
    os.replace(tmp, dest)
    rt = managed_runtimes().get(name)
    if not rt:
        raise RuntimeError("unpacked, but no wine binary found in %s" % dest)
    return rt


def find_runtime():
    """Return the configured runtime, else the best one installed, else None."""
    override = os.environ.get("GAMEPORT_RUNTIME") or store.load_config().get("runtime")
    if override:
        rt = _from_path_like(override)
        return rt if rt.ok else None
    found = [Runtime(c) for c in CANDIDATES if os.path.isdir(c)]
    found = [r for r in found if r.ok]
    w = shutil.which("wine64") or shutil.which("wine")
    if w:
        found.append(Runtime(os.path.dirname(os.path.realpath(w))))
    if not found:
        return None
    found.sort(key=lambda r: not r.d3dmetal)  # prefer D3DMetal builds
    return found[0]


def all_runtimes():
    out = list(managed_runtimes().values())
    seen = {os.path.realpath(r.wine) for r in out}
    for c in CANDIDATES:
        if os.path.isdir(c):
            r = Runtime(c)
            # skip Homebrew's symlinks to a runtime already listed
            if r.ok and os.path.realpath(r.wine) not in seen:
                seen.add(os.path.realpath(r.wine))
                out.append(r)
    return out
