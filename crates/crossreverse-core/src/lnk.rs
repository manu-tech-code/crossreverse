//! Windows shell link (`.lnk`) reader, per the public MS-SHLLINK format.
//! Enough to learn a shortcut's target, arguments and icon so launchers can
//! show the right name and icon.

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShellLink {
    /// Windows path of the target, e.g. `C:\Program Files\App\app.exe`.
    pub target: Option<String>,
    pub arguments: Option<String>,
    pub working_dir: Option<String>,
    pub description: Option<String>,
    pub relative_path: Option<String>,
    pub icon_location: Option<String>,
    pub icon_index: i32,
}

const HAS_ID_LIST: u32 = 0x1;
const HAS_LINK_INFO: u32 = 0x2;
const HAS_NAME: u32 = 0x4;
const HAS_RELATIVE_PATH: u32 = 0x8;
const HAS_WORKING_DIR: u32 = 0x10;
const HAS_ARGUMENTS: u32 = 0x20;
const HAS_ICON_LOCATION: u32 = 0x40;
const IS_UNICODE: u32 = 0x80;

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}
fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn cstr(d: &[u8], o: usize) -> Option<String> {
    let s = d.get(o..)?;
    let end = s.iter().position(|&b| b == 0)?;
    Some(s[..end].iter().map(|&b| b as char).collect())
}

fn wstr(d: &[u8], o: usize) -> Option<String> {
    let mut units = Vec::new();
    let mut i = o;
    loop {
        let u = u16_at(d, i)?;
        if u == 0 {
            break;
        }
        units.push(u);
        i += 2;
    }
    Some(String::from_utf16_lossy(&units))
}

pub fn parse(d: &[u8]) -> Option<ShellLink> {
    if u32_at(d, 0)? != 0x4c {
        return None;
    }
    let flags = u32_at(d, 0x14)?;
    let icon_index = u32_at(d, 0x38)? as i32;
    let mut pos = 0x4c;
    let mut link = ShellLink {
        icon_index,
        ..Default::default()
    };
    let mut idlist_path = None;

    if flags & HAS_ID_LIST != 0 {
        let size = u16_at(d, pos)? as usize;
        idlist_path = idlist_to_path(d.get(pos + 2..pos + 2 + size)?);
        pos += 2 + size;
    }
    if flags & HAS_LINK_INFO != 0 {
        let size = u32_at(d, pos)? as usize;
        let li = d.get(pos..pos + size)?;
        let header = u32_at(li, 4)? as usize;
        let li_flags = u32_at(li, 8)?;
        if li_flags & 1 != 0 {
            let base_off = u32_at(li, 16)? as usize;
            let suffix_off = u32_at(li, 24)? as usize;
            let (mut base, mut suffix) = (cstr(li, base_off), cstr(li, suffix_off));
            if header >= 0x24 {
                if let Some(o) = u32_at(li, 28).filter(|&o| o != 0) {
                    base = wstr(li, o as usize).or(base);
                }
                if let Some(o) = u32_at(li, 32).filter(|&o| o != 0) {
                    suffix = wstr(li, o as usize).or(suffix);
                }
            }
            if let Some(b) = base {
                link.target = Some(format!("{}{}", b, suffix.unwrap_or_default()));
            }
        }
        pos += size;
    }
    let unicode = flags & IS_UNICODE != 0;
    let mut read_string = |present: bool| -> Option<Option<String>> {
        if !present {
            return Some(None);
        }
        let count = u16_at(d, pos)? as usize;
        pos += 2;
        let s = if unicode {
            let units: Vec<u16> = (0..count)
                .map(|i| u16_at(d, pos + i * 2))
                .collect::<Option<_>>()?;
            pos += count * 2;
            String::from_utf16_lossy(&units)
        } else {
            let b = d.get(pos..pos + count)?;
            pos += count;
            b.iter().map(|&c| c as char).collect()
        };
        Some(Some(s))
    };
    link.description = read_string(flags & HAS_NAME != 0)?;
    link.relative_path = read_string(flags & HAS_RELATIVE_PATH != 0)?;
    link.working_dir = read_string(flags & HAS_WORKING_DIR != 0)?;
    link.arguments = read_string(flags & HAS_ARGUMENTS != 0)?;
    link.icon_location = read_string(flags & HAS_ICON_LOCATION != 0)?;
    if link.target.is_none() {
        link.target = idlist_path;
    }
    Some(link)
}

/// Best-effort path from an item ID list: a drive item ("C:\") followed by
/// file-system items, using the long name from the 0xBEEF0004 extension
/// block when present.
fn idlist_to_path(list: &[u8]) -> Option<String> {
    let mut pos = 0;
    let mut path = String::new();
    while pos + 2 <= list.len() {
        let size = u16_at(list, pos)? as usize;
        if size == 0 {
            break;
        }
        let item = list.get(pos..pos + size)?;
        let kind = *item.get(2)?;
        if kind & 0x70 == 0x20 {
            // Volume item: "C:\" ASCII at offset 3.
            if let Some(drive) = cstr(item, 3) {
                path = drive;
            }
        } else if kind & 0x70 == 0x30 && !path.is_empty() {
            let short = cstr(item, 14).unwrap_or_default();
            let name = long_name(item).unwrap_or(short);
            if !path.ends_with('\\') {
                path.push('\\');
            }
            path.push_str(&name);
        }
        pos += size;
    }
    (!path.is_empty()).then_some(path)
}

fn long_name(item: &[u8]) -> Option<String> {
    let sig = 0xbeef_0004u32.to_le_bytes();
    let at = item.windows(4).position(|w| w == sig)?;
    // Extension block starts 4 bytes before the signature (size, version).
    let block = at.checked_sub(4)?;
    let version = u16_at(item, block + 2)?;
    // Long name offset: 0x12 for version 3, 0x1a for 7, 0x1e for 8+.
    let name_off = match version {
        0..=6 => 0x12,
        7 => 0x1a,
        _ => 0x1e,
    };
    wstr(item, block + name_off).filter(|s| !s.is_empty())
}

/// Writes a unicode shell link pointing at `target` (a Windows path), with
/// optional arguments, working directory and description. Uses LinkInfo
/// (local base path) so Windows and Wine can both resolve it.
pub fn write(target: &str, arguments: &str, working_dir: &str, description: &str) -> Vec<u8> {
    let mut d = vec![0u8; 0x4c];
    d[0..4].copy_from_slice(&0x4cu32.to_le_bytes());
    // CLSID 00021401-0000-0000-C000-000000000046
    d[4..20].copy_from_slice(&[
        0x01, 0x14, 0x02, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46,
    ]);
    let mut flags = HAS_LINK_INFO | IS_UNICODE;
    if !description.is_empty() {
        flags |= HAS_NAME;
    }
    if !working_dir.is_empty() {
        flags |= HAS_WORKING_DIR;
    }
    if !arguments.is_empty() {
        flags |= HAS_ARGUMENTS;
    }
    d[0x14..0x18].copy_from_slice(&flags.to_le_bytes());
    d[0x3c..0x40].copy_from_slice(&1u32.to_le_bytes()); // SW_SHOWNORMAL
                                                        // LinkInfo with ANSI and Unicode local base path.
    let ansi: Vec<u8> = target
        .chars()
        .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
        .chain([0])
        .collect();
    let wide: Vec<u8> = target
        .encode_utf16()
        .chain([0])
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let header = 0x24usize;
    let ansi_off = header;
    let suffix_off = ansi_off + ansi.len();
    let wide_off = suffix_off + 1;
    let wsuffix_off = wide_off + wide.len();
    let total = wsuffix_off + 2;
    let mut li = vec![0u8; header];
    li[0..4].copy_from_slice(&(total as u32).to_le_bytes());
    li[4..8].copy_from_slice(&(header as u32).to_le_bytes());
    li[8..12].copy_from_slice(&1u32.to_le_bytes());
    li[16..20].copy_from_slice(&(ansi_off as u32).to_le_bytes());
    li[24..28].copy_from_slice(&(suffix_off as u32).to_le_bytes());
    li[28..32].copy_from_slice(&(wide_off as u32).to_le_bytes());
    li[32..36].copy_from_slice(&(wsuffix_off as u32).to_le_bytes());
    li.extend_from_slice(&ansi);
    li.push(0);
    li.extend_from_slice(&wide);
    li.extend_from_slice(&[0, 0]);
    d.extend_from_slice(&li);
    for (present, s) in [
        (!description.is_empty(), description),
        (!working_dir.is_empty(), working_dir),
        (!arguments.is_empty(), arguments),
    ] {
        if present {
            d.extend_from_slice(&(s.encode_utf16().count() as u16).to_le_bytes());
            d.extend(s.encode_utf16().flat_map(|u| u.to_le_bytes()));
        }
    }
    d.extend_from_slice(&[0, 0, 0, 0]); // terminal block
    d
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn utf16(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
    }

    /// Builds a unicode .lnk with LinkInfo (local base path) and string data.
    pub fn synthetic_lnk(target: &str, args: &str, icon: &str) -> Vec<u8> {
        let mut d = vec![0u8; 0x4c];
        d[0..4].copy_from_slice(&0x4cu32.to_le_bytes());
        let flags = HAS_LINK_INFO | HAS_NAME | HAS_ARGUMENTS | HAS_ICON_LOCATION | IS_UNICODE;
        d[0x14..0x18].copy_from_slice(&flags.to_le_bytes());
        d[0x38..0x3c].copy_from_slice(&2u32.to_le_bytes());
        // LinkInfo: header 0x1c, base path right after header, empty suffix.
        let mut li = vec![0u8; 0x1c];
        let base_off = 0x1c;
        let mut base = target.as_bytes().to_vec();
        base.push(0);
        let suffix_off = base_off + base.len();
        li[4..8].copy_from_slice(&0x1cu32.to_le_bytes());
        li[8..12].copy_from_slice(&1u32.to_le_bytes());
        li[16..20].copy_from_slice(&(base_off as u32).to_le_bytes());
        li[24..28].copy_from_slice(&(suffix_off as u32).to_le_bytes());
        li.extend_from_slice(&base);
        li.push(0);
        let size = li.len() as u32;
        li[0..4].copy_from_slice(&size.to_le_bytes());
        d.extend_from_slice(&li);
        for s in ["My App", args, icon] {
            d.extend_from_slice(&(s.encode_utf16().count() as u16).to_le_bytes());
            d.extend_from_slice(&utf16(s));
        }
        d
    }

    #[test]
    fn parses_link_info_and_strings() {
        let d = synthetic_lnk(
            "C:\\Program Files\\App\\app.exe",
            "--fast",
            "C:\\Program Files\\App\\app.ico",
        );
        let l = parse(&d).unwrap();
        assert_eq!(l.target.as_deref(), Some("C:\\Program Files\\App\\app.exe"));
        assert_eq!(l.arguments.as_deref(), Some("--fast"));
        assert_eq!(l.description.as_deref(), Some("My App"));
        assert_eq!(
            l.icon_location.as_deref(),
            Some("C:\\Program Files\\App\\app.ico")
        );
        assert_eq!(l.icon_index, 2);
    }

    #[test]
    fn parses_id_list_fallback() {
        let mut d = vec![0u8; 0x4c];
        d[0..4].copy_from_slice(&0x4cu32.to_le_bytes());
        d[0x14..0x18].copy_from_slice(&HAS_ID_LIST.to_le_bytes());
        let mut items = Vec::new();
        // volume item
        let mut vol = vec![0u8; 3];
        vol.extend_from_slice(b"C:\\\0");
        vol.resize(25, 0);
        vol[2] = 0x2f;
        let vlen = vol.len() as u16;
        vol[0..2].copy_from_slice(&vlen.to_le_bytes());
        items.extend_from_slice(&vol);
        // file item with short name only
        let mut f = vec![0u8; 14];
        f[2] = 0x32;
        f.extend_from_slice(b"GAME.EXE\0");
        f.push(0);
        let flen = f.len() as u16;
        f[0..2].copy_from_slice(&flen.to_le_bytes());
        items.extend_from_slice(&f);
        items.extend_from_slice(&[0, 0]);
        d.extend_from_slice(&(items.len() as u16).to_le_bytes());
        d.extend_from_slice(&items);
        assert_eq!(parse(&d).unwrap().target.as_deref(), Some("C:\\GAME.EXE"));
    }

    #[test]
    fn written_links_round_trip() {
        let d = write(
            "C:\\Program Files\\Café\\app.exe",
            "-x \"y z\"",
            "C:\\Program Files\\Café",
            "Launch app",
        );
        let l = parse(&d).unwrap();
        assert_eq!(
            l.target.as_deref(),
            Some("C:\\Program Files\\Café\\app.exe")
        );
        assert_eq!(l.arguments.as_deref(), Some("-x \"y z\""));
        assert_eq!(l.working_dir.as_deref(), Some("C:\\Program Files\\Café"));
        assert_eq!(l.description.as_deref(), Some("Launch app"));
        let bare = parse(&write("C:\\a.exe", "", "", "")).unwrap();
        assert_eq!(bare.target.as_deref(), Some("C:\\a.exe"));
        assert_eq!(bare.arguments, None);
    }

    #[test]
    fn rejects_truncated_input() {
        let d = synthetic_lnk("C:\\a.exe", "", "");
        for cut in 0..d.len() {
            let _ = parse(&d[..cut]);
        }
        assert!(parse(b"nope").is_none());
    }
}
