//! Locations and global settings (`crossreverse.conf`).
//!
//! Mirrors CrossOver's layering: built-in defaults, then the user's
//! `~/Library/Application Support/crossreverse/crossreverse.conf`.

use std::path::{Path, PathBuf};

use crate::config::{expand_vars, ConfigFile};
use crate::error::{IoContext, Result};

pub const SETTINGS_FILE: &str = "crossreverse.conf";
pub const RUNTIMES_FILE: &str = "runtimes.conf";
pub const DEFAULT_TEMPLATE: &str = "win10_64";

/// The per-user data directory. `CROSSREVERSE_HOME` overrides it (used by
/// tests and portable setups).
pub fn user_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CROSSREVERSE_HOME") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    home.join("Library/Application Support/crossreverse")
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub user_dir: PathBuf,
    pub file: ConfigFile,
}

impl Settings {
    pub fn load(user_dir: &Path) -> Result<Self> {
        let path = user_dir.join(SETTINGS_FILE);
        let file = ConfigFile::load(&path).at(&path)?;
        Ok(Settings {
            user_dir: user_dir.to_path_buf(),
            file,
        })
    }

    pub fn save(&self) -> Result<()> {
        let path = self.user_dir.join(SETTINGS_FILE);
        self.file.save(&path).at(&path)
    }

    /// Bottle roots: `[Paths] BottleRoots` (colon-separated, `${VAR}` aware),
    /// always ending with `<user_dir>/Bottles`. The first root is where new
    /// bottles are created.
    pub fn bottle_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = self
            .file
            .get("Paths", "BottleRoots")
            .map(|v| {
                expand_vars(v, |n| std::env::var(n).ok())
                    .split(':')
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
                    .collect()
            })
            .unwrap_or_default();
        let default = self.user_dir.join("Bottles");
        if !roots.contains(&default) {
            roots.push(default);
        }
        // Published (managed) bottles shared by all users come last, so a
        // user's private copy shadows them. Off for portable/test setups.
        if std::env::var_os("CROSSREVERSE_HOME").is_none()
            && self
                .file
                .get_bool("Paths", "ManagedBottles")
                .unwrap_or(true)
        {
            for r in crate::maintenance::managed_roots() {
                if !roots.contains(&r) {
                    roots.push(r);
                }
            }
        }
        roots
    }

    /// GUI language (`[Interface] Language`), e.g. "de"; `None` = system.
    pub fn language(&self) -> Option<&str> {
        self.file
            .get("Interface", "Language")
            .filter(|s| !s.is_empty() && *s != "system")
    }

    /// Where launcher `.app` bundles go: `[Paths] LaunchersDir`, else
    /// `~/Applications/crossreverse` (CrossOver uses `~/Applications/CrossOver`).
    /// With `CROSSREVERSE_HOME` set, defaults inside it so tests never touch
    /// the real Applications folder.
    pub fn launchers_dir(&self) -> PathBuf {
        if let Some(v) = self
            .file
            .get("Paths", "LaunchersDir")
            .filter(|s| !s.is_empty())
        {
            return PathBuf::from(expand_vars(v, |n| std::env::var(n).ok()));
        }
        if std::env::var_os("CROSSREVERSE_HOME").is_some() {
            return self.user_dir.join("Applications");
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        home.join("Applications/crossreverse")
    }

    /// Downloaded installers and runtimes.
    pub fn cache_dir(&self) -> PathBuf {
        self.user_dir.join("Cache")
    }

    /// Runtimes installed by `crossreverse runtime install`.
    pub fn runtimes_dir(&self) -> PathBuf {
        self.user_dir.join("Runtimes")
    }

    pub fn default_runtime(&self) -> Option<&str> {
        self.file
            .get("Defaults", "Runtime")
            .filter(|s| !s.is_empty())
    }

    pub fn default_template(&self) -> &str {
        self.file
            .get("Defaults", "Template")
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_TEMPLATE)
    }
}
