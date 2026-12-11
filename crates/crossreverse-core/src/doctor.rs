//! Environment checks: Rosetta, runtimes, D3DMetal, Metal GPU, disk space,
//! components (and their DLL hashes), bottles (missing system files,
//! pending upgrades) and required macOS tools (CrossOver: `cxdiag`).
//!
//! Checks carry an optional [`Fix`]. CrossOver shows a "Rosetta
//! installation" sheet; `crossreverse doctor --fix` (or the GUI's Fix
//! button) applies fixes only when the user asks: installing Rosetta with
//! `softwareupdate`, repairing bottles, writing component manifests and
//! refreshing recipes.

use std::path::Path;
use std::process::Command;

use crate::error::{Error, Result};
use crate::runtime::RuntimeRegistry;
use crate::settings::Settings;
use crate::store::BottleStore;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub status: Status,
    pub detail: String,
    /// A command or step the user can take.
    pub fix: Option<String>,
    /// What `doctor --fix` can do automatically.
    pub action: Option<Fix>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    InstallRosetta,
    RepairBottle(String),
    WriteManifest(String),
    UpdateRecipes,
}

impl Fix {
    pub fn describe(&self) -> String {
        match self {
            Fix::InstallRosetta => "install Rosetta 2".into(),
            Fix::RepairBottle(b) => format!("repair bottle '{b}'"),
            Fix::WriteManifest(c) => format!("record DLL hashes for component '{c}'"),
            Fix::UpdateRecipes => "download the recipe feed".into(),
        }
    }
}

fn check(name: &str, status: Status, detail: impl Into<String>, fix: Option<&str>) -> Check {
    Check {
        name: name.into(),
        status,
        detail: detail.into(),
        fix: fix.map(str::to_string),
        action: None,
    }
}

impl Check {
    fn with(mut self, action: Fix) -> Self {
        self.action = Some(action);
        self
    }
}

/// Free bytes on the volume holding `p` (or its nearest existing parent).
pub fn free_space(p: &Path) -> Option<u64> {
    let mut p = p.to_path_buf();
    while !p.exists() {
        if !p.pop() {
            return None;
        }
    }
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `st` a valid out-pointer.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    Some(st.f_bavail as u64 * st.f_frsize as u64)
}

/// GPU names and their Metal support line from system_profiler.
pub fn metal_support() -> Vec<(String, Option<String>)> {
    let out = Command::new("/usr/sbin/system_profiler")
        .arg("SPDisplaysDataType")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let mut gpus: Vec<(String, Option<String>)> = Vec::new();
    for line in out.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("Chipset Model:") {
            gpus.push((v.trim().to_string(), None));
        } else if let Some(v) = t
            .strip_prefix("Metal Support:")
            .or_else(|| t.strip_prefix("Metal Family:"))
        {
            if let Some(g) = gpus.last_mut() {
                g.1 = Some(v.trim().to_string());
            }
        }
    }
    gpus
}

/// Installs Rosetta 2, asking for an administrator password if needed.
pub fn install_rosetta() -> Result<()> {
    let st = Command::new("/usr/sbin/softwareupdate")
        .args(["--install-rosetta", "--agree-to-license"])
        .status();
    if st.map(|s| s.success()).unwrap_or(false) && rosetta_available() {
        return Ok(());
    }
    crate::maintenance::run_as_admin(&format!("/usr/sbin/{ROSETTA_FIX}"))?;
    if rosetta_available() {
        Ok(())
    } else {
        Err(Error::Unsupported(
            "Rosetta 2 is still not available".into(),
        ))
    }
}

/// Applies one fix. Returns a short report.
pub fn apply(
    fix: &Fix,
    settings: &mut Settings,
    store: &BottleStore,
    runtimes: &RuntimeRegistry,
) -> Result<String> {
    match fix {
        Fix::InstallRosetta => install_rosetta().map(|_| "Rosetta 2 installed".into()),
        Fix::RepairBottle(name) => {
            let l = crate::launcher::Launcher::new(settings, store, runtimes);
            let r = crate::maintenance::repair(&l, name)?;
            Ok(format!(
                "bottle '{name}': {} missing system files before, {} after",
                r.missing_before.len(),
                r.missing_after.len()
            ))
        }
        Fix::WriteManifest(c) => {
            let n = runtimes.component(c)?.write_manifest()?;
            Ok(format!("component '{c}': recorded {n} file hashes"))
        }
        Fix::UpdateRecipes => {
            let r = crate::feed::update(settings, &mut |_| {})?;
            settings.save()?;
            Ok(format!("{} recipes downloaded", r.recipes))
        }
    }
}

/// Readiness of an arm64-native Wine host: macOS version, entitlement for
/// Windows ARM64 code, and an x86 emulator for ordinary Windows programs.
fn arm64_host_checks(rt: &crate::runtime::WineRuntime) -> Vec<Check> {
    let mut out = Vec::new();
    let (major, minor) = crate::launcher::macos_version();
    if (major, minor) < (26, 5) {
        out.push(check(
            &format!("runtime {} macOS", rt.name),
            Status::Warn,
            format!("arm64 Wine needs macOS 26.5 or later (this Mac: {major}.{minor}); upstream Wine 11.23 may require 27"),
            Some("update macOS, or use an x86_64 runtime under Rosetta"),
        ));
    }
    if !rt.has_cross_arch_entitlement() {
        out.push(check(
            &format!("runtime {} signing", rt.name),
            Status::Warn,
            "loader lacks the com.apple.developer.cross-architecture-support entitlement",
            Some("use a build signed with it (needs a provisioning profile for this Mac)"),
        ));
    } else if !rt.has_provisioning_profile() {
        out.push(check(
            &format!("runtime {} signing", rt.name),
            Status::Fail,
            "loader has the cross-architecture entitlement but no provisioning profile: macOS will kill it at launch",
            Some("rebuild Wine with PROVISIONING_PROFILE=<profile for this Mac> and CODESIGN_IDENTITY set"),
        ));
    }
    match rt.x86_emulator() {
        Some(e) => out.push(check(
            &format!("runtime {} x86 emulator", rt.name),
            Status::Ok,
            e,
            None,
        )),
        None => out.push(check(
            &format!("runtime {} x86 emulator", rt.name),
            Status::Warn,
            "no FEX/Box64 module in lib/wine: x86 Windows programs will not run",
            Some("use a build that bundles an x86 emulator"),
        )),
    }
    out
}

pub fn is_apple_silicon() -> bool {
    std::env::consts::ARCH == "aarch64"
        || Command::new("/usr/sbin/sysctl")
            .args(["-n", "hw.optional.arm64"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "1")
            .unwrap_or(false)
}

/// True when x86_64 code can run (always on Intel Macs).
pub fn rosetta_available() -> bool {
    if !is_apple_silicon() {
        return true;
    }
    Command::new("/usr/bin/arch")
        .args(["-x86_64", "/usr/bin/true"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub const ROSETTA_FIX: &str = "softwareupdate --install-rosetta --agree-to-license";

fn has_quarantine(p: &Path) -> bool {
    Command::new("/usr/bin/xattr")
        .args(["-p", "com.apple.quarantine"])
        .arg(p)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn run(settings: &Settings, store: &BottleStore, runtimes: &RuntimeRegistry) -> Vec<Check> {
    let mut out = Vec::new();
    let version = Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    out.push(check(
        "macOS",
        Status::Ok,
        format!(
            "macOS {version} on {}",
            if is_apple_silicon() {
                "Apple silicon"
            } else {
                "Intel"
            }
        ),
        None,
    ));

    let x86_hosts: Vec<String> = runtimes
        .list()
        .into_iter()
        .flatten()
        .filter(|rt| rt.host_arch.needs_rosetta())
        .map(|rt| rt.name)
        .collect();
    if rosetta_available() {
        out.push(check(
            "Rosetta 2",
            Status::Ok,
            if is_apple_silicon() {
                "installed: x86_64 Wine can run"
            } else {
                "not needed on Intel"
            },
            None,
        ));
    } else {
        out.push(
            check(
                "Rosetta 2",
                Status::Fail,
                if x86_hosts.is_empty() {
                    "not installed: Windows x86 code still needs an x86_64 translator".to_string()
                } else {
                    format!(
                        "not installed: x86_64 Wine ({}) needs Rosetta",
                        x86_hosts.join(", ")
                    )
                },
                Some(ROSETTA_FIX),
            )
            .with(Fix::InstallRosetta),
        );
    }
    let major = crate::launcher::macos_major();
    if major > 0 && major < 13 {
        out.push(check(
            "macOS version",
            Status::Warn,
            format!("macOS {major}: D3DMetal and DXMT need macOS 13 or later"),
            Some("update macOS in System Settings"),
        ));
    }
    let gpus = metal_support();
    if !gpus.is_empty() {
        let metal: Vec<String> = gpus
            .iter()
            .map(|(n, m)| format!("{n} ({})", m.as_deref().unwrap_or("no Metal")))
            .collect();
        let ok = gpus.iter().any(|(_, m)| m.is_some());
        out.push(check(
            "GPU",
            if ok { Status::Ok } else { Status::Warn },
            metal.join(", "),
            (!ok).then_some("graphics backends need a Metal-capable GPU"),
        ));
    }
    let root = store.primary_root();
    if let Some(free) = free_space(root) {
        let gb = free as f64 / 1e9;
        let status = if gb < 2.0 {
            Status::Fail
        } else if gb < 10.0 {
            Status::Warn
        } else {
            Status::Ok
        };
        out.push(check(
            "disk space",
            status,
            format!("{gb:.1} GB free for bottles"),
            (status != Status::Ok).then_some("free up disk space; games need tens of GB"),
        ));
    }

    let list = runtimes.list();
    let good: Vec<_> = list.iter().filter_map(|r| r.as_ref().ok()).collect();
    if good.is_empty() {
        out.push(check(
            "Wine runtime",
            Status::Fail,
            "no usable runtime",
            Some("install Apple's Game Porting Toolkit or a Wine build, then `crossreverse runtime add NAME PATH` or `crossreverse runtime install NAME URL`"),
        ));
    }
    for r in &list {
        match r {
            Ok(rt) => {
                let mut detail = format!(
                    "{} {} host at {}",
                    rt.layout.as_str(),
                    rt.host_arch.as_str(),
                    rt.root.display()
                );
                if let Some(v) = rt.version() {
                    detail = format!("{v}, {detail}");
                }
                let quarantined = has_quarantine(&rt.wineserver);
                out.push(check(
                    &format!("runtime {}", rt.name),
                    if quarantined { Status::Warn } else { Status::Ok },
                    if quarantined { format!("{detail} (quarantined by Gatekeeper)") } else { detail },
                    quarantined.then_some("open the runtime once from Finder, or remove the quarantine attribute if you trust it"),
                ));
                if !rt.host_arch.needs_rosetta() && is_apple_silicon() {
                    out.extend(arm64_host_checks(rt));
                }
            }
            Err((name, e)) => out.push(check(
                &format!("runtime {name}"),
                Status::Fail,
                e.to_string(),
                Some("fix the path or `crossreverse runtime remove NAME`"),
            )),
        }
    }
    if let Some(d) = settings.default_runtime() {
        if !good.iter().any(|r| r.name == d) {
            out.push(check(
                "default runtime",
                Status::Fail,
                format!("'{d}' is not usable"),
                Some("crossreverse runtime default NAME"),
            ));
        }
    }
    let d3dm = good.iter().any(|r| r.has_d3dmetal);
    out.push(check(
        "D3DMetal",
        // Optional extra: DXVK and DXMT cover DirectX 11 and older, so its absence is
        // not something a new user needs a warning about.
        Status::Ok,
        if d3dm {
            "available (DirectX 11/12 via Metal)"
        } else {
            "not installed (optional): DirectX 12 games need Apple's Game Porting Toolkit"
        },
        (!d3dm).then_some(
            "install Game Porting Toolkit from developer.apple.com (it cannot be redistributed)",
        ),
    ));
    for c in runtimes.components() {
        let ok = c.dir64().is_some()
            || c.dir32().is_some()
            || (c.name == "moltenvk" && crate::graphics::moltenvk_icd(&c).is_some());
        if !ok {
            out.push(check(
                &format!("component {}", c.name),
                Status::Fail,
                c.root.display().to_string(),
                Some("re-add it with `crossreverse component add`"),
            ));
            continue;
        }
        match c.verify_manifest() {
            Ok(Some(p)) if p.is_empty() => out.push(check(
                &format!("component {}", c.name),
                Status::Ok,
                format!("{} (DLL hashes match)", c.root.display()),
                None,
            )),
            Ok(Some(p)) => out.push(
                check(
                    &format!("component {}", c.name),
                    Status::Warn,
                    format!("files changed since it was added: {}", p.join(", ")),
                    Some("reinstall it, or accept the change with `crossreverse component verify NAME --update`"),
                )
                .with(Fix::WriteManifest(c.name.clone())),
            ),
            Ok(None) => out.push(
                check(
                    &format!("component {}", c.name),
                    Status::Warn,
                    format!("{} (no DLL hash manifest)", c.root.display()),
                    Some("crossreverse component verify NAME --update"),
                )
                .with(Fix::WriteManifest(c.name.clone())),
            ),
            Err(e) => out.push(check(
                &format!("component {}", c.name),
                Status::Warn,
                e.to_string(),
                None,
            )),
        }
    }
    if crate::feed::feed_url(settings).is_some() {
        let age = crate::feed::last_updated(settings).map(|t| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
                .saturating_sub(t)
                / 86_400
        });
        let stale = age.is_none_or(|d| d > 14);
        out.push(
            check(
                "recipe feed",
                if stale { Status::Warn } else { Status::Ok },
                match age {
                    Some(d) => format!("last updated {d} day(s) ago"),
                    None => "never downloaded".into(),
                },
                stale.then_some("crossreverse recipes update"),
            )
            .with(Fix::UpdateRecipes),
        );
    }

    match store.list() {
        Ok(bottles) => {
            for b in bottles {
                let rt = runtimes.resolve(b.runtime_name(), settings.default_runtime());
                match rt {
                    Ok(rt) => {
                        let stale = b.runtime_stamp() != Some(rt.stamp().as_str())
                            || b.template_revision() < crate::template::TEMPLATE_REVISION;
                        let missing = crate::maintenance::missing_placeholders(&rt.root, &b);
                        let detail = format!(
                            "{} on {}{}{}",
                            b.template().unwrap_or("?"),
                            rt.name,
                            if b.is_managed() { ", shared" } else { "" },
                            if stale {
                                " (will update on next launch)"
                            } else {
                                ""
                            }
                        );
                        if missing.is_empty() || b.is_managed() {
                            out.push(check(
                                &format!("bottle {}", b.name),
                                Status::Ok,
                                detail,
                                None,
                            ));
                        } else {
                            out.push(
                                check(
                                    &format!("bottle {}", b.name),
                                    Status::Warn,
                                    format!(
                                        "{detail}; {} Windows system files missing (e.g. {}), possibly removed by anti-virus",
                                        missing.len(),
                                        missing[0]
                                    ),
                                    Some("crossreverse bottle repair NAME"),
                                )
                                .with(Fix::RepairBottle(b.name.clone())),
                            );
                        }
                    }
                    Err(e) => out.push(check(
                        &format!("bottle {}", b.name),
                        Status::Fail,
                        e.to_string(),
                        Some("crossreverse bottle set NAME runtime RUNTIME"),
                    )),
                }
            }
        }
        Err(e) => out.push(check("bottles", Status::Fail, e.to_string(), None)),
    }

    if let Some(cmd) = crate::security::antivirus_command(settings) {
        out.push(check(
            "antivirus scan",
            Status::Ok,
            format!("installers are scanned with: {cmd}"),
            None,
        ));
    }
    for tool in [
        "/usr/bin/osacompile",
        "/usr/bin/sips",
        "/usr/bin/iconutil",
        "/usr/bin/curl",
        "/usr/bin/tar",
        "/usr/bin/ditto",
        "/usr/bin/codesign",
    ] {
        if !Path::new(tool).exists() {
            out.push(check(tool, Status::Fail, "missing system tool", None));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::testutil::fake_runtime;

    #[test]
    fn reports_missing_runtime_and_broken_registration() {
        let t = tempfile::tempdir().unwrap();
        let settings = Settings::load(t.path()).unwrap();
        let store = BottleStore::new(settings.bottle_roots());
        let mut reg = RuntimeRegistry::load(t.path()).unwrap();
        reg.set_discovery(false);
        let checks = run(&settings, &store, &reg);
        assert!(checks
            .iter()
            .any(|c| c.name == "Wine runtime" && c.status == Status::Fail));
        assert!(checks.iter().any(|c| c.name == "Rosetta 2"));

        fake_runtime(&t.path().join("rt"), &["wine", "wineserver"], &[], &[]);
        reg.add("ok", &t.path().join("rt")).unwrap();
        fake_runtime(&t.path().join("rt2"), &["wine", "wineserver"], &[], &[]);
        reg.add("gone", &t.path().join("rt2")).unwrap();
        std::fs::remove_dir_all(t.path().join("rt2")).unwrap();
        let checks = run(&settings, &store, &reg);
        assert!(checks
            .iter()
            .any(|c| c.name == "runtime ok" && c.status == Status::Ok));
        assert!(checks
            .iter()
            .any(|c| c.name == "runtime gone" && c.status == Status::Fail));
        assert!(checks
            .iter()
            .any(|c| c.name == "D3DMetal" && c.status == Status::Ok && c.detail.contains("not installed")));
    }
}
