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
use crossreverse_core::{doctor, provision, update};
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
    },
    /// Per-app compatibility rules.
    #[command(subcommand)]
    Compat(CompatCmd),
    /// Check Rosetta, runtimes, D3DMetal, components and bottles.
    Doctor,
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
    },
    /// Search recipes by name, category or description.
    Search { query: String },
    /// Show a recipe and its install plan.
    Show { id: String },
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
    /// Set the update feed URL.
    Feed { url: String },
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
        /// (e.g. "mscoree,mshtml=" skips the Mono/Gecko prompts).
        #[arg(long)]
        dll: Option<String>,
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
    /// Change a setting: graphics, sync, runtime, description, winver-label.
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
        Cmd::Quit { bottle, wait } => {
            let l = LaunchArgs {
                bottle,
                no_upgrade: true,
                ..Default::default()
            };
            let arg = if wait { "-w" } else { "-k" };
            return launch(
                &ctx,
                &l,
                RunMode::Wineserver {
                    args: vec![arg.into()],
                },
            );
        }
        Cmd::Recipes(c) => recipes_cmd(&ctx, c)?,
        Cmd::Install {
            recipe,
            bottle,
            new_bottle,
            template,
            installer,
            installer_args,
            no_deps,
            runtime,
        } => install_cmd(
            &ctx,
            recipe,
            bottle,
            new_bottle,
            template,
            installer,
            installer_args,
            no_deps,
            runtime,
        )?,
        Cmd::Compat(c) => compat_cmd(&ctx, c)?,
        Cmd::Doctor => {
            let checks = doctor::run(&ctx.settings, &ctx.store, &ctx.runtimes);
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
        Ok(LaunchOptions {
            detach: self.detach,
            dll_overrides: self.dll.clone(),
            debug: self.debug.clone(),
            log_file: self.log.clone(),
            extra_env,
            workdir: self.workdir.clone(),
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

fn launch(ctx: &Ctx, l: &LaunchArgs, mode: RunMode) -> Result<ExitCode> {
    let mode_kind = match mode {
        RunMode::Exe { .. } | RunMode::Start { .. } => ModeKind::Wine,
        _ => ModeKind::Other,
    };
    let launcher = ctx.launcher();
    let p = launcher.prepare(l.bottle.as_deref(), mode, &l.options()?)?;
    print_warnings(&p);
    if l.dry_run {
        println!("bottle:   {} ({})", p.bottle.name, p.bottle.path.display());
        println!(
            "runtime:  {} ({})",
            p.runtime.name,
            p.runtime.root.display()
        );
        println!("graphics: {}", p.backend);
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
        return Ok(ExitCode::SUCCESS);
    }
    let sync_after = !l.detach
        && matches!(mode_kind, ModeKind::Wine)
        && p.bottle
            .config
            .get("Bottle", "MenuMode")
            .is_some_and(|m| m.eq_ignore_ascii_case("install"));
    let bottle_name = p.bottle.name.clone();
    let status = launcher.execute(p)?;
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
    Ok(match status.code() {
        Some(0) => ExitCode::SUCCESS,
        Some(c) => ExitCode::from(c.clamp(1, 255) as u8),
        None => ExitCode::from(1),
    })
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
                        let mut feats = vec![rt.layout.as_str()];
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
                        if rt.discovered {
                            feats.push("discovered");
                        }
                        println!(
                            "{mark} {:<14} [{}] {}",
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
        ComponentCmd::Add { name, path } => {
            if name != "dxvk" && name != "dxmt" {
                bail!("component name must be 'dxvk' or 'dxmt'");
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
                println!(
                    "{mark} {:<20} {:<9} {:<6} {:<10} {}",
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
                println!("{:<9} {:<6} {}", t.id, t.arch.as_str(), t.description);
            }
        }
        BottleCmd::Create {
            name,
            template: tpl,
            runtime,
            description,
            default,
            dll,
        } => {
            let tpl = template::find(tpl.as_deref().unwrap_or(ctx.settings.default_template()))?;
            eprintln!(
                "Creating bottle '{name}' ({}); Wine is initialising the prefix...",
                tpl.description
            );
            let b = ctx.launcher().create_bottle(
                &name,
                tpl,
                runtime.as_deref(),
                description.as_deref(),
                dll.as_deref(),
            )?;
            if default || ctx.store.default_name()?.is_none() {
                ctx.store.set_default(&b.name)?;
            }
            println!("Created bottle '{}' at {}", b.name, b.path.display());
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
        BottleCmd::Set { name, key, value } => {
            let mut b = ctx.store.open(Some(&name))?;
            match key.to_ascii_lowercase().as_str() {
                "graphics" | "backend" => {
                    let backend = if value == "auto" {
                        None
                    } else {
                        Some(value.parse::<GraphicsBackend>()?)
                    };
                    b.set_graphics_backend(backend);
                }
                "sync" => b.set_sync(&value)?,
                "runtime" => {
                    ctx.runtimes.get(&value)?;
                    b.set_bottle_value("Runtime", &value);
                }
                "description" => b.set_bottle_value("Description", &value),
                other => bail!("unknown setting '{other}' (graphics, sync, runtime, description)"),
            }
            b.save()?;
            println!("Updated '{}': {key} = {value}", b.name);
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
    if let UpdateCmd::Feed { url } = &c {
        ctx.settings.file.set("Updates", "FeedURL", url);
        ctx.settings.save()?;
        println!("Update feed set to {url}");
        return Ok(());
    }
    let feed = update::feed_url(&ctx.settings)
        .context("no update feed configured; set one with `crossreverse update feed URL`")?;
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
            if matches!(c, UpdateCmd::Download) {
                let path = update::download(&info, &ctx.settings.cache_dir(), &mut cli_progress)?;
                println!("Downloaded to {}", path.display());
            }
        }
    }
    Ok(())
}

fn recipes_cmd(ctx: &Ctx, c: RecipesCmd) -> Result<()> {
    let catalog = Catalog::load(&ctx.settings.user_dir);
    for w in &catalog.warnings {
        eprintln!("crossreverse: warning: {w}");
    }
    match c {
        RecipesCmd::List { all } => {
            for r in catalog.all().iter().filter(|r| all || !r.component) {
                println!("{:<18} {:<14} {}", r.id, r.category, r.name);
            }
        }
        RecipesCmd::Search { query } => {
            let found = catalog.search(&query);
            if found.is_empty() {
                println!("No recipes match '{query}'. Install it as an unlisted app: crossreverse install --installer SETUP.exe");
            }
            for r in found {
                println!("{:<18} {:<14} {}", r.id, r.category, r.name);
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

#[allow(clippy::too_many_arguments)]
fn install_cmd(
    ctx: &Ctx,
    recipe: Option<String>,
    bottle: Option<String>,
    new_bottle: Option<String>,
    template: Option<String>,
    installer: Option<PathBuf>,
    installer_args: Vec<String>,
    no_deps: bool,
    runtime: Option<String>,
) -> Result<()> {
    let mut catalog = Catalog::load(&ctx.settings.user_dir);
    let (recipe_id, display) = match &recipe {
        Some(r) => {
            let rec = load_recipe(&catalog, r)?;
            let out = (Some(rec.id.clone()), rec.name.clone());
            catalog.insert(rec);
            out
        }
        None => {
            let f = installer
                .as_ref()
                .context("give a recipe id/file, or --installer for an unlisted app")?;
            (
                None,
                f.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            )
        }
    };
    let target = match (bottle, new_bottle) {
        (Some(b), _) => Target::Existing(b),
        (None, Some(n)) => Target::New { name: n, template },
        (None, None) => {
            let mut name = display.replace(['/', ':'], "-");
            let mut n = 2;
            while ctx.store.exists(&name) {
                name = format!("{} {n}", display.replace(['/', ':'], "-"));
                n += 1;
            }
            Target::New { name, template }
        }
    };
    let req = InstallRequest {
        recipe: recipe_id,
        target,
        installer_file: installer,
        installer_args,
        skip_dependencies: no_deps,
        runtime,
    };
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
    print_sync(&report.launchers);
    for w in &report.warnings {
        eprintln!("warning: {w}");
    }
    Ok(())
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
