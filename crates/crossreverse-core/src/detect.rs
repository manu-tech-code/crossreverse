//! Finding installers and installed apps.
//!
//! * Installers in `~/Downloads` (and `~/Desktop`), matched to recipes by
//!   their `download_globs` or installer file name (CrossOver:
//!   `downloaddetector`).
//! * Install discs under `/Volumes` with an `autorun.inf` or `setup.exe`,
//!   matched by `cd_globs` (CrossOver: `cddetector`).
//! * Apps installed in a bottle, from the registry `Uninstall` keys
//!   (CrossOver: `appdetector`), and the post-install check a recipe's
//!   `[verify]` describes (`installedkeypattern` and friends).

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::bottle::{Bottle, WineArch};
use crate::desktop::windows_to_unix;
use crate::recipe::{Catalog, Recipe, VerifySpec};
use crate::registry::Hive;
use crate::settings::Settings;

/// Case-insensitive glob: `*` any run, `?` one character.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Unanchored search with a tiny regex subset (CrossTie `cdglob/pattern`):
/// `.` any character, `x*` zero or more, `\x` literal, everything else
/// literal; case-insensitive.
pub fn pattern_search(pattern: &str, text: &str) -> bool {
    #[derive(Clone, Copy)]
    enum Tok {
        Any,
        Lit(char),
    }
    let mut toks: Vec<(Tok, bool)> = Vec::new();
    let mut it = pattern.chars().peekable();
    while let Some(c) = it.next() {
        let tok = match c {
            '.' => Tok::Any,
            '\\' => Tok::Lit(it.next().unwrap_or('\\')),
            '^' | '$' => continue,
            c => Tok::Lit(c.to_ascii_lowercase()),
        };
        let star = it.peek() == Some(&'*');
        if star {
            it.next();
        }
        toks.push((tok, star));
    }
    let t: Vec<char> = text.to_lowercase().chars().collect();
    fn m(toks: &[(Tok, bool)], t: &[char]) -> bool {
        let Some(&(tok, star)) = toks.first() else {
            return true;
        };
        let ok = |c: char| match tok {
            Tok::Any => c != '\n',
            Tok::Lit(l) => c == l,
        };
        if star {
            let mut i = 0;
            loop {
                if m(&toks[1..], &t[i..]) {
                    return true;
                }
                if i < t.len() && ok(t[i]) {
                    i += 1;
                } else {
                    return false;
                }
            }
        }
        !t.is_empty() && ok(t[0]) && m(&toks[1..], &t[1..])
    }
    (0..=t.len()).any(|start| m(&toks, &t[start..]))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundInstaller {
    pub path: PathBuf,
    pub size: u64,
    pub modified: u64,
    /// Matching recipe id, if any.
    pub recipe: Option<String>,
}

const INSTALLER_EXTS: &[&str] = &["exe", "msi", "zip"];

fn is_pe(path: &Path) -> bool {
    let mut buf = [0u8; 2];
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut buf))
        .map(|_| &buf == b"MZ")
        .unwrap_or(false)
}

fn recipe_file_names(r: &Recipe) -> Vec<String> {
    let mut v = r.download_globs.clone();
    if let Some(i) = &r.installer {
        if let Some(f) = &i.file_name {
            v.push(f.clone());
        } else if let Some(u) = &i.url {
            if let Some(last) = u.rsplit('/').next() {
                let last = last.split('?').next().unwrap_or(last);
                if !last.is_empty() {
                    v.push(last.to_string());
                }
            }
        }
    }
    v
}

/// The recipe whose installer globs match `file_name`. Specific globs
/// (fewer wildcards) win.
pub fn match_installer<'a>(catalog: &'a Catalog, file_name: &str) -> Option<&'a Recipe> {
    let mut best: Option<(&Recipe, usize)> = None;
    for r in catalog.all() {
        for g in recipe_file_names(r) {
            if glob_match(&g, file_name) {
                let score = g.chars().filter(|c| *c != '*' && *c != '?').count();
                if best.is_none_or(|(_, s)| score > s) {
                    best = Some((r, score));
                }
            }
        }
    }
    best.map(|(r, _)| r)
}

/// Folders scanned for downloaded installers: `[Install] DownloadDirs`
/// (colon-separated) or `~/Downloads` and `~/Desktop`.
pub fn download_dirs(settings: &Settings) -> Vec<PathBuf> {
    if let Some(v) = settings
        .file
        .get("Install", "DownloadDirs")
        .filter(|s| !s.is_empty())
    {
        return crate::config::expand_vars(v, |n| std::env::var(n).ok())
            .split(':')
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect();
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    vec![home.join("Downloads"), home.join("Desktop")]
}

/// Windows installers in `dirs` (one level deep) modified within
/// `max_age_days`, newest first.
pub fn scan_downloads(
    dirs: &[PathBuf],
    catalog: &Catalog,
    max_age_days: u64,
) -> Vec<FoundInstaller> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(rd) = fs::read_dir(dir) else { continue };
        for e in rd.filter_map(|e| e.ok()) {
            let path = e.path();
            let Some(ext) = path
                .extension()
                .and_then(|x| x.to_str())
                .map(str::to_ascii_lowercase)
            else {
                continue;
            };
            if !INSTALLER_EXTS.contains(&ext.as_str()) {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            if !meta.is_file() || (ext == "exe" && !is_pe(&path)) {
                continue;
            }
            let modified = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if max_age_days > 0 && now.saturating_sub(modified) > max_age_days * 86_400 {
                continue;
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let recipe = match_installer(catalog, &name).map(|r| r.id.clone());
            // Zips only count when a recipe claims them.
            if ext == "zip" && recipe.is_none() {
                continue;
            }
            out.push(FoundInstaller {
                path,
                size: meta.len(),
                modified,
                recipe,
            });
        }
    }
    out.sort_by_key(|f| std::cmp::Reverse(f.modified));
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disc {
    pub volume: PathBuf,
    pub label: String,
    /// The program `autorun.inf` opens, or a setup.exe at the root.
    pub setup: Option<PathBuf>,
    pub recipe: Option<String>,
}

/// Finds a file in `dir` by case-insensitive name.
fn find_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .find_map(|e| {
            e.file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case(name)
                .then(|| e.path())
        })
}

/// Resolves `a/b/c` under `root` case-insensitively, with globs per part.
fn resolve_glob(root: &Path, rel: &str) -> Vec<PathBuf> {
    let mut cur = vec![root.to_path_buf()];
    for part in rel.split(['/', '\\']).filter(|p| !p.is_empty()) {
        let mut next = Vec::new();
        for d in &cur {
            if let Ok(rd) = fs::read_dir(d) {
                for e in rd.filter_map(|e| e.ok()) {
                    if glob_match(part, &e.file_name().to_string_lossy()) {
                        next.push(e.path());
                    }
                }
            }
        }
        cur = next;
    }
    cur
}

/// `[autorun]` keys from autorun.inf text.
pub fn parse_autorun(text: &str) -> Vec<(String, String)> {
    let mut in_section = false;
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_section = line.eq_ignore_ascii_case("[autorun]");
            continue;
        }
        if in_section {
            if let Some((k, v)) = line.split_once('=') {
                out.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
            }
        }
    }
    out
}

fn disc_matches(root: &Path, glob: &str) -> bool {
    let (g, pat) = match glob.split_once("::") {
        Some((g, p)) => (g, Some(p)),
        None => (glob, None),
    };
    resolve_glob(root, g).iter().any(|f| match pat {
        None => true,
        Some(p) => fs::read(f)
            .map(|b| pattern_search(p, &String::from_utf8_lossy(&b)))
            .unwrap_or(false),
    })
}

/// Inspects one mounted volume.
pub fn inspect_volume(volume: &Path, catalog: &Catalog) -> Option<Disc> {
    let autorun = find_ci(volume, "autorun.inf");
    let keys = autorun
        .as_ref()
        .and_then(|p| fs::read(p).ok())
        .map(|b| parse_autorun(&String::from_utf8_lossy(&b)))
        .unwrap_or_default();
    let get = |k: &str| keys.iter().find(|(kk, _)| kk == k).map(|(_, v)| v.clone());
    let setup = get("open")
        .and_then(|o| {
            let prog = crate::registry::command_program(&o);
            let found = resolve_glob(volume, &prog);
            found.into_iter().next()
        })
        .or_else(|| find_ci(volume, "setup.exe"));
    let recipe = catalog
        .all()
        .iter()
        .find(|r| r.cd_globs.iter().any(|g| disc_matches(volume, g)))
        .map(|r| r.id.clone());
    if autorun.is_none() && setup.is_none() && recipe.is_none() {
        return None;
    }
    Some(Disc {
        volume: volume.to_path_buf(),
        label: get("label").unwrap_or_else(|| {
            volume
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        }),
        setup,
        recipe,
    })
}

/// Windows install discs mounted under `root` (normally `/Volumes`).
pub fn scan_volumes(root: &Path, catalog: &Catalog) -> Vec<Disc> {
    let Ok(rd) = fs::read_dir(root) else {
        return vec![];
    };
    let mut out: Vec<Disc> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        // The boot volume is a symlink to /.
        .filter(|p| {
            fs::read_link(p)
                .map(|t| t != Path::new("/"))
                .unwrap_or(true)
        })
        .filter_map(|p| inspect_volume(&p, catalog))
        .collect();
    out.sort_by(|a, b| a.volume.cmp(&b.volume));
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InstalledApp {
    /// Uninstall key name (lower-case, as Wine's hive stores keys).
    pub key: String,
    pub display_name: String,
    pub version: String,
    pub publisher: String,
    pub install_location: String,
    pub uninstall: String,
    /// "machine" (HKLM) or "user" (HKCU).
    pub scope: &'static str,
}

const UNINSTALL_PREFIXES: &[&str] = &[
    "software\\microsoft\\windows\\currentversion\\uninstall\\",
    "software\\wow6432node\\microsoft\\windows\\currentversion\\uninstall\\",
];

fn apps_in(hive: &Hive, scope: &'static str, out: &mut Vec<InstalledApp>) {
    let mut keys: Vec<&str> = hive.key_names().collect();
    keys.sort();
    for k in keys {
        for prefix in UNINSTALL_PREFIXES {
            let Some(name) = k.strip_prefix(prefix) else {
                continue;
            };
            if name.contains('\\') || out.iter().any(|a| a.key == name) {
                continue;
            }
            let s = |v: &str| hive.get_str(k, v).unwrap_or("").to_string();
            let display_name = s("DisplayName");
            // Entries without a name are hidden by Windows too.
            if display_name.is_empty()
                || hive
                    .get(k, "SystemComponent")
                    .is_some_and(|v| *v == crate::registry::Value::Dword(1))
            {
                continue;
            }
            out.push(InstalledApp {
                key: name.to_string(),
                display_name,
                version: s("DisplayVersion"),
                publisher: s("Publisher"),
                install_location: s("InstallLocation"),
                uninstall: s("UninstallString"),
                scope,
            });
        }
    }
}

/// Apps registered in the bottle's `Uninstall` keys.
pub fn installed_apps(bottle: &Bottle) -> Vec<InstalledApp> {
    let mut out = Vec::new();
    apps_in(
        &Hive::load(&bottle.path.join("system.reg")),
        "machine",
        &mut out,
    );
    apps_in(&Hive::load(&bottle.path.join("user.reg")), "user", &mut out);
    out.sort_by_key(|a| a.display_name.to_lowercase());
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VerifyResult {
    pub ok: bool,
    /// What matched, for the log.
    pub found: Vec<String>,
    /// What was expected but missing.
    pub missing: Vec<String>,
}

/// Checks a recipe's `[verify]` section against the bottle: at least one
/// Uninstall entry must match the key or display-name pattern (when given)
/// and every file must exist.
pub fn verify(bottle: &Bottle, spec: &VerifySpec) -> VerifyResult {
    let mut res = VerifyResult {
        ok: true,
        ..Default::default()
    };
    if spec.key_pattern.is_some() || spec.display_pattern.is_some() {
        let apps = installed_apps(bottle);
        let hit = apps.iter().find(|a| {
            spec.key_pattern
                .as_deref()
                .is_some_and(|p| glob_match(p, &a.key))
                || spec
                    .display_pattern
                    .as_deref()
                    .is_some_and(|p| glob_match(p, &a.display_name))
        });
        match hit {
            Some(a) => res
                .found
                .push(format!("registered as \"{}\"", a.display_name)),
            None => {
                res.ok = false;
                res.missing.push(format!(
                    "no Uninstall entry matching {}",
                    [spec.key_pattern.as_deref(), spec.display_pattern.as_deref()]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" or ")
                ));
            }
        }
    }
    for f in &spec.files {
        let present = match f.rsplit_once('\\') {
            Some((dir, name)) if name.contains(['*', '?']) => windows_to_unix(&bottle.path, dir)
                .map(|d| !resolve_glob(&d, name).is_empty())
                .unwrap_or(false),
            _ => windows_to_unix(&bottle.path, f).is_some_and(|p| p.exists()),
        };
        if present {
            res.found.push(f.clone());
        } else {
            res.ok = false;
            res.missing.push(f.clone());
        }
    }
    for f in &spec.native_dlls {
        if bottle.arch() == WineArch::Win32 && f.to_ascii_lowercase().contains("\\syswow64\\") {
            continue;
        }
        match windows_to_unix(&bottle.path, f).filter(|p| p.is_file()) {
            Some(p) if !is_wine_dll(&p) => res.found.push(f.clone()),
            Some(_) => {
                res.ok = false;
                res.missing.push(format!("{f} (still Wine's own DLL)"));
            }
            None => {
                res.ok = false;
                res.missing.push(f.clone());
            }
        }
    }
    res
}

/// Whether a DLL is one Wine generated: builtins and the placeholders in a
/// new bottle carry a signature right after the DOS header.
fn is_wine_dll(path: &Path) -> bool {
    let mut head = [0u8; 0x60];
    let n = fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    let sig = head.get(0x40..n).unwrap_or_default();
    sig.starts_with(b"Wine builtin DLL") || sig.starts_with(b"Wine placeholder DLL")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_and_patterns() {
        assert!(glob_match("Setup*.EXE", "setup_v2.exe"));
        assert!(glob_match("a?c", "abc"));
        assert!(!glob_match("a?c", "ac"));
        assert!(glob_match("*", ""));
        assert!(!glob_match("x*y", "xay.z"));
        assert!(pattern_search(
            "ProductCode={..17",
            "x\nproductcode={ab17..."
        ));
        assert!(pattern_search("a.*z", "--abcz"));
        assert!(!pattern_search("a.c", "ac"));
        assert!(pattern_search("1\\.0", "v1.0"));
        assert!(!pattern_search("1\\.0", "v1x0"));
    }

    fn catalog() -> Catalog {
        let mut c = Catalog::default();
        c.insert(
            Recipe::parse(
                "id = \"game\"\nname = \"Game\"\ndownload_globs = [\"game_setup*.exe\"]\ncd_globs = [\"autorun.inf::GAMEDISC\"]\n",
                "t",
            )
            .unwrap(),
        );
        c.insert(
            Recipe::parse(
                "id = \"zipapp\"\nname = \"Z\"\n[installer]\nurl = \"https://x/y/zipapp-1.zip?dl=1\"\nkind = \"zip\"\nextract_to = 'C:\\z'\n",
                "t",
            )
            .unwrap(),
        );
        c
    }

    #[test]
    fn scans_downloads() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        fs::write(d.join("game_setup_1.2.exe"), b"MZ\x90\x00").unwrap();
        fs::write(d.join("other.exe"), b"MZ").unwrap();
        fs::write(d.join("fake.exe"), b"not pe").unwrap();
        fs::write(d.join("zipapp-1.zip"), b"PK").unwrap();
        fs::write(d.join("random.zip"), b"PK").unwrap();
        fs::write(d.join("notes.txt"), b"").unwrap();
        let found = scan_downloads(&[d.to_path_buf()], &catalog(), 30);
        let names: Vec<_> = found
            .iter()
            .map(|f| {
                (
                    f.path.file_name().unwrap().to_string_lossy().into_owned(),
                    f.recipe.clone(),
                )
            })
            .collect();
        assert_eq!(found.len(), 3, "{names:?}");
        assert!(names.contains(&("game_setup_1.2.exe".into(), Some("game".into()))));
        assert!(names.contains(&("zipapp-1.zip".into(), Some("zipapp".into()))));
        assert!(names.contains(&("other.exe".into(), None)));
    }

    #[test]
    fn inspects_discs() {
        let t = tempfile::tempdir().unwrap();
        let vol = t.path().join("GAME_CD");
        fs::create_dir_all(vol.join("Install")).unwrap();
        fs::write(
            vol.join("AUTORUN.INF"),
            "[AutoRun]\nopen=Install\\Setup.exe /x\nlabel=My Game\n; GAMEDISC\n",
        )
        .unwrap();
        fs::write(vol.join("Install/SETUP.EXE"), b"MZ").unwrap();
        fs::create_dir_all(t.path().join("Empty")).unwrap();
        let discs = scan_volumes(t.path(), &catalog());
        assert_eq!(discs.len(), 1);
        assert_eq!(discs[0].label, "My Game");
        assert_eq!(discs[0].recipe.as_deref(), Some("game"));
        assert!(discs[0]
            .setup
            .as_ref()
            .unwrap()
            .ends_with("Install/SETUP.EXE"));
    }

    #[test]
    fn installed_apps_and_verification() {
        let t = tempfile::tempdir().unwrap();
        let b = t.path();
        fs::create_dir_all(b.join("drive_c/Program Files/Great")).unwrap();
        fs::write(b.join("drive_c/Program Files/Great/game.exe"), b"MZ").unwrap();
        fs::create_dir_all(b.join("dosdevices")).unwrap();
        std::os::unix::fs::symlink("../drive_c", b.join("dosdevices/c:")).unwrap();
        fs::write(
            b.join("system.reg"),
            "WINE REGISTRY Version 2\n\n[Software\\\\Microsoft\\\\Windows\\\\CurrentVersion\\\\Uninstall\\\\GreatGame_is1] 1\n\"DisplayName\"=\"Great Game\"\n\"DisplayVersion\"=\"1.0\"\n\n[Software\\\\Microsoft\\\\Windows\\\\CurrentVersion\\\\Uninstall\\\\Hidden] 1\n\"DisplayName\"=\"Hidden\"\n\"SystemComponent\"=dword:00000001\n",
        )
        .unwrap();
        fs::write(b.join("user.reg"), "WINE REGISTRY Version 2\n").unwrap();
        let bottle = Bottle::open("b", b).unwrap();
        let apps = installed_apps(&bottle);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].key, "greatgame_is1");
        assert_eq!(apps[0].version, "1.0");
        let ok = verify(
            &bottle,
            &VerifySpec {
                key_pattern: Some("GreatGame_is1".into()),
                display_pattern: None,
                files: vec!["%ProgramFiles%\\Great\\g*.exe".into()],
                native_dlls: vec![],
            },
        );
        assert!(ok.ok, "{ok:?}");
        let bad = verify(
            &bottle,
            &VerifySpec {
                key_pattern: None,
                display_pattern: Some("Other*".into()),
                files: vec!["C:\\missing.exe".into()],
                native_dlls: vec![],
            },
        );
        assert!(!bad.ok);
        assert_eq!(bad.missing.len(), 2);
    }
}
