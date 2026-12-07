"""End-to-end tests using a fake Wine runtime (no real Wine needed).

Run:  python3 -m unittest discover -s tests -v
"""

import os
import plistlib
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, ROOT)

from gameport_lib import scan  # noqa: E402
from gameport_lib.pe import PEFile  # noqa: E402

FAKE_RT = os.path.join(HERE, "fake_runtime", "bin")


def build_pe(path, dlls, machine=0x8664, icon_png=None):
    """Write a tiny but valid PE32+ file importing `dlls` (optionally with an icon)."""
    data = bytearray(0x1000)
    data[0:2] = b"MZ"
    struct.pack_into("<I", data, 0x3C, 0x40)
    data[0x40:0x44] = b"PE\0\0"
    coff = 0x44
    struct.pack_into("<HHIIIHH", data, coff, machine, 1, 0, 0, 0, 240, 0x22)
    opt = coff + 20
    struct.pack_into("<H", data, opt, 0x20B)
    struct.pack_into("<H", data, opt + 68, 2)  # GUI
    struct.pack_into("<I", data, opt + 108, 16)
    sec = opt + 240
    data[sec:sec + 8] = b".rdata\0\0"
    struct.pack_into("<IIII", data, sec + 8, 0xE00, 0x1000, 0xE00, 0x200)
    raw = lambda rva: rva - 0x1000 + 0x200  # noqa: E731
    # imports at rva 0x1000, names from 0x1100
    name_rva = 0x1100
    for i, dll in enumerate(dlls):
        struct.pack_into("<IIIII", data, raw(0x1000 + i * 20), 0, 0, 0, name_rva, 0)
        b = dll.encode() + b"\0"
        data[raw(name_rva):raw(name_rva) + len(b)] = b
        name_rva += 32
    struct.pack_into("<II", data, opt + 112 + 8, 0x1000, 20 * (len(dlls) + 1))
    if icon_png:
        # resource tree at rva 0x1400: types ICON(3) and GROUP_ICON(14)
        base = 0x1400

        def directory(off, entries):
            struct.pack_into("<IIHHHH", data, raw(base + off), 0, 0, 0, 0, 0, len(entries))
            for i, (ident, target) in enumerate(entries):
                struct.pack_into("<II", data, raw(base + off + 16 + i * 8), ident, target)

        directory(0x00, [(3, 0x80000000 | 0x40), (14, 0x80000000 | 0x80)])
        directory(0x40, [(1, 0x80000000 | 0x60)])     # icon id 1
        directory(0x60, [(1033, 0x100)])              # language -> data entry
        directory(0x80, [(1, 0x80000000 | 0xA0)])     # group id 1
        directory(0xA0, [(1033, 0x110)])
        icon_rva, grp_rva = 0x1600, 0x1580
        struct.pack_into("<IIII", data, raw(base + 0x100), icon_rva, len(icon_png), 0, 0)
        grp = struct.pack("<HHH", 0, 1, 1) + struct.pack(
            "<BBBBHHIH", 0, 0, 0, 0, 1, 32, len(icon_png), 1)
        struct.pack_into("<IIII", data, raw(base + 0x110), grp_rva, len(grp), 0, 0)
        data[raw(grp_rva):raw(grp_rva) + len(grp)] = grp
        data[raw(icon_rva):raw(icon_rva) + len(icon_png)] = icon_png
        struct.pack_into("<II", data, opt + 112 + 16, base, 0x200)
    with open(path, "wb") as f:
        f.write(bytes(data))


def read(path):
    with open(path) as f:
        return f.read()


def make_png(path, size=64):
    """A real PNG made with macOS sips from a generated TIFF-free BMP."""
    bmp = os.path.join(os.path.dirname(path), "seed.bmp")
    row = b"\x20\x80\xf0" * size + b"\0" * ((4 - size * 3 % 4) % 4)
    pixels = row * size
    header = b"BM" + struct.pack("<IHHI", 54 + len(pixels), 0, 0, 54)
    dib = struct.pack("<IiiHHIIiiII", 40, size, size, 1, 24, 0, len(pixels), 2835, 2835, 0, 0)
    with open(bmp, "wb") as f:
        f.write(header + dib + pixels)
    subprocess.check_call(["sips", "-s", "format", "png", bmp, "--out", path],
                          stdout=subprocess.DEVNULL)
    with open(path, "rb") as f:
        return f.read()


class PETests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def test_imports_and_arch(self):
        p = os.path.join(self.tmp, "Game.exe")
        build_pe(p, ["KERNEL32.dll", "d3d11.dll", "dxgi.dll"])
        pe = PEFile(p)
        self.assertEqual(pe.machine, "x64")
        self.assertEqual(pe.subsystem, "gui")
        self.assertEqual(pe.imports(), ["kernel32.dll", "d3d11.dll", "dxgi.dll"])

    def test_icon_extraction(self):
        png = make_png(os.path.join(self.tmp, "i.png"))
        p = os.path.join(self.tmp, "Game.exe")
        build_pe(p, ["kernel32.dll"], icon_png=png)
        ico = PEFile(p).best_icon()
        self.assertTrue(ico.startswith(b"\0\0\1\0\1\0"))
        self.assertIn(b"\x89PNG", ico)

    def test_rejects_non_pe(self):
        p = os.path.join(self.tmp, "x.exe")
        with open(p, "wb") as f:
            f.write(b"hello")
        self.assertIn("error", scan.scan(p))


class ScanTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def test_dx11_x64_prefers_d3dmetal(self):
        p = os.path.join(self.tmp, "Game.exe")
        build_pe(p, ["kernel32.dll", "d3d11.dll"])
        r = scan.scan(p)
        self.assertEqual(r["graphics"], ["DirectX 11"])
        self.assertEqual(r["backend"], "d3dmetal")

    def test_dx11_32bit_uses_dxvk(self):
        p = os.path.join(self.tmp, "Game.exe")
        build_pe(p, ["d3d11.dll"], machine=0x14C)
        self.assertEqual(scan.scan(p)["backend"], "dxvk")

    def test_dx9_uses_wined3d_and_sees_dll_imports(self):
        p = os.path.join(self.tmp, "Game.exe")
        build_pe(p, ["kernel32.dll"])
        build_pe(os.path.join(self.tmp, "render.dll"), ["d3d9.dll"])
        r = scan.scan(p)
        self.assertEqual(r["graphics"], ["DirectX 9"])
        self.assertEqual(r["backend"], "wined3d")

    def test_anti_cheat_and_engine(self):
        p = os.path.join(self.tmp, "Game.exe")
        build_pe(p, ["d3d12.dll"])
        os.makedirs(os.path.join(self.tmp, "EasyAntiCheat"))
        open(os.path.join(self.tmp, "UnityPlayer.dll"), "w").close()
        r = scan.scan(p)
        self.assertEqual(r["anti_cheat"], ["Easy Anti-Cheat"])
        self.assertEqual(r["engines"], ["Unity"])
        self.assertEqual(r["verdict"], "Unlikely to work")


class EndToEndTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.env = dict(os.environ, GAMEPORT_HOME=os.path.join(self.tmp, "Users", "me", "home"),
                        GAMEPORT_APPS=os.path.join(self.tmp, "Apps"),
                        GAMEPORT_RUNTIME=FAKE_RT)
        os.makedirs(self.env["GAMEPORT_HOME"])
        png = make_png(os.path.join(self.tmp, "i.png"), 128)
        self.game_exe = os.path.join(self.tmp, "game.exe")
        build_pe(self.game_exe, ["kernel32.dll", "d3d11.dll"], icon_png=png)
        self.installer = os.path.join(self.tmp, "AlienShooterSetup.exe")
        build_pe(self.installer, ["kernel32.dll"])

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def gp(self, *args, extra=None):
        env = dict(self.env, **(extra or {}))
        r = subprocess.run([sys.executable, os.path.join(ROOT, "gameport")] + list(args),
                           env=env, capture_output=True, text=True, stdin=subprocess.DEVNULL)
        return r

    def calls(self):
        with open(os.path.join(self.env["GAMEPORT_HOME"], "calls.log")) as f:
            return f.read()

    def test_install_wrap_run_config_remove(self):
        r = self.gp("install", self.installer, "--yes",
                    extra={"FAKE_INSTALL_FROM": self.game_exe})
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        gid = "alienshooter"
        self.assertIn("id: alienshooter,", r.stdout)
        self.assertIn("backend: d3dmetal", r.stdout)

        # picked the game, not the uninstaller
        cfg = self.gp("config", gid).stdout
        self.assertIn("AlienShooter.exe", cfg)
        self.assertNotIn("unins000", cfg)

        # bottle was booted with Mono/Gecko prompts disabled
        log = self.calls()
        self.assertIn("wine64 wineboot --init", log)
        self.assertIn("winecfg -v win10", log)

        # the .app exists, has an icon, a valid plist and a runnable launcher
        app = os.path.join(self.env["GAMEPORT_APPS"], "AlienShooter.app")
        self.assertTrue(os.path.isdir(app), r.stdout)
        with open(os.path.join(app, "Contents", "Info.plist"), "rb") as f:
            info = plistlib.load(f)
        self.assertEqual(info["CFBundleExecutable"], "launcher")
        self.assertEqual(info["LSApplicationCategoryType"], "public.app-category.games")
        self.assertTrue(os.path.getsize(os.path.join(app, "Contents/Resources/AppIcon.icns")) > 1000)
        launcher = os.path.join(app, "Contents", "MacOS", "launcher")
        script = read(launcher)
        self.assertIn("ROSETTA_ADVERTISE_AVX=1", script)
        self.assertNotIn("WINEDLLOVERRIDES", script)  # d3dmetal: no overrides
        subprocess.check_call(["bash", "-n", launcher])
        # actually launch the app's script against the fake wine
        subprocess.check_call([launcher], env=dict(os.environ, GAMEPORT_HOME=self.env["GAMEPORT_HOME"]))
        last = self.calls().splitlines()[-1]
        self.assertIn("AlienShooter.exe", last)
        self.assertTrue(last.endswith("PWD=" + os.path.dirname(last.split(" | ")[0][7:])))
        self.assertIn("/Fake Studio/Alien Shooter", last.split("PWD=")[1])

        # config change rewrites the launcher
        r = self.gp("config", gid, "--backend", "wined3d", "--hud", "on",
                    "--args", "-windowed -nointro")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        script = read(launcher)
        self.assertIn("d3d12,d3d11,d3d10core,dxgi=b", script)
        self.assertIn("MTL_HUD_ENABLED=1", script)
        self.assertIn("-windowed -nointro", script)

        # auto-confirm the startup dialog + a Wine registry setting
        r = self.gp("config", gid, "--autoclick", "game:OK:1024 x 768 x 32bpp",
                    "--wine-setting", "Direct3D\\csmt=0")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        script = read(launcher)
        self.assertIn("gpclick.exe game OK 60 '1024 x 768 x 32bpp' >/dev/null 2>&1 &", script)
        self.assertIn("Direct3D /v csmt /t REG_DWORD /d 0", self.calls())
        subprocess.check_call(["bash", "-n", launcher])

        # gameport run uses the same environment
        r = self.gp("run", gid)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        last = self.calls().splitlines()[-1]
        self.assertIn("-windowed -nointro", last)
        self.assertIn("HUD=1", last)

        self.assertIn(gid, self.gp("list").stdout)
        r = self.gp("remove", gid, "--purge", "--yes")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertFalse(os.path.exists(app))
        self.assertFalse(os.path.exists(os.path.join(self.env["GAMEPORT_HOME"], "bottles", gid)))

    def test_add_portable_game_with_copy(self):
        folder = os.path.join(self.tmp, "Portable Game")
        os.makedirs(folder)
        shutil.copy(self.game_exe, os.path.join(folder, "Portable.exe"))
        r = self.gp("add", os.path.join(folder, "Portable.exe"), "--copy",
                    "--name", "Portable Game", "--backend", "dxvk")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        # dxvk isn't imported, so it falls back and says why
        self.assertIn("falling back to wined3d", r.stdout)
        copied = os.path.join(self.env["GAMEPORT_HOME"], "bottles", "portable-game",
                              "drive_c", "Games", "Portable Game", "Portable.exe")
        self.assertTrue(os.path.exists(copied))

    def test_old_game_uses_modern_runtime_with_mode_emulation(self):
        # a "downloaded" Wine 11 runtime (copy of the fake one)
        managed = os.path.join(self.env["GAMEPORT_HOME"], "runtimes", "wine-devel-11.23",
                               "Wine Devel.app", "Contents", "Resources", "wine")
        shutil.copytree(os.path.join(HERE, "fake_runtime"), managed, symlinks=True)
        env = dict(self.env)
        env.pop("GAMEPORT_RUNTIME")
        # default runtime stays the fake one (via config, not the env override)
        with open(os.path.join(self.env["GAMEPORT_HOME"], "config.json"), "w") as f:
            f.write('{"runtime": "%s"}' % FAKE_RT)
        folder = os.path.join(self.tmp, "OldGame")
        os.makedirs(folder)
        old_exe = os.path.join(folder, "Old.exe")
        build_pe(old_exe, ["kernel32.dll", "d3d8.dll"], machine=0x14C)
        r = subprocess.run([sys.executable, os.path.join(ROOT, "gameport"), "add", old_exe,
                            "--name", "Old Game"], env=env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("using wine-devel-11.23 with classic resolutions emulated", r.stdout)
        self.assertIn("EmulateModeset /t REG_SZ /d y", self.calls())
        launcher = os.path.join(self.env["GAMEPORT_APPS"], "Old Game.app", "Contents",
                                "MacOS", "launcher")
        self.assertIn("wine-devel-11.23", read(launcher))

    def test_no_runtime_is_a_clear_error(self):
        r = self.gp("add", self.game_exe, extra={"GAMEPORT_RUNTIME": "/nonexistent"})
        self.assertEqual(r.returncode, 1)
        self.assertIn("gameport setup", r.stdout)


if __name__ == "__main__":
    unittest.main()
