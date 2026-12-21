//! New bottles with the Windows packages games need already installed.
//!
//! Installing packages such as Visual C++ or .NET takes minutes, so it is done
//! once per combination into a hidden "base bottle" (`<bottles>/.base/<key>`),
//! and each new bottle is an APFS clone of it. Three things keep that cheap:
//!
//! * a base is built **on top of the closest base already saved** (one whose
//!   packages are a subset of what is asked for), so adding one option
//!   installs only that option instead of starting again;
//! * all the installers are fetched at the same time, reusing copies already
//!   on this Mac when their checksum matches (see [`crate::local`]);
//! * if one package fails, only the options that need it are dropped and the
//!   rest are kept.
//!
//! Wine Mono and Gecko come with the runtime. Microsoft's packages are
//! downloaded from Microsoft, only after the user accepts its license terms.
//! If nothing can be built, the bottle is still created, without the extras,
//! and the caller gets a warning saying why.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::bottle::{Bottle, WineArch, FLAG_AUTO_GRAPHICS, SECTION_BOTTLE};
use crate::error::{Error, IoContext, Result};
use crate::install::{cached_path, Installer, Progress};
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
const BASE_REVISION: u32 = 4;
const BASE_STAMP: &str = "BaseStamp";
const BASE_COMPONENTS: &str = "BaseComponents";

/// Where each vendor publishes the terms the user accepts.
pub const VC_TERMS_URL: &str = "https://visualstudio.microsoft.com/license-terms/vs2022-cruntime/";
pub const DOTNET_TERMS_URL: &str = "https://dotnet.microsoft.com/dotnet_library_license.htm";
pub const DIRECTX_TERMS_URL: &str = "https://www.microsoft.com/download/details.aspx?id=8109";
pub const XNA_TERMS_URL: &str = "https://www.microsoft.com/download/details.aspx?id=20914";
pub const OPENAL_URL: &str = "https://www.openal.org/";

const PACKAGE_STEP_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const DOTNET_STEP_TIMEOUT: Duration = Duration::from_secs(40 * 60);
/// How long to wait for another process that is building a base.
const BUILD_WAIT: Duration = Duration::from_secs(60 * 60);

const LICENSES: &str = "Licenses";
const MICROSOFT: &str = "Microsoft";
const NEW_BOTTLE: &str = "NewBottle";
const OPTIONS_KEY: &str = "Options";

/// One thing a new bottle can come with.
#[derive(Debug)]
pub struct BottleOption {
    /// Short name used on the command line and in settings.
    pub id: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    /// Recipes installed in every bottle.
    pub recipes: &'static [&'static str],
    /// Extra recipes (the 64-bit builds) installed in 64-bit bottles.
    pub recipes_64: &'static [&'static str],
    /// Needs the user to have accepted Microsoft's terms.
    pub microsoft: bool,
    pub terms_url: &'static str,
    /// In the "recommended for games" set.
    pub recommended: bool,
}

/// Every option, in the order they are installed: Visual C++ first, .NET
/// before the packages that use it.
pub const OPTIONS: &[BottleOption] = &[
    BottleOption {
        id: "vc2015",
        label: "Visual C++ 2015–2022",
        hint: "Most games made since 2015",
        recipes: &["vcrun2022-x86"],
        recipes_64: &["vcrun2022"],
        microsoft: true,
        terms_url: VC_TERMS_URL,
        recommended: true,
    },
    BottleOption {
        id: "vc2010",
        label: "Visual C++ 2010",
        hint: "Games from about 2010 to 2014",
        recipes: &["vcrun2010"],
        recipes_64: &["vcrun2010-x64"],
        microsoft: true,
        terms_url: VC_TERMS_URL,
        recommended: true,
    },
    BottleOption {
        id: "vc2008",
        label: "Visual C++ 2008",
        hint: "Games from about 2008 to 2010",
        recipes: &["vcrun2008"],
        recipes_64: &["vcrun2008-x64"],
        microsoft: true,
        terms_url: VC_TERMS_URL,
        recommended: true,
    },
    BottleOption {
        id: "dotnet40",
        label: ".NET Framework 4.0",
        hint: "Turns Wine Mono off in this bottle",
        recipes: &["dotnet40"],
        recipes_64: &[],
        microsoft: true,
        terms_url: DOTNET_TERMS_URL,
        recommended: false,
    },
    BottleOption {
        id: "dotnet48",
        label: ".NET Framework 4.8",
        hint: "Includes 4.0. Slow to install; turns Wine Mono off",
        recipes: &["dotnet48"],
        recipes_64: &[],
        microsoft: true,
        terms_url: DOTNET_TERMS_URL,
        recommended: false,
    },
    BottleOption {
        id: "directx9",
        label: "DirectX 9–11 extras",
        hint: "D3DX, XAudio and XInput for older games",
        recipes: &["directx9"],
        recipes_64: &[],
        microsoft: true,
        terms_url: DIRECTX_TERMS_URL,
        recommended: true,
    },
    BottleOption {
        id: "xna40",
        label: "XNA Framework 4.0",
        hint: "Indie games from 2010 to 2014; includes .NET 4.0",
        recipes: &["xna40"],
        recipes_64: &[],
        microsoft: true,
        terms_url: XNA_TERMS_URL,
        recommended: false,
    },
    BottleOption {
        id: "openal",
        label: "OpenAL",
        hint: "3D audio library many games use",
        recipes: &["openal"],
        recipes_64: &[],
        microsoft: false,
        terms_url: OPENAL_URL,
        recommended: true,
    },
];

/// The option called `id`.
pub fn option(id: &str) -> Option<&'static BottleOption> {
    OPTIONS.iter().find(|o| o.id == id)
}

/// The options in the "recommended for games" set.
pub fn recommended() -> Vec<String> {
    OPTIONS
        .iter()
        .filter(|o| o.recommended)
        .map(|o| o.id.to_string())
        .collect()
}

/// Known options from `ids`, once each, in install order.
pub fn ordered(ids: &[String]) -> Vec<String> {
    OPTIONS
        .iter()
        .filter(|o| ids.iter().any(|i| i == o.id))
        .map(|o| o.id.to_string())
        .collect()
}

/// Parses `vc2015,openal`, where `recommended`, `all` and `none` stand for
/// sets of options.
pub fn parse_options(list: &str) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for tok in list
        .split([',', ' ', ';'])
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        match tok.to_ascii_lowercase().as_str() {
            "recommended" => ids.extend(recommended()),
            "all" => ids.extend(OPTIONS.iter().map(|o| o.id.to_string())),
            "none" => {}
            id if option(id).is_some() => ids.push(id.to_string()),
            _ => {
                return Err(Error::Unsupported(format!(
                    "unknown option '{tok}'; choose from {}, recommended, all or none",
                    OPTIONS.iter().map(|o| o.id).collect::<Vec<_>>().join(", ")
                )))
            }
        }
    }
    Ok(ordered(&ids))
}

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

/// The options chosen for the last new bottle, if any were saved.
pub fn saved_selection(settings: &Settings) -> Option<Vec<String>> {
    parse_options(settings.file.get(NEW_BOTTLE, OPTIONS_KEY)?).ok()
}

/// Remembers the chosen options as the default for the next new bottle.
pub fn save_selection(settings: &Settings, options: &[String]) -> Result<()> {
    let mut s = Settings::load(&settings.user_dir)?;
    let value = if options.is_empty() {
        "none".to_string()
    } else {
        options.join(",")
    };
    s.file.set(NEW_BOTTLE, OPTIONS_KEY, &value);
    s.save()
}

/// What to install besides what the runtime ships.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dependencies {
    /// Ids from [`OPTIONS`].
    pub options: Vec<String>,
}

impl Dependencies {
    pub fn none() -> Self {
        Self::default()
    }

    /// Visual C++ 2015-2022, the default for a user who accepted the terms.
    pub fn visual_cpp() -> Self {
        Self::from_ids(&["vc2015".to_string()])
    }

    pub fn from_ids(ids: &[String]) -> Self {
        Dependencies {
            options: ordered(ids),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.options.is_empty()
    }

    /// Whether any chosen option needs Microsoft's terms accepted.
    pub fn needs_terms(&self) -> bool {
        self.options
            .iter()
            .filter_map(|o| option(o))
            .any(|o| o.microsoft)
    }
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

/// How much work creating a bottle with some options will be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    /// No extras: Wine just sets up a plain bottle.
    Plain,
    /// A saved base has exactly this: the bottle is a copy, in about a second.
    Ready,
    /// A saved base has part of it; only `add` more packages are installed.
    Extend { add: usize },
    /// Nothing saved matches: `count` packages are downloaded and installed.
    Build { count: usize },
}

/// A package that failed while a base was being built.
struct BuildFailure {
    /// The recipe that failed, when it was one of them.
    recipe: Option<String>,
    error: Error,
}

impl From<Error> for BuildFailure {
    fn from(error: Error) -> Self {
        BuildFailure {
            recipe: None,
            error,
        }
    }
}

/// The recipes `options` need, in install order, with each one's own
/// dependencies first and nothing twice.
pub fn plan(catalog: &Catalog, arch: WineArch, options: &[String]) -> Result<Vec<Recipe>> {
    let mut out: Vec<Recipe> = Vec::new();
    for o in OPTIONS.iter().filter(|o| options.iter().any(|w| w == o.id)) {
        let mut ids: Vec<&str> = o.recipes.to_vec();
        if arch == WineArch::Win64 {
            ids.extend(o.recipes_64);
        }
        for id in ids {
            let chain = catalog
                .resolve(id)
                .map_err(|_| Error::Unsupported(format!("there is no '{id}' recipe")))?;
            for r in chain {
                if r.untrusted {
                    return Err(Error::Unsupported(format!(
                        "recipe '{}' was replaced by an unverified one",
                        r.id
                    )));
                }
                if !out.iter().any(|p| p.id == r.id) {
                    out.push(r);
                }
            }
        }
    }
    Ok(out)
}

/// Creates a bottle with `deps`, falling back to what can be installed (with
/// a warning for what cannot), down to a plain bottle.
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
    let arch = new.template.arch;

    let mut warnings = Vec::new();
    let mut wanted = ordered(&deps.options);
    let asked = !wanted.is_empty();
    while !wanted.is_empty() {
        match from_base(launcher, catalog, new, &runtime, &wanted, progress) {
            Ok((bottle, installed)) => {
                return Ok(Created {
                    bottle,
                    installed,
                    warnings,
                })
            }
            Err(f) => {
                // Drop only the options that need the package that failed.
                let dropped = options_needing(catalog, arch, &wanted, f.recipe.as_deref());
                let names: Vec<&str> = dropped
                    .iter()
                    .filter_map(|id| option(id))
                    .map(|o| o.label)
                    .collect();
                let m = format!("could not prepare {}: {}", names.join(", "), f.error);
                progress(Progress::Warning(m.clone()));
                warnings.push(m);
                wanted.retain(|w| !dropped.contains(w));
            }
        }
    }
    if asked {
        let m =
            "creating the bottle without the extra packages; add them later with Install Software"
                .to_string();
        progress(Progress::Warning(m.clone()));
        warnings.push(m);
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

/// The options among `wanted` whose packages include `recipe` (all of them
/// when the failure was not a package).
fn options_needing(
    catalog: &Catalog,
    arch: WineArch,
    wanted: &[String],
    recipe: Option<&str>,
) -> Vec<String> {
    let Some(recipe) = recipe else {
        return wanted.to_vec();
    };
    let hit: Vec<String> = wanted
        .iter()
        .filter(|w| {
            plan(catalog, arch, std::slice::from_ref(w))
                .is_ok_and(|p| p.iter().any(|r| r.id == recipe))
        })
        .cloned()
        .collect();
    if hit.is_empty() {
        wanted.to_vec()
    } else {
        hit
    }
}

/// How much work a bottle with `options` would be right now.
pub fn readiness(
    launcher: &Launcher,
    catalog: &Catalog,
    template: &Template,
    runtime: Option<&str>,
    options: &[String],
) -> Result<Readiness> {
    let options = ordered(options);
    if options.is_empty() {
        return Ok(Readiness::Plain);
    }
    let runtime = launcher.runtime_for_new(template, runtime)?;
    let recipes = plan(catalog, template.arch, &options)?;
    let ids: Vec<String> = recipes.iter().map(|r| r.id.clone()).collect();
    let root = launcher.store.primary_root().join(BASE_DIR);
    let store = BottleStore::new(vec![root]);
    let bases = existing_bases(&store, &base_stamp(&runtime, template.arch));
    Ok(match pick_base(&bases, &ids) {
        (Some(_), _) => Readiness::Ready,
        (None, Some(seed)) => Readiness::Extend {
            add: ids.len() - seed.components.len(),
        },
        (None, None) => Readiness::Build { count: ids.len() },
    })
}

/// Whether every installer `option` needs is already in the app's cache.
pub fn option_downloaded(
    settings: &Settings,
    catalog: &Catalog,
    arch: WineArch,
    option: &str,
) -> bool {
    let Ok(recipes) = plan(catalog, arch, &[option.to_string()]) else {
        return false;
    };
    let cache = settings.cache_dir();
    recipes.iter().all(|r| {
        r.installer.as_ref().is_none_or(|i| {
            i.url.as_deref().is_some_and(|u| {
                cached_path(u, i.sha256.as_deref(), i.file_name.as_deref(), &cache).is_some()
            })
        })
    })
}

fn timeout_for(recipe: &str) -> Duration {
    if recipe.starts_with("dotnet") || recipe.starts_with("xna") {
        DOTNET_STEP_TIMEOUT
    } else {
        PACKAGE_STEP_TIMEOUT
    }
}

/// What a saved base was built for: the runtime and the layout of the base.
fn base_stamp(runtime: &WineRuntime, arch: WineArch) -> String {
    format!("{BASE_REVISION} {} {}", arch.as_str(), runtime.stamp())
}

/// The folder name of the base holding exactly `ids`.
fn base_key(runtime: &WineRuntime, arch: WineArch, ids: &[String]) -> String {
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
    let digest = Sha256::digest(ids.join(",").as_bytes());
    key.push('-');
    for b in digest.iter().take(4) {
        key.push_str(&format!("{b:02x}"));
    }
    key
}

/// A saved base and the packages it holds.
struct SavedBase {
    name: String,
    components: BTreeSet<String>,
}

/// The finished bases built for `stamp`.
fn existing_bases(store: &BottleStore, stamp: &str) -> Vec<SavedBase> {
    store
        .list()
        .unwrap_or_default()
        .into_iter()
        .filter(|b| !b.name.ends_with(".building"))
        .filter(|b| b.config.get(SECTION_BOTTLE, BASE_STAMP) == Some(stamp))
        .map(|b| SavedBase {
            components: b
                .config
                .get(SECTION_BOTTLE, BASE_COMPONENTS)
                .unwrap_or_default()
                .split(',')
                .filter(|c| !c.is_empty())
                .map(str::to_string)
                .collect(),
            name: b.name,
        })
        .collect()
}

/// The base holding exactly `want`, else the one holding the most of it
/// (and nothing else) to build on.
fn pick_base<'a>(
    bases: &'a [SavedBase],
    want: &[String],
) -> (Option<&'a SavedBase>, Option<&'a SavedBase>) {
    let want: BTreeSet<String> = want.iter().cloned().collect();
    let exact = bases.iter().find(|b| b.components == want);
    let seed = bases
        .iter()
        .filter(|b| !b.components.is_empty() && b.components.is_subset(&want))
        .max_by_key(|b| b.components.len());
    (exact, seed)
}

/// Makes sure a base with `options` exists for this runtime, then clones it.
fn from_base(
    launcher: &Launcher,
    catalog: &Catalog,
    new: &NewBottle,
    runtime: &WineRuntime,
    options: &[String],
    progress: &mut dyn FnMut(Progress),
) -> std::result::Result<(Bottle, Vec<String>), BuildFailure> {
    let arch = new.template.arch;
    let recipes = plan(catalog, arch, options)?;
    let ids: Vec<String> = recipes.iter().map(|r| r.id.clone()).collect();
    let root = launcher.store.primary_root().join(BASE_DIR);
    fs::create_dir_all(&root).at(&root)?;
    let store = BottleStore::new(vec![root.clone()]);
    let base_launcher = Launcher::new(launcher.settings, &store, launcher.runtimes);
    // Held until the clone is done, so a rebuild cannot pull the base away.
    let _lock = BottleLock::acquire_within(&root, BUILD_WAIT)?;

    let stamp = base_stamp(runtime, arch);
    let key = base_key(runtime, arch, &ids);
    let bases = existing_bases(&store, &stamp);
    let (exact, seed) = pick_base(&bases, &ids);
    let base_name = match exact {
        Some(b) => b.name.clone(),
        None => {
            match seed {
                Some(s) => progress(Progress::Step(format!(
                    "Building on a saved base: adding {} package(s) to what it already has",
                    ids.len() - s.components.len()
                ))),
                None => progress(Progress::Step(format!(
                    "Preparing Windows packages for runtime '{}' (first time only; this takes several minutes)",
                    runtime.name
                ))),
            }
            build(
                &base_launcher,
                catalog,
                &key,
                runtime,
                arch,
                &recipes,
                seed,
                &stamp,
                progress,
            )?;
            key.clone()
        }
    };
    prune(&store, runtime, &stamp, &base_name);

    progress(Progress::Step(format!("Creating bottle '{}'", new.name)));
    let dest = launcher.store.create_dir(new.name)?;
    let result = clone_base(launcher, new, runtime, &root.join(&base_name), &dest);
    if result.is_err() {
        let _ = launcher.shut_down(new.name, true);
        let _ = fs::remove_dir_all(&dest);
    }
    Ok((result?, ids))
}

/// Removes saved bases for this runtime that an older layout or an older
/// build of the runtime left behind; they can never be used again.
fn prune(store: &BottleStore, runtime: &WineRuntime, stamp: &str, keep: &str) {
    let Ok(bases) = store.list() else { return };
    for b in bases {
        if b.name == keep || b.name.ends_with(".building") {
            continue;
        }
        let theirs = b.config.get(SECTION_BOTTLE, BASE_STAMP);
        let this_revision = |s: &str| s.split(' ').next() == Some(&BASE_REVISION.to_string());
        let stale = match theirs {
            None => true,
            Some(t) if !this_revision(t) => true,
            // Same layout but another build of the same runtime.
            Some(t) => t != stamp && b.runtime_name() == Some(runtime.name.as_str()),
        };
        if stale {
            let _ = fs::remove_dir_all(&b.path);
        }
    }
}

/// Builds `<key>` under a temporary name and renames it into place, so a
/// half-built base is never cloned. With a `seed`, starts from a copy of it
/// and installs only what it lacks.
#[allow(clippy::too_many_arguments)]
fn build(
    launcher: &Launcher,
    catalog: &Catalog,
    key: &str,
    runtime: &WineRuntime,
    arch: WineArch,
    recipes: &[Recipe],
    seed: Option<&SavedBase>,
    stamp: &str,
    progress: &mut dyn FnMut(Progress),
) -> std::result::Result<(), BuildFailure> {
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
    let have: BTreeSet<&str> = seed
        .map(|s| s.components.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let todo: Vec<Recipe> = recipes
        .iter()
        .filter(|r| !have.contains(r.id.as_str()))
        .cloned()
        .collect();
    match seed {
        Some(s) => {
            clone_tree(&root.join(&s.name), &temp)?;
            let _ = fs::remove_file(temp.join(LOCK_FILE));
            let _ = fs::remove_dir_all(temp.join("desktopdata"));
        }
        None => {
            let template = template::find(match arch {
                WineArch::Win64 => "win10_64",
                WineArch::Win32 => "win10",
            })?;
            launcher.create_prefix(&temp_name, template, Some(&runtime.name), None, None)?;
        }
    }
    let built = (|| -> std::result::Result<(), BuildFailure> {
        let mut b = launcher.store.open(Some(&temp_name))?;
        // Installers must not pull graphics add-ons into the base.
        b.set_flag(FLAG_AUTO_GRAPHICS, Some(false));
        b.save()?;
        // Fetch everything at once; each step then finds its installer cached.
        Installer {
            launcher,
            catalog,
            step_timeout: None,
        }
        .prefetch(&todo, progress);
        for r in &todo {
            let installer = Installer {
                launcher,
                catalog,
                step_timeout: Some(timeout_for(&r.id)),
            };
            installer
                .install_components(&temp_name, std::slice::from_ref(r), progress)
                .map_err(|error| BuildFailure {
                    recipe: Some(r.id.clone()),
                    error,
                })?;
        }
        launcher.shut_down(&temp_name, false)?;
        let mut b = launcher.store.open(Some(&temp_name))?;
        b.set_bottle_value(BASE_STAMP, stamp);
        let ids: Vec<&str> = recipes.iter().map(|r| r.id.as_str()).collect();
        b.set_bottle_value(BASE_COMPONENTS, &ids.join(","));
        b.save()?;
        Ok(())
    })();
    // Nothing may still be writing when the directory moves or goes.
    let _ = launcher.shut_down(&temp_name, true);
    let result = built.and_then(|()| fs::rename(&temp, &done).at(&temp).map_err(Into::into));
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
    b.config.remove(SECTION_BOTTLE, BASE_COMPONENTS);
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
        // The real 2010 recipes pin a checksum a stub file cannot have.
        fs::create_dir_all(user.join("recipes")).unwrap();
        for (id, file) in [
            ("vcrun2010", "vcredist_2010_x86.exe"),
            ("vcrun2010-x64", "vcredist_2010_x64.exe"),
        ] {
            fs::write(
                user.join("recipes").join(format!("{id}.toml")),
                format!(
                    "id = \"{id}\"\nname = \"{id}\"\n[installer]\nurl = \"https://example.invalid/{file}\"\nfile_name = \"{file}\"\nargs = [\"/q\"]\n"
                ),
            )
            .unwrap();
        }
        let catalog = Catalog::load(&user);
        for id in ["vcrun2022", "vcrun2022-x86", "vcrun2010", "vcrun2010-x64"] {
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
        fn create(&self, name: &str, template: &str, options: &[&str]) -> Result<Created> {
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
                Dependencies::from_ids(&options.iter().map(|o| o.to_string()).collect::<Vec<_>>()),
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
        let one = e.create("one", "win10_64", &["vc2015"]).unwrap();
        let two = e.create("two", "win7_64", &["vc2015"]).unwrap();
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
        let b = e.create("one", "win10_64", &["vc2015"]).unwrap().bottle;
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
        e.create("one", "win10_64", &["vc2015"]).unwrap();
        let server = e.t.path().join("rt/bin/wineserver");
        fs::File::options()
            .write(true)
            .open(server)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1))
            .unwrap();
        e.create("two", "win10_64", &["vc2015"]).unwrap();
        assert_eq!(e.calls("|wineboot"), 2);
    }

    #[test]
    fn a_failed_base_still_gives_a_bottle_and_is_retried() {
        let e = setup();
        let fail = e.t.path().join("fail-vc_redist.x64.exe");
        fs::write(&fail, "").unwrap();
        let made = e.create("one", "win10_64", &["vc2015"]).unwrap();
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
        let made = e.create("two", "win10_64", &["vc2015"]).unwrap();
        assert!(made.warnings.is_empty() && installed(&made.bottle, "vc_redist.x64.exe"));
    }

    #[test]
    fn nothing_of_microsofts_is_installed_without_acceptance() {
        let e = setup();
        let made = e.create("one", "win10_64", &[]).unwrap();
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
    fn a_runtime_without_mono_does_not_stop_at_its_download_prompt() {
        let e = setup();
        fs::remove_dir_all(e.t.path().join("rt/share/wine/mono")).unwrap();
        e.create("one", "win10_64", &[]).unwrap();
        assert_eq!(e.calls("mscoree=|wineboot"), 1);
    }

    #[test]
    fn a_taken_name_is_refused_before_building() {
        let e = setup();
        e.create("one", "win10_64", &[]).unwrap();
        assert!(matches!(
            e.create("one", "win10_64", &["vc2015"]),
            Err(Error::BottleExists(_))
        ));
        assert!(!e.base().exists());
    }

    fn ids(recipes: Vec<Recipe>) -> Vec<String> {
        recipes.into_iter().map(|r| r.id).collect()
    }

    fn opts(list: &[&str]) -> Vec<String> {
        list.iter().map(|o| o.to_string()).collect()
    }

    #[test]
    fn options_install_in_order_with_their_dependencies_once() {
        let e = setup();
        let want = opts(&["xna40", "vc2010", "dotnet48"]);
        assert_eq!(
            ids(plan(&e.catalog, WineArch::Win64, &want).unwrap()),
            [
                "vcrun2010",
                "vcrun2010-x64",
                "vcrun2022-x86",
                "dotnet40",
                "dotnet48",
                "xna40"
            ]
        );
        // 32-bit bottles get no 64-bit packages.
        assert_eq!(
            ids(plan(&e.catalog, WineArch::Win32, &want).unwrap()),
            [
                "vcrun2010",
                "vcrun2022-x86",
                "dotnet40",
                "dotnet48",
                "xna40"
            ]
        );
        assert!(plan(&e.catalog, WineArch::Win64, &[]).unwrap().is_empty());
    }

    #[test]
    fn options_parse_and_every_one_has_a_recipe() {
        assert_eq!(parse_options("recommended").unwrap(), recommended());
        assert_eq!(parse_options("all").unwrap().len(), OPTIONS.len());
        assert!(parse_options("none").unwrap().is_empty());
        // Order and repeats do not matter.
        assert_eq!(
            parse_options("openal, vc2015 ;openal").unwrap(),
            ["vc2015", "openal"]
        );
        let e = parse_options("vc2015,nope").unwrap_err().to_string();
        assert!(e.contains("unknown option 'nope'"), "{e}");
        let catalog = Catalog::load(tempfile::tempdir().unwrap().path());
        for o in OPTIONS {
            for arch in [WineArch::Win32, WineArch::Win64] {
                assert!(
                    plan(&catalog, arch, &[o.id.to_string()]).is_ok(),
                    "{} {arch:?}",
                    o.id
                );
            }
        }
        assert!(!Dependencies::from_ids(&opts(&["openal"])).needs_terms());
        assert!(Dependencies::from_ids(&opts(&["vc2008"])).needs_terms());
        assert!(!Dependencies::none().needs_terms());
    }

    #[test]
    fn adding_an_option_builds_on_the_saved_base() {
        let e = setup();
        e.create("one", "win10_64", &["vc2015"]).unwrap();
        assert_eq!((e.calls("|wineboot"), e.calls("vc_redist")), (1, 2));

        let two = e.create("two", "win10_64", &["vc2015", "vc2010"]).unwrap();
        assert!(two.warnings.is_empty(), "{:?}", two.warnings);
        assert_eq!(
            two.installed,
            ["vcrun2022-x86", "vcrun2022", "vcrun2010", "vcrun2010-x64"]
        );
        // No new prefix and no second Visual C++ 2015: only 2010 was added.
        assert_eq!(e.calls("|wineboot"), 1);
        assert_eq!(e.calls("vc_redist"), 2);
        assert_eq!(e.calls("vcredist_2010"), 2);
        for f in [
            "vc_redist.x64.exe",
            "vcredist_2010_x86.exe",
            "vcredist_2010_x64.exe",
        ] {
            assert!(installed(&two.bottle, f), "{f}");
        }
        // Both combinations are now saved, so either is a plain copy.
        let saved = fs::read_dir(e.base())
            .unwrap()
            .filter(|d| d.as_ref().unwrap().file_name() != LOCK_FILE)
            .count();
        assert_eq!(saved, 2);
        e.create("three", "win10_64", &["vc2015", "vc2010"])
            .unwrap();
        assert_eq!(e.calls("vcredist_2010"), 2);
    }

    #[test]
    fn only_the_option_that_fails_is_dropped() {
        let e = setup();
        fs::write(e.t.path().join("fail-vcredist_2010_x64.exe"), "").unwrap();
        let made = e.create("one", "win10_64", &["vc2015", "vc2010"]).unwrap();
        assert_eq!(made.warnings.len(), 1, "{:?}", made.warnings);
        assert!(
            made.warnings[0].contains("Visual C++ 2010"),
            "{:?}",
            made.warnings
        );
        // Visual C++ 2015 was kept.
        assert_eq!(made.installed, ["vcrun2022-x86", "vcrun2022"]);
        assert!(installed(&made.bottle, "vc_redist.x64.exe"));
        assert!(!installed(&made.bottle, "vcredist_2010_x64.exe"));
    }

    #[test]
    fn readiness_says_how_much_work_a_bottle_will_be() {
        let e = setup();
        let launcher = Launcher::new(&e.settings, &e.store, &e.runtimes);
        let t = template::find("win10_64").unwrap();
        let ready = |o: &[&str]| readiness(&launcher, &e.catalog, t, Some("rt"), &opts(o)).unwrap();
        assert_eq!(ready(&[]), Readiness::Plain);
        assert_eq!(ready(&["vc2015"]), Readiness::Build { count: 2 });
        e.create("one", "win10_64", &["vc2015"]).unwrap();
        assert_eq!(ready(&["vc2015"]), Readiness::Ready);
        assert_eq!(ready(&["vc2015", "vc2010"]), Readiness::Extend { add: 2 });
        assert_eq!(ready(&["vc2010"]), Readiness::Build { count: 2 });
    }

    #[test]
    fn bases_from_an_older_layout_are_cleared_away() {
        let e = setup();
        e.create("one", "win10_64", &["vc2015"]).unwrap();
        let old = fs::read_dir(e.base())
            .unwrap()
            .map(|d| d.unwrap().path())
            .find(|p| p.is_dir())
            .unwrap();
        let mut b = Bottle::open("old", &old).unwrap();
        b.set_bottle_value(BASE_STAMP, "3 something old");
        b.save().unwrap();
        e.create("two", "win10_64", &["vc2015", "vc2010"]).unwrap();
        assert!(!old.exists(), "the old base should be gone");
    }

    #[test]
    fn the_chosen_options_are_remembered() {
        let e = setup();
        assert_eq!(saved_selection(&e.settings), None);
        save_selection(&e.settings, &opts(&["openal", "vc2008"])).unwrap();
        let fresh = Settings::load(&e.settings.user_dir).unwrap();
        assert_eq!(saved_selection(&fresh), Some(opts(&["vc2008", "openal"])));
        save_selection(&e.settings, &[]).unwrap();
        let fresh = Settings::load(&e.settings.user_dir).unwrap();
        assert_eq!(saved_selection(&fresh), Some(vec![]));
    }
}
