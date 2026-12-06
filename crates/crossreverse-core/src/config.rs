//! INI-style configuration files used for `crossreverse.conf`,
//! `runtimes.conf` and each bottle's `bottle.conf`.
//!
//! Format:
//! ```text
//! ;; comment (lines starting with ';' or '#')
//! [Section]
//! "Key" = "Value"      ; quoted form (written by us)
//! Key = Value          ; bare form (accepted on read)
//! ```
//! Section and key lookups are case-insensitive. Comments, blank lines and
//! entry order survive a read/modify/write cycle. Values may reference
//! environment variables as `${NAME}` (see [`expand_vars`]).

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    Entry { key: String, value: String },
    Raw(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Section {
    /// Empty for the preamble before the first header.
    name: String,
    items: Vec<Item>,
}

/// A parsed configuration file that preserves layout on save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFile {
    sections: Vec<Section>,
}

impl Default for ConfigFile {
    fn default() -> Self {
        Self::new()
    }
}

impl ConfigFile {
    pub fn new() -> Self {
        ConfigFile {
            sections: vec![Section {
                name: String::new(),
                items: Vec::new(),
            }],
        }
    }

    /// Reads `path`; a missing file yields an empty config.
    pub fn load(path: &Path) -> io::Result<Self> {
        match fs::read_to_string(path) {
            Ok(text) => Ok(Self::parse(&text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::new()),
            Err(e) => Err(e),
        }
    }

    pub fn parse(text: &str) -> Self {
        let mut cfg = Self::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
                let name = trimmed[1..trimmed.len() - 1].trim().to_string();
                cfg.sections.push(Section {
                    name,
                    items: Vec::new(),
                });
                continue;
            }
            let item = if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#')
            {
                Item::Raw(line.to_string())
            } else {
                match parse_entry(trimmed) {
                    Some((key, value)) => Item::Entry { key, value },
                    None => Item::Raw(line.to_string()),
                }
            };
            cfg.sections
                .last_mut()
                .expect("preamble exists")
                .items
                .push(item);
        }
        cfg
    }

    /// Writes atomically (temp file + rename) so a crash never leaves a
    /// half-written bottle config.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("conf.tmp");
        fs::write(&tmp, self.to_string())?;
        fs::rename(&tmp, path)
    }

    fn section(&self, name: &str) -> Option<&Section> {
        self.sections
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    fn section_mut_or_create(&mut self, name: &str) -> &mut Section {
        if let Some(i) = self
            .sections
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(name))
        {
            return &mut self.sections[i];
        }
        // Keep a blank line between sections for readability.
        if let Some(last) = self.sections.last_mut() {
            if !last.items.is_empty()
                && !matches!(last.items.last(), Some(Item::Raw(r)) if r.trim().is_empty())
            {
                last.items.push(Item::Raw(String::new()));
            }
        }
        self.sections.push(Section {
            name: name.to_string(),
            items: Vec::new(),
        });
        self.sections.last_mut().unwrap()
    }

    pub fn has_section(&self, name: &str) -> bool {
        self.section(name).is_some()
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.section(section)?
            .items
            .iter()
            .rev()
            .find_map(|i| match i {
                Item::Entry { key: k, value } if k.eq_ignore_ascii_case(key) => {
                    Some(value.as_str())
                }
                _ => None,
            })
    }

    pub fn get_or<'a>(&'a self, section: &str, key: &str, default: &'a str) -> &'a str {
        self.get(section, key).unwrap_or(default)
    }

    /// Returns true for "1", "true", "yes", "on" (case-insensitive).
    pub fn get_bool(&self, section: &str, key: &str) -> Option<bool> {
        self.get(section, key).map(parse_bool)
    }

    pub fn set(&mut self, section: &str, key: &str, value: &str) {
        let sec = self.section_mut_or_create(section);
        for item in sec.items.iter_mut() {
            if let Item::Entry { key: k, value: v } = item {
                if k.eq_ignore_ascii_case(key) {
                    *v = value.to_string();
                    return;
                }
            }
        }
        // Insert before trailing blank lines so sections stay tidy.
        let pos = sec
            .items
            .iter()
            .rposition(|i| !matches!(i, Item::Raw(r) if r.trim().is_empty()))
            .map(|p| p + 1)
            .unwrap_or(0);
        sec.items.insert(
            pos,
            Item::Entry {
                key: key.to_string(),
                value: value.to_string(),
            },
        );
    }

    /// Removes a key; returns whether it existed.
    pub fn remove(&mut self, section: &str, key: &str) -> bool {
        let Some(sec) = self
            .sections
            .iter_mut()
            .find(|s| s.name.eq_ignore_ascii_case(section))
        else {
            return false;
        };
        let before = sec.items.len();
        sec.items
            .retain(|i| !matches!(i, Item::Entry { key: k, .. } if k.eq_ignore_ascii_case(key)));
        before != sec.items.len()
    }

    /// Key/value pairs of a section, in file order (last duplicate wins).
    pub fn entries(&self, section: &str) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        if let Some(sec) = self.section(section) {
            for item in &sec.items {
                if let Item::Entry { key, value } = item {
                    if let Some(existing) =
                        out.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key))
                    {
                        existing.1 = value.clone();
                    } else {
                        out.push((key.clone(), value.clone()));
                    }
                }
            }
        }
        out
    }

    pub fn section_names(&self) -> Vec<String> {
        self.sections
            .iter()
            .filter(|s| !s.name.is_empty())
            .map(|s| s.name.clone())
            .collect()
    }

    pub fn remove_section(&mut self, name: &str) -> bool {
        let before = self.sections.len();
        self.sections
            .retain(|s| s.name.is_empty() || !s.name.eq_ignore_ascii_case(name));
        before != self.sections.len()
    }
}

impl std::fmt::Display for ConfigFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut out = String::new();
        for sec in &self.sections {
            if !sec.name.is_empty() {
                let _ = writeln!(out, "[{}]", sec.name);
            }
            for item in &sec.items {
                match item {
                    Item::Raw(r) => {
                        let _ = writeln!(out, "{r}");
                    }
                    Item::Entry { key, value } => {
                        let _ = writeln!(out, "{} = {}", quote(key), quote(value));
                    }
                }
            }
        }
        f.write_str(&out)
    }
}

/// A stack of configs where later layers override earlier ones
/// (global defaults → user config → bottle config).
#[derive(Debug, Clone, Default)]
pub struct LayeredConfig {
    layers: Vec<ConfigFile>,
}

impl LayeredConfig {
    pub fn new(layers: Vec<ConfigFile>) -> Self {
        LayeredConfig { layers }
    }

    pub fn push(&mut self, layer: ConfigFile) {
        self.layers.push(layer);
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.layers.iter().rev().find_map(|l| l.get(section, key))
    }

    /// Merged entries of `section`; later layers override earlier ones.
    pub fn entries(&self, section: &str) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for layer in &self.layers {
            for (k, v) in layer.entries(section) {
                if let Some(existing) = out.iter_mut().find(|(ek, _)| ek.eq_ignore_ascii_case(&k)) {
                    existing.1 = v;
                } else {
                    out.push((k, v));
                }
            }
        }
        out
    }
}

pub fn parse_bool(v: &str) -> bool {
    matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Expands `${NAME}` using `lookup`; unknown names expand to "".
/// `$$` is a literal `$`.
pub fn expand_vars(input: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find('$') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        if let Some(stripped) = after.strip_prefix('$') {
            out.push('$');
            rest = stripped;
        } else if let Some(body) = after.strip_prefix('{') {
            if let Some(end) = body.find('}') {
                out.push_str(&lookup(&body[..end]).unwrap_or_default());
                rest = &body[end + 1..];
            } else {
                out.push('$');
                rest = after;
            }
        } else {
            out.push('$');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn parse_entry(line: &str) -> Option<(String, String)> {
    let (key, rest) = parse_token(line, true)?;
    let rest = rest.trim_start().strip_prefix('=')?;
    let (value, _) = parse_token(rest.trim_start(), false).unwrap_or((String::new(), ""));
    if key.is_empty() {
        return None;
    }
    Some((key, value))
}

/// Parses a quoted or bare token. Bare keys stop at '='; bare values run to
/// end of line minus a trailing `;` comment.
fn parse_token(s: &str, is_key: bool) -> Option<(String, &str)> {
    if let Some(body) = s.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = body.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '\\' => {
                    if let Some((_, n)) = chars.next() {
                        out.push(match n {
                            'n' => '\n',
                            't' => '\t',
                            other => other,
                        });
                    }
                }
                '"' => return Some((out, &body[i + 1..])),
                c => out.push(c),
            }
        }
        None
    } else if is_key {
        let end = s.find('=')?;
        Some((s[..end].trim().to_string(), &s[end..]))
    } else {
        let v = match s.find(" ;") {
            Some(i) => &s[..i],
            None => s,
        };
        Some((v.trim().to_string(), ""))
    }
}

fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = ";; header comment\n[Bottle]\n\"Template\" = \"win10_64\"\nWineArch = win64\n\n[EnvironmentVariables]\n; keep me\n\"CR_GRAPHICS_BACKEND\" = \"dxvk\"\n";

    #[test]
    fn parses_quoted_and_bare_entries() {
        let c = ConfigFile::parse(SAMPLE);
        assert_eq!(c.get("bottle", "template"), Some("win10_64"));
        assert_eq!(c.get("Bottle", "WineArch"), Some("win64"));
        assert_eq!(
            c.get("EnvironmentVariables", "CR_GRAPHICS_BACKEND"),
            Some("dxvk")
        );
        assert_eq!(c.get("Bottle", "Missing"), None);
    }

    #[test]
    fn preserves_comments_and_order_on_roundtrip() {
        let mut c = ConfigFile::parse(SAMPLE);
        c.set("Bottle", "Description", "Games");
        c.set("Bottle", "Template", "win11_64");
        let text = c.to_string();
        assert!(text.starts_with(";; header comment\n[Bottle]\n\"Template\" = \"win11_64\"\n"));
        assert!(text.contains(
            "\"WineArch\" = \"win64\"\n\"Description\" = \"Games\"\n\n[EnvironmentVariables]"
        ));
        assert!(text.contains("; keep me"));
        assert_eq!(ConfigFile::parse(&text), ConfigFile::parse(&text.clone()));
        assert_eq!(
            ConfigFile::parse(&text).get("Bottle", "Description"),
            Some("Games")
        );
    }

    #[test]
    fn creates_sections_and_removes_keys() {
        let mut c = ConfigFile::new();
        c.set("DllOverrides", "d3d11", "n,b");
        assert!(c.has_section("dlloverrides"));
        assert!(c.remove("DllOverrides", "D3D11"));
        assert!(!c.remove("DllOverrides", "d3d11"));
        assert!(c.entries("DllOverrides").is_empty());
    }

    #[test]
    fn escapes_quotes_and_backslashes() {
        let mut c = ConfigFile::new();
        c.set("S", "Path", r#"C:\Program Files\"x""#);
        let back = ConfigFile::parse(&c.to_string());
        assert_eq!(back.get("S", "Path"), Some(r#"C:\Program Files\"x""#));
    }

    #[test]
    fn layered_lookup_prefers_later_layers() {
        let a = ConfigFile::parse("[Defaults]\nTemplate = win10_64\nRuntime = gptk\n");
        let b = ConfigFile::parse("[Defaults]\nRuntime = custom\n");
        let l = LayeredConfig::new(vec![a, b]);
        assert_eq!(l.get("Defaults", "Runtime"), Some("custom"));
        assert_eq!(l.get("Defaults", "Template"), Some("win10_64"));
        assert_eq!(l.entries("Defaults").len(), 2);
    }

    #[test]
    fn expands_variables() {
        let f = |n: &str| (n == "HOME").then(|| "/Users/me".to_string());
        assert_eq!(
            expand_vars("${HOME}/Bottles:$$x:${NOPE}", f),
            "/Users/me/Bottles:$x:"
        );
        assert_eq!(
            expand_vars("plain $ and ${unterminated", f),
            "plain $ and ${unterminated"
        );
    }

    #[test]
    fn bools() {
        assert!(parse_bool("Yes"));
        assert!(parse_bool("1"));
        assert!(!parse_bool("0"));
        assert!(!parse_bool(""));
    }
}
