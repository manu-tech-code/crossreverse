//! Per-app compatibility rules, applied by the launcher.
//!
//! CrossOver keeps a signed rule database that its patched Wine applies
//! in-process (`cxcompatdb.so`: match on exe suffix or Steam game id; hacks
//! `env_vars`, `dll_overrides`, `graphics_backend`, `replace_exe_path`,
//! `append_cmd_line`). crossreverse uses the same rule *shape* in an open
//! TOML format and applies it before exec. First match wins. Bottle rules
//! (from recipes) are checked before user rules, then built-in rules.
//!
//! ```toml
//! [[rule]]
//! id = "example-game"
//! exe = "Game.exe"            # case-insensitive suffix of the program path
//! steam_id = "123456"         # or: matches -applaunch/steam://rungameid args
//! env = { DXVK_ASYNC = "1" }
//! dll_overrides = "xinput1_3=n,b"
//! graphics = "dxvk"           # preferred backend (used when the bottle says auto)
//! force_graphics = false      # true: override the bottle's explicit choice too
//! append_args = ["-dx11"]
//! replace_exe = { substring = "Launcher.exe", replacement = "Game.exe" }
//! ```

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::graphics::GraphicsBackend;

pub const BOTTLE_COMPAT_FILE: &str = "compat.toml";
pub const USER_COMPAT_DIR: &str = "compat.d";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ReplaceExe {
    pub substring: String,
    pub replacement: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CompatRule {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_id: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dll_overrides: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graphics: Option<String>,
    #[serde(default)]
    pub force_graphics: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub append_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replace_exe: Option<ReplaceExe>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuleFile {
    #[serde(default, rename = "rule")]
    pub rules: Vec<CompatRule>,
}

impl CompatRule {
    pub fn validate(&self) -> Result<()> {
        if self.exe.is_none() && self.steam_id.is_none() {
            return Err(Error::Unsupported(format!(
                "compat rule '{}' needs `exe` or `steam_id`",
                self.id
            )));
        }
        if let Some(g) = &self.graphics {
            g.parse::<GraphicsBackend>()?;
        }
        Ok(())
    }

    pub fn matches(&self, program: &str, args: &[String]) -> bool {
        let prog = program.replace('\\', "/").to_ascii_lowercase();
        let exe_ok = self.exe.as_ref().map(|e| {
            let e = e.replace('\\', "/").to_ascii_lowercase();
            prog == e || prog.ends_with(&format!("/{e}"))
        });
        let steam_ok = self.steam_id.as_ref().map(|id| {
            args.windows(2)
                .any(|w| w[0].eq_ignore_ascii_case("-applaunch") && &w[1] == id)
                || args
                    .iter()
                    .any(|a| a.to_ascii_lowercase() == format!("steam://rungameid/{id}"))
        });
        match (exe_ok, steam_ok) {
            (Some(a), Some(b)) => a || b,
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => false,
        }
    }

    pub fn graphics_backend(&self) -> Option<GraphicsBackend> {
        self.graphics.as_deref().and_then(|g| g.parse().ok())
    }
}

pub fn parse_rules(text: &str) -> Result<Vec<CompatRule>> {
    let file: RuleFile = toml::from_str(text)
        .map_err(|e| Error::Unsupported(format!("invalid compat rules: {e}")))?;
    for r in &file.rules {
        r.validate()?;
    }
    Ok(file.rules)
}

/// The ordered rule set for a bottle.
#[derive(Debug, Clone, Default)]
pub struct RuleSet {
    pub rules: Vec<(String, CompatRule)>,
}

impl RuleSet {
    /// Bottle rules, then `<user_dir>/compat.d/*.toml` (sorted), then built-ins.
    /// Invalid files are skipped with a warning.
    pub fn load(bottle_dir: &Path, user_dir: &Path, warnings: &mut Vec<String>) -> Self {
        let mut rules = Vec::new();
        let mut files: Vec<PathBuf> = vec![bottle_dir.join(BOTTLE_COMPAT_FILE)];
        if let Ok(rd) = fs::read_dir(user_dir.join(USER_COMPAT_DIR)) {
            let mut user: Vec<PathBuf> = rd
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                .collect();
            user.sort();
            files.extend(user);
        }
        for f in files {
            let Ok(text) = fs::read_to_string(&f) else {
                continue;
            };
            match parse_rules(&text) {
                Ok(rs) => rules.extend(rs.into_iter().map(|r| (f.display().to_string(), r))),
                Err(e) => warnings.push(format!("{}: {e}", f.display())),
            }
        }
        for r in parse_rules(BUILTIN_RULES).expect("built-in compat rules are valid") {
            rules.push(("built-in".to_string(), r));
        }
        RuleSet { rules }
    }

    pub fn find(&self, program: &str, args: &[String]) -> Option<&CompatRule> {
        self.rules
            .iter()
            .map(|(_, r)| r)
            .find(|r| r.matches(program, args))
    }
}

/// Rules shipped with crossreverse. Kept deliberately small: only rules we
/// can justify. Users add their own in `compat.d/`.
pub const BUILTIN_RULES: &str = "# No built-in rules yet; add yours in compat.d/*.toml\n";

/// Adds rules to a bottle's `compat.toml`, replacing rules with the same id.
pub fn add_bottle_rules(bottle_dir: &Path, new: &[CompatRule]) -> Result<()> {
    let path = bottle_dir.join(BOTTLE_COMPAT_FILE);
    let mut file: RuleFile = fs::read_to_string(&path)
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default();
    for r in new {
        r.validate()?;
        file.rules.retain(|x| x.id != r.id);
        file.rules.push(r.clone());
    }
    let text = toml::to_string_pretty(&file).map_err(|e| Error::Unsupported(e.to_string()))?;
    fs::write(&path, text).map_err(|e| Error::Io { path, source: e })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: &str = r#"
[[rule]]
id = "game"
exe = "Game.exe"
env = { A = "1" }
graphics = "dxvk"
append_args = ["-dx11"]
replace_exe = { substring = "Launcher.exe", replacement = "Game.exe" }

[[rule]]
id = "steam-app"
steam_id = "4000"
dll_overrides = "xinput1_3=n,b"
"#;

    #[test]
    fn parses_and_matches() {
        let rules = parse_rules(RULES).unwrap();
        assert_eq!(rules.len(), 2);
        assert!(rules[0].matches("C:\\Games\\X\\GAME.EXE", &[]));
        assert!(rules[0].matches("/b/drive_c/Games/Game.exe", &[]));
        assert!(!rules[0].matches("C:\\Games\\MyGame.exe", &[]));
        assert!(rules[1].matches("steam.exe", &["-applaunch".into(), "4000".into()]));
        assert!(rules[1].matches("steam.exe", &["steam://rungameid/4000".into()]));
        assert!(!rules[1].matches("steam.exe", &["-applaunch".into(), "40001".into()]));
        assert_eq!(rules[0].graphics_backend(), Some(GraphicsBackend::Dxvk));
    }

    #[test]
    fn rejects_invalid_rules() {
        assert!(parse_rules("[[rule]]\nid = \"x\"\n").is_err());
        assert!(
            parse_rules("[[rule]]\nid = \"x\"\nexe = \"a.exe\"\ngraphics = \"glide\"\n").is_err()
        );
        assert!(parse_rules("not toml [").is_err());
    }

    #[test]
    fn bottle_rules_take_priority_over_user_rules() {
        let t = tempfile::tempdir().unwrap();
        let (bottle, user) = (t.path().join("b"), t.path().join("u"));
        fs::create_dir_all(&bottle).unwrap();
        fs::create_dir_all(user.join(USER_COMPAT_DIR)).unwrap();
        fs::write(
            user.join(USER_COMPAT_DIR).join("10-user.toml"),
            "[[rule]]\nid = \"user\"\nexe = \"a.exe\"\n",
        )
        .unwrap();
        fs::write(
            user.join(USER_COMPAT_DIR).join("20-bad.toml"),
            "[[rule]]\nid = \"bad\"\n",
        )
        .unwrap();
        add_bottle_rules(
            &bottle,
            &[CompatRule {
                id: "bottle".into(),
                exe: Some("a.exe".into()),
                ..Default::default()
            }],
        )
        .unwrap();
        let mut warnings = Vec::new();
        let set = RuleSet::load(&bottle, &user, &mut warnings);
        assert_eq!(set.find("C:\\x\\a.exe", &[]).unwrap().id, "bottle");
        assert_eq!(warnings.len(), 1);
        // Replacing by id keeps one copy.
        add_bottle_rules(
            &bottle,
            &[CompatRule {
                id: "bottle".into(),
                exe: Some("b.exe".into()),
                ..Default::default()
            }],
        )
        .unwrap();
        let set = RuleSet::load(&bottle, &user, &mut Vec::new());
        assert_eq!(set.find("a.exe", &[]).unwrap().id, "user");
        assert_eq!(set.find("b.exe", &[]).unwrap().id, "bottle");
    }
}
