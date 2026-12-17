//! The install engine: runs a recipe and its dependencies into a bottle.
//!
//! Mirrors the order CrossOver's engine uses (`cxaiecore`):
//! resolve dependencies → pick or create the bottle → per recipe: bottle
//! settings → Windows version → registry (pre) → download/locate installer
//! → run it and check the result → registry (post) → shortcuts → record.
//! Then it syncs launchers and runs `install` hooks. An unlisted installer
//! (no recipe) takes the same path with an empty recipe.
//!
//! Around that core: recipes marked `untrusted` (CrossTie imports) need
//! `allow_untrusted`; a "will not work" rating blocks unless `force`
//! (CrossOver's install-time compatibility gate); installers are virus
//! scanned when configured; `installer.winver` applies only while the
//! installer runs; `[[run]]` steps follow the installer; a reboot
//! (`wineboot -r`) follows `post_install_reboot` or exit code 3010/1641;
//! `[verify]` confirms the app is registered (and unlisted installs are
//! checked for any new Uninstall entry or shortcut); Steam games are
//! installed by handing `steam://install/<id>` to Steam in the bottle;
//! `post_dependencies` install after the app.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::bottle::{Bottle, SECTION_DLL, SECTION_ENV, SECTION_RECIPES};
use crate::compat;
use crate::desktop::{self, SyncReport};
use crate::detect::{self, InstalledApp};
use crate::error::{Error, IoContext, Result};
use crate::hooks;
use crate::launcher::{cli_executable, LaunchOptions, Launcher, RunMode};
use crate::lnk;
use crate::recipe::{Catalog, InstallerKind, InstallerSpec, Recipe};
use crate::template;

/// Where to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Existing(String),
    New {
        name: String,
        template: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct InstallRequest {
    /// `None` = unlisted application (needs `installer_file`).
    pub recipe: Option<String>,
    pub target: Target,
    /// Use this local file instead of downloading the main installer.
    pub installer_file: Option<PathBuf>,
    /// Extra arguments for an unlisted installer.
    pub installer_args: Vec<String>,
    pub skip_dependencies: bool,
    pub runtime: Option<String>,
    /// Install recipes marked `untrusted` (imported from third parties).
    pub allow_untrusted: bool,
    /// Install even when the app is rated "will not work".
    pub force: bool,
}

impl InstallRequest {
    pub fn new(recipe: Option<String>, target: Target) -> Self {
        InstallRequest {
            recipe,
            target,
            installer_file: None,
            installer_args: vec![],
            skip_dependencies: false,
            runtime: None,
            allow_untrusted: false,
            force: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Step(String),
    Info(String),
    Warning(String),
}

#[derive(Debug, Clone, Default)]
pub struct InstallReport {
    pub bottle: String,
    pub installed: Vec<String>,
    pub skipped: Vec<String>,
    pub launchers: SyncReport,
    pub warnings: Vec<String>,
    /// Post-install checks that passed.
    pub verified: Vec<String>,
    /// Uninstall entries that appeared during the install.
    pub new_apps: Vec<InstalledApp>,
    /// Steam games handed to Steam (finish in the Steam window).
    pub steam_pending: Vec<String>,
}

pub struct Installer<'a> {
    pub launcher: &'a Launcher<'a>,
    pub catalog: &'a Catalog,
    /// Longest each Wine step may take; `None` for installs the user
    /// watches and can finish by hand.
    pub step_timeout: Option<Duration>,
}

/// `Z:\path\to\file` for a Unix path (Wine maps Z: to /).
pub fn z_path(p: &Path) -> String {
    format!("Z:{}", p.to_string_lossy().replace('/', "\\"))
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f = fs::File::open(path).at(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).at(path)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

pub(crate) fn url_key(url: &str) -> String {
    let mut h = Sha256::new();
    h.update(url.as_bytes());
    h.finalize()
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Where a download of `url` is kept: the cache folder and the file name.
/// Pinned downloads are keyed by their checksum, others by their URL.
fn download_target(
    url: &str,
    sha256: Option<&str>,
    file_name: Option<&str>,
    cache_dir: &Path,
) -> (PathBuf, String) {
    let name = file_name.map(str::to_string).unwrap_or_else(|| {
        url.rsplit('/')
            .next()
            .unwrap_or("download")
            .split('?')
            .next()
            .unwrap_or("download")
            .to_string()
    });
    let name = if name.is_empty() {
        "download".to_string()
    } else {
        name
    };
    let dir = cache_dir.join("downloads").join(
        sha256
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| url_key(url)),
    );
    (dir, name)
}

/// The cached copy of a download, if it has already been fetched.
pub fn cached_path(
    url: &str,
    sha256: Option<&str>,
    file_name: Option<&str>,
    cache_dir: &Path,
) -> Option<PathBuf> {
    let (dir, name) = download_target(url, sha256, file_name, cache_dir);
    let p = dir.join(name);
    fs::metadata(&p)
        .ok()
        .filter(|m| m.is_file() && m.len() > 0)?;
    Some(p)
}

/// Copies `from` to `to`, as an APFS clone when the volume allows.
fn copy_file(from: &Path, to: &Path) -> std::io::Result<()> {
    let _ = fs::remove_file(to);
    let cloned = Command::new("/bin/cp")
        .arg("-c")
        .arg(from)
        .arg(to)
        .output()
        .is_ok_and(|o| o.status.success());
    if cloned {
        return Ok(());
    }
    fs::copy(from, to).map(|_| ())
}

/// Gets `url` into `cache_dir/downloads/…`: from the cache, or from a copy
/// already on this Mac whose checksum matches (see [`crate::local`]), or
/// downloaded with curl. Checks `sha256` when given. Returns the local file
/// and the computed hash.
pub fn fetch(
    url: &str,
    sha256: Option<&str>,
    file_name: Option<&str>,
    cache_dir: &Path,
    progress: &mut dyn FnMut(Progress),
) -> Result<(PathBuf, String)> {
    fetch_with(
        &crate::local::LocalSearch::from_env(),
        url,
        sha256,
        file_name,
        cache_dir,
        progress,
    )
}

/// [`fetch`] with an explicit place to look for local copies.
pub fn fetch_with(
    local: &crate::local::LocalSearch,
    url: &str,
    sha256: Option<&str>,
    file_name: Option<&str>,
    cache_dir: &Path,
    progress: &mut dyn FnMut(Progress),
) -> Result<(PathBuf, String)> {
    let (dir, name) = download_target(url, sha256, file_name, cache_dir);
    fs::create_dir_all(&dir).at(&dir)?;
    let dest = dir.join(&name);
    if dest.is_file() {
        let got = sha256_file(&dest)?;
        if sha256.is_none_or(|want| want.eq_ignore_ascii_case(&got)) {
            progress(Progress::Info(format!("Using cached {name}")));
            return Ok((dest, got));
        }
        let _ = fs::remove_file(&dest);
    }
    // Only a pinned download can be matched against a file already here.
    if let Some(want) = sha256 {
        let url_name = url
            .rsplit('/')
            .next()
            .and_then(|n| n.split('?').next())
            .unwrap_or("");
        let mut names = vec![name.as_str()];
        if !url_name.is_empty() && url_name != name {
            names.push(url_name);
        }
        if let Some(found) = local.find(want, &names) {
            let part = dir.join(format!("{name}.part"));
            if copy_file(&found, &part).is_ok() && fs::rename(&part, &dest).is_ok() {
                progress(Progress::Info(format!(
                    "Using {} from this Mac (checksum verified); no download needed",
                    found.display()
                )));
                return Ok((dest, want.to_ascii_lowercase()));
            }
            let _ = fs::remove_file(&part);
        }
    }
    progress(Progress::Step(format!("Downloading {name}")));
    let part = dir.join(format!("{name}.part"));
    let out = Command::new("/usr/bin/curl")
        .args([
            "-fL",
            "--retry",
            "2",
            "--connect-timeout",
            "30",
            // Give up when the transfer stalls (under 1 KB/s for a minute)
            // rather than hanging; a slow but moving download is fine.
            "--speed-limit",
            "1024",
            "--speed-time",
            "60",
            "--silent",
            "--show-error",
            "-o",
        ])
        .arg(&part)
        .arg(url)
        .output()
        .at("/usr/bin/curl")?;
    if !out.status.success() {
        let _ = fs::remove_file(&part);
        return Err(Error::CommandFailed {
            command: format!("download {url}"),
            status: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    let got = sha256_file(&part)?;
    if let Some(want) = sha256 {
        if !want.eq_ignore_ascii_case(&got) {
            let _ = fs::remove_file(&part);
            return Err(Error::Unsupported(format!(
                "checksum mismatch for {name}: expected {want}, got {got}"
            )));
        }
    } else {
        progress(Progress::Warning(format!(
            "{name} has no pinned checksum; downloaded file SHA-256 is {got}"
        )));
    }
    fs::rename(&part, &dest).at(&part)?;
    Ok((dest, got))
}

/// Gets several installers at once (a few at a time), so a bottle with many
/// packages waits for the slowest download instead of the sum of them. Each
/// is fetched exactly as [`fetch`] would; a failure here is only noted, since
/// the install step fetches again and reports a real error then.
pub fn prefetch(
    items: &[(String, Option<String>, Option<String>)],
    cache_dir: &Path,
    progress: &mut dyn FnMut(Progress),
) {
    let local = crate::local::LocalSearch::from_env();
    for chunk in items.chunks(4) {
        let logs: Vec<Vec<Progress>> = std::thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|(url, sha, name)| {
                    let local = &local;
                    scope.spawn(move || {
                        let mut log = Vec::new();
                        let got = fetch_with(
                            local,
                            url,
                            sha.as_deref(),
                            name.as_deref(),
                            cache_dir,
                            &mut |p| log.push(p),
                        );
                        if let Err(e) = got {
                            log.push(Progress::Warning(format!(
                                "could not fetch {url} ahead of time ({e}); trying again when it is needed"
                            )));
                        }
                        log
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_default())
                .collect()
        });
        for p in logs.into_iter().flatten() {
            progress(p);
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl<'a> Installer<'a> {
    pub fn new(launcher: &'a Launcher<'a>, catalog: &'a Catalog) -> Self {
        Installer {
            launcher,
            catalog,
            step_timeout: None,
        }
    }

    /// Installs exactly `recipes` into `bottle`: no launchers and no
    /// `install` hooks (used to build base bottles).
    pub(crate) fn install_components(
        &self,
        bottle: &str,
        recipes: &[Recipe],
        progress: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        let mut report = InstallReport::default();
        for r in recipes {
            progress(Progress::Step(format!("Installing {}", r.name)));
            self.install_one(bottle, r, None, &mut report, progress)?;
        }
        Ok(())
    }

    /// Gets the installers of `recipes` at the same time ahead of installing
    /// them one after another.
    pub(crate) fn prefetch(&self, recipes: &[Recipe], progress: &mut dyn FnMut(Progress)) {
        let items: Vec<_> = recipes
            .iter()
            .filter_map(|r| r.installer.as_ref())
            .filter_map(|i| Some((i.url.clone()?, i.sha256.clone(), i.file_name.clone())))
            .collect();
        if items.len() > 1 {
            progress(Progress::Step(format!(
                "Getting {} installers at once",
                items.len()
            )));
        }
        prefetch(&items, &self.launcher.settings.cache_dir(), progress);
    }

    pub fn install(
        &self,
        req: &InstallRequest,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<InstallReport> {
        let mut report = InstallReport::default();
        // 1. Plan.
        let plan: Vec<Recipe> = match &req.recipe {
            Some(id) => {
                let mut order = self.catalog.resolve(id)?;
                if req.skip_dependencies {
                    order.retain(|r| r.id.eq_ignore_ascii_case(id));
                }
                order
            }
            None => {
                let file = req.installer_file.as_ref().ok_or_else(|| {
                    Error::Unsupported("an unlisted install needs an installer file".into())
                })?;
                let name = file
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let kind = match file
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase())
                    .as_deref()
                {
                    Some("msi") => InstallerKind::Msi,
                    _ => InstallerKind::Exe,
                };
                vec![Recipe {
                    id: "unlisted".into(),
                    name: format!("Unlisted application ({name})"),
                    installer: Some(InstallerSpec {
                        kind,
                        args: req.installer_args.clone(),
                        ok_exit_codes: vec![0],
                        ..Default::default()
                    }),
                    source: "unlisted".into(),
                    ..Default::default()
                }]
            }
        };
        let main = plan.last().expect("plan has the main recipe").clone();
        let mut plan = plan;
        // Steam games need Steam in the bottle first.
        if main.is_steam_game() && !plan.iter().any(|r| r.id.eq_ignore_ascii_case("steam")) {
            if let Some(steam) = self.catalog.get("steam") {
                plan.insert(plan.len() - 1, steam.clone());
            }
        }
        // Post-dependencies install after the app.
        if !req.skip_dependencies {
            for d in &main.post_dependencies {
                for r in self.catalog.resolve(d)? {
                    if !plan.iter().any(|p| p.id.eq_ignore_ascii_case(&r.id)) {
                        plan.push(r);
                    }
                }
            }
        }
        // Trust and compatibility gates, before anything changes on disk.
        if !req.allow_untrusted {
            if let Some(r) = plan.iter().find(|r| r.untrusted) {
                return Err(Error::Unsupported(format!(
                    "recipe '{}' was imported from a third-party file ({}) whose signature crossreverse cannot check; review it with `crossreverse recipes show {}` and re-run with --trust to install it",
                    r.id, r.source, r.id
                )));
            }
        }
        if req.recipe.is_some() {
            let ratings = crate::ratings::RatingsFile::load(&self.launcher.settings.user_dir);
            let v = crate::ratings::verdict(&main, &ratings);
            match crate::ratings::gate(&main, v.as_ref()) {
                crate::ratings::Gate::Block(m) if !req.force => return Err(Error::Unsupported(m)),
                crate::ratings::Gate::Block(m) | crate::ratings::Gate::Warn(m) => {
                    progress(Progress::Warning(m.clone()));
                    report.warnings.push(m);
                }
                crate::ratings::Gate::Proceed => {}
            }
        }

        // Get every installer at once; the steps below then find them cached.
        let wanted: Vec<Recipe> = plan
            .iter()
            .filter(|r| !(r.id == main.id && req.installer_file.is_some()))
            .cloned()
            .collect();
        self.prefetch(&wanted, progress);

        // 2. Bottle.
        let bottle_name = match &req.target {
            Target::Existing(n) => self.launcher.store.open(Some(n))?.name,
            Target::New {
                name,
                template: tpl,
            } => {
                let tpl_id = tpl
                    .clone()
                    .or_else(|| main.template.clone())
                    .unwrap_or_else(|| self.launcher.settings.default_template().to_string());
                let tpl = template::find(&tpl_id)?;
                progress(Progress::Step(format!(
                    "Creating bottle '{name}' ({})",
                    tpl.description
                )));
                let new = crate::base::NewBottle {
                    name,
                    template: tpl,
                    runtime: req.runtime.as_deref(),
                    description: Some(&main.name),
                };
                // Only once the user has accepted Microsoft's terms.
                let deps = if crate::base::terms_accepted(self.launcher.settings) {
                    crate::base::Dependencies::visual_cpp()
                } else {
                    crate::base::Dependencies::none()
                };
                let created =
                    crate::base::create_bottle(self.launcher, self.catalog, &new, deps, progress)?;
                report.warnings.extend(created.warnings);
                created.bottle.name
            }
        };
        report.bottle = bottle_name.clone();

        // 3. Each recipe.
        let apps_before = detect::installed_apps(&self.launcher.store.open(Some(&bottle_name))?);
        let menus_before = desktop::scan(&self.launcher.store.open(Some(&bottle_name))?).len();
        for recipe in &plan {
            let is_main = recipe.id == main.id;
            let bottle = self.launcher.store.open(Some(&bottle_name))?;
            if !is_main
                && bottle
                    .installed_recipes()
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case(&recipe.id))
                // Recorded, but its files are gone or never arrived.
                && recipe
                    .verify
                    .as_ref()
                    .is_none_or(|v| detect::verify(&bottle, v).ok)
            {
                progress(Progress::Info(format!(
                    "{} is already installed",
                    recipe.name
                )));
                report.skipped.push(recipe.id.clone());
                continue;
            }
            progress(Progress::Step(format!("Installing {}", recipe.name)));
            self.install_one(
                &bottle_name,
                recipe,
                if is_main {
                    req.installer_file.as_deref()
                } else {
                    None
                },
                &mut report,
                progress,
            )?;
            report.installed.push(recipe.id.clone());
        }
        let bottle = self.launcher.store.open(Some(&bottle_name))?;
        report.new_apps = detect::installed_apps(&bottle)
            .into_iter()
            .filter(|a| !apps_before.iter().any(|b| b.key == a.key))
            .collect();
        if main.id == "unlisted" {
            let menus_after = desktop::scan(&bottle).len();
            if report.new_apps.is_empty() && menus_after <= menus_before {
                let m = "the installer finished but registered no program and created no shortcut; it may have failed or been cancelled (check `crossreverse bottle apps`)".to_string();
                progress(Progress::Warning(m.clone()));
                report.warnings.push(m);
            }
        }

        // 4. Launchers and hooks.
        progress(Progress::Step("Updating launchers".into()));
        let bottle = self.launcher.store.open(Some(&bottle_name))?;
        report.launchers = desktop::sync(
            &bottle,
            &self.launcher.settings.launchers_dir(),
            &cli_executable(),
        )?;
        for e in &report.launchers.errors {
            report.warnings.push(e.clone());
        }
        for p in hooks::run(
            &self.launcher.settings.user_dir,
            &bottle.path,
            &bottle.name,
            "install",
            &[&main.id],
        ) {
            report.warnings.push(p);
        }
        Ok(report)
    }

    fn run(&self, bottle: &str, mode: RunMode, mut opts: LaunchOptions) -> Result<i32> {
        opts.timeout = self.step_timeout;
        let p = self.launcher.prepare(Some(bottle), mode, &opts)?;
        let status = self.launcher.execute(p)?;
        Ok(status.code().unwrap_or(-1))
    }

    fn wait(&self, bottle: &str) -> Result<()> {
        let opts = LaunchOptions {
            no_upgrade: true,
            ..Default::default()
        };
        self.run(
            bottle,
            RunMode::Wineserver {
                args: vec!["-w".into()],
            },
            opts,
        )?;
        Ok(())
    }

    fn set_winver(&self, bottle: &str, v: &str) -> Result<()> {
        self.run(
            bottle,
            RunMode::Exe {
                program: "winecfg".into(),
                args: vec!["-v".into(), v.to_string()],
            },
            LaunchOptions::default(),
        )?;
        Ok(())
    }

    fn import_registry(&self, bottle: &Bottle, content: &str, tag: &str) -> Result<()> {
        let tmp = bottle.path.join(format!("crossreverse-{tag}.reg"));
        let body = if content.trim_start().starts_with("Windows Registry Editor")
            || content.trim_start().starts_with("REGEDIT4")
        {
            content.to_string()
        } else {
            format!("Windows Registry Editor Version 5.00\n\n{content}\n")
        };
        fs::write(&tmp, body).at(&tmp)?;
        let code = self.run(
            &bottle.name,
            RunMode::Exe {
                program: "regedit".into(),
                args: vec!["/S".into(), z_path(&tmp)],
            },
            LaunchOptions::default(),
        );
        let _ = fs::remove_file(&tmp);
        match code? {
            0 => Ok(()),
            c => Err(Error::CommandFailed {
                command: "regedit".into(),
                status: format!("exit code {c}"),
            }),
        }
    }

    /// Installs one recipe. If it fails, the bottle gets its previous DLL
    /// overrides and environment back: a `mscoree=n` left behind without
    /// .NET would leave the bottle with no .NET at all.
    fn install_one(
        &self,
        bottle_name: &str,
        r: &Recipe,
        local: Option<&Path>,
        report: &mut InstallReport,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        let before = self.launcher.store.open(Some(bottle_name))?;
        let previous: Vec<(&str, &String, Option<String>)> = r
            .dll_overrides
            .keys()
            .map(|k| (SECTION_DLL, k))
            .chain(r.env.keys().map(|k| (SECTION_ENV, k)))
            .map(|(s, k)| (s, k, before.config.get(s, k).map(str::to_string)))
            .collect();
        let result = self.apply_recipe(bottle_name, r, local, report, progress);
        if result.is_err() && !previous.is_empty() {
            let _lock = crate::lock::BottleLock::acquire(&before.path)?;
            let mut b = self.launcher.store.open(Some(bottle_name))?;
            for (section, key, value) in &previous {
                match value {
                    Some(v) => b.config.set(section, key, v),
                    None => {
                        b.config.remove(section, key);
                    }
                }
            }
            b.save()?;
        }
        result
    }

    /// Runs the recipe's installer; returns whether it asked for a restart.
    fn run_installer(
        &self,
        bottle_name: &str,
        r: &Recipe,
        spec: &InstallerSpec,
        file: &Path,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<bool> {
        let mut reboot_requested = false;
        let opts = LaunchOptions {
            extra_env: spec
                .env
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            dll_overrides: spec.dll_overrides.clone(),
            ..Default::default()
        };
        match spec.kind {
            InstallerKind::Zip => {
                let dest = desktop::windows_to_unix(
                    &self.launcher.store.open(Some(bottle_name))?.path,
                    spec.extract_to.as_deref().expect("validated"),
                )
                .ok_or_else(|| Error::Unsupported("extract_to is not on a mapped drive".into()))?;
                fs::create_dir_all(&dest).at(&dest)?;
                progress(Progress::Info(format!("Extracting to {}", dest.display())));
                let out = Command::new("/usr/bin/ditto")
                    .args(["-x", "-k"])
                    .arg(file)
                    .arg(&dest)
                    .output()
                    .at("/usr/bin/ditto")?;
                if !out.status.success() {
                    return Err(Error::CommandFailed {
                        command: "ditto -x -k".into(),
                        status: String::from_utf8_lossy(&out.stderr).trim().to_string(),
                    });
                }
            }
            kind => {
                let mode = if kind == InstallerKind::Msi {
                    let mut args = vec!["/i".to_string(), z_path(file)];
                    args.extend(spec.args.iter().cloned());
                    RunMode::Exe {
                        program: "msiexec".into(),
                        args,
                    }
                } else {
                    RunMode::Exe {
                        program: file.to_string_lossy().into_owned(),
                        args: spec.args.clone(),
                    }
                };
                progress(Progress::Info(format!(
                    "Running {}",
                    file.file_name().unwrap_or_default().to_string_lossy()
                )));
                let code = self.run(bottle_name, mode, opts)?;
                if !exit_ok(code, &spec.ok_exit_codes) {
                    return Err(Error::CommandFailed {
                        command: format!("{} installer", r.name),
                        status: exit_status(code),
                    });
                }
                reboot_requested = exit_ok(code, &[3010, 1641]);
            }
        }
        self.wait(bottle_name)?;
        Ok(reboot_requested)
    }

    fn apply_recipe(
        &self,
        bottle_name: &str,
        r: &Recipe,
        local: Option<&Path>,
        report: &mut InstallReport,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        let mut reboot_requested = false;
        // Settings stored in the bottle.
        {
            let _lock = crate::lock::BottleLock::acquire(
                &self.launcher.store.open(Some(bottle_name))?.path,
            )?;
            let mut b = self.launcher.store.open(Some(bottle_name))?;
            if let Some(g) = r.graphics.as_deref().filter(|g| *g != "auto") {
                b.set_graphics_backend(Some(g.parse()?));
            }
            if let Some(s) = &r.sync {
                b.set_sync(s)?;
            }
            for (k, v) in &r.env {
                b.config.set(SECTION_ENV, k, v);
            }
            for (k, v) in &r.dll_overrides {
                b.config.set(SECTION_DLL, k, v);
            }
            b.save()?;
        }
        let bottle = self.launcher.store.open(Some(bottle_name))?;
        if let Some(v) = &r.winver {
            progress(Progress::Info(format!("Setting Windows version to {v}")));
            self.run(
                bottle_name,
                RunMode::Exe {
                    program: "winecfg".into(),
                    args: vec!["-v".into(), v.clone()],
                },
                LaunchOptions::default(),
            )?;
            let mut b = self.launcher.store.open(Some(bottle_name))?;
            b.set_bottle_value("WindowsVersion", v);
            b.save()?;
        }
        for (i, step) in r
            .registry
            .iter()
            .enumerate()
            .filter(|(_, s)| s.when == "pre")
        {
            progress(Progress::Info("Applying registry settings".into()));
            self.import_registry(&bottle, &step.content, &format!("{}-pre{i}", r.id))?;
        }
        if let Some(spec) = &r.installer {
            let file = match (local, &spec.url) {
                (Some(f), _) => {
                    if !f.is_file() {
                        return Err(Error::Unsupported(format!(
                            "installer {} does not exist",
                            f.display()
                        )));
                    }
                    f.to_path_buf()
                }
                (None, Some(url)) => {
                    fetch(
                        url,
                        spec.sha256.as_deref(),
                        spec.file_name.as_deref(),
                        &self.launcher.settings.cache_dir(),
                        &mut |p| {
                            if let Progress::Warning(w) = &p {
                                report.warnings.push(w.clone());
                            }
                            progress(p)
                        },
                    )?
                    .0
                }
                (None, None) => {
                    return Err(Error::Unsupported(format!(
                        "recipe '{}' has no installer URL; pass an installer file",
                        r.id
                    )))
                }
            };
            match crate::security::scan(self.launcher.settings, &file)? {
                crate::security::ScanResult::Clean => progress(Progress::Info(format!(
                    "Antivirus scan of {} passed",
                    file.file_name().unwrap_or_default().to_string_lossy()
                ))),
                crate::security::ScanResult::Skipped => {}
            }
            if let Some(w) = &spec.winver {
                progress(Progress::Info(format!(
                    "Using Windows version {w} for the installer"
                )));
                self.set_winver(bottle_name, w)?;
            }
            let builtins = set_aside_builtins(&bottle, &r.replace_builtin)?;
            let ran = self.run_installer(bottle_name, r, spec, &file, progress);
            restore_builtins(&builtins)?;
            if spec.winver.is_some() {
                let back = r
                    .winver
                    .clone()
                    .or_else(|| bottle.windows_version().map(str::to_string))
                    .unwrap_or_else(|| "win10".into());
                let restored = self.set_winver(bottle_name, &back);
                // The installer's own error matters more than this one.
                reboot_requested |= ran?;
                restored?;
            } else {
                reboot_requested |= ran?;
            }
        } else if let Some(id) = r.steam_id.as_deref().filter(|_| r.is_steam_game()) {
            let steam =
                desktop::windows_to_unix(&bottle.path, "C:\\Program Files (x86)\\Steam\\steam.exe")
                    .filter(|p| p.is_file())
                    .ok_or_else(|| {
                        Error::Unsupported(
                    "Steam is not installed in this bottle (install the 'steam' recipe first)"
                        .into(),
                )
                    })?;
            progress(Progress::Info(format!(
                "Asking Steam to install app {id}; finish in the Steam window"
            )));
            let opts = LaunchOptions {
                detach: true,
                ..Default::default()
            };
            self.run(
                bottle_name,
                RunMode::Exe {
                    program: steam.to_string_lossy().into_owned(),
                    args: vec![format!("steam://install/{id}")],
                },
                opts,
            )?;
            report.steam_pending.push(r.name.clone());
        }
        for step in &r.run {
            progress(Progress::Info(format!("Running {}", step.program)));
            let code = self.run(
                bottle_name,
                RunMode::Exe {
                    program: step.program.clone(),
                    args: step.args.clone(),
                },
                LaunchOptions::default(),
            )?;
            if !exit_ok(code, &step.ok_exit_codes) {
                return Err(Error::CommandFailed {
                    command: step.program.clone(),
                    status: exit_status(code),
                });
            }
            self.wait(bottle_name)?;
        }
        for (i, step) in r
            .registry
            .iter()
            .enumerate()
            .filter(|(_, s)| s.when == "post")
        {
            progress(Progress::Info("Applying registry settings".into()));
            self.import_registry(&bottle, &step.content, &format!("{}-post{i}", r.id))?;
        }
        if r.post_install_reboot || reboot_requested {
            progress(Progress::Info("Restarting the bottle (wineboot -r)".into()));
            self.run(
                bottle_name,
                RunMode::Exe {
                    program: "wineboot".into(),
                    args: vec!["-r".into()],
                },
                LaunchOptions::default(),
            )?;
            self.wait(bottle_name)?;
        }
        if let Some(spec) = r
            .verify
            .as_ref()
            .filter(|v| !v.is_empty() && !r.is_steam_game())
        {
            let res = detect::verify(&self.launcher.store.open(Some(bottle_name))?, spec);
            if !res.ok {
                return Err(Error::Unsupported(format!(
                    "{} did not install correctly: {}",
                    r.name,
                    res.missing.join("; ")
                )));
            }
            for f in res.found {
                report.verified.push(format!("{}: {f}", r.name));
            }
        }
        if !r.compat.is_empty() {
            compat::add_bottle_rules(&bottle.path, &r.compat)?;
        }
        // Recipe launchers become Start Menu shortcuts, like on Windows.
        for l in &r.launchers {
            let programs = bottle
                .drive_c()
                .join("ProgramData/Microsoft/Windows/Start Menu/Programs");
            fs::create_dir_all(&programs).at(&programs)?;
            let workdir = l.exe.rsplit_once('\\').map(|(d, _)| d).unwrap_or("");
            let lnk_path = programs.join(format!("{}.lnk", l.name.replace(['/', ':'], "-")));
            fs::write(
                &lnk_path,
                lnk::write(&l.exe, &l.args.join(" "), workdir, &l.name),
            )
            .at(&lnk_path)?;
            if desktop::windows_to_unix(&bottle.path, &l.exe).is_none_or(|p| !p.exists()) {
                report.warnings.push(format!(
                    "launcher '{}' points to {}, which does not exist yet",
                    l.name, l.exe
                ));
            }
        }
        let mut b = self.launcher.store.open(Some(bottle_name))?;
        b.config.set(SECTION_RECIPES, &r.id, &now().to_string());
        b.save()?;
        Ok(())
    }
}

/// Where Wine's own copy of a DLL waits while an installer runs.
const ASIDE: &str = "cr-builtin";

/// Wine marks its own DLLs with this text in the DOS stub.
fn is_wine_builtin(path: &Path) -> bool {
    let mut head = Vec::new();
    fs::File::open(path).is_ok_and(|f| f.take(4096).read_to_end(&mut head).is_ok())
        && head.windows(16).any(|w| w == b"Wine builtin DLL")
}

/// Moves Wine's copies of `dlls` out of the way; returns where they were.
fn set_aside_builtins(bottle: &Bottle, dlls: &[String]) -> Result<Vec<PathBuf>> {
    let mut moved = Vec::new();
    for dir in ["windows/system32", "windows/syswow64"] {
        for dll in dlls {
            let path = bottle.drive_c().join(dir).join(dll);
            if is_wine_builtin(&path) {
                fs::rename(&path, path.with_extension(ASIDE)).at(&path)?;
                moved.push(path);
            }
        }
    }
    Ok(moved)
}

/// Puts back each copy the installer did not replace.
fn restore_builtins(moved: &[PathBuf]) -> Result<()> {
    for path in moved {
        let aside = path.with_extension(ASIDE);
        if path.exists() {
            fs::remove_file(&aside).at(&aside)?;
        } else {
            fs::rename(&aside, path).at(&aside)?;
        }
    }
    Ok(())
}

/// Whether `code` is one of the Windows exit codes in `ok`. Wine hands Unix
/// only the low 8 bits (3010 arrives as 194, -9 as 247), so that is what is
/// compared.
fn exit_ok(code: i32, ok: &[i32]) -> bool {
    code >= 0 && ok.iter().any(|c| c & 0xff == code & 0xff)
}

fn exit_status(code: i32) -> String {
    format!("exit code {code} (Wine passes on only the low 8 bits)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installer_already_on_this_mac_is_reused_not_downloaded() {
        let t = tempfile::tempdir().unwrap();
        let (cache, mine) = (t.path().join("cache"), t.path().join("redist"));
        fs::create_dir_all(&mine).unwrap();
        let installer = mine.join("vcredist_x86.exe");
        fs::write(&installer, "the real installer").unwrap();
        let sha = sha256_file(&installer).unwrap();
        let local = crate::local::LocalSearch {
            spotlight: false,
            dirs: vec![mine],
        };
        let mut said = Vec::new();
        // The URL cannot be reached, so only a local copy can satisfy this.
        let (file, got) = fetch_with(
            &local,
            "https://example.invalid/dl/vcredist_x86.exe",
            Some(&sha),
            Some("vcredist_2010_x86.exe"),
            &cache,
            &mut |p| said.push(p),
        )
        .unwrap();
        assert_eq!(got, sha);
        assert_eq!(fs::read_to_string(&file).unwrap(), "the real installer");
        assert!(file.starts_with(&cache), "{file:?}");
        assert!(
            said.iter()
                .any(|p| matches!(p, Progress::Info(m) if m.contains("no download needed"))),
            "{said:?}"
        );
        // From then on it is the app's own cached copy.
        assert_eq!(
            cached_path(
                "https://example.invalid/dl/vcredist_x86.exe",
                Some(&sha),
                Some("vcredist_2010_x86.exe"),
                &cache
            ),
            Some(file)
        );
    }

    #[test]
    fn prefetch_fills_the_cache_for_several_installers_at_once() {
        let t = tempfile::tempdir().unwrap();
        let (cache, mine) = (t.path().join("cache"), t.path().join("redist"));
        fs::create_dir_all(&mine).unwrap();
        let mut items = Vec::new();
        for n in 0..6 {
            let f = mine.join(format!("pkg{n}.exe"));
            fs::write(&f, format!("package {n}")).unwrap();
            items.push((
                format!("https://example.invalid/pkg{n}.exe"),
                Some(sha256_file(&f).unwrap()),
                None,
            ));
        }
        std::env::set_var("CROSSREVERSE_INSTALLER_DIRS", &mine);
        prefetch(&items, &cache, &mut |_| {});
        std::env::remove_var("CROSSREVERSE_INSTALLER_DIRS");
        for (url, sha, _) in &items {
            assert!(
                cached_path(url, sha.as_deref(), None, &cache).is_some(),
                "{url}"
            );
        }
    }

    #[test]
    fn exit_codes_match_by_low_byte() {
        assert!(exit_ok(0, &[0]));
        assert!(exit_ok(194, &[0, 3010]));
        assert!(exit_ok(105, &[1641]));
        assert!(exit_ok(247, &[0, -9]));
        assert!(!exit_ok(67, &[0, 3010])); // 1603
        assert!(!exit_ok(194, &[0]));
        assert!(!exit_ok(-1, &[0, -1])); // killed by a signal
    }

    #[test]
    fn z_paths_and_hashes() {
        assert_eq!(z_path(Path::new("/tmp/a b/x.reg")), "Z:\\tmp\\a b\\x.reg");
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("f");
        fs::write(&f, "abc").unwrap();
        assert_eq!(
            sha256_file(&f).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn fetch_downloads_verifies_and_caches() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("setup.exe");
        fs::write(&src, "abc").unwrap();
        let url = format!("file://{}", src.display());
        let good = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let mut log = Vec::new();
        let (p, h) = fetch(&url, Some(good), None, &t.path().join("cache"), &mut |e| {
            log.push(e)
        })
        .unwrap();
        assert_eq!(h, good);
        assert_eq!(p.file_name().unwrap(), "setup.exe");
        fs::remove_file(&src).unwrap();
        let (p2, _) = fetch(&url, Some(good), None, &t.path().join("cache"), &mut |e| {
            log.push(e)
        })
        .unwrap();
        assert_eq!(p, p2);
        assert!(log
            .iter()
            .any(|e| matches!(e, Progress::Info(m) if m.contains("cached"))));
        fs::write(&src, "evil").unwrap();
        let bad = fetch(
            &url,
            Some(&"0".repeat(64)),
            Some("x.exe"),
            &t.path().join("cache"),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(bad.to_string().contains("checksum mismatch"));
        let mut warned = false;
        fetch(
            &url,
            None,
            Some("y.exe"),
            &t.path().join("cache"),
            &mut |e| warned |= matches!(e, Progress::Warning(_)),
        )
        .unwrap();
        assert!(warned);
    }
}
