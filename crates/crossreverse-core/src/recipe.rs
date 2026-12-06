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
//! ok_exit_codes = [0, 3010]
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
//! ```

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
    #[serde(default)]
    pub args: Vec<String>,
    /// For `zip`: Windows directory to extract into.
    #[serde(default)]
    pub extract_to: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// WINEDLLOVERRIDES used only while the installer runs.
    #[serde(default)]
    pub dll_overrides: Option<String>,
    #[serde(default = "default_ok_codes")]
    pub ok_exit_codes: Vec<i32>,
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
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipe {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    /// Bottle template for a new bottle (default: the user's default).
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    /// A dependency-only package hidden from the main list (e.g. runtimes).
    #[serde(default)]
    pub component: bool,
    #[serde(default)]
    pub graphics: Option<String>,
    #[serde(default)]
    pub sync: Option<String>,
    #[serde(default)]
    pub winver: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub dll_overrides: BTreeMap<String, String>,
    #[serde(default)]
    pub installer: Option<InstallerSpec>,
    #[serde(default)]
    pub registry: Vec<RegistryStep>,
    #[serde(default)]
    pub launchers: Vec<RecipeLauncher>,
    #[serde(default)]
    pub compat: Vec<CompatRule>,
    /// Where the recipe came from (not part of the file).
    #[serde(skip)]
    pub source: String,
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
        Ok(())
    }
}

/// Recipes shipped with crossreverse.
const BUILTIN: &[(&str, &str)] = &[
    ("vcrun2022.toml", include_str!("../recipes/vcrun2022.toml")),
    (
        "vcrun2022-x86.toml",
        include_str!("../recipes/vcrun2022-x86.toml"),
    ),
    ("dotnet48.toml", include_str!("../recipes/dotnet48.toml")),
    ("steam.toml", include_str!("../recipes/steam.toml")),
    ("7zip.toml", include_str!("../recipes/7zip.toml")),
    (
        "notepadplusplus.toml",
        include_str!("../recipes/notepadplusplus.toml"),
    ),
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
            c.insert(
                Recipe::parse(text, &format!("built-in:{name}"))
                    .expect("built-in recipes are valid"),
            );
        }
        if let Ok(rd) = fs::read_dir(user_dir.join(USER_RECIPES_DIR)) {
            let mut files: Vec<PathBuf> = rd
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                .collect();
            files.sort();
            for f in files {
                match Recipe::load(&f) {
                    Ok(r) => c.insert(r),
                    Err(e) => c.warnings.push(e.to_string()),
                }
            }
        }
        c
    }

    pub fn insert(&mut self, r: Recipe) {
        self.recipes.retain(|x| x.id != r.id);
        self.recipes.push(r);
        self.recipes.sort_by_key(|a| a.name.to_lowercase());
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
        let order = c.resolve("dotnet48").unwrap();
        assert_eq!(order.last().unwrap().id, "dotnet48");
        assert!(!c.search("text editor").is_empty() || !c.search("notepad").is_empty());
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
}
