//! Support diagnostics bundle (CrossOver: `cxgetsysinfo` plus its support
//! links). Collects what helps someone debug a problem into one `.zip` the
//! user can attach to a bug report themselves; nothing is uploaded.
//!
//! Contents: system summary (macOS, CPU, memory, GPU and Metal support; no
//! serial numbers or hardware UUIDs), `crossreverse doctor`, runtimes and
//! components, and for one bottle its `bottle.conf`, installed apps and
//! recipes, hooks log and the newest debug logs (tails only).

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{Error, IoContext, Result};
use crate::runtime::RuntimeRegistry;
use crate::settings::Settings;
use crate::store::BottleStore;

/// Per-log size limit inside the bundle.
const LOG_TAIL: u64 = 4 * 1024 * 1024;

fn cmd(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Drops lines that identify the machine.
pub fn redact(text: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    text.lines()
        .filter(|l| {
            let lower = l.to_ascii_lowercase();
            !["serial", "uuid", "udid", "provisioning", "activation lock"]
                .iter()
                .any(|w| lower.contains(w))
        })
        .map(|l| {
            if home.len() > 1 {
                l.replace(&home, "~")
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

pub fn system_summary() -> String {
    let mut s = String::new();
    let _ = writeln!(s, "crossreverse {}", crate::update::CURRENT_VERSION);
    s.push_str(&cmd("/usr/bin/sw_vers", &[]));
    let _ = writeln!(s, "arch: {}", cmd("/usr/bin/uname", &["-m"]).trim());
    let _ = writeln!(
        s,
        "rosetta: {}",
        if crate::doctor::rosetta_available() {
            "available"
        } else {
            "missing"
        }
    );
    s.push_str(&cmd(
        "/usr/sbin/system_profiler",
        &["SPHardwareDataType", "SPDisplaysDataType"],
    ));
    redact(&s)
}

fn write(dir: &Path, name: &str, text: &str) -> Result<()> {
    let p = dir.join(name);
    fs::write(&p, text).at(&p)
}

/// Writes the bundle to `out` (a `.zip`) and returns it.
pub fn bundle(
    settings: &Settings,
    store: &BottleStore,
    runtimes: &RuntimeRegistry,
    bottle: Option<&str>,
    out: &Path,
) -> Result<PathBuf> {
    let stage = std::env::temp_dir().join(format!("crossreverse-support-{}", std::process::id()));
    let root = stage.join("crossreverse-support");
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir_all(&root).at(&root)?;
    let result = (|| -> Result<()> {
        write(&root, "system.txt", &system_summary())?;
        let mut doc = String::new();
        for c in crate::doctor::run(settings, store, runtimes) {
            let _ = writeln!(doc, "[{:?}] {}: {}", c.status, c.name, c.detail);
            if let Some(f) = &c.fix {
                let _ = writeln!(doc, "    fix: {f}");
            }
        }
        write(&root, "doctor.txt", &redact(&doc))?;
        let mut rts = String::new();
        for r in runtimes.list() {
            match r {
                Ok(rt) => {
                    let _ = writeln!(
                        rts,
                        "{} {} {} host={} d3dmetal={} wined3d={} vulkan={} winemetal={} version={}",
                        rt.name,
                        rt.layout.as_str(),
                        rt.root.display(),
                        rt.host_arch.as_str(),
                        rt.has_d3dmetal,
                        rt.has_wined3d,
                        rt.has_vulkan,
                        rt.has_winemetal,
                        rt.version().unwrap_or_default()
                    );
                }
                Err((n, e)) => {
                    let _ = writeln!(rts, "{n}: {e}");
                }
            }
        }
        for c in runtimes.components() {
            let _ = writeln!(rts, "component {} {}", c.name, c.root.display());
        }
        write(&root, "runtimes.txt", &redact(&rts))?;
        if let Some(name) = bottle {
            let b = store.open(Some(name))?;
            let conf =
                fs::read_to_string(b.path.join(crate::bottle::BOTTLE_CONF)).unwrap_or_default();
            write(&root, "bottle.conf", &redact(&conf))?;
            let mut apps = String::new();
            for a in crate::detect::installed_apps(&b) {
                let _ = writeln!(apps, "{} {} ({})", a.display_name, a.version, a.publisher);
            }
            let _ = writeln!(apps, "\nrecipes: {}", b.installed_recipes().join(", "));
            write(&root, "installed.txt", &apps)?;
            if let Ok(h) = fs::read_to_string(b.desktopdata().join("hooks.log")) {
                write(&root, "hooks.log", &redact(&h))?;
            }
            for l in crate::logs::list(&b).into_iter().take(3) {
                let name = l
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                write(
                    &root,
                    &name,
                    &redact(&crate::logs::tail(&l.path, LOG_TAIL)?),
                )?;
            }
        }
        let st = Command::new("/usr/bin/ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(&root)
            .arg(out)
            .output()
            .at("/usr/bin/ditto")?;
        if !st.status.success() {
            return Err(Error::CommandFailed {
                command: "ditto -c -k".into(),
                status: String::from_utf8_lossy(&st.stderr).trim().to_string(),
            });
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&stage);
    result.map(|_| out.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_identifiers() {
        let r = redact("Model: Mac\nSerial Number (system): ABC\nHardware UUID: X\nok");
        assert_eq!(r, "Model: Mac\nok\n");
    }

    #[test]
    fn builds_a_zip() {
        let t = tempfile::tempdir().unwrap();
        let settings = Settings::load(t.path()).unwrap();
        let store = BottleStore::new(settings.bottle_roots());
        let p = store.create_dir("b").unwrap();
        fs::write(p.join("system.reg"), "").unwrap();
        fs::write(
            p.join("bottle.conf"),
            "[Bottle]\n\"Template\" = \"win10_64\"\n",
        )
        .unwrap();
        let mut rt = RuntimeRegistry::load(t.path()).unwrap();
        rt.set_discovery(false);
        let out = t.path().join("support.zip");
        bundle(&settings, &store, &rt, Some("b"), &out).unwrap();
        let listing = Command::new("/usr/bin/unzip")
            .arg("-l")
            .arg(&out)
            .output()
            .unwrap();
        let l = String::from_utf8_lossy(&listing.stdout);
        for f in ["system.txt", "doctor.txt", "bottle.conf", "installed.txt"] {
            assert!(l.contains(f), "{f} missing from {l}");
        }
    }
}
