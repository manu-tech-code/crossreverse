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

/// CPU architecture of the Wine host process (the Mach-O `wineserver`), as
/// opposed to the Windows code it runs. An `X86_64` host runs under Rosetta
/// on Apple silicon; an `Arm64` host runs natively, which is faster for
/// Wine's own work (SEH, syscalls, thread management).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostArch {
    X86_64,
    Arm64,
    /// Fat binary with both slices: macOS picks arm64 on Apple silicon.
    Universal,
    /// Not a Mach-O file we could read; treated like x86_64.
    Unknown,
}

impl HostArch {
    pub fn as_str(self) -> &'static str {
        match self {
            HostArch::X86_64 => "x86_64",
            HostArch::Arm64 => "arm64",
            HostArch::Universal => "universal",
            HostArch::Unknown => "unknown-arch",
        }
    }

    /// Whether the host process is x86_64 code (so Rosetta runs it on Apple silicon).
    pub fn needs_rosetta(self) -> bool {
        matches!(self, HostArch::X86_64 | HostArch::Unknown)
    }

    /// Reads the Mach-O (thin or fat) header of `path`.
    pub fn of_binary(path: &Path) -> HostArch {
        use std::io::Read;
        let mut buf = [0u8; 512];
        let Ok(n) = fs::File::open(path).and_then(|mut f| f.read(&mut buf)) else {
            return HostArch::Unknown;
        };
        Self::from_header(&buf[..n])
    }

    fn from_header(h: &[u8]) -> HostArch {
        const CPU_X86: u32 = 7;
        const CPU_ARM: u32 = 12;
        let be = |o: usize| {
            h.get(o..o + 4)
                .map(|b| u32::from_be_bytes(b.try_into().unwrap()))
        };
        let le = |o: usize| {
            h.get(o..o + 4)
                .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        };
        let from_cpu = |t: u32| match t & 0xff {
            CPU_X86 => Some(HostArch::X86_64),
            CPU_ARM => Some(HostArch::Arm64),
            _ => None,
        };
        match be(0) {
            // Thin 64-bit / 32-bit Mach-O, little-endian on disk.
            Some(0xcffa_edfe) | Some(0xcefa_edfe) => {
                le(4).and_then(from_cpu).unwrap_or(HostArch::Unknown)
            }
            // Fat (0xcafebabe, 20-byte entries) and fat64 (0xcafebabf, 32-byte).
            Some(magic @ (0xcafe_babe | 0xcafe_babf)) => {
                let stride = if magic == 0xcafe_babe { 20 } else { 32 };
                let count = be(4).unwrap_or(0).min(8) as usize;
                let archs: Vec<HostArch> = (0..count)
                    .filter_map(|i| be(8 + i * stride).and_then(from_cpu))
                    .collect();
                let x86 = archs.contains(&HostArch::X86_64);
                let arm = archs.contains(&HostArch::Arm64);
                match (x86, arm) {
                    (true, true) => HostArch::Universal,
                    (true, false) => HostArch::X86_64,
                    (false, true) => HostArch::Arm64,
                    _ => HostArch::Unknown,
                }
            }
            _ => HostArch::Unknown,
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
    /// Architecture of the Wine host process (not of the Windows code).
    pub host_arch: HostArch,
    /// Apple D3DMetal is wired in as the builtin d3d11/d3d12/dxgi.
    pub has_d3dmetal: bool,
    /// Wine's own wined3d-backed d3d11 is the builtin.
    pub has_wined3d: bool,
    /// Wine can use Vulkan (needed by DXVK via MoltenVK).
    pub has_vulkan: bool,
    /// DXMT's `winemetal` unix side is installed into this runtime.
    pub has_winemetal: bool,
    /// Discovered automatically rather than registered by the user.
    pub discovered: bool,
}

/// `winevulkan.so` ships even in a Wine configured without Vulkan (Apple's
/// Game Porting Toolkit is one). Such a build carries the error it prints
/// when a program asks for Vulkan, in its Mac driver or `win32u`.
fn built_without_vulkan(unix_dirs: &[&Path]) -> bool {
    const MESSAGE: &[u8] = b"Wine was built without Vulkan support";
    unix_dirs.iter().any(|dir| {
        ["winemac.drv.so", "winemac.so", "win32u.so"]
            .iter()
            .any(|f| {
                std::fs::read(dir.join(f))
                    .is_ok_and(|data| data.windows(MESSAGE.len()).any(|w| w == MESSAGE))
            })
    })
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
        let wineserver = root.join("bin/wineserver");
        let host_arch = match HostArch::of_binary(&wineserver) {
            HostArch::Unknown => HostArch::of_binary(&wine),
            a => a,
        };
        Ok(WineRuntime {
            name: name.to_string(),
            wineserver,
            wine,
            layout,
            host_arch,
            has_d3dmetal,
            has_wined3d,
            has_vulkan: unix_has("winevulkan.so") && !built_without_vulkan(&[&unix, &unix_arm]),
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

    /// Whether this Wine can fake classic display modes (640x480, 800x600,
    /// 1024x768) instead of switching the real display: the `EmulateModeset`
    /// option that win32u reads from `HKCU\Software\Wine\X11 Driver`
    /// (Wine 10 and later). Old 4:3 games quit with "unsupported resolution"
    /// on Mac screens without it. Detected by looking for the option name in
    /// win32u's unix library, so Wine is never run.
    pub fn supports_mode_emulation(&self) -> bool {
        let lib = self.root.join("lib/wine");
        let lib = &lib;
        ["x86_64-unix", "aarch64-unix", "i386-unix", "."]
            .iter()
            .flat_map(|d| {
                ["win32u.so", "win32u.dll.so"]
                    .iter()
                    .map(move |f| lib.join(d).join(f))
            })
            .filter(|p| p.is_file())
            .any(|p| {
                fs::read(&p).is_ok_and(|data| {
                    data.windows(MODE_EMULATION_OPTION.len())
                        .any(|w| w == MODE_EMULATION_OPTION)
                })
            })
    }

    /// Name of the Unix-side library directory for this host (`aarch64-unix`
    /// for an arm64 Wine, else `x86_64-unix`).
    pub fn unix_dir_name(&self) -> &'static str {
        let arm = self.root.join("lib/wine/aarch64-unix").is_dir();
        if arm && !self.host_arch.needs_rosetta() {
            "aarch64-unix"
        } else {
            "x86_64-unix"
        }
    }

    /// File name of an x86 emulator module (FEX, Box64, xtajit) shipped in
    /// `lib/wine`. An arm64 Wine host needs one to run x86 Windows programs.
    pub fn x86_emulator(&self) -> Option<String> {
        let lib = self.root.join("lib/wine");
        fs::read_dir(&lib)
            .ok()?
            .flatten()
            .filter(|d| d.path().is_dir())
            .flat_map(|d| fs::read_dir(d.path()).into_iter().flatten().flatten())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .find(|n| {
                let l = n.to_ascii_lowercase();
                ["fex", "box64", "xtajit"].iter().any(|k| l.contains(k))
            })
    }

    /// Loader app bundles (`lib/wine/aarch64-unix/wine.app`, or `bin/*.app`)
    /// that arm64 Wine re-executes through; the entitlement is signed onto these.
    fn loader_apps(&self) -> Vec<PathBuf> {
        let dirs = [self.bin_dir(), self.root.join("lib/wine/aarch64-unix")];
        dirs.iter()
            .flat_map(|d| fs::read_dir(d).into_iter().flatten().flatten())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "app"))
            .collect()
    }

    /// Whether the loader app carries a provisioning profile. Without one,
    /// macOS kills a loader signed with the cross-architecture entitlement.
    pub fn has_provisioning_profile(&self) -> bool {
        self.loader_apps()
            .iter()
            .any(|a| a.join("Contents/embedded.provisionprofile").is_file())
    }

    /// Whether the loader is signed with Apple's `cross-architecture-support`
    /// entitlement, which arm64 Wine needs to run Windows ARM64 code on macOS
    /// (x18 and 4K-page mode). Read with `codesign`; Wine is never run.
    pub fn has_cross_arch_entitlement(&self) -> bool {
        let mut targets = vec![self.wine.clone(), self.wineserver.clone()];
        targets.extend(self.loader_apps());
        targets.iter().any(|t| {
            std::process::Command::new("/usr/bin/codesign")
                .args(["-d", "--entitlements", "-"])
                .arg(t)
                .output()
                .is_ok_and(|o| {
                    let both = [o.stdout, o.stderr].concat();
                    String::from_utf8_lossy(&both).contains("cross-architecture-support")
                })
        })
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

/// Registry value Wine 10+ reads to emulate display mode changes.
pub const MODE_EMULATION_OPTION: &[u8] = b"EmulateModeset";

fn runtime_root_candidates(path: &Path) -> Vec<PathBuf> {
    vec![
        path.to_path_buf(),
        path.join("Contents/Resources/wine"),
        path.join("Contents/SharedSupport/wine"),
        path.join("wine"),
    ]
}

/// Well-known install locations checked when nothing is registered:
/// Gcenx's app bundles in `/Applications` or `~/Applications`, plus Wine
/// builds that GamePort downloaded into
/// `~/Library/Application Support/GamePort/runtimes/<name>/<Wine *.app>`
/// (named after their folder, e.g. `wine-devel-11.23`).
pub fn well_known_runtimes() -> Vec<(String, PathBuf)> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    // A Wine shipped inside CrossReverse.app comes first, so the app works
    // with nothing else installed.
    let mut out = bundled_runtimes_dir()
        .map(|d| gameport_runtimes(&d))
        .unwrap_or_default();
    for (name, app) in [
        ("gptk", "Game Porting Toolkit.app"),
        ("wine-stable", "Wine Stable.app"),
        ("wine-devel", "Wine Devel.app"),
        ("wine-staging", "Wine Staging.app"),
    ] {
        out.push((name.to_string(), PathBuf::from("/Applications").join(app)));
        out.push((name.to_string(), home.join("Applications").join(app)));
    }
    out.extend(gameport_runtimes(
        &home.join("Library/Application Support/GamePort/runtimes"),
    ));
    out
}

/// `CrossReverse.app/Contents/Resources/<sub>`, when this binary runs from
/// inside an app bundle. `env_override` names a variable that replaces it (tests).
fn bundled_dir(sub: &str, env_override: &str) -> Option<PathBuf> {
    if let Some(d) = std::env::var_os(env_override) {
        return Some(PathBuf::from(d));
    }
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let dir = exe.parent()?.parent()?.join("Resources").join(sub);
    dir.is_dir().then_some(dir)
}

fn bundled_runtimes_dir() -> Option<PathBuf> {
    bundled_dir("runtimes", "CROSSREVERSE_BUNDLED_RUNTIMES")
}

/// DXVK/DXMT/MoltenVK folders shipped inside the app: `<dir>/<name>/`.
fn bundled_components_dir() -> Option<PathBuf> {
    bundled_dir("components", "CROSSREVERSE_BUNDLED_COMPONENTS")
}

/// `<dir>/<name>/<something>.app` entries, newest-looking names first so
/// `wine-devel-11.23` is preferred over `wine-devel-10.0`.
fn gameport_runtimes(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if validate_simple_name(&name).is_err() {
                return None;
            }
            let app = fs::read_dir(e.path())
                .ok()?
                .flatten()
                .map(|a| a.path())
                .find(|a| a.extension().is_some_and(|x| x == "app"))
                .unwrap_or_else(|| e.path());
            Some((name, app))
        })
        .collect();
    found.sort_by(|a, b| {
        version_key(&b.0)
            .cmp(&version_key(&a.0))
            .then(a.0.cmp(&b.0))
    });
    found
}

/// Numbers in a name, for ordering `wine-devel-11.23` above `wine-devel-9.0`.
fn version_key(name: &str) -> Vec<u64> {
    name.split(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse().ok())
        .collect()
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

    pub fn manifest_path(&self) -> PathBuf {
        self.root.join(COMPONENT_MANIFEST)
    }

    /// Every DLL and dylib in the component, relative to its root.
    fn payload(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut dirs = vec![self.root.clone()];
        while let Some(d) = dirs.pop() {
            let Ok(rd) = fs::read_dir(&d) else { continue };
            for e in rd.filter_map(|e| e.ok()) {
                let p = e.path();
                if p.is_dir() && !p.is_symlink() {
                    dirs.push(p);
                } else if e.file_name() != COMPONENT_MANIFEST
                    && p.extension().and_then(|x| x.to_str()).is_some_and(|x| {
                        matches!(x.to_ascii_lowercase().as_str(), "dll" | "dylib" | "json")
                    })
                {
                    if let Ok(rel) = p.strip_prefix(&self.root) {
                        out.push(rel.to_path_buf());
                    }
                }
            }
        }
        out.sort();
        out
    }

    /// Records the SHA-256 of every DLL (CrossOver keeps
    /// `%builtin_dxvk_hashes` per template for the same purpose).
    pub fn write_manifest(&self) -> Result<usize> {
        let mut map = std::collections::BTreeMap::new();
        for rel in self.payload() {
            let h = crate::install::sha256_file(&self.root.join(&rel))?;
            map.insert(rel.to_string_lossy().into_owned(), h);
        }
        let n = map.len();
        let p = self.manifest_path();
        fs::write(&p, serde_json::to_string_pretty(&map).expect("serializes")).at(&p)?;
        Ok(n)
    }

    /// Compares the DLLs with the manifest: `None` when there is no
    /// manifest, else the files that changed, disappeared or appeared.
    pub fn verify_manifest(&self) -> Result<Option<Vec<String>>> {
        let p = self.manifest_path();
        let Ok(text) = fs::read_to_string(&p) else {
            return Ok(None);
        };
        let map: std::collections::BTreeMap<String, String> = serde_json::from_str(&text)
            .map_err(|e| Error::Unsupported(format!("{}: {e}", p.display())))?;
        let mut problems = Vec::new();
        for (rel, want) in &map {
            let f = self.root.join(rel);
            if !f.is_file() {
                problems.push(format!("{rel}: missing"));
            } else if crate::install::sha256_file(&f)? != *want {
                problems.push(format!("{rel}: changed"));
            }
        }
        for rel in self.payload() {
            let rel = rel.to_string_lossy().into_owned();
            if !map.contains_key(&rel) {
                problems.push(format!("{rel}: not in manifest"));
            }
        }
        Ok(Some(problems))
    }
}

/// Per-component file of DLL hashes.
pub const COMPONENT_MANIFEST: &str = ".crossreverse-manifest.json";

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
                if names.contains(&name) {
                    continue;
                }
                if let Ok(mut rt) = WineRuntime::detect(&name, &path) {
                    rt.discovered = true;
                    names.push(name);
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

    /// The named runtime, else the configured default, else the best usable
    /// one: a runtime with Apple's D3DMetal (the Game Porting Toolkit) when
    /// there is one, since it runs most Windows games far better than a plain
    /// Wine, and otherwise the first. A Wine shipped inside the app is listed
    /// first so the app works alone, but it does not outrank the Toolkit.
    /// `crossreverse runtime default NAME` overrides this.
    pub fn resolve(&self, name: Option<&str>, default: Option<&str>) -> Result<WineRuntime> {
        if let Some(n) = name.or(default) {
            return self.get(n);
        }
        let mut usable = self.list().into_iter().flatten();
        let first = usable.next().ok_or(Error::NoRuntime)?;
        if first.has_d3dmetal {
            return Ok(first);
        }
        Ok(usable.find(|r| r.has_d3dmetal).unwrap_or(first))
    }

    /// The first usable runtime that can emulate classic display modes
    /// (see [`WineRuntime::supports_mode_emulation`]).
    pub fn mode_emulation_runtime(&self) -> Option<WineRuntime> {
        self.list()
            .into_iter()
            .flatten()
            .find(|rt| rt.supports_mode_emulation())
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

    /// A registered component, else one shipped inside the app.
    pub fn component(&self, name: &str) -> Result<Component> {
        if let Some(path) = self.file.get(&format!("component:{name}"), "Path") {
            return Ok(Component {
                name: name.to_string(),
                root: PathBuf::from(path),
            });
        }
        self.bundled_component(name)
            .ok_or_else(|| Error::ComponentNotFound(name.to_string()))
    }

    fn bundled_component(&self, name: &str) -> Option<Component> {
        if !self.discover || validate_simple_name(name).is_err() {
            return None;
        }
        let root = bundled_components_dir()?.join(name);
        root.is_dir().then(|| Component {
            name: name.to_string(),
            root,
        })
    }

    /// Registered components, then the ones shipped inside the app.
    pub fn components(&self) -> Vec<Component> {
        let mut out: Vec<Component> = self
            .file
            .section_names()
            .iter()
            .filter_map(|s| s.strip_prefix("component:").map(|n| n.to_string()))
            .filter_map(|n| self.component(&n).ok())
            .collect();
        if self.discover {
            if let Some(dir) = bundled_components_dir() {
                let mut names: Vec<String> = fs::read_dir(dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|e| e.path().is_dir())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect();
                names.sort();
                for n in names {
                    if !out.iter().any(|c| c.name == n) {
                        out.extend(self.bundled_component(&n));
                    }
                }
            }
        }
        out
    }

    pub fn add_component(&mut self, name: &str, path: &Path) -> Result<Component> {
        validate_simple_name(name)?;
        let c = Component {
            name: name.to_string(),
            root: path.to_path_buf(),
        };
        if name == "moltenvk" {
            if crate::graphics::moltenvk_icd(&c).is_none() {
                return Err(Error::Unsupported(format!(
                    "'{}' has no MoltenVK_icd.json",
                    path.display()
                )));
            }
        } else if c.dir64().is_none() && c.dir32().is_none() {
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
        // Best effort: the folder may be read-only.
        if c.verify_manifest().ok().flatten().is_none() {
            let _ = c.write_manifest();
        }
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

    /// Writes a minimal Mach-O header for `arch` ("x86_64", "arm64" or "universal").
    pub fn write_macho(path: &Path, arch: &str) {
        const X86: u32 = 0x0100_0007;
        const ARM: u32 = 0x0100_000c;
        let mut b = Vec::new();
        match arch {
            "x86_64" | "arm64" => {
                b.extend_from_slice(&0xfeed_facfu32.to_le_bytes());
                let t = if arch == "x86_64" { X86 } else { ARM };
                b.extend_from_slice(&t.to_le_bytes());
            }
            _ => {
                b.extend_from_slice(&0xcafe_babeu32.to_be_bytes());
                b.extend_from_slice(&2u32.to_be_bytes());
                for t in [X86, ARM] {
                    b.extend_from_slice(&t.to_be_bytes());
                    b.extend_from_slice(&[0; 16]);
                }
            }
        }
        fs::write(path, b).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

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

        std::fs::write(
            t.path().join("lib/wine/x86_64-unix/win32u.so"),
            b"\0Wine was built without Vulkan support.\0",
        )
        .unwrap();
        assert!(!WineRuntime::detect("w", t.path()).unwrap().has_vulkan);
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
    fn detects_host_arch_from_mach_o_headers() {
        let t = tempfile::tempdir().unwrap();
        for (arch, want, rosetta) in [
            ("x86_64", HostArch::X86_64, true),
            ("arm64", HostArch::Arm64, false),
            ("universal", HostArch::Universal, false),
        ] {
            let root = t.path().join(arch);
            fake_runtime(&root, &["wine", "wineserver"], &[], &[]);
            testutil::write_macho(&root.join("bin/wineserver"), arch);
            let rt = WineRuntime::detect(arch, &root).unwrap();
            assert_eq!(rt.host_arch, want, "{arch}");
            assert_eq!(rt.host_arch.needs_rosetta(), rosetta, "{arch}");
        }
        // A shell-script stand-in is not a Mach-O file.
        let root = t.path().join("script");
        fake_runtime(&root, &["wine", "wineserver"], &[], &[]);
        let rt = WineRuntime::detect("script", &root).unwrap();
        assert_eq!(rt.host_arch, HostArch::Unknown);
        assert!(rt.host_arch.needs_rosetta());
        // wineserver unreadable as Mach-O: fall back to the wine loader.
        testutil::write_macho(&root.join("bin/wine"), "arm64");
        let rt = WineRuntime::detect("script", &root).unwrap();
        assert_eq!(rt.host_arch, HostArch::Arm64);
    }

    #[test]
    fn finds_x86_emulator_and_arm_unix_dir() {
        let t = tempfile::tempdir().unwrap();
        fake_runtime(
            t.path(),
            &["wine", "wineserver"],
            &["ntdll.so"],
            &["lib/wine/aarch64-unix", "lib/wine/aarch64-windows"],
        );
        let rt = WineRuntime::detect("a", t.path()).unwrap();
        assert_eq!(rt.x86_emulator(), None);
        assert_eq!(rt.unix_dir_name(), "x86_64-unix");
        testutil::write_macho(&t.path().join("bin/wineserver"), "arm64");
        fs::write(
            t.path().join("lib/wine/aarch64-windows/libarm64ecfex.dll"),
            b"",
        )
        .unwrap();
        let rt = WineRuntime::detect("a", t.path()).unwrap();
        assert_eq!(rt.host_arch, HostArch::Arm64);
        assert_eq!(rt.x86_emulator().as_deref(), Some("libarm64ecfex.dll"));
        assert_eq!(rt.unix_dir_name(), "aarch64-unix");
        assert!(!rt.has_cross_arch_entitlement());
        assert!(!rt.has_provisioning_profile());
        let app = t.path().join("lib/wine/aarch64-unix/wine.app/Contents");
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("embedded.provisionprofile"), b"").unwrap();
        assert!(rt.has_provisioning_profile());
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
    fn detects_mode_emulation_from_win32u() {
        let t = tempfile::tempdir().unwrap();
        let old = t.path().join("old");
        fake_runtime(&old, &["wine64", "wineserver"], &["win32u.dll.so"], &[]);
        assert!(!WineRuntime::detect("old", &old)
            .unwrap()
            .supports_mode_emulation());
        let new = t.path().join("new");
        fake_runtime(&new, &["wine", "wineserver"], &[], &[]);
        fs::write(
            new.join("lib/wine/x86_64-unix/win32u.so"),
            b"\0Software\\Wine\\X11 Driver\0EmulateModeset\0",
        )
        .unwrap();
        assert!(WineRuntime::detect("new", &new)
            .unwrap()
            .supports_mode_emulation());

        let mut reg = RuntimeRegistry::load(t.path()).unwrap();
        reg.set_discovery(false);
        assert!(reg.mode_emulation_runtime().is_none());
        reg.add("old", &old).unwrap();
        reg.add("new", &new).unwrap();
        assert_eq!(reg.mode_emulation_runtime().unwrap().name, "new");
    }

    #[test]
    fn finds_gameport_runtimes_newest_first() {
        let t = tempfile::tempdir().unwrap();
        for v in ["wine-devel-9.0", "wine-devel-11.23", "wine-devel-10.5"] {
            let app = t.path().join(v).join("Wine Devel.app");
            fake_runtime(
                &app.join("Contents/Resources/wine"),
                &["wine", "wineserver"],
                &[],
                &[],
            );
        }
        fs::write(t.path().join("stray-file"), b"").unwrap();
        let found = gameport_runtimes(t.path());
        let names: Vec<&str> = found.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            ["wine-devel-11.23", "wine-devel-10.5", "wine-devel-9.0"]
        );
        let rt = WineRuntime::detect(&found[0].0, &found[0].1).unwrap();
        assert!(rt
            .root
            .ends_with("wine-devel-11.23/Wine Devel.app/Contents/Resources/wine"));
        assert!(gameport_runtimes(&t.path().join("missing")).is_empty());
    }

    #[test]
    fn components_shipped_in_the_app_are_found_unless_registered() {
        let t = tempfile::tempdir().unwrap();
        let comps = t.path().join("components");
        for n in ["dxvk", "dxmt"] {
            fs::create_dir_all(comps.join(n).join("x86_64-windows")).unwrap();
        }
        std::env::set_var("CROSSREVERSE_BUNDLED_COMPONENTS", &comps);
        let reg = RuntimeRegistry::load(t.path()).unwrap();
        let names: Vec<String> = reg.components().into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["dxmt", "dxvk"]);
        assert!(reg.component("dxvk").unwrap().dir64().is_some());
        assert!(reg.component("nope").is_err());
        let mut off = reg.clone();
        off.set_discovery(false);
        assert!(off.components().is_empty());
        std::env::remove_var("CROSSREVERSE_BUNDLED_COMPONENTS");
    }

    #[test]
    fn unnamed_runtime_prefers_d3dmetal_over_a_plain_wine() {
        let t = tempfile::tempdir().unwrap();
        let plain = t.path().join("plain");
        let toolkit = t.path().join("toolkit");
        fake_runtime(&plain, &["wine", "wineserver"], &[], &[]);
        fake_runtime(
            &toolkit,
            &["wine64", "wineserver"],
            &[],
            &["lib/external/D3DMetal.framework"],
        );
        let mut reg = RuntimeRegistry::load(t.path()).unwrap();
        reg.set_discovery(false);
        // The plain Wine is registered first (as a bundled Wine is listed).
        reg.add("plain", &plain).unwrap();
        assert_eq!(reg.resolve(None, None).unwrap().name, "plain");
        reg.add("toolkit", &toolkit).unwrap();
        let rt = reg.resolve(None, None).unwrap();
        assert!(rt.has_d3dmetal);
        assert_eq!(rt.name, "toolkit");
        // An explicit default or name still wins.
        assert_eq!(reg.resolve(None, Some("plain")).unwrap().name, "plain");
        assert_eq!(
            reg.resolve(Some("plain"), Some("toolkit")).unwrap().name,
            "plain"
        );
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
