//! New bottles with the common Windows dependencies already installed.
//!
//! Installing Microsoft's redistributables takes minutes, so it is done once
//! per runtime into a hidden "base bottle" (`<bottles>/.base/<key>`), and
//! each new bottle is an APFS clone of it. A base is rebuilt when its runtime
//! or the component list changes. Wine Mono and Gecko come with the runtime;
//! Microsoft's packages are downloaded from Microsoft, only after the user
//! accepts its license terms. If a base cannot be built, the bottle is still
//! created, without them, and the caller gets a warning saying why.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::bottle::{Bottle, WineArch, FLAG_AUTO_GRAPHICS, SECTION_BOTTLE};
use crate::error::{Error, IoContext, Result};
use crate::install::{Installer, Progress};
use crate::launcher::{new_bottle_id_now, Launcher};
use crate::lock::{BottleLock, LOCK_FILE};
use crate::recipe::{Catalog, Recipe};
use crate::runtime::WineRuntime;
use crate::settings::Settings;
use crate::store::{clone_tree, BottleStore};
use crate::template::{self, Template};

/// Holds the base bottles inside the primary bottle root (same volume, so
/// clones are cheap; hidden from the bottle list by its leading dot).
pub const BASE_DIR: &str = ".base";

/// Bump to rebuild every base after changing what goes into one.
const BASE_REVISION: u32 = 3;
const BASE_STAMP: &str = "BaseStamp";

/// Where Microsoft publishes the terms the user accepts.
pub const VC_TERMS_URL: &str = "https://visualstudio.microsoft.com/license-terms/vs2022-cruntime/";
pub const DOTNET_TERMS_URL: &str = "https://dotnet.microsoft.com/dotnet_library_license.htm";

const VC_STEP_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const DOTNET_STEP_TIMEOUT: Duration = Duration::from_secs(40 * 60);
/// How long to wait for another process that is building a base.
const BUILD_WAIT: Duration = Duration::from_secs(60 * 60);

const LICENSES: &str = "Licenses";
const MICROSOFT: &str = "Microsoft";

/// Whether the user has accepted Microsoft's redistributable terms.
pub fn terms_accepted(settings: &Settings) -> bool {
    settings.file.get_bool(LICENSES, MICROSOFT).unwrap_or(false)
}

/// Records that the user accepted Microsoft's redistributable terms.
pub fn accept_terms(settings: &Settings) -> Result<()> {
    // Re-read so settings changed since `settings` was loaded are kept.
    let mut s = Settings::load(&settings.user_dir)?;
    s.file.set(LICENSES, MICROSOFT, "yes");
    s.save()
}

/// What to install besides what the runtime ships.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Dependencies {
    /// Visual C++ 2015-2022, x86 and (in 64-bit bottles) x64. Set only if the
    /// user accepted Microsoft's terms.
    pub visual_cpp: bool,
    /// .NET Framework 4.8. Off by default: it is slow to install and turns
    /// Wine Mono off for the whole bottle. Needs `visual_cpp`.
    pub dotnet48: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct NewBottle<'a> {
    pub name: &'a str,
    pub template: &'a Template,
    pub runtime: Option<&'a str>,
    pub description: Option<&'a str>,
}

#[derive(Debug)]
pub struct Created {
    pub bottle: Bottle,
    /// Recipes the bottle came with.
    pub installed: Vec<String>,
    /// Why something asked for is missing.
    pub warnings: Vec<String>,
}

/// Creates a bottle with `deps`, falling back to a plain bottle (with a
/// warning) when they cannot be installed.
pub fn create_bottle(
    launcher: &Launcher,
    catalog: &Catalog,
    new: &NewBottle,
    deps: Dependencies,
    progress: &mut dyn FnMut(Progress),
) -> Result<Created> {
    // Fail on a bad request before spending minutes on a base.
    BottleStore::validate_name(new.name)?;
    if launcher.store.exists(new.name) {
        return Err(Error::BottleExists(new.name.to_string()));
    }
    let runtime = launcher.runtime_for_new(new.template, new.runtime)?;

    let mut warnings = Vec::new();
    let mut warn = |progress: &mut dyn FnMut(Progress), m: String| {
        progress(Progress::Warning(m.clone()));
        warnings.push(m);
    };
    // Richest first; drop .NET before giving up on Visual C++.
    let mut attempts = Vec::new();
    if deps.visual_cpp {
        if deps.dotnet48 {
            attempts.push(true);
        }
        attempts.push(false);
    }
    for dotnet48 in attempts {
        match from_base(launcher, catalog, new, &runtime, dotnet48, progress) {
            Ok((bottle, installed)) => {
                return Ok(Created {
                    bottle,
                    installed,
                    warnings,
                })
            }
            Err(e) => {
                let what = if dotnet48 {
                    ".NET Framework 4.8"
                } else {
                    "Visual C++"
                };
                warn(
                    progress,
                    format!("could not prepare {what} for new bottles: {e}"),
                );
            }
        }
    }
    if deps.visual_cpp {
        warn(
            progress,
            "creating the bottle without Microsoft's packages; add them later with Install Software (vcrun2022, vcrun2022-x86)".into(),
        );
    }
    let bottle = launcher.create_bottle(
        new.name,
        new.template,
        Some(&runtime.name),
        new.description,
        None,
    )?;
    Ok(Created {
        bottle,
        installed: Vec::new(),
        warnings,
    })
}

fn components(catalog: &Catalog, arch: WineArch, dotnet48: bool) -> Result<Vec<Recipe>> {
    let mut ids = vec!["vcrun2022-x86"];
    if arch == WineArch::Win64 {
        ids.push("vcrun2022");
    }
    if dotnet48 {
        // 4.0 first: it puts the native mscoree.dll in place, which 4.8 needs.
        ids.push("dotnet40");
        ids.push("dotnet48");
    }
    ids.iter()
        .map(|id| {
            let r = catalog
                .get(id)
                .ok_or_else(|| Error::Unsupported(format!("there is no '{id}' recipe")))?;
            if r.untrusted {
                return Err(Error::Unsupported(format!(
                    "recipe '{id}' was replaced by an unverified one"
                )));
            }
            Ok(r.clone())
        })
        .collect()
}

/// Makes sure the base for this runtime is current, then clones it.
fn from_base(
    launcher: &Launcher,
    catalog: &Catalog,
    new: &NewBottle,
    runtime: &WineRuntime,
    dotnet48: bool,
    progress: &mut dyn FnMut(Progress),
) -> Result<(Bottle, Vec<String>)> {
    let arch = new.template.arch;
    let recipes = components(catalog, arch, dotnet48)?;
    let ids: Vec<String> = recipes.iter().map(|r| r.id.clone()).collect();
    let root = launcher.store.primary_root().join(BASE_DIR);
    fs::create_dir_all(&root).at(&root)?;
    let store = BottleStore::new(vec![root.clone()]);
    let base_launcher = Launcher::new(launcher.settings, &store, launcher.runtimes);
    // Held until the clone is done, so a rebuild cannot pull the base away.
    let _lock = BottleLock::acquire_within(&root, BUILD_WAIT)?;

    let mut key: String = runtime
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    key.push('-');
    key.push_str(arch.as_str());
    if dotnet48 {
        key.push_str("-dotnet48");
    }
    let base = root.join(&key);
    let stamp = format!("{BASE_REVISION} {} {}", ids.join("+"), runtime.stamp());
    let current = store
        .open(Some(&key))
        .is_ok_and(|b| b.config.get(SECTION_BOTTLE, BASE_STAMP) == Some(stamp.as_str()));
    if !current {
        progress(Progress::Step(format!(
            "Preparing Windows dependencies for runtime '{}' (first time only; this takes several minutes)",
            runtime.name
        )));
        build(
            &base_launcher,
            catalog,
            &key,
            runtime,
            arch,
            &recipes,
            &stamp,
            progress,
        )?;
    }

    progress(Progress::Step(format!("Creating bottle '{}'", new.name)));
    let dest = launcher.store.create_dir(new.name)?;
    let result = clone_base(launcher, new, runtime, &base, &dest);
    if result.is_err() {
        let _ = launcher.shut_down(new.name, true);
        let _ = fs::remove_dir_all(&dest);
    }
    Ok((result?, ids))
}

/// Builds `<key>` under a temporary name and renames it into place, so a
/// half-built base is never cloned.
#[allow(clippy::too_many_arguments)]
fn build(
    launcher: &Launcher,
    catalog: &Catalog,
    key: &str,
    runtime: &WineRuntime,
    arch: WineArch,
    recipes: &[Recipe],
    stamp: &str,
    progress: &mut dyn FnMut(Progress),
) -> Result<()> {
    let root = launcher.store.primary_root();
    let temp_name = format!("{key}.building");
    let temp = root.join(&temp_name);
    let done = root.join(key);
    // Left over from an interrupted build, or out of date.
    for old in [&temp, &done] {
        if old.exists() {
            fs::remove_dir_all(old).at(old)?;
        }
    }
    let template = template::find(match arch {
        WineArch::Win64 => "win10_64",
        WineArch::Win32 => "win10",
    })?;
    let timeout = if recipes.iter().any(|r| r.id == "dotnet48") {
        DOTNET_STEP_TIMEOUT
    } else {
        VC_STEP_TIMEOUT
    };
    launcher.create_prefix(&temp_name, template, Some(&runtime.name), None, None)?;
    let built = (|| {
        let mut b = launcher.store.open(Some(&temp_name))?;
        // Installers must not pull graphics add-ons into the base.
        b.set_flag(FLAG_AUTO_GRAPHICS, Some(false));
        b.save()?;
        let installer = Installer {
            launcher,
            catalog,
            step_timeout: Some(timeout),
        };
        installer.install_components(&temp_name, recipes, progress)?;
        launcher.shut_down(&temp_name, false)?;
        let mut b = launcher.store.open(Some(&temp_name))?;
        b.set_bottle_value(BASE_STAMP, stamp);
        b.save()
    })();
    // Nothing may still be writing when the directory moves or goes.
    let _ = launcher.shut_down(&temp_name, true);
    let result = built.and_then(|()| fs::rename(&temp, &done).at(&temp));
    if result.is_err() {
        let _ = fs::remove_dir_all(&temp);
    }
    result
}

fn clone_base(
    launcher: &Launcher,
    new: &NewBottle,
    runtime: &WineRuntime,
    base: &Path,
    dest: &Path,
) -> Result<Bottle> {
    clone_tree(base, dest)?;
    let _ = fs::remove_file(dest.join(LOCK_FILE));
    let _ = fs::remove_dir_all(dest.join("desktopdata"));
    let mut b = Bottle::open(new.name, dest)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    b.config.remove(SECTION_BOTTLE, BASE_STAMP);
    b.set_bottle_value("BottleID", &new_bottle_id_now());
    b.set_bottle_value("Created", &now.to_string());
    b.set_bottle_value("Template", new.template.id);
    b.set_bottle_value("WindowsVersion", new.template.windows_version);
    b.set_bottle_value("Runtime", &runtime.name);
    b.set_flag(FLAG_AUTO_GRAPHICS, Some(true));
    if let Some(d) = new.description {
        b.set_bottle_value("Description", d);
    }
    b.save()?;
    if !matches!(new.template.id, "win10_64" | "win10") {
        launcher.set_windows_version(new.name, new.template.windows_version)?;
    }
    b.reload()?;
    launcher.run_create_hooks(&b, new.template);
    Ok(b)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::bottle::SECTION_RECIPES;
    use crate::install::url_key;
    use crate::runtime::testutil::fake_runtime;
    use crate::runtime::RuntimeRegistry;
    use std::os::unix::fs::PermissionsExt;

    struct Env {
        t: tempfile::TempDir,
        settings: Settings,
        store: BottleStore,
        runtimes: RuntimeRegistry,
        catalog: Catalog,
    }

    /// A runtime whose `wine` logs each call, makes a minimal prefix for
    /// `wineboot` and "installs" redistributables. An installer fails while
    /// a file named `fail-<installer>` exists. Downloads are already cached.
    fn setup() -> Env {
        let t = tempfile::tempdir().unwrap();
        let user = t.path().join("home");
        let rt = t.path().join("rt");
        fake_runtime(
            &rt,
            &["wine", "wineserver"],
            &["wined3d.so"],
            &["share/wine/mono/wine-mono-1", "share/wine/gecko/x86"],
        );
        let dir = t.path().display();
        let wine = rt.join("bin/wine");
        fs::write(
            &wine,
            format!(
                "#!/bin/sh\n\
echo \"$WINEDLLOVERRIDES|$*\" >> '{dir}/wine.log'\n\
case \"$1\" in\n\
wineboot) mkdir -p \"$WINEPREFIX/drive_c/windows/system32\" \"$WINEPREFIX/dosdevices\"\n\
  for d in msvcp140 vcruntime140_1; do echo 'Wine builtin DLL' > \"$WINEPREFIX/drive_c/windows/system32/$d.dll\"; done\n\
  ln -s ../drive_c \"$WINEPREFIX/dosdevices/c:\"\n\
  echo 'WINE REGISTRY Version 2' > \"$WINEPREFIX/system.reg\";;\n\
*.exe) n=$(basename \"$1\"); [ -e '{dir}'/fail-\"$n\" ] && exit 1\n\
  d=\"$WINEPREFIX/drive_c/windows/system32\"\n\
  [ -e \"$d/msvcp140.dll\" ] || echo native > \"$d/msvcp140.dll\"\n\
  : > \"$WINEPREFIX/drive_c/windows/$n.installed\";;\n\
esac\nexit 0\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&wine, fs::Permissions::from_mode(0o755)).unwrap();
        let mut runtimes = RuntimeRegistry::load(&user).unwrap();
        runtimes.set_discovery(false);
        runtimes.add("rt", &rt).unwrap();
        let settings = Settings::load(&user).unwrap();
        let catalog = Catalog::load(&user);
        for id in ["vcrun2022", "vcrun2022-x86"] {
            let spec = catalog.get(id).unwrap().installer.clone().unwrap();
            let cached = settings
                .cache_dir()
                .join("downloads")
                .join(url_key(spec.url.as_deref().unwrap()));
            fs::create_dir_all(&cached).unwrap();
            fs::write(cached.join(spec.file_name.unwrap()), "stub").unwrap();
        }
        let store = BottleStore::new(settings.bottle_roots());
        Env {
            t,
            settings,
            store,
            runtimes,
            catalog,
        }
    }

    impl Env {
        fn create(&self, name: &str, template: &str, visual_cpp: bool) -> Result<Created> {
            let launcher = Launcher::new(&self.settings, &self.store, &self.runtimes);
            create_bottle(
                &launcher,
                &self.catalog,
                &NewBottle {
                    name,
                    template: template::find(template).unwrap(),
                    runtime: Some("rt"),
                    description: Some("games"),
                },
                Dependencies {
                    visual_cpp,
                    dotnet48: false,
                },
                &mut |_| {},
            )
        }

        /// How many logged Wine calls contain `needle`.
        fn calls(&self, needle: &str) -> usize {
            fs::read_to_string(self.t.path().join("wine.log"))
                .unwrap_or_default()
                .lines()
                .filter(|l| l.contains(needle))
                .count()
        }

        fn base(&self) -> PathBuf {
            self.store.primary_root().join(BASE_DIR)
        }
    }

    fn installed(b: &Bottle, file: &str) -> bool {
        b.drive_c()
            .join("windows")
            .join(format!("{file}.installed"))
            .is_file()
    }

    #[test]
    fn base_is_built_once_and_cloned() {
        let e = setup();
        let one = e.create("one", "win10_64", true).unwrap();
        let two = e.create("two", "win7_64", true).unwrap();
        assert!(one.warnings.is_empty(), "{:?}", one.warnings);
        assert_eq!(one.installed, ["vcrun2022-x86", "vcrun2022"]);
        assert_eq!((e.calls("|wineboot"), e.calls("vc_redist")), (1, 2));
        // Mono and Gecko ship with the runtime, so neither is turned off.
        assert_eq!(e.calls("mscoree"), 0);
        for b in [&one.bottle, &two.bottle] {
            assert!(installed(b, "vc_redist.x64.exe") && installed(b, "vc_redist.x86.exe"));
            assert!(b.config.get(SECTION_RECIPES, "vcrun2022").is_some());
            assert!(b.config.get(SECTION_BOTTLE, BASE_STAMP).is_none());
            assert_eq!(b.flag(FLAG_AUTO_GRAPHICS), Some(true));
            assert_eq!(b.description(), Some("games"));
            let c = b.path.join("dosdevices/c:");
            assert!(fs::symlink_metadata(c).unwrap().is_symlink());
        }
        assert_ne!(one.bottle.bottle_id(), two.bottle.bottle_id());
        assert_eq!(two.bottle.windows_version(), Some("win7"));
        assert_eq!(e.calls("winecfg -v win7"), 1);
        // The base is not one of the user's bottles.
        let names: Vec<String> = e
            .store
            .list()
            .unwrap()
            .into_iter()
            .map(|b| b.name)
            .collect();
        assert_eq!(names, ["one", "two"]);
    }

    #[test]
    fn microsofts_dlls_replace_wines_and_are_preferred() {
        let e = setup();
        let b = e.create("one", "win10_64", true).unwrap().bottle;
        let system32 = b.drive_c().join("windows/system32");
        let read = |f: &str| fs::read_to_string(system32.join(f)).unwrap();
        assert_eq!(read("msvcp140.dll"), "native\n");
        // One the installer did not ship is Wine's again.
        assert_eq!(read("vcruntime140_1.dll"), "Wine builtin DLL\n");
        assert_eq!(fs::read_dir(&system32).unwrap().count(), 2);
        assert!(b
            .dll_overrides()
            .contains(&("msvcp140".into(), "native,builtin".into())));
    }

    #[test]
    fn a_changed_runtime_rebuilds_the_base() {
        let e = setup();
        e.create("one", "win10_64", true).unwrap();
        let server = e.t.path().join("rt/bin/wineserver");
        fs::File::options()
            .write(true)
            .open(server)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1))
            .unwrap();
        e.create("two", "win10_64", true).unwrap();
        assert_eq!(e.calls("|wineboot"), 2);
    }

    #[test]
    fn a_failed_base_still_gives_a_bottle_and_is_retried() {
        let e = setup();
        let fail = e.t.path().join("fail-vc_redist.x64.exe");
        fs::write(&fail, "").unwrap();
        let made = e.create("one", "win10_64", true).unwrap();
        assert!(made.installed.is_empty());
        assert!(
            made.warnings[0].contains("Visual C++"),
            "{:?}",
            made.warnings
        );
        assert!(!installed(&made.bottle, "vc_redist.x86.exe"));
        // Nothing half-built is left to be cloned later.
        let left: Vec<_> = fs::read_dir(e.base())
            .unwrap()
            .map(|d| d.unwrap().file_name())
            .filter(|n| n != LOCK_FILE)
            .collect();
        assert!(left.is_empty(), "{left:?}");

        fs::remove_file(&fail).unwrap();
        let made = e.create("two", "win10_64", true).unwrap();
        assert!(made.warnings.is_empty() && installed(&made.bottle, "vc_redist.x64.exe"));
    }

    #[test]
    fn nothing_of_microsofts_is_installed_without_acceptance() {
        let e = setup();
        let made = e.create("one", "win10_64", false).unwrap();
        assert!(made.installed.is_empty() && made.warnings.is_empty());
        assert_eq!(e.calls("vc_redist"), 0);
        assert!(!Path::new(&e.base()).exists());

        assert!(!terms_accepted(&e.settings));
        accept_terms(&e.settings).unwrap();
        assert!(terms_accepted(
            &Settings::load(&e.settings.user_dir).unwrap()
        ));
    }

    #[test]
    fn win32_bases_hold_only_the_x86_runtime() {
        let e = setup();
        let c = |arch| -> Vec<String> {
            components(&e.catalog, arch, true)
                .unwrap()
                .into_iter()
                .map(|r| r.id)
                .collect()
        };
        assert_eq!(
            c(WineArch::Win32),
            ["vcrun2022-x86", "dotnet40", "dotnet48"]
        );
        assert_eq!(
            c(WineArch::Win64),
            ["vcrun2022-x86", "vcrun2022", "dotnet40", "dotnet48"]
        );
    }

    #[test]
    fn a_runtime_without_mono_does_not_stop_at_its_download_prompt() {
        let e = setup();
        fs::remove_dir_all(e.t.path().join("rt/share/wine/mono")).unwrap();
        e.create("one", "win10_64", false).unwrap();
        assert_eq!(e.calls("mscoree=|wineboot"), 1);
    }

    #[test]
    fn a_taken_name_is_refused_before_building() {
        let e = setup();
        e.create("one", "win10_64", false).unwrap();
        assert!(matches!(
            e.create("one", "win10_64", true),
            Err(Error::BottleExists(_))
        ));
        assert!(!e.base().exists());
    }
}
