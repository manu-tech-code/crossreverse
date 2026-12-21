//! Explains why a program failed to run.
//!
//! Wine reports problems on its `err:` channel and through the exit status,
//! but neither reaches the user when a program is started from a launcher
//! or the app. This module reads what a launch left behind (its captured
//! output and how the process ended) and turns it into plain statements:
//! what went wrong, and what to try. It knows nothing about particular
//! programs; it recognises the *kinds* of failure Wine and macOS produce.

use std::fmt::Write as _;
use std::path::Path;

/// How the launched process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// Still running when we stopped watching.
    Running,
    /// Exited with this code.
    Code(i32),
    /// Killed by this signal.
    Signal(i32),
}

impl Ended {
    pub fn from_status(s: std::process::ExitStatus) -> Ended {
        use std::os::unix::process::ExitStatusExt;
        match (s.code(), s.signal()) {
            (Some(c), _) => Ended::Code(c),
            (None, Some(sig)) => Ended::Signal(sig),
            _ => Ended::Code(-1),
        }
    }

    pub fn is_failure(self) -> bool {
        matches!(self, Ended::Code(c) if c != 0) || matches!(self, Ended::Signal(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// What went wrong, one sentence.
    pub title: String,
    /// What to try, one or two sentences.
    pub hint: String,
    /// The log line that showed it, when there is one.
    pub evidence: Option<String>,
    /// The run cannot have worked because of this (as opposed to a clue).
    pub fatal: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diagnosis {
    pub findings: Vec<Finding>,
    /// The last lines of the program's output that look like errors.
    pub excerpt: Vec<String>,
}

impl Diagnosis {
    pub fn has_fatal(&self) -> bool {
        self.findings.iter().any(|f| f.fatal)
    }

    /// One line for a status bar.
    pub fn headline(&self) -> Option<String> {
        self.findings.first().map(|f| f.title.clone())
    }

    /// Multi-line explanation for a terminal or dialog.
    pub fn explain(&self) -> String {
        let mut s = String::new();
        for f in &self.findings {
            let _ = writeln!(s, "• {}", f.title);
            if !f.hint.is_empty() {
                let _ = writeln!(s, "  {}", f.hint);
            }
        }
        s.trim_end().to_string()
    }
}

/// Tells the user, in a macOS alert, that a program did not run. For
/// launches nobody is watching (a launcher app runs the CLI with its output
/// discarded). Blocks until the alert is dismissed; "Show Log" opens the log.
/// Best effort: returns quietly when there is no desktop to show it on.
pub fn show_failure_alert(app: &str, message: &str, log: Option<&Path>) {
    use std::process::Command;
    let script = [
        "on run argv",
        "set r to display alert (item 1 of argv) message (item 2 of argv) as critical buttons {\"OK\", \"Show Log\"} default button \"OK\"",
        "return button returned of r",
        "end run",
    ];
    let mut c = Command::new("/usr/bin/osascript");
    for l in script {
        c.arg("-e").arg(l);
    }
    c.arg(format!("{app} did not start"));
    // Keep the alert readable: the explanation without the log path line.
    let body: String = message
        .lines()
        .filter(|l| !l.starts_with("Log: ") && !l.starts_with("The program did not run"))
        .collect::<Vec<_>>()
        .join("\n");
    c.arg(body);
    if let Ok(out) = c.output() {
        if String::from_utf8_lossy(&out.stdout).trim() == "Show Log" {
            if let Some(l) = log {
                let _ = Command::new("/usr/bin/open").arg(l).status();
            }
        }
    }
}

/// Reads up to `max` bytes from the end of a captured log, if it exists.
pub fn read_output(log: &Path, max: u64) -> String {
    crate::logs::tail(log, max).unwrap_or_default()
}

/// The log of a launch that has just ended, once it has stopped growing:
/// the launcher process can exit a moment before the program writes its
/// last lines. Waits at most a few seconds.
pub fn read_settled(log: &Path, max: u64) -> String {
    let began = std::time::Instant::now();
    let (mut last, mut stable) = (None, 0);
    loop {
        let len = std::fs::metadata(log).map(|m| m.len()).unwrap_or(0);
        if last == Some(len) {
            stable += 1;
        } else {
            last = Some(len);
            stable = 0;
        }
        // About a second without a new line, or give up after eight.
        if stable >= 4 || began.elapsed() > std::time::Duration::from_secs(8) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    read_output(log, max)
}

const MAX_FINDINGS: usize = 4;
const MAX_EXCERPT: usize = 8;

/// Looks at the process's output and exit to explain a failed (or
/// suspicious) run.
pub fn analyze(output: &str, ended: Ended) -> Diagnosis {
    let mut d = Diagnosis::default();
    let mut seen: Vec<String> = Vec::new();
    let mut push = |d: &mut Diagnosis, key: String, f: Finding| {
        if d.findings.len() < MAX_FINDINGS && !seen.contains(&key) {
            seen.push(key);
            d.findings.push(f);
        }
    };

    if let Some(f) = steam(output) {
        push(&mut d, "steam".into(), f);
    }
    // The crash handler of a 32-bit process is the one under syswow64.
    let all = output.to_ascii_lowercase();
    let crash_is_32_bit = all.contains("syswow64") && all.contains("winedbg");

    for line in output.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        let lower = l.to_ascii_lowercase();
        if let Some((key, mut f)) = classify_line(l, &lower) {
            if key == "crash" && crash_is_32_bit {
                f.title = f.title.replacen("The program", "A 32-bit program", 1);
                f.hint = "Some Wine builds, Game Porting Toolkit's in particular, handle 32-bit programs poorly. Pick a newer runtime such as devel in the bottle's Settings, or run just this program with `crossreverse run -b <bottle> --runtime devel <program>`. Games that need D3DMetal should keep the Game Porting Toolkit runtime.".into();
            }
            push(&mut d, key, f);
        }
        if is_error_line(&lower) {
            d.excerpt.push(l.chars().take(240).collect());
            if d.excerpt.len() > MAX_EXCERPT {
                d.excerpt.remove(0);
            }
        }
    }

    if let Some(f) = explain_exit(ended, !d.findings.is_empty()) {
        let key = f.title.clone();
        push(&mut d, key, f);
    }

    // The explanatory finding for the exit code is more general than a
    // specific cause from the log, so list specific causes first.
    d.findings.sort_by_key(|f| !f.fatal);
    d
}

/// The program tried to hand over to Steam and quit.
fn steam(output: &str) -> Option<Finding> {
    let line = output.lines().find(|l| {
        l.contains("steam://")
            && (l.contains("CreateProcess") || l.contains("ShellExecute") || l.contains("cmdline"))
    })?;
    let id: String = line
        .split("steam://run/")
        .nth(1)
        .map(|r| r.chars().take_while(|c| c.is_ascii_digit()).collect())
        .unwrap_or_default();
    let what = if id.is_empty() {
        "Steam".to_string()
    } else {
        format!("Steam (steam://run/{id})")
    };
    Some(finding(
        format!("The game tried to relaunch through {what} and quit"),
        "A game started outside Steam does this when it finds no Steam. Install Steam in this bottle, sign in with an account that owns the game and start it from there. If this copy is meant to run without Steam, its Steam files may be missing: extract it again, or check where you downloaded it.",
        line,
        true,
    ))
}

fn is_error_line(lower: &str) -> bool {
    lower.contains(":err:")
        || lower.starts_with("err:")
        || lower.starts_with("wine:")
        || lower.contains("unhandled exception")
        || lower.contains("page fault")
        || lower.contains("bad cpu type")
}

fn finding(title: impl Into<String>, hint: impl Into<String>, line: &str, fatal: bool) -> Finding {
    Finding {
        title: title.into(),
        hint: hint.into(),
        evidence: Some(line.chars().take(240).collect()),
        fatal,
    }
}

/// Recognises one kind of failure in one line of output.
fn classify_line(line: &str, lower: &str) -> Option<(String, Finding)> {
    // A DLL the program (or one of its DLLs) imports cannot be found.
    if lower.contains("library ") && lower.contains(" not found") {
        let dll = between(line, "Library ", " ")
            .or_else(|| between(line, "library ", " "))
            .unwrap_or("a required DLL");
        let name = dll.to_string();
        let hint = dll_advice(&name);
        return Some((
            format!("dll:{}", name.to_ascii_lowercase()),
            finding(format!("Missing Windows library: {name}"), hint, line, true),
        ));
    }
    if lower.contains("failed to load") && lower.contains(".dll")
        || lower.contains("initialization of") && lower.contains("failed")
    {
        return Some((
            "dllinit".into(),
            finding(
                "A library the program depends on could not be loaded or started",
                "Often a missing runtime (Visual C++, .NET, DirectX) or a 32/64-bit mix-up. Check the log for the library name, install the matching recipe, or try a bottle of the other bit-ness.",
                line,
                true,
            ),
        ));
    }
    if lower.contains("bad exe format")
        || lower.contains("not a valid win32")
        || lower.contains("could not load") && lower.contains("as win16")
    {
        return Some((
            "badexe".into(),
            finding(
                "The file is not a Windows program this bottle can run",
                "It may be a 64-bit program in a 32-bit bottle, a damaged download, or not a Windows executable at all. Check the architecture of the bottle and re-download the file.",
                line,
                true,
            ),
        ));
    }
    if lower.contains("wine: cannot find")
        || lower.contains("wine: failed to open")
        || lower.contains("wine: could not load")
    {
        return Some((
            "notfound".into(),
            finding(
                "Wine could not find the program to run",
                "The path may be wrong, the file may have moved, or it lives on a drive that is not mapped in this bottle.",
                line,
                true,
            ),
        ));
    }
    if lower.contains("bad cpu type in executable")
        || lower.contains("arch -x86_64") && lower.contains("not")
    {
        return Some((
            "rosetta".into(),
            finding(
                "Rosetta 2 is not installed, so Intel Wine cannot start",
                "Install it with: softwareupdate --install-rosetta --agree-to-license",
                line,
                true,
            ),
        ));
    }
    if lower.contains("no driver could be loaded") || lower.contains("could not load driver") {
        return Some((
            "nodriver".into(),
            finding(
                "Wine could not open a window on the Mac display",
                "The graphics driver did not load. Check the runtime is complete (Runtimes view) and that you are logged in to a desktop session.",
                line,
                true,
            ),
        ));
    }
    // "wine: Call from … to unimplemented function x.dll.Name, aborting"
    if lower.starts_with("wine:") || lower.contains(" wine:") {
        if let Some(i) = lower.find("unimplemented function ") {
            let function: String = line[i + "unimplemented function ".len()..]
                .chars()
                .take_while(|c| !c.is_whitespace() && *c != ',')
                .collect();
            return Some((
                format!("unimplemented:{}", function.to_ascii_lowercase()),
                finding(
                    format!("This Wine runtime lacks a function the program needs ({function})"),
                    "Run it with a newer Wine: pick one such as devel in the bottle's Settings, or use `crossreverse run -b <bottle> --runtime devel <program>`. A game that needs D3DMetal may need a newer Game Porting Toolkit instead.",
                    line,
                    true,
                ),
            ));
        }
    }
    if lower.contains("unhandled exception")
        || lower.contains("unhandled page fault")
        || lower.contains("err:seh")
    {
        let code = lower
            .find("code 0x")
            .or_else(|| lower.find("exception code "))
            .map(|i| &line[i..])
            .map(|s| s.chars().take(32).collect::<String>());
        return Some((
            "crash".into(),
            finding(
                match code {
                    Some(c) => format!("The program crashed ({})", c.trim()),
                    None => "The program crashed".to_string(),
                },
                "Try another graphics back end (bottle Graphics setting), a different Windows version for the bottle, or another Wine runtime. Run it with a debug log from the bottle's Run menu for details.",
                line,
                true,
            ),
        ));
    }
    if lower.contains("vulkan")
        && (lower.contains("failed") || lower.contains("not found") || lower.contains("cannot"))
        || lower.contains("libmoltenvk") && lower.contains("fail")
    {
        return Some((
            "vulkan".into(),
            finding(
                "The Vulkan graphics layer failed to start",
                "Switch this bottle's graphics back end to wined3d (OpenGL), or install a runtime that includes MoltenVK.",
                line,
                false,
            ),
        ));
    }
    if lower.contains("d3d11createdevice") && lower.contains("fail")
        || lower.contains("no adapters")
        || lower.contains("dxgi") && lower.contains("fail")
    {
        return Some((
            "d3d".into(),
            finding(
                "Direct3D could not create a device",
                "The selected graphics back end cannot run this program. Try a different back end for the bottle (wined3d is the most compatible).",
                line,
                false,
            ),
        ));
    }
    if lower.contains("is not owned by you")
        || lower.contains("could not be opened") && lower.contains("configuration in")
    {
        return Some((
            "prefix".into(),
            finding(
                "The bottle's folder is not usable",
                "It may belong to another user or be read-only. Check the bottle's folder permissions, or create a new bottle.",
                line,
                true,
            ),
        ));
    }
    if lower.contains("wineserver")
        && (lower.contains("failed to start")
            || lower.contains("could not exec")
            || lower.contains("socket"))
        && lower.contains("fail")
    {
        return Some((
            "wineserver".into(),
            finding(
                "Wine's background server did not start",
                "Another stuck Wine process or a bad bottle can cause this. Quit Wine for the bottle (wineserver -k) and run again.",
                line,
                true,
            ),
        ));
    }
    if lower.contains("out of memory") || lower.contains("not enough memory") {
        return Some((
            "memory".into(),
            finding(
                "The program ran out of memory",
                "Close other apps, or use a 64-bit bottle for 64-bit programs.",
                line,
                false,
            ),
        ));
    }
    None
}

/// What a bare exit status means when the output explains nothing (or to
/// add context to what it does explain).
fn explain_exit(ended: Ended, have_cause: bool) -> Option<Finding> {
    let generic = |title: String, hint: &str| Finding {
        title,
        hint: hint.into(),
        evidence: None,
        fatal: true,
    };
    match ended {
        Ended::Running => None,
        Ended::Code(0) => None,
        Ended::Code(127) => Some(generic(
            "The command to start the program was not found".into(),
            "The Wine runtime's files may be missing or moved. Check the Runtimes view.",
        )),
        Ended::Code(126) => Some(generic(
            "The program could not be started (permission denied)".into(),
            "macOS may have blocked the runtime or the program. Remove the quarantine flag with: xattr -dr com.apple.quarantine <folder>",
        )),
        Ended::Code(c) if have_cause => {
            let _ = c;
            None
        }
        Ended::Code(c) => Some(generic(
            format!("The program stopped with an error (exit code {c}) and did not say why"),
            "Run it again with a debug log from the bottle's Run menu, or check the bottle's log folder, to see what Wine reported.",
        )),
        Ended::Signal(sig) => Some(generic(signal_title(sig), signal_hint(sig))),
    }
}

fn signal_title(sig: i32) -> String {
    match sig {
        4 => "The process was stopped by an illegal CPU instruction".into(),
        5 => "The process was stopped by a debugger trap".into(),
        6 => "The process aborted".into(),
        9 => "The process was killed by the system".into(),
        10 | 11 => "The process crashed (invalid memory access)".into(),
        _ => format!("The process was ended by signal {sig}"),
    }
}

fn signal_hint(sig: i32) -> &'static str {
    match sig {
        4 => "The CPU feature the program needs may be unsupported under Rosetta. Try another runtime or graphics back end.",
        9 => "macOS ended it, usually for running out of memory or a code-signing problem. Close other apps, or check the runtime is signed and not quarantined.",
        10 | 11 => "Try another runtime or graphics back end, or run with a debug log to see where it failed.",
        _ => "Run it again with a debug log from the bottle's Run menu to see what Wine reported.",
    }
}

fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = s.find(start)? + start.len();
    let rest = &s[i..];
    let j = rest.find(end).unwrap_or(rest.len());
    let out = rest[..j].trim().trim_matches('"');
    (!out.is_empty()).then_some(out)
}

/// What to do about a missing DLL, matched by family. Names a recipe only
/// when that recipe really contains the DLL.
fn dll_advice(dll: &str) -> String {
    let d = dll.to_ascii_lowercase();
    let d = d.trim_end_matches(".dll");
    let has = |p: &[&str]| p.iter().any(|x| d.starts_with(x));
    let install = |r: &str| {
        format!(
            "Install the '{r}' recipe into this bottle (Install tab, or `crossreverse install {r} --bottle NAME`), then run the program again."
        )
    };
    // Components CrossReverse has no recipe for.
    let by_hand = |what: &str| {
        format!(
            "This is part of {what}, which CrossReverse cannot install yet. Run that installer in this bottle: games often ship it in a _CommonRedist or redist folder."
        )
    };
    if has(&["steam_api"]) {
        "The game's Steam library is missing. Extract the game again, or install Steam in this bottle.".into()
    } else if has(&[
        "msvcp140",
        "vcruntime140",
        "concrt140",
        "vcomp140",
        "mfc140",
        "ucrtbase",
        "api-ms-win-crt",
    ]) {
        "Install Visual C++ 2015-2022 into this bottle: the 'vcrun2022' recipe for a 64-bit program, 'vcrun2022-x86' for a 32-bit one.".into()
    } else if has(&["msvcr120", "msvcp120", "mfc120", "vcomp120"]) {
        by_hand("Visual C++ 2013")
    } else if has(&["msvcr110", "msvcp110", "mfc110", "vcomp110"]) {
        by_hand("Visual C++ 2012")
    } else if has(&["msvcr100", "msvcp100", "mfc100"]) {
        format!(
            "{} It covers 32-bit programs only; for a 64-bit one, run the game's own Visual C++ 2010 installer.",
            install("vcrun2010")
        )
    } else if has(&["msvcr90", "msvcp90", "mfc90"]) {
        format!(
            "{} It covers 32-bit programs only; for a 64-bit one, run the game's own Visual C++ 2008 installer.",
            install("vcrun2008")
        )
    } else if has(&["msvcr80", "msvcp80", "mfc80"]) {
        by_hand("Visual C++ 2005")
    } else if has(&["openal32"]) {
        by_hand("OpenAL")
    } else if has(&["physx"]) {
        by_hand("NVIDIA PhysX")
    } else if has(&[
        "d3dx",
        "d3dcompiler",
        "xinput",
        "xaudio",
        "x3daudio",
        "xapofx",
    ]) {
        install("directx9")
    } else if has(&["mscoree", "mscorlib", "clr", "system."]) {
        install("dotnet48")
    } else if has(&["xnagameplatform", "microsoft.xna"]) {
        install("xna40")
    } else {
        "The program needs a Windows component this bottle does not have. Install the program's own prerequisites into this bottle, or copy the DLL next to the program.".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_dll_names_the_recipe() {
        let out = "0024:err:module:import_dll Library MSVCP140.dll (which is needed by L\"C:\\\\app.exe\") not found\n";
        let d = analyze(out, Ended::Code(1));
        assert!(d.has_fatal());
        assert!(d.findings[0].title.contains("MSVCP140.dll"), "{d:?}");
        assert!(d.findings[0].hint.contains("vcrun2022"));
        assert_eq!(d.excerpt.len(), 1);
    }

    #[test]
    fn silent_failure_still_says_something() {
        let d = analyze("", Ended::Code(3));
        assert_eq!(d.findings.len(), 1);
        assert!(d.findings[0].title.contains("exit code 3"));
        assert!(analyze("", Ended::Code(0)).findings.is_empty());
        assert!(analyze("", Ended::Running).findings.is_empty());
    }

    #[test]
    fn steam_handover_is_recognised() {
        let log = r#"48701.493:0020:0024:trace:process:CreateProcessInternalW app (null) cmdline L"\"steam://run/1597080//\"""#;
        let d = analyze(log, Ended::Code(0));
        assert!(d.has_fatal());
        assert!(d.findings[0].title.contains("steam://run/1597080"), "{d:?}");
        assert!(d.findings[0].hint.contains("Install Steam"));
    }

    #[test]
    fn crash_in_a_32_bit_process_points_at_the_runtime() {
        let log = "0110:0114:err:seh:x\n\
                   0110:0114:trace:process:NtCreateUserProcess L\"\\??\\C:\\windows\\syswow64\\winedbg.exe\" image";
        let d = analyze(log, Ended::Code(1));
        assert!(d.findings[0].title.starts_with("A 32-bit program"), "{d:?}");
        assert!(d.findings[0].hint.contains("devel"));
    }

    #[test]
    fn unimplemented_function_points_at_the_runtime() {
        let out = "wine: Call from 000000007B01547E to unimplemented function mfplat.dll.MFInitAMMediaTypeFromMFMediaType, aborting\n\
                   wine: Unimplemented function mfplat.dll.MFInitAMMediaTypeFromMFMediaType called at address 000000007B01547E (thread 01e8), starting debugger...\n";
        let d = analyze(out, Ended::Code(1));
        assert_eq!(d.findings.len(), 1, "{d:?}");
        assert!(d.findings[0]
            .title
            .contains("mfplat.dll.MFInitAMMediaTypeFromMFMediaType"));
        assert!(d.findings[0].hint.contains("newer Wine"));
    }

    #[test]
    fn dll_advice_only_names_recipes_that_have_the_dll() {
        assert!(!dll_advice("MSVCR120.dll").contains("vcrun"));
        assert!(dll_advice("MSVCR120.dll").contains("Visual C++ 2013"));
        assert!(dll_advice("vcruntime140.dll").contains("vcrun2022-x86"));
        assert!(dll_advice("OpenAL32.dll").contains("OpenAL"));
        assert!(dll_advice("d3dx9_43.dll").contains("directx9"));
    }

    #[test]
    fn crashes_and_signals() {
        let d = analyze(
            "0024:err:seh:NtRaiseException Unhandled exception code c0000005\n",
            Ended::Code(1),
        );
        assert!(d.findings[0].title.contains("crashed"), "{d:?}");
        let k = analyze("", Ended::Signal(9));
        assert!(k.findings[0].title.contains("killed"));
    }

    #[test]
    fn rosetta_and_display_driver() {
        let d = analyze(
            "arch: posix_spawnp: wine: Bad CPU type in executable\n",
            Ended::Code(1),
        );
        assert!(d.findings[0].title.contains("Rosetta"));
        let g = analyze(
            "Application tried to create a window, but no driver could be loaded.\n",
            Ended::Code(1),
        );
        assert!(g.findings[0].title.contains("display"));
    }

    #[test]
    fn findings_are_deduplicated_and_bounded() {
        let line = "err:module:import_dll Library A.dll not found\n";
        let d = analyze(&line.repeat(50), Ended::Code(1));
        assert_eq!(d.findings.len(), 1);
        assert!(d.excerpt.len() <= MAX_EXCERPT);
    }

    #[test]
    fn non_fatal_noise_is_not_a_failure() {
        let d = analyze("0024:fixme:d3d:something unimplemented\n", Ended::Code(0));
        assert!(d.findings.is_empty());
    }
}
