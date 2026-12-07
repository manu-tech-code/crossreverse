"""Minimal, dependency-free reader for Windows PE (.exe / .dll) files.

Pulls out what GamePort needs to decide how to run a game: CPU architecture,
imported DLLs (which reveal the DirectX / Vulkan / OpenGL version), whether it
is a .NET assembly, version-info strings, and the application icon.
"""

import struct

MACHINES = {0x14C: "x86", 0x8664: "x64", 0xAA64: "arm64", 0x1C4: "arm"}
SUBSYSTEMS = {2: "gui", 3: "console"}

RT_ICON = 3
RT_GROUP_ICON = 14
RT_VERSION = 16


class PEError(Exception):
    pass


class PEFile:
    def __init__(self, path):
        self.path = path
        with open(path, "rb") as f:
            self.data = f.read()
        self._parse_headers()

    # ------------------------------------------------------------------ headers
    def _u16(self, off):
        return struct.unpack_from("<H", self.data, off)[0]

    def _u32(self, off):
        return struct.unpack_from("<I", self.data, off)[0]

    def _parse_headers(self):
        d = self.data
        if len(d) < 0x40 or d[:2] != b"MZ":
            raise PEError("not a Windows executable (missing MZ header)")
        pe = self._u32(0x3C)
        if pe + 24 > len(d) or d[pe:pe + 4] != b"PE\0\0":
            raise PEError("not a PE file (DOS-only or corrupt executable)")
        coff = pe + 4
        self.machine_id = self._u16(coff)
        self.machine = MACHINES.get(self.machine_id, hex(self.machine_id))
        nsections = self._u16(coff + 2)
        opt_size = self._u16(coff + 16)
        self.characteristics = self._u16(coff + 18)
        self.is_dll = bool(self.characteristics & 0x2000)
        opt = coff + 20
        magic = self._u16(opt)
        if magic == 0x10B:
            self.is_64 = False
            nrva_off, dirs_off = opt + 92, opt + 96
        elif magic == 0x20B:
            self.is_64 = True
            nrva_off, dirs_off = opt + 108, opt + 112
        else:
            raise PEError("unknown optional header magic %#x" % magic)
        self.subsystem = SUBSYSTEMS.get(self._u16(opt + 68), "other")
        nrva = min(self._u32(nrva_off), 16)
        self.dirs = []
        for i in range(nrva):
            rva, size = struct.unpack_from("<II", d, dirs_off + i * 8)
            self.dirs.append((rva, size))
        self.sections = []
        sec = opt + opt_size
        for i in range(nsections):
            o = sec + i * 40
            name = d[o:o + 8].rstrip(b"\0").decode("ascii", "replace")
            vsize, va, rawsize, rawptr = struct.unpack_from("<IIII", d, o + 8)
            self.sections.append((name, va, max(vsize, rawsize), rawptr, rawsize))

    def _dir(self, index):
        if index < len(self.dirs):
            return self.dirs[index]
        return (0, 0)

    def rva_to_offset(self, rva):
        for _name, va, size, rawptr, rawsize in self.sections:
            if va <= rva < va + size:
                off = rva - va
                if off >= rawsize:
                    return None
                return rawptr + off
        return None

    def _cstr(self, rva, limit=512):
        off = self.rva_to_offset(rva)
        if off is None:
            return None
        end = self.data.find(b"\0", off, off + limit)
        if end < 0:
            return None
        return self.data[off:end].decode("latin-1")

    # ------------------------------------------------------------------ imports
    @property
    def is_dotnet(self):
        return self._dir(14)[0] != 0

    def imports(self):
        """Lower-cased names of every DLL this binary imports (incl. delay-load)."""
        names = []
        rva, _ = self._dir(1)
        if rva:
            off = self.rva_to_offset(rva)
            while off is not None and off + 20 <= len(self.data):
                fields = struct.unpack_from("<IIIII", self.data, off)
                if not any(fields):
                    break
                name = self._cstr(fields[3])
                if name:
                    names.append(name.lower())
                off += 20
        rva, _ = self._dir(13)
        if rva:
            off = self.rva_to_offset(rva)
            while off is not None and off + 32 <= len(self.data):
                fields = struct.unpack_from("<8I", self.data, off)
                if not any(fields):
                    break
                name = self._cstr(fields[1])
                if name:
                    names.append(name.lower())
                off += 32
        seen, out = set(), []
        for n in names:
            if n not in seen:
                seen.add(n)
                out.append(n)
        return out

    # ---------------------------------------------------------------- resources
    def resources(self):
        """{type_id: {name_id: bytes}} for integer-ID resources (first language)."""
        rva, _ = self._dir(2)
        if not rva:
            return {}
        base = self.rva_to_offset(rva)
        if base is None:
            return {}
        out = {}

        def entries(dir_off):
            if dir_off + 16 > len(self.data):
                return []
            named, ids = struct.unpack_from("<HH", self.data, dir_off + 12)
            res = []
            for i in range(min(named + ids, 4096)):
                e = dir_off + 16 + i * 8
                if e + 8 > len(self.data):
                    break
                name, target = struct.unpack_from("<II", self.data, e)
                res.append((name, target))
            return res

        def leaf(target, depth=0):
            # descend through any remaining directory levels (language)
            while target & 0x80000000 and depth < 4:
                sub = entries(base + (target & 0x7FFFFFFF))
                if not sub:
                    return None
                target = sub[0][1]
                depth += 1
            if target & 0x80000000:
                return None
            data_rva, size = struct.unpack_from("<II", self.data, base + target)
            off = self.rva_to_offset(data_rva)
            if off is None:
                return None
            return self.data[off:off + size]

        for type_name, type_target in entries(base):
            if type_name & 0x80000000 or not type_target & 0x80000000:
                continue
            bucket = {}
            for name, target in entries(base + (type_target & 0x7FFFFFFF)):
                key = name if not name & 0x80000000 else ("named", name & 0x7FFFFFFF)
                blob = leaf(target)
                if blob is not None:
                    bucket[key] = blob
            out[type_name] = bucket
        return out

    def best_icon(self):
        """Return the largest icon as a single-image .ico file (bytes), or None."""
        res = self.resources()
        groups = res.get(RT_GROUP_ICON, {})
        icons = res.get(RT_ICON, {})
        best = None
        for grp in groups.values():
            if len(grp) < 6:
                continue
            _r, typ, count = struct.unpack_from("<HHH", grp, 0)
            if typ != 1:
                continue
            for i in range(count):
                o = 6 + i * 14
                if o + 14 > len(grp):
                    break
                w, h, colors, _res, planes, bits, size, nid = struct.unpack_from(
                    "<BBBBHHIH", grp, o)
                blob = icons.get(nid)
                if not blob:
                    continue
                width = w or 256
                if blob[:8] == b"\x89PNG\r\n\x1a\n":
                    width = struct.unpack(">I", blob[16:20])[0]
                score = (width, bits)
                if best is None or score > best[0]:
                    best = (score, (w, h, colors, planes, bits, blob))
        if best is None:
            return None
        w, h, colors, planes, bits, blob = best[1]
        header = struct.pack("<HHH", 0, 1, 1)
        entry = struct.pack("<BBBBHHII", w, h, colors, 0, planes, bits, len(blob), 22)
        return header + entry + blob

    def version_strings(self):
        """Best-effort read of ProductName / FileDescription / CompanyName."""
        res = self.resources().get(RT_VERSION, {})
        out = {}
        for blob in res.values():
            for key in ("ProductName", "FileDescription", "CompanyName",
                        "ProductVersion", "OriginalFilename"):
                needle = (key + "\0").encode("utf-16-le")
                i = blob.find(needle)
                if i < 0:
                    continue
                j = i + len(needle)
                j += (-j) % 4  # value is DWORD aligned
                end = j
                while end + 1 < len(blob) and blob[end:end + 2] != b"\0\0":
                    end += 2
                value = blob[j:end].decode("utf-16-le", "ignore").strip()
                if value and key not in out:
                    out[key] = value
        return out
