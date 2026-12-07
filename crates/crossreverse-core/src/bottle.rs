//! A bottle: a Wine prefix plus its `bottle.conf`.
//!
//! Layout (modelled on CrossOver's bottle directories):
//! ```text
//! <Bottles>/<Name>/
//!   bottle.conf            [Bottle] [EnvironmentVariables] [DllOverrides] [BackendFiles]
//!   system.reg user.reg userdef.reg   (system.reg marks the dir as a bottle)
//!   drive_c/  dosdevices/
//!   desktopdata/xdg/       winemenubuilder output, mirrored by phase 2
//!   .crossreverse.lock
//! ```

use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use crate::config::{expand_vars, ConfigFile};
use crate::error::{Error, IoContext, Result};
use crate::graphics::{BackendPlan, GraphicsBackend, BACKEND_VAR};

pub const BOTTLE_CONF: &str = "bottle.conf";
pub const BOTTLE_MARKER: &str = "system.reg";
pub const SECTION_BOTTLE: &str = "Bottle";
pub const SECTION_ENV: &str = "EnvironmentVariables";
pub const SECTION_DLL: &str = "DllOverrides";
pub const SECTION_BACKEND_FILES: &str = "BackendFiles";
pub const SECTION_RECIPES: &str = "Recipes";
/// `[Bottle]` switches (values on/off).
pub const FLAG_METAL_HUD: &str = "MetalHUD";
pub const FLAG_HIGH_RES: &str = "HighResolution";
pub const FLAG_DLSS: &str = "DLSS";
pub const FLAG_AUTO_GRAPHICS: &str = "AutoGraphics";
/// Recorded state of `HighResolution` in the prefix registry.
pub const FLAG_HIGH_RES_APPLIED: &str = "HighResolutionApplied";
pub const SECTION_ASSOCIATIONS: &str = "Associations";
/// Suffix for Wine's placeholder DLLs moved aside by a backend link.
const ORIG_SUFFIX: &str = ".cr-orig";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WineArch {
    Win64,
    Win32,
}

impl WineArch {
    pub fn as_str(self) -> &'static str {
        match self {
            WineArch::Win64 => "win64",
            WineArch::Win32 => "win32",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Bottle {
    pub name: String,
    pub path: PathBuf,
    pub config: ConfigFile,
}

impl Bottle {
    pub fn open(name: &str, path: &Path) -> Result<Self> {
        let conf = path.join(BOTTLE_CONF);
        let config = ConfigFile::load(&conf).at(&conf)?;
        Ok(Bottle {
            name: name.to_string(),
            path: path.to_path_buf(),
            config,
        })
    }

    pub fn save(&self) -> Result<()> {
        let conf = self.path.join(BOTTLE_CONF);
        self.config.save(&conf).at(&conf)
    }

    /// Re-reads `bottle.conf` (call after taking the bottle lock).
    pub fn reload(&mut self) -> Result<()> {
        let conf = self.path.join(BOTTLE_CONF);
        self.config = ConfigFile::load(&conf).at(&conf)?;
        Ok(())
    }

    fn bottle_key(&self, key: &str) -> Option<&str> {
        self.config
            .get(SECTION_BOTTLE, key)
            .filter(|s| !s.is_empty())
    }

    pub fn arch(&self) -> WineArch {
        match self.bottle_key("WineArch") {
            Some(a) if a.eq_ignore_ascii_case("win32") => WineArch::Win32,
            _ => WineArch::Win64,
        }
    }

    pub fn template(&self) -> Option<&str> {
        self.bottle_key("Template")
    }
    pub fn windows_version(&self) -> Option<&str> {
        self.bottle_key("WindowsVersion")
    }
    pub fn description(&self) -> Option<&str> {
        self.bottle_key("Description")
    }
    pub fn runtime_name(&self) -> Option<&str> {
        self.bottle_key("Runtime")
    }
    pub fn runtime_stamp(&self) -> Option<&str> {
        self.bottle_key("RuntimeStamp")
    }
    pub fn bottle_id(&self) -> Option<&str> {
        self.bottle_key("BottleID")
    }

    pub fn set_bottle_value(&mut self, key: &str, value: &str) {
        self.config.set(SECTION_BOTTLE, key, value);
    }

    /// An on/off `[Bottle]` switch; `None` when unset.
    pub fn flag(&self, key: &str) -> Option<bool> {
        self.bottle_key(key).map(crate::config::parse_bool)
    }

    pub fn set_flag(&mut self, key: &str, value: Option<bool>) {
        match value {
            Some(v) => self.set_bottle_value(key, if v { "on" } else { "off" }),
            None => {
                self.config.remove(SECTION_BOTTLE, key);
            }
        }
    }

    /// Template revision the bottle was made or last upgraded with
    /// (bottles from before revisions existed count as 1).
    pub fn template_revision(&self) -> u32 {
        self.bottle_key("TemplateRevision")
            .and_then(|v| v.parse().ok())
            .unwrap_or(1)
    }

    /// A shared, read-only bottle published for all users.
    pub fn is_managed(&self) -> bool {
        self.flag("Managed").unwrap_or(false)
    }

    /// Whether launchers may claim files with this extension (on unless
    /// `[Associations] ext = off`).
    pub fn association_enabled(&self, ext: &str) -> bool {
        self.config
            .get(SECTION_ASSOCIATIONS, &ext.to_ascii_lowercase())
            .is_none_or(crate::config::parse_bool)
    }

    pub fn set_association(&mut self, ext: &str, enabled: bool) {
        let ext = ext.trim_start_matches('.').to_ascii_lowercase();
        if enabled {
            self.config.remove(SECTION_ASSOCIATIONS, &ext);
        } else {
            self.config.set(SECTION_ASSOCIATIONS, &ext, "off");
        }
    }

    pub fn drive_c(&self) -> PathBuf {
        self.path.join("drive_c")
    }

    pub fn desktopdata(&self) -> PathBuf {
        self.path.join("desktopdata")
    }

    /// The backend the bottle asks for, if any.
    pub fn graphics_backend(&self) -> Result<Option<GraphicsBackend>> {
        match self
            .config
            .get(SECTION_ENV, BACKEND_VAR)
            .filter(|s| !s.is_empty())
        {
            Some(v) => v.parse().map(Some),
            None => Ok(None),
        }
    }

    pub fn set_graphics_backend(&mut self, backend: Option<GraphicsBackend>) {
        match backend {
            Some(b) => self.config.set(SECTION_ENV, BACKEND_VAR, b.as_str()),
            None => {
                self.config.remove(SECTION_ENV, BACKEND_VAR);
            }
        }
    }

    /// Sync primitive: `msync` (Mach semaphores, CrossOver's WINEMSYNC),
    /// `esync` (older runtimes) or `none`.
    pub fn set_sync(&mut self, mode: &str) -> Result<()> {
        let (m, e) = match mode.to_ascii_lowercase().as_str() {
            "msync" => (Some("1"), None),
            "esync" => (None, Some("1")),
            "none" | "off" => (None, None),
            other => {
                return Err(Error::Unsupported(format!(
                    "sync must be msync, esync or none, not '{other}'"
                )))
            }
        };
        for (var, v) in [("WINEMSYNC", m), ("WINEESYNC", e)] {
            match v {
                Some(v) => self.config.set(SECTION_ENV, var, v),
                None => {
                    self.config.remove(SECTION_ENV, var);
                }
            }
        }
        Ok(())
    }

    pub fn sync_mode(&self) -> &'static str {
        if self
            .config
            .get(SECTION_ENV, "WINEMSYNC")
            .is_some_and(crate::config::parse_bool)
        {
            "msync"
        } else if self
            .config
            .get(SECTION_ENV, "WINEESYNC")
            .is_some_and(crate::config::parse_bool)
        {
            "esync"
        } else {
            "none"
        }
    }

    /// Classic-resolution emulation (`[Bottle] EmulateModes`): `Some(true)`
    /// always on, `Some(false)` always off, `None` = automatic (turned on
    /// when an old DirectX 9/8/DirectDraw program is launched).
    pub fn mode_emulation(&self) -> Option<bool> {
        self.bottle_key("EmulateModes")
            .map(crate::config::parse_bool)
    }

    pub fn set_mode_emulation(&mut self, value: Option<bool>) {
        match value {
            Some(on) => self.set_bottle_value("EmulateModes", if on { "on" } else { "off" }),
            None => {
                self.config.remove(SECTION_BOTTLE, "EmulateModes");
            }
        }
    }

    /// What was last written to the prefix's `EmulateModeset` registry value
    /// (`[Bottle] EmulateModesApplied`), so the launcher only runs
    /// `reg add` when it changes.
    pub fn mode_emulation_applied(&self) -> Option<bool> {
        self.bottle_key("EmulateModesApplied")
            .map(crate::config::parse_bool)
    }

    /// Recipes installed in this bottle (`[Recipes] id = unix time`).
    pub fn installed_recipes(&self) -> Vec<String> {
        self.config
            .entries(SECTION_RECIPES)
            .into_iter()
            .map(|(k, _)| k)
            .collect()
    }

    /// `[EnvironmentVariables]` with `${VAR}` expanded against `lookup`.
    pub fn environment(&self, lookup: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
        self.config
            .entries(SECTION_ENV)
            .into_iter()
            .map(|(k, v)| (k, expand_vars(&v, &lookup)))
            .collect()
    }

    pub fn dll_overrides(&self) -> Vec<(String, String)> {
        self.config.entries(SECTION_DLL)
    }

    /// Makes the bottle's backend symlinks match `plan` (or removes them all
    /// when `plan` is `None`). Records what it did in `[BackendFiles]` so a
    /// later switch only touches files crossreverse created; Wine's placeholder
    /// DLLs are moved aside and restored. Returns whether anything changed.
    /// Caller must hold the bottle lock and save the config afterwards.
    pub fn apply_backend_links(&mut self, plan: Option<&BackendPlan>) -> Result<bool> {
        let drive_c = self.drive_c();
        let wanted: Vec<(String, PathBuf)> = plan
            .map(|p| {
                p.links
                    .iter()
                    .map(|l| (l.dest.to_string_lossy().into_owned(), l.source.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let recorded = self.config.entries(SECTION_BACKEND_FILES);
        let mut changed = false;

        // 1. Remove links that are no longer wanted (or point elsewhere now).
        for (dest_rel, src) in &recorded {
            let keep = wanted
                .iter()
                .any(|(d, s)| d == dest_rel && s == Path::new(src));
            if keep {
                continue;
            }
            let dest = drive_c.join(dest_rel);
            if fs::read_link(&dest)
                .map(|t| t == Path::new(src))
                .unwrap_or(false)
            {
                fs::remove_file(&dest).at(&dest)?;
                let orig = with_suffix(&dest, ORIG_SUFFIX);
                if orig.exists() {
                    fs::rename(&orig, &dest).at(&orig)?;
                }
            }
            self.config.remove(SECTION_BACKEND_FILES, dest_rel);
            changed = true;
        }

        // 2. Create missing links.
        for (dest_rel, src) in &wanted {
            let dest = drive_c.join(dest_rel);
            if fs::read_link(&dest).map(|t| &t == src).unwrap_or(false) {
                if self.config.get(SECTION_BACKEND_FILES, dest_rel).is_none() {
                    self.config
                        .set(SECTION_BACKEND_FILES, dest_rel, &src.to_string_lossy());
                    changed = true;
                }
                continue;
            }
            if let Some(dir) = dest.parent() {
                fs::create_dir_all(dir).at(dir)?;
            }
            match fs::symlink_metadata(&dest) {
                Ok(_) => {
                    let orig = with_suffix(&dest, ORIG_SUFFIX);
                    if orig.exists() {
                        // Never delete a file we did not create.
                        return Err(Error::Unsupported(format!(
                            "both {} and {} exist; move one aside and retry",
                            dest.display(),
                            orig.display()
                        )));
                    }
                    fs::rename(&dest, &orig).at(&dest)?;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(Error::Io {
                        path: dest,
                        source: e,
                    })
                }
            }
            symlink(src, &dest).at(&dest)?;
            self.config
                .set(SECTION_BACKEND_FILES, dest_rel, &src.to_string_lossy());
            changed = true;
        }
        Ok(changed)
    }
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::DllLink;

    fn bottle(dir: &Path) -> Bottle {
        fs::create_dir_all(dir.join("drive_c/windows/system32")).unwrap();
        fs::write(dir.join(BOTTLE_MARKER), "WINE REGISTRY Version 2\n").unwrap();
        Bottle::open("b", dir).unwrap()
    }

    fn plan(links: Vec<DllLink>) -> BackendPlan {
        BackendPlan {
            backend: GraphicsBackend::Dxvk,
            overrides: vec![],
            links,
            env: vec![],
        }
    }

    #[test]
    fn reads_bottle_fields_and_env() {
        let t = tempfile::tempdir().unwrap();
        let mut b = bottle(t.path());
        assert_eq!(b.arch(), WineArch::Win64);
        b.set_bottle_value("WineArch", "win32");
        b.config.set(SECTION_ENV, "GAME_DIR", "${HOME}/games");
        b.set_graphics_backend(Some(GraphicsBackend::Dxmt));
        b.save().unwrap();
        let b = Bottle::open("b", t.path()).unwrap();
        assert_eq!(b.arch(), WineArch::Win32);
        assert_eq!(b.graphics_backend().unwrap(), Some(GraphicsBackend::Dxmt));
        let env = b.environment(|n| (n == "HOME").then(|| "/h".into()));
        assert!(env.contains(&("GAME_DIR".into(), "/h/games".into())));
    }

    #[test]
    fn backend_links_replace_placeholders_and_restore_them() {
        let t = tempfile::tempdir().unwrap();
        let mut b = bottle(&t.path().join("b"));
        let sys = b.drive_c().join("windows/system32");
        fs::write(sys.join("d3d11.dll"), b"wine placeholder").unwrap();
        let src_dir = t.path().join("dxvk");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(src_dir.join("d3d11.dll"), b"dxvk").unwrap();
        fs::write(src_dir.join("dxgi.dll"), b"dxvk").unwrap();
        let p = plan(vec![
            DllLink {
                source: src_dir.join("d3d11.dll"),
                dest: "windows/system32/d3d11.dll".into(),
            },
            DllLink {
                source: src_dir.join("dxgi.dll"),
                dest: "windows/system32/dxgi.dll".into(),
            },
        ]);

        assert!(b.apply_backend_links(Some(&p)).unwrap());
        assert_eq!(fs::read(sys.join("d3d11.dll")).unwrap(), b"dxvk");
        assert_eq!(
            fs::read(sys.join("d3d11.dll.cr-orig")).unwrap(),
            b"wine placeholder"
        );
        assert_eq!(b.config.entries(SECTION_BACKEND_FILES).len(), 2);
        // Idempotent.
        assert!(!b.apply_backend_links(Some(&p)).unwrap());

        // Switching away removes our links and restores the placeholder.
        assert!(b.apply_backend_links(None).unwrap());
        assert_eq!(
            fs::read(sys.join("d3d11.dll")).unwrap(),
            b"wine placeholder"
        );
        assert!(!sys.join("dxgi.dll").exists());
        assert!(!sys.join("d3d11.dll.cr-orig").exists());
        assert!(b.config.entries(SECTION_BACKEND_FILES).is_empty());
    }

    #[test]
    fn does_not_delete_files_it_did_not_create() {
        let t = tempfile::tempdir().unwrap();
        let mut b = bottle(&t.path().join("b"));
        let sys = b.drive_c().join("windows/system32");
        // Recorded, but the user replaced it with a real file since.
        b.config.set(
            SECTION_BACKEND_FILES,
            "windows/system32/d3d9.dll",
            "/gone/d3d9.dll",
        );
        fs::write(sys.join("d3d9.dll"), b"user file").unwrap();
        assert!(b.apply_backend_links(None).unwrap());
        assert_eq!(fs::read(sys.join("d3d9.dll")).unwrap(), b"user file");
    }
}
