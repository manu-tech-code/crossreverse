//! `crossreverse`: command-line front end. Like CrossOver's GUI, which only
//! drives its `bin/*` tools, every future front end should go through the
//! same core calls this CLI uses.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use crossreverse_core::bottle::{SECTION_DLL, SECTION_ENV};
use crossreverse_core::compat::RuleSet;
use crossreverse_core::desktop::{self, LaunchAction, LauncherSpec};
use crossreverse_core::install::{InstallRequest, Installer, Progress, Target};
use crossreverse_core::launcher::{cli_executable, PreparedLaunch};
use crossreverse_core::recipe::{Catalog, Recipe};
use crossreverse_core::settings::user_dir;
use crossreverse_core::{
    base, crosstie, detect, doctor, feed, logs, maintenance, panels, provision, ratings, support,
    update, urlscheme,
};
use crossreverse_core::{
    template, BottleStore, GraphicsBackend, LaunchOptions, Launcher, RunMode, RuntimeRegistry,
    Settings,
};

#[derive(Parser)]
#[command(
    name = "crossreverse",
    version,
    about = "Run Windows apps in Wine bottles (CrossOver-style architecture)"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Manage Wine runtimes.
    #[command(subcommand)]
    Runtime(RuntimeCmd),
    /// Manage graphics add-ons (DXVK, DXMT).
    #[command(subcommand)]
    Component(ComponentCmd),
    /// Manage bottles.
    #[command(subcommand)]
    Bottle(BottleCmd),
    /// Run a Windows program in a bottle.
    Run {
        #[command(flatten)]
        l: LaunchArgs,
        /// Windows program (Unix path, Windows path or builtin like notepad).
        program: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Open a document or .lnk with its Windows association.
    Start {
        #[command(flatten)]
        l: LaunchArgs,
        document: String,
    },
    /// Run a Unix command (default: your shell) with the bottle's environment.
    Shell {
        #[command(flatten)]
        l: LaunchArgs,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Stop all programs in a bottle (wineserver -k), or wait for them (-w).
    Quit {
        #[arg(short, long)]
        bottle: Option<String>,
        /// Wait for programs to exit instead of killing them.
        #[arg(long)]
        wait: bool,
        /// Kill everything at once (SIGKILL), for hung programs.
        #[arg(long, conflicts_with = "wait")]
        force: bool,
    },
    /// Print the environment a launch in this bottle would use.
    Env {
        #[arg(short, long)]
        bottle: Option<String>,
    },
    /// Browse install recipes.
    #[command(subcommand)]
    Recipes(RecipesCmd),
    /// Install an app from a recipe (id or .toml file), or an unlisted installer.
    Install {
        /// Recipe id or path to a recipe .toml. Omit with --installer for an unlisted app.
        recipe: Option<String>,
        /// Install into this existing bottle.
        #[arg(short, long, conflicts_with = "new_bottle")]
        bottle: Option<String>,
        /// Create this new bottle for the app (default: named after the app).
        #[arg(long)]
        new_bottle: Option<String>,
        /// Template for a new bottle.
        #[arg(short, long)]
        template: Option<String>,
        /// Use this local installer instead of downloading.
        #[arg(long)]
        installer: Option<PathBuf>,
        /// Arguments for an unlisted installer.
        #[arg(long = "installer-arg", allow_hyphen_values = true)]
        installer_args: Vec<String>,
        /// Do not install dependencies.
        #[arg(long)]
        no_deps: bool,
        #[arg(long)]
        runtime: Option<String>,
        /// Allow recipes imported from third-party files.
        #[arg(long)]
        trust: bool,
        /// Install even if the app is rated "will not work".
        #[arg(long)]
        force: bool,
        /// Use the newest matching installer found in ~/Downloads (or a
        /// mounted install disc) instead of downloading.
        #[arg(long, conflicts_with = "installer")]
        detect: bool,
        /// Install a Steam game by its Steam app id (no recipe needed).
        #[arg(long, conflicts_with_all = ["recipe", "installer"])]
        steam: Option<String>,
    },
    /// Find Windows installers in ~/Downloads and install discs in /Volumes.
    Detect {
        /// Only look this many days back in Downloads (0 = no limit).
        #[arg(long, default_value_t = 30)]
        days: u64,
    },
    /// Debug logs: list, view and filter.
    #[command(subcommand)]
    Logs(LogsCmd),
    /// Collect a support bundle (.zip) to attach to a bug report.
    Support {
        #[arg(short, long)]
        bottle: Option<String>,
        /// Output file (default: ~/Desktop/crossreverse-support.zip).
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Handle a crossreverse:// link (asks before acting).
    OpenUrl {
        url: String,
        /// Do not ask (for scripts).
        #[arg(long)]
        yes: bool,
    },
    /// Install the helper app that opens crossreverse:// links.
    UrlHandler,
    /// Per-app compatibility rules.
    #[command(subcommand)]
    Compat(CompatCmd),
    /// Check Rosetta, runtimes, D3DMetal, components and bottles.
    Doctor {
        /// Apply the fixes doctor knows how to make.
        #[arg(long)]
        fix: bool,
    },
    /// Check for and download app updates.
    #[command(subcommand)]
    Update(UpdateCmd),
}

#[derive(Subcommand)]
enum RecipesCmd {
    /// List recipes (add --all to include runtime components).
    List {
        #[arg(long)]
        all: bool,
        /// Only featured apps.
        #[arg(long)]
        featured: bool,
    },
    /// Convert a CrossTie file (.tie/.c4p) into recipes.
    Import {
        file: PathBuf,
        /// Name for the recipe file (default: the file name).
        #[arg(long)]
        name: Option<String>,
        /// Mark the imported recipes as trusted (no prompt at install time).
        #[arg(long)]
        trust: bool,
    },
    /// Download the configured recipe feed now.
    Update,
    /// Set the recipe feed URL and automatic updates.
    Feed {
        url: Option<String>,
        /// Automatic daily updates: on or off.
        #[arg(long)]
        auto: Option<String>,
    },
    /// Rate how well an app works: gold, silver, bronze or broken.
    Rate {
        id: String,
        medal: String,
        #[arg(long, default_value = "")]
        note: String,
        /// Also send it to the rating service set in [Ratings] SubmitURL.
        #[arg(long)]
        submit: bool,
    },
    /// Search recipes by name, category or description.
    Search { query: String },
    /// Show a recipe and its install plan.
    Show { id: String },
}

#[derive(Subcommand)]
enum LogsCmd {
    /// List a bottle's debug logs.
    List {
        #[arg(short, long)]
        bottle: Option<String>,
    },
    /// Show a log (default: the newest), optionally filtered.
    Show {
        #[arg(short, long)]
        bottle: Option<String>,
        /// Log file (default: newest).
        file: Option<PathBuf>,
        /// Only these channels (repeatable), e.g. --channel d3d.
        #[arg(long = "channel")]
        channels: Vec<String>,
        #[arg(long = "exclude")]
        exclude: Vec<String>,
        /// Only errors.
        #[arg(long)]
        errors: bool,
        #[arg(long)]
        no_fixme: bool,
        #[arg(long)]
        grep: Option<String>,
        /// Collapse repeated messages.
        #[arg(long)]
        collapse: bool,
        /// Count messages per channel instead.
        #[arg(long)]
        summary: bool,
    },
    /// List debug channel presets for `run --debug-preset`.
    Presets,
    /// Delete a bottle's logs.
    Clear {
        #[arg(short, long)]
        bottle: Option<String>,
    },
}

#[derive(Subcommand)]
enum CompatCmd {
    /// List the rules a bottle would use.
    List {
        #[arg(short, long)]
        bottle: Option<String>,
    },
    /// Show which rule (if any) applies to a program.
    Check {
        #[arg(short, long)]
        bottle: Option<String>,
        program: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Args, Clone, Default)]
struct LaunchArgs {
    /// Bottle name (default: the default bottle).
    #[arg(short, long)]
    bottle: Option<String>,
    /// Extra WINEDLLOVERRIDES, e.g. "d3d11=n,b;mshtml=d".
    #[arg(long)]
    dll: Option<String>,
    /// WINEDEBUG channels.
    #[arg(long)]
    debug: Option<String>,
    /// Append Wine output to this log file (enables useful debug channels).
    #[arg(long)]
    log: Option<PathBuf>,
    /// Debug channel preset (see `crossreverse logs presets`); logs to the
    /// bottle's log folder unless --log is given.
    #[arg(long)]
    debug_preset: Option<String>,
    /// Extra environment variable KEY=VALUE (repeatable).
    #[arg(long = "env", value_name = "KEY=VALUE")]
    env: Vec<String>,
    /// Working directory.
    #[arg(long)]
    workdir: Option<PathBuf>,
    /// Use this runtime for this launch only.
    #[arg(long)]
    runtime: Option<String>,
    /// Skip the automatic prefix update after a runtime change.
    #[arg(long)]
    no_upgrade: bool,
    /// Print what would run instead of running it.
    #[arg(long)]
    dry_run: bool,
    /// Start and return immediately (used by launcher apps).
    #[arg(long)]
    detach: bool,
}

#[derive(Subcommand)]
enum RuntimeCmd {
    /// List registered and discovered runtimes.
    List,
    /// Register a runtime directory (or an app bundle containing one).
    Add { name: String, path: PathBuf },
    /// Unregister a runtime (files are not touched).
    Remove { name: String },
    /// Download (URL) or unpack (archive/folder) a Wine build and register it.
    Install {
        name: String,
        source: String,
        #[arg(long)]
        sha256: Option<String>,
    },
    /// Delete a runtime that `runtime install` installed.
    Uninstall { name: String },
    /// Show or set the default runtime.
    Default { name: Option<String> },
}

#[derive(Subcommand)]
enum ComponentCmd {
    /// List registered components.
    List,
    /// Register a DXVK or DXMT release directory (name: dxvk or dxmt).
    Add { name: String, path: PathBuf },
    /// Unregister a component.
    Remove { name: String },
    /// Check a component's DLLs against the hashes recorded when it was added.
    Verify {
        name: String,
        /// Record the current files as the new reference.
        #[arg(long)]
        update: bool,
    },
    /// Download (URL) or unpack a DXVK/DXMT release and register it.
    Install {
        name: String,
        source: String,
        #[arg(long)]
        sha256: Option<String>,
    },
}

#[derive(Subcommand)]
enum UpdateCmd {
    /// Check the configured feed for a newer version.
    Check,
    /// Download the newer version into the cache.
    Download,
    /// Download the newer version, replace this app with it and reopen it.
    Install,
    /// Set the update feed URL.
    Feed { url: String },
    /// Check for updates automatically when the app starts: on or off.
    Auto { value: String },
}

#[derive(Subcommand)]
enum BottleCmd {
    /// List bottles.
    List,
    /// List bottle templates.
    Templates,
    /// Create and initialise a bottle.
    Create {
        name: String,
        #[arg(short, long)]
        template: Option<String>,
        #[arg(short, long)]
        runtime: Option<String>,
        #[arg(short, long)]
        description: Option<String>,
        /// Also make it the default bottle.
        #[arg(long)]
        default: bool,
        /// WINEDLLOVERRIDES used only during initialisation
        /// (e.g. "mscoree,mshtml=" leaves out Wine Mono and Gecko). Implies
        /// --bare.
        #[arg(long)]
        dll: Option<String>,
        /// Accept Microsoft's license terms for its redistributables, so new
        /// bottles come with Visual C++ 2015-2022. Remembered.
        #[arg(long)]
        accept_microsoft_terms: bool,
        /// Packages to put in the bottle, comma-separated: vc2015, vc2010,
        /// vc2008, dotnet40, dotnet48, directx9, xna40, openal; or
        /// "recommended", "all" or "none". Remembered for next time. See
        /// `bottle options`.
        #[arg(long, value_name = "LIST", conflicts_with_all = ["bare", "dll"])]
        with: Option<String>,
        /// Also install .NET Framework 4.8 (slow; turns off Wine Mono).
        #[arg(long, conflicts_with_all = ["bare", "dll"])]
        dotnet48: bool,
        /// Do not add any extra packages to this bottle.
        #[arg(long)]
        bare: bool,
    },
    /// List the packages a new bottle can come with, and what each costs.
    Options {
        /// Show the work for this template (default: the default template).
        #[arg(long)]
        template: Option<String>,
        /// Show the work for this runtime (default: the default runtime).
        #[arg(long)]
        runtime: Option<String>,
    },
    /// Show bottle details.
    Info { name: Option<String> },
    /// Move a bottle to the Trash.
    Delete {
        name: String,
        /// Required: confirms the delete.
        #[arg(long)]
        yes: bool,
    },
    /// Rename a bottle.
    Rename { old: String, new: String },
    /// Show or set the default bottle.
    Default {
        name: Option<String>,
        #[arg(long)]
        clear: bool,
    },
    /// Change a setting: graphics (auto, best, wined3d, dxvk, dxmt, d3dmetal,
    /// moltenvk), sync, runtime, description, hud, highres, dlss, autographics, or
    /// emulate-modes on|off|auto (fake 640x480 etc. for old games; needs Wine 10+).
    Set {
        name: String,
        key: String,
        value: String,
    },
    /// Show, set (KEY=VALUE) or unset (--unset KEY) bottle environment variables.
    EnvVar {
        name: String,
        assignment: Option<String>,
        #[arg(long)]
        unset: Option<String>,
    },
    /// Show, set (DLL=MODE) or unset (--unset DLL) bottle DLL overrides.
    Dll {
        name: String,
        assignment: Option<String>,
        #[arg(long)]
        unset: Option<String>,
    },
    /// Rescan Start Menu shortcuts and refresh launcher apps.
    Sync { name: Option<String> },
    /// List the bottle's Start Menu entries.
    Menus {
        name: Option<String>,
        /// Include hidden entries (uninstallers, readmes, duplicates).
        #[arg(long)]
        all: bool,
    },
    /// Add a program with no shortcut (a game copied in, or anywhere on
    /// the Mac) to the bottle's Programs and launchers.
    AddProgram {
        name: String,
        /// The program's Unix path.
        exe: PathBuf,
        /// Display name (default: guessed from the game's folder).
        #[arg(long)]
        title: Option<String>,
        /// Arguments the program always starts with.
        #[arg(long, default_value = "", allow_hyphen_values = true)]
        args: String,
    },
    /// Make a launcher app for a program that has no shortcut.
    Launcher {
        name: String,
        /// Windows program (Unix path or Windows path inside the bottle).
        exe: String,
        /// Launcher name (default: the program's file name).
        #[arg(long)]
        title: Option<String>,
    },
    /// Pack a bottle into a .crbottle archive.
    Archive { name: String, file: PathBuf },
    /// Unpack a .crbottle archive as a new bottle.
    Restore {
        file: PathBuf,
        #[arg(long = "as")]
        name: Option<String>,
    },
    /// Copy a bottle (APFS clone when possible).
    Copy { from: String, to: String },
    /// List programs installed in the bottle (Windows Uninstall entries).
    Apps { name: Option<String> },
    /// Restart the bottle like a Windows reboot (runs RunOnce entries).
    Reboot { name: Option<String> },
    /// Ask programs to close and shut the bottle down.
    Shutdown { name: Option<String> },
    /// Repair a bottle: quarantine, missing Windows system files, links.
    Repair { name: String },
    /// Apply pending template upgrades now.
    Upgrade { name: String },
    /// Show the bottle id, or give it a new one.
    Uuid {
        name: String,
        /// Generate a new random id.
        #[arg(long, conflicts_with = "set")]
        new: bool,
        /// Use this id.
        #[arg(long)]
        set: Option<String>,
    },
    /// Share a copy with all users of this Mac (managed bottle).
    Publish {
        name: String,
        /// Into /Library/Application Support (asks for an administrator).
        #[arg(long)]
        system: bool,
    },
    /// Build a macOS installer package (.pkg) that installs the bottle for all users.
    Package {
        name: String,
        file: PathBuf,
        #[arg(long, default_value = "1.0")]
        version: String,
    },
    /// List control panels, or open one (winecfg, taskmgr, regedit, ...).
    Panel { name: String, panel: Option<String> },
    /// List file associations, or turn one on/off for launchers.
    Assoc {
        name: String,
        #[arg(long, conflicts_with = "disable")]
        enable: Option<String>,
        #[arg(long)]
        disable: Option<String>,
    },
}

struct Ctx {
    settings: Settings,
    store: BottleStore,
    runtimes: RuntimeRegistry,
}

impl Ctx {
    fn load() -> Result<Self> {
        let dir = user_dir();
        let settings = Settings::load(&dir)?;
        let store = BottleStore::new(settings.bottle_roots());
        let runtimes = RuntimeRegistry::load(&dir)?;
        Ok(Ctx {
            settings,
            store,
            runtimes,
        })
    }
    fn launcher(&self) -> Launcher<'_> {
        Launcher::new(&self.settings, &self.store, &self.runtimes)
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("crossreverse: {e:#}");
            ExitCode::from(1)
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    let mut ctx = Ctx::load()?;
    match cli.cmd {
        Cmd::Runtime(c) => runtime_cmd(&mut ctx, c)?,
        Cmd::Component(c) => component_cmd(&mut ctx, c)?,
        Cmd::Bottle(c) => bottle_cmd(&mut ctx, c)?,
        Cmd::Run { l, program, args } => return launch(&ctx, &l, RunMode::Exe { program, args }),
        Cmd::Start { l, document } => return launch(&ctx, &l, RunMode::Start { document }),
        Cmd::Shell { l, command } => {
            let mut it = command.into_iter();
            let program = it
                .next()
                .unwrap_or_else(|| std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into()));
            return launch(
                &ctx,
                &l,
                RunMode::Unix {
                    program,
                    args: it.collect(),
                },
            );
        }
        Cmd::Quit {
            bottle,
            wait,
            force,
        } => {
            let l = LaunchArgs {
                bottle,
                no_upgrade: true,
                ..Default::default()
            };
            let arg = if wait {
                "-w"
            } else if force {
                "-k9"
            } else {
                "-k"
            };
            return launch(
                &ctx,
                &l,
                RunMode::Wineserver {
                    args: vec![arg.into()],
                },
            );
        }
        Cmd::Recipes(c) => recipes_cmd(&mut ctx, c)?,
        Cmd::Install {
            recipe,
            bottle,
            new_bottle,
            template,
            installer,
            installer_args,
            no_deps,
            runtime,
            trust,
            force,
            detect,
            steam,
        } => install_cmd(
            &ctx,
            InstallArgs {
                recipe,
                bottle,
                new_bottle,
                template,
                installer,
                installer_args,
                no_deps,
                runtime,
                trust,
                force,
                detect,
                steam,
            },
        )?,
        Cmd::Detect { days } => detect_cmd(&ctx, days)?,
        Cmd::Logs(c) => logs_cmd(&ctx, c)?,
        Cmd::Support { bottle, output } => {
            let out = match output {
                Some(o) => o,
                None => std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .context("HOME is not set")?
                    .join("Desktop/crossreverse-support.zip"),
            };
            let bottle = match bottle {
                Some(b) => Some(b),
                None => ctx.store.default_name()?,
            };
            eprintln!("Collecting system information...");
            support::bundle(
                &ctx.settings,
                &ctx.store,
                &ctx.runtimes,
                bottle.as_deref(),
                &out,
            )?;
            println!(
                "Wrote {}. It contains no serial numbers; review it before sending it to anyone.",
                out.display()
            );
        }
        Cmd::OpenUrl { url, yes } => return open_url_cmd(&mut ctx, &url, yes),
        Cmd::UrlHandler => {
            let app = ctx.settings.launchers_dir().join(urlscheme::HANDLER_APP);
            urlscheme::install_handler(&cli_executable(), &app)?;
            println!(
                "Installed {}; crossreverse:// links now open in Terminal and ask before doing anything.",
                app.display()
            );
        }
        Cmd::Compat(c) => compat_cmd(&ctx, c)?,
        Cmd::Doctor { fix } => {
            let checks = doctor::run(&ctx.settings, &ctx.store, &ctx.runtimes);
            if fix {
                let mut fixed = 0;
                for c in checks.iter().filter(|c| c.status != doctor::Status::Ok) {
                    if let Some(a) = &c.action {
                        eprintln!("==> {}", a.describe());
                        match doctor::apply(a, &mut ctx.settings, &ctx.store, &ctx.runtimes) {
                            Ok(m) => {
                                println!("    {m}");
                                fixed += 1;
                            }
                            Err(e) => eprintln!("    failed: {e}"),
                        }
                    }
                }
                if fixed == 0 {
                    println!("Nothing doctor can fix automatically.");
                }
                return Ok(ExitCode::SUCCESS);
            }
            let mut failed = false;
            for c in &checks {
                let tag = match c.status {
                    doctor::Status::Ok => "ok  ",
                    doctor::Status::Warn => "warn",
                    doctor::Status::Fail => {
                        failed = true;
                        "FAIL"
                    }
                };
                println!("[{tag}] {:<22} {}", c.name, c.detail);
                if let Some(f) = &c.fix {
                    println!("       fix: {f}");
                }
                if c.status != doctor::Status::Ok {
                    if let Some(a) = &c.action {
                        println!("       `crossreverse doctor --fix` can {}", a.describe());
                    }
                }
            }
            if failed {
                return Ok(ExitCode::from(1));
            }
        }
        Cmd::Update(c) => update_cmd(&mut ctx, c)?,
        Cmd::Env { bottle } => {
            let l = LaunchArgs {
                bottle,
                ..Default::default()
            };
            let p = ctx.launcher().prepare(
                l.bottle.as_deref(),
                RunMode::Unix {
                    program: "true".into(),
                    args: vec![],
                },
                &l.options()?,
            )?;
            print_warnings(&p);
            for (k, v) in &p.env {
                println!("{k}={v}");
            }
            for k in &p.env_remove {
                println!("# unset {k}");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

impl LaunchArgs {
    fn options(&self) -> Result<LaunchOptions> {
        let extra_env = self
            .env
            .iter()
            .map(|kv| {
                kv.split_once('=')
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .with_context(|| format!("--env expects KEY=VALUE, got '{kv}'"))
            })
            .collect::<Result<Vec<_>>>()?;
        let preset = match &self.debug_preset {
            Some(p) => Some(logs::channels(p).with_context(|| {
                format!("unknown debug preset '{p}'; see `crossreverse logs presets`")
            })?),
            None => None,
        };
        Ok(LaunchOptions {
            detach: self.detach,
            // With a terminal Wine's output is already in front of the user;
            // without one (scripts, launchers) keep it to explain failures.
            capture: !std::io::IsTerminal::is_terminal(&std::io::stderr()),
            wait: false,
            dll_overrides: self.dll.clone(),
            debug: self.debug.clone().or(preset),
            log_file: self.log.clone(),
            extra_env,
            workdir: self.workdir.clone(),
            timeout: None,
            no_upgrade: self.no_upgrade,
            runtime: self.runtime.clone(),
        })
    }
}

fn print_warnings(p: &PreparedLaunch) {
    for w in &p.warnings {
        eprintln!("crossreverse: warning: {w}");
    }
}

enum ModeKind {
    Wine,
    Other,
}

fn readiness_text(r: base::Readiness) -> String {
    match r {
        base::Readiness::Plain => "No extra packages: Wine sets up a plain bottle.".into(),
        base::Readiness::Ready => {
            "These packages are already saved, so the bottle is a copy (about a second).".into()
        }
        base::Readiness::Extend { add } => format!(
            "Building on a saved base: {add} more package(s) are fetched and installed."
        ),
        base::Readiness::Build { count } => format!(
            "First time for this combination: {count} package(s) are fetched and installed (several minutes); later bottles are copies."
        ),
    }
}

fn launch(ctx: &Ctx, l: &LaunchArgs, mode: RunMode) -> Result<ExitCode> {
    launch_code(ctx, l, mode).map(ExitCode::from)
}

/// Runs a launch and returns the program's exit code (0 for success).
fn launch_code(ctx: &Ctx, l: &LaunchArgs, mode: RunMode) -> Result<u8> {
    let mode_kind = match mode {
        RunMode::Exe { .. } | RunMode::Start { .. } => ModeKind::Wine,
        _ => ModeKind::Other,
    };
    let launcher = ctx.launcher();
    if mode_kind_runs_wine(&mode) {
        if let Ok(b) = ctx.store.open(l.bottle.as_deref()) {
            if b.is_managed() && !l.dry_run {
                eprintln!(
                    "crossreverse: '{}' is a shared bottle; making your private copy...",
                    b.name
                );
                maintenance::adopt_managed(&ctx.store, &b.name)?;
            }
        }
    }
    let mut opts = l.options()?;
    if l.debug_preset.is_some() && opts.log_file.is_none() && !l.dry_run {
        let b = ctx.store.open(l.bottle.as_deref())?;
        let label = match &mode {
            RunMode::Exe { program, .. } => program.clone(),
            RunMode::Start { document } => document.clone(),
            _ => "session".into(),
        };
        let path = logs::new_log_path(&b, &label)?;
        eprintln!("crossreverse: logging to {}", path.display());
        opts.log_file = Some(path);
    }
    let p = launcher.prepare(l.bottle.as_deref(), mode, &opts)?;
    print_warnings(&p);
    if let Some(b) = p.auto_backend {
        eprintln!("crossreverse: using {b} (best backend for this program)");
    }
    if l.dry_run {
        println!("bottle:   {} ({})", p.bottle.name, p.bottle.path.display());
        println!(
            "runtime:  {} ({})",
            p.runtime.name,
            p.runtime.root.display()
        );
        println!("graphics: {}", p.backend);
        println!(
            "classic resolutions: {}",
            match p.mode_emulation {
                Some(true) => "emulated",
                Some(false) => "off",
                None if p.old_directx => "not available on this runtime",
                None => "unchanged",
            }
        );
        println!(
            "upgrade:  {}",
            if p.needs_upgrade {
                "wineboot -u first"
            } else {
                "no"
            }
        );
        for link in &p.plan.links {
            println!(
                "link:     C:/{} -> {}",
                link.dest.display(),
                link.source.display()
            );
        }
        let argv: Vec<String> = p
            .argv
            .iter()
            .map(|a| shell_quote(&a.to_string_lossy()))
            .collect();
        println!("command:  {}", argv.join(" "));
        return Ok(0);
    }
    let sync_after = !l.detach
        && matches!(mode_kind, ModeKind::Wine)
        && p.bottle
            .config
            .get("Bottle", "MenuMode")
            .is_some_and(|m| m.eq_ignore_ascii_case("install"));
    let bottle_name = p.bottle.name.clone();
    let app_name = p
        .argv
        .get(1)
        .map(|a| {
            let a = a.to_string_lossy();
            a.rsplit(['/', '\\']).next().unwrap_or(&a).to_string()
        })
        .unwrap_or_else(|| "The program".into());
    let detached = p.detach;
    let report = launcher.execute_reported(p)?;
    if let Some(msg) = report.failure_message() {
        // Say why the program did not run, wherever the user can see it.
        eprintln!("crossreverse: {msg}");
        if detached {
            // A launcher app discards our output; an alert is the only way
            // the user finds out.
            crossreverse_core::diagnose::show_failure_alert(
                &app_name,
                &msg,
                report.log_file.as_deref(),
            );
        }
    }
    let status = report.status;
    if sync_after {
        // Programs (installers especially) may have added shortcuts.
        if let Ok(b) = ctx.store.open(Some(&bottle_name)) {
            match desktop::sync(&b, &ctx.settings.launchers_dir(), &cli_executable()) {
                Ok(r) if !r.created.is_empty() || !r.removed.is_empty() => {
                    eprintln!(
                        "crossreverse: launchers updated ({} new, {} removed)",
                        r.created.len(),
                        r.removed.len()
                    )
                }
                Err(e) => eprintln!("crossreverse: warning: launcher sync failed: {e}"),
                _ => {}
            }
        }
    }
    Ok(match status.map(|s| s.code()) {
        // Still running when a detached launch's watch ended.
        None | Some(Some(0)) => 0,
        Some(Some(c)) => c.clamp(1, 255) as u8,
        Some(None) => 1,
    })
}

fn mode_kind_runs_wine(mode: &RunMode) -> bool {
    !matches!(mode, RunMode::Unix { .. })
}

/// Asks a yes/no question on the terminal; `false` when not interactive.
fn confirm(question: &str) -> bool {
    use std::io::{BufRead, IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        return false;
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).is_ok()
        && matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:,+@%".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn runtime_cmd(ctx: &mut Ctx, c: RuntimeCmd) -> Result<()> {
    match c {
        RuntimeCmd::List => {
            let default = ctx.settings.default_runtime().map(str::to_string);
            let list = ctx.runtimes.list();
            if list.is_empty() {
                println!("No runtimes. Register one with `crossreverse runtime add NAME PATH`.");
            }
            for entry in list {
                match entry {
                    Ok(rt) => {
                        let mark = if default.as_deref() == Some(&rt.name) {
                            "*"
                        } else {
                            " "
                        };
                        let mut feats = vec![rt.layout.as_str(), rt.host_arch.as_str()];
                        if rt.has_d3dmetal {
                            feats.push("d3dmetal");
                        }
                        if rt.has_wined3d {
                            feats.push("wined3d");
                        }
                        if rt.has_vulkan {
                            feats.push("vulkan");
                        }
                        if rt.has_winemetal {
                            feats.push("winemetal");
                        }
                        if rt.supports_mode_emulation() {
                            feats.push("classic-modes");
                        }
                        if rt.discovered {
                            feats.push("discovered");
                        }
                        println!(
                            "{mark} {:<18} [{}] {}",
                            rt.name,
                            feats.join(", "),
                            rt.root.display()
                        );
                    }
                    Err((name, e)) => println!("! {name:<14} {e}"),
                }
            }
        }
        RuntimeCmd::Add { name, path } => {
            let rt = ctx.runtimes.add(&name, &path)?;
            ctx.runtimes.save()?;
            println!(
                "Registered runtime '{}' at {} ({})",
                rt.name,
                rt.root.display(),
                rt.version().unwrap_or_else(|| "version unknown".into())
            );
        }
        RuntimeCmd::Remove { name } => {
            if !ctx.runtimes.remove(&name) {
                bail!("runtime '{name}' is not registered");
            }
            ctx.runtimes.save()?;
            println!("Unregistered runtime '{name}'");
        }
        RuntimeCmd::Install {
            name,
            source,
            sha256,
        } => {
            let rt = provision::install_runtime(
                &name,
                &source,
                sha256.as_deref(),
                &ctx.settings,
                &mut ctx.runtimes,
                &mut cli_progress,
            )?;
            println!(
                "Installed runtime '{}' at {} ({})",
                rt.name,
                rt.root.display(),
                rt.version().unwrap_or_else(|| "version unknown".into())
            );
        }
        RuntimeCmd::Uninstall { name } => {
            provision::uninstall_runtime(&name, &ctx.settings, &mut ctx.runtimes)?;
            println!("Deleted runtime '{name}'");
        }
        RuntimeCmd::Default { name: None } => match ctx.settings.default_runtime() {
            Some(n) => println!("{n}"),
            None => println!("(none: the first usable runtime is used)"),
        },
        RuntimeCmd::Default { name: Some(name) } => {
            ctx.runtimes.get(&name)?;
            ctx.settings.file.set("Defaults", "Runtime", &name);
            ctx.settings.save()?;
            println!("Default runtime is now '{name}'");
        }
    }
    Ok(())
}

fn component_cmd(ctx: &mut Ctx, c: ComponentCmd) -> Result<()> {
    match c {
        ComponentCmd::List => {
            for comp in ctx.runtimes.components() {
                println!("{:<8} {}", comp.name, comp.root.display());
            }
        }
        ComponentCmd::Verify { name, update } => {
            let c = ctx.runtimes.component(&name)?;
            if update {
                let n = c.write_manifest()?;
                println!("Recorded {n} file hashes for '{name}'");
            } else {
                match c.verify_manifest()? {
                    None => bail!("'{name}' has no hash manifest; record one with --update"),
                    Some(p) if p.is_empty() => println!("'{name}': all files match"),
                    Some(p) => {
                        for x in &p {
                            println!("{x}");
                        }
                        bail!("'{name}': {} file(s) differ from the manifest", p.len());
                    }
                }
            }
        }
        ComponentCmd::Add { name, path } => {
            if !["dxvk", "dxmt", "moltenvk"].contains(&name.as_str()) {
                bail!("component name must be 'dxvk', 'dxmt' or 'moltenvk'");
            }
            let c = ctx.runtimes.add_component(&name, &path)?;
            ctx.runtimes.save()?;
            println!("Registered component '{}' at {}", c.name, c.root.display());
        }
        ComponentCmd::Install {
            name,
            source,
            sha256,
        } => {
            if name != "dxvk" && name != "dxmt" {
                bail!("component name must be 'dxvk' or 'dxmt'");
            }
            let c = provision::install_component(
                &name,
                &source,
                sha256.as_deref(),
                &ctx.settings,
                &mut ctx.runtimes,
                &mut cli_progress,
            )?;
            println!("Installed component '{}' at {}", c.name, c.root.display());
        }
        ComponentCmd::Remove { name } => {
            if !ctx.runtimes.remove_component(&name) {
                bail!("component '{name}' is not registered");
            }
            ctx.runtimes.save()?;
            println!("Unregistered component '{name}'");
        }
    }
    Ok(())
}

fn bottle_cmd(ctx: &mut Ctx, c: BottleCmd) -> Result<()> {
    match c {
        BottleCmd::List => {
            let default = ctx.store.default_name()?;
            let bottles = ctx.store.list()?;
            if bottles.is_empty() {
                println!("No bottles. Create one with `crossreverse bottle create NAME`.");
            }
            for b in bottles {
                let mark = if default.as_deref() == Some(&b.name) {
                    "*"
                } else {
                    " "
                };
                let shared = if b.is_managed() { " [shared]" } else { "" };
                println!(
                    "{mark} {:<20} {:<11} {:<6} {:<10} {}{shared}",
                    b.name,
                    b.template().unwrap_or("?"),
                    b.arch().as_str(),
                    b.graphics_backend()
                        .ok()
                        .flatten()
                        .map(|g| g.to_string())
                        .unwrap_or_else(|| "auto".into()),
                    b.description().unwrap_or("")
                );
            }
        }
        BottleCmd::Templates => {
            for t in template::TEMPLATES {
                println!("{:<11} {:<6} {}", t.id, t.arch.as_str(), t.description);
            }
        }
        BottleCmd::Create {
            name,
            template: tpl,
            runtime,
            description,
            default,
            dll,
            accept_microsoft_terms,
            with,
            dotnet48,
            bare,
        } => {
            if accept_microsoft_terms {
                base::accept_terms(&ctx.settings)?;
            }
            let accepted = accept_microsoft_terms || base::terms_accepted(&ctx.settings);
            // What was asked for: --with, else what was chosen last time,
            // else Visual C++ for someone who accepted Microsoft's terms.
            let asked = with.is_some() || dotnet48;
            let mut options = match &with {
                Some(list) => base::parse_options(list)?,
                None => base::saved_selection(&ctx.settings).unwrap_or_else(|| {
                    if accepted {
                        base::Dependencies::visual_cpp().options
                    } else {
                        Vec::new()
                    }
                }),
            };
            if dotnet48 {
                options.push("dotnet48".into());
            }
            let mut deps = base::Dependencies::from_ids(&options);
            if bare || dll.is_some() {
                deps = base::Dependencies::none();
            }
            if deps.needs_terms() && !accepted {
                let (mine, ours): (Vec<_>, Vec<_>) = deps
                    .options
                    .iter()
                    .filter_map(|o| base::option(o))
                    .partition(|o| o.microsoft);
                if asked {
                    bail!(
                        "{} need Microsoft's license terms ({}); add --accept-microsoft-terms",
                        mine.iter().map(|o| o.label).collect::<Vec<_>>().join(", "),
                        mine[0].terms_url
                    );
                }
                // Remembered from an earlier bottle but never accepted here.
                eprintln!(
                    "Leaving out {}: accept Microsoft's license terms ({}) with --accept-microsoft-terms to include them.",
                    mine.iter().map(|o| o.label).collect::<Vec<_>>().join(", "),
                    mine[0].terms_url
                );
                deps = base::Dependencies::from_ids(
                    &ours.iter().map(|o| o.id.to_string()).collect::<Vec<_>>(),
                );
            } else if deps.is_empty() && !bare && dll.is_none() && !accepted {
                eprintln!(
                    "Visual C++ is not included. To add it to new bottles, accept Microsoft's license terms\n({}) with --accept-microsoft-terms.",
                    base::VC_TERMS_URL
                );
            }
            let tpl = template::find(tpl.as_deref().unwrap_or(ctx.settings.default_template()))?;
            eprintln!(
                "Creating bottle '{name}' ({}); Wine is initialising the prefix...",
                tpl.description
            );
            let b = if bare || dll.is_some() {
                ctx.launcher().create_bottle(
                    &name,
                    tpl,
                    runtime.as_deref(),
                    description.as_deref(),
                    dll.as_deref(),
                )?
            } else {
                let new = base::NewBottle {
                    name: &name,
                    template: tpl,
                    runtime: runtime.as_deref(),
                    description: description.as_deref(),
                };
                let catalog = Catalog::load(&ctx.settings.user_dir);
                if let Ok(r) = base::readiness(
                    &ctx.launcher(),
                    &catalog,
                    tpl,
                    runtime.as_deref(),
                    &deps.options,
                ) {
                    eprintln!("{}", readiness_text(r));
                }
                let made = base::create_bottle(
                    &ctx.launcher(),
                    &catalog,
                    &new,
                    deps.clone(),
                    &mut cli_progress,
                )?;
                if asked {
                    base::save_selection(&ctx.settings, &deps.options)?;
                }
                made.bottle
            };
            if default || ctx.store.default_name()?.is_none() {
                ctx.store.set_default(&b.name)?;
            }
            println!("Created bottle '{}' at {}", b.name, b.path.display());
        }
        BottleCmd::Options {
            template: tpl,
            runtime,
        } => {
            let tpl = template::find(tpl.as_deref().unwrap_or(ctx.settings.default_template()))?;
            let catalog = Catalog::load(&ctx.settings.user_dir);
            let accepted = base::terms_accepted(&ctx.settings);
            let chosen = base::saved_selection(&ctx.settings).unwrap_or_else(|| {
                if accepted {
                    base::Dependencies::visual_cpp().options
                } else {
                    Vec::new()
                }
            });
            println!(
                "Packages a new bottle can come with (`bottle create --with LIST`); * = chosen by default.\nMicrosoft's license terms are {}.\n",
                if accepted { "accepted" } else { "not accepted yet (--accept-microsoft-terms)" }
            );
            for o in base::OPTIONS {
                let have = base::option_downloaded(&ctx.settings, &catalog, tpl.arch, o.id);
                println!(
                    "{} {:<9} {:<24} {}{}",
                    if chosen.iter().any(|c| c == o.id) {
                        "*"
                    } else {
                        " "
                    },
                    o.id,
                    o.label,
                    o.hint,
                    if have { "  [downloaded]" } else { "" }
                );
            }
            println!(
                "\nSets: recommended = {}; all = every package above.",
                base::recommended().join(", ")
            );
            if let Ok(r) =
                base::readiness(&ctx.launcher(), &catalog, tpl, runtime.as_deref(), &chosen)
            {
                println!("With the default choice: {}", readiness_text(r));
            }
        }
        BottleCmd::Info { name } => {
            let b = ctx.store.open(name.as_deref())?;
            println!("name:        {}", b.name);
            println!("path:        {}", b.path.display());
            println!("id:          {}", b.bottle_id().unwrap_or("-"));
            println!("template:    {}", b.template().unwrap_or("-"));
            println!("windows:     {}", b.windows_version().unwrap_or("-"));
            println!("arch:        {}", b.arch().as_str());
            println!("runtime:     {}", b.runtime_name().unwrap_or("(default)"));
            println!(
                "graphics:    {}",
                b.graphics_backend()?
                    .map(|g| g.to_string())
                    .unwrap_or_else(|| "auto".into())
            );
            println!(
                "classic res: {}",
                match b.mode_emulation() {
                    Some(true) => "on",
                    Some(false) => "off",
                    None => "auto (on for DirectX 9/8/DirectDraw games)",
                }
            );
            println!(
                "auto graphics: {}",
                on_off(
                    b.flag(crossreverse_core::bottle::FLAG_AUTO_GRAPHICS)
                        .unwrap_or(false)
                )
            );
            println!("sync:        {}", b.sync_mode());
            println!(
                "metal hud:   {}",
                on_off(
                    b.flag(crossreverse_core::bottle::FLAG_METAL_HUD)
                        .unwrap_or(false)
                )
            );
            println!(
                "high res:    {}",
                on_off(
                    b.flag(crossreverse_core::bottle::FLAG_HIGH_RES)
                        .unwrap_or(false)
                )
            );
            println!(
                "dlss:        {}",
                on_off(
                    b.flag(crossreverse_core::bottle::FLAG_DLSS)
                        .unwrap_or(false)
                )
            );
            println!(
                "template rev: {} (current {})",
                b.template_revision(),
                template::TEMPLATE_REVISION
            );
            if b.is_managed() {
                println!("shared:      yes (read-only; launching makes a private copy)");
            }
            println!("description: {}", b.description().unwrap_or(""));
            println!(
                "default:     {}",
                ctx.store.default_name()?.as_deref() == Some(&b.name)
            );
        }
        BottleCmd::Delete { name, yes } => {
            if !yes {
                bail!("this moves bottle '{name}' and everything installed in it to the Trash; re-run with --yes");
            }
            let trash = std::env::var_os("HOME")
                .map(PathBuf::from)
                .context("HOME is not set")?
                .join(".Trash");
            let b = ctx.store.open(Some(&name))?;
            for app in desktop::remove_all_launchers(&b)? {
                println!("Removed launcher {}", app.display());
            }
            let dest = ctx.store.trash(&name, &trash)?;
            println!("Moved bottle '{name}' to {}", dest.display());
        }
        BottleCmd::Rename { old, new } => {
            ctx.store.rename(&old, &new)?;
            println!("Renamed '{old}' to '{new}'");
            // Launchers call the bottle by name: rebuild them.
            let b = ctx.store.open(Some(&new))?;
            if b.desktopdata().join(desktop::LAUNCHERS_STATE).exists() {
                print_sync(&desktop::sync(
                    &b,
                    &ctx.settings.launchers_dir(),
                    &cli_executable(),
                )?);
            }
        }
        BottleCmd::Sync { name } => {
            let b = ctx.store.open(name.as_deref())?;
            print_sync(&desktop::sync(
                &b,
                &ctx.settings.launchers_dir(),
                &cli_executable(),
            )?);
        }
        BottleCmd::AddProgram {
            name,
            exe,
            title,
            args,
        } => {
            let b = ctx.store.open(Some(&name))?;
            let exe = std::path::absolute(&exe).unwrap_or(exe);
            let title = title.unwrap_or_else(|| desktop::suggest_program_name(&exe));
            let lnk = desktop::add_program(&b, &exe, &title, &args)?;
            println!("added '{title}' ({})", lnk.display());
            print_sync(&desktop::sync(
                &b,
                &ctx.settings.launchers_dir(),
                &cli_executable(),
            )?);
        }
        BottleCmd::Menus { name, all } => {
            let b = ctx.store.open(name.as_deref())?;
            let entries = desktop::scan(&b);
            if entries.is_empty() {
                println!("No Start Menu shortcuts in '{}'.", b.name);
            }
            for e in entries.iter().filter(|e| all || !e.hidden) {
                let folder = if e.folder.is_empty() {
                    String::new()
                } else {
                    format!("{}/", e.folder.join("/"))
                };
                let hidden = if e.hidden { " (hidden)" } else { "" };
                let exts = if e.extensions.is_empty() {
                    String::new()
                } else {
                    format!("  [.{}]", e.extensions.join(", ."))
                };
                println!(
                    "{folder}{}{hidden}  -> {}{exts}",
                    e.name,
                    e.target.as_deref().unwrap_or("?")
                );
            }
        }
        BottleCmd::Launcher { name, exe, title } => {
            let b = ctx.store.open(Some(&name))?;
            let unix = if exe.contains(':') && !exe.starts_with('/') {
                desktop::windows_to_unix(&b.path, &exe)
                    .with_context(|| format!("cannot map '{exe}' into the bottle"))?
            } else {
                PathBuf::from(&exe)
            };
            if !unix.is_file() {
                bail!("{} does not exist", unix.display());
            }
            let title = title.unwrap_or_else(|| {
                unix.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
            let id = format!(
                "manual-{}",
                title
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .collect::<String>()
                    .to_lowercase()
            );
            let icons = b.desktopdata().join("icons");
            let (png, icns) = (
                icons.join(format!("{id}.png")),
                icons.join(format!("{id}.icns")),
            );
            let icon = desktop::extract_icon_png(&unix, &png).unwrap_or(false)
                && desktop::png_to_icns(&png, &icns).is_ok();
            let spec = LauncherSpec {
                name: title.clone(),
                bottle: b.name.clone(),
                bottle_id: b.bottle_id().unwrap_or(&b.name).to_string(),
                entry_id: id,
                cli: cli_executable(),
                action: LaunchAction::Run(unix, vec![]),
                icns: icon.then_some(icns),
                extensions: vec![],
            };
            let app = ctx
                .settings
                .launchers_dir()
                .join(&b.name)
                .join(format!("{title}.app"));
            desktop::create_launcher_app(&spec, &app)?;
            println!("Created {}", app.display());
        }
        BottleCmd::Archive { name, file } => {
            ctx.store.archive(&name, &file)?;
            println!("Archived '{name}' to {}", file.display());
        }
        BottleCmd::Restore { file, name } => {
            let b = ctx.store.restore(&file, name.as_deref())?;
            println!("Restored bottle '{}' at {}", b.name, b.path.display());
            let hooks = crossreverse_core::hooks::bottle_hooks(&b.path);
            if !hooks.is_empty() {
                eprintln!(
                    "warning: this archive contains {} hook script(s) that will run on this bottle's next upgrade, install or delete. Review them, and delete any you don't trust:",
                    hooks.len()
                );
                for h in hooks {
                    eprintln!("  {}", h.display());
                }
            }
        }
        BottleCmd::Copy { from, to } => {
            let b = ctx.store.copy(&from, &to)?;
            println!("Copied '{from}' to '{}'", b.name);
        }
        BottleCmd::Default { clear: true, .. } => {
            ctx.store.clear_default()?;
            println!("Cleared the default bottle");
        }
        BottleCmd::Default { name: None, .. } => match ctx.store.default_name()? {
            Some(n) => println!("{n}"),
            None => println!("(none)"),
        },
        BottleCmd::Default {
            name: Some(name), ..
        } => {
            ctx.store.set_default(&name)?;
            println!("Default bottle is now '{name}'");
        }
        BottleCmd::Set { name, key, value }
            if matches!(
                key.to_ascii_lowercase().as_str(),
                "emulate-modes" | "classic-resolutions"
            ) =>
        {
            let v = match value.to_ascii_lowercase().as_str() {
                "auto" => None,
                "on" | "yes" | "true" | "1" => Some(true),
                "off" | "no" | "false" | "0" => Some(false),
                other => bail!("{key} must be on, off or auto, not '{other}'"),
            };
            let launcher = Launcher::new(&ctx.settings, &ctx.store, &ctx.runtimes);
            if let Some(rt) = launcher.set_mode_emulation(&name, v)? {
                println!(
                    "Moved '{name}' to runtime '{rt}' (it can fake classic resolutions); \
                     the bottle is upgraded on its next launch. Moving it back to an \
                     older Wine afterwards is not supported."
                );
            }
            println!("Updated '{name}': {key} = {value}");
        }
        BottleCmd::Set { name, key, value } => {
            let mut b = ctx.store.open(Some(&name))?;
            use crossreverse_core::bottle::{
                FLAG_AUTO_GRAPHICS, FLAG_DLSS, FLAG_HIGH_RES, FLAG_METAL_HUD,
            };
            match key.to_ascii_lowercase().as_str() {
                "graphics" | "backend" => {
                    let backend = match value.as_str() {
                        "auto" => None,
                        "best" => {
                            b.set_flag(FLAG_AUTO_GRAPHICS, Some(true));
                            None
                        }
                        v => Some(v.parse::<GraphicsBackend>()?),
                    };
                    b.set_graphics_backend(backend);
                }
                "autographics" | "auto-graphics" => {
                    b.set_flag(FLAG_AUTO_GRAPHICS, Some(parse_on_off(&value)?))
                }
                "hud" | "metalhud" | "metal-hud" => {
                    b.set_flag(FLAG_METAL_HUD, Some(parse_on_off(&value)?))
                }
                "highres" | "retina" | "high-resolution" => {
                    b.set_flag(FLAG_HIGH_RES, Some(parse_on_off(&value)?))
                }
                "dlss" => b.set_flag(FLAG_DLSS, Some(parse_on_off(&value)?)),
                "sync" => b.set_sync(&value)?,
                "runtime" => {
                    ctx.runtimes.get(&value)?;
                    b.set_bottle_value("Runtime", &value);
                }
                "description" => b.set_bottle_value("Description", &value),
                other => bail!(
                    "unknown setting '{other}' (graphics, sync, runtime, emulate-modes, description, hud, highres, dlss, autographics)"
                ),
            }
            b.save()?;
            println!("Updated '{}': {key} = {value}", b.name);
        }
        BottleCmd::Apps { name } => {
            let b = ctx.store.open(name.as_deref())?;
            let apps = detect::installed_apps(&b);
            if apps.is_empty() {
                println!("No programs registered in '{}'.", b.name);
            }
            for a in apps {
                println!(
                    "{:<40} {:<14} {}",
                    a.display_name,
                    a.version,
                    if a.publisher.is_empty() {
                        a.key.clone()
                    } else {
                        a.publisher.clone()
                    }
                );
            }
        }
        BottleCmd::Reboot { name } => {
            let b = ctx.store.open(name.as_deref())?;
            maintenance::reboot(&ctx.launcher(), &b.name)?;
            println!("Restarted '{}'", b.name);
        }
        BottleCmd::Shutdown { name } => {
            let b = ctx.store.open(name.as_deref())?;
            maintenance::shutdown(&ctx.launcher(), &b.name)?;
            println!("Shut down '{}'", b.name);
        }
        BottleCmd::Repair { name } => {
            eprintln!("Repairing '{name}'...");
            let r = maintenance::repair(&ctx.launcher(), &name)?;
            for a in &r.actions {
                println!("  {a}");
            }
            println!(
                "Missing Windows system files: {} before, {} after",
                r.missing_before.len(),
                r.missing_after.len()
            );
            for m in r.missing_after.iter().take(10) {
                println!("  still missing: {m}");
            }
            if !r.registry_missing.is_empty() {
                println!(
                    "Registry files recreated by Wine: {}",
                    r.registry_missing.join(", ")
                );
            }
        }
        BottleCmd::Upgrade { name } => {
            {
                let mut b = ctx.store.open(Some(&name))?;
                b.set_bottle_value("TemplateRevision", "1");
                b.save()?;
            }
            let p = ctx.launcher().prepare(
                Some(&name),
                RunMode::Wineserver {
                    args: vec!["-w".into()],
                },
                &LaunchOptions::default(),
            )?;
            let steps = p.template_steps.len();
            print_warnings(&p);
            ctx.launcher().execute(p)?;
            println!("Upgraded '{name}' ({steps} step(s))");
        }
        BottleCmd::Uuid { name, new, set } => {
            if new || set.is_some() {
                let (id, had) = maintenance::set_uuid(&ctx.store, &name, set.as_deref())?;
                println!("Bottle id of '{name}' is now {id}");
                if had {
                    let b = ctx.store.open(Some(&name))?;
                    print_sync(&desktop::sync(
                        &b,
                        &ctx.settings.launchers_dir(),
                        &cli_executable(),
                    )?);
                }
            } else {
                println!(
                    "{}",
                    ctx.store.open(Some(&name))?.bottle_id().unwrap_or("-")
                );
            }
        }
        BottleCmd::Publish { name, system } => {
            let root = PathBuf::from(if system {
                maintenance::SYSTEM_ROOT
            } else {
                maintenance::SHARED_ROOT
            });
            let dest = maintenance::publish(&ctx.store, &name, &root, system)?;
            println!(
                "Published '{name}' to {}; every user of this Mac now sees it (their first launch makes a private copy)",
                dest.display()
            );
        }
        BottleCmd::Package {
            name,
            file,
            version,
        } => {
            eprintln!("Building {}...", file.display());
            maintenance::package(&ctx.store, &name, &file, &version)?;
            println!(
                "Built {}; it installs '{name}' into {} for all users",
                file.display(),
                maintenance::SHARED_ROOT
            );
        }
        BottleCmd::Panel { name, panel } => {
            let b = ctx.store.open(Some(&name))?;
            match panel {
                None => {
                    for p in panels::list(&b) {
                        println!("{:<12} {:<28} {}", p.id, p.name, p.description);
                    }
                }
                Some(id) => {
                    let p = panels::find(&b, &id).with_context(|| {
                        format!("no control panel '{id}'; see `crossreverse bottle panel {name}`")
                    })?;
                    let l = LaunchArgs {
                        bottle: Some(b.name.clone()),
                        ..Default::default()
                    };
                    let code = launch_code(ctx, &l, p.mode())?;
                    if code != 0 {
                        anyhow::bail!("control panel '{id}' exited with status {code}");
                    }
                }
            }
        }
        BottleCmd::Assoc {
            name,
            enable,
            disable,
        } => {
            let mut b = ctx.store.open(Some(&name))?;
            if let Some(e) = enable.or(disable.clone()) {
                b.set_association(&e, disable.is_none());
                b.save()?;
                println!(
                    "{} .{} for launchers in '{name}'",
                    if disable.is_none() {
                        "Enabled"
                    } else {
                        "Disabled"
                    },
                    e.trim_start_matches('.')
                );
                print_sync(&desktop::sync(
                    &b,
                    &ctx.settings.launchers_dir(),
                    &cli_executable(),
                )?);
            } else {
                let sys = crossreverse_core::registry::Hive::load(&b.path.join("system.reg"));
                let user = crossreverse_core::registry::Hive::load(&b.path.join("user.reg"));
                let assocs = crossreverse_core::registry::associations(&sys, &user);
                if assocs.is_empty() {
                    println!("No file associations registered in '{name}'.");
                }
                for a in assocs {
                    println!(
                        "{} .{:<8} {}",
                        if b.association_enabled(&a.extension) {
                            "on "
                        } else {
                            "off"
                        },
                        a.extension,
                        a.program
                    );
                }
            }
        }
        BottleCmd::EnvVar {
            name,
            assignment,
            unset,
        } => {
            kv_section(ctx, &name, SECTION_ENV, assignment, unset)?;
        }
        BottleCmd::Dll {
            name,
            assignment,
            unset,
        } => {
            kv_section(ctx, &name, SECTION_DLL, assignment, unset)?;
        }
    }
    Ok(())
}

fn cli_progress(p: Progress) {
    match p {
        Progress::Step(m) => eprintln!("==> {m}"),
        Progress::Info(m) => eprintln!("    {m}"),
        Progress::Warning(m) => eprintln!("    warning: {m}"),
    }
}

fn update_cmd(ctx: &mut Ctx, c: UpdateCmd) -> Result<()> {
    if let UpdateCmd::Auto { value } = &c {
        let on = parse_on_off(value)?;
        ctx.settings
            .file
            .set("Updates", "AutoCheck", if on { "on" } else { "off" });
        ctx.settings.save()?;
        println!("Automatic update checks {}", if on { "on" } else { "off" });
        return Ok(());
    }
    if let UpdateCmd::Feed { url } = &c {
        ctx.settings.file.set("Updates", "FeedURL", url);
        ctx.settings.save()?;
        println!("Update feed set to {url}");
        return Ok(());
    }
    let feed = update::feed_url(&ctx.settings).context("no update feed available")?;
    match update::check(&feed)? {
        None => println!("crossreverse {} is up to date", update::CURRENT_VERSION),
        Some(info) => {
            println!(
                "Version {} is available (you have {})",
                info.version,
                update::CURRENT_VERSION
            );
            if let Some(n) = &info.notes {
                println!("{n}");
            }
            if matches!(c, UpdateCmd::Download | UpdateCmd::Install) {
                let path = update::download(&info, &ctx.settings.cache_dir(), &mut cli_progress)?;
                println!("Downloaded to {}", path.display());
                if matches!(c, UpdateCmd::Install) {
                    update::install(&path, &mut cli_progress)?;
                    println!("Installing; CrossReverse reopens in a few seconds.");
                }
            }
        }
    }
    Ok(())
}

fn rating_label(r: &Recipe, file: &ratings::RatingsFile) -> String {
    ratings::verdict(r, file)
        .map(|v| v.level.label().to_string())
        .unwrap_or_default()
}

fn recipes_cmd(ctx: &mut Ctx, c: RecipesCmd) -> Result<()> {
    match c {
        RecipesCmd::Import { file, name, trust } => {
            let rep = crosstie::import_file(&file)?;
            for w in rep.warnings.iter().take(20) {
                eprintln!("warning: {w}");
            }
            if rep.warnings.len() > 20 {
                eprintln!("warning: ... and {} more", rep.warnings.len() - 20);
            }
            if rep.recipes.is_empty() {
                bail!("no usable apps in {}", file.display());
            }
            let name = name.unwrap_or_else(|| {
                format!(
                    "crosstie-{}",
                    file.file_stem().unwrap_or_default().to_string_lossy()
                )
            });
            let out = crosstie::save_bundle(&ctx.settings.user_dir, &name, &rep.recipes, trust)?;
            println!(
                "Imported {} recipes ({} skipped) into {}",
                rep.recipes.len(),
                rep.skipped.len(),
                out.display()
            );
            if !trust {
                println!("They are marked untrusted: installing one asks for --trust. CrossTie data belongs to its publisher; use it only as their terms allow.");
            }
            return Ok(());
        }
        RecipesCmd::Update => {
            let r = feed::update(&mut ctx.settings, &mut cli_progress)?;
            ctx.settings.save()?;
            println!(
                "Recipes updated: {} recipes, {} skipped",
                r.recipes,
                r.skipped.len()
            );
            return Ok(());
        }
        RecipesCmd::Feed { url, auto } => {
            if let Some(u) = &url {
                ctx.settings.file.set(feed::SECTION, "FeedURL", u);
            }
            if let Some(a) = &auto {
                let on = parse_on_off(a)?;
                ctx.settings
                    .file
                    .set(feed::SECTION, "AutoUpdate", if on { "on" } else { "off" });
            }
            if url.is_some() || auto.is_some() {
                ctx.settings.save()?;
            }
            println!(
                "feed: {}\nautomatic updates: {}\nlast updated: {}",
                feed::feed_url(&ctx.settings).unwrap_or_else(|| "(none)".into()),
                on_off(feed::auto_update(&ctx.settings)),
                feed::last_updated(&ctx.settings)
                    .map(|t| format!("{t} (unix time)"))
                    .unwrap_or_else(|| "never".into())
            );
            return Ok(());
        }
        _ => {}
    }
    let catalog = Catalog::load(&ctx.settings.user_dir);
    for w in &catalog.warnings {
        eprintln!("crossreverse: warning: {w}");
    }
    let rfile = ratings::RatingsFile::load(&ctx.settings.user_dir);
    match c {
        RecipesCmd::Import { .. } | RecipesCmd::Update | RecipesCmd::Feed { .. } => unreachable!(),
        RecipesCmd::Rate {
            id,
            medal,
            note,
            submit,
        } => {
            let r = load_recipe(&catalog, &id)?;
            let rt = ctx
                .runtimes
                .resolve(None, ctx.settings.default_runtime())
                .map(|r| format!("{} {}", r.name, r.version().unwrap_or_default()))
                .unwrap_or_default();
            let mut file = rfile;
            let level = file.rate(&r.id, &medal, &note, &rt)?;
            if submit {
                let url = ratings::submit_url(&ctx.settings).context(
                    "no rating service configured: set [Ratings] SubmitURL in crossreverse.conf",
                )?;
                let entry = file.get(&r.id).cloned().expect("just rated");
                ratings::submit(&url, &r, &entry)?;
                if let Some(e) = file.ratings.get_mut(&r.id.to_ascii_lowercase()) {
                    e.submitted = true;
                }
                println!("Sent your rating to {url}");
            }
            file.save(&ctx.settings.user_dir)?;
            println!("Rated {}: {}", r.name, level.label());
        }
        RecipesCmd::List { all, featured } => {
            let list: Vec<&Recipe> = if featured {
                catalog.featured()
            } else {
                catalog
                    .all()
                    .iter()
                    .filter(|r| all || !r.component)
                    .collect()
            };
            for r in list {
                println!(
                    "{:<22} {:<18} {:<18} {}",
                    r.id,
                    truncate(&r.category, 18),
                    rating_label(r, &rfile),
                    r.name
                );
            }
        }
        RecipesCmd::Search { query } => {
            let found = catalog.search(&query);
            if found.is_empty() {
                println!("No recipes match '{query}'. Install it as an unlisted app: crossreverse install --installer SETUP.exe");
            }
            for r in found {
                println!(
                    "{:<22} {:<18} {:<18} {}",
                    r.id,
                    truncate(&r.category, 18),
                    rating_label(r, &rfile),
                    r.name
                );
            }
        }
        RecipesCmd::Show { id } => {
            let r = load_recipe(&catalog, &id)?;
            println!("{} ({})", r.name, r.id);
            if !r.description.is_empty() {
                println!("{}", r.description);
            }
            println!("category:  {}", r.category);
            println!(
                "template:  {}",
                r.template.as_deref().unwrap_or("(default)")
            );
            if let Some(h) = &r.homepage {
                println!("homepage:  {h}");
            }
            if let Some(i) = &r.installer {
                println!(
                    "installer: {}",
                    i.url.as_deref().unwrap_or("(local file needed)")
                );
                println!("checksum:  {}", i.sha256.as_deref().unwrap_or("not pinned"));
            }
            if let Some(n) = &r.notes {
                println!("notes:     {n}");
            }
            if let Some(n) = &r.install_notes {
                println!("install:   {n}");
            }
            if let Some(v) = ratings::verdict(&r, &rfile) {
                println!("rating:    {} ({})", v.level.label(), v.basis);
            }
            if let Some(sid) = &r.steam_id {
                println!(
                    "steam:     app {sid}{}",
                    if r.is_steam_game() {
                        " (installed through Steam)"
                    } else {
                        ""
                    }
                );
            }
            if let Some(p) = &r.download_page {
                println!("download:  {p}");
            }
            if !r.download_globs.is_empty() {
                println!("detects:   {}", r.download_globs.join(", "));
            }
            if let Some(v) = &r.verify {
                let mut parts: Vec<String> = Vec::new();
                parts.extend(v.key_pattern.iter().map(|k| format!("key {k}")));
                parts.extend(v.display_pattern.iter().map(|k| format!("name {k}")));
                parts.extend(v.files.iter().cloned());
                parts.extend(v.native_dlls.iter().cloned());
                println!("verifies:  {}", parts.join("; "));
            }
            if r.post_install_reboot {
                println!("reboot:    after install");
            }
            if !r.run.is_empty() {
                println!(
                    "runs:      {}",
                    r.run
                        .iter()
                        .map(|x| x.program.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            if r.untrusted {
                println!("trust:     untrusted (imported); install with --trust");
            }
            println!("source:    {}", r.source);
            let mut cat = catalog.clone();
            cat.insert(r.clone());
            let plan: Vec<String> = cat.resolve(&r.id)?.into_iter().map(|x| x.id).collect();
            println!("plan:      {}", plan.join(" -> "));
        }
    }
    Ok(())
}

/// A recipe id from the catalogue, or a path to a recipe file.
fn load_recipe(catalog: &Catalog, id_or_path: &str) -> Result<Recipe> {
    let p = std::path::Path::new(id_or_path);
    if id_or_path.ends_with(".toml") || p.is_file() {
        return Ok(Recipe::load(p)?);
    }
    catalog
        .get(id_or_path)
        .cloned()
        .with_context(|| format!("unknown recipe '{id_or_path}'; see `crossreverse recipes list`"))
}

struct InstallArgs {
    recipe: Option<String>,
    bottle: Option<String>,
    new_bottle: Option<String>,
    template: Option<String>,
    installer: Option<PathBuf>,
    installer_args: Vec<String>,
    no_deps: bool,
    runtime: Option<String>,
    trust: bool,
    force: bool,
    detect: bool,
    steam: Option<String>,
}

fn install_cmd(ctx: &Ctx, a: InstallArgs) -> Result<()> {
    let mut catalog = Catalog::load(&ctx.settings.user_dir);
    let mut installer = a.installer.clone();
    let mut recipe_arg = a.recipe.clone();
    if let Some(id) = &a.steam {
        if !id.chars().all(|c| c.is_ascii_digit()) || id.is_empty() {
            bail!("--steam expects a numeric Steam app id");
        }
        let r = catalog
            .all()
            .iter()
            .find(|r| r.steam_id.as_deref() == Some(id.as_str()) && r.is_steam_game())
            .cloned()
            .unwrap_or_else(|| Recipe {
                id: format!("steam-{id}"),
                name: format!("Steam app {id}"),
                steam_id: Some(id.clone()),
                template: Some("win10_64".into()),
                source: "steam".into(),
                ..Default::default()
            });
        recipe_arg = Some(r.id.clone());
        catalog.insert(r);
    }
    if a.detect {
        let found = detect::scan_downloads(&detect::download_dirs(&ctx.settings), &catalog, 0);
        let pick = match &recipe_arg {
            Some(id) => {
                let rid = load_recipe(&catalog, id)?.id;
                found
                    .into_iter()
                    .find(|f| f.recipe.as_deref() == Some(rid.as_str()))
            }
            None => found.into_iter().next(),
        };
        match pick {
            Some(f) => {
                eprintln!("Using {}", f.path.display());
                if recipe_arg.is_none() {
                    recipe_arg = f.recipe.clone();
                }
                installer = Some(f.path);
            }
            None => {
                let discs = detect::scan_volumes(std::path::Path::new("/Volumes"), &catalog);
                let disc = discs
                    .into_iter()
                    .find(|d| recipe_arg.is_none() || d.recipe.is_some() && d.recipe == recipe_arg);
                match disc.and_then(|d| d.setup.map(|s| (s, d.recipe))) {
                    Some((setup, rid)) => {
                        eprintln!("Using install disc {}", setup.display());
                        if recipe_arg.is_none() {
                            recipe_arg = rid;
                        }
                        installer = Some(setup);
                    }
                    None => bail!("no matching installer found in Downloads or on a mounted disc; see `crossreverse detect`"),
                }
            }
        }
    }
    let (recipe_id, display) = match &recipe_arg {
        Some(r) => {
            let rec = load_recipe(&catalog, r)?;
            let out = (Some(rec.id.clone()), rec.name.clone());
            catalog.insert(rec);
            out
        }
        None => {
            let f = installer
                .as_ref()
                .context("give a recipe id/file, --installer, --detect or --steam")?;
            (
                None,
                f.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            )
        }
    };
    // Untrusted recipes: ask on a terminal instead of failing outright.
    let mut trust = a.trust;
    if !trust {
        if let Some(id) = &recipe_id {
            let plan = catalog.resolve(id)?;
            if let Some(u) = plan.iter().find(|r| r.untrusted) {
                eprintln!(
                    "'{}' comes from {}, a third-party recipe file whose signature crossreverse cannot check.",
                    u.name, u.source
                );
                trust = confirm("Install it anyway?");
                if !trust {
                    bail!("not installed (pass --trust to skip this question)");
                }
            }
        }
    }
    let target = match (a.bottle, a.new_bottle) {
        (Some(b), _) => Target::Existing(b),
        (None, Some(n)) => Target::New {
            name: n,
            template: a.template,
        },
        (None, None) => {
            let mut name = display.replace(['/', ':'], "-");
            let mut n = 2;
            while ctx.store.exists(&name) {
                name = format!("{} {n}", display.replace(['/', ':'], "-"));
                n += 1;
            }
            Target::New {
                name,
                template: a.template,
            }
        }
    };
    let mut req = InstallRequest::new(recipe_id, target);
    req.installer_file = installer;
    req.installer_args = a.installer_args;
    req.skip_dependencies = a.no_deps;
    req.runtime = a.runtime;
    req.allow_untrusted = trust;
    req.force = a.force;
    let launcher = ctx.launcher();
    let engine = Installer::new(&launcher, &catalog);
    let report = engine.install(&req, &mut cli_progress)?;
    if ctx.store.default_name()?.is_none() {
        ctx.store.set_default(&report.bottle)?;
    }
    println!(
        "Installed into bottle '{}': {}",
        report.bottle,
        report.installed.join(", ")
    );
    if !report.skipped.is_empty() {
        println!("Already present: {}", report.skipped.join(", "));
    }
    for v in &report.verified {
        println!("Verified {v}");
    }
    for app in &report.new_apps {
        println!("New program: {} {}", app.display_name, app.version);
    }
    for g in &report.steam_pending {
        println!("{g}: Steam is downloading it; launchers appear after you start it once.");
    }
    print_sync(&report.launchers);
    for w in &report.warnings {
        eprintln!("warning: {w}");
    }
    Ok(())
}

fn detect_cmd(ctx: &Ctx, days: u64) -> Result<()> {
    let catalog = Catalog::load(&ctx.settings.user_dir);
    let found = detect::scan_downloads(&detect::download_dirs(&ctx.settings), &catalog, days);
    if found.is_empty() {
        println!("No Windows installers in your Downloads or Desktop folders.");
    }
    for f in &found {
        let name = f
            .recipe
            .as_deref()
            .and_then(|id| catalog.get(id))
            .map(|r| format!("{} (recipe {})", r.name, r.id))
            .unwrap_or_else(|| "unlisted".into());
        println!(
            "{:<50} {:>8.1} MB  {name}",
            f.path.display(),
            f.size as f64 / 1e6
        );
    }
    for d in detect::scan_volumes(std::path::Path::new("/Volumes"), &catalog) {
        println!(
            "disc: {} ({}) setup: {}{}",
            d.label,
            d.volume.display(),
            d.setup
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "?".into()),
            d.recipe
                .map(|r| format!(" recipe: {r}"))
                .unwrap_or_default()
        );
    }
    if !found.is_empty() {
        println!(
            "Install one with `crossreverse install [RECIPE] --detect` or `--installer PATH`."
        );
    }
    Ok(())
}

fn logs_cmd(ctx: &Ctx, c: LogsCmd) -> Result<()> {
    match c {
        LogsCmd::Presets => {
            for (n, d, ch) in logs::PRESETS {
                println!("{n:<10} {d}\n           {ch}");
            }
        }
        LogsCmd::List { bottle } => {
            let b = ctx.store.open(bottle.as_deref())?;
            let l = logs::list(&b);
            if l.is_empty() {
                println!("No logs. Run a program with `--debug-preset default` to make one.");
            }
            for f in l {
                println!("{:>10} KB  {}", f.size / 1024, f.path.display());
            }
        }
        LogsCmd::Clear { bottle } => {
            let b = ctx.store.open(bottle.as_deref())?;
            println!("Deleted {} log(s)", logs::prune(&b, 0));
        }
        LogsCmd::Show {
            bottle,
            file,
            channels,
            exclude,
            errors,
            no_fixme,
            grep,
            collapse,
            summary,
        } => {
            let path = match file {
                Some(f) => f,
                None => {
                    let b = ctx.store.open(bottle.as_deref())?;
                    logs::list(&b)
                        .into_iter()
                        .next()
                        .map(|l| l.path)
                        .context("no logs for this bottle")?
                }
            };
            let text = logs::tail(&path, 64 * 1024 * 1024)?;
            if summary {
                for (ch, n) in logs::channel_summary(&text).into_iter().take(40) {
                    println!("{n:>8}  {ch}");
                }
            } else {
                print!(
                    "{}",
                    logs::filter(
                        &text,
                        &logs::Filter {
                            channels,
                            exclude,
                            errors_only: errors,
                            no_fixme,
                            grep,
                            collapse,
                        }
                    )
                );
            }
        }
    }
    Ok(())
}

fn open_url_cmd(ctx: &mut Ctx, url: &str, yes: bool) -> Result<ExitCode> {
    let action = urlscheme::parse(url)?;
    let ask = |q: &str| yes || confirm(q);
    match action {
        urlscheme::UrlAction::Install { recipe, bottle } => {
            let catalog = Catalog::load(&ctx.settings.user_dir);
            let r = catalog
                .get(&recipe)
                .with_context(|| format!("the link asks for unknown recipe '{recipe}'"))?;
            println!("A link asks to install {} ({}).", r.name, r.id);
            if !ask("Install it?") {
                bail!("cancelled");
            }
            install_cmd(
                ctx,
                InstallArgs {
                    recipe: Some(recipe),
                    bottle,
                    new_bottle: None,
                    template: None,
                    installer: None,
                    installer_args: vec![],
                    no_deps: false,
                    runtime: None,
                    trust: false,
                    force: false,
                    detect: false,
                    steam: None,
                },
            )?;
        }
        urlscheme::UrlAction::Steam { app_id } => {
            println!("A link asks to install Steam app {app_id}.");
            if !ask("Install it through Steam?") {
                bail!("cancelled");
            }
            install_cmd(
                ctx,
                InstallArgs {
                    recipe: None,
                    bottle: None,
                    new_bottle: Some("Steam".to_string()).filter(|n| !ctx.store.exists(n)),
                    template: None,
                    installer: None,
                    installer_args: vec![],
                    no_deps: false,
                    runtime: None,
                    trust: false,
                    force: false,
                    detect: false,
                    steam: Some(app_id),
                }
                .with_existing_steam(ctx),
            )?;
        }
        urlscheme::UrlAction::Import { url } => {
            println!("A link asks to load recipes from {url}.");
            if !ask("Download and import them (as untrusted)?") {
                bail!("cancelled");
            }
            let cache = ctx.settings.cache_dir().join("url-import");
            let _ = std::fs::remove_dir_all(&cache);
            let (file, _) =
                crossreverse_core::install::fetch(&url, None, Some("import"), &cache, &mut |_| {})?;
            let bytes = std::fs::read(&file)?;
            let (recipes, skipped) = feed::parse_feed(&bytes, &format!("link:{url}"))?;
            if recipes.is_empty() {
                bail!("no usable recipes at {url}");
            }
            let recipes: Vec<Recipe> = recipes
                .into_iter()
                .map(|mut r| {
                    r.untrusted = true;
                    r
                })
                .collect();
            let name = format!("link-{}", recipes[0].id);
            let out = crosstie::save_bundle(&ctx.settings.user_dir, &name, &recipes, false)?;
            println!(
                "Imported {} recipe(s) ({} skipped) into {}",
                recipes.len(),
                skipped.len(),
                out.display()
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

impl InstallArgs {
    /// Installs into an existing "Steam" bottle when there is one.
    fn with_existing_steam(mut self, ctx: &Ctx) -> Self {
        if self.new_bottle.is_none() && ctx.store.exists("Steam") {
            self.bottle = Some("Steam".into());
        }
        self
    }
}

fn parse_on_off(v: &str) -> Result<bool> {
    match v.to_ascii_lowercase().as_str() {
        "on" | "yes" | "true" | "1" => Ok(true),
        "off" | "no" | "false" | "0" => Ok(false),
        other => bail!("expected on or off, not '{other}'"),
    }
}

fn on_off(b: bool) -> &'static str {
    if b {
        "on"
    } else {
        "off"
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

fn compat_cmd(ctx: &Ctx, c: CompatCmd) -> Result<()> {
    match c {
        CompatCmd::List { bottle } => {
            let b = ctx.store.open(bottle.as_deref())?;
            let mut warnings = Vec::new();
            let set = RuleSet::load(&b.path, &ctx.settings.user_dir, &mut warnings);
            for w in warnings {
                eprintln!("crossreverse: warning: {w}");
            }
            if set.rules.is_empty() {
                println!(
                    "No compatibility rules. Add some in {}",
                    ctx.settings.user_dir.join("compat.d").display()
                );
            }
            for (src, r) in &set.rules {
                let m = r
                    .exe
                    .clone()
                    .or_else(|| r.steam_id.as_ref().map(|s| format!("steam:{s}")))
                    .unwrap_or_default();
                println!("{:<24} {:<24} {}", r.id, m, src);
            }
        }
        CompatCmd::Check {
            bottle,
            program,
            args,
        } => {
            let b = ctx.store.open(bottle.as_deref())?;
            let set = RuleSet::load(&b.path, &ctx.settings.user_dir, &mut Vec::new());
            match set.find(&program, &args) {
                Some(r) => println!("{}", toml_rule(r)),
                None => println!("No rule matches {program}"),
            }
        }
    }
    Ok(())
}

fn toml_rule(r: &crossreverse_core::compat::CompatRule) -> String {
    let file = crossreverse_core::compat::RuleFile {
        rules: vec![r.clone()],
    };
    toml_string(&file)
}

fn toml_string<T: serde::Serialize>(v: &T) -> String {
    toml::to_string_pretty(v).unwrap_or_default()
}

fn print_sync(r: &desktop::SyncReport) {
    println!(
        "{} shortcuts: {} launchers created/updated, {} removed, {} unchanged",
        r.entries,
        r.created.len(),
        r.removed.len(),
        r.unchanged
    );
    for app in &r.created {
        println!("  + {}", app.display());
    }
    for app in &r.removed {
        println!("  - {}", app.display());
    }
    for e in &r.errors {
        eprintln!("  ! {e}");
    }
}

fn kv_section(
    ctx: &Ctx,
    name: &str,
    section: &str,
    assignment: Option<String>,
    unset: Option<String>,
) -> Result<()> {
    let mut b = ctx.store.open(Some(name))?;
    if let Some(k) = unset {
        if !b.config.remove(section, &k) {
            bail!("'{k}' is not set in bottle '{name}'");
        }
        b.save()?;
        return Ok(());
    }
    match assignment {
        Some(a) => {
            let (k, v) = a
                .split_once('=')
                .with_context(|| format!("expected KEY=VALUE, got '{a}'"))?;
            b.config.set(section, k.trim(), v.trim());
            b.save()?;
        }
        None => {
            for (k, v) in b.config.entries(section) {
                println!("{k}={v}");
            }
        }
    }
    Ok(())
}
