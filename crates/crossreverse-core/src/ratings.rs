//! Compatibility ratings ("medals") and install-time gating.
//!
//! CrossOver shows "Runs Great / Runs Well / Will Not Install" from the
//! community medals in its CrossTie catalogue and blocks or warns at install
//! time (`CAT_COMPATIBLE/RECOMMENDED/INCOMPATIBLE` in `installtask`).
//! crossreverse computes the same verdict from a recipe's `[[medals]]` plus
//! the user's own ratings, which are kept in `<user_dir>/ratings.toml` and
//! can optionally be sent to a rating service the user configures
//! (`[Ratings] SubmitURL`). Nothing is sent anywhere by default.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{Error, IoContext, Result};
use crate::recipe::{Medal, Recipe};
use crate::settings::Settings;

pub const RATINGS_FILE: &str = "ratings.toml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// Reported not to work.
    WillNotWork,
    /// No reports for macOS.
    Untested,
    /// Bronze: runs with notable problems.
    Limited,
    /// Silver.
    RunsWell,
    /// Gold or platinum.
    RunsGreat,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::RunsGreat => "Runs Great",
            Level::RunsWell => "Runs Well",
            Level::Limited => "Runs With Problems",
            Level::Untested => "Untested",
            Level::WillNotWork => "Will Not Install",
        }
    }

    /// Parses a medal word ("gold", "unsilver", "knownnottowork", ...).
    pub fn from_medal(medal: &str) -> Option<Level> {
        let m = medal.trim().to_ascii_lowercase();
        // CrossTie marks results not confirmed by CodeWeavers with "un".
        let m = m
            .strip_prefix("un")
            .filter(|r| !r.is_empty() && *r != "tested")
            .unwrap_or(&m);
        match m {
            "platinum" | "gold" | "great" => Some(Level::RunsGreat),
            "silver" | "well" => Some(Level::RunsWell),
            "bronze" | "problems" | "limited" => Some(Level::Limited),
            "knownnottowork" | "broken" | "garbage" | "notwork" => Some(Level::WillNotWork),
            "untested" => Some(Level::Untested),
            _ => None,
        }
    }

    pub fn medal_word(self) -> &'static str {
        match self {
            Level::RunsGreat => "gold",
            Level::RunsWell => "silver",
            Level::Limited => "bronze",
            Level::Untested => "untested",
            Level::WillNotWork => "knownnottowork",
        }
    }
}

/// The verdict for a recipe and how it was reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub level: Level,
    /// The report it is based on, e.g. "gold on 25.0.0 (3 reports)".
    pub basis: String,
    /// The user rated it themselves.
    pub own: bool,
}

/// The newest macOS medal wins (newest version, then most reports). Medals
/// for other platforms are only used when there are none for macOS.
pub fn verdict_from_medals(medals: &[Medal]) -> Option<Verdict> {
    let mac: Vec<&Medal> = medals
        .iter()
        .filter(|m| m.platform.is_empty() || m.platform.eq_ignore_ascii_case("mac"))
        .collect();
    let pool: Vec<&Medal> = if mac.is_empty() {
        medals.iter().collect()
    } else {
        mac
    };
    let best = pool
        .into_iter()
        .filter(|m| Level::from_medal(&m.medal).is_some())
        .max_by(|a, b| {
            if crate::update::version_newer(&a.version, &b.version) {
                std::cmp::Ordering::Greater
            } else if crate::update::version_newer(&b.version, &a.version) {
                std::cmp::Ordering::Less
            } else {
                a.reports.cmp(&b.reports).then(a.last.cmp(&b.last))
            }
        })?;
    Some(Verdict {
        level: Level::from_medal(&best.medal)?,
        basis: format!(
            "{} on {}{} ({} report{})",
            best.medal,
            if best.platform.is_empty() {
                "?"
            } else {
                &best.platform
            },
            if best.version.is_empty() {
                String::new()
            } else {
                format!(" {}", best.version)
            },
            best.reports,
            if best.reports == 1 { "" } else { "s" }
        ),
        own: false,
    })
}

/// A user's own rating of a recipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserRating {
    pub medal: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// crossreverse and runtime used when rating.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub runtime: String,
    pub version: String,
    pub time: u64,
    #[serde(default)]
    pub submitted: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RatingsFile {
    #[serde(default)]
    pub ratings: BTreeMap<String, UserRating>,
}

impl RatingsFile {
    pub fn load(user_dir: &Path) -> Self {
        fs::read_to_string(user_dir.join(RATINGS_FILE))
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, user_dir: &Path) -> Result<()> {
        let p = user_dir.join(RATINGS_FILE);
        fs::create_dir_all(user_dir).at(user_dir)?;
        let text = toml::to_string_pretty(self)
            .map_err(|e| Error::Unsupported(format!("cannot write ratings: {e}")))?;
        fs::write(&p, text).at(&p)
    }

    /// Records a rating; `medal` must be a known medal word.
    pub fn rate(&mut self, recipe: &str, medal: &str, note: &str, runtime: &str) -> Result<Level> {
        let level = Level::from_medal(medal).ok_or_else(|| {
            Error::Unsupported(format!(
                "unknown rating '{medal}' (use gold, silver, bronze or broken)"
            ))
        })?;
        self.ratings.insert(
            recipe.to_ascii_lowercase(),
            UserRating {
                medal: level.medal_word().into(),
                note: note.into(),
                runtime: runtime.into(),
                version: crate::update::CURRENT_VERSION.into(),
                time: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
                submitted: false,
            },
        );
        Ok(level)
    }

    pub fn get(&self, recipe: &str) -> Option<&UserRating> {
        self.ratings.get(&recipe.to_ascii_lowercase())
    }
}

/// The user's own rating wins over catalogue medals.
pub fn verdict(recipe: &Recipe, ratings: &RatingsFile) -> Option<Verdict> {
    if let Some(r) = ratings.get(&recipe.id) {
        if let Some(level) = Level::from_medal(&r.medal) {
            return Some(Verdict {
                level,
                basis: format!("your rating ({})", r.medal),
                own: true,
            });
        }
    }
    verdict_from_medals(&recipe.medals)
}

/// What the installer should do with a verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    Proceed,
    /// Install, but tell the user.
    Warn(String),
    /// Refuse unless forced.
    Block(String),
}

pub fn gate(recipe: &Recipe, v: Option<&Verdict>) -> Gate {
    match v.map(|v| v.level) {
        Some(Level::WillNotWork) => Gate::Block(format!(
            "{} is reported not to work ({}); pass --force to try anyway",
            recipe.name,
            v.map(|v| v.basis.as_str()).unwrap_or("")
        )),
        Some(Level::Limited) => Gate::Warn(format!(
            "{} runs with problems ({})",
            recipe.name,
            v.map(|v| v.basis.as_str()).unwrap_or("")
        )),
        Some(Level::Untested) | None if !recipe.medals.is_empty() => {
            Gate::Warn(format!("{} has not been tested on macOS", recipe.name))
        }
        _ => Gate::Proceed,
    }
}

pub fn submit_url(settings: &Settings) -> Option<String> {
    settings
        .file
        .get("Ratings", "SubmitURL")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The JSON body sent to a rating service.
pub fn submission_json(recipe: &Recipe, r: &UserRating) -> String {
    serde_json::json!({
        "recipe": recipe.id,
        "name": recipe.name,
        "crosstie_id": recipe.crosstie_id,
        "steam_id": recipe.steam_id,
        "medal": r.medal,
        "note": r.note,
        "runtime": r.runtime,
        "crossreverse": r.version,
        "platform": "Mac",
    })
    .to_string()
}

/// POSTs a rating to the configured service.
pub fn submit(url: &str, recipe: &Recipe, r: &UserRating) -> Result<()> {
    let out = Command::new("/usr/bin/curl")
        .args([
            "-fsS",
            "--connect-timeout",
            "15",
            "-X",
            "POST",
            "-H",
            "Content-Type: application/json",
            "--data-binary",
            "@-",
            url,
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut c| {
            use std::io::Write;
            c.stdin
                .take()
                .expect("piped")
                .write_all(submission_json(recipe, r).as_bytes())?;
            c.wait_with_output()
        })
        .at("/usr/bin/curl")?;
    if out.status.success() {
        Ok(())
    } else {
        Err(Error::CommandFailed {
            command: format!("submit rating to {url}"),
            status: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(medal: &str, platform: &str, version: &str, n: u32) -> Medal {
        Medal {
            medal: medal.into(),
            platform: platform.into(),
            version: version.into(),
            reports: n,
            last: String::new(),
        }
    }

    #[test]
    fn newest_mac_medal_decides() {
        let medals = vec![
            m("gold", "Mac", "20.0.0", 9),
            m("knownnottowork", "Mac", "25.1.0", 1),
            m("gold", "Linux", "26.0.0", 5),
        ];
        let v = verdict_from_medals(&medals).unwrap();
        assert_eq!(v.level, Level::WillNotWork);
        assert!(v.basis.contains("25.1.0"), "{}", v.basis);
        let linux_only = vec![m("unsilver", "Linux", "1", 2)];
        assert_eq!(
            verdict_from_medals(&linux_only).unwrap().level,
            Level::RunsWell
        );
        assert!(verdict_from_medals(&[]).is_none());
        assert_eq!(Level::from_medal("ungold"), Some(Level::RunsGreat));
        assert_eq!(Level::from_medal("untested"), Some(Level::Untested));
        assert_eq!(Level::from_medal("meh"), None);
    }

    #[test]
    fn gating_and_own_ratings() {
        let t = tempfile::tempdir().unwrap();
        let mut r = Recipe {
            id: "game".into(),
            name: "Game".into(),
            medals: vec![m("knownnottowork", "Mac", "25", 1)],
            ..Default::default()
        };
        let mut file = RatingsFile::load(t.path());
        let v = verdict(&r, &file);
        assert!(matches!(gate(&r, v.as_ref()), Gate::Block(_)));
        file.rate("Game", "gold", "works now", "wine-11").unwrap();
        file.save(t.path()).unwrap();
        let file = RatingsFile::load(t.path());
        let v = verdict(&r, &file).unwrap();
        assert!(v.own);
        assert_eq!(gate(&r, Some(&v)), Gate::Proceed);
        assert!(file.clone().rate("x", "shiny", "", "").is_err());
        r.medals = vec![m("bronze", "Mac", "1", 1)];
        assert!(matches!(
            gate(&r, verdict_from_medals(&r.medals).as_ref()),
            Gate::Warn(_)
        ));
        r.medals.clear();
        assert_eq!(gate(&r, None), Gate::Proceed);
        let json = submission_json(&r, file.get("game").unwrap());
        assert!(json.contains("\"medal\":\"gold\""));
    }
}
