//! Environment checks: Rosetta, runtimes, D3DMetal, components, bottles and
//! required macOS tools. CrossOver shows a "Rosetta installation" sheet when
//! Rosetta is missing; crossreverse reports the exact command to run, but
//! never installs system software itself.

use std::path::Path;
use std::process::Command;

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
}

fn check(name: &str, status: Status, detail: impl Into<String>, fix: Option<&str>) -> Check {
    Check {
        name: name.into(),
        status,
        detail: detail.into(),
        fix: fix.map(str::to_string),
    }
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
        out.push(check(
            "Rosetta 2",
            Status::Fail,
            "not installed: Wine for macOS is x86_64 and needs Rosetta",
            Some(ROSETTA_FIX),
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
                let mut detail = format!("{} at {}", rt.layout.as_str(), rt.root.display());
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
        if d3dm { Status::Ok } else { Status::Warn },
        if d3dm {
            "available (DirectX 11/12 via Metal)"
        } else {
            "not available: DirectX 12 games need Apple's Game Porting Toolkit"
        },
        (!d3dm).then_some(
            "install Game Porting Toolkit from developer.apple.com (it cannot be redistributed)",
        ),
    ));
    for c in runtimes.components() {
        let ok = c.dir64().is_some() || c.dir32().is_some();
        out.push(check(
            &format!("component {}", c.name),
            if ok { Status::Ok } else { Status::Fail },
            c.root.display().to_string(),
            (!ok).then_some("re-add it with `crossreverse component add`"),
        ));
    }

    match store.list() {
        Ok(bottles) => {
            for b in bottles {
                let rt = runtimes.resolve(b.runtime_name(), settings.default_runtime());
                match rt {
                    Ok(rt) => {
                        let stale = b.runtime_stamp() != Some(rt.stamp().as_str());
                        out.push(check(
                            &format!("bottle {}", b.name),
                            Status::Ok,
                            format!(
                                "{} on {}{}",
                                b.template().unwrap_or("?"),
                                rt.name,
                                if stale {
                                    " (will update on next launch)"
                                } else {
                                    ""
                                }
                            ),
                            None,
                        ));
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
            .any(|c| c.name == "D3DMetal" && c.status == Status::Warn));
    }
}
