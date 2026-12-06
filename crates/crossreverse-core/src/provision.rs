//! Installing Wine runtimes and graphics components from archives.
//!
//! CrossOver ships one Wine inside its bundle; crossreverse lets the user
//! install any upstream Wine build (LGPL) or DXVK/DXMT release from a URL
//! or a local archive (`.tar.xz`, `.tar.gz`, `.tar.zst`, `.zip`) into
//! `<user_dir>/Runtimes/<name>` or `<user_dir>/Components/<name>`.
//! D3DMetal is not redistributable and is never downloaded: it comes from
//! the user's own Game Porting Toolkit install.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{Error, IoContext, Result};
use crate::install::{fetch, Progress};
use crate::runtime::{Component, RuntimeRegistry, WineRuntime};
use crate::settings::Settings;

/// A local path, or a URL to download (http(s)/file).
pub fn obtain(
    source: &str,
    sha256: Option<&str>,
    settings: &Settings,
    progress: &mut dyn FnMut(Progress),
) -> Result<PathBuf> {
    if source.contains("://") {
        Ok(fetch(source, sha256, None, &settings.cache_dir(), progress)?.0)
    } else {
        let p = PathBuf::from(source);
        if !p.exists() {
            return Err(Error::Unsupported(format!("{source} does not exist")));
        }
        if let Some(want) = sha256 {
            let got = crate::install::sha256_file(&p)?;
            if !want.eq_ignore_ascii_case(&got) {
                return Err(Error::Unsupported(format!(
                    "checksum mismatch for {source}: expected {want}, got {got}"
                )));
            }
        }
        Ok(p)
    }
}

/// Extracts `archive` into a fresh `dest` (must not exist). Directories are
/// copied as-is, so an unpacked folder or `.app` works too.
pub fn extract(archive: &Path, dest: &Path) -> Result<()> {
    if dest.exists() {
        return Err(Error::Unsupported(format!(
            "{} already exists",
            dest.display()
        )));
    }
    let staging = dest.with_extension("partial");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).at(&staging)?;
    let name = archive
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let out = if archive.is_dir() {
        Command::new("/usr/bin/ditto")
            .arg(archive)
            .arg(staging.join(archive.file_name().unwrap()))
            .output()
    } else if name.ends_with(".zip") {
        Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(archive)
            .arg(&staging)
            .output()
    } else {
        // bsdtar detects gzip/xz/bzip2/zstd itself.
        Command::new("/usr/bin/tar")
            .arg("-xf")
            .arg(archive)
            .arg("-C")
            .arg(&staging)
            .output()
    }
    .at(archive)?;
    if !out.status.success() {
        let _ = fs::remove_dir_all(&staging);
        return Err(Error::CommandFailed {
            command: format!("extract {}", archive.display()),
            status: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    fs::rename(&staging, dest).at(&staging)
}

/// Finds the first directory (breadth-first, depth ≤ 5) accepted by `ok`.
fn find_dir(root: &Path, ok: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let mut queue = vec![(root.to_path_buf(), 0)];
    while !queue.is_empty() {
        let (dir, depth) = queue.remove(0);
        if ok(&dir) {
            return Some(dir);
        }
        if depth >= 5 {
            continue;
        }
        if let Ok(rd) = fs::read_dir(&dir) {
            let mut subs: Vec<PathBuf> = rd
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir() && !p.is_symlink())
                .collect();
            subs.sort();
            queue.extend(subs.into_iter().map(|p| (p, depth + 1)));
        }
    }
    None
}

/// Installs a Wine runtime archive as `name` and registers it.
pub fn install_runtime(
    name: &str,
    source: &str,
    sha256: Option<&str>,
    settings: &Settings,
    registry: &mut RuntimeRegistry,
    progress: &mut dyn FnMut(Progress),
) -> Result<WineRuntime> {
    let archive = obtain(source, sha256, settings, progress)?;
    let dest = settings.runtimes_dir().join(name);
    progress(Progress::Step(format!(
        "Unpacking runtime into {}",
        dest.display()
    )));
    extract(&archive, &dest)?;
    let root = find_dir(&dest, &|p| {
        p.join("bin/wineserver").is_file() && p.join("lib/wine").is_dir()
    });
    let Some(root) = root else {
        let _ = fs::remove_dir_all(&dest);
        return Err(Error::Unsupported(format!(
            "{source} does not contain a Wine runtime (bin/wineserver + lib/wine)"
        )));
    };
    match registry.add(name, &root) {
        Ok(rt) => {
            registry.save()?;
            Ok(rt)
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&dest);
            Err(e)
        }
    }
}

/// Installs a DXVK/DXMT release archive as component `name` and registers it.
pub fn install_component(
    name: &str,
    source: &str,
    sha256: Option<&str>,
    settings: &Settings,
    registry: &mut RuntimeRegistry,
    progress: &mut dyn FnMut(Progress),
) -> Result<Component> {
    let archive = obtain(source, sha256, settings, progress)?;
    let dest = settings.user_dir.join("Components").join(name);
    progress(Progress::Step(format!(
        "Unpacking {name} into {}",
        dest.display()
    )));
    extract(&archive, &dest)?;
    let has = |p: &Path| {
        ["x64", "x32", "x86_64-windows", "i386-windows"]
            .iter()
            .any(|d| p.join(d).is_dir())
    };
    let Some(root) = find_dir(&dest, &has) else {
        let _ = fs::remove_dir_all(&dest);
        return Err(Error::Unsupported(format!(
            "{source} has no x64/x32 or *-windows DLL folders"
        )));
    };
    let c = registry.add_component(name, &root)?;
    registry.save()?;
    Ok(c)
}

/// Deletes a runtime that `install_runtime` installed (refuses others).
pub fn uninstall_runtime(
    name: &str,
    settings: &Settings,
    registry: &mut RuntimeRegistry,
) -> Result<()> {
    let dir = settings.runtimes_dir().join(name);
    if !dir.is_dir() {
        return Err(Error::Unsupported(format!("runtime '{name}' was not installed by crossreverse; use `runtime remove` to unregister it")));
    }
    registry.remove(name);
    registry.save()?;
    fs::remove_dir_all(&dir).at(&dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::testutil::fake_runtime;

    fn settings(dir: &Path) -> Settings {
        Settings::load(dir).unwrap()
    }

    #[test]
    fn installs_nested_runtime_from_tarball_and_uninstalls() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src");
        fake_runtime(
            &src.join("Wine Devel.app/Contents/Resources/wine"),
            &["wine", "wineserver"],
            &["winevulkan.so"],
            &[],
        );
        let tarball = t.path().join("wine.tar.xz");
        let st = Command::new("/usr/bin/tar")
            .arg("-cJf")
            .arg(&tarball)
            .arg("-C")
            .arg(&src)
            .arg("Wine Devel.app")
            .status()
            .unwrap();
        assert!(st.success());
        let home = t.path().join("home");
        let s = settings(&home);
        let mut reg = RuntimeRegistry::load(&home).unwrap();
        reg.set_discovery(false);
        let rt = install_runtime(
            "devel",
            tarball.to_str().unwrap(),
            None,
            &s,
            &mut reg,
            &mut |_| {},
        )
        .unwrap();
        assert!(rt
            .root
            .ends_with("Runtimes/devel/Wine Devel.app/Contents/Resources/wine"));
        assert!(rt.has_vulkan);
        let mut reg = RuntimeRegistry::load(&home).unwrap();
        reg.set_discovery(false);
        assert!(reg.get("devel").is_ok());
        assert!(install_runtime(
            "devel",
            tarball.to_str().unwrap(),
            None,
            &s,
            &mut reg,
            &mut |_| {}
        )
        .is_err());
        uninstall_runtime("devel", &s, &mut reg).unwrap();
        assert!(!s.runtimes_dir().join("devel").exists());
        assert!(reg.get("devel").is_err());
    }

    #[test]
    fn rejects_archives_without_a_runtime_and_checks_hashes() {
        let t = tempfile::tempdir().unwrap();
        let junk = t.path().join("junk");
        fs::create_dir_all(junk.join("stuff")).unwrap();
        let home = t.path().join("home");
        let s = settings(&home);
        let mut reg = RuntimeRegistry::load(&home).unwrap();
        let e = install_runtime("x", junk.to_str().unwrap(), None, &s, &mut reg, &mut |_| {})
            .unwrap_err();
        assert!(
            e.to_string().contains("does not contain a Wine runtime"),
            "{e}"
        );
        assert!(!s.runtimes_dir().join("x").exists());
        let file = t.path().join("f.tar.gz");
        fs::write(&file, "x").unwrap();
        assert!(obtain(
            file.to_str().unwrap(),
            Some(&"0".repeat(64)),
            &s,
            &mut |_| {}
        )
        .unwrap_err()
        .to_string()
        .contains("checksum"));
    }

    #[test]
    fn installs_dxvk_style_component_from_zip() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("dxvk-2.5");
        fs::create_dir_all(src.join("x64")).unwrap();
        fs::write(src.join("x64/d3d11.dll"), "MZ").unwrap();
        let zip = t.path().join("dxvk.zip");
        let st = Command::new("/usr/bin/ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(&src)
            .arg(&zip)
            .status()
            .unwrap();
        assert!(st.success());
        let home = t.path().join("home");
        let s = settings(&home);
        let mut reg = RuntimeRegistry::load(&home).unwrap();
        let c = install_component(
            "dxvk",
            zip.to_str().unwrap(),
            None,
            &s,
            &mut reg,
            &mut |_| {},
        )
        .unwrap();
        assert!(c.dir64().unwrap().join("d3d11.dll").is_file());
    }
}
