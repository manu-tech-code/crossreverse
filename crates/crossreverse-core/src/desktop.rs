//! Desktop integration: Start Menu → launcher apps, plus file associations.
//!
//! CrossOver's pipeline is `.lnk` → `wineshelllink` → `cxmenu` →
//! `desktopdata/cxmenu/cxmenu_macosx.plist` → the GUI builds launcher apps
//! from its "Menu Helper" template. crossreverse scans the Start Menu
//! folders directly and records the result in `desktopdata/menus.json`.
//! It then builds one launcher app per shortcut: an AppleScript droplet made
//! with `osacompile`, carrying the program's own icon. Its document types
//! come from the bottle's registry associations, so double-clicking a file
//! opens it in the right Windows program. Each launcher calls back into the
//! `crossreverse` CLI, so the launch path is still the single
//! [`Launcher`](crate::launcher::Launcher).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::bottle::Bottle;
use crate::error::{Error, IoContext, Result};
use crate::registry::{self, Hive};
use crate::{lnk, pe};

pub const MENUS_FILE: &str = "menus.json";
pub const LAUNCHERS_STATE: &str = "launchers.json";
/// Info.plist keys stamped on generated launchers.
pub const PLIST_BOTTLE: &str = "CRBottleName";
pub const PLIST_BOTTLE_ID: &str = "CRBottleID";
pub const PLIST_ENTRY: &str = "CREntryID";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuEntry {
    /// Stable id: hash of the shortcut's path relative to drive_c.
    pub id: String,
    pub name: String,
    /// Start Menu folders below `Programs`, e.g. `["Notepad++"]`.
    pub folder: Vec<String>,
    /// Unix path of the `.lnk`.
    pub lnk: PathBuf,
    /// Windows path of the target program, if known.
    pub target: Option<String>,
    pub target_unix: Option<PathBuf>,
    pub arguments: Option<String>,
    /// Unix path of the file the icon comes from.
    pub icon_source: Option<PathBuf>,
    /// Uninstallers, readmes and help files: listed but get no launcher.
    pub hidden: bool,
    /// Extensions (no dot) this program opens per the bottle's registry.
    pub extensions: Vec<String>,
    pub lnk_mtime: u64,
}

/// Maps a Windows path to the bottle's Unix path, resolving case
/// differences and expanding common `%VARS%`. Returns `None` for paths on
/// drives the bottle does not map.
pub fn windows_to_unix(bottle_path: &Path, win: &str) -> Option<PathBuf> {
    let expanded = expand_win_vars(win.trim().trim_matches('"'));
    let normalized = expanded.replace('/', "\\");
    let (drive, rest) = normalized.split_once(':')?;
    if drive.len() != 1 {
        return None;
    }
    let dosdevices = bottle_path.join("dosdevices");
    let link = dosdevices.join(format!("{}:", drive.to_ascii_lowercase()));
    if !link.exists() {
        return None;
    }
    // Resolve the drive symlink lexically (c: -> ../drive_c) so paths read
    // as <bottle>/drive_c/... without canonicalising the bottle path.
    let mut path = match fs::read_link(&link) {
        Ok(t) if t.is_absolute() => t,
        Ok(t) => {
            let mut p = dosdevices.clone();
            for c in t.components() {
                match c {
                    std::path::Component::ParentDir => {
                        p.pop();
                    }
                    std::path::Component::CurDir => {}
                    other => p.push(other),
                }
            }
            p
        }
        Err(_) => link,
    };
    for comp in rest.split('\\').filter(|c| !c.is_empty()) {
        // Use the on-disk spelling (APFS is usually case-insensitive, so
        // `exists()` alone would keep the caller's casing).
        let found = fs::read_dir(&path).ok().and_then(|rd| {
            let names: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
            names
                .iter()
                .find(|n| n.to_string_lossy() == comp)
                .or_else(|| {
                    names
                        .iter()
                        .find(|n| n.to_string_lossy().eq_ignore_ascii_case(comp))
                })
                .cloned()
        });
        path = path.join(found.as_deref().unwrap_or(std::ffi::OsStr::new(comp)));
    }
    Some(path)
}

fn expand_win_vars(s: &str) -> String {
    let vars = [
        ("%programfiles(x86)%", "C:\\Program Files (x86)"),
        ("%programfiles%", "C:\\Program Files"),
        ("%commonprogramfiles%", "C:\\Program Files\\Common Files"),
        ("%systemroot%", "C:\\windows"),
        ("%windir%", "C:\\windows"),
        ("%systemdrive%", "C:"),
        ("%programdata%", "C:\\ProgramData"),
    ];
    let mut out = s.to_string();
    for (var, val) in vars {
        while let Some(i) = out.to_ascii_lowercase().find(var) {
            out.replace_range(i..i + var.len(), val);
        }
    }
    out
}

/// Start Menu and Desktop folders holding shortcuts, relative to drive_c.
fn shortcut_roots(drive_c: &Path) -> Vec<PathBuf> {
    let mut roots = vec![drive_c.join("ProgramData/Microsoft/Windows/Start Menu/Programs")];
    if let Ok(users) = fs::read_dir(drive_c.join("users")) {
        for u in users.filter_map(|e| e.ok()) {
            let u = u.path();
            roots.push(u.join("AppData/Roaming/Microsoft/Windows/Start Menu/Programs"));
            roots.push(u.join("Start Menu/Programs"));
            roots.push(u.join("Desktop"));
        }
    }
    roots
}

fn stable_id(s: &str) -> String {
    // FNV-1a 64: stable across runs and platforms.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.to_ascii_lowercase().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    format!("{h:016x}")
}

fn mtime(p: &Path) -> u64 {
    fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn is_noise(name: &str, target: Option<&str>) -> bool {
    let n = name.to_ascii_lowercase();
    let t = target.unwrap_or("").to_ascii_lowercase();
    [
        "uninstall",
        "unins000",
        "readme",
        "read me",
        "license",
        "website",
        "help",
        "manual",
    ]
    .iter()
    .any(|w| n.contains(w))
        || t.ends_with(".txt")
        || t.ends_with(".url")
        || t.ends_with(".chm")
        || t.ends_with(".pdf")
        || t.ends_with(".htm")
        || t.ends_with(".html")
        || t.contains("unins")
}

/// Scans the bottle's Start Menu and Desktop shortcuts.
pub fn scan(bottle: &Bottle) -> Vec<MenuEntry> {
    let drive_c = bottle.drive_c();
    let system = Hive::load(&bottle.path.join("system.reg"));
    let user = Hive::load(&bottle.path.join("user.reg"));
    let assocs = registry::associations(&system, &user);
    let mut entries: Vec<MenuEntry> = Vec::new();
    for root in shortcut_roots(&drive_c) {
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            for e in rd.filter_map(|e| e.ok()) {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                    continue;
                }
                let name = p
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let link = fs::read(&p)
                    .ok()
                    .and_then(|d| lnk::parse(&d))
                    .unwrap_or_default();
                let target_unix = link
                    .target
                    .as_deref()
                    .and_then(|t| windows_to_unix(&bottle.path, t));
                let icon_source = link
                    .icon_location
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .and_then(|i| windows_to_unix(&bottle.path, i))
                    .filter(|p| p.is_file())
                    .or_else(|| target_unix.clone().filter(|p| p.is_file()));
                let folder: Vec<String> = p
                    .parent()
                    .and_then(|par| par.strip_prefix(&root).ok())
                    .map(|rel| {
                        rel.iter()
                            .map(|c| c.to_string_lossy().into_owned())
                            .collect()
                    })
                    .unwrap_or_default();
                let rel = p
                    .strip_prefix(&drive_c)
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .into_owned();
                let extensions = match &link.target {
                    Some(t) => assocs
                        .iter()
                        .filter(|a| {
                            a.program.eq_ignore_ascii_case(t)
                                || expand_win_vars(&a.program).eq_ignore_ascii_case(t)
                        })
                        .filter(|a| bottle.association_enabled(&a.extension))
                        .map(|a| a.extension.clone())
                        .collect(),
                    None => Vec::new(),
                };
                entries.push(MenuEntry {
                    id: stable_id(&rel),
                    hidden: is_noise(&name, link.target.as_deref()),
                    name,
                    folder,
                    lnk_mtime: mtime(&p),
                    lnk: p,
                    target: link.target,
                    target_unix,
                    arguments: link.arguments.filter(|a| !a.is_empty()),
                    icon_source,
                    extensions,
                });
            }
        }
    }
    // The same program is often on both the Desktop and the Start Menu:
    // keep the Start Menu one.
    entries.sort_by(|a, b| {
        let desk = |e: &MenuEntry| e.lnk.components().any(|c| c.as_os_str() == "Desktop");
        (desk(a), a.name.to_lowercase()).cmp(&(desk(b), b.name.to_lowercase()))
    });
    let mut seen: Vec<(String, Option<String>)> = Vec::new();
    for e in entries.iter_mut() {
        let key = (
            e.name.to_lowercase(),
            e.target.as_ref().map(|t| t.to_lowercase()),
        );
        if seen.contains(&key) {
            e.hidden = true;
        } else {
            seen.push(key);
        }
    }
    entries.sort_by_key(|a| a.name.to_lowercase());
    entries
}

pub fn save_menus(bottle: &Bottle, entries: &[MenuEntry]) -> Result<()> {
    let path = bottle.desktopdata().join(MENUS_FILE);
    fs::create_dir_all(bottle.desktopdata()).at(bottle.desktopdata())?;
    let json = serde_json::to_string_pretty(entries).expect("menu entries serialize");
    fs::write(&path, json).at(&path)
}

pub fn load_menus(bottle: &Bottle) -> Vec<MenuEntry> {
    fs::read(bottle.desktopdata().join(MENUS_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// The Windows path a bottle sees for a Unix file: `C:\…` inside its
/// drive_c, `Z:\…` (the whole Mac) anywhere else.
pub fn unix_to_windows(bottle: &Bottle, p: &Path) -> String {
    let real = |x: &Path| fs::canonicalize(x).unwrap_or_else(|_| x.to_path_buf());
    let (file, drive_c) = (real(p), real(&bottle.drive_c()));
    match file.strip_prefix(&drive_c) {
        Ok(rel) => format!("C:\\{}", rel.to_string_lossy().replace('/', "\\")),
        Err(_) => format!("Z:{}", file.to_string_lossy().replace('/', "\\")),
    }
}

/// A readable name for a program: the game's folder for Unreal builds
/// (`Black Myth Wukong/b1/Binaries/Win64/b1-Win64-Shipping.exe`), else the
/// file name without `_`/`-Win64-Shipping` noise.
pub fn suggest_program_name(exe: &Path) -> String {
    let parts: Vec<String> = exe
        .iter()
        .map(|c| c.to_string_lossy().into_owned())
        .collect();
    if let Some(i) = parts
        .iter()
        .rposition(|c| c.eq_ignore_ascii_case("Binaries"))
    {
        // <Game>/<Project>/Binaries/Win64/x.exe: prefer <Game> when the
        // project folder is a short code name.
        if i >= 2 {
            let project = &parts[i - 1];
            let game = &parts[i - 2];
            return if project.len() <= 3 || project.eq_ignore_ascii_case("Engine") {
                game.clone()
            } else {
                project.replace('_', " ")
            };
        }
    }
    let stem = exe
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let stem = stem
        .trim_end_matches("-Win64-Shipping")
        .trim_end_matches("-Shipping")
        .replace('_', " ");
    let mut c = stem.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => stem,
    }
}

/// Adds a Start Menu shortcut for `exe` (a Unix path, inside the bottle or
/// anywhere on the Mac). Games that are copied in rather than installed
/// have no shortcut, and the Programs list and launchers come from
/// shortcuts. Returns the shortcut's path; an existing one is replaced.
pub fn add_program(bottle: &Bottle, exe: &Path, name: &str, args: &str) -> Result<PathBuf> {
    if !exe.is_file() {
        return Err(Error::Unsupported(format!(
            "{} is not a file",
            exe.display()
        )));
    }
    if name.trim().is_empty() {
        return Err(Error::Unsupported("the program needs a name".into()));
    }
    let name = sanitize_file_name(name.trim());
    let target = unix_to_windows(bottle, exe);
    let workdir = target.rsplit_once('\\').map(|(d, _)| d).unwrap_or("");
    let programs = bottle
        .drive_c()
        .join("ProgramData/Microsoft/Windows/Start Menu/Programs");
    fs::create_dir_all(&programs).at(&programs)?;
    let lnk_path = programs.join(format!("{name}.lnk"));
    fs::write(&lnk_path, lnk::write(&target, args.trim(), workdir, &name)).at(&lnk_path)?;
    Ok(lnk_path)
}

/// Writes the best icon from `source` (an exe/dll or .ico) as a PNG.
pub fn extract_icon_png(source: &Path, out_png: &Path) -> Result<bool> {
    let data = fs::read(source).at(source)?;
    let image = if data.starts_with(&[0, 0, 1, 0]) {
        ico_best(&data)
    } else {
        pe::best_icon(&data)
    };
    let Some(img) = image else { return Ok(false) };
    if let Some(dir) = out_png.parent() {
        fs::create_dir_all(dir).at(dir)?;
    }
    if img.is_png() {
        fs::write(out_png, &img.data).at(out_png)?;
        return Ok(true);
    }
    let ico = out_png.with_extension("ico");
    fs::write(&ico, pe::to_ico(std::slice::from_ref(&img))).at(&ico)?;
    let ok = Command::new("/usr/bin/sips")
        .args(["-s", "format", "png"])
        .arg(&ico)
        .arg("--out")
        .arg(out_png)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let _ = fs::remove_file(&ico);
    Ok(ok && out_png.is_file())
}

/// Largest image in a standalone .ico file.
fn ico_best(d: &[u8]) -> Option<pe::IconImage> {
    let count = u16::from_le_bytes([*d.get(4)?, *d.get(5)?]) as usize;
    let mut best: Option<pe::IconImage> = None;
    for i in 0..count.min(64) {
        let e = 6 + i * 16;
        let ent = d.get(e..e + 16)?;
        let w = if ent[0] == 0 { 256 } else { ent[0] as u32 };
        let h = if ent[1] == 0 { 256 } else { ent[1] as u32 };
        let bits = u16::from_le_bytes([ent[6], ent[7]]);
        let size = u32::from_le_bytes([ent[8], ent[9], ent[10], ent[11]]) as usize;
        let off = u32::from_le_bytes([ent[12], ent[13], ent[14], ent[15]]) as usize;
        let data = d.get(off..off.checked_add(size)?)?.to_vec();
        let cand = pe::IconImage {
            width: w,
            height: h,
            bit_count: bits,
            data,
        };
        if best
            .as_ref()
            .is_none_or(|b| (w * h, bits) > (b.width * b.height, b.bit_count))
        {
            best = Some(cand);
        }
    }
    best
}

/// Builds an `.icns` from a PNG (any size) via `sips` + `iconutil`.
pub fn png_to_icns(png: &Path, out: &Path) -> Result<()> {
    let set = out.with_extension("iconset");
    let _ = fs::remove_dir_all(&set);
    fs::create_dir_all(&set).at(&set)?;
    for (size, name) in [
        (16, "icon_16x16.png"),
        (32, "icon_16x16@2x.png"),
        (32, "icon_32x32.png"),
        (64, "icon_32x32@2x.png"),
        (128, "icon_128x128.png"),
        (256, "icon_128x128@2x.png"),
        (256, "icon_256x256.png"),
        (512, "icon_256x256@2x.png"),
        (512, "icon_512x512.png"),
    ] {
        let st = Command::new("/usr/bin/sips")
            .args([
                "-s",
                "format",
                "png",
                "-z",
                &size.to_string(),
                &size.to_string(),
            ])
            .arg(png)
            .arg("--out")
            .arg(set.join(name))
            .output()
            .at("/usr/bin/sips")?;
        if !st.status.success() {
            return Err(Error::CommandFailed {
                command: "sips".into(),
                status: st.status.to_string(),
            });
        }
    }
    let st = Command::new("/usr/bin/iconutil")
        .args(["-c", "icns"])
        .arg(&set)
        .arg("-o")
        .arg(out)
        .output()
        .at("/usr/bin/iconutil")?;
    let _ = fs::remove_dir_all(&set);
    if !st.status.success() {
        return Err(Error::CommandFailed {
            command: "iconutil".into(),
            status: String::from_utf8_lossy(&st.stderr).trim().to_string(),
        });
    }
    Ok(())
}

/// What a launcher does when opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchAction {
    /// `crossreverse start <lnk>`: honours the shortcut's args and workdir.
    Start(PathBuf),
    /// `crossreverse run <exe> [args]`.
    Run(PathBuf, Vec<String>),
}

#[derive(Debug, Clone)]
pub struct LauncherSpec {
    pub name: String,
    pub bottle: String,
    pub bottle_id: String,
    pub entry_id: String,
    pub cli: PathBuf,
    pub action: LaunchAction,
    pub icns: Option<PathBuf>,
    pub extensions: Vec<String>,
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn applescript_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The AppleScript source of a launcher. Launches are detached so the
/// applet quits at once; documents open via the bottle's associations.
pub fn launcher_script(spec: &LauncherSpec) -> String {
    // Launchers must use the same data directory they were made from.
    let cli = match std::env::var_os("CROSSREVERSE_HOME") {
        Some(h) => format!(
            "CROSSREVERSE_HOME={} {}",
            sh_quote(&h.to_string_lossy()),
            sh_quote(&spec.cli.to_string_lossy())
        ),
        None => sh_quote(&spec.cli.to_string_lossy()),
    };
    let bottle = sh_quote(&spec.bottle);
    let run = match &spec.action {
        LaunchAction::Start(lnk) => format!(
            "{cli} start --detach --bottle {bottle} {}",
            sh_quote(&lnk.to_string_lossy())
        ),
        LaunchAction::Run(exe, args) => {
            let mut s = format!(
                "{cli} run --detach --bottle {bottle} {}",
                sh_quote(&exe.to_string_lossy())
            );
            for a in args {
                s.push(' ');
                s.push_str(&sh_quote(a));
            }
            s
        }
    };
    let open_prefix = format!("{cli} start --detach --bottle {bottle} ");
    format!(
        "-- Generated by crossreverse; regenerate with `crossreverse bottle sync`.\n\
on run\n\tdo shell script {} \nend run\n\n\
on open theFiles\n\trepeat with f in theFiles\n\t\tdo shell script {} & quoted form of POSIX path of f & {}\n\tend repeat\nend open\n",
        applescript_string(&format!("{run} > /dev/null 2>&1 &")),
        applescript_string(&open_prefix),
        applescript_string(" > /dev/null 2>&1 &"),
    )
}

fn plutil(plist: &Path, args: &[&str]) -> Result<()> {
    let out = Command::new("/usr/bin/plutil")
        .args(args)
        .arg(plist)
        .output()
        .at("/usr/bin/plutil")?;
    if out.status.success() {
        Ok(())
    } else {
        Err(Error::CommandFailed {
            command: format!("plutil {}", args.join(" ")),
            status: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        })
    }
}

/// Creates (or replaces) the launcher app at `app`.
pub fn create_launcher_app(spec: &LauncherSpec, app: &Path) -> Result<()> {
    let parent = app.parent().expect("app path has a parent");
    fs::create_dir_all(parent).at(parent)?;
    let tmp = parent.join(format!(".{}.tmp.app", spec.entry_id));
    let _ = fs::remove_dir_all(&tmp);
    let script = parent.join(format!(".{}.applescript", spec.entry_id));
    fs::write(&script, launcher_script(spec)).at(&script)?;
    let out = Command::new("/usr/bin/osacompile")
        .arg("-o")
        .arg(&tmp)
        .arg(&script)
        .output()
        .at("/usr/bin/osacompile")?;
    let _ = fs::remove_file(&script);
    if !out.status.success() {
        return Err(Error::CommandFailed {
            command: "osacompile".into(),
            status: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    let plist = tmp.join("Contents/Info.plist");
    let bundle_id = format!(
        "app.crossreverse.launcher.{}.{}",
        sanitize_id(&spec.bottle_id),
        spec.entry_id
    );
    plutil(
        &plist,
        &["-replace", "CFBundleIdentifier", "-string", &bundle_id],
    )?;
    plutil(&plist, &["-replace", "CFBundleName", "-string", &spec.name])?;
    plutil(&plist, &["-replace", PLIST_BOTTLE, "-string", &spec.bottle])?;
    plutil(
        &plist,
        &["-replace", PLIST_BOTTLE_ID, "-string", &spec.bottle_id],
    )?;
    plutil(
        &plist,
        &["-replace", PLIST_ENTRY, "-string", &spec.entry_id],
    )?;
    let doc_types = if spec.extensions.is_empty() {
        "[]".to_string()
    } else {
        let exts: Vec<String> = spec
            .extensions
            .iter()
            .map(|e| serde_json::to_string(e).unwrap())
            .collect();
        format!(
            "[{{\"CFBundleTypeName\":{},\"CFBundleTypeRole\":\"Editor\",\"LSHandlerRank\":\"Alternate\",\"CFBundleTypeExtensions\":[{}]}}]",
            serde_json::to_string(&format!("{} document", spec.name)).unwrap(),
            exts.join(",")
        )
    };
    plutil(
        &plist,
        &["-replace", "CFBundleDocumentTypes", "-json", &doc_types],
    )?;
    if let Some(icns) = &spec.icns {
        let res = tmp.join("Contents/Resources");
        fs::copy(icns, res.join("droplet.icns")).at(icns)?;
        // The asset catalog would win over droplet.icns.
        let _ = fs::remove_file(res.join("Assets.car"));
        let _ = plutil(&plist, &["-remove", "CFBundleIconName"]);
    }
    // Our edits invalidate osacompile's signature; re-sign ad hoc.
    let _ = Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-"])
        .arg(&tmp)
        .output();
    if app.exists() {
        fs::remove_dir_all(app).at(app)?;
    }
    fs::rename(&tmp, app).at(&tmp)?;
    register_with_launch_services(app);
    Ok(())
}

fn sanitize_id(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect()
}

pub(crate) fn register_with_launch_services(app: &Path) {
    let lsregister = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
    if std::env::var_os("CROSSREVERSE_HOME").is_none() {
        let _ = Command::new(lsregister).arg("-f").arg(app).output();
    }
}

/// Reads a launcher's bottle id, to avoid deleting apps we did not make.
pub fn launcher_bottle_id(app: &Path) -> Option<String> {
    let out = Command::new("/usr/bin/plutil")
        .args(["-extract", PLIST_BOTTLE_ID, "raw", "-o", "-"])
        .arg(app.join("Contents/Info.plist"))
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct LauncherRecord {
    app: PathBuf,
    lnk_mtime: u64,
    /// Fingerprint of everything baked into the app.
    fingerprint: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SyncReport {
    pub entries: usize,
    pub created: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
    pub unchanged: usize,
    pub errors: Vec<String>,
}

/// Scans shortcuts and makes `<launchers_dir>/<bottle>/` match: creates or
/// refreshes launchers for visible entries and removes stale ones that this
/// bottle created.
pub fn sync(bottle: &Bottle, launchers_dir: &Path, cli: &Path) -> Result<SyncReport> {
    let entries = scan(bottle);
    save_menus(bottle, &entries)?;
    let bottle_id = bottle.bottle_id().unwrap_or(&bottle.name).to_string();
    let state_path = bottle.desktopdata().join(LAUNCHERS_STATE);
    let mut state: BTreeMap<String, LauncherRecord> = fs::read(&state_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let dir = launchers_dir.join(&bottle.name);
    let icons = bottle.desktopdata().join("icons");
    let mut report = SyncReport {
        entries: entries.len(),
        ..Default::default()
    };
    let mut keep: Vec<String> = Vec::new();
    let mut used_names: Vec<String> = Vec::new();

    for e in entries.iter().filter(|e| !e.hidden) {
        let mut name = sanitize_file_name(&e.name);
        if used_names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
            name = format!(
                "{} ({})",
                name,
                e.folder
                    .last()
                    .cloned()
                    .unwrap_or_else(|| e.id[..6].to_string())
            );
        }
        used_names.push(name.clone());
        let app = dir.join(format!("{name}.app"));
        let fingerprint = format!(
            "{}|{}|{}|{}|{:?}|{:?}",
            app.display(),
            cli.display(),
            bottle.name,
            e.lnk.display(),
            e.extensions,
            std::env::var_os("CROSSREVERSE_HOME")
        );
        keep.push(e.id.clone());
        if let Some(rec) = state.get(&e.id) {
            if rec.fingerprint == fingerprint && rec.lnk_mtime == e.lnk_mtime && rec.app.exists() {
                report.unchanged += 1;
                continue;
            }
            if rec.app != app
                && rec.app.exists()
                && launcher_bottle_id(&rec.app).as_deref() == Some(bottle_id.as_str())
            {
                let _ = fs::remove_dir_all(&rec.app);
                // After a rename the old bottle's folder is left empty.
                if let Some(old) = rec.app.parent() {
                    let _ = fs::remove_dir(old); // only succeeds when empty
                }
            }
        }
        let png = icons.join(format!("{}.png", e.id));
        let icns = icons.join(format!("{}.icns", e.id));
        let have_icon = e
            .icon_source
            .as_deref()
            .map(|src| {
                extract_icon_png(src, &png).unwrap_or(false) && png_to_icns(&png, &icns).is_ok()
            })
            .unwrap_or(false);
        let spec = LauncherSpec {
            name: e.name.clone(),
            bottle: bottle.name.clone(),
            bottle_id: bottle_id.clone(),
            entry_id: e.id.clone(),
            cli: cli.to_path_buf(),
            action: LaunchAction::Start(e.lnk.clone()),
            icns: have_icon.then(|| icns.clone()),
            extensions: e.extensions.clone(),
        };
        match create_launcher_app(&spec, &app) {
            Ok(()) => {
                report.created.push(app.clone());
                state.insert(
                    e.id.clone(),
                    LauncherRecord {
                        app,
                        lnk_mtime: e.lnk_mtime,
                        fingerprint,
                    },
                );
            }
            Err(err) => report.errors.push(format!("{}: {err}", e.name)),
        }
    }
    let stale: Vec<String> = state
        .keys()
        .filter(|k| !keep.contains(k))
        .cloned()
        .collect();
    for id in stale {
        let rec = state.remove(&id).expect("key exists");
        if rec.app.exists() && launcher_bottle_id(&rec.app).as_deref() == Some(bottle_id.as_str()) {
            fs::remove_dir_all(&rec.app).at(&rec.app)?;
            report.removed.push(rec.app);
        }
    }
    let _ = fs::remove_dir(&dir); // only succeeds when empty
    fs::write(
        &state_path,
        serde_json::to_string_pretty(&state).expect("state serializes"),
    )
    .at(&state_path)?;
    Ok(report)
}

/// Removes every launcher this bottle created (used before deleting it).
pub fn remove_all_launchers(bottle: &Bottle) -> Result<Vec<PathBuf>> {
    let state_path = bottle.desktopdata().join(LAUNCHERS_STATE);
    let state: BTreeMap<String, LauncherRecord> = fs::read(&state_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let bottle_id = bottle.bottle_id().unwrap_or(&bottle.name).to_string();
    let mut removed = Vec::new();
    for rec in state.values() {
        if rec.app.exists() && launcher_bottle_id(&rec.app).as_deref() == Some(bottle_id.as_str()) {
            fs::remove_dir_all(&rec.app).at(&rec.app)?;
            if let Some(parent) = rec.app.parent() {
                let _ = fs::remove_dir(parent);
            }
            removed.push(rec.app.clone());
        }
    }
    let _ = fs::remove_file(&state_path);
    Ok(removed)
}

fn sanitize_file_name(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if c == '/' || c == ':' || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let t = cleaned.trim().trim_start_matches('.').to_string();
    if t.is_empty() {
        "Program".into()
    } else {
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lnk::tests::synthetic_lnk;
    use std::os::unix::fs::symlink;

    fn bottle(dir: &Path) -> Bottle {
        fs::create_dir_all(dir.join("drive_c/Program Files/App")).unwrap();
        fs::create_dir_all(dir.join("dosdevices")).unwrap();
        symlink("../drive_c", dir.join("dosdevices/c:")).unwrap();
        fs::write(dir.join("system.reg"), "WINE REGISTRY Version 2\n\n[Software\\\\Classes\\\\.myd] 1\n@=\"mydoc\"\n\n[Software\\\\Classes\\\\mydoc\\\\shell\\\\open\\\\command] 1\n@=\"\\\"C:\\\\Program Files\\\\App\\\\App.exe\\\" \\\"%1\\\"\"\n").unwrap();
        let mut b = Bottle::open("b", dir).unwrap();
        b.set_bottle_value("BottleID", "id-1");
        b.save().unwrap();
        b
    }

    #[test]
    fn maps_windows_paths_case_insensitively() {
        let t = tempfile::tempdir().unwrap();
        let b = bottle(t.path());
        let p = windows_to_unix(&b.path, "c:\\PROGRAM FILES\\app\\New.exe").unwrap();
        assert!(
            p.ends_with("drive_c/Program Files/App/New.exe"),
            "{}",
            p.display()
        );
        let p = windows_to_unix(&b.path, "%ProgramFiles%\\App").unwrap();
        assert!(p.ends_with("Program Files/App"));
        assert!(windows_to_unix(&b.path, "Q:\\x").is_none());
        assert!(windows_to_unix(&b.path, "relative\\x").is_none());
    }

    #[test]
    fn scans_shortcuts_with_associations_and_hides_noise() {
        let t = tempfile::tempdir().unwrap();
        let b = bottle(t.path());
        fs::write(
            b.drive_c().join("Program Files/App/App.exe"),
            crate::pe::tests::synthetic_pe(),
        )
        .unwrap();
        let sm = b
            .drive_c()
            .join("ProgramData/Microsoft/Windows/Start Menu/Programs/App");
        fs::create_dir_all(&sm).unwrap();
        fs::write(
            sm.join("App.lnk"),
            synthetic_lnk("C:\\Program Files\\App\\App.exe", "", ""),
        )
        .unwrap();
        fs::write(
            sm.join("Uninstall App.lnk"),
            synthetic_lnk("C:\\Program Files\\App\\unins000.exe", "", ""),
        )
        .unwrap();
        let desk = b.drive_c().join("users/crossover/Desktop");
        fs::create_dir_all(&desk).unwrap();
        fs::write(
            desk.join("App.lnk"),
            synthetic_lnk("C:\\Program Files\\App\\App.exe", "", ""),
        )
        .unwrap();

        let entries = scan(&b);
        assert_eq!(entries.len(), 3);
        let visible: Vec<_> = entries.iter().filter(|e| !e.hidden).collect();
        assert_eq!(visible.len(), 1, "{entries:#?}");
        let app = visible[0];
        assert_eq!(app.folder, ["App"]);
        assert_eq!(app.extensions, ["myd"]);
        assert!(app.icon_source.as_ref().unwrap().ends_with("App.exe"));
        assert!(!app.lnk.components().any(|c| c.as_os_str() == "Desktop"));
        save_menus(&b, &entries).unwrap();
        assert_eq!(load_menus(&b), entries);
    }

    #[test]
    fn added_programs_show_up_as_shortcuts() {
        let t = tempfile::tempdir().unwrap();
        let b = bottle(t.path());
        // A game copied into drive_c and one elsewhere on the Mac.
        let inside = b.drive_c().join("Games/Big Game/bg/Binaries/Win64");
        fs::create_dir_all(&inside).unwrap();
        let game = inside.join("bg-Win64-Shipping.exe");
        fs::write(&game, crate::pe::tests::synthetic_pe()).unwrap();
        let outside_dir = t.path().join("elsewhere/Sekiro");
        fs::create_dir_all(&outside_dir).unwrap();
        let other = outside_dir.join("sekiro.exe");
        fs::write(&other, crate::pe::tests::synthetic_pe()).unwrap();

        assert_eq!(suggest_program_name(&game), "Big Game");
        assert_eq!(suggest_program_name(&other), "Sekiro");
        assert_eq!(
            suggest_program_name(Path::new("/g/JUMP FORCE/JUMP_FORCE.exe")),
            "JUMP FORCE"
        );

        add_program(&b, &game, "Big Game", "-dx12").unwrap();
        add_program(&b, &other, "Sekiro", "").unwrap();
        assert!(add_program(&b, &other, "  ", "").is_err());
        assert!(add_program(&b, &outside_dir.join("nope.exe"), "x", "").is_err());

        let entries = scan(&b);
        let big = entries.iter().find(|e| e.name == "Big Game").unwrap();
        assert!(!big.hidden);
        assert_eq!(
            big.target.as_deref(),
            Some("C:\\Games\\Big Game\\bg\\Binaries\\Win64\\bg-Win64-Shipping.exe")
        );
        assert_eq!(big.arguments.as_deref(), Some("-dx12"));
        assert_eq!(
            fs::canonicalize(big.target_unix.as_ref().unwrap()).unwrap(),
            fs::canonicalize(&game).unwrap()
        );
        let sek = entries.iter().find(|e| e.name == "Sekiro").unwrap();
        assert!(
            sek.target.as_deref().unwrap().starts_with("Z:\\"),
            "{sek:?}"
        );
    }

    #[test]
    fn launcher_script_quotes_everything() {
        let spec = LauncherSpec {
            name: "It's \"App\"".into(),
            bottle: "My Bottle".into(),
            bottle_id: "id".into(),
            entry_id: "e".into(),
            cli: "/Applications/Cross Reverse.app/Contents/MacOS/crossreverse".into(),
            action: LaunchAction::Start("/b/drive_c/x's.lnk".into()),
            icns: None,
            extensions: vec![],
        };
        let s = launcher_script(&spec);
        assert!(
            s.contains("start --detach --bottle 'My Bottle' '/b/drive_c/x'\\\\''s.lnk'"),
            "{s}"
        );
        assert!(s.contains("on open theFiles"));
    }

    #[test]
    fn reads_standalone_ico() {
        let img = pe::IconImage {
            width: 48,
            height: 48,
            bit_count: 32,
            data: b"\x89PNGxx".to_vec(),
        };
        let small = pe::IconImage {
            width: 16,
            height: 16,
            bit_count: 32,
            data: b"DIB".to_vec(),
        };
        let ico = pe::to_ico(&[small, img.clone()]);
        assert_eq!(ico_best(&ico), Some(img));
    }
}
