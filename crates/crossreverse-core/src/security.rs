//! Antivirus scanning of Windows files (CrossOver: `cxavscan` with the
//! `AntiVirusScan`/`AntiVirusCommand` settings) and Gatekeeper quarantine
//! handling.
//!
//! ```text
//! [Security]
//! "AntiVirusScan" = "on"
//! "AntiVirusCommand" = "/opt/homebrew/bin/clamscan --no-summary %f"
//! ```
//! `%f` is replaced by the quoted file path (appended when absent). Exit
//! status 0 means clean; anything else stops the install. With scanning on
//! but no command set, a `clamscan` found in the usual places is used.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{Error, IoContext, Result};
use crate::settings::Settings;

pub const SECTION: &str = "Security";

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn find_clamscan() -> Option<PathBuf> {
    ["/opt/homebrew/bin/clamscan", "/usr/local/bin/clamscan"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
}

/// The scan command template, if scanning is enabled.
pub fn antivirus_command(settings: &Settings) -> Option<String> {
    let enabled = settings.file.get_bool(SECTION, "AntiVirusScan");
    let cmd = settings
        .file
        .get(SECTION, "AntiVirusCommand")
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    match (enabled, cmd) {
        (Some(false), _) => None,
        (_, Some(c)) => Some(c),
        (Some(true), None) => find_clamscan().map(|p| format!("{} --no-summary %f", p.display())),
        (None, None) => None,
    }
}

/// Builds the shell command for `file`.
pub fn render_command(template: &str, file: &Path) -> String {
    let q = sh_quote(&file.to_string_lossy());
    if template.contains("%f") {
        template.replace("%f", &q)
    } else {
        format!("{template} {q}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanResult {
    /// Scanning is off.
    Skipped,
    Clean,
}

/// Scans `file`; an infected file (non-zero exit) is an error.
pub fn scan(settings: &Settings, file: &Path) -> Result<ScanResult> {
    let Some(t) = antivirus_command(settings) else {
        return Ok(ScanResult::Skipped);
    };
    let cmd = render_command(&t, file);
    let out = Command::new("/bin/sh")
        .args(["-c", &cmd])
        .output()
        .at("/bin/sh")?;
    if out.status.success() {
        Ok(ScanResult::Clean)
    } else {
        let mut msg = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !err.is_empty() {
            msg = format!("{msg} {err}").trim().to_string();
        }
        Err(Error::Unsupported(format!(
            "antivirus scan of {} failed ({}): {msg}",
            file.display(),
            out.status
        )))
    }
}

/// Removes `com.apple.quarantine` from `path` (recursively for folders).
pub fn remove_quarantine(path: &Path) -> Result<()> {
    let mut c = Command::new("/usr/bin/xattr");
    if path.is_dir() {
        c.arg("-r");
    }
    let out = c
        .args(["-d", "com.apple.quarantine"])
        .arg(path)
        .output()
        .at("/usr/bin/xattr")?;
    // xattr fails when the attribute is absent; that is fine.
    let _ = out;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_with_the_configured_command() {
        let t = tempfile::tempdir().unwrap();
        let mut s = Settings::load(t.path()).unwrap();
        let f = t.path().join("it's setup.exe");
        std::fs::write(&f, "x").unwrap();
        assert_eq!(scan(&s, &f).unwrap(), ScanResult::Skipped);
        s.file.set(SECTION, "AntiVirusCommand", "test -f %f");
        assert_eq!(scan(&s, &f).unwrap(), ScanResult::Clean);
        s.file.set(SECTION, "AntiVirusCommand", "echo FOUND; false");
        let e = scan(&s, &f).unwrap_err().to_string();
        assert!(e.contains("FOUND"), "{e}");
        s.file.set(SECTION, "AntiVirusScan", "off");
        assert_eq!(scan(&s, &f).unwrap(), ScanResult::Skipped);
        assert_eq!(render_command("scan", Path::new("/a b")), "scan '/a b'");
    }
}
