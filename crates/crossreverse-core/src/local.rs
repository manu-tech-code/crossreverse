//! Reusing installers that are already on this Mac.
//!
//! A recipe pins the SHA-256 of its installer. Before downloading one, the
//! app looks for a copy it already has: files with the right name anywhere on
//! the Mac (found with Spotlight, which needs no setup) and in any folders
//! listed in `CROSSREVERSE_INSTALLER_DIRS`. A copy is used only when its
//! SHA-256 matches, so a stale, damaged or tampered file is never trusted.
//! Nothing here is required: a Mac with no such file simply downloads.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::install::sha256_file;

/// Larger files are not hashed; no installer a recipe pins is this big.
const MAX_SIZE: u64 = 2 << 30;
/// Most files hashed for one lookup (many hits for one name are unusual).
const MAX_HASHED: usize = 40;
const SPOTLIGHT_TIMEOUT: Duration = Duration::from_secs(8);
const SCAN_DEPTH: usize = 4;

/// Where to look for installers that are already on this Mac.
#[derive(Debug, Clone, Default)]
pub struct LocalSearch {
    /// Ask Spotlight for files with the installer's name.
    pub spotlight: bool,
    /// Folders to search (to a few levels deep) as well.
    pub dirs: Vec<PathBuf>,
}

impl LocalSearch {
    /// Spotlight plus the folders in `CROSSREVERSE_INSTALLER_DIRS` (a
    /// `:`-separated list). `CROSSREVERSE_NO_LOCAL_SEARCH=1` turns it off.
    pub fn from_env() -> Self {
        if std::env::var_os("CROSSREVERSE_NO_LOCAL_SEARCH").is_some_and(|v| v != "0") {
            return Self::none();
        }
        let dirs = std::env::var("CROSSREVERSE_INSTALLER_DIRS")
            .unwrap_or_default()
            .split(':')
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .collect();
        LocalSearch {
            spotlight: true,
            dirs,
        }
    }

    /// Never looks anywhere (always downloads).
    pub fn none() -> Self {
        Self::default()
    }

    /// A file named one of `names` whose SHA-256 is `sha256`, if one exists.
    pub fn find(&self, sha256: &str, names: &[&str]) -> Option<PathBuf> {
        find_matching(sha256, self.candidates(names))
    }

    fn candidates(&self, names: &[&str]) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        for dir in &self.dirs {
            scan(dir, names, SCAN_DEPTH, &mut out);
        }
        if self.spotlight {
            for name in names {
                out.extend(spotlight(name));
            }
        }
        let mut seen = std::collections::HashSet::new();
        out.retain(|p| seen.insert(p.clone()));
        out
    }
}

/// The first of `candidates` that is a file with SHA-256 `sha256`.
pub fn find_matching(
    sha256: &str,
    candidates: impl IntoIterator<Item = PathBuf>,
) -> Option<PathBuf> {
    candidates
        .into_iter()
        .filter(|p| {
            fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() <= MAX_SIZE)
        })
        .take(MAX_HASHED)
        .find(|p| sha256_file(p).is_ok_and(|got| got.eq_ignore_ascii_case(sha256)))
}

fn name_matches(path: &Path, names: &[&str]) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| names.iter().any(|w| n.eq_ignore_ascii_case(w)))
}

fn scan(dir: &Path, names: &[&str], depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.filter_map(|e| e.ok()) {
        let p = e.path();
        // `file_type` does not follow symlinks, so loops cannot happen.
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            if depth > 0 {
                scan(&p, names, depth - 1, out);
            }
        } else if t.is_file() && name_matches(&p, names) {
            out.push(p);
        }
    }
}

/// Files whose name is exactly `name` (any case), from Spotlight's index.
fn spotlight(name: &str) -> Vec<PathBuf> {
    if name.is_empty() || name.contains(['\'', '\\', '"']) {
        return Vec::new();
    }
    let Ok(mut child) = Command::new("/usr/bin/mdfind")
        .arg(format!("kMDItemFSName == '{name}'c"))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Vec::new();
    };
    let began = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if began.elapsed() < SPOTLIGHT_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(25))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Vec::new();
            }
        }
    }
    let mut text = String::new();
    if let Some(mut out) = child.stdout.take() {
        use std::io::Read;
        let _ = out.read_to_string(&mut text);
    }
    text.lines()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, body: &str) -> PathBuf {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, body).unwrap();
        p
    }

    #[test]
    fn only_a_file_with_the_right_checksum_is_used() {
        let t = tempfile::tempdir().unwrap();
        let wrong = write(t.path(), "a/setup.exe", "not the installer");
        let right = write(t.path(), "b/Setup.EXE", "the installer");
        let sha = sha256_file(&right).unwrap();
        let search = LocalSearch {
            spotlight: false,
            dirs: vec![t.path().to_path_buf()],
        };
        // The name match ignores case, and the wrong file is passed over.
        assert_eq!(search.find(&sha, &["setup.exe"]), Some(right));
        assert_eq!(search.find(&sha, &["other.exe"]), None);
        assert!(find_matching(&sha, [wrong]).is_none());
        assert_eq!(LocalSearch::none().find(&sha, &["setup.exe"]), None);
    }

    #[test]
    fn nested_folders_are_searched_to_a_limit() {
        let t = tempfile::tempdir().unwrap();
        let near = write(t.path(), "Game/_CommonRedist/vcredist_x86.exe", "x");
        let far = write(t.path(), "1/2/3/4/5/6/vcredist_x86.exe", "x");
        let mut out = Vec::new();
        scan(t.path(), &["vcredist_x86.exe"], SCAN_DEPTH, &mut out);
        assert!(out.contains(&near) && !out.contains(&far), "{out:?}");
    }

    #[test]
    fn spotlight_names_that_could_break_the_query_are_ignored() {
        assert!(spotlight("it's.exe").is_empty());
        assert!(spotlight("").is_empty());
    }
}
