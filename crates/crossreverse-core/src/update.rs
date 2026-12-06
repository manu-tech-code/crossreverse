//! App update check (CrossOver uses Sparkle with an appcast feed). crossreverse
//! reads a small JSON feed configured in `crossreverse.conf`:
//!
//! ```text
//! [Updates]
//! "FeedURL" = "https://example.com/crossreverse/latest.json"
//! ```
//! Feed: `{"version": "0.2.0", "url": "https://…/CrossReverse-0.2.0.zip",
//! "sha256": "…", "notes": "…"}`. It only checks and downloads; installing
//! the new app stays the user's decision.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

use crate::error::{Error, IoContext, Result};
use crate::install::{fetch, Progress};
use crate::settings::Settings;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UpdateInfo {
    pub version: String,
    pub url: String,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// Compares dotted numeric versions ("1.10.0" > "1.9.3"); a trailing
/// pre-release tag ("-beta") sorts before the release.
pub fn version_newer(candidate: &str, current: &str) -> bool {
    fn parts(v: &str) -> (Vec<u64>, bool) {
        let v = v.trim().trim_start_matches('v');
        let (nums, pre) = match v.split_once('-') {
            Some((n, _)) => (n, true),
            None => (v, false),
        };
        (
            nums.split('.').map(|p| p.parse().unwrap_or(0)).collect(),
            pre,
        )
    }
    let (mut a, a_pre) = parts(candidate);
    let (mut b, b_pre) = parts(current);
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    match a.cmp(&b) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => !a_pre && b_pre,
    }
}

pub fn feed_url(settings: &Settings) -> Option<String> {
    settings
        .file
        .get("Updates", "FeedURL")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Fetches the feed; `Ok(None)` when already up to date.
pub fn check(feed: &str) -> Result<Option<UpdateInfo>> {
    let out = Command::new("/usr/bin/curl")
        .args(["-fsSL", "--connect-timeout", "15", feed])
        .output()
        .at("/usr/bin/curl")?;
    if !out.status.success() {
        return Err(Error::CommandFailed {
            command: format!("fetch {feed}"),
            status: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    let info: UpdateInfo = serde_json::from_slice(&out.stdout)
        .map_err(|e| Error::Unsupported(format!("invalid update feed: {e}")))?;
    Ok(version_newer(&info.version, CURRENT_VERSION).then_some(info))
}

/// Downloads the update archive into the cache and returns its path.
pub fn download(
    info: &UpdateInfo,
    cache: &Path,
    progress: &mut dyn FnMut(Progress),
) -> Result<PathBuf> {
    Ok(fetch(&info.url, info.sha256.as_deref(), None, cache, progress)?.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_ordering() {
        assert!(version_newer("0.2.0", "0.1.9"));
        assert!(version_newer("1.10", "1.9.3"));
        assert!(version_newer("v1.0.0", "1.0.0-beta"));
        assert!(!version_newer("1.0.0-beta", "1.0.0"));
        assert!(!version_newer("0.1.0", "0.1.0"));
        assert!(!version_newer("0.0.9", "0.1"));
    }

    #[test]
    fn checks_a_file_feed() {
        let t = tempfile::tempdir().unwrap();
        let feed = t.path().join("latest.json");
        std::fs::write(
            &feed,
            r#"{"version":"99.0.0","url":"file:///nowhere.zip","notes":"Big release"}"#,
        )
        .unwrap();
        let info = check(&format!("file://{}", feed.display()))
            .unwrap()
            .unwrap();
        assert_eq!(info.version, "99.0.0");
        std::fs::write(
            &feed,
            format!(r#"{{"version":"{CURRENT_VERSION}","url":"x"}}"#),
        )
        .unwrap();
        assert!(check(&format!("file://{}", feed.display()))
            .unwrap()
            .is_none());
        std::fs::write(&feed, "not json").unwrap();
        assert!(check(&format!("file://{}", feed.display())).is_err());
    }
}
