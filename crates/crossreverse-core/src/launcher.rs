//! The single launch path, modelled on CrossOver's `bin/wine` Perl launcher:
//! resolve bottle → resolve runtime → resolve graphics backend → build the
//! environment → (under the bottle lock) upgrade the prefix if the runtime
//! changed and apply backend DLL links → run.
//!
//! [`Launcher::prepare`] is pure (no side effects) so it can be inspected
//! (`crossreverse env`, `--dry-run`) and unit-tested; [`Launcher::execute`]
//! performs it.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::bottle::{
    Bottle, WineArch, BOTTLE_MARKER, FLAG_AUTO_GRAPHICS, FLAG_DLSS, FLAG_HIGH_RES,
    FLAG_HIGH_RES_APPLIED, FLAG_METAL_HUD, SECTION_BOTTLE, SECTION_DLL,
};
use crate::compat::{CompatRule, RuleSet};
use crate::diagnose::{Diagnosis, Ended};
use crate::error::{Error, IoContext, Result};
use crate::graphics::{self, BackendPlan, GraphicsBackend, ACTIVE_BACKEND_VAR, BACKEND_VAR};
use crate::lock::BottleLock;
use crate::runtime::{RuntimeRegistry, WineRuntime};
use crate::settings::Settings;
use crate::store::BottleStore;
use crate::template::{Template, UpgradeStep, TEMPLATE_REVISION};

/// What to run inside the bottle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunMode {
    /// A Windows program (Unix or Windows path) with arguments.
    Exe { program: String, args: Vec<String> },
    /// Open a document or `.lnk` through Windows associations (`start`).
    Start { document: String },
    /// A Unix command with the bottle's environment (CrossOver `--ux-app`).
    Unix { program: String, args: Vec<String> },
    /// `wineserver` with arguments (`-k` quit, `-w` wait).
    Wineserver { args: Vec<String> },
}

impl RunMode {
    fn runs_wine(&self) -> bool {
        !matches!(self, RunMode::Unix { .. })
    }
}

#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    /// Extra `WINEDLLOVERRIDES` entries, highest priority (`--dll`).
    pub dll_overrides: Option<String>,
    /// `WINEDEBUG` value; default `-all` (or a useful set when logging).
    pub debug: Option<String>,
    /// Append stdout/stderr to this file.
    pub log_file: Option<PathBuf>,
    /// Extra environment variables, highest priority (`--env K=V`).
    pub extra_env: Vec<(String, String)>,
    pub workdir: Option<PathBuf>,
    /// Stop waiting for an attached program after this long and report it
    /// as failed (setup steps that must not hang). `None` waits for ever.
    pub timeout: Option<Duration>,
    /// Skip the runtime-changed `wineboot -u`.
    pub no_upgrade: bool,
    /// Override the runtime for this launch only.
    pub runtime: Option<String>,
    /// Start in its own process group and return without waiting
    /// (used by launcher apps so the applet can quit).
    pub detach: bool,
    /// Record the program's output in a log file in the bottle's log folder
    /// (unless `log_file` names one) so a failure can be explained. For
    /// callers with no terminal to show output on; implied by `detach`.
    pub capture: bool,
    /// For `RunMode::Start`: have `start` wait for the program, so the
    /// process we watch lasts as long as the program does instead of
    /// handing off and exiting at once.
    pub wait: bool,
}

/// How long a detached launch is watched before it is reported as running.
/// A program that dies at startup (missing DLL, bad exe, crash) does so well
/// within this.
pub const DETACH_WATCH: Duration = Duration::from_secs(6);

/// The longer watch the app uses: it stays open anyway, and some programs
/// take a while to give up.
pub const APP_WATCH: Duration = Duration::from_secs(15);

/// How much of a captured log is read to explain a failure. Generous, so
/// that early lines are not lost behind a chatty program.
const LOG_READ_BYTES: u64 = 8 * 1024 * 1024;

/// `WINEDEBUG` used when output is captured for diagnosis: errors and process
/// starts only, so logs stay small and the launch stays fast.
pub const CAPTURE_DEBUG_CHANNELS: &str = "-all,err+all,+pid,+process";

/// Default `WINEDEBUG` when a log file is requested; matches the channels
/// CrossOver enables for its "debug log" option.
pub const LOG_DEBUG_CHANNELS: &str =
    "+timestamp,+pid,+seh,+unwind,+process,+module,+loaddll,+threadname";

#[derive(Debug, Clone)]
pub struct PreparedLaunch {
    pub bottle: Bottle,
    pub runtime: WineRuntime,
    pub requested_backend: Option<GraphicsBackend>,
    pub backend: GraphicsBackend,
    pub plan: BackendPlan,
    /// Variables to set (complete view of what we change).
    pub env: BTreeMap<String, String>,
    /// Variables to remove from the inherited environment.
    pub env_remove: Vec<String>,
    pub argv: Vec<OsString>,
    pub workdir: Option<PathBuf>,
    pub log_file: Option<PathBuf>,
    pub detach: bool,
    /// Capture output to an automatic log (see [`LaunchOptions::capture`]).
    pub capture: bool,
    /// How long a detached launch is watched for an early exit.
    pub watch: Duration,
    pub needs_upgrade: bool,
    /// Id of the compatibility rule applied, if any.
    pub compat_rule: Option<String>,
    /// Classic-resolution emulation to write into the prefix before running
    /// (`Some(on)`), or `None` to leave it as it is. Only set when the
    /// runtime supports it.
    pub mode_emulation: Option<bool>,
    /// The program imports DirectX 9/8/DirectDraw only.
    pub old_directx: bool,
    /// Backend picked by "best graphics backend" from the program's imports.
    pub auto_backend: Option<GraphicsBackend>,
    /// Template migrations to apply before running.
    pub template_steps: Vec<UpgradeStep>,
    /// High-resolution (Retina) mode to write into the prefix registry.
    pub retina_update: Option<bool>,
    pub warnings: Vec<String>,
    /// See [`LaunchOptions::timeout`].
    pub timeout: Option<Duration>,
}

/// The Unix file a run mode will execute, for import inspection.
fn program_file(bottle: &Bottle, mode: &RunMode) -> Option<PathBuf> {
    let p = match mode {
        RunMode::Exe { program, .. } => program.clone(),
        RunMode::Start { document } if document.to_ascii_lowercase().ends_with(".lnk") => {
            fs::read(document)
                .ok()
                .and_then(|d| crate::lnk::parse(&d))
                .and_then(|l| l.target)?
        }
        _ => return None,
    };
    if p.starts_with('/') {
        Some(PathBuf::from(p)).filter(|f| f.is_file())
    } else if p.contains(':') {
        crate::desktop::windows_to_unix(&bottle.path, &p).filter(|f| f.is_file())
    } else {
        None
    }
}

/// Major macOS version (e.g. 14 for Sonoma), 0 when unknown.
pub fn macos_major() -> u32 {
    macos_version().0
}

/// (major, minor) macOS version, (0, 0) when unknown.
pub fn macos_version() -> (u32, u32) {
    Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .ok()
        .map(|o| {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let mut it = s.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
            (it.next().unwrap_or(0), it.next().unwrap_or(0))
        })
        .unwrap_or((0, 0))
}

pub struct Launcher<'a> {
    pub settings: &'a Settings,
    pub store: &'a BottleStore,
    pub runtimes: &'a RuntimeRegistry,
}

impl<'a> Launcher<'a> {
    pub fn new(
        settings: &'a Settings,
        store: &'a BottleStore,
        runtimes: &'a RuntimeRegistry,
    ) -> Self {
        Launcher {
            settings,
            store,
            runtimes,
        }
    }

    fn runtime_for(&self, bottle: &Bottle, override_name: Option<&str>) -> Result<WineRuntime> {
        self.runtimes.resolve(
            override_name.or(bottle.runtime_name()),
            self.settings.default_runtime(),
        )
    }

    /// Builds the full launch description without side effects.
    pub fn prepare(
        &self,
        bottle_name: Option<&str>,
        mode: RunMode,
        opts: &LaunchOptions,
    ) -> Result<PreparedLaunch> {
        let bottle = self.store.open(bottle_name)?;
        let runtime = self.runtime_for(&bottle, opts.runtime.as_deref())?;
        let mut warnings = Vec::new();
        let win64 = bottle.arch() == WineArch::Win64;

        // Per-app compatibility rule (CrossOver: cxcompatdb).
        let mut mode = mode;
        let rules = RuleSet::load(&bottle.path, &self.settings.user_dir, &mut warnings);
        let rule: Option<CompatRule> = match &mode {
            RunMode::Exe { program, args } => rules.find(program, args).cloned(),
            RunMode::Start { document } if document.to_ascii_lowercase().ends_with(".lnk") => {
                fs::read(document)
                    .ok()
                    .and_then(|d| crate::lnk::parse(&d))
                    .and_then(|l| l.target)
                    .and_then(|t| rules.find(&t, &[]).cloned())
            }
            _ => None,
        };
        if let (Some(r), RunMode::Exe { program, args }) = (&rule, &mut mode) {
            if let Some(rep) = &r.replace_exe {
                if let Some(i) = program
                    .to_ascii_lowercase()
                    .find(&rep.substring.to_ascii_lowercase())
                {
                    program.replace_range(i..i + rep.substring.len(), &rep.replacement);
                }
            }
            args.extend(r.append_args.iter().cloned());
        }

        // Classic resolutions: old 4:3 games ask for 640x480 and friends,
        // which Mac screens do not offer. Wine 10+ can fake those modes.
        let old_directx = program_unix_path(&bottle, &mode)
            .and_then(|p| crate::pe::info_from_file(&p))
            .is_some_and(|i| crate::pe::is_old_directx(&i));
        let wanted = bottle
            .mode_emulation()
            .or_else(|| old_directx.then_some(true));
        let mode_emulation = match wanted {
            Some(true) if !runtime.supports_mode_emulation() => {
                warnings.push(self.mode_emulation_warning(&bottle, &runtime, old_directx));
                None
            }
            Some(false) if !runtime.supports_mode_emulation() => None,
            w => w,
        };

        // Graphics backend: requested → resolved, falling back to the runtime
        // default with a warning (CrossOver logs "%s was set as the graphics
        // backend but it is unusable" and does the same).
        let bottle_backend = bottle.graphics_backend()?;
        let rule_backend = rule.as_ref().and_then(|r| r.graphics_backend());
        let requested = match (
            bottle_backend,
            rule_backend,
            rule.as_ref().is_some_and(|r| r.force_graphics),
        ) {
            (_, Some(rb), true) => Some(rb),
            (None, Some(rb), false) => Some(rb),
            (b, _, _) => b,
        };
        let component = |n: &str| self.runtimes.component(n);
        let default = graphics::default_backend(&runtime);
        // "Automatically use the best graphics backend" (bottle setting).
        let auto_backend = if requested.is_none() && bottle.flag(FLAG_AUTO_GRAPHICS) == Some(true) {
            program_file(&bottle, &mode)
                .and_then(|f| crate::pe::info_from_file(&f))
                .and_then(|info| {
                    graphics::best_backend(&info, &runtime, |n| self.runtimes.component(n).is_ok())
                })
        } else {
            None
        };
        let plan = match requested.or(auto_backend) {
            Some(b) => match graphics::resolve(b, &runtime, win64, component) {
                Ok(p) => p,
                Err(e) => {
                    warnings.push(format!("{e}; falling back to {default}"));
                    graphics::resolve(default, &runtime, win64, component)?
                }
            },
            None => graphics::resolve(default, &runtime, win64, component)?,
        };

        let host = |n: &str| std::env::var(n).ok();
        let bottle_env = bottle.environment(host);
        let bottle_val = |k: &str| {
            bottle_env
                .iter()
                .find(|(bk, _)| bk == k)
                .map(|(_, v)| v.clone())
        };

        let mut env: BTreeMap<String, String> = BTreeMap::new();
        let mut env_remove: Vec<String> = vec!["PYTHONPATH".into(), "WINEDLLPATH".into()];
        // 0. Backend defaults, so the bottle can override them.
        for (k, v) in &plan.env {
            env.insert(k.clone(), v.clone());
        }
        if matches!(
            plan.backend,
            GraphicsBackend::Dxvk | GraphicsBackend::MoltenVk
        ) {
            if let Some(icd) = self
                .runtimes
                .component("moltenvk")
                .ok()
                .and_then(|c| graphics::moltenvk_icd(&c))
            {
                let icd = icd.to_string_lossy().into_owned();
                env.insert("VK_DRIVER_FILES".into(), icd.clone());
                env.insert("VK_ICD_FILENAMES".into(), icd);
            }
        }
        if bottle.flag(FLAG_METAL_HUD) == Some(true) {
            env.insert("MTL_HUD_ENABLED".into(), "1".into());
        }
        let mut extra_overrides: Vec<(String, String)> = Vec::new();
        if bottle.flag(FLAG_DLSS) == Some(true) {
            if !plan.backend.supports_dlss() {
                warnings.push(format!(
                    "DLSS needs the D3DMetal or DXMT backend, not {}",
                    plan.backend
                ));
            } else if !crate::doctor::is_apple_silicon() || macos_major() < 14 {
                warnings.push("DLSS needs Apple silicon and macOS 14 (Sonoma) or later".into());
            } else if plan.backend == GraphicsBackend::D3DMetal {
                // GPTK's D3DMetal maps DLSS onto MetalFX.
                env.insert("D3DM_ENABLE_METALFX".into(), "1".into());
                extra_overrides.push(("nvapi64".into(), "b".into()));
                extra_overrides.push(("nvngx".into(), "b".into()));
            } else {
                // DXMT ships nvapi64/nvngx and maps DLSS onto MetalFX.
                env.insert("DXMT_ENABLE_NVEXT".into(), "1".into());
            }
        }
        // 1. Bottle variables first so computed values below win.
        for (k, v) in &bottle_env {
            env.insert(k.clone(), v.clone());
        }
        if let Some(r) = &rule {
            for (k, v) in &r.env {
                env.insert(k.clone(), v.clone());
            }
        }
        // 2. Computed environment.
        env.insert(
            "WINEPREFIX".into(),
            bottle.path.to_string_lossy().into_owned(),
        );
        env.insert(
            "WINELOADER".into(),
            runtime.wine.to_string_lossy().into_owned(),
        );
        env.insert(
            "WINESERVER".into(),
            runtime.wineserver.to_string_lossy().into_owned(),
        );
        let path = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin:/usr/sbin:/sbin".into());
        env.insert(
            "PATH".into(),
            format!("{}:{}", runtime.bin_dir().display(), path),
        );
        env.insert("CR_BOTTLE".into(), bottle.name.clone());
        env.insert("CR_RUNTIME".into(), runtime.name.clone());
        match requested {
            Some(b) => env.insert(BACKEND_VAR.into(), b.to_string()),
            None => env.remove(BACKEND_VAR),
        };
        env.insert(ACTIVE_BACKEND_VAR.into(), plan.backend.to_string());
        // Rosetta-only tweaks; an arm64-native Wine host does not run under Rosetta.
        if runtime.host_arch.needs_rosetta() {
            // .NET 7/8 W^X breaks under Rosetta (CrossOver sets the same).
            env.insert("DOTNET_EnableWriteXorExecute".into(), "0".into());
            // Advertise AVX to x86_64 code under Rosetta unless explicitly disabled
            // ("0" or empty means unset, because Rosetta treats any value as on).
            match bottle_val("ROSETTA_ADVERTISE_AVX").or_else(|| host("ROSETTA_ADVERTISE_AVX")) {
                Some(v) if v.is_empty() || v == "0" => {
                    env.remove("ROSETTA_ADVERTISE_AVX");
                    env_remove.push("ROSETTA_ADVERTISE_AVX".into());
                }
                _ => {
                    env.insert("ROSETTA_ADVERTISE_AVX".into(), "1".into());
                }
            }
        }
        let debug = opts
            .debug
            .clone()
            .or_else(|| bottle_val("WINEDEBUG"))
            .unwrap_or_else(|| {
                if opts.log_file.is_some() {
                    LOG_DEBUG_CHANNELS.into()
                } else if opts.capture || opts.detach {
                    CAPTURE_DEBUG_CHANNELS.into()
                } else {
                    "-all".into()
                }
            });
        env.insert("WINEDEBUG".into(), debug);
        let mut bottle_overrides = bottle.dll_overrides();
        if bottle.template_revision() < 4 {
            // Takes effect now; the BuiltinXInput step saves it.
            crate::template::builtin_xinput(&mut bottle_overrides);
        }
        let overrides = merge_dll_overrides(&[
            plan.overrides.clone(),
            extra_overrides,
            bottle_overrides,
            parse_dll_overrides(&bottle_val("WINEDLLOVERRIDES").unwrap_or_default()),
            parse_dll_overrides(
                rule.as_ref()
                    .and_then(|r| r.dll_overrides.as_deref())
                    .unwrap_or(""),
            ),
            parse_dll_overrides(opts.dll_overrides.as_deref().unwrap_or("")),
        ]);
        if overrides.is_empty() {
            // Like CrossOver's launcher, never inherit the caller's value.
            env.remove("WINEDLLOVERRIDES");
            env_remove.push("WINEDLLOVERRIDES".into());
        } else {
            env.insert("WINEDLLOVERRIDES".into(), overrides);
        }
        if mode.runs_wine() {
            // Keep winemenubuilder's XDG output inside the bottle; phase 2
            // turns it into launchers.
            let xdg = bottle.desktopdata().join("xdg");
            env.insert(
                "XDG_DATA_HOME".into(),
                xdg.join("data").to_string_lossy().into_owned(),
            );
            env.insert(
                "XDG_CONFIG_HOME".into(),
                xdg.join("config").to_string_lossy().into_owned(),
            );
        }
        for (k, v) in &opts.extra_env {
            env.insert(k.clone(), v.clone());
        }
        env_remove.retain(|k| !env.contains_key(k));

        let argv = build_argv(&runtime, &mode, opts.wait);
        let needs_upgrade =
            !opts.no_upgrade && bottle.runtime_stamp() != Some(runtime.stamp().as_str());
        let template_steps = if opts.no_upgrade || !mode.runs_wine() || bottle.is_managed() {
            Vec::new()
        } else {
            crate::template::upgrade_steps(bottle.template_revision())
        };
        let want_retina = bottle.flag(FLAG_HIGH_RES).unwrap_or(false);
        let applied_retina = bottle.flag(FLAG_HIGH_RES_APPLIED).unwrap_or(false);
        let retina_update = (mode.runs_wine()
            && !matches!(mode, RunMode::Wineserver { .. })
            && want_retina != applied_retina)
            .then_some(want_retina);
        let workdir = resolve_workdir(opts.workdir.as_deref(), &bottle);
        Ok(PreparedLaunch {
            timeout: opts.timeout,
            bottle,
            runtime,
            requested_backend: requested,
            backend: plan.backend,
            plan,
            env,
            env_remove,
            argv,
            workdir,
            log_file: opts.log_file.clone(),
            detach: opts.detach,
            capture: opts.capture || opts.detach,
            watch: DETACH_WATCH,
            needs_upgrade,
            compat_rule: rule.map(|r| r.id),
            mode_emulation,
            old_directx,
            auto_backend,
            template_steps,
            retina_update,
            warnings,
        })
    }

    fn mode_emulation_warning(&self, bottle: &Bottle, runtime: &WineRuntime, old: bool) -> String {
        let why = if old {
            "this is an old DirectX game and may quit with an \"unsupported resolution\" error"
        } else {
            "the bottle asks for classic-resolution emulation"
        };
        let fix = match self.runtimes.mode_emulation_runtime() {
            Some(m) => format!(
                "run `crossreverse bottle set {} emulate-modes on` to move the bottle to '{}'",
                bottle.name, m.name
            ),
            None => "install Wine 10 or later (e.g. `crossreverse runtime install`) to fix it"
                .to_string(),
        };
        format!(
            "{why}, but runtime '{}' can't fake classic resolutions like 640x480 (needs Wine 10+); {fix}",
            runtime.name
        )
    }

    /// Sets a bottle's classic-resolution emulation (`None` = automatic).
    /// Turning it on when the bottle's runtime is too old moves the bottle to
    /// a runtime that supports it (its prefix is upgraded on the next
    /// launch) and returns that runtime's name.
    pub fn set_mode_emulation(
        &self,
        bottle_name: &str,
        value: Option<bool>,
    ) -> Result<Option<String>> {
        let mut bottle = self.store.open(Some(bottle_name))?;
        let _lock = BottleLock::acquire(&bottle.path)?;
        bottle.reload()?;
        let mut moved = None;
        if value == Some(true) {
            let current = self.runtime_for(&bottle, None)?;
            if !current.supports_mode_emulation() {
                let modern = self.runtimes.mode_emulation_runtime().ok_or_else(|| {
                    Error::Unsupported(format!(
                        "runtime '{}' can't emulate classic resolutions and no Wine 10+ runtime is installed",
                        current.name
                    ))
                })?;
                if bottle.arch() == WineArch::Win32 && !modern.supports_win32_prefix() {
                    return Err(Error::Unsupported(format!(
                        "runtime '{}' does not support 32-bit bottles",
                        modern.name
                    )));
                }
                bottle.set_bottle_value("Runtime", &modern.name);
                moved = Some(modern.name);
            }
        }
        bottle.set_mode_emulation(value);
        bottle.save()?;
        Ok(moved)
    }

    /// Runs a helper command (`wine <args>`) with the launch's environment.
    fn helper(&self, p: &PreparedLaunch, args: &[&str], what: &str) -> Result<()> {
        let mut h = p.clone();
        h.argv = std::iter::once(p.runtime.wine.clone().into_os_string())
            .chain(args.iter().map(OsString::from))
            .collect();
        h.detach = false;
        run_checked(&h, what)
    }

    /// Applies template migrations (caller holds the lock). Returns
    /// whether launchers need rebuilding.
    fn apply_template_steps(&self, p: &mut PreparedLaunch) -> Result<bool> {
        let mut resync = false;
        let mut notes = Vec::new();
        for step in p.template_steps.clone() {
            match step {
                UpgradeStep::EnsureMenuMode => {
                    if p.bottle.config.get(SECTION_BOTTLE, "MenuMode").is_none() {
                        p.bottle.set_bottle_value("MenuMode", "install");
                    }
                }
                UpgradeStep::ReapplyWindowsVersion => {
                    if let Some(t) = p
                        .bottle
                        .template()
                        .and_then(|t| crate::template::find(t).ok())
                    {
                        let v = p
                            .bottle
                            .windows_version()
                            .unwrap_or(t.windows_version)
                            .to_string();
                        self.helper(p, &["winecfg", "-v", &v], "winecfg -v")?;
                    }
                }
                UpgradeStep::RefreshBackendLinks => {
                    for comp in ["dxvk", "dxmt", "moltenvk"] {
                        if let Ok(c) = self.runtimes.component(comp) {
                            if let Ok(Some(problems)) = c.verify_manifest() {
                                notes.extend(
                                    problems
                                        .into_iter()
                                        .map(|x| format!("component {comp}: {x}")),
                                );
                            }
                        }
                    }
                }
                UpgradeStep::ResyncLaunchers => resync = true,
                UpgradeStep::BuiltinXInput => {
                    let mut o = p.bottle.dll_overrides();
                    if crate::template::builtin_xinput(&mut o) {
                        for (dll, mode) in o
                            .iter()
                            .filter(|(d, _)| d.eq_ignore_ascii_case("xinput1_3"))
                        {
                            p.bottle.config.set(SECTION_DLL, dll, mode);
                        }
                    }
                }
            }
        }
        p.bottle
            .set_bottle_value("TemplateRevision", &TEMPLATE_REVISION.to_string());
        if !notes.is_empty() {
            p.warnings.extend(notes.iter().cloned());
            log_hook_problems(&p.bottle, notes);
        }
        Ok(resync)
    }

    /// Runs a short query inside the bottle and returns its exit code and
    /// standard output. No setup or upgrade runs first and the bottle lock is
    /// not taken, so it is safe while programs are running. Gives up (and
    /// kills the command) after `limit`.
    pub fn capture(
        &self,
        bottle: &str,
        mode: RunMode,
        limit: Duration,
    ) -> Result<(Option<i32>, String)> {
        let opts = LaunchOptions {
            no_upgrade: true,
            ..Default::default()
        };
        let p = self.prepare(Some(bottle), mode, &opts)?;
        let mut c = command(&p);
        c.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = c.spawn().at(&p.argv[0])?;
        // Read on a thread so a chatty command cannot fill the pipe and stall.
        let mut out = child.stdout.take();
        let reader = std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(o) = out.as_mut() {
                let mut b = Vec::new();
                let _ = std::io::Read::read_to_end(o, &mut b);
                s = String::from_utf8_lossy(&b).into_owned();
            }
            s
        });
        let status = wait_limited(&mut child, limit, &p.argv[0])?;
        let text = reader.join().unwrap_or_default();
        Ok((status.and_then(|s| s.code()), text))
    }

    /// Runs a prepared launch and waits for it. Callers that can tell the
    /// user what went wrong should use [`Launcher::execute_reported`].
    pub fn execute(&self, p: PreparedLaunch) -> Result<ExitStatus> {
        let r = self.execute_reported(p)?;
        Ok(r.status
            .unwrap_or_else(|| std::os::unix::process::ExitStatusExt::from_raw(0)))
    }

    /// Runs a prepared launch and reports how it went: its exit, the log it
    /// left (when output was captured) and, if it failed, why. A detached
    /// launch is watched for [`PreparedLaunch::watch`] so a program that dies at
    /// startup is reported instead of "started".
    pub fn execute_reported(&self, mut p: PreparedLaunch) -> Result<LaunchReport> {
        let mut resync = false;
        {
            let _lock = BottleLock::acquire_within(&p.bottle.path, LOCK_WAIT)?;
            p.bottle.reload()?;
            let mut dirty = false;
            if p.needs_upgrade {
                // CrossOver re-runs its template "setup --upgrade" when the
                // product build changes; for upstream Wine that is wineboot -u.
                let mut up = p.clone();
                up.argv = vec![
                    p.runtime.wine.clone().into(),
                    "wineboot".into(),
                    "-u".into(),
                ];
                run_checked(&up, "wineboot -u")?;
                wait_wineserver(&p)?;
                p.bottle
                    .set_bottle_value("RuntimeStamp", &p.runtime.stamp());
                p.bottle.set_bottle_value("Runtime", &p.runtime.name);
                dirty = true;
                log_hook_problems(
                    &p.bottle,
                    crate::hooks::run(
                        &self.settings.user_dir,
                        &p.bottle.path,
                        &p.bottle.name,
                        "upgrade",
                        &[],
                    ),
                );
            }
            if !p.template_steps.is_empty() {
                resync = self.apply_template_steps(&mut p)?;
                dirty = true;
            }
            if let Some(on) = p.retina_update {
                let (mode, dpi) = if on { ("y", "192") } else { ("n", "96") };
                self.helper(
                    &p,
                    &[
                        "reg",
                        "add",
                        "HKCU\\Software\\Wine\\Mac Driver",
                        "/v",
                        "RetinaMode",
                        "/t",
                        "REG_SZ",
                        "/d",
                        mode,
                        "/f",
                    ],
                    "reg add RetinaMode",
                )?;
                self.helper(
                    &p,
                    &[
                        "reg",
                        "add",
                        "HKCU\\Control Panel\\Desktop",
                        "/v",
                        "LogPixels",
                        "/t",
                        "REG_DWORD",
                        "/d",
                        dpi,
                        "/f",
                    ],
                    "reg add LogPixels",
                )?;
                p.bottle.set_flag(FLAG_HIGH_RES_APPLIED, Some(on));
                dirty = true;
            }
            let links = if p.plan.links.is_empty() {
                None
            } else {
                Some(&p.plan)
            };
            dirty |= p.bottle.apply_backend_links(links)?;
            if let Some(on) = p.mode_emulation {
                if p.bottle.mode_emulation_applied() != Some(on) {
                    let mut reg = p.clone();
                    reg.detach = false;
                    reg.argv = mode_emulation_argv(&p.runtime, on);
                    run_checked(&reg, "reg add EmulateModeset")?;
                    p.bottle
                        .set_bottle_value("EmulateModesApplied", if on { "on" } else { "off" });
                    dirty = true;
                }
            }
            if dirty {
                p.bottle.save()?;
            }
        }
        if resync
            && p.bottle
                .desktopdata()
                .join(crate::desktop::LAUNCHERS_STATE)
                .exists()
        {
            if let Err(e) =
                crate::desktop::sync(&p.bottle, &self.settings.launchers_dir(), &cli_executable())
            {
                log_hook_problems(&p.bottle, vec![format!("launcher resync failed: {e}")]);
            }
        }
        if p.log_file.is_none() && p.capture {
            // Best effort: a missing log must never stop the program.
            p.log_file = crate::logs::new_log_path(&p.bottle, &launch_label(&p.argv)).ok();
        }
        let started = Instant::now();
        let mut child = spawn(&p)?;
        let status = if p.detach {
            let status = wait_up_to(&mut child, p.watch).at(&p.argv[0])?;
            if status.is_none() {
                // Reap it when it ends, so it doesn't linger as a zombie.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            status
        } else if let Some(limit) = p.timeout {
            let Some(status) = wait_limited(&mut child, limit, &p.argv[0])? else {
                return Err(Error::CommandFailed {
                    command: launch_label(&p.argv),
                    status: format!(
                        "timed out after {} minutes and was stopped",
                        limit.as_secs() / 60
                    ),
                });
            };
            Some(status)
        } else {
            Some(child.wait().at(&p.argv[0])?)
        };
        let output = match p.log_file.as_deref() {
            // It quit while being watched: let the last lines arrive.
            Some(l) if p.detach && status.is_some() => {
                crate::diagnose::read_settled(l, LOG_READ_BYTES)
            }
            Some(l) => crate::diagnose::read_output(l, LOG_READ_BYTES),
            None => String::new(),
        };
        Ok(LaunchReport::new(
            status,
            p.log_file.clone(),
            &output,
            started.elapsed(),
            p.watch,
        ))
    }

    /// Creates and initialises a bottle from `template` (CrossOver:
    /// `cxbottle --create --template ...`). On failure the half-made
    /// directory is removed.
    pub fn create_bottle(
        &self,
        name: &str,
        template: &Template,
        runtime_name: Option<&str>,
        description: Option<&str>,
        dll_overrides: Option<&str>,
    ) -> Result<Bottle> {
        let bottle =
            self.create_prefix(name, template, runtime_name, description, dll_overrides)?;
        self.run_create_hooks(&bottle, template);
        Ok(bottle)
    }

    pub(crate) fn run_create_hooks(&self, b: &Bottle, template: &Template) {
        log_hook_problems(
            b,
            crate::hooks::run(
                &self.settings.user_dir,
                &b.path,
                &b.name,
                "create",
                &[template.id],
            ),
        );
    }

    /// The runtime a new bottle would use, if it can run `template`.
    pub(crate) fn runtime_for_new(
        &self,
        template: &Template,
        runtime_name: Option<&str>,
    ) -> Result<WineRuntime> {
        let runtime = self
            .runtimes
            .resolve(runtime_name, self.settings.default_runtime())?;
        if template.arch == WineArch::Win32 && !runtime.supports_win32_prefix() {
            return Err(Error::Unsupported(format!(
                "runtime '{}' ({}) only supports 64-bit bottles; pick a *_64 template",
                runtime.name,
                runtime.layout.as_str()
            )));
        }
        Ok(runtime)
    }

    /// [`Self::create_bottle`] without the user's `create` hooks. With no
    /// `dll_overrides`, Wine Mono and Gecko are installed when the runtime
    /// ships them.
    pub(crate) fn create_prefix(
        &self,
        name: &str,
        template: &Template,
        runtime_name: Option<&str>,
        description: Option<&str>,
        dll_overrides: Option<&str>,
    ) -> Result<Bottle> {
        let runtime = self.runtime_for_new(template, runtime_name)?;
        let skip = init_overrides(&runtime);
        let dll_overrides = dll_overrides.or(skip.as_deref());
        let path = self.store.create_dir(name)?;
        let result = self.init_bottle(name, &path, template, &runtime, description, dll_overrides);
        if result.is_err() {
            let _ = fs::remove_dir_all(&path);
        }
        result
    }

    /// Sets the bottle's Windows version and waits for it to be written.
    pub(crate) fn set_windows_version(&self, name: &str, version: &str) -> Result<()> {
        let opts = LaunchOptions {
            no_upgrade: true,
            ..Default::default()
        };
        let p = self.prepare(
            Some(name),
            RunMode::Exe {
                program: "winecfg".into(),
                args: vec!["-v".into(), version.into()],
            },
            &opts,
        )?;
        run_checked(&p, "winecfg -v")?;
        wait_wineserver(&p)
    }

    /// Waits for the bottle's Wine processes to finish; with `kill`, ends
    /// them first.
    pub(crate) fn shut_down(&self, name: &str, kill: bool) -> Result<()> {
        let opts = LaunchOptions {
            no_upgrade: true,
            ..Default::default()
        };
        let mut p = self.prepare(
            Some(name),
            RunMode::Wineserver {
                args: vec!["-k".into()],
            },
            &opts,
        )?;
        if kill {
            // Fails when nothing is running, which is fine.
            let mut child = spawn(&p)?;
            wait_limited(&mut child, WINESERVER_FLUSH_TIMEOUT, &p.argv[0])?;
        }
        p.argv.truncate(1);
        wait_wineserver(&p)
    }

    fn init_bottle(
        &self,
        name: &str,
        path: &Path,
        template: &Template,
        runtime: &WineRuntime,
        description: Option<&str>,
        dll_overrides: Option<&str>,
    ) -> Result<Bottle> {
        let mut bottle = Bottle::open(name, path)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        bottle
            .config
            .set(SECTION_BOTTLE, "BottleID", &new_bottle_id(now));
        bottle
            .config
            .set(SECTION_BOTTLE, "Created", &now.to_string());
        bottle.config.set(SECTION_BOTTLE, "Template", template.id);
        bottle
            .config
            .set(SECTION_BOTTLE, "WindowsVersion", template.windows_version);
        bottle
            .config
            .set(SECTION_BOTTLE, "WineArch", template.arch.as_str());
        bottle.config.set(SECTION_BOTTLE, "Runtime", &runtime.name);
        // Keep launchers in sync after programs run (CrossOver MenuMode).
        bottle.config.set(SECTION_BOTTLE, "MenuMode", "install");
        bottle.config.set(
            SECTION_BOTTLE,
            "TemplateRevision",
            &TEMPLATE_REVISION.to_string(),
        );
        bottle.config.set(SECTION_BOTTLE, FLAG_AUTO_GRAPHICS, "on");
        if let Some(d) = description {
            bottle.config.set(SECTION_BOTTLE, "Description", d);
        }
        bottle.save()?;
        // Mark the directory as a bottle immediately (wineserver writes the
        // real system.reg late; CrossOver touches it for the same reason).
        let marker = path.join(BOTTLE_MARKER);
        fs::write(
            &marker,
            format!(
                "WINE REGISTRY Version 2\n#arch={}\n",
                template.arch.as_str()
            ),
        )
        .at(&marker)?;

        let _lock = BottleLock::acquire(path)?;
        // Overrides used only while initialising, e.g. "mscoree,mshtml=" to
        // skip the Mono/Gecko install prompts.
        let opts = LaunchOptions {
            no_upgrade: true,
            runtime: Some(runtime.name.clone()),
            dll_overrides: dll_overrides.map(str::to_string),
            ..Default::default()
        };
        let mut p = self.prepare(
            Some(name),
            RunMode::Exe {
                program: "wineboot".into(),
                args: vec!["--init".into()],
            },
            &opts,
        )?;
        p.env
            .insert("WINEARCH".into(), template.arch.as_str().into());
        run_checked(&p, "wineboot --init")?;
        p.argv = build_argv(
            runtime,
            &RunMode::Exe {
                program: "winecfg".into(),
                args: vec!["-v".into(), template.windows_version.into()],
            },
            false,
        );
        run_checked(&p, "winecfg -v")?;
        wait_wineserver(&p)?;

        bottle.reload()?;
        bottle.set_bottle_value("RuntimeStamp", &runtime.stamp());
        bottle.save()?;
        Ok(bottle)
    }
}

/// `WINEDLLOVERRIDES` for `wineboot --init`: turns off the Mono and Gecko
/// steps a runtime does not ship, which would otherwise stop at a download
/// prompt.
fn init_overrides(rt: &WineRuntime) -> Option<String> {
    let ships = |name: &str| {
        fs::read_dir(rt.root.join("share/wine").join(name))
            .is_ok_and(|mut entries| entries.next().is_some())
    };
    let off: Vec<&str> = [("mono", "mscoree"), ("gecko", "mshtml")]
        .into_iter()
        .filter(|(dir, _)| !ships(dir))
        .map(|(_, dll)| dll)
        .collect();
    (!off.is_empty()).then(|| format!("{}=", off.join(",")))
}

/// Hook failures never abort; they are appended to desktopdata/hooks.log.
fn log_hook_problems(bottle: &Bottle, problems: Vec<String>) {
    if problems.is_empty() {
        return;
    }
    let _ = fs::create_dir_all(bottle.desktopdata());
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(bottle.desktopdata().join("hooks.log"))
    {
        use std::io::Write;
        for p in problems {
            let _ = writeln!(f, "{p}");
        }
    }
}

fn build_argv(rt: &WineRuntime, mode: &RunMode, wait: bool) -> Vec<OsString> {
    let mut v: Vec<OsString> = Vec::new();
    match mode {
        RunMode::Exe { program, args } => {
            v.push(rt.wine.clone().into());
            v.push(program.into());
            v.extend(args.iter().map(OsString::from));
        }
        RunMode::Start { document } => {
            v.push(rt.wine.clone().into());
            v.push("start".into());
            if wait {
                v.push("/wait".into());
            }
            if Path::new(document).exists() {
                v.push("/unix".into());
            }
            v.push(document.into());
        }
        RunMode::Unix { program, args } => {
            v.push(program.into());
            v.extend(args.iter().map(OsString::from));
        }
        RunMode::Wineserver { args } => {
            v.push(rt.wineserver.clone().into());
            v.extend(args.iter().map(OsString::from));
        }
    }
    v
}

/// `wine reg add HKCU\Software\Wine\X11 Driver /v EmulateModeset ...`;
/// win32u reads this key for every display driver, the Mac one included.
fn mode_emulation_argv(rt: &WineRuntime, on: bool) -> Vec<OsString> {
    [
        "reg",
        "add",
        r"HKCU\Software\Wine\X11 Driver",
        "/v",
        "EmulateModeset",
        "/t",
        "REG_SZ",
        "/d",
        if on { "y" } else { "n" },
        "/f",
    ]
    .iter()
    .fold(vec![rt.wine.clone().into_os_string()], |mut v, a| {
        v.push(a.into());
        v
    })
}

/// Resolves the working directory, converting Windows paths (e.g. `Z:\Users\...`)
/// to their Unix equivalents via the bottle's dosdevices symlinks.
fn resolve_workdir(workdir: Option<&Path>, bottle: &Bottle) -> Option<PathBuf> {
    let wd = workdir?;
    let s = wd.to_string_lossy();
    // Windows path: single drive letter, colon, then backslash or forward slash.
    let bytes = s.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        crate::desktop::windows_to_unix(&bottle.path, &s).or_else(|| Some(wd.to_path_buf()))
    } else {
        Some(wd.to_path_buf())
    }
}

/// The Unix path of the program a launch runs, when it can be found:
/// a Unix path, a Windows path inside the bottle, or a `.lnk` target.
fn program_unix_path(bottle: &Bottle, mode: &RunMode) -> Option<PathBuf> {
    let resolve = |prog: &str| {
        let p = Path::new(prog);
        if p.is_absolute() && p.is_file() {
            Some(p.to_path_buf())
        } else {
            crate::desktop::windows_to_unix(&bottle.path, prog).filter(|p| p.is_file())
        }
    };
    match mode {
        RunMode::Exe { program, .. } => resolve(program),
        RunMode::Start { document } if document.to_ascii_lowercase().ends_with(".lnk") => {
            let data = fs::read(document)
                .ok()
                .or_else(|| fs::read(resolve(document)?).ok())?;
            resolve(&crate::lnk::parse(&data)?.target?)
        }
        _ => None,
    }
}

fn command(p: &PreparedLaunch) -> Command {
    let mut c = Command::new(&p.argv[0]);
    c.args(&p.argv[1..]);
    for k in &p.env_remove {
        c.env_remove(k);
    }
    c.envs(&p.env);
    if let Some(d) = &p.workdir {
        c.current_dir(d);
    }
    c
}

fn spawn(p: &PreparedLaunch) -> Result<std::process::Child> {
    // Validate the working directory early so a missing workdir does not
    // produce a misleading "wine64: No such file or directory" error.
    if let Some(d) = &p.workdir {
        if !d.exists() {
            return Err(crate::error::Error::Io {
                path: d.clone(),
                source: std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "working directory not found",
                ),
            });
        }
    }
    let mut c = command(p);
    if let Some(log) = &p.log_file {
        let f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .at(log)?;
        let f2 = f.try_clone().at(log)?;
        c.stdout(Stdio::from(f)).stderr(Stdio::from(f2));
    } else if p.detach {
        c.stdout(Stdio::null()).stderr(Stdio::null());
    }
    if p.detach {
        use std::os::unix::process::CommandExt;
        c.stdin(Stdio::null()).process_group(0);
    }
    c.spawn().at(&p.argv[0])
}

/// Longest a setup step (`wineboot`, `reg add`, `winecfg`) may take while the
/// bottle lock is held. Past this the step is killed, so one stuck Wine
/// process cannot freeze every later launch of the bottle.
const SETUP_STEP_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// How long to wait for the wineserver to exit and flush the registry.
const WINESERVER_FLUSH_TIMEOUT: Duration = Duration::from_secs(2 * 60);

/// How long a launch waits for another process to finish setting the bottle
/// up before it reports the bottle as busy.
const LOCK_WAIT: Duration = Duration::from_secs(5 * 60);

/// Waits for `child` for at most `limit`; kills it and returns `None` when
/// it runs longer.
fn wait_limited(
    child: &mut std::process::Child,
    limit: Duration,
    program: &OsString,
) -> Result<Option<ExitStatus>> {
    let began = Instant::now();
    loop {
        if let Some(s) = child.try_wait().at(program)? {
            return Ok(Some(s));
        }
        if began.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn run_checked(p: &PreparedLaunch, what: &str) -> Result<()> {
    let mut child = spawn(p)?;
    let Some(status) = wait_limited(&mut child, SETUP_STEP_TIMEOUT, &p.argv[0])? else {
        return Err(Error::CommandFailed {
            command: what.to_string(),
            status: format!(
                "timed out after {} minutes and was stopped",
                SETUP_STEP_TIMEOUT.as_secs() / 60
            ),
        });
    };
    if status.success() {
        Ok(())
    } else {
        Err(Error::CommandFailed {
            command: what.to_string(),
            status: status.to_string(),
        })
    }
}

/// The outcome of one launch.
#[derive(Debug, Clone)]
pub struct LaunchReport {
    /// How it ended; `None` while a detached program was still running when
    /// the watch ended.
    pub status: Option<ExitStatus>,
    /// Where its output was captured.
    pub log_file: Option<PathBuf>,
    pub elapsed: Duration,
    /// An exit sooner than this counts as dying at startup.
    pub watch: Duration,
    pub diagnosis: Diagnosis,
}

impl LaunchReport {
    fn new(
        status: Option<ExitStatus>,
        log_file: Option<PathBuf>,
        output: &str,
        elapsed: Duration,
        watch: Duration,
    ) -> Self {
        let ended = status.map_or(Ended::Running, Ended::from_status);
        let mut diagnosis = crate::diagnose::analyze(output, ended);
        // A program that is still running has not failed, whatever noise it
        // logged so far.
        if ended == Ended::Running {
            diagnosis.findings.retain(|f| !f.fatal);
        }
        LaunchReport {
            status,
            log_file,
            elapsed,
            watch,
            diagnosis,
        }
    }

    /// Still running after the watch window.
    pub fn running(&self) -> bool {
        self.status.is_none()
    }

    /// The program did not run: it failed outright, or it ended at once and
    /// its output names a fatal cause even though it exited cleanly.
    pub fn failed(&self) -> bool {
        match self.status {
            None => false,
            Some(s) => {
                Ended::from_status(s).is_failure()
                    || (self.elapsed < self.watch && self.diagnosis.has_fatal())
            }
        }
    }

    /// What to tell the user about a failure: the cause, what to try and
    /// where the log is. `None` when the launch did not fail.
    pub fn failure_message(&self) -> Option<String> {
        if !self.failed() {
            return None;
        }
        let mut s = String::from("The program did not run.\n");
        let why = self.diagnosis.explain();
        if !why.is_empty() {
            s.push_str(&why);
            s.push('\n');
        }
        if let Some(l) = &self.log_file {
            s.push_str(&format!("Log: {}", l.display()));
        }
        Some(s.trim_end().to_string())
    }
}

/// A short name for a launch's log file: the program being run.
fn launch_label(argv: &[OsString]) -> String {
    argv.iter()
        .skip(1)
        .map(|a| a.to_string_lossy())
        .filter(|a| a != "start")
        .find(|a| !a.starts_with('-') && !a.starts_with('/') || a.contains('.'))
        .map(|a| a.into_owned())
        .unwrap_or_else(|| "run".into())
}

/// Waits for a child for at most `limit`; `None` if it is still running.
fn wait_up_to(child: &mut std::process::Child, limit: Duration) -> io::Result<Option<ExitStatus>> {
    let end = Instant::now() + limit;
    loop {
        if let Some(s) = child.try_wait()? {
            return Ok(Some(s));
        }
        if Instant::now() >= end {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Waits for the bottle's wineserver to exit so the registry is flushed.
/// Gives up quietly after [`WINESERVER_FLUSH_TIMEOUT`]: the wait only makes
/// sure files are written, and a program still running in the bottle keeps
/// the wineserver alive on purpose.
fn wait_wineserver(p: &PreparedLaunch) -> Result<()> {
    let mut w = p.clone();
    w.argv = build_argv(
        &p.runtime,
        &RunMode::Wineserver {
            args: vec!["-w".into()],
        },
        false,
    );
    let mut child = spawn(&w)?;
    match wait_limited(&mut child, WINESERVER_FLUSH_TIMEOUT, &w.argv[0])? {
        Some(s) if !s.success() => Err(Error::CommandFailed {
            command: "wineserver -w".into(),
            status: s.to_string(),
        }),
        _ => Ok(()),
    }
}

/// Parses `a,b=n,b;c=d` style `WINEDLLOVERRIDES` into `(dll, mode)` pairs.
pub fn parse_dll_overrides(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for part in s.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let (dlls, mode) = match part.split_once('=') {
            Some((d, m)) => (d, m.trim()),
            None => (part, ""),
        };
        for dll in dlls.split(',').map(str::trim).filter(|d| !d.is_empty()) {
            out.push((dll.to_string(), mode.to_string()));
        }
    }
    out
}

/// Merges override layers (later wins per DLL, case-insensitive) and
/// renders them in `WINEDLLOVERRIDES` syntax, grouping DLLs by mode.
pub fn merge_dll_overrides(layers: &[Vec<(String, String)>]) -> String {
    let mut merged: Vec<(String, String)> = Vec::new();
    for layer in layers {
        for (dll, mode) in layer {
            let key = dll.to_ascii_lowercase();
            match merged.iter_mut().find(|(d, _)| *d == key) {
                Some(e) => e.1 = mode.clone(),
                None => merged.push((key, mode.clone())),
            }
        }
    }
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for (dll, mode) in merged {
        match groups.iter_mut().find(|(m, _)| *m == mode) {
            Some(g) => g.1.push(dll),
            None => groups.push((mode, vec![dll])),
        }
    }
    groups
        .into_iter()
        .map(|(m, dlls)| format!("{}={}", dlls.join(","), m))
        .collect::<Vec<_>>()
        .join(";")
}

/// A fresh bottle id based on the current time.
pub fn new_bottle_id_now() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    new_bottle_id(now)
}

/// Path of the `crossreverse` CLI that launchers should call:
/// `$CROSSREVERSE_CLI`, this executable if it is the CLI, else a
/// `crossreverse` next to it (the GUI inside the app bundle).
pub fn cli_executable() -> PathBuf {
    if let Some(p) = std::env::var_os("CROSSREVERSE_CLI") {
        return PathBuf::from(p);
    }
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("crossreverse"));
    if exe.file_name().is_some_and(|n| n == "crossreverse") {
        return exe;
    }
    exe.with_file_name("crossreverse")
}

fn new_bottle_id(now: u64) -> String {
    let mut x = now ^ ((std::process::id() as u64) << 32) ^ 0x9E37_79B9_7F4A_7C15;
    let addr = &x as *const u64 as u64;
    x ^= addr.rotate_left(17);
    // xorshift64* for a few rounds; uniqueness, not secrecy, is the goal.
    let mut next = || {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };
    let (a, b) = (next(), next());
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        a >> 32,
        (a >> 16) & 0xffff,
        a & 0x0fff,
        ((b >> 48) & 0x3fff) | 0x8000,
        b & 0xffff_ffff_ffff
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bottle::{SECTION_DLL, SECTION_ENV};
    use crate::runtime::testutil::fake_runtime;

    struct Env {
        _t: tempfile::TempDir,
        settings: Settings,
        store: BottleStore,
        runtimes: RuntimeRegistry,
    }

    fn setup(libs: &[&str], extra: &[&str]) -> Env {
        let t = tempfile::tempdir().unwrap();
        let user = t.path().join("home");
        fake_runtime(&t.path().join("rt"), &["wine", "wineserver"], libs, extra);
        let mut runtimes = RuntimeRegistry::load(&user).unwrap();
        runtimes.set_discovery(false);
        runtimes.add("rt", &t.path().join("rt")).unwrap();
        let settings = Settings::load(&user).unwrap();
        let store = BottleStore::new(settings.bottle_roots());
        let p = store.create_dir("b").unwrap();
        fs::write(p.join(BOTTLE_MARKER), "").unwrap();
        Env {
            _t: t,
            settings,
            store,
            runtimes,
        }
    }

    /// Adds a Wine 10+ style runtime whose `wine` logs its arguments.
    fn add_modern_runtime(e: &mut Env) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let root = e._t.path().join("modern");
        fake_runtime(&root, &["wine", "wineserver"], &["wined3d.so"], &[]);
        fs::write(
            root.join("lib/wine/x86_64-unix/win32u.so"),
            b"Software\\Wine\\X11 Driver\0EmulateModeset\0",
        )
        .unwrap();
        let log = e._t.path().join("wine.log");
        let wine = root.join("bin/wine");
        fs::write(
            &wine,
            format!("#!/bin/sh\necho \"$*\" >> '{}'\n", log.display()),
        )
        .unwrap();
        fs::set_permissions(&wine, fs::Permissions::from_mode(0o755)).unwrap();
        e.runtimes.add("modern", &root).unwrap();
        log
    }

    fn old_game(e: &Env) -> String {
        let exe = e._t.path().join("oldgame.exe");
        let pe = crate::pe::tests::synthetic_pe();
        let i = pe.windows(9).position(|w| w == b"D3D12.dll").unwrap();
        let mut pe = pe;
        pe[i..i + 9].copy_from_slice(b"DDRAW.dll");
        fs::write(&exe, pe).unwrap();
        exe.to_string_lossy().into_owned()
    }

    /// Replaces the registered runtime's `wine` with a script.
    fn set_wine_script(e: &Env, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let wine = e._t.path().join("rt/bin/wine");
        fs::write(&wine, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&wine, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn failed_launches_explain_themselves() {
        let e = setup(&["wined3d.so"], &[]);
        set_wine_script(
            &e,
            "case \"$1\" in wineboot|reg) exit 0;; esac\n\
echo 'err:module:import_dll Library VCRUNTIME140.dll (which is needed by app.exe) not found' >&2\nexit 1",
        );
        let l = Launcher::new(&e.settings, &e.store, &e.runtimes);
        let run = RunMode::Exe {
            program: "app.exe".into(),
            args: vec![],
        };

        // Detached (a launcher app): the failure is reported, not "started".
        let opts = LaunchOptions {
            detach: true,
            ..Default::default()
        };
        let p = l.prepare(Some("b"), run.clone(), &opts).unwrap();
        assert_eq!(p.env["WINEDEBUG"], CAPTURE_DEBUG_CHANNELS);
        let r = l.execute_reported(p).unwrap();
        assert!(r.failed() && !r.running());
        let msg = r.failure_message().unwrap();
        assert!(
            msg.contains("VCRUNTIME140.dll") && msg.contains("vcrun2022"),
            "{msg}"
        );
        assert!(r.log_file.as_ref().unwrap().exists());

        // Attached with capture (the GUI): same explanation.
        let opts = LaunchOptions {
            capture: true,
            ..Default::default()
        };
        let p = l.prepare(Some("b"), run.clone(), &opts).unwrap();
        let r = l.execute_reported(p).unwrap();
        assert!(r.failure_message().unwrap().contains("VCRUNTIME140.dll"));

        // A silent crash still says something, and a clean run says nothing.
        set_wine_script(&e, "case \"$1\" in wineboot|reg) exit 0;; esac\nexit 7");
        let p = l.prepare(Some("b"), run.clone(), &opts).unwrap();
        let msg = l.execute_reported(p).unwrap().failure_message().unwrap();
        assert!(msg.contains("exit code 7"), "{msg}");
        set_wine_script(&e, "exit 0");
        let p = l.prepare(Some("b"), run, &opts).unwrap();
        assert!(l.execute_reported(p).unwrap().failure_message().is_none());
    }

    #[test]
    fn old_directx_games_get_classic_resolutions() {
        let mut e = setup(&["wined3d.so"], &[]);
        let game = old_game(&e);
        let run = |program: &str| RunMode::Exe {
            program: program.into(),
            args: vec![],
        };
        let opts = LaunchOptions::default();

        // Only an old runtime: warn and point at the fix.
        let l = Launcher::new(&e.settings, &e.store, &e.runtimes);
        let p = l.prepare(Some("b"), run(&game), &opts).unwrap();
        assert!(p.old_directx && p.mode_emulation.is_none());
        assert!(
            p.warnings.iter().any(|w| w.contains("install Wine 10")),
            "{:?}",
            p.warnings
        );
        assert!(l.set_mode_emulation("b", Some(true)).is_err());

        let log = add_modern_runtime(&mut e);
        let l = Launcher::new(&e.settings, &e.store, &e.runtimes);
        let p = l.prepare(Some("b"), run(&game), &opts).unwrap();
        assert!(
            p.warnings
                .iter()
                .any(|w| w.contains("bottle set b emulate-modes on") && w.contains("'modern'")),
            "{:?}",
            p.warnings
        );

        // Turning it on moves the bottle to the modern runtime.
        assert_eq!(
            l.set_mode_emulation("b", Some(true)).unwrap().as_deref(),
            Some("modern")
        );
        let b = e.store.open(Some("b")).unwrap();
        assert_eq!(b.runtime_name(), Some("modern"));
        assert_eq!(b.mode_emulation(), Some(true));
        assert_eq!(l.set_mode_emulation("b", None).unwrap(), None);

        // Automatic: on for the old game, untouched for anything else.
        let p = l.prepare(Some("b"), run("notepad"), &opts).unwrap();
        assert_eq!(p.mode_emulation, None);
        let p = l.prepare(Some("b"), run(&game), &opts).unwrap();
        assert_eq!(p.mode_emulation, Some(true));
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);

        // Executing writes the registry value once, then remembers it.
        l.execute(p).unwrap();
        let p = l.prepare(Some("b"), run(&game), &opts).unwrap();
        l.execute(p).unwrap();
        let calls = fs::read_to_string(&log).unwrap();
        assert_eq!(
            calls
                .matches(
                    "reg add HKCU\\Software\\Wine\\X11 Driver /v EmulateModeset /t REG_SZ /d y /f"
                )
                .count(),
            1,
            "{calls}"
        );
        assert_eq!(calls.matches("oldgame.exe").count(), 2, "{calls}");
        let b = e.store.open(Some("b")).unwrap();
        assert_eq!(b.mode_emulation_applied(), Some(true));

        // Explicitly off writes "n".
        l.set_mode_emulation("b", Some(false)).unwrap();
        let p = l.prepare(Some("b"), run(&game), &opts).unwrap();
        assert_eq!(p.mode_emulation, Some(false));
        l.execute(p).unwrap();
        assert!(fs::read_to_string(&log)
            .unwrap()
            .contains("EmulateModeset /t REG_SZ /d n /f"));
    }

    #[test]
    fn a_stuck_program_is_stopped_at_the_time_limit() {
        let e = setup(&["wined3d.so"], &[]);
        set_wine_script(&e, "case \"$1\" in setup.exe) exec sleep 30;; esac");
        let l = Launcher::new(&e.settings, &e.store, &e.runtimes);
        let opts = LaunchOptions {
            timeout: Some(Duration::from_millis(300)),
            ..Default::default()
        };
        let run = RunMode::Exe {
            program: "setup.exe".into(),
            args: vec![],
        };
        let p = l.prepare(Some("b"), run, &opts).unwrap();
        let began = Instant::now();
        let error = l.execute(p).unwrap_err().to_string();
        assert!(error.contains("timed out"), "{error}");
        assert!(began.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn dll_override_parsing_and_merging() {
        let a = parse_dll_overrides("d3d11,dxgi=n,b; winemenubuilder.exe=d ;mshtml=");
        assert_eq!(a.len(), 4);
        assert_eq!(a[0], ("d3d11".into(), "n,b".into()));
        let merged = merge_dll_overrides(&[a, vec![("DXGI".into(), "b".into())]]);
        assert_eq!(merged, "d3d11=n,b;dxgi=b;winemenubuilder.exe=d;mshtml=");
    }

    #[test]
    fn prepares_environment_like_crossover_launcher() {
        let e = setup(&["wined3d.so"], &[]);
        let mut b = e.store.open(Some("b")).unwrap();
        b.config.set(SECTION_ENV, "MY_VAR", "x");
        b.config
            .set(SECTION_ENV, "WINEPREFIX", "/should/be/overridden");
        b.config.set(SECTION_DLL, "mshtml", "d");
        b.save().unwrap();
        let l = Launcher::new(&e.settings, &e.store, &e.runtimes);
        let opts = LaunchOptions {
            dll_overrides: Some("d3d9=n".into()),
            ..Default::default()
        };
        let p = l
            .prepare(
                Some("b"),
                RunMode::Exe {
                    program: "notepad".into(),
                    args: vec!["a.txt".into()],
                },
                &opts,
            )
            .unwrap();
        assert_eq!(p.env["WINEPREFIX"], b.path.to_string_lossy());
        assert_eq!(p.env["MY_VAR"], "x");
        assert_eq!(p.env["WINEDEBUG"], "-all");
        assert_eq!(p.env["ROSETTA_ADVERTISE_AVX"], "1");
        assert_eq!(p.env[ACTIVE_BACKEND_VAR], "wined3d");
        let ov = &p.env["WINEDLLOVERRIDES"];
        assert!(
            ov.contains("mshtml=d") && ov.contains("d3d9=n") && ov.contains("d3d11"),
            "{ov}"
        );
        assert!(p.env["XDG_DATA_HOME"].ends_with("desktopdata/xdg/data"));
        assert!(p.env["PATH"].starts_with(&p.runtime.bin_dir().to_string_lossy().into_owned()));
        assert!(p.env_remove.contains(&"PYTHONPATH".to_string()));
        assert_eq!(p.argv[1], "notepad");
        assert!(p.needs_upgrade, "no RuntimeStamp yet");
    }

    #[test]
    fn old_directx_recipe_xinput_switches_to_builtin() {
        let e = setup(&["wined3d.so"], &[]);
        set_wine_script(&e, "exit 0");
        let mut b = e.store.open(Some("b")).unwrap();
        b.set_bottle_value("TemplateRevision", "3");
        b.config.set(SECTION_DLL, "xinput1_3", "native,builtin");
        b.config.set(SECTION_DLL, "d3dx9_43", "native,builtin");
        b.save().unwrap();
        let l = Launcher::new(&e.settings, &e.store, &e.runtimes);
        let run = RunMode::Exe {
            program: "game.exe".into(),
            args: vec![],
        };
        let p = l
            .prepare(Some("b"), run.clone(), &LaunchOptions::default())
            .unwrap();
        let ov = parse_dll_overrides(&p.env["WINEDLLOVERRIDES"]);
        assert!(
            ov.contains(&("xinput1_3".into(), "builtin".into())),
            "{ov:?}"
        );
        assert!(
            ov.contains(&("d3dx9_43".into(), "native,builtin".into())),
            "{ov:?}"
        );
        assert_eq!(p.template_steps, vec![UpgradeStep::BuiltinXInput]);
        l.execute_reported(p).unwrap();

        // Saved: a later deliberate native choice is respected.
        let mut b = e.store.open(Some("b")).unwrap();
        assert_eq!(b.config.get(SECTION_DLL, "xinput1_3"), Some("builtin"));
        assert_eq!(b.template_revision(), TEMPLATE_REVISION);
        b.config.set(SECTION_DLL, "xinput1_3", "native,builtin");
        b.save().unwrap();
        let p = l
            .prepare(Some("b"), run, &LaunchOptions::default())
            .unwrap();
        assert!(parse_dll_overrides(&p.env["WINEDLLOVERRIDES"])
            .contains(&("xinput1_3".into(), "native,builtin".into())));
    }

    #[test]
    fn unusable_backend_falls_back_with_warning() {
        let e = setup(&["d3d11.so"], &["lib/external/D3DMetal.framework"]);
        let mut b = e.store.open(Some("b")).unwrap();
        b.set_graphics_backend(Some(GraphicsBackend::Dxvk));
        b.save().unwrap();
        let l = Launcher::new(&e.settings, &e.store, &e.runtimes);
        let p = l
            .prepare(
                Some("b"),
                RunMode::Start {
                    document: "C:\\x.txt".into(),
                },
                &LaunchOptions::default(),
            )
            .unwrap();
        assert_eq!(p.backend, GraphicsBackend::D3DMetal);
        assert_eq!(p.env[BACKEND_VAR], "dxvk");
        assert_eq!(p.env[ACTIVE_BACKEND_VAR], "d3dmetal");
        assert_eq!(p.warnings.len(), 1, "{:?}", p.warnings);
        assert_eq!(
            p.argv[1..],
            [OsString::from("start"), OsString::from("C:\\x.txt")]
        );
    }

    #[test]
    fn rosetta_avx_can_be_disabled_and_unix_mode_keeps_xdg() {
        let e = setup(&["wined3d.so"], &[]);
        let mut b = e.store.open(Some("b")).unwrap();
        b.config.set(SECTION_ENV, "ROSETTA_ADVERTISE_AVX", "0");
        b.save().unwrap();
        let l = Launcher::new(&e.settings, &e.store, &e.runtimes);
        let p = l
            .prepare(
                Some("b"),
                RunMode::Unix {
                    program: "env".into(),
                    args: vec![],
                },
                &LaunchOptions::default(),
            )
            .unwrap();
        assert!(!p.env.contains_key("ROSETTA_ADVERTISE_AVX"));
        assert!(p.env_remove.contains(&"ROSETTA_ADVERTISE_AVX".to_string()));
        assert!(!p.env.contains_key("XDG_DATA_HOME"));
        assert_eq!(p.argv, [OsString::from("env")]);
    }

    #[test]
    fn arm64_host_skips_rosetta_environment() {
        let e = setup(&["wined3d.so"], &[]);
        let root = e.runtimes.get("rt").unwrap().root;
        let l = Launcher::new(&e.settings, &e.store, &e.runtimes);
        let run = || {
            l.prepare(
                Some("b"),
                RunMode::Unix {
                    program: "env".into(),
                    args: vec![],
                },
                &LaunchOptions::default(),
            )
            .unwrap()
        };
        let p = run();
        assert_eq!(
            p.env.get("ROSETTA_ADVERTISE_AVX").map(String::as_str),
            Some("1")
        );
        assert!(p.env.contains_key("DOTNET_EnableWriteXorExecute"));
        crate::runtime::testutil::write_macho(&root.join("bin/wineserver"), "arm64");
        let p = run();
        assert!(!p.env.contains_key("ROSETTA_ADVERTISE_AVX"));
        assert!(!p.env.contains_key("DOTNET_EnableWriteXorExecute"));
    }

    #[test]
    fn logging_turns_on_debug_channels() {
        let e = setup(&["wined3d.so"], &[]);
        let l = Launcher::new(&e.settings, &e.store, &e.runtimes);
        let opts = LaunchOptions {
            log_file: Some("/tmp/x.log".into()),
            ..Default::default()
        };
        let p = l
            .prepare(
                Some("b"),
                RunMode::Wineserver {
                    args: vec!["-k".into()],
                },
                &opts,
            )
            .unwrap();
        assert_eq!(p.env["WINEDEBUG"], LOG_DEBUG_CHANNELS);
        assert!(p.argv[0].to_string_lossy().ends_with("bin/wineserver"));
    }

    #[test]
    fn compat_rules_rewrite_launches() {
        let e = setup(&["wined3d.so", "winevulkan.so"], &[]);
        let b = e.store.open(Some("b")).unwrap();
        crate::compat::add_bottle_rules(
            &b.path,
            &[CompatRule {
                id: "game".into(),
                exe: Some("Launcher.exe".into()),
                env: [("GAME_FLAG".to_string(), "1".to_string())].into(),
                dll_overrides: Some("xinput1_3=n,b".into()),
                graphics: Some("wined3d".into()),
                append_args: vec!["-windowed".into()],
                replace_exe: Some(crate::compat::ReplaceExe {
                    substring: "launcher.exe".into(),
                    replacement: "Game.exe".into(),
                }),
                ..Default::default()
            }],
        )
        .unwrap();
        let l = Launcher::new(&e.settings, &e.store, &e.runtimes);
        let p = l
            .prepare(
                Some("b"),
                RunMode::Exe {
                    program: "C:\\G\\Launcher.exe".into(),
                    args: vec!["-a".into()],
                },
                &LaunchOptions::default(),
            )
            .unwrap();
        assert_eq!(p.compat_rule.as_deref(), Some("game"));
        assert_eq!(
            p.argv[1..],
            [
                OsString::from("C:\\G\\Game.exe"),
                OsString::from("-a"),
                OsString::from("-windowed")
            ]
        );
        assert_eq!(p.env["GAME_FLAG"], "1");
        assert!(p.env["WINEDLLOVERRIDES"].contains("xinput1_3=n,b"));
        assert_eq!(p.env[BACKEND_VAR], "wined3d");
        let other = l
            .prepare(
                Some("b"),
                RunMode::Exe {
                    program: "x.exe".into(),
                    args: vec![],
                },
                &LaunchOptions::default(),
            )
            .unwrap();
        assert_eq!(other.compat_rule, None);
    }

    #[test]
    fn bottle_ids_look_like_uuids() {
        let id = new_bottle_id(1_700_000_000);
        assert_eq!(id.len(), 36);
        assert_eq!(id.matches('-').count(), 4);
    }

    #[test]
    fn graphics_switches_auto_backend_and_upgrades() {
        let e = setup(
            &["wined3d.so", "winevulkan.so", "d3d11.so"],
            &["lib/external/D3DMetal.framework"],
        );
        let mut b = e.store.open(Some("b")).unwrap();
        // A D3D12 program next to the bottle (the synthetic PE imports D3D12.dll).
        let pe = crate::pe::tests::synthetic_pe();
        let exe = b.path.join("game.exe");
        fs::write(&exe, &pe).unwrap();
        b.set_flag(FLAG_AUTO_GRAPHICS, Some(true));
        b.set_flag(FLAG_METAL_HUD, Some(true));
        b.set_flag(FLAG_HIGH_RES, Some(true));
        b.set_flag(FLAG_DLSS, Some(true));
        b.save().unwrap();
        let l = Launcher::new(&e.settings, &e.store, &e.runtimes);
        let p = l
            .prepare(
                Some("b"),
                RunMode::Exe {
                    program: exe.to_string_lossy().into_owned(),
                    args: vec![],
                },
                &LaunchOptions::default(),
            )
            .unwrap();
        assert_eq!(p.env["MTL_HUD_ENABLED"], "1");
        assert_eq!(p.retina_update, Some(true));
        // Bottle predates template revisions: all steps pending.
        assert_eq!(p.template_steps.len(), 5);
        assert_eq!(p.backend, GraphicsBackend::D3DMetal);
        // DLSS either applies or explains why not.
        assert!(
            p.env.contains_key("D3DM_ENABLE_METALFX")
                || p.warnings.iter().any(|w| w.contains("DLSS")),
            "{:?}",
            p.warnings
        );

        // MoltenVK backend: wined3d's Vulkan renderer (needs a runtime with
        // wined3d, which GPTK replaces).
        let e = setup(&["wined3d.so", "winevulkan.so"], &[]);
        let l = Launcher::new(&e.settings, &e.store, &e.runtimes);
        let mut b = e.store.open(Some("b")).unwrap();
        b.set_flag(FLAG_DLSS, Some(true));
        b.set_graphics_backend(Some(GraphicsBackend::MoltenVk));
        b.set_bottle_value("TemplateRevision", &TEMPLATE_REVISION.to_string());
        b.save().unwrap();
        let p = l
            .prepare(
                Some("b"),
                RunMode::Exe {
                    program: "notepad".into(),
                    args: vec![],
                },
                &LaunchOptions::default(),
            )
            .unwrap();
        assert_eq!(p.backend, GraphicsBackend::MoltenVk);
        assert_eq!(p.env["WINE_D3D_CONFIG"], "renderer=vulkan");
        assert!(p
            .warnings
            .iter()
            .any(|w| w.contains("DLSS needs the D3DMetal")));
        assert_eq!(p.retina_update, None);
        assert!(p.template_steps.is_empty());
    }

    #[test]
    fn resolve_workdir_converts_windows_paths() {
        use std::os::unix::fs::symlink;

        let t = tempfile::tempdir().unwrap();
        let bottle_path = t.path().join("bottle");
        let drive_c = bottle_path.join("drive_c");
        let game_dir = drive_c.join("Games/MyGame");
        fs::create_dir_all(&game_dir).unwrap();
        fs::create_dir_all(bottle_path.join("dosdevices")).unwrap();
        symlink("../drive_c", bottle_path.join("dosdevices/c:")).unwrap();

        // Create a minimal bottle
        fs::write(bottle_path.join(BOTTLE_MARKER), "").unwrap();
        let bottle = Bottle::open("bottle", &bottle_path).unwrap();

        // Windows path -> Unix path
        let result = resolve_workdir(Some(Path::new("C:\\Games\\MyGame")), &bottle);
        assert_eq!(result, Some(game_dir));

        // Unix path passes through unchanged
        let unix = t.path().join("some/dir");
        let result = resolve_workdir(Some(unix.as_path()), &bottle);
        assert_eq!(result, Some(unix));

        // None passes through
        let result = resolve_workdir(None, &bottle);
        assert_eq!(result, None);
    }
}
