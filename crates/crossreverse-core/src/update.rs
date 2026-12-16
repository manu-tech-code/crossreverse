//! App update check (CrossOver uses Sparkle with an appcast feed). crossreverse
//! reads a small JSON feed configured in `crossreverse.conf`:
//!
//! ```text
//! [Updates]
//! "FeedURL" = "https://example.com/crossreverse/latest.json"
//! ```
//! Feed: `{"version": "0.2.0", "url": "https://…/CrossReverse-0.2.0.dmg",
//! "sha256": "…", "notes": "…"}`. `check` reads it, `download` fetches and
//! verifies the archive, and `install` unpacks the new app next to the
//! running one, then a small helper swaps them once this process has quit
//! and opens the new copy.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;

use crate::error::{Error, IoContext, Result};
use crate::install::{fetch, Progress};
use crate::settings::Settings;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Where the app looks for updates until the user sets another feed.
pub const DEFAULT_FEED: &str = "https://crossreverse.emmanuellarbi.com/latest.json";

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

/// The configured feed, else the built-in one.
pub fn feed_url(settings: &Settings) -> Option<String> {
    Some(
        settings
            .file
            .get("Updates", "FeedURL")
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_FEED)
            .to_string(),
    )
}

/// Whether to look for updates when the app starts (on unless turned off).
pub fn auto_check(settings: &Settings) -> bool {
    settings
        .file
        .get_bool("Updates", "AutoCheck")
        .unwrap_or(true)
}

/// Feeds and archives must come over HTTPS (a `file://` feed is allowed for
/// local testing); plain HTTP would let anyone on the path swap the feed,
/// and with it the checksum.
fn require_secure(url: &str, what: &str) -> Result<()> {
    let l = url.trim().to_ascii_lowercase();
    if l.starts_with("https://") || l.starts_with("file://") {
        Ok(())
    } else {
        Err(Error::Unsupported(format!(
            "the update {what} ({url}) is not an https:// address; refusing to use it"
        )))
    }
}

/// Fetches the feed; `Ok(None)` when already up to date.
pub fn check(feed: &str) -> Result<Option<UpdateInfo>> {
    require_secure(feed, "feed")?;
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

/// Downloads the update archive into the cache and returns its path. The
/// feed must pin a SHA-256 for the archive: an update runs as this app, so
/// it is never installed unchecked.
pub fn download(
    info: &UpdateInfo,
    cache: &Path,
    progress: &mut dyn FnMut(Progress),
) -> Result<PathBuf> {
    require_secure(&info.url, "download")?;
    let sha = info
        .sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            Error::Unsupported(
                "the update feed gives no SHA-256 for this version, so the download cannot be checked; refusing to install it".into(),
            )
        })?;
    Ok(fetch(&info.url, Some(sha), None, cache, progress)?.0)
}

/// The signing team of an app (`None` when ad hoc signed or unsigned).
fn team_id(app: &Path) -> Option<String> {
    let out = Command::new("/usr/bin/codesign")
        .args(["-dv", "--verbose=2"])
        .arg(app)
        .output()
        .ok()?;
    // codesign reports on stderr.
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .find_map(|l| l.strip_prefix("TeamIdentifier="))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty() && t != "not set")
}

/// Checks that `new_app`'s code signature is intact, and that it was signed
/// by the same team as the running app when that one has a real identity
/// (ad hoc builds have no team to compare).
pub fn verify_signature(new_app: &Path, current: Option<&Path>) -> Result<()> {
    run(
        Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict"])
            .arg(new_app),
        "codesign --verify (new app)",
    )
    .map_err(|e| {
        Error::Unsupported(format!(
            "the update's code signature is not valid; not installing it ({e})"
        ))
    })?;
    if let Some(team) = current.and_then(team_id) {
        if team_id(new_app).as_deref() != Some(team.as_str()) {
            return Err(Error::Unsupported(format!(
                "the update is not signed by the same developer ({team}) as this app; not installing it"
            )));
        }
    }
    Ok(())
}

/// The `.app` this process runs from, if it is running from one.
pub fn current_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
}

fn run(cmd: &mut Command, what: &str) -> Result<()> {
    let out = cmd.output().at(what)?;
    if out.status.success() {
        return Ok(());
    }
    Err(Error::CommandFailed {
        command: what.to_string(),
        status: String::from_utf8_lossy(&out.stderr).trim().to_string(),
    })
}

fn find_app(dir: &Path) -> Result<PathBuf> {
    std::fs::read_dir(dir)
        .at(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.extension().is_some_and(|e| e == "app") && p.is_dir())
        .ok_or_else(|| Error::Unsupported("the update archive holds no app".into()))
}

/// Unpacks a downloaded `.dmg` or `.zip` into `stage` and returns the new
/// `.app` inside it. `stage` is emptied first.
pub fn stage_app(archive: &Path, stage: &Path) -> Result<PathBuf> {
    let _ = std::fs::remove_dir_all(stage);
    std::fs::create_dir_all(stage).at(stage)?;
    let ext = archive
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let unpacked = stage.join("unpacked");
    let result = match ext.as_str() {
        "dmg" => {
            let mnt = stage.join("mnt");
            std::fs::create_dir_all(&mnt).at(&mnt)?;
            run(
                Command::new("/usr/bin/hdiutil")
                    .args([
                        "attach",
                        "-nobrowse",
                        "-readonly",
                        "-noautoopen",
                        "-mountpoint",
                    ])
                    .arg(&mnt)
                    .arg(archive),
                "hdiutil attach",
            )?;
            let r = find_app(&mnt).and_then(|app| {
                let dest = stage.join(app.file_name().unwrap_or_default());
                run(
                    Command::new("/usr/bin/ditto").arg(&app).arg(&dest),
                    "ditto (copy new app)",
                )
                .map(|_| dest)
            });
            let _ = Command::new("/usr/bin/hdiutil")
                .args(["detach", "-force"])
                .arg(&mnt)
                .output();
            let _ = std::fs::remove_dir(&mnt);
            r
        }
        "zip" => {
            std::fs::create_dir_all(&unpacked).at(&unpacked)?;
            run(
                Command::new("/usr/bin/ditto")
                    .args(["-x", "-k"])
                    .arg(archive)
                    .arg(&unpacked),
                "ditto -x -k",
            )?;
            find_app(&unpacked).and_then(|app| {
                let dest = stage.join(app.file_name().unwrap_or_default());
                std::fs::rename(&app, &dest).at(&dest)?;
                let _ = std::fs::remove_dir_all(&unpacked);
                Ok(dest)
            })
        }
        other => Err(Error::Unsupported(format!(
            "cannot install a .{other} update; expected a .dmg or .zip"
        ))),
    };
    let app = result?;
    if !app.join("Contents/MacOS/crossreverse").is_file() {
        return Err(Error::Unsupported(
            "the update is not a CrossReverse app".into(),
        ));
    }
    Ok(app)
}

/// Waits for `pid` to quit, swaps `new` in for `app` (keeping the old one
/// until the swap worked, and putting it back if it did not), clears the
/// download quarantine flag and runs `relaunch app`.
const SWAP_SCRIPT: &str = r#"pid="$1"; app="$2"; new="$3"; relaunch="$4"; stage="$5"
i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 240 ]; do sleep 0.5; i=$((i+1)); done
old="$app.old-update"
rm -rf "$old"
if mv "$app" "$old"; then
  if mv "$new" "$app"; then
    rm -rf "$old"
    xattr -dr com.apple.quarantine "$app" 2>/dev/null
  else
    mv "$old" "$app"
  fi
fi
rm -rf "$stage"
"$relaunch" "$app"
"#;

/// Starts the swap helper. The caller must quit this process right after,
/// so the helper can replace the app and open the new one.
pub fn apply(new_app: &Path, app: &Path, pid: u32, relaunch: &str) -> Result<()> {
    let stage = new_app.parent().unwrap_or(new_app);
    Command::new("/bin/sh")
        .arg("-c")
        .arg(SWAP_SCRIPT)
        .arg("crossreverse-update")
        .arg(pid.to_string())
        .arg(app)
        .arg(new_app)
        .arg(relaunch)
        .arg(stage)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .at("/bin/sh")?;
    Ok(())
}

/// Installs a downloaded update over the running app and schedules the
/// relaunch. Returns once the helper is started; quit the app afterwards.
pub fn install(archive: &Path, progress: &mut dyn FnMut(Progress)) -> Result<()> {
    let app = current_bundle().ok_or_else(|| {
        Error::Unsupported(
            "CrossReverse is not running from an app bundle, so it cannot update itself".into(),
        )
    })?;
    let parent = app.parent().unwrap_or(&app);
    // Stage beside the app so the final swap is a rename on one volume.
    let stage = parent.join(".crossreverse-update");
    progress(Progress::Step("Unpacking the new version".into()));
    let new_app = stage_app(archive, &stage).map_err(|e| {
        let _ = std::fs::remove_dir_all(&stage);
        match e {
            Error::Io { .. } => Error::Unsupported(format!(
                "cannot write next to {}; move CrossReverse to Applications and try again ({e})",
                app.display()
            )),
            e => e,
        }
    })?;
    progress(Progress::Step(
        "Checking the new version's signature".into(),
    ));
    if let Err(e) = verify_signature(&new_app, Some(&app)) {
        let _ = std::fs::remove_dir_all(&stage);
        return Err(e);
    }
    progress(Progress::Step("Restarting into the new version".into()));
    apply(&new_app, &app, std::process::id(), "/usr/bin/open")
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

    fn fake_app(root: &Path, marker: &str) -> PathBuf {
        let app = root.join("CrossReverse.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(app.join("Contents/MacOS/crossreverse"), marker).unwrap();
        app
    }

    #[test]
    fn stages_a_zip_and_a_dmg() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src");
        let app = fake_app(&src, "new");
        let zip = t.path().join("u.zip");
        assert!(Command::new("/usr/bin/ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(&app)
            .arg(&zip)
            .status()
            .unwrap()
            .success());
        let staged = stage_app(&zip, &t.path().join("stage-zip")).unwrap();
        assert_eq!(
            std::fs::read_to_string(staged.join("Contents/MacOS/crossreverse")).unwrap(),
            "new"
        );
        let dmg = t.path().join("u.dmg");
        let made = Command::new("/usr/bin/hdiutil")
            .args([
                "create",
                "-quiet",
                "-volname",
                "CR",
                "-format",
                "UDZO",
                "-srcfolder",
            ])
            .arg(&src)
            .arg(&dmg)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if made {
            let staged = stage_app(&dmg, &t.path().join("stage-dmg")).unwrap();
            assert!(staged.join("Contents/MacOS/crossreverse").is_file());
        }
        let bad = t.path().join("u.exe");
        std::fs::write(&bad, "x").unwrap();
        assert!(stage_app(&bad, &t.path().join("stage-bad")).is_err());
    }

    #[test]
    fn rejects_an_archive_that_is_not_crossreverse() {
        let t = tempfile::tempdir().unwrap();
        let other = t.path().join("src/Other.app");
        std::fs::create_dir_all(other.join("Contents/MacOS")).unwrap();
        std::fs::write(other.join("Contents/MacOS/other"), "x").unwrap();
        let zip = t.path().join("o.zip");
        assert!(Command::new("/usr/bin/ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(&other)
            .arg(&zip)
            .status()
            .unwrap()
            .success());
        assert!(stage_app(&zip, &t.path().join("stage")).is_err());
    }

    #[test]
    fn swap_replaces_the_app_and_cleans_up() {
        let t = tempfile::tempdir().unwrap();
        let cur = fake_app(&t.path().join("apps"), "old");
        let stage = t.path().join("apps/.crossreverse-update");
        let new = fake_app(&stage, "new");
        // A process that has already exited, so the helper does not wait.
        let mut done = Command::new("/usr/bin/true").spawn().unwrap();
        let pid = done.id();
        done.wait().unwrap();
        apply(&new, &cur, pid, "/usr/bin/true").unwrap();
        for _ in 0..50 {
            if std::fs::read_to_string(cur.join("Contents/MacOS/crossreverse"))
                .ok()
                .as_deref()
                == Some("new")
                && !stage.exists()
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert_eq!(
            std::fs::read_to_string(cur.join("Contents/MacOS/crossreverse")).unwrap(),
            "new"
        );
        assert!(!stage.exists());
        assert!(!t.path().join("apps/CrossReverse.app.old-update").exists());
    }

    #[test]
    fn swap_keeps_the_old_app_when_the_new_one_is_missing() {
        let t = tempfile::tempdir().unwrap();
        let cur = fake_app(&t.path().join("apps"), "old");
        let missing = t.path().join("apps/.crossreverse-update/CrossReverse.app");
        let mut done = Command::new("/usr/bin/true").spawn().unwrap();
        let pid = done.id();
        done.wait().unwrap();
        apply(&missing, &cur, pid, "/usr/bin/true").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        assert_eq!(
            std::fs::read_to_string(cur.join("Contents/MacOS/crossreverse")).unwrap(),
            "old"
        );
    }

    #[test]
    fn download_needs_a_checksum_and_https() {
        let t = tempfile::tempdir().unwrap();
        let mut info = UpdateInfo {
            version: "9.9.9".into(),
            url: "https://example.invalid/x.dmg".into(),
            sha256: None,
            notes: None,
        };
        let e = download(&info, t.path(), &mut |_| {})
            .unwrap_err()
            .to_string();
        assert!(e.contains("no SHA-256"), "{e}");
        info.sha256 = Some("  ".into());
        assert!(download(&info, t.path(), &mut |_| {}).is_err());
        info.sha256 = Some("00".into());
        info.url = "http://example.invalid/x.dmg".into();
        let e = download(&info, t.path(), &mut |_| {})
            .unwrap_err()
            .to_string();
        assert!(e.contains("not an https"), "{e}");
        assert!(check("http://example.invalid/latest.json").is_err());
    }

    #[test]
    fn an_unsigned_app_fails_signature_verification() {
        let t = tempfile::tempdir().unwrap();
        let app = fake_app(t.path(), "x");
        assert!(verify_signature(&app, None).is_err());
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
