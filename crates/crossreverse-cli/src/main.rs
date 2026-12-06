//! `crossreverse`: command-line front end. Like CrossOver's GUI, which only
//! drives its `bin/*` tools, every future front end should go through the
//! same core calls this CLI uses.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use crossreverse_core::bottle::{SECTION_DLL, SECTION_ENV};
use crossreverse_core::launcher::PreparedLaunch;
use crossreverse_core::settings::user_dir;
use crossreverse_core::{
    template, BottleStore, GraphicsBackend, LaunchOptions, Launcher, RunMode, RuntimeRegistry, Settings,
};

#[derive(Parser)]
#[command(name = "crossreverse", version, about = "Run Windows apps in Wine bottles (CrossOver-style architecture)")]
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
}

#[derive(Subcommand)]
enum RuntimeCmd {
    /// List registered and discovered runtimes.
    List,
    /// Register a runtime directory (or an app bundle containing one).
    Add { name: String, path: PathBuf },
    /// Unregister a runtime (files are not touched).
    Remove { name: String },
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
    Set { name: String, key: String, value: String },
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
        Ok(Ctx { settings, store, runtimes })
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
            let program = it.next().unwrap_or_else(|| std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into()));
            return launch(&ctx, &l, RunMode::Unix { program, args: it.collect() });
        }
        Cmd::Quit { bottle, wait } => {
            let l = LaunchArgs { bottle, no_upgrade: true, ..Default::default() };
            let arg = if wait { "-w" } else { "-k" };
            return launch(&ctx, &l, RunMode::Wineserver { args: vec![arg.into()] });
        }
        Cmd::Env { bottle } => {
            let l = LaunchArgs { bottle, ..Default::default() };
            let p = ctx.launcher().prepare(l.bottle.as_deref(), RunMode::Unix { program: "true".into(), args: vec![] }, &l.options()?)?;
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

fn launch(ctx: &Ctx, l: &LaunchArgs, mode: RunMode) -> Result<ExitCode> {
    let launcher = ctx.launcher();
    let p = launcher.prepare(l.bottle.as_deref(), mode, &l.options()?)?;
    print_warnings(&p);
    if l.dry_run {
        println!("bottle:   {} ({})", p.bottle.name, p.bottle.path.display());
        println!("runtime:  {} ({})", p.runtime.name, p.runtime.root.display());
        println!("graphics: {}", p.backend);
        println!("upgrade:  {}", if p.needs_upgrade { "wineboot -u first" } else { "no" });
        for link in &p.plan.links {
            println!("link:     C:/{} -> {}", link.dest.display(), link.source.display());
        }
        let argv: Vec<String> = p.argv.iter().map(|a| shell_quote(&a.to_string_lossy())).collect();
        println!("command:  {}", argv.join(" "));
        return Ok(ExitCode::SUCCESS);
    }
    let status = launcher.execute(p)?;
    Ok(match status.code() {
        Some(0) => ExitCode::SUCCESS,
        Some(c) => ExitCode::from(c.clamp(1, 255) as u8),
        None => ExitCode::from(1),
    })
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:,+@%".contains(c)) {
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
                        let mark = if default.as_deref() == Some(&rt.name) { "*" } else { " " };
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
                        println!("{mark} {:<14} [{}] {}", rt.name, feats.join(", "), rt.root.display());
                    }
                    Err((name, e)) => println!("! {name:<14} {e}"),
                }
            }
        }
        RuntimeCmd::Add { name, path } => {
            let rt = ctx.runtimes.add(&name, &path)?;
            ctx.runtimes.save()?;
            println!("Registered runtime '{}' at {} ({})", rt.name, rt.root.display(), rt.version().unwrap_or_else(|| "version unknown".into()));
        }
        RuntimeCmd::Remove { name } => {
            if !ctx.runtimes.remove(&name) {
                bail!("runtime '{name}' is not registered");
            }
            ctx.runtimes.save()?;
            println!("Unregistered runtime '{name}'");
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
                let mark = if default.as_deref() == Some(&b.name) { "*" } else { " " };
                println!(
                    "{mark} {:<20} {:<9} {:<6} {:<10} {}",
                    b.name,
                    b.template().unwrap_or("?"),
                    b.arch().as_str(),
                    b.graphics_backend().ok().flatten().map(|g| g.to_string()).unwrap_or_else(|| "auto".into()),
                    b.description().unwrap_or("")
                );
            }
        }
        BottleCmd::Templates => {
            for t in template::TEMPLATES {
                println!("{:<9} {:<6} {}", t.id, t.arch.as_str(), t.description);
            }
        }
        BottleCmd::Create { name, template: tpl, runtime, description, default, dll } => {
            let tpl = template::find(tpl.as_deref().unwrap_or(ctx.settings.default_template()))?;
            eprintln!("Creating bottle '{name}' ({}); Wine is initialising the prefix...", tpl.description);
            let b = ctx.launcher().create_bottle(&name, tpl, runtime.as_deref(), description.as_deref(), dll.as_deref())?;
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
            println!("graphics:    {}", b.graphics_backend()?.map(|g| g.to_string()).unwrap_or_else(|| "auto".into()));
            println!("description: {}", b.description().unwrap_or(""));
            println!("default:     {}", ctx.store.default_name()?.as_deref() == Some(&b.name));
        }
        BottleCmd::Delete { name, yes } => {
            if !yes {
                bail!("this moves bottle '{name}' and everything installed in it to the Trash; re-run with --yes");
            }
            let trash = std::env::var_os("HOME").map(PathBuf::from).context("HOME is not set")?.join(".Trash");
            let dest = ctx.store.trash(&name, &trash)?;
            println!("Moved bottle '{name}' to {}", dest.display());
        }
        BottleCmd::Rename { old, new } => {
            ctx.store.rename(&old, &new)?;
            println!("Renamed '{old}' to '{new}'");
        }
        BottleCmd::Default { clear: true, .. } => {
            ctx.store.clear_default()?;
            println!("Cleared the default bottle");
        }
        BottleCmd::Default { name: None, .. } => match ctx.store.default_name()? {
            Some(n) => println!("{n}"),
            None => println!("(none)"),
        },
        BottleCmd::Default { name: Some(name), .. } => {
            ctx.store.set_default(&name)?;
            println!("Default bottle is now '{name}'");
        }
        BottleCmd::Set { name, key, value } => {
            let mut b = ctx.store.open(Some(&name))?;
            match key.to_ascii_lowercase().as_str() {
                "graphics" | "backend" => {
                    let backend = if value == "auto" { None } else { Some(value.parse::<GraphicsBackend>()?) };
                    b.set_graphics_backend(backend);
                }
                "sync" => {
                    // msync = Mach-semaphore sync (CrossOver's WINEMSYNC);
                    // esync kept for older runtimes.
                    let (m, e) = match value.as_str() {
                        "msync" => (Some("1"), None),
                        "esync" => (None, Some("1")),
                        "none" | "off" => (None, None),
                        _ => bail!("sync must be msync, esync or none"),
                    };
                    for (var, v) in [("WINEMSYNC", m), ("WINEESYNC", e)] {
                        match v {
                            Some(v) => b.config.set(SECTION_ENV, var, v),
                            None => {
                                b.config.remove(SECTION_ENV, var);
                            }
                        }
                    }
                }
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
        BottleCmd::EnvVar { name, assignment, unset } => {
            kv_section(ctx, &name, SECTION_ENV, assignment, unset)?;
        }
        BottleCmd::Dll { name, assignment, unset } => {
            kv_section(ctx, &name, SECTION_DLL, assignment, unset)?;
        }
    }
    Ok(())
}

fn kv_section(ctx: &Ctx, name: &str, section: &str, assignment: Option<String>, unset: Option<String>) -> Result<()> {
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
            let (k, v) = a.split_once('=').with_context(|| format!("expected KEY=VALUE, got '{a}'"))?;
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
