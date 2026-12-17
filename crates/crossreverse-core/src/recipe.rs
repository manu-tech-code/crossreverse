//! Install recipes and the recipe catalogue.
//!
//! The CrossOver counterpart is a "CrossTie": signed C4P XML with an app
//! profile (category, bottle template, dependencies, associations) and an
//! install profile (download URL/glob, installer env, DLL overrides,
//! registry, shortcuts). crossreverse keeps that *structure* in its own open
//! TOML format. It ships its own small catalogue and does not use
//! CodeWeavers' data.
//!
//! ```toml
//! id = "example"
//! name = "Example App"
//! category = "Productivity"
//! template = "win10_64"
//! dependencies = ["vcrun2022"]
//! graphics = "auto"
//! winver = "win10"
//! env = { KEY = "value" }            # stored in the bottle
//! dll_overrides = { mshtml = "d" }   # stored in the bottle
//! [installer]
//! url = "https://example.com/setup.exe"
//! sha256 = "…"                       # strongly recommended
//! kind = "exe"                       # exe | msi | zip
//! args = ["/S"]
//! ok_exit_codes = [0, 3010]          # compared by low 8 bits under Wine
//! [[registry]]
//! when = "post"                      # pre | post
//! content = '''
//! [HKEY_CURRENT_USER\Software\Example]
//! "Setting"="1"
//! '''
//! [[launchers]]
//! name = "Example"
//! exe = 'C:\Program Files\Example\example.exe'
//! [[compat]]                         # rules installed into the bottle
//! id = "example"
//! exe = "example.exe"
//! graphics = "dxvk"
//! [[run]]                            # commands run after the installer
//! program = 'C:\windows\temp\dx\DXSETUP.exe'
//! args = ["/silent"]
//! [verify]                           # post-install check (Uninstall keys)
//! key_pattern = "Example*"
//! display_pattern = "Example App*"
//! files = ['C:\Program Files\Example\example.exe']
//! native_dlls = ['C:\windows\system32\d3dx9_43.dll'] # not Wine's own
//! ```
//!
//! Also: `download_globs`/`cd_globs` (installer auto-detection),
//! `post_install_reboot`, `steam_id` (install through Steam), `featured`,
//! `min_version` (oldest crossreverse that can use the recipe), localized
//! `names`/`descriptions`, and `[[medals]]` compatibility reports. A file may
//! hold one recipe or a bundle: `[[recipes]]` tables (feeds, CrossTie
//! imports).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::compat::CompatRule;
use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum InstallerKind {
    #[default]
    Exe,
    Msi,
    Zip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct InstallerSpec {
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    /// File name to save the download as (default: last URL segment).
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default)]
    pub kind: InstallerKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// For `zip`: Windows directory to extract into.
    #[serde(default)]
    pub extract_to: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// WINEDLLOVERRIDES used only while the installer runs.
    #[serde(default)]
    pub dll_overrides: Option<String>,
    /// Windows version used only while the installer runs.
    #[serde(default)]
    pub winver: Option<String>,
    #[serde(default = "default_ok_codes")]
    pub ok_exit_codes: Vec<i32>,
}

pub(crate) fn is_false(b: &bool) -> bool {
    !*b
}

fn default_ok_codes() -> Vec<i32> {
    vec![0]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryStep {
    #[serde(default = "default_when")]
    pub when: String,
    pub content: String,
}

fn default_when() -> String {
    "post".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeLauncher {
    pub name: String,
    pub exe: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
}

/// A compatibility report ("medal") for one product version and platform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Medal {
    /// platinum, gold, silver, bronze, knownnottowork or untested (CrossTie
    /// prefixes community-only results with "un", e.g. "unsilver").
    pub medal: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub platform: String,
    /// Version of the compatibility layer the report is for.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    #[serde(default)]
    pub reports: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last: String,
}

/// How to confirm an installer really installed the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct VerifySpec {
    /// Glob on the `...\\CurrentVersion\\Uninstall\\<key>` key name.
    #[serde(default)]
    pub key_pattern: Option<String>,
    /// Glob on the Uninstall entry's `DisplayName`.
    #[serde(default)]
    pub display_pattern: Option<String>,
    /// Windows paths (globs allowed in the file name) that must exist.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// DLLs that must have come from the installer: present, and not the
    /// builtin or placeholder DLL Wine puts in every bottle. Paths under
    /// `windows\syswow64` are not checked in 32-bit bottles.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub native_dlls: Vec<String>,
}

impl VerifySpec {
    pub fn is_empty(&self) -> bool {
        self.key_pattern.is_none()
            && self.display_pattern.is_none()
            && self.files.is_empty()
            && self.native_dlls.is_empty()
    }
}

/// A program run inside the bottle after the installer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStep {
    pub program: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default = "default_ok_codes")]
    pub ok_exit_codes: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Recipe {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub category: String,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    /// Bottle template for a new bottle (default: the user's default).
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
    /// Installed after the main app (CrossTie `postdependency`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub post_dependencies: Vec<String>,
    /// A dependency-only package hidden from the main list (e.g. runtimes).
    #[serde(default, skip_serializing_if = "crate::recipe::is_false")]
    pub component: bool,
    #[serde(default)]
    pub graphics: Option<String>,
    #[serde(default)]
    pub sync: Option<String>,
    #[serde(default)]
    pub winver: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// DLLs in `system32`/`syswow64` for which Wine's own copy is moved
    /// aside while the installer runs. Microsoft's installers skip files
    /// that look newer than theirs, as some of Wine's do. A copy the
    /// installer does not replace is put back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replace_builtin: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dll_overrides: BTreeMap<String, String>,
    #[serde(default)]
    pub installer: Option<InstallerSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub registry: Vec<RegistryStep>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub launchers: Vec<RecipeLauncher>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compat: Vec<CompatRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub run: Vec<RunStep>,
    #[serde(default)]
    pub verify: Option<VerifySpec>,
    /// Restart the bottle (`wineboot -r`) after installing.
    #[serde(default, skip_serializing_if = "crate::recipe::is_false")]
    pub post_install_reboot: bool,
    /// File-name globs that identify this app's installer in ~/Downloads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub download_globs: Vec<String>,
    /// Globs (relative to the disc root) that identify the app's CD/DVD.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cd_globs: Vec<String>,
    /// Page where the user downloads the installer by hand.
    #[serde(default)]
    pub download_page: Option<String>,
    /// Steam app id: installed through Steam (`steam://install/<id>`).
    #[serde(default)]
    pub steam_id: Option<String>,
    /// Shown in the "featured" list.
    #[serde(default, skip_serializing_if = "crate::recipe::is_false")]
    pub featured: bool,
    /// Oldest crossreverse version that can use this recipe.
    #[serde(default)]
    pub min_version: Option<String>,
    #[serde(default)]
    pub install_notes: Option<String>,
    /// Translations: language code (e.g. "de", "pt-br") → text.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub names: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub descriptions: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub medals: Vec<Medal>,
    /// Original CrossTie app id for imported recipes.
    #[serde(default)]
    pub crosstie_id: Option<String>,
    /// Imported from a third-party file: ask before installing.
    #[serde(default, skip_serializing_if = "crate::recipe::is_false")]
    pub untrusted: bool,
    /// Where the recipe came from (not part of the file).
    #[serde(skip)]
    pub source: String,
}

/// A bundle file: `[[recipes]]` tables.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecipeBundle {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub featured: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recipes: Vec<Recipe>,
}

impl Recipe {
    pub fn parse(text: &str, source: &str) -> Result<Self> {
        let mut r: Recipe = toml::from_str(text)
            .map_err(|e| Error::Unsupported(format!("invalid recipe {source}: {e}")))?;
        r.source = source.to_string();
        r.validate()?;
        Ok(r)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).map_err(|e| Error::Io {
            path: path.to_path_buf(),
            source: e,
        })?;
        Self::parse(&text, &path.display().to_string())
    }

    /// Parses a single recipe or a `[[recipes]]` bundle. Invalid recipes in
    /// a bundle are reported in the error list; the rest are kept.
    pub fn parse_many(text: &str, source: &str) -> Result<(Vec<Recipe>, Vec<String>)> {
        let value: toml::Value = toml::from_str(text)
            .map_err(|e| Error::Unsupported(format!("invalid recipe {source}: {e}")))?;
        let Some(list) = value.get("recipes").and_then(|v| v.as_array()) else {
            return Ok((vec![Self::parse(text, source)?], vec![]));
        };
        let featured: Vec<String> = value
            .get("featured")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let mut out = Vec::with_capacity(list.len());
        let mut errors = Vec::new();
        for item in list {
            let parsed: std::result::Result<Recipe, _> = item.clone().try_into();
            match parsed {
                Ok(mut r) => {
                    r.source = source.to_string();
                    if featured.iter().any(|f| f.eq_ignore_ascii_case(&r.id)) {
                        r.featured = true;
                    }
                    match r.validate() {
                        Ok(()) => out.push(r),
                        Err(e) => errors.push(e.to_string()),
                    }
                }
                Err(e) => errors.push(format!("invalid recipe in {source}: {e}")),
            }
        }
        Ok((out, errors))
    }

    /// The name in `lang` ("de", "pt-br"; falls back to the base language,
    /// then the untranslated name).
    pub fn display_name(&self, lang: &str) -> &str {
        localized(&self.names, lang).unwrap_or(&self.name)
    }

    pub fn display_description(&self, lang: &str) -> &str {
        localized(&self.descriptions, lang).unwrap_or(&self.description)
    }

    /// Whether this recipe installs through Steam rather than an installer.
    pub fn is_steam_game(&self) -> bool {
        self.steam_id.is_some() && self.installer.as_ref().is_none_or(|i| i.url.is_none())
    }

    pub fn validate(&self) -> Result<()> {
        let bad = |m: String| Err(Error::Unsupported(format!("recipe '{}': {m}", self.id)));
        if self.id.is_empty()
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        {
            return bad("id must be letters, digits, '-', '_' or '.'".into());
        }
        if let Some(g) = &self.graphics {
            if g != "auto" {
                g.parse::<crate::graphics::GraphicsBackend>()?;
            }
        }
        if let Some(t) = &self.template {
            crate::template::find(t)?;
        }
        for step in &self.registry {
            if step.when != "pre" && step.when != "post" {
                return bad(format!(
                    "registry step 'when' must be pre or post, not '{}'",
                    step.when
                ));
            }
        }
        if let Some(i) = &self.installer {
            if i.kind == InstallerKind::Zip && i.extract_to.is_none() {
                return bad("zip installers need extract_to".into());
            }
            if let Some(h) = &i.sha256 {
                if h.len() != 64 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
                    return bad("sha256 must be 64 hex characters".into());
                }
            }
        }
        for c in &self.compat {
            c.validate()?;
        }
        if let Some(min) = &self.min_version {
            if crate::update::version_newer(min, crate::update::CURRENT_VERSION) {
                return bad(format!(
                    "needs crossreverse {min} or later (this is {})",
                    crate::update::CURRENT_VERSION
                ));
            }
        }
        if let Some(s) = &self.steam_id {
            if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit()) {
                return bad("steam_id must be a number".into());
            }
        }
        Ok(())
    }
}

fn localized<'a>(map: &'a BTreeMap<String, String>, lang: &str) -> Option<&'a str> {
    let lang = lang.to_ascii_lowercase().replace('_', "-");
    map.get(&lang)
        .or_else(|| lang.split('-').next().and_then(|base| map.get(base)))
        .map(String::as_str)
        .filter(|s| !s.is_empty())
}

/// Recipes shipped with crossreverse.
const BUILTIN: &[(&str, &str)] = &[
    ("vcrun2022.toml", include_str!("../recipes/vcrun2022.toml")),
    (
        "vcrun2022-x86.toml",
        include_str!("../recipes/vcrun2022-x86.toml"),
    ),
    ("dotnet40.toml", include_str!("../recipes/dotnet40.toml")),
    ("dotnet48.toml", include_str!("../recipes/dotnet48.toml")),
    ("steam.toml", include_str!("../recipes/steam.toml")),
    ("7zip.toml", include_str!("../recipes/7zip.toml")),
    (
        "notepadplusplus.toml",
        include_str!("../recipes/notepadplusplus.toml"),
    ),
    ("directx9.toml", include_str!("../recipes/directx9.toml")),
    ("vcrun2008.toml", include_str!("../recipes/vcrun2008.toml")),
    ("vcrun2010.toml", include_str!("../recipes/vcrun2010.toml")),
    ("vcrun2015.toml", include_str!("../recipes/vcrun2015.toml")),
    ("vcrun2019.toml", include_str!("../recipes/vcrun2019.toml")),
    ("xna40.toml", include_str!("../recipes/xna40.toml")),
    (
        "vcrun2008-x64.toml",
        include_str!("../recipes/vcrun2008-x64.toml"),
    ),
    (
        "vcrun2010-x64.toml",
        include_str!("../recipes/vcrun2010-x64.toml"),
    ),
    ("openal.toml", include_str!("../recipes/openal.toml")),
    ("corefonts.toml", include_str!("../recipes/corefonts.toml")),
];

pub const USER_RECIPES_DIR: &str = "recipes";

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    recipes: Vec<Recipe>,
    pub warnings: Vec<String>,
}

impl Catalog {
    /// Built-ins, then `<user_dir>/recipes/*.toml` (same id replaces).
    pub fn load(user_dir: &Path) -> Self {
        let mut c = Catalog::default();
        for (name, text) in BUILTIN {
            let (rs, errs) = Recipe::parse_many(text, &format!("built-in:{name}"))
                .expect("built-in recipes are valid");
            assert!(errs.is_empty(), "built-in recipe errors: {errs:?}");
            c.extend(rs);
        }
        if let Ok(rd) = fs::read_dir(user_dir.join(USER_RECIPES_DIR)) {
            let mut files: Vec<PathBuf> = rd
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                .collect();
            files.sort();
            for f in files {
                let text = match fs::read_to_string(&f) {
                    Ok(t) => t,
                    Err(e) => {
                        c.warnings.push(format!("{}: {e}", f.display()));
                        continue;
                    }
                };
                match Recipe::parse_many(&text, &f.display().to_string()) {
                    Ok((rs, errs)) => {
                        c.extend(rs);
                        if !errs.is_empty() {
                            c.warnings.push(format!(
                                "{}: {} recipe(s) skipped; first: {}",
                                f.display(),
                                errs.len(),
                                errs[0]
                            ));
                        }
                    }
                    Err(e) => c.warnings.push(e.to_string()),
                }
            }
        }
        c
    }

    pub fn insert(&mut self, r: Recipe) {
        self.extend(std::iter::once(r));
    }

    /// Adds many recipes at once (same id replaces), sorting once.
    pub fn extend(&mut self, rs: impl IntoIterator<Item = Recipe>) {
        for r in rs {
            if let Some(slot) = self
                .recipes
                .iter_mut()
                .find(|x| x.id.eq_ignore_ascii_case(&r.id))
            {
                *slot = r;
            } else {
                self.recipes.push(r);
            }
        }
        self.recipes.sort_by_key(|a| a.name.to_lowercase());
    }

    /// Featured (highlighted) apps.
    pub fn featured(&self) -> Vec<&Recipe> {
        self.recipes.iter().filter(|r| r.featured).collect()
    }

    /// Looks a recipe up by its CrossTie app id.
    pub fn by_crosstie_id(&self, appid: &str) -> Option<&Recipe> {
        self.recipes
            .iter()
            .find(|r| r.crosstie_id.as_deref() == Some(appid))
    }

    pub fn all(&self) -> &[Recipe] {
        &self.recipes
    }

    pub fn get(&self, id: &str) -> Option<&Recipe> {
        self.recipes.iter().find(|r| r.id.eq_ignore_ascii_case(id))
    }

    /// Case-insensitive match on id, name, category and description.
    pub fn search(&self, q: &str) -> Vec<&Recipe> {
        let q = q.to_lowercase();
        self.recipes
            .iter()
            .filter(|r| {
                [&r.id, &r.name, &r.category, &r.description]
                    .iter()
                    .any(|f| f.to_lowercase().contains(&q))
                    || r.names.values().any(|n| n.to_lowercase().contains(&q))
                    || r.steam_id.as_deref() == Some(q.as_str())
            })
            .collect()
    }

    /// `id` and its dependencies, dependencies first; errors on unknown ids
    /// and cycles.
    pub fn resolve(&self, id: &str) -> Result<Vec<Recipe>> {
        fn visit(
            c: &Catalog,
            id: &str,
            stack: &mut Vec<String>,
            out: &mut Vec<Recipe>,
        ) -> Result<()> {
            if out.iter().any(|r| r.id.eq_ignore_ascii_case(id)) {
                return Ok(());
            }
            if stack.iter().any(|s| s.eq_ignore_ascii_case(id)) {
                stack.push(id.to_string());
                return Err(Error::Unsupported(format!(
                    "dependency cycle: {}",
                    stack.join(" -> ")
                )));
            }
            let r = c
                .get(id)
                .ok_or_else(|| Error::Unsupported(format!("unknown recipe '{id}'")))?;
            stack.push(r.id.clone());
            for d in &r.dependencies {
                visit(c, d, stack, out)?;
            }
            stack.pop();
            out.push(r.clone());
            Ok(())
        }
        let mut out = Vec::new();
        visit(self, id, &mut Vec::new(), &mut out)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(id: &str, deps: &[&str]) -> Recipe {
        let deps = deps
            .iter()
            .map(|d| format!("\"{d}\""))
            .collect::<Vec<_>>()
            .join(",");
        Recipe::parse(
            &format!("id = \"{id}\"\nname = \"{id}\"\ndependencies = [{deps}]\n"),
            "test",
        )
        .unwrap()
    }

    #[test]
    fn builtins_parse_and_resolve() {
        let t = tempfile::tempdir().unwrap();
        let c = Catalog::load(t.path());
        assert!(c.warnings.is_empty());
        assert!(c.get("steam").is_some());
        assert_eq!(c.resolve("corefonts").unwrap().len(), 12);
        assert_eq!(c.get("directx9").unwrap().run.len(), 1);
        assert_eq!(c.resolve("xna40").unwrap().last().unwrap().id, "xna40");
        let order = c.resolve("dotnet48").unwrap();
        assert_eq!(order.last().unwrap().id, "dotnet48");
        // 4.0 comes first: it supplies the native mscoree.dll 4.8 needs.
        let ids: Vec<_> = order.iter().map(|r| r.id.as_str()).collect();
        let pos = |id: &str| ids.iter().position(|i| *i == id).unwrap();
        assert!(pos("dotnet40") < pos("dotnet48"), "{ids:?}");
        assert!(!c.search("text editor").is_empty() || !c.search("notepad").is_empty());
    }

    /// The settings behind the fixes for real Wine failures; see each recipe.
    #[test]
    fn runtime_recipes_report_success_and_failure() {
        let t = tempfile::tempdir().unwrap();
        let c = Catalog::load(t.path());
        for r in c.resolve("corefonts").unwrap() {
            if r.id == "corefonts" {
                continue;
            }
            assert!(r.verify.is_some_and(|v| v.files.len() == 1), "{}", r.id);
        }
        for id in ["dotnet40", "dotnet48", "xna40", "directx9"] {
            assert!(c.get(id).unwrap().verify.is_some(), "{id}");
        }
        let recipe = c.get("dotnet48").unwrap();
        // Wine's own mscoree.dll must not count as an installed runtime.
        assert!(!recipe.verify.as_ref().unwrap().native_dlls.is_empty());
        let dotnet = recipe.installer.as_ref().unwrap();
        assert_eq!(dotnet.winver.as_deref(), Some("win7"));
        assert_eq!(c.get("directx9").unwrap().run[0].ok_exit_codes, [0, -9]);
    }

    #[test]
    fn resolves_dependencies_in_order_and_detects_cycles() {
        let mut c = Catalog::default();
        c.insert(r("app", &["b", "a"]));
        c.insert(r("a", &[]));
        c.insert(r("b", &["a"]));
        let ids: Vec<_> = c
            .resolve("app")
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, ["a", "b", "app"]);
        c.insert(r("a", &["app"]));
        let e = c.resolve("app").unwrap_err().to_string();
        assert!(e.contains("cycle"), "{e}");
        c.insert(r("x", &["missing"]));
        assert!(c
            .resolve("x")
            .unwrap_err()
            .to_string()
            .contains("unknown recipe 'missing'"));
    }

    #[test]
    fn validation_and_user_overrides() {
        assert!(Recipe::parse("id = \"bad id\"\nname = \"x\"\n", "t").is_err());
        assert!(Recipe::parse("id = \"x\"\nname = \"x\"\ngraphics = \"glide\"\n", "t").is_err());
        assert!(Recipe::parse(
            "id = \"x\"\nname = \"x\"\n[installer]\nkind = \"zip\"\n",
            "t"
        )
        .is_err());
        assert!(Recipe::parse(
            "id = \"x\"\nname = \"x\"\n[installer]\nsha256 = \"abc\"\n",
            "t"
        )
        .is_err());
        assert!(Recipe::parse(
            "id = \"x\"\nname = \"x\"\n[[registry]]\nwhen = \"later\"\ncontent = \"\"\n",
            "t"
        )
        .is_err());
        let t = tempfile::tempdir().unwrap();
        fs::create_dir_all(t.path().join(USER_RECIPES_DIR)).unwrap();
        fs::write(
            t.path().join("recipes/steam.toml"),
            "id = \"steam\"\nname = \"My Steam\"\n",
        )
        .unwrap();
        fs::write(t.path().join("recipes/broken.toml"), "id = ").unwrap();
        let c = Catalog::load(t.path());
        assert_eq!(c.get("steam").unwrap().name, "My Steam");
        assert_eq!(c.warnings.len(), 1);
    }

    #[test]
    fn bundles_translations_and_version_guard() {
        let text = r#"
featured = ["b"]
[[recipes]]
id = "a"
name = "Alpha"
names = { de = "Alpha DE", "pt-br" = "Alfa" }
steam_id = "220"
[[recipes]]
id = "b"
name = "Beta"
[[recipes]]
id = "c"
name = "Future"
min_version = "999.0"
[[recipes]]
id = "bad id"
name = "x"
"#;
        let (rs, errs) = Recipe::parse_many(text, "bundle").unwrap();
        assert_eq!(rs.len(), 2);
        assert_eq!(errs.len(), 2);
        assert!(errs.iter().any(|e| e.contains("needs crossreverse 999.0")));
        let a = &rs[0];
        assert_eq!(a.display_name("de_DE"), "Alpha DE");
        assert_eq!(a.display_name("pt-BR"), "Alfa");
        assert_eq!(a.display_name("fr"), "Alpha");
        assert!(a.is_steam_game());
        assert!(rs[1].featured);
        let mut c = Catalog::default();
        c.extend(rs);
        assert_eq!(c.featured().len(), 1);
        assert_eq!(c.search("alfa").len(), 1);
        assert_eq!(c.search("220").len(), 1);
        // A single-recipe file still parses through parse_many.
        let (one, _) = Recipe::parse_many("id = \"x\"\nname = \"X\"\n", "t").unwrap();
        assert_eq!(one[0].id, "x");
    }
}
