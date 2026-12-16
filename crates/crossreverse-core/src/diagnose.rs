//! Plain-language reasons a program quit straight after starting, read from
//! the Wine log of that launch, each with what to do about it.

/// `WINEDEBUG` for the always-on launch log: Wine's errors and process
/// starts only, which is cheap and enough to explain the common failures.
pub const WATCH_CHANNELS: &str = "-all,err+all,+pid,+process";

/// How long a launch is watched for an early exit.
pub const WATCH_SECONDS: u64 = 15;

/// The log of a launch that has just ended, once it has stopped growing:
/// the launcher process can exit a moment before the program writes its
/// last lines. Waits at most a few seconds.
pub fn read_settled(path: &std::path::Path) -> String {
    let began = std::time::Instant::now();
    let (mut last, mut stable) = (None, 0);
    loop {
        let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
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
    crate::logs::tail(path, 8 * 1024 * 1024).unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnosis {
    /// A few words, for one-line status text.
    pub short: String,
    /// What went wrong.
    pub cause: String,
    /// What is needed for the program to start.
    pub fix: String,
}

impl Diagnosis {
    fn new(short: impl Into<String>, cause: impl Into<String>, fix: impl Into<String>) -> Self {
        Diagnosis {
            short: short.into(),
            cause: cause.into(),
            fix: fix.into(),
        }
    }

    /// "Why: …" and "Fix: …" wrapped to short lines.
    pub fn lines(&self) -> Vec<String> {
        let mut out = wrap("Why: ", &self.cause, 92);
        out.extend(wrap("Fix: ", &self.fix, 92));
        out
    }
}

/// Wraps `text` after `prefix`, indenting continuation lines under it.
fn wrap(prefix: &str, text: &str, width: usize) -> Vec<String> {
    let indent = " ".repeat(prefix.chars().count());
    let mut out: Vec<String> = Vec::new();
    let mut line = String::from(prefix);
    let mut empty = true;
    for word in text.split_whitespace() {
        if !empty && line.chars().count() + 1 + word.chars().count() > width {
            out.push(std::mem::replace(&mut line, indent.clone()));
            empty = true;
        }
        if !empty {
            line.push(' ');
        }
        line.push_str(word);
        empty = false;
    }
    if !empty {
        out.push(line);
    }
    out
}

/// The part of a log line after Wine's `pid:tid:` prefix, shortened.
fn message(line: &str) -> String {
    let mut rest = line.trim();
    // `00ac:00b0:err:module:…` → `err:module:…`
    for _ in 0..2 {
        match rest.split_once(':') {
            Some((head, tail))
                if !head.is_empty()
                    && head.len() <= 8
                    && head.chars().all(|c| c.is_ascii_hexdigit()) =>
            {
                rest = tail;
            }
            _ => break,
        }
    }
    let mut s: String = rest.chars().take(120).collect();
    if rest.chars().count() > 120 {
        s.push('…');
    }
    s
}

/// What the log says about why the program could not run, most specific
/// first. Empty when nothing recognisable is in it.
pub fn diagnose(log: &str) -> Vec<Diagnosis> {
    let mut out = Vec::new();

    if let Some(d) = steam(log) {
        out.push(d);
    }
    out.extend(missing_dlls(log));
    if let Some(line) = log
        .lines()
        .find(|l| l.contains("wine: cannot find") || l.contains("wine: could not load"))
    {
        out.push(Diagnosis::new(
            "the program file wasn't found",
            format!("Windows can't find the program to run ({}).", message(line)),
            "It was probably moved or deleted. Remove it from Programs and add it again with Add Program….",
        ));
    }
    if let Some(line) = log.lines().find(|l| {
        l.contains("wine: Unhandled") || l.contains("Unhandled exception") || l.contains("err:seh:")
    }) {
        // The crash handler of a 32-bit process is the one under syswow64.
        let low = log.to_ascii_lowercase();
        if low.contains("syswow64") && low.contains("winedbg") {
            out.push(Diagnosis::new(
                "a 32-bit program crashed",
                format!(
                    "A 32-bit program crashed ({}). Some Wine builds, Game Porting Toolkit's in particular, handle 32-bit programs poorly.",
                    message(line)
                ),
                "Run it with a newer Wine instead: in this bottle's Settings → Runtime choose one such as devel, or run just this program with `crossreverse run -b <bottle> --runtime devel <program>`. Games that need D3DMetal should keep the Game Porting Toolkit runtime.",
            ));
        } else {
            out.push(Diagnosis::new(
                "it crashed",
                format!("The program crashed ({}).", message(line)),
                "Try another graphics layer in this bottle: Settings → Graphics (DXMT for DirectX 10/11, DXVK for DirectX 9, then wined3d). If the log names a missing file, install the matching item from Install Software.",
            ));
        }
    }
    if let Some(line) = log.lines().find(|l| {
        let low = l.to_ascii_lowercase();
        low.contains("err:")
            && !low.contains("import_dll")
            && !low.contains("not found")
            && (low.contains("d3d")
                || low.contains("dxgi")
                || low.contains("vulkan")
                || low.contains("moltenvk")
                || low.contains("opengl"))
    }) {
        out.push(Diagnosis::new(
            "the graphics layer failed",
            format!("The graphics layer could not start ({}).", message(line)),
            "Set another graphics layer in this bottle's Settings → Graphics and try again.",
        ));
    }
    out
}

/// The game tried to hand over to Steam.
fn steam(log: &str) -> Option<Diagnosis> {
    let line = log.lines().find(|l| {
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
    Some(Diagnosis::new(
        "it tried to relaunch through Steam",
        format!("The game asked Windows to open {what} and quit straight away. A game started outside Steam does this when its Steam check finds no Steam, and none is installed in this bottle."),
        "Install Steam in this bottle from Install Software, sign in with an account that owns the game and start it from there. If this copy is meant to run without Steam, its Steam files may be missing or not applied: extract it again, or check where you downloaded it.",
    ))
}

/// `err:module:import_dll Library X.dll (which is needed by …) not found`.
fn missing_dlls(log: &str) -> Vec<Diagnosis> {
    let mut names: Vec<String> = Vec::new();
    for line in log.lines() {
        let Some(rest) = line.split("Library ").nth(1) else {
            continue;
        };
        if !line.contains("not found") {
            continue;
        }
        let name: String = rest
            .split([' ', '(', '"'])
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if name.to_ascii_lowercase().ends_with(".dll")
            && !names.iter().any(|n| n.eq_ignore_ascii_case(&name))
        {
            names.push(name);
        }
    }
    names.truncate(3);
    names
        .into_iter()
        .map(|dll| {
            let l = dll.to_ascii_lowercase();
            let fix = if ["msvcp", "vcruntime", "concrt", "vcomp", "mfc"].iter().any(|p| l.starts_with(p)) {
                "Install \"Visual C++ 2015 to 2022\" into this bottle from Install Software.".to_string()
            } else if ["d3dx", "d3dcompiler_4", "xinput1_3", "xaudio2_", "x3daudio"].iter().any(|p| l.starts_with(p)) {
                "Install \"DirectX 9\" into this bottle from Install Software.".to_string()
            } else if l.starts_with("mscoree") || l.starts_with("clr") || l.starts_with("mscorlib") {
                "Install \".NET Framework 4.8\" into this bottle from Install Software.".to_string()
            } else if l.starts_with("steam_api") {
                "The game's Steam library is missing. Extract the game again, or install Steam in this bottle.".to_string()
            } else {
                format!("Find which installer provides {dll}. Look in the game's folder for _CommonRedist or redist, then install the matching item from Install Software.")
            };
            Diagnosis::new(
                format!("{dll} is missing"),
                format!("Windows could not find {dll}, which the program needs to start."),
                fix,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_handover_is_recognised() {
        let log = r#"48701.493:0020:0024:trace:process:CreateProcessInternalW app (null) cmdline L"\"steam://run/1597080//\"""#;
        let d = diagnose(log);
        assert_eq!(d[0].short, "it tried to relaunch through Steam");
        assert!(d[0].cause.contains("steam://run/1597080"));
        assert!(d[0].fix.contains("Install Steam"));
    }

    #[test]
    fn missing_dll_names_the_installer() {
        let log = "00ac:00b0:err:module:import_dll Library MSVCP140.dll (which is needed by L\"C:\\\\game.exe\") not found\n\
                   00ac:00b0:err:module:import_dll Library MSVCP140.dll (which is needed by L\"C:\\\\game.exe\") not found\n\
                   00ac:00b0:err:module:import_dll Library d3dx9_43.dll (which is needed by L\"C:\\\\game.exe\") not found";
        let d = diagnose(log);
        assert_eq!(d.len(), 2);
        assert!(d[0].fix.contains("Visual C++"));
        assert!(d[1].fix.contains("DirectX 9"));
    }

    #[test]
    fn missing_program_file() {
        let d = diagnose("wine: cannot find L\"Z:\\\\Users\\\\me\\\\Games\\\\g.exe\"");
        assert_eq!(d[0].short, "the program file wasn't found");
    }

    #[test]
    fn crash_in_a_32_bit_process_points_at_the_runtime() {
        let log = "0110:0114:err:seh:x\n\
                   wine: Unhandled page fault on read access to 00000000 at address 00000000 (thread 0114), starting debugger...\n\
                   0110:0114:trace:process:NtCreateUserProcess L\"\\??\\C:\\windows\\syswow64\\winedbg.exe\" image";
        let d = diagnose(log);
        assert_eq!(d[0].short, "a 32-bit program crashed");
        assert!(d[0].fix.contains("devel"));
        let plain = diagnose(
            "wine: Unhandled page fault on read access to 00000000 at address 1234 (thread 1)",
        );
        assert_eq!(plain[0].short, "it crashed");
    }

    #[test]
    fn quiet_log_has_no_findings() {
        assert!(
            diagnose("0020:0024:trace:process:CreateProcessInternalW app \"C:\\\\a.exe\"")
                .is_empty()
        );
    }

    #[test]
    fn lines_wrap() {
        let d = Diagnosis::new("s", "word ".repeat(60), "fix");
        assert!(d.lines().iter().all(|l| l.chars().count() <= 92));
        assert_eq!(d.lines().last().unwrap(), "Fix: fix");
    }
}
