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
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::bottle::{Bottle, WineArch, BOTTLE_MARKER, SECTION_BOTTLE};
use crate::compat::{CompatRule, RuleSet};
use crate::error::{Error, IoContext, Result};
use crate::graphics::{self, BackendPlan, GraphicsBackend, ACTIVE_BACKEND_VAR, BACKEND_VAR};
use crate::lock::BottleLock;
use crate::runtime::{RuntimeRegistry, WineRuntime};
use crate::settings::Settings;
use crate::store::BottleStore;
use crate::template::Template;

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
    /// Skip the runtime-changed `wineboot -u`.
    pub no_upgrade: bool,
    /// Override the runtime for this launch only.
    pub runtime: Option<String>,
    /// Start in its own process group and return without waiting
    /// (used by launcher apps so the applet can quit).
    pub detach: bool,
}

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
    pub needs_upgrade: bool,
    /// Id of the compatibility rule applied, if any.
    pub compat_rule: Option<String>,
    pub warnings: Vec<String>,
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
        let plan = match requested {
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
        let debug = opts
            .debug
            .clone()
            .or_else(|| bottle_val("WINEDEBUG"))
            .unwrap_or_else(|| {
                if opts.log_file.is_some() {
                    LOG_DEBUG_CHANNELS.into()
                } else {
                    "-all".into()
                }
            });
        env.insert("WINEDEBUG".into(), debug);
        let overrides = merge_dll_overrides(&[
            plan.overrides.clone(),
            bottle.dll_overrides(),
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

        let argv = build_argv(&runtime, &mode);
        let needs_upgrade =
            !opts.no_upgrade && bottle.runtime_stamp() != Some(runtime.stamp().as_str());
        Ok(PreparedLaunch {
            bottle,
            runtime,
            requested_backend: requested,
            backend: plan.backend,
            plan,
            env,
            env_remove,
            argv,
            workdir: opts.workdir.clone(),
            log_file: opts.log_file.clone(),
            detach: opts.detach,
            needs_upgrade,
            compat_rule: rule.map(|r| r.id),
            warnings,
        })
    }

    /// Runs a prepared launch and waits for it.
    pub fn execute(&self, mut p: PreparedLaunch) -> Result<ExitStatus> {
        {
            let _lock = BottleLock::acquire(&p.bottle.path)?;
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
            let links = if p.plan.links.is_empty() {
                None
            } else {
                Some(&p.plan)
            };
            dirty |= p.bottle.apply_backend_links(links)?;
            if dirty {
                p.bottle.save()?;
            }
        }
        let mut child = spawn(&p)?;
        if p.detach {
            // Exit status is unknown; report success once started.
            return Ok(std::os::unix::process::ExitStatusExt::from_raw(0));
        }
        child.wait().at(&p.argv[0])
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
        let path = self.store.create_dir(name)?;
        let result = self.init_bottle(name, &path, template, &runtime, description, dll_overrides);
        match &result {
            Ok(b) => log_hook_problems(
                b,
                crate::hooks::run(
                    &self.settings.user_dir,
                    &b.path,
                    &b.name,
                    "create",
                    &[template.id],
                ),
            ),
            Err(_) => {
                let _ = fs::remove_dir_all(&path);
            }
        }
        result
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
        );
        run_checked(&p, "winecfg -v")?;
        wait_wineserver(&p)?;

        bottle.reload()?;
        bottle.set_bottle_value("RuntimeStamp", &runtime.stamp());
        bottle.save()?;
        Ok(bottle)
    }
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

fn build_argv(rt: &WineRuntime, mode: &RunMode) -> Vec<OsString> {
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

fn run_checked(p: &PreparedLaunch, what: &str) -> Result<()> {
    let status = spawn(p)?.wait().at(&p.argv[0])?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::CommandFailed {
            command: what.to_string(),
            status: status.to_string(),
        })
    }
}

/// Waits for the bottle's wineserver to exit so the registry is flushed.
fn wait_wineserver(p: &PreparedLaunch) -> Result<()> {
    let mut w = p.clone();
    w.argv = build_argv(
        &p.runtime,
        &RunMode::Wineserver {
            args: vec!["-w".into()],
        },
    );
    run_checked(&w, "wineserver -w")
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
}
