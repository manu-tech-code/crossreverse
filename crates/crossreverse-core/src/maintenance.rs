//! Bottle maintenance: reboot, force quit, repair, UUIDs, managed (shared)
//! bottles and installer packages.
//!
//! * Reboot: `wineboot -r` runs RunOnce entries like a Windows restart
//!   (CrossOver: `cxreboot`); shutdown is `wineboot -s`.
//! * Force quit: `wineserver -k9` (SIGKILL to every process in the bottle;
//!   CrossOver: "Force Quit Bottle").
//! * Repair: CrossOver repairs bottles damaged by anti-virus quarantine by
//!   re-running the template setup. crossreverse clears the quarantine
//!   attribute, finds Wine placeholder DLLs that disappeared from
//!   `system32`/`syswow64`, then runs `wineboot -u`, which reinstalls them,
//!   and re-applies the graphics links.
//! * UUIDs: `cxbottle --new-uuid/--set-uuid/--get-uuid`; launchers carry
//!   the id, so they are rebuilt.
//! * Managed bottles: `bottle publish` copies a bottle into a shared root
//!   (`/Users/Shared/crossreverse/Bottles`, or the admin-only
//!   `/Library/Application Support/crossreverse/Bottles` through the macOS
//!   administrator prompt, like CrossOver's `cxsu`). Everyone sees it; the
//!   first launch makes a private APFS clone, as CrossOver's private stubs.
//! * Packages: `bottle package` builds a macOS installer package (`.pkg`)
//!   that installs the bottle into the shared root; the macOS counterpart of
//!   `cxbottle --deb/--rpm`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::bottle::{Bottle, WineArch};
use crate::error::{Error, IoContext, Result};
use crate::launcher::{LaunchOptions, Launcher, RunMode};
use crate::store::BottleStore;

/// Shared root everyone can write to.
pub const SHARED_ROOT: &str = "/Users/Shared/crossreverse/Bottles";
/// System root (needs administrator rights to write).
pub const SYSTEM_ROOT: &str = "/Library/Application Support/crossreverse/Bottles";

fn run_in(l: &Launcher, bottle: &str, mode: RunMode) -> Result<i32> {
    let opts = LaunchOptions {
        no_upgrade: true,
        ..Default::default()
    };
    let p = l.prepare(Some(bottle), mode, &opts)?;
    Ok(l.execute(p)?.code().unwrap_or(-1))
}

fn checked(code: i32, what: &str) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(Error::CommandFailed {
            command: what.into(),
            status: format!("exit code {code}"),
        })
    }
}

/// Simulates a Windows restart (`wineboot -r`).
pub fn reboot(l: &Launcher, bottle: &str) -> Result<()> {
    let code = run_in(
        l,
        bottle,
        RunMode::Exe {
            program: "wineboot".into(),
            args: vec!["-r".into()],
        },
    )?;
    checked(code, "wineboot -r")
}

/// Asks programs to close and shuts the bottle down (`wineboot -s`).
pub fn shutdown(l: &Launcher, bottle: &str) -> Result<()> {
    let code = run_in(
        l,
        bottle,
        RunMode::Exe {
            program: "wineboot".into(),
            args: vec!["-s".into()],
        },
    )?;
    checked(code, "wineboot -s")
}

/// Kills every process in the bottle at once (`wineserver -k9`).
pub fn force_quit(l: &Launcher, bottle: &str) -> Result<()> {
    run_in(
        l,
        bottle,
        RunMode::Wineserver {
            args: vec!["-k9".into()],
        },
    )?;
    Ok(())
}

/// Force quit that names what it kills: lists the programs, then
/// `wineserver -k9`. Returns the programs that were running.
pub fn force_quit_named(
    l: &Launcher,
    bottle: &str,
    say: &mut dyn FnMut(&str),
) -> Result<Vec<RunningProgram>> {
    let programs = running_programs(l, bottle)?;
    if programs.is_empty() {
        say("No programs open");
    } else {
        say(&format!(
            "Force quitting {}",
            programs
                .iter()
                .map(RunningProgram::label)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    force_quit(l, bottle)?;
    Ok(programs)
}

/// A Windows program running in a bottle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningProgram {
    /// The executable's file name, e.g. `sekiro.exe`.
    pub name: String,
    /// The Windows process id (as `tasklist` shows it, not the macOS pid).
    pub pid: u32,
}

impl RunningProgram {
    /// `sekiro.exe` -> `sekiro.exe (pid 300)`.
    pub fn label(&self) -> String {
        format!("{} (pid {})", self.name, self.pid)
    }
}

/// Programs Wine starts for itself. They are not what a person means by
/// "the programs in this bottle", and `explorer`/`start` are only there to
/// run the real program.
const WINE_BACKGROUND: &[&str] = &[
    "services.exe",
    "svchost.exe",
    "winedevice.exe",
    "plugplay.exe",
    "rpcss.exe",
    "explorer.exe",
    "start.exe",
    "tasklist.exe",
    "taskkill.exe",
    "conhost.exe",
    "wineboot.exe",
    "winemenubuilder.exe",
    "mscorsvw.exe",
    "ngen.exe",
    "ctfmon.exe",
    "dwm.exe",
    "winedbg.exe",
];

/// Parses `tasklist /fo csv /nh` output (`name,pid`, quoted or not) into the
/// programs a person started, in the order Wine lists them.
pub fn parse_tasklist(out: &str) -> Vec<RunningProgram> {
    let mut v: Vec<RunningProgram> = Vec::new();
    for line in out.lines() {
        let line = line.trim().trim_end_matches('\r');
        let Some((name, rest)) = line.split_once(',') else {
            continue;
        };
        let name = name.trim().trim_matches('"').trim();
        let pid = rest
            .split(',')
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches('"');
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        if name.is_empty() || WINE_BACKGROUND.iter().any(|b| b.eq_ignore_ascii_case(name)) {
            continue;
        }
        v.push(RunningProgram {
            name: name.to_string(),
            pid,
        });
    }
    v
}

const QUERY_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Whether the bottle has a wineserver up. Asking `tasklist` of an idle
/// bottle would start Wine just to say "nothing", so check first (signal 0
/// only tests for the server).
pub fn is_running(l: &Launcher, bottle: &str) -> Result<bool> {
    let (code, _) = l.capture(
        bottle,
        RunMode::Wineserver {
            args: vec!["-k0".into()],
        },
        QUERY_LIMIT,
    )?;
    Ok(code == Some(0))
}

/// The programs running in the bottle right now (empty when it is idle).
pub fn running_programs(l: &Launcher, bottle: &str) -> Result<Vec<RunningProgram>> {
    if !is_running(l, bottle)? {
        return Ok(Vec::new());
    }
    let (_, out) = l.capture(
        bottle,
        RunMode::Exe {
            program: "tasklist".into(),
            args: vec!["/fo".into(), "csv".into(), "/nh".into()],
        },
        QUERY_LIMIT,
    )?;
    Ok(parse_tasklist(&out))
}

/// What [`quit_programs`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuitReport {
    /// Programs that closed when asked.
    pub closed: Vec<String>,
    /// Programs that ignored the request and were ended.
    pub forced: Vec<String>,
    /// Programs that were still there at the end.
    pub stuck: Vec<String>,
}

impl QuitReport {
    pub fn is_empty(&self) -> bool {
        self.closed.is_empty() && self.forced.is_empty() && self.stuck.is_empty()
    }

    /// One line naming every program, for a status message.
    pub fn summary(&self) -> String {
        if self.is_empty() {
            return "nothing was running".into();
        }
        let mut parts = Vec::new();
        if !self.closed.is_empty() {
            parts.push(format!("closed {}", self.closed.join(", ")));
        }
        if !self.forced.is_empty() {
            parts.push(format!("ended {}", self.forced.join(", ")));
        }
        if !self.stuck.is_empty() {
            parts.push(format!("could not stop {}", self.stuck.join(", ")));
        }
        parts.join("; ")
    }
}

fn taskkill(l: &Launcher, bottle: &str, pid: u32, force: bool) -> bool {
    let mut args = Vec::new();
    if force {
        args.push("/f".to_string());
    }
    args.push("/pid".into());
    args.push(pid.to_string());
    matches!(
        l.capture(
            bottle,
            RunMode::Exe {
                program: "taskkill".into(),
                args,
            },
            QUERY_LIMIT,
        ),
        Ok((Some(0), _))
    )
}

/// Waits until none of `pids` is running any more, for at most `limit`.
/// Returns the programs that are still there.
fn wait_gone(
    l: &Launcher,
    bottle: &str,
    pids: &[u32],
    limit: std::time::Duration,
) -> Vec<RunningProgram> {
    let began = std::time::Instant::now();
    loop {
        let left: Vec<RunningProgram> = running_programs(l, bottle)
            .unwrap_or_default()
            .into_iter()
            .filter(|p| pids.contains(&p.pid))
            .collect();
        if left.is_empty() || began.elapsed() >= limit {
            return left;
        }
        std::thread::sleep(std::time::Duration::from_millis(700));
    }
}

/// Quits every program in the bottle; see [`quit_selected`].
pub fn quit_programs(
    l: &Launcher,
    bottle: &str,
    grace: std::time::Duration,
    say: &mut dyn FnMut(&str),
) -> Result<QuitReport> {
    let programs = running_programs(l, bottle)?;
    if programs.is_empty() && is_running(l, bottle)? {
        say("No programs open; stopping Wine's background services");
        wineserver_stop(l, bottle);
    }
    quit_selected(l, bottle, &programs, grace, say)
}

/// Quits the given programs one by one, by name. Each is asked to close the
/// way the window's close button would; one that has not gone after `grace`
/// is ended. `say` is told what is happening, so the person sees which
/// program is being quit. When no program is left in the bottle, its
/// wineserver is shut down too, which stops Wine's own background services.
pub fn quit_selected(
    l: &Launcher,
    bottle: &str,
    programs: &[RunningProgram],
    grace: std::time::Duration,
    say: &mut dyn FnMut(&str),
) -> Result<QuitReport> {
    let mut report = QuitReport::default();
    if programs.is_empty() {
        return Ok(report);
    }
    for p in programs {
        say(&format!("Asking {} to close…", p.label()));
        taskkill(l, bottle, p.pid, false);
    }
    let pids: Vec<u32> = programs.iter().map(|p| p.pid).collect();
    let left = wait_gone(l, bottle, &pids, grace);
    for p in programs {
        if !left.iter().any(|x| x.pid == p.pid) {
            say(&format!("✓ {} closed", p.name));
            report.closed.push(p.name.clone());
        }
    }
    for p in &left {
        say(&format!("{} did not close; ending it…", p.label()));
        taskkill(l, bottle, p.pid, true);
    }
    if !left.is_empty() {
        let pids: Vec<u32> = left.iter().map(|p| p.pid).collect();
        let still = wait_gone(l, bottle, &pids, std::time::Duration::from_secs(5));
        for p in &left {
            if still.iter().any(|x| x.pid == p.pid) {
                say(&format!("✗ {} is still running", p.name));
                report.stuck.push(p.name.clone());
            } else {
                say(&format!("✓ {} ended", p.name));
                report.forced.push(p.name.clone());
            }
        }
    }
    // Only stop Wine itself when nothing else is open in the bottle.
    if running_programs(l, bottle)
        .map(|v| v.is_empty())
        .unwrap_or(false)
    {
        wineserver_stop(l, bottle);
    }
    Ok(report)
}

/// Stops the bottle's wineserver (`wineserver -k`), which ends whatever is
/// left and flushes the registry.
fn wineserver_stop(l: &Launcher, bottle: &str) {
    let _ = l.capture(
        bottle,
        RunMode::Wineserver {
            args: vec!["-k".into()],
        },
        QUERY_LIMIT,
    );
}

/// A random RFC 4122 version-4 UUID.
pub fn new_uuid() -> String {
    let mut b = [0u8; 16];
    if fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b))
        .is_err()
    {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
            ^ (std::process::id() as u128) << 64;
        b = n.to_le_bytes();
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// Accepts UUIDs and the older crossreverse ids (letters, digits, '-').
pub fn validate_uuid(id: &str) -> Result<()> {
    if id.len() < 8 || id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(Error::Unsupported(format!(
            "'{id}' is not a valid bottle id (8-64 letters, digits or '-')"
        )));
    }
    Ok(())
}

/// Gives the bottle a new id (random when `id` is `None`), removing its
/// launchers first because they are tied to the old id. Returns the new id
/// and whether launchers existed (the caller re-syncs them).
pub fn set_uuid(store: &BottleStore, name: &str, id: Option<&str>) -> Result<(String, bool)> {
    let id = match id {
        Some(i) => {
            validate_uuid(i)?;
            i.to_string()
        }
        None => new_uuid(),
    };
    let mut b = store.open(Some(name))?;
    let _lock = crate::lock::BottleLock::acquire(&b.path)?;
    b.reload()?;
    let had = !crate::desktop::remove_all_launchers(&b)?.is_empty();
    b.set_bottle_value("BottleID", &id);
    b.save()?;
    Ok((id, had))
}

#[derive(Debug, Clone, Default)]
pub struct RepairReport {
    /// Placeholder DLLs missing before the repair.
    pub missing_before: Vec<String>,
    /// Still missing afterwards.
    pub missing_after: Vec<String>,
    pub registry_missing: Vec<String>,
    pub actions: Vec<String>,
}

/// (runtime PE dir, bottle dir) pairs to compare.
fn placeholder_dirs(rt_root: &Path, bottle: &Bottle) -> Vec<(PathBuf, PathBuf)> {
    let lib = rt_root.join("lib/wine");
    let sys = bottle.drive_c().join("windows");
    match bottle.arch() {
        WineArch::Win64 => vec![
            (lib.join("x86_64-windows"), sys.join("system32")),
            (lib.join("i386-windows"), sys.join("syswow64")),
        ],
        WineArch::Win32 => vec![(lib.join("i386-windows"), sys.join("system32"))],
    }
}

/// Lower-cased names of the files Windows setup places somewhere other than
/// directly in `system32` or `syswow64`: their subfolders (WMI, PowerShell),
/// .NET tools, WordPad, ADO and so on.
fn files_outside_system_dirs(drive_c: &Path) -> std::collections::HashSet<String> {
    let mut names = std::collections::HashSet::new();
    let windows = drive_c.join("windows");
    let system = ["system32", "syswow64"].map(|d| windows.join(d));
    // Side-by-side copies share names with system files, so they don't count.
    let skip = windows.join("winsxs");
    let mut dirs = vec![windows.clone()];
    for programs in ["Program Files", "Program Files (x86)"] {
        for folder in [
            "Common Files",
            "Windows NT",
            "Windows Media Player",
            "Internet Explorer",
        ] {
            dirs.push(drive_c.join(programs).join(folder));
        }
    }
    while let Some(dir) = dirs.pop() {
        for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => {
                    if e.path() != skip {
                        dirs.push(e.path());
                    }
                }
                Ok(_) if !system.contains(&dir) => {
                    names.insert(e.file_name().to_string_lossy().to_ascii_lowercase());
                }
                _ => {}
            }
        }
    }
    names
}

/// Lower-cased names the runtime's `wine.inf` says setup must not create
/// (`11,,name,-`), in `system32` or, with `wow64`, in `syswow64`.
fn excluded_by_setup(rt_root: &Path, wow64: bool) -> std::collections::HashSet<String> {
    let inf = fs::read(rt_root.join("share/wine/wine.inf")).unwrap_or_default();
    let mut section = String::new();
    let mut names = std::collections::HashSet::new();
    for line in String::from_utf8_lossy(&inf).lines() {
        let line = line.trim();
        if line.starts_with('[') {
            section = line.to_ascii_lowercase();
        } else if section == "[fakedlls]" || (wow64 && section == "[fakedllswow64]") {
            if let Some(name) = line.strip_prefix("11,,").and_then(|l| l.strip_suffix(",-")) {
                names.insert(name.to_ascii_lowercase());
            }
        }
    }
    names
}

/// DLL placeholders the runtime provides that are missing in the bottle.
pub fn missing_placeholders(rt_root: &Path, bottle: &Bottle) -> Vec<String> {
    let mut out = Vec::new();
    let elsewhere = files_outside_system_dirs(&bottle.drive_c());
    for (src, dest) in placeholder_dirs(rt_root, bottle) {
        if !dest.is_dir() {
            continue;
        }
        let Ok(rd) = fs::read_dir(&src) else { continue };
        let excluded = excluded_by_setup(rt_root, dest.ends_with("syswow64"));
        let present: std::collections::HashSet<String> = fs::read_dir(&dest)
            .map(|r| {
                r.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        let mut names: Vec<String> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| {
                let l = n.to_ascii_lowercase();
                (l.ends_with(".dll") || l.ends_with(".exe"))
                    && !present.contains(&l)
                    && !elsewhere.contains(&l)
                    && !excluded.contains(&l)
            })
            .collect();
        names.sort();
        let folder = dest
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        out.extend(names.into_iter().map(|n| format!("{folder}/{n}")));
    }
    out
}

/// Repairs a bottle in place (see the module docs).
pub fn repair(l: &Launcher, name: &str) -> Result<RepairReport> {
    let b = l.store.open(Some(name))?;
    let rt = l
        .runtimes
        .resolve(b.runtime_name(), l.settings.default_runtime())?;
    let mut rep = RepairReport {
        missing_before: missing_placeholders(&rt.root, &b),
        ..Default::default()
    };
    crate::security::remove_quarantine(&b.path)?;
    rep.actions
        .push("removed Gatekeeper quarantine from the bottle".into());
    for hive in ["system.reg", "user.reg", "userdef.reg"] {
        if !b.path.join(hive).is_file() {
            rep.registry_missing.push(hive.into());
        }
    }
    // Force `wineboot -u` on the next (immediate) launch.
    {
        let _lock = crate::lock::BottleLock::acquire(&b.path)?;
        let mut b = l.store.open(Some(name))?;
        b.config
            .remove(crate::bottle::SECTION_BOTTLE, "RuntimeStamp");
        b.save()?;
    }
    let p = l.prepare(
        Some(name),
        RunMode::Wineserver {
            args: vec!["-w".into()],
        },
        &LaunchOptions::default(),
    )?;
    l.execute(p)?;
    rep.actions
        .push("reinstalled Wine's system files (wineboot -u)".into());
    rep.actions.push("re-applied graphics add-on links".into());
    let b = l.store.open(Some(name))?;
    rep.missing_after = missing_placeholders(&rt.root, &b);
    Ok(rep)
}

/// Bottle roots where published (managed) bottles live, if they exist.
pub fn managed_roots() -> Vec<PathBuf> {
    [SHARED_ROOT, SYSTEM_ROOT]
        .iter()
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .collect()
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).at(parent)?;
    }
    let cloned = Command::new("/bin/cp")
        .arg("-cR")
        .arg(from)
        .arg(to)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if cloned {
        return Ok(());
    }
    let _ = fs::remove_dir_all(to);
    let out = Command::new("/bin/cp")
        .arg("-R")
        .arg(from)
        .arg(to)
        .output()
        .at("/bin/cp")?;
    if out.status.success() {
        Ok(())
    } else {
        let _ = fs::remove_dir_all(to);
        Err(Error::CommandFailed {
            command: "cp -R".into(),
            status: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        })
    }
}

fn mark_managed(dir: &Path, name: &str, on: bool, source: Option<&Path>) -> Result<()> {
    let mut b = Bottle::open(name, dir)?;
    b.set_flag("Managed", on.then_some(true));
    match source {
        Some(s) => b.set_bottle_value("ManagedSource", &s.to_string_lossy()),
        None => {
            b.config
                .remove(crate::bottle::SECTION_BOTTLE, "ManagedSource");
        }
    }
    b.save()
}

/// Runs a shell command with administrator rights through the standard
/// macOS authentication dialog (CrossOver uses `cxsu`/sudoers instead).
pub fn run_as_admin(shell_command: &str) -> Result<()> {
    let script = format!(
        "do shell script \"{}\" with administrator privileges",
        shell_command.replace('\\', "\\\\").replace('"', "\\\"")
    );
    let out = Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .output()
        .at("/usr/bin/osascript")?;
    if out.status.success() {
        Ok(())
    } else {
        Err(Error::CommandFailed {
            command: "administrator command".into(),
            status: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        })
    }
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Publishes a copy of `name` into `root` as a managed bottle. With
/// `admin`, the copy into a root the user cannot write goes through the
/// administrator prompt. Returns the published path.
pub fn publish(store: &BottleStore, name: &str, root: &Path, admin: bool) -> Result<PathBuf> {
    let b = store.open(Some(name))?;
    let dest = root.join(&b.name);
    if dest.exists() {
        return Err(Error::BottleExists(format!(
            "{} (in {})",
            b.name,
            root.display()
        )));
    }
    // Stage a marked copy next to the original, then move it into place.
    let staging = b
        .path
        .parent()
        .expect("bottle has a parent")
        .join(format!(".publish-{}", b.name));
    let _ = fs::remove_dir_all(&staging);
    copy_tree(&b.path, &staging)?;
    let _ = fs::remove_file(staging.join(crate::lock::LOCK_FILE));
    let _ = fs::remove_file(staging.join("desktopdata/launchers.json"));
    mark_managed(&staging, &b.name, true, None)?;
    let result = if admin {
        run_as_admin(&format!(
            "mkdir -p {r} && cp -R {s} {d} && chmod -R a+rX {d}",
            r = sh_quote(&root.to_string_lossy()),
            s = sh_quote(&staging.to_string_lossy()),
            d = sh_quote(&dest.to_string_lossy()),
        ))
    } else {
        fs::create_dir_all(root)
            .at(root)
            .and_then(|_| copy_tree(&staging, &dest))
    };
    let _ = fs::remove_dir_all(&staging);
    result.map(|_| dest)
}

/// Makes the user's private copy of a managed bottle (an APFS clone in the
/// primary root that shadows the shared one). Returns the private bottle.
pub fn adopt_managed(store: &BottleStore, name: &str) -> Result<Bottle> {
    let b = store.open(Some(name))?;
    if !b.is_managed() {
        return Ok(b);
    }
    let dest = store.primary_root().join(&b.name);
    if dest.exists() {
        return Bottle::open(&b.name, &dest);
    }
    copy_tree(&b.path, &dest)?;
    let _ = fs::remove_file(dest.join(crate::lock::LOCK_FILE));
    mark_managed(&dest, &b.name, false, Some(&b.path))?;
    Bottle::open(&b.name, &dest)
}

/// Builds `out` (.pkg) that installs the bottle into the shared root.
pub fn package(store: &BottleStore, name: &str, out: &Path, version: &str) -> Result<()> {
    let b = store.open(Some(name))?;
    let work = std::env::temp_dir().join(format!("crossreverse-pkg-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    let payload = work.join("root").join(&b.name);
    let result = (|| {
        copy_tree(&b.path, &payload)?;
        let _ = fs::remove_file(payload.join(crate::lock::LOCK_FILE));
        let _ = fs::remove_file(payload.join("desktopdata/launchers.json"));
        mark_managed(&payload, &b.name, true, None)?;
        let ident: String = b
            .name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let st = Command::new("/usr/bin/pkgbuild")
            .arg("--root")
            .arg(work.join("root"))
            .args(["--install-location", SHARED_ROOT])
            .args(["--identifier", &format!("org.crossreverse.bottle.{ident}")])
            .args(["--version", version])
            .arg(out)
            .output()
            .at("/usr/bin/pkgbuild")?;
        if st.status.success() {
            Ok(())
        } else {
            Err(Error::CommandFailed {
                command: "pkgbuild".into(),
                status: String::from_utf8_lossy(&st.stderr).trim().to_string(),
            })
        }
    })();
    let _ = fs::remove_dir_all(&work);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasklist_lists_only_the_programs_a_person_started() {
        let out = "services.exe,56\nmscorsvw.exe,68\nexplorer.exe,76\nwinedevice.exe,124\nsekiro.exe,300\nstart.exe,560\nNotepad++.exe,620\ntasklist.exe,568\n";
        let v = parse_tasklist(out);
        assert_eq!(
            v,
            vec![
                RunningProgram {
                    name: "sekiro.exe".into(),
                    pid: 300
                },
                RunningProgram {
                    name: "Notepad++.exe".into(),
                    pid: 620
                },
            ]
        );
        assert_eq!(v[0].label(), "sekiro.exe (pid 300)");
    }

    #[test]
    fn tasklist_accepts_quoted_csv_and_noise() {
        let out =
            "\"Game.exe\",\"412\",\"Console\",\"1\"\r\n\r\nnot a row\n\"SVCHOST.EXE\",\"8\"\n";
        assert_eq!(
            parse_tasklist(out),
            vec![RunningProgram {
                name: "Game.exe".into(),
                pid: 412
            }]
        );
        assert!(parse_tasklist("").is_empty());
    }

    #[test]
    fn quit_report_names_every_program() {
        assert_eq!(QuitReport::default().summary(), "nothing was running");
        let r = QuitReport {
            closed: vec!["a.exe".into()],
            forced: vec!["b.exe".into(), "c.exe".into()],
            stuck: vec!["d.exe".into()],
        };
        assert_eq!(
            r.summary(),
            "closed a.exe; ended b.exe, c.exe; could not stop d.exe"
        );
    }
    use crate::bottle::BOTTLE_MARKER;

    #[test]
    fn uuids() {
        let a = new_uuid();
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "4");
        assert_ne!(a, new_uuid());
        assert!(validate_uuid(&a).is_ok());
        assert!(validate_uuid("short").is_err());
        assert!(validate_uuid("has space here").is_err());
    }

    #[test]
    fn set_uuid_publish_and_adopt() {
        let t = tempfile::tempdir().unwrap();
        let store = BottleStore::new(vec![t.path().join("mine")]);
        let p = store.create_dir("b").unwrap();
        fs::write(p.join(BOTTLE_MARKER), "").unwrap();
        let (id, had) = set_uuid(&store, "b", Some("1234-abcd-5678")).unwrap();
        assert_eq!(id, "1234-abcd-5678");
        assert!(!had);
        assert_eq!(
            store.open(Some("b")).unwrap().bottle_id(),
            Some("1234-abcd-5678")
        );
        assert!(set_uuid(&store, "b", Some("bad id")).is_err());

        let shared = t.path().join("shared");
        let dest = publish(&store, "b", &shared, false).unwrap();
        assert!(Bottle::open("b", &dest).unwrap().is_managed());
        assert!(publish(&store, "b", &shared, false).is_err());

        // Another user sees only the shared root; adopting makes a clone.
        let other = BottleStore::new(vec![t.path().join("theirs"), shared.clone()]);
        assert!(other.open(Some("b")).unwrap().is_managed());
        let mine = adopt_managed(&other, "b").unwrap();
        assert!(!mine.is_managed());
        assert!(mine.path.starts_with(t.path().join("theirs")));
        assert_eq!(
            mine.config
                .get("Bottle", "ManagedSource")
                .map(PathBuf::from),
            Some(dest)
        );
        assert!(!other.open(Some("b")).unwrap().is_managed());
    }

    #[test]
    fn finds_missing_placeholders() {
        let t = tempfile::tempdir().unwrap();
        let rt = t.path().join("rt");
        fs::create_dir_all(rt.join("lib/wine/x86_64-windows")).unwrap();
        fs::create_dir_all(rt.join("lib/wine/i386-windows")).unwrap();
        for f in [
            "kernel32.dll",
            "ntdll.dll",
            "notepad.exe",
            "readme.txt",
            "wordpad.exe",
            "wmic.exe",
        ] {
            fs::write(rt.join("lib/wine/x86_64-windows").join(f), "").unwrap();
        }
        fs::write(rt.join("lib/wine/i386-windows/kernel32.dll"), "").unwrap();
        // Setup never creates these: ngen.exe anywhere, services.exe in
        // syswow64 only (so the 64-bit one still counts).
        for f in [
            "x86_64-windows/ngen.exe",
            "x86_64-windows/services.exe",
            "i386-windows/services.exe",
        ] {
            fs::write(rt.join("lib/wine").join(f), "").unwrap();
        }
        fs::create_dir_all(rt.join("share/wine")).unwrap();
        fs::write(
            rt.join("share/wine/wine.inf"),
            "[FakeDlls]\r\n11,,ngen.exe,-\r\n[FakeDllsWow64]\r\n11,,services.exe,-\r\n",
        )
        .unwrap();
        let bp = t.path().join("b");
        fs::create_dir_all(bp.join("drive_c/windows/system32")).unwrap();
        fs::create_dir_all(bp.join("drive_c/windows/syswow64")).unwrap();
        fs::write(bp.join("drive_c/windows/system32/KERNEL32.DLL"), "").unwrap();
        fs::write(bp.join(BOTTLE_MARKER), "").unwrap();
        // Installed outside system32 by Windows setup: not missing.
        let accessories = bp.join("drive_c/Program Files/Windows NT/Accessories");
        fs::create_dir_all(&accessories).unwrap();
        fs::write(accessories.join("wordpad.exe"), "").unwrap();
        fs::create_dir_all(bp.join("drive_c/windows/system32/wbem")).unwrap();
        fs::write(bp.join("drive_c/windows/system32/wbem/wmic.exe"), "").unwrap();
        let b = Bottle::open("b", &bp).unwrap();
        assert_eq!(
            missing_placeholders(&rt, &b),
            [
                "system32/notepad.exe",
                "system32/ntdll.dll",
                "system32/services.exe",
                "syswow64/kernel32.dll"
            ]
        );
    }
}
