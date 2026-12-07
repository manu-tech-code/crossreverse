"""Compatibility scanner: look at a game's files and predict how to run it."""

import os

from .pe import PEError, PEFile

GRAPHICS_DLLS = [
    # (dll, api label, rank) - higher rank wins when several are present
    ("d3d12.dll", "DirectX 12", 60),
    ("d3d11.dll", "DirectX 11", 50),
    ("d3d10_1.dll", "DirectX 10", 40),
    ("d3d10.dll", "DirectX 10", 40),
    ("vulkan-1.dll", "Vulkan", 45),
    ("d3d9.dll", "DirectX 9", 30),
    ("d3d8.dll", "DirectX 8", 20),
    ("ddraw.dll", "DirectDraw (DirectX 7 or older)", 10),
    ("opengl32.dll", "OpenGL", 15),
]

# File or folder names (lower case) that betray anti-cheat or DRM.
ANTI_CHEAT = {
    "easyanticheat": "Easy Anti-Cheat",
    "easyanticheat_x64.dll": "Easy Anti-Cheat",
    "easyanticheat_eos_setup.exe": "Easy Anti-Cheat",
    "battleye": "BattlEye",
    "beservice.exe": "BattlEye",
    "beservice_x64.exe": "BattlEye",
    "vgk.sys": "Riot Vanguard",
    "vgc.exe": "Riot Vanguard",
    "mhyprot2.sys": "miHoYo anti-cheat",
    "gameguard": "nProtect GameGuard",
    "xigncode": "XIGNCODE3",
    "pnkbstra.exe": "PunkBuster",
    "eaanticheat.gameservice.dll": "EA Javelin anti-cheat",
    "faceit": "FACEIT",
    "ricochet": "Ricochet",
}

ENGINES = {
    "unityplayer.dll": "Unity",
    "gameassembly.dll": "Unity (IL2CPP)",
    "unrealcefsubprocess.exe": "Unreal Engine",
    "godot": "Godot",
    "renpy": "Ren'Py",
    "nw.dll": "NW.js",
    "libcef.dll": "Chromium Embedded",
    "fna.dll": "FNA",
    "monogame.framework.dll": "MonoGame",
    "xnafx40_redist": "XNA",
}

LAUNCHERS = {
    "steam_api.dll": "Steamworks (may need Windows Steam running in the same bottle)",
    "steam_api64.dll": "Steamworks (may need Windows Steam running in the same bottle)",
    "eossdk-win64-shipping.dll": "Epic Online Services",
    "uplay_r1_loader64.dll": "Ubisoft Connect",
    "upc_r2_loader64.dll": "Ubisoft Connect",
    "galaxy64.dll": "GOG Galaxy (usually optional)",
}

INSTALLER_HINTS = ("setup", "install", "unins", "redist", "vcredist", "dxsetup",
                   "dotnet", "crashhandler", "crashreport", "launcherpatcher")

MAX_FILES = 4000


def _walk(game_dir, max_depth=3):
    base_depth = game_dir.rstrip(os.sep).count(os.sep)
    count = 0
    for root, dirs, files in os.walk(game_dir):
        depth = root.count(os.sep) - base_depth
        if depth >= max_depth:
            dirs[:] = []
        for name in dirs + files:
            count += 1
            if count > MAX_FILES:
                return
            yield root, name


def looks_like_installer(exe_path, pe=None):
    name = os.path.basename(exe_path).lower()
    if any(h in name for h in ("setup", "install")):
        return True
    if pe is not None:
        desc = " ".join(pe.version_strings().values()).lower()
        if "setup" in desc or "installer" in desc:
            return True
    return False


def scan(exe_path, game_dir=None):
    exe_path = os.path.abspath(exe_path)
    game_dir = game_dir or os.path.dirname(exe_path)
    report = {"exe": exe_path, "dir": game_dir, "warnings": [], "notes": []}
    try:
        pe = PEFile(exe_path)
    except (PEError, OSError) as e:
        report["error"] = str(e)
        return report

    report["arch"] = pe.machine
    report["dotnet"] = pe.is_dotnet
    report["version"] = pe.version_strings()
    report["installer"] = looks_like_installer(exe_path, pe)

    imported = set(pe.imports())
    anti_cheat, engines, launchers = set(), set(), set()
    scanned_dlls = 0
    # Only walk the folder when it's a game folder, not e.g. ~/Downloads.
    walk_dir = not report["installer"] and game_dir not in (
        os.path.expanduser("~/Downloads"), os.path.expanduser("~/Desktop"),
        os.path.expanduser("~"))
    if walk_dir:
        for root, name in _walk(game_dir):
            low = name.lower()
            if low in ANTI_CHEAT:
                anti_cheat.add(ANTI_CHEAT[low])
            for key, label in ENGINES.items():
                if low == key or (key in ("godot", "renpy") and low.startswith(key)):
                    engines.add(label)
            if low in LAUNCHERS:
                launchers.add(LAUNCHERS[low])
            if low.endswith("-win64-shipping.exe"):
                engines.add("Unreal Engine")
            if low.endswith((".dll", ".exe")) and scanned_dlls < 80:
                path = os.path.join(root, name)
                try:
                    if os.path.getsize(path) < 64 * 1024 * 1024:
                        imported |= set(PEFile(path).imports())
                        scanned_dlls += 1
                except (PEError, OSError):
                    pass

    apis = []
    for dll, label, rank in GRAPHICS_DLLS:
        if dll in imported and label not in [a[0] for a in apis]:
            apis.append((label, rank))
    apis.sort(key=lambda a: -a[1])
    report["graphics"] = [a[0] for a in apis]
    report["anti_cheat"] = sorted(anti_cheat)
    report["engines"] = sorted(engines)
    report["launchers"] = sorted(launchers)
    report["backend"], report["verdict"] = recommend(report, apis)
    return report


def recommend(report, apis):
    """Return (backend, verdict-text)."""
    w, n = report["warnings"], report["notes"]
    is64 = report.get("arch") == "x64"
    top = apis[0][0] if apis else None

    if report.get("installer"):
        n.append("This looks like an installer. Use `gameport install` and GamePort "
                 "will find the game it installs.")
    if report.get("arch") == "arm64":
        n.append("Built for Windows on ARM; Wine for macOS runs x86/x64 games, "
                 "so look for an x64 build instead.")
    if report.get("dotnet"):
        n.append(".NET program: may need `gameport tricks <id> dotnet48` "
                 "(or runs on Wine Mono out of the box).")
    if report["anti_cheat"]:
        w.append("Anti-cheat found (%s). Online games with kernel anti-cheat almost "
                 "never run under Wine on macOS." % ", ".join(report["anti_cheat"]))
    for l in report["launchers"]:
        n.append(l)
    if report.get("arch") == "x86" and not report.get("installer"):
        n.append("32-bit game: runs through Wine's WoW64 mode under Rosetta 2. "
                 "Apple's D3DMetal only supports 64-bit games.")

    if top in ("DirectX 12",):
        backend = "d3dmetal" if is64 else "dxvk"
        if not is64:
            w.append("32-bit DirectX 12 is rare and poorly supported.")
    elif top == "DirectX 11":
        backend = "d3dmetal" if is64 else "dxvk"
        n.append("If D3DMetal shows glitches, try `--backend dxvk`.")
    elif top == "DirectX 10":
        backend = "dxvk" if not is64 else "d3dmetal"
    elif top == "Vulkan":
        backend = "wined3d"
        n.append("Vulkan games go through Wine's winevulkan + MoltenVK; support varies.")
    elif top in ("DirectX 9", "DirectX 8", "DirectDraw (DirectX 7 or older)", "OpenGL"):
        backend = "wined3d"
    else:
        backend = "d3dmetal" if is64 else "wined3d"
        if not report.get("installer"):
            n.append("Couldn't spot the graphics API; it may be loaded at runtime.")

    if report["anti_cheat"]:
        verdict = "Unlikely to work"
    elif report.get("arch") == "arm64":
        verdict = "Wrong build"
    elif report.get("installer"):
        verdict = "Installer"
    elif top in ("DirectX 9", "DirectX 8", "DirectDraw (DirectX 7 or older)", "OpenGL"):
        verdict = "Good odds (older graphics APIs are Wine's strongest area)"
    elif top in ("DirectX 11", "DirectX 12") and is64:
        verdict = "Good odds with D3DMetal"
    else:
        verdict = "Worth a try"
    return backend, verdict


def format_report(r):
    if "error" in r:
        return "Cannot read %s: %s" % (r["exe"], r["error"])
    v = r.get("version", {})
    lines = [
        "File:      %s" % r["exe"],
        "Product:   %s" % (v.get("ProductName") or v.get("FileDescription") or "unknown"),
        "CPU:       %s%s" % (r["arch"], " (.NET)" if r["dotnet"] else ""),
        "Graphics:  %s" % (", ".join(r["graphics"]) or "not detected"),
    ]
    if r["engines"]:
        lines.append("Engine:    %s" % ", ".join(r["engines"]))
    lines.append("Backend:   %s" % r["backend"])
    lines.append("Verdict:   %s" % r["verdict"])
    for w in r["warnings"]:
        lines.append("  ! " + w)
    for n in r["notes"]:
        lines.append("  - " + n)
    return "\n".join(lines)
