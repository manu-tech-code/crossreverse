//! Minimal, bounds-checked PE (Windows executable) reader: machine type,
//! subsystem, imported DLLs and the application icon.
//!
//! Used to give launchers the program's own icon (CrossOver does this in its
//! GUI when it builds launcher bundles) and to guess a graphics backend from
//! the DirectX DLLs a program imports.

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Machine {
    X86,
    X64,
    Arm64,
    Other(u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeInfo {
    pub machine: Machine,
    /// 2 = GUI, 3 = console.
    pub subsystem: u16,
    /// Imported DLL names, lower-cased.
    pub imports: Vec<String>,
    /// .NET assembly (has a CLR header).
    pub is_dotnet: bool,
}

impl PeInfo {
    pub fn is_64bit(&self) -> bool {
        matches!(self.machine, Machine::X64 | Machine::Arm64)
    }
    pub fn imports_any(&self, dlls: &[&str]) -> bool {
        self.imports.iter().any(|i| dlls.iter().any(|d| i == d))
    }
}

#[derive(Debug, Clone, Copy)]
struct Section {
    va: u32,
    vsize: u32,
    raw_ptr: u32,
    raw_size: u32,
}

struct Pe<'a> {
    data: &'a [u8],
    sections: Vec<Section>,
    dirs: Vec<(u32, u32)>,
    machine: u16,
    subsystem: u16,
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}
fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

impl<'a> Pe<'a> {
    fn parse(data: &'a [u8]) -> Option<Self> {
        if data.get(0..2)? != b"MZ" {
            return None;
        }
        let pe = u32_at(data, 0x3c)? as usize;
        if data.get(pe..pe + 4)? != b"PE\0\0" {
            return None;
        }
        let coff = pe + 4;
        let machine = u16_at(data, coff)?;
        let nsec = u16_at(data, coff + 2)? as usize;
        let opt_size = u16_at(data, coff + 16)? as usize;
        let opt = coff + 20;
        let magic = u16_at(data, opt)?;
        let (nrva_off, dirs_off) = match magic {
            0x10b => (92, 96),
            0x20b => (108, 112),
            _ => return None,
        };
        let subsystem = u16_at(data, opt + 68)?;
        let nrva = (u32_at(data, opt + nrva_off)? as usize).min(16);
        let mut dirs = Vec::with_capacity(nrva);
        for i in 0..nrva {
            let o = opt + dirs_off + i * 8;
            dirs.push((u32_at(data, o)?, u32_at(data, o + 4)?));
        }
        let sec_start = opt + opt_size;
        let mut sections = Vec::with_capacity(nsec);
        for i in 0..nsec.min(96) {
            let s = sec_start + i * 40;
            sections.push(Section {
                vsize: u32_at(data, s + 8)?,
                va: u32_at(data, s + 12)?,
                raw_size: u32_at(data, s + 16)?,
                raw_ptr: u32_at(data, s + 20)?,
            });
        }
        Some(Pe {
            data,
            sections,
            dirs,
            machine,
            subsystem,
        })
    }

    fn rva_to_off(&self, rva: u32) -> Option<usize> {
        for s in &self.sections {
            let size = s.vsize.max(s.raw_size);
            if rva >= s.va && rva < s.va.checked_add(size)? {
                let delta = rva - s.va;
                if delta >= s.raw_size {
                    return None;
                }
                return Some((s.raw_ptr + delta) as usize);
            }
        }
        None
    }

    fn dir(&self, i: usize) -> Option<(u32, u32)> {
        self.dirs
            .get(i)
            .copied()
            .filter(|(rva, size)| *rva != 0 && *size != 0)
    }

    fn cstr_at_rva(&self, rva: u32) -> Option<String> {
        let off = self.rva_to_off(rva)?;
        let bytes = self.data.get(off..)?;
        let end = bytes.iter().take(512).position(|&b| b == 0)?;
        Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
    }

    fn imports(&self) -> Vec<String> {
        let mut out = Vec::new();
        let Some((rva, _)) = self.dir(1) else {
            return out;
        };
        let Some(mut off) = self.rva_to_off(rva) else {
            return out;
        };
        for _ in 0..1024 {
            let Some(name_rva) = u32_at(self.data, off + 12) else {
                break;
            };
            let first_thunk = u32_at(self.data, off + 16).unwrap_or(0);
            if name_rva == 0 && first_thunk == 0 {
                break;
            }
            if let Some(n) = self.cstr_at_rva(name_rva) {
                let n = n.to_ascii_lowercase();
                if !out.contains(&n) {
                    out.push(n);
                }
            }
            off += 20;
        }
        out
    }

    /// Resource directory walk: returns `(id_or_none, data_offset, size)` for
    /// every leaf under `type_id`. Named entries get `None` as id.
    fn resources(&self, type_id: u32) -> Vec<(Option<u32>, usize, usize)> {
        let mut out = Vec::new();
        let Some((rva, _)) = self.dir(2) else {
            return out;
        };
        let Some(base) = self.rva_to_off(rva) else {
            return out;
        };
        let entries = |dir_off: usize| -> Vec<(u32, u32)> {
            let named = u16_at(self.data, dir_off + 12).unwrap_or(0) as usize;
            let ids = u16_at(self.data, dir_off + 14).unwrap_or(0) as usize;
            (0..(named + ids).min(4096))
                .filter_map(|i| {
                    let e = dir_off + 16 + i * 8;
                    Some((u32_at(self.data, e)?, u32_at(self.data, e + 4)?))
                })
                .collect()
        };
        for (name, off) in entries(base) {
            if name != type_id || off & 0x8000_0000 == 0 {
                continue;
            }
            let l2 = base + (off & 0x7fff_ffff) as usize;
            for (name2, off2) in entries(l2) {
                let id = (name2 & 0x8000_0000 == 0).then_some(name2);
                let leaf = if off2 & 0x8000_0000 != 0 {
                    // Language level: take the first language.
                    let l3 = base + (off2 & 0x7fff_ffff) as usize;
                    match entries(l3).first() {
                        Some((_, o3)) if o3 & 0x8000_0000 == 0 => base + *o3 as usize,
                        _ => continue,
                    }
                } else {
                    base + off2 as usize
                };
                let (Some(data_rva), Some(size)) =
                    (u32_at(self.data, leaf), u32_at(self.data, leaf + 4))
                else {
                    continue;
                };
                if let Some(doff) = self.rva_to_off(data_rva) {
                    if doff
                        .checked_add(size as usize)
                        .is_some_and(|e| e <= self.data.len())
                    {
                        out.push((id, doff, size as usize));
                    }
                }
            }
        }
        out
    }
}

const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;

pub fn info(data: &[u8]) -> Option<PeInfo> {
    let pe = Pe::parse(data)?;
    let machine = match pe.machine {
        0x14c => Machine::X86,
        0x8664 => Machine::X64,
        0xaa64 => Machine::Arm64,
        m => Machine::Other(m),
    };
    Some(PeInfo {
        machine,
        subsystem: pe.subsystem,
        imports: pe.imports(),
        is_dotnet: pe.dir(14).is_some(),
    })
}

pub fn info_from_file(path: &Path) -> Option<PeInfo> {
    info(&std::fs::read(path).ok()?)
}

/// One image of the application icon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconImage {
    /// Pixels (0 in the directory means 256).
    pub width: u32,
    pub height: u32,
    pub bit_count: u16,
    /// Raw RT_ICON payload: PNG or a BMP DIB without file header.
    pub data: Vec<u8>,
}

impl IconImage {
    pub fn is_png(&self) -> bool {
        self.data.starts_with(b"\x89PNG")
    }
}

/// The images of the first icon group (the one Explorer shows for the file).
pub fn icon_images(data: &[u8]) -> Vec<IconImage> {
    let Some(pe) = Pe::parse(data) else {
        return Vec::new();
    };
    let groups = pe.resources(RT_GROUP_ICON);
    let icons = pe.resources(RT_ICON);
    let Some(&(_, goff, gsize)) = groups.first() else {
        return Vec::new();
    };
    let g = &data[goff..goff + gsize];
    let count = u16_at(g, 4).unwrap_or(0) as usize;
    let mut out = Vec::new();
    for i in 0..count.min(64) {
        let e = 6 + i * 14;
        let (Some(w), Some(h), Some(bits), Some(id)) =
            (g.get(e), g.get(e + 1), u16_at(g, e + 6), u16_at(g, e + 12))
        else {
            break;
        };
        if let Some(&(_, ioff, isize)) = icons.iter().find(|(iid, _, _)| *iid == Some(id as u32)) {
            out.push(IconImage {
                width: if *w == 0 { 256 } else { *w as u32 },
                height: if *h == 0 { 256 } else { *h as u32 },
                bit_count: bits,
                data: data[ioff..ioff + isize].to_vec(),
            });
        }
    }
    out
}

/// The best single image: largest, then deepest colour.
pub fn best_icon(data: &[u8]) -> Option<IconImage> {
    icon_images(data)
        .into_iter()
        .max_by_key(|i| (i.width * i.height, i.bit_count))
}

/// Wraps icon images into a standalone `.ico` file.
pub fn to_ico(images: &[IconImage]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for img in images {
        out.push(if img.width >= 256 { 0 } else { img.width as u8 });
        out.push(if img.height >= 256 {
            0
        } else {
            img.height as u8
        });
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&img.bit_count.to_le_bytes());
        out.extend_from_slice(&(img.data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += img.data.len() as u32;
    }
    for img in images {
        out.extend_from_slice(&img.data);
    }
    out
}

/// DirectX 9, 8, 7 (DirectDraw / Direct3D retained mode) without any
/// DXGI-era imports: games that typically ask for classic 4:3 display
/// modes such as 640x480 and need mode emulation on Mac screens.
pub fn is_old_directx(info: &PeInfo) -> bool {
    info.imports_any(&[
        "d3d9.dll",
        "d3d8.dll",
        "ddraw.dll",
        "d3drm.dll",
        "d3dim.dll",
    ]) && !info.imports_any(&[
        "d3d11.dll",
        "dxgi.dll",
        "d3d12.dll",
        "d3d10.dll",
        "d3d10_1.dll",
    ])
}

/// Guesses a graphics backend from imports: D3D12 → d3dmetal,
/// D3D9 and older → wined3d, D3D10/11 → None (runtime default is fine).
pub fn suggested_backend(info: &PeInfo) -> Option<crate::graphics::GraphicsBackend> {
    use crate::graphics::GraphicsBackend;
    if info.imports_any(&["d3d12.dll", "d3d12core.dll"]) {
        Some(GraphicsBackend::D3DMetal)
    } else if is_old_directx(info) {
        Some(GraphicsBackend::Wined3d)
    } else {
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Builds a tiny PE32+ with one section holding an import table and a
    /// resource tree with one icon group (two images).
    pub(crate) fn synthetic_pe() -> Vec<u8> {
        let mut d = vec![0u8; 0x400];
        d[0..2].copy_from_slice(b"MZ");
        d[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        d[0x80..0x84].copy_from_slice(b"PE\0\0");
        let coff = 0x84;
        d[coff..coff + 2].copy_from_slice(&0x8664u16.to_le_bytes());
        d[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes());
        d[coff + 16..coff + 18].copy_from_slice(&240u16.to_le_bytes());
        let opt = coff + 20;
        d[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        d[opt + 68..opt + 70].copy_from_slice(&2u16.to_le_bytes());
        d[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
        // section at RVA 0x1000, file 0x200, size 0x200
        let sec = opt + 240;
        d[sec..sec + 8].copy_from_slice(b".rsrc\0\0\0");
        d[sec + 8..sec + 12].copy_from_slice(&0x200u32.to_le_bytes());
        d[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        d[sec + 16..sec + 20].copy_from_slice(&0x200u32.to_le_bytes());
        d[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes());
        let w32 = |d: &mut Vec<u8>, o: usize, v: u32| d[o..o + 4].copy_from_slice(&v.to_le_bytes());
        let w16 = |d: &mut Vec<u8>, o: usize, v: u16| d[o..o + 2].copy_from_slice(&v.to_le_bytes());
        // Import dir at RVA 0x1000 (file 0x200): one descriptor + terminator; name at 0x1030.
        w32(&mut d, opt + 112 + 8, 0x1000);
        w32(&mut d, opt + 112 + 12, 40);
        w32(&mut d, 0x200 + 12, 0x1030);
        w32(&mut d, 0x200 + 16, 0x1040);
        d[0x230..0x23a].copy_from_slice(b"D3D12.dll\0");
        // Resource dir at RVA 0x1080 (file 0x280).
        w32(&mut d, opt + 112 + 16, 0x1080);
        w32(&mut d, opt + 112 + 20, 0x100);
        let r = 0x280usize;
        // root: 2 id entries (RT_ICON=3, RT_GROUP_ICON=14)
        w16(&mut d, r + 14, 2);
        w32(&mut d, r + 16, 3);
        w32(&mut d, r + 20, 0x8000_0000 | 0x20);
        w32(&mut d, r + 24, 14);
        w32(&mut d, r + 28, 0x8000_0000 | 0x48);
        // RT_ICON dir at r+0x20: ids 1 and 2 -> data entries at r+0x70, r+0x78
        w16(&mut d, r + 0x20 + 14, 2);
        w32(&mut d, r + 0x30, 1);
        w32(&mut d, r + 0x34, 0x70);
        w32(&mut d, r + 0x38, 2);
        w32(&mut d, r + 0x3c, 0x78);
        // RT_GROUP_ICON dir at r+0x48: id 1 -> data entry at r+0x60
        w16(&mut d, r + 0x48 + 14, 1);
        w32(&mut d, r + 0x58, 1);
        w32(&mut d, r + 0x5c, 0x60);
        // data entries: (rva, size)
        w32(&mut d, r + 0x60, 0x1100);
        w32(&mut d, r + 0x64, 6 + 2 * 14);
        w32(&mut d, r + 0x70, 0x1140);
        w32(&mut d, r + 0x74, 8);
        w32(&mut d, r + 0x78, 0x1150);
        w32(&mut d, r + 0x7c, 8);
        // group at file 0x300
        let g = 0x300;
        w16(&mut d, g + 2, 1);
        w16(&mut d, g + 4, 2);
        d[g + 6] = 32;
        d[g + 7] = 32;
        w16(&mut d, g + 6 + 6, 32);
        w32(&mut d, g + 6 + 8, 8);
        w16(&mut d, g + 6 + 12, 1);
        d[g + 20] = 0;
        d[g + 21] = 0;
        w16(&mut d, g + 20 + 6, 32);
        w32(&mut d, g + 20 + 8, 8);
        w16(&mut d, g + 20 + 12, 2);
        d[0x340..0x348].copy_from_slice(b"DIBDATA1");
        d[0x350..0x358].copy_from_slice(b"\x89PNGdata");
        d
    }

    #[test]
    fn parses_synthetic_pe() {
        let d = synthetic_pe();
        let i = info(&d).unwrap();
        assert_eq!(i.machine, Machine::X64);
        assert_eq!(i.subsystem, 2);
        assert_eq!(i.imports, ["d3d12.dll"]);
        assert_eq!(
            suggested_backend(&i),
            Some(crate::graphics::GraphicsBackend::D3DMetal)
        );
        let imgs = icon_images(&d);
        assert_eq!(imgs.len(), 2);
        assert_eq!(imgs[0].width, 32);
        let best = best_icon(&d).unwrap();
        assert_eq!(best.width, 256);
        assert!(best.is_png());
        let ico = to_ico(&imgs);
        assert_eq!(&ico[0..6], &[0, 0, 1, 0, 2, 0]);
        assert_eq!(u32_at(&ico, 6 + 12), Some(38));
        assert_eq!(&ico[38..46], b"DIBDATA1");
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        assert!(info(b"").is_none());
        assert!(info(b"MZ").is_none());
        let mut d = synthetic_pe();
        d.truncate(0x290);
        let _ = icon_images(&d);
        let _ = info(&d);
        for cut in (0..0x400).step_by(7) {
            let _ = icon_images(&synthetic_pe()[..cut]);
        }
    }

    #[test]
    fn reads_a_real_wine_exe_when_available() {
        let p = Path::new("/Applications/Game Porting Toolkit.app/Contents/Resources/wine/lib/wine/x86_64-windows/notepad.exe");
        let Ok(d) = std::fs::read(p) else { return };
        let i = info(&d).unwrap();
        assert_eq!(i.machine, Machine::X64);
        assert!(
            i.imports
                .iter()
                .any(|n| n == "kernel32.dll" || n == "user32.dll"),
            "{:?}",
            i.imports
        );
        assert!(!icon_images(&d).is_empty());
    }
}
