//! Recipe auto-update (CrossOver: `AutoUpdateCrossTies` and "recipes last
//! updated on %@"). The user configures a feed in `crossreverse.conf`:
//!
//! ```text
//! [Recipes]
//! "FeedURL" = "https://example.com/crossreverse/recipes.toml"
//! "AutoUpdate" = "on"
//! ```
//! The feed is a `[[recipes]]` bundle (TOML) or a CrossTie catalogue (XML,
//! converted on the fly and marked untrusted). It is stored as
//! `<user_dir>/recipes/feed.toml`, so it layers over the built-ins like any
//! user recipe file; `LastUpdated` records when it last succeeded.

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{Error, IoContext, Result};
use crate::install::{fetch, Progress};
use crate::recipe::{Recipe, RecipeBundle, USER_RECIPES_DIR};
use crate::settings::Settings;

pub const SECTION: &str = "Recipes";
pub const FEED_FILE: &str = "feed.toml";
/// Auto-update at most once a day.
pub const AUTO_INTERVAL_SECS: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, Default)]
pub struct FeedReport {
    pub recipes: usize,
    pub skipped: Vec<String>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn feed_url(settings: &Settings) -> Option<String> {
    settings
        .file
        .get(SECTION, "FeedURL")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn auto_update(settings: &Settings) -> bool {
    settings
        .file
        .get_bool(SECTION, "AutoUpdate")
        .unwrap_or(true)
}

pub fn last_updated(settings: &Settings) -> Option<u64> {
    settings
        .file
        .get(SECTION, "LastUpdated")
        .and_then(|v| v.parse().ok())
}

/// Whether an automatic update should run now.
pub fn due(settings: &Settings) -> bool {
    feed_url(settings).is_some()
        && auto_update(settings)
        && last_updated(settings).is_none_or(|t| now().saturating_sub(t) >= AUTO_INTERVAL_SECS)
}

/// Converts feed bytes into recipes (TOML bundle or CrossTie XML).
pub fn parse_feed(bytes: &[u8], source: &str) -> Result<(Vec<Recipe>, Vec<String>)> {
    let text = String::from_utf8_lossy(bytes);
    if text.trim_start().starts_with('<') {
        let rep = crate::crosstie::convert(&crate::xml::parse(&text)?);
        return Ok((rep.recipes, rep.skipped));
    }
    Recipe::parse_many(&text, source)
}

/// Downloads the feed, replaces `recipes/feed.toml` and records the time.
/// The caller saves `settings`.
pub fn update(settings: &mut Settings, progress: &mut dyn FnMut(Progress)) -> Result<FeedReport> {
    let url = feed_url(settings).ok_or_else(|| {
        Error::Unsupported(
            "no recipe feed configured; set one with `crossreverse recipes feed URL`".into(),
        )
    })?;
    // Always fetch a fresh copy: remove the cached one first.
    let cache = settings.cache_dir().join("recipe-feed");
    let _ = fs::remove_dir_all(&cache);
    let (file, _) = fetch(&url, None, Some("feed"), &cache, &mut |p| {
        // A feed has no pinned checksum by design; skip that warning.
        if !matches!(p, Progress::Warning(_)) {
            progress(p)
        }
    })?;
    let bytes = fs::read(&file).at(&file)?;
    let (recipes, skipped) = parse_feed(&bytes, &format!("feed:{url}"))?;
    if recipes.is_empty() {
        return Err(Error::Unsupported(format!(
            "the recipe feed at {url} has no usable recipes"
        )));
    }
    let dir = settings.user_dir.join(USER_RECIPES_DIR);
    fs::create_dir_all(&dir).at(&dir)?;
    let dest = dir.join(FEED_FILE);
    let text = toml::to_string(&RecipeBundle {
        featured: vec![],
        recipes: recipes.clone(),
    })
    .map_err(|e| Error::Unsupported(format!("cannot write recipes: {e}")))?;
    let tmp = dest.with_extension("toml.tmp");
    fs::write(
        &tmp,
        format!("# Downloaded from {url}; replaced by `crossreverse recipes update`.\n{text}"),
    )
    .at(&tmp)?;
    fs::rename(&tmp, &dest).at(&dest)?;
    settings
        .file
        .set(SECTION, "LastUpdated", &now().to_string());
    let _ = fs::remove_dir_all(&cache);
    progress(Progress::Info(format!(
        "{} recipes from {url}",
        recipes.len()
    )));
    Ok(FeedReport {
        recipes: recipes.len(),
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_from_toml_and_xml_feeds() {
        let t = tempfile::tempdir().unwrap();
        let mut s = Settings::load(t.path()).unwrap();
        assert!(!due(&s));
        assert!(update(&mut s, &mut |_| {}).is_err());
        let feed = t.path().join("feed-src.toml");
        fs::write(
            &feed,
            "featured = [\"a\"]\n[[recipes]]\nid = \"a\"\nname = \"A\"\n[[recipes]]\nid = \"b c\"\nname = \"bad\"\n",
        )
        .unwrap();
        s.file
            .set(SECTION, "FeedURL", &format!("file://{}", feed.display()));
        assert!(due(&s));
        let rep = update(&mut s, &mut |_| {}).unwrap();
        assert_eq!(rep.recipes, 1);
        assert_eq!(rep.skipped.len(), 1);
        assert!(!due(&s));
        let c = crate::recipe::Catalog::load(t.path());
        assert!(c.get("a").unwrap().featured);

        let xml = t.path().join("feed.tie");
        fs::write(
            &xml,
            "<c4p><applications><app appid=\"x.1\"><name>From Tie</name></app></applications></c4p>",
        )
        .unwrap();
        s.file
            .set(SECTION, "FeedURL", &format!("file://{}", xml.display()));
        update(&mut s, &mut |_| {}).unwrap();
        let c = crate::recipe::Catalog::load(t.path());
        assert!(c.get("from-tie").unwrap().untrusted);
        assert!(c.get("a").is_none());
    }
}
