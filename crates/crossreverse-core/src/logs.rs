//! Debug logs: per-bottle log files, channel presets and a log filter
//! (CrossOver: `--debugmsg`, `CX_DEBUGMSG`, `cxlogfilter` and the log
//! viewer).
//!
//! Logs live in `<bottle>/desktopdata/logs/<time>-<label>.log`; the newest
//! [`KEEP_LOGS`] are kept.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::bottle::Bottle;
use crate::error::{IoContext, Result};

pub const KEEP_LOGS: usize = 20;

/// `WINEDEBUG` presets, like CrossOver's debug-channel menu.
pub const PRESETS: &[(&str, &str, &str)] = &[
    (
        "default",
        "General: crashes, DLL loading, processes",
        crate::launcher::LOG_DEBUG_CHANNELS,
    ),
    (
        "graphics",
        "Direct3D, DXGI, Vulkan and OpenGL",
        "+timestamp,+pid,+seh,+loaddll,+d3d,+d3d9,+d3d11,+dxgi,+vulkan,+wgl,+opengl",
    ),
    (
        "dll",
        "Which DLLs load and from where",
        "+timestamp,+pid,+loaddll,+module",
    ),
    (
        "input",
        "Keyboard, mouse and controllers",
        "+timestamp,+pid,+dinput,+xinput,+hid,+cursor,+keyboard",
    ),
    (
        "sound",
        "Audio output",
        "+timestamp,+pid,+mmdevapi,+dsound,+xaudio2,+winmm,+coreaudio",
    ),
    (
        "network",
        "Sockets, HTTP and TLS",
        "+timestamp,+pid,+winsock,+wininet,+winhttp,+secur32",
    ),
    ("registry", "Registry access", "+timestamp,+pid,+reg"),
    ("files", "File access", "+timestamp,+pid,+file"),
    (
        "relay",
        "Every API call (huge, slow)",
        "+timestamp,+pid,+relay,+seh",
    ),
];

/// The `WINEDEBUG` value for a preset name, or the input itself when it
/// already looks like a channel list.
pub fn channels(preset: &str) -> Option<String> {
    PRESETS
        .iter()
        .find(|(n, _, _)| n.eq_ignore_ascii_case(preset))
        .map(|(_, _, c)| c.to_string())
        .or_else(|| preset.contains(['+', '-']).then(|| preset.to_string()))
}

pub fn logs_dir(bottle: &Bottle) -> PathBuf {
    bottle.desktopdata().join("logs")
}

/// A new log path for a launch labelled `label` (e.g. the program name).
pub fn new_log_path(bottle: &Bottle, label: &str) -> Result<PathBuf> {
    let dir = logs_dir(bottle);
    fs::create_dir_all(&dir).at(&dir)?;
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let clean: String = label
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(label)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    prune(bottle, KEEP_LOGS.saturating_sub(1));
    // Two launches of one program in the same second must not share a log,
    // or the second would be diagnosed from the first one's errors.
    let mut path = dir.join(format!("{t}-{clean}.log"));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{t}-{clean}-{n}.log"));
        n += 1;
    }
    Ok(path)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFile {
    pub path: PathBuf,
    pub size: u64,
    pub modified: u64,
}

/// Logs, newest first.
pub fn list(bottle: &Bottle) -> Vec<LogFile> {
    let mut out: Vec<LogFile> = fs::read_dir(logs_dir(bottle))
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
                .filter_map(|e| {
                    let m = e.metadata().ok()?;
                    Some(LogFile {
                        path: e.path(),
                        size: m.len(),
                        modified: m
                            .modified()
                            .ok()?
                            .duration_since(UNIX_EPOCH)
                            .ok()?
                            .as_secs(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then(b.path.cmp(&a.path)));
    out
}

/// Deletes all but the newest `keep` logs.
pub fn prune(bottle: &Bottle, keep: usize) -> usize {
    let mut n = 0;
    for l in list(bottle).into_iter().skip(keep) {
        if fs::remove_file(&l.path).is_ok() {
            n += 1;
        }
    }
    n
}

#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// Only these debug channels (e.g. "d3d", "loaddll").
    pub channels: Vec<String>,
    /// Drop these channels.
    pub exclude: Vec<String>,
    /// Only err: lines (and non-Wine output such as crash dumps).
    pub errors_only: bool,
    /// Drop fixme: lines.
    pub no_fixme: bool,
    /// Case-insensitive substring.
    pub grep: Option<String>,
    /// Collapse runs of identical messages.
    pub collapse: bool,
}

/// `(class, channel)` of a Wine debug line such as
/// `123.456:0020:0024:fixme:d3d:wined3d_... msg`.
pub fn classify(line: &str) -> Option<(&str, &str)> {
    for class in ["trace", "fixme", "err", "warn"] {
        let pat = format!(":{class}:");
        if let Some(i) = line.find(&pat) {
            let rest = &line[i + pat.len()..];
            let channel = rest.split(':').next().unwrap_or("");
            if !channel.is_empty() && !channel.contains(' ') {
                return Some((&line[i + 1..i + 1 + class.len()], channel));
            }
        }
    }
    None
}

/// The message part of a debug line without timestamp/pid/tid, used to
/// spot repeats.
fn message_key(line: &str) -> &str {
    match classify(line) {
        Some((class, _)) => line
            .find(&format!("{class}:"))
            .map(|i| &line[i..])
            .unwrap_or(line),
        None => line,
    }
}

/// Applies `f` to log text (CrossOver's `cxlogfilter`).
pub fn filter(text: &str, f: &Filter) -> String {
    let grep = f.grep.as_ref().map(|g| g.to_lowercase());
    let mut out = String::new();
    let mut last: Option<String> = None;
    let mut repeats = 0usize;
    let flush = |out: &mut String, repeats: &mut usize| {
        if *repeats > 0 {
            out.push_str(&format!(
                "    ... repeated {} more time{}\n",
                repeats,
                if *repeats == 1 { "" } else { "s" }
            ));
            *repeats = 0;
        }
    };
    for line in text.lines() {
        let cls = classify(line);
        let keep = match cls {
            Some((class, chan)) => {
                (f.channels.is_empty() || f.channels.iter().any(|c| c.eq_ignore_ascii_case(chan)))
                    && !f.exclude.iter().any(|c| c.eq_ignore_ascii_case(chan))
                    && (!f.errors_only || class == "err")
                    && !(f.no_fixme && class == "fixme")
            }
            None => f.channels.is_empty(),
        } && grep
            .as_ref()
            .is_none_or(|g| line.to_lowercase().contains(g));
        if !keep {
            continue;
        }
        if f.collapse {
            let key = message_key(line).to_string();
            if last.as_deref() == Some(key.as_str()) {
                repeats += 1;
                continue;
            }
            flush(&mut out, &mut repeats);
            last = Some(key);
        }
        out.push_str(line);
        out.push('\n');
    }
    flush(&mut out, &mut repeats);
    out
}

/// Message counts per channel, most frequent first.
pub fn channel_summary(text: &str) -> Vec<(String, usize)> {
    let mut map = std::collections::HashMap::<String, usize>::new();
    for line in text.lines() {
        if let Some((class, chan)) = classify(line) {
            *map.entry(format!("{class}:{chan}")).or_default() += 1;
        }
    }
    let mut v: Vec<_> = map.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

/// The last `max` bytes of a file (logs can be huge).
pub fn tail(path: &Path, max: u64) -> Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = fs::File::open(path).at(path)?;
    let len = f.metadata().at(path)?.len();
    if len > max {
        f.seek(SeekFrom::Start(len - max)).at(path)?;
    }
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).at(path)?;
    let s = String::from_utf8_lossy(&buf).into_owned();
    Ok(if len > max {
        s.split_once('\n').map(|(_, r)| r.to_string()).unwrap_or(s)
    } else {
        s
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "\
0100.001:0020:0024:fixme:d3d:wined3d_check foo
0100.002:0020:0024:fixme:d3d:wined3d_check foo
0100.003:0020:0024:fixme:d3d:wined3d_check foo
0100.004:0020:0028:err:module:import_dll Library MSVCP140.dll not found
0024:trace:loaddll:build_module Loaded L\"C:\\\\x.dll\"
wine: Unhandled page fault
";

    #[test]
    fn classifies_and_filters() {
        assert_eq!(
            classify(LOG.lines().next().unwrap()),
            Some(("fixme", "d3d"))
        );
        assert_eq!(classify("plain output: hello"), None);
        let errs = filter(
            LOG,
            &Filter {
                errors_only: true,
                ..Default::default()
            },
        );
        assert_eq!(errs.lines().count(), 2, "{errs}");
        assert!(errs.contains("MSVCP140"));
        let d3d = filter(
            LOG,
            &Filter {
                channels: vec!["d3d".into()],
                collapse: true,
                ..Default::default()
            },
        );
        assert_eq!(d3d.lines().count(), 2, "{d3d}");
        assert!(d3d.contains("repeated 2 more times"));
        let g = filter(
            LOG,
            &Filter {
                grep: Some("page FAULT".into()),
                ..Default::default()
            },
        );
        assert_eq!(g.trim(), "wine: Unhandled page fault");
        let nf = filter(
            LOG,
            &Filter {
                no_fixme: true,
                exclude: vec!["loaddll".into()],
                ..Default::default()
            },
        );
        assert_eq!(nf.lines().count(), 2);
        let sum = channel_summary(LOG);
        assert_eq!(sum[0], ("fixme:d3d".into(), 3));
        assert!(channels("graphics").unwrap().contains("+d3d"));
        assert_eq!(channels("+seh").as_deref(), Some("+seh"));
        assert!(channels("bogus").is_none());
    }

    #[test]
    fn log_files_rotate() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("system.reg"), "").unwrap();
        let b = Bottle::open("b", t.path()).unwrap();
        let dir = logs_dir(&b);
        fs::create_dir_all(&dir).unwrap();
        for i in 0..25 {
            fs::write(dir.join(format!("{i:03}-x.log")), "x").unwrap();
        }
        let p = new_log_path(&b, "C:\\Games\\My Game.exe").unwrap();
        assert!(p.to_string_lossy().ends_with("-My_Game.exe.log"));
        assert_eq!(list(&b).len(), KEEP_LOGS - 1);
        fs::write(&p, "a\nb\nc\nlast line\n").unwrap();
        assert_eq!(tail(&p, 12).unwrap(), "last line\n");
    }
}
