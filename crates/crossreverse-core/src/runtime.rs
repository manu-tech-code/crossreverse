//! Wine runtimes and add-on components.
//!
//! CrossOver ships exactly one patched Wine under `SharedSupport/CrossOver`.
//! crossreverse instead treats Wine as a pluggable *runtime*: any directory
//! with `bin/wine` (new WoW64 / classic) or `bin/wine64` (legacy 64-bit build,
//! e.g. Apple's Game Porting Toolkit) plus `bin/wineserver` and `lib/wine`.
//! Graphics add-ons that are not part of a runtime (DXVK, DXMT) are
//! registered as *components*.
//!
//! Registry file: `<user_dir>/runtimes.conf`
//! ```text
//! [runtime:gptk]
//! "Path" = "/Applications/Game Porting Toolkit.app/Contents/Resources/wine"
//! [component:dxvk]
//! "Path" = "/Users/me/Downloads/dxvk-macOS-1.10.3"
//! ```

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::config::ConfigFile;
use crate::error::{Error, IoContext, Result};
use crate::settings::RUNTIMES_FILE;

/// How the runtime runs 32-bit Windows code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeLayout {
    /// `bin/wine` with `x86_64-unix` and `i386-windows` but no `i386-unix`:
    /// upstream "new WoW64" (the layout CrossOver 26 uses).
    Wow64,
    /// `bin/wine` with a separate `i386-unix` side (classic multilib).
    Classic,
    /// Only `bin/wine64` (e.g. GPTK / older macOS builds). 32-bit apps may
    /// still run via a 32-on-64 thunk, but only win64 prefixes are supported.
    Legacy64,
}

impl RuntimeLayout {
    pub fn as_str(self) -> &'static str {
        match self {
            RuntimeLayout::Wow64 => "wow64",
            RuntimeLayout::Classic => "classic",
            RuntimeLayout::Legacy64 => "legacy64",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WineRuntime {
    pub name: String,
    pub root: PathBuf,
    /// The loader to invoke (`bin/wine` or `bin/wine64`).
    pub wine: PathBuf,
    pub wineserver: PathBuf,
    pub layout: RuntimeLayout,
    /// Apple D3DMetal is wired in as the builtin d3d11/d3d12/dxgi.
    pub has_d3dmetal: bool,
    /// Wine's own wined3d-backed d3d11 is the builtin.
    pub has_wined3d: bool,
    /// `winevulkan` unix side is present (needed by DXVK via MoltenVK).
    pub has_vulkan: bool,
    /// DXMT's `winemetal` unix side is installed into this runtime.
    pub has_winemetal: bool,
    /// Discovered automatically rather than registered by the user.
    pub discovered: bool,
}

impl WineRuntime {
    /// Inspects `path` (a runtime root or an app bundle containing one).
    pub fn detect(name: &str, path: &Path) -> Result<Self> {
        let invalid = |reason: &str| Error::InvalidRuntime {
            path: path.to_path_buf(),
            reason: reason.to_string(),
        };
        if path.components().any(|c| c.as_os_str() == "CrossOver.app") {
            // CrossOver's Wine is driven by its own licensed launcher; we do
            // not run bottles on CodeWeavers' binaries.
            return Err(invalid(
                "CrossOver's bundled Wine is not supported as a runtime",
            ));
        }
        let root = runtime_root_candidates(path)
            .into_iter()
            .find(|p| p.join("bin/wineserver").is_file())
            .ok_or_else(|| invalid("no bin/wineserver found"))?;
        let wine = ["bin/wine", "bin/wine64"]
            .iter()
            .map(|b| root.join(b))
            .find(|p| p.is_file())
            .ok_or_else(|| invalid("no bin/wine or bin/wine64 found"))?;
        let lib = root.join("lib/wine");
        if !lib.is_dir() {
            return Err(invalid("no lib/wine directory"));
        }
        let uses_wine64 = wine.file_name().is_some_and(|n| n == "wine64");
        let layout = if uses_wine64 && !root.join("bin/wine").exists() {
            RuntimeLayout::Legacy64
        } else if lib.join("i386-unix").is_dir() {
            RuntimeLayout::Classic
        } else {
            RuntimeLayout::Wow64
        };
        let unix = lib.join("x86_64-unix");
        let unix_arm = lib.join("aarch64-unix");
        let unix_has = |f: &str| unix.join(f).exists() || unix_arm.join(f).exists();
        let has_d3dmetal = root.join("lib/external/D3DMetal.framework").is_dir()
            || unix.join("d3d11.so").exists()
            || unix.join("d3d12.so").exists();
        let has_wined3d = !has_d3dmetal && unix_has("wined3d.so")
            || !has_d3dmetal && lib.join("x86_64-windows/wined3d.dll").is_file();
        Ok(WineRuntime {
            name: name.to_string(),
            wineserver: root.join("bin/wineserver"),
            wine,
            layout,
            has_d3dmetal,
            has_wined3d,
            has_vulkan: unix_has("winevulkan.so"),
            has_winemetal: unix_has("winemetal.so"),
            discovered: false,
            root,
        })
    }

    pub fn bin_dir(&self) -> PathBuf {
        self.root.join("bin")
    }

    pub fn supports_win32_prefix(&self) -> bool {
        self.layout != RuntimeLayout::Legacy64
    }

    /// Changes whenever the runtime is replaced or updated; stored in each
    /// bottle so the launcher knows to run `wineboot -u` (CrossOver does the
    /// same with `[Bottle] Timestamp` vs the product `BuildTimestamp`).
    pub fn stamp(&self) -> String {
        let mtime = fs::metadata(&self.wineserver)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!("{}@{}", self.root.display(), mtime)
    }

    /// `wine --version`, if it can be run.
    pub fn version(&self) -> Option<String> {
        let out = std::process::Command::new(&self.wine)
            .arg("--version")
            .output()
            .ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!s.is_empty()).then_some(s)
    }
}

fn runtime_root_candidates(path: &Path) -> Vec<PathBuf> {
    vec![
        path.to_path_buf(),
        path.join("Contents/Resources/wine"),
        path.join("Contents/SharedSupport/wine"),
        path.join("wine"),
    ]
}

/// Well-known install locations checked when nothing is registered.
pub fn well_known_runtimes() -> Vec<(&'static str, PathBuf)> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let mut out = Vec::new();
    for (name, app) in [
        ("gptk", "Game Porting Toolkit.app"),
        ("wine-stable", "Wine Stable.app"),
        ("wine-devel", "Wine Devel.app"),
        ("wine-staging", "Wine Staging.app"),
    ] {
        out.push((name, PathBuf::from("/Applications").join(app)));
        out.push((name, home.join("Applications").join(app)));
    }
    out
}

/// A graphics add-on directory (DXVK or DXMT release layout).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Component {
    pub name: String,
    pub root: PathBuf,
}

impl Component {
    /// Directory with 64-bit PE DLLs (`x86_64-windows` or DXVK's `x64`).
    pub fn dir64(&self) -> Option<PathBuf> {
        ["x86_64-windows", "x64"]
            .iter()
            .map(|d| self.root.join(d))
            .find(|p| p.is_dir())
    }

    /// Directory with 32-bit PE DLLs (`i386-windows` or DXVK's `x32`).
    pub fn dir32(&self) -> Option<PathBuf> {
        ["i386-windows", "x32"]
            .iter()
            .map(|d| self.root.join(d))
            .find(|p| p.is_dir())
    }
}

/// Registered + discovered runtimes and components.
#[derive(Debug, Clone)]
pub struct RuntimeRegistry {
    path: PathBuf,
    file: ConfigFile,
    discover: bool,
}

impl RuntimeRegistry {
    pub fn load(user_dir: &Path) -> Result<Self> {
        let path = user_dir.join(RUNTIMES_FILE);
        let file = ConfigFile::load(&path).at(&path)?;
        // Tests and portable setups can turn off probing of /Applications.
        let discover = std::env::var_os("CROSSREVERSE_NO_DISCOVERY").is_none();
        Ok(RuntimeRegistry {
            path,
            file,
            discover,
        })
    }

    pub fn save(&self) -> Result<()> {
        self.file.save(&self.path).at(&self.path)
    }

    pub fn set_discovery(&mut self, on: bool) {
        self.discover = on;
    }

    /// Registered runtimes first (in file order), then discovered ones whose
    /// names are not taken. Broken registrations are reported, not hidden.
    pub fn list(&self) -> Vec<std::result::Result<WineRuntime, (String, Error)>> {
        let mut out = Vec::new();
        let mut names = Vec::new();
        for sec in self.file.section_names() {
            if let Some(name) = sec.strip_prefix("runtime:") {
                names.push(name.to_string());
                let path = PathBuf::from(self.file.get_or(&sec, "Path", ""));
                out.push(WineRuntime::detect(name, &path).map_err(|e| (name.to_string(), e)));
            }
        }
        if self.discover {
            for (name, path) in well_known_runtimes() {
                if names.iter().any(|n| n == name) {
                    continue;
                }
                if let Ok(mut rt) = WineRuntime::detect(name, &path) {
                    rt.discovered = true;
                    names.push(name.to_string());
                    out.push(Ok(rt));
                }
            }
        }
        out
    }

    pub fn get(&self, name: &str) -> Result<WineRuntime> {
        for entry in self.list() {
            match entry {
                Ok(rt) if rt.name == name => return Ok(rt),
                Err((n, e)) if n == name => return Err(e),
                _ => {}
            }
        }
        Err(Error::RuntimeNotFound(name.to_string()))
    }

    /// The named runtime, else the configured default, else the first usable.
    pub fn resolve(&self, name: Option<&str>, default: Option<&str>) -> Result<WineRuntime> {
        if let Some(n) = name.or(default) {
            return self.get(n);
        }
        self.list()
            .into_iter()
            .find_map(|r| r.ok())
            .ok_or(Error::NoRuntime)
    }

    pub fn add(&mut self, name: &str, path: &Path) -> Result<WineRuntime> {
        validate_simple_name(name)?;
        let rt = WineRuntime::detect(name, path)?;
        self.file.set(
            &format!("runtime:{name}"),
            "Path",
            &rt.root.to_string_lossy(),
        );
        Ok(rt)
    }

    pub fn remove(&mut self, name: &str) -> bool {
        self.file.remove_section(&format!("runtime:{name}"))
    }

    pub fn component(&self, name: &str) -> Result<Component> {
        let path = self
            .file
            .get(&format!("component:{name}"), "Path")
            .ok_or_else(|| Error::ComponentNotFound(name.to_string()))?;
        Ok(Component {
            name: name.to_string(),
            root: PathBuf::from(path),
        })
    }

    pub fn components(&self) -> Vec<Component> {
        self.file
            .section_names()
            .iter()
            .filter_map(|s| s.strip_prefix("component:").map(|n| n.to_string()))
            .filter_map(|n| self.component(&n).ok())
            .collect()
    }

    pub fn add_component(&mut self, name: &str, path: &Path) -> Result<Component> {
        validate_simple_name(name)?;
        let c = Component {
            name: name.to_string(),
            root: path.to_path_buf(),
        };
        if c.dir64().is_none() && c.dir32().is_none() {
            return Err(Error::Unsupported(format!(
                "'{}' has no x86_64-windows/x64 or i386-windows/x32 directory",
                path.display()
            )));
        }
        self.file.set(
            &format!("component:{name}"),
            "Path",
            &path.to_string_lossy(),
        );
        Ok(c)
    }

    pub fn remove_component(&mut self, name: &str) -> bool {
        self.file.remove_section(&format!("component:{name}"))
    }
}

fn validate_simple_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if ok {
        Ok(())
    } else {
        Err(Error::Unsupported(format!(
            "'{name}' is not a valid name (use letters, digits, '-', '_', '.')"
        )))
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    /// Builds a fake runtime tree. `bins` are created as executable scripts.
    pub fn fake_runtime(root: &Path, bins: &[&str], unix_libs: &[&str], dirs: &[&str]) {
        fs::create_dir_all(root.join("bin")).unwrap();
        for b in bins {
            let p = root.join("bin").join(b);
            fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::create_dir_all(root.join("lib/wine/x86_64-unix")).unwrap();
        for l in unix_libs {
            fs::write(root.join("lib/wine/x86_64-unix").join(l), b"").unwrap();
        }
        for d in dirs {
            fs::create_dir_all(root.join(d)).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::fake_runtime;
    use super::*;

    #[test]
    fn detects_new_wow64_layout() {
        let t = tempfile::tempdir().unwrap();
        fake_runtime(
            t.path(),
            &["wine", "wineserver"],
            &["ntdll.so", "winevulkan.so"],
            &["lib/wine/i386-windows"],
        );
        let rt = WineRuntime::detect("w", t.path()).unwrap();
        assert_eq!(rt.layout, RuntimeLayout::Wow64);
        assert!(rt.has_vulkan && !rt.has_d3dmetal && !rt.has_winemetal);
        assert!(rt.supports_win32_prefix());
        assert!(rt.wine.ends_with("bin/wine"));
    }

    #[test]
    fn detects_gptk_style_legacy64_with_d3dmetal_inside_app_bundle() {
        let t = tempfile::tempdir().unwrap();
        let root = t
            .path()
            .join("Game Porting Toolkit.app/Contents/Resources/wine");
        fake_runtime(
            &root,
            &["wine64", "wine64-preloader", "wineserver"],
            &["ntdll.so", "d3d11.so"],
            &["lib/external/D3DMetal.framework"],
        );
        let rt = WineRuntime::detect("gptk", &t.path().join("Game Porting Toolkit.app")).unwrap();
        assert_eq!(rt.root, root);
        assert_eq!(rt.layout, RuntimeLayout::Legacy64);
        assert!(rt.has_d3dmetal && !rt.has_wined3d);
        assert!(!rt.supports_win32_prefix());
    }

    #[test]
    fn detects_classic_multilib() {
        let t = tempfile::tempdir().unwrap();
        fake_runtime(
            t.path(),
            &["wine", "wine64", "wineserver"],
            &["wined3d.so"],
            &["lib/wine/i386-unix"],
        );
        let rt = WineRuntime::detect("c", t.path()).unwrap();
        assert_eq!(rt.layout, RuntimeLayout::Classic);
        assert!(rt.has_wined3d);
    }

    #[test]
    fn rejects_non_runtimes_and_crossover() {
        let t = tempfile::tempdir().unwrap();
        assert!(WineRuntime::detect("x", t.path()).is_err());
        let co = t
            .path()
            .join("CrossOver.app/Contents/SharedSupport/CrossOver");
        fake_runtime(&co, &["wine", "wineserver"], &[], &[]);
        let err = WineRuntime::detect("co", &co).unwrap_err().to_string();
        assert!(err.contains("CrossOver"), "{err}");
    }

    #[test]
    fn registry_add_get_remove_and_components() {
        let t = tempfile::tempdir().unwrap();
        let rt_dir = t.path().join("rt");
        fake_runtime(&rt_dir, &["wine", "wineserver"], &[], &[]);
        let mut reg = RuntimeRegistry::load(t.path()).unwrap();
        reg.set_discovery(false);
        assert!(matches!(reg.resolve(None, None), Err(Error::NoRuntime)));
        reg.add("mine", &rt_dir).unwrap();
        reg.save().unwrap();
        let mut reg = RuntimeRegistry::load(t.path()).unwrap();
        reg.set_discovery(false);
        assert_eq!(reg.resolve(None, None).unwrap().name, "mine");
        assert!(matches!(reg.get("nope"), Err(Error::RuntimeNotFound(_))));
        assert!(reg.add("bad name", &rt_dir).is_err());

        let dxvk = t.path().join("dxvk");
        fs::create_dir_all(dxvk.join("x64")).unwrap();
        reg.add_component("dxvk", &dxvk).unwrap();
        assert_eq!(
            reg.component("dxvk").unwrap().dir64(),
            Some(dxvk.join("x64"))
        );
        assert!(reg
            .add_component("empty", t.path().join("nothing").as_path())
            .is_err());
        assert!(reg.remove("mine"));
        assert!(matches!(reg.get("mine"), Err(Error::RuntimeNotFound(_))));
    }
}
