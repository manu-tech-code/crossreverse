//! CrossTie interop: converts CrossOver's C4P XML (`.tie` catalogues and
//! single `.c4p` files) into crossreverse recipes.
//!
//! crossreverse ships none of CodeWeavers' data. This converter only reads a
//! file the user points it at (for example a `.c4p` downloaded from a
//! compatibility page, or a catalogue they are licensed to use) and writes a
//! `[[recipes]]` bundle into the user's recipe directory. CrossTie files are
//! signed by CodeWeavers; crossreverse cannot check that signature, so every
//! imported recipe is marked `untrusted` and installing it asks first.
//!
//! Mapping (CrossTie element → recipe field):
//! `app@appid` → `crosstie_id`, `name[@lang]` → `name`/`names`,
//! `appprofile/description` → `description`/`descriptions`, `category`,
//! `flag` (component/virtual/nsplugin) → `component`, `bottletemplate` →
//! `template`, `medal` → `medals`, `steamid` → `steam_id`, `downloadurl` →
//! `installer.url`, `downloadpageurl` → `download_page`,
//! `downloadglob`/`installerglob`/`localinstallerglob` → `download_globs`,
//! `cdprofile/cdglob` → `cd_globs`, `installedkeypattern`/
//! `installeddisplaypattern`/`installedfileglob` → `verify`,
//! `installprofile/predependency` → `dependencies`, `postdependency` →
//! `post_dependencies`, `installerenvironment`/`preinstallenvironment` →
//! `installer.env`, `installerdlloverrides` → `installer.dll_overrides`,
//! `installerwinver` → `installer.winver`, `installeroption` →
//! `installer.args`, `pre/postinstallregistry` → `[[registry]]`,
//! `postinstallreboot` → `post_install_reboot`, `installnotes` →
//! `install_notes`, `highlightedapps` (platform Mac) → `featured`. Apps in
//! `revokelist` are skipped.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Error, IoContext, Result};
use crate::recipe::{
    InstallerSpec, Medal, Recipe, RecipeBundle, RegistryStep, VerifySpec, USER_RECIPES_DIR,
};
use crate::xml::{self, Element};

#[derive(Debug, Clone, Default)]
pub struct ImportReport {
    pub recipes: Vec<Recipe>,
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
}

/// Strips HTML tags and collapses whitespace (CrossTie descriptions are
/// HTML fragments).
pub fn plain_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    xml::unescape(&out)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    let s = s.trim_end_matches('-');
    let s: String = s.chars().take(48).collect();
    let s = s.trim_end_matches('-').to_string();
    if s.is_empty() {
        "app".into()
    } else {
        s
    }
}

fn appid_number(appid: &str) -> &str {
    appid.rsplit('.').next().unwrap_or(appid)
}

/// CrossTie `%StartMenu%/x` style paths → Windows paths.
fn windows_path(s: &str) -> String {
    s.trim().replace('/', "\\")
}

/// One `<preinstallregistry>`-style element → `.reg` text.
fn registry_text(el: &Element) -> Option<String> {
    let key = el.text_of("key")?.replace('/', "\\");
    let mut body = format!("[{key}]\n");
    for v in el.all("value") {
        let name = v.text_of("name").unwrap_or_default();
        let data = v.text_of("data").unwrap_or_default();
        let lhs = if name.is_empty() {
            "@".to_string()
        } else {
            format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
        };
        let rhs = if data.starts_with("dword:") || data.starts_with("hex") {
            data
        } else {
            format!("\"{}\"", data.replace('\\', "\\\\").replace('"', "\\\""))
        };
        body.push_str(&format!("{lhs}={rhs}\n"));
    }
    Some(body)
}

fn translations(parent: &Element, tag: &str, html: bool) -> BTreeMap<String, String> {
    parent
        .all(tag)
        .filter_map(|e| {
            let lang = e.attr("lang")?.to_ascii_lowercase();
            let t = if html {
                plain_text(&e.text)
            } else {
                e.text.trim().to_string()
            };
            (!t.is_empty() && lang != "en").then_some((lang, t))
        })
        .collect()
}

fn push_unique(v: &mut Vec<String>, s: String) {
    if !s.is_empty() && !v.iter().any(|x| x.eq_ignore_ascii_case(&s)) {
        v.push(s);
    }
}

/// Converts one `<app>` element. Dependencies are left as CrossTie app ids;
/// [`convert`] maps them to recipe ids afterwards.
fn convert_app(app: &Element, warnings: &mut Vec<String>) -> Option<Recipe> {
    let appid = app.attr("appid")?.to_string();
    let name = app.text_of("name")?;
    let profile = app.first("appprofile");
    let mut r = Recipe {
        id: String::new(),
        name: name.clone(),
        names: translations(app, "name", false),
        crosstie_id: Some(appid.clone()),
        untrusted: true,
        ..Default::default()
    };
    // Prefer an install profile without conditions (`useif`).
    let install = app
        .all("installprofile")
        .find(|p| p.first("useif").is_none() && p.attr("appid").is_none())
        .or_else(|| app.first("installprofile"));
    if let Some(p) = profile {
        r.description = p
            .text_of("description")
            .map(|d| plain_text(&d))
            .unwrap_or_default();
        r.descriptions = translations(p, "description", true);
        r.category = p.text_of("category").unwrap_or_default();
        let flags = p.texts_of("flag");
        r.component = flags
            .iter()
            .any(|f| matches!(f.as_str(), "component" | "virtual" | "nsplugin"));
        if let Some(t) = p.text_of("bottletemplate") {
            match crate::template::find(&t) {
                Ok(tpl) => r.template = Some(tpl.id.to_string()),
                Err(_) => warnings.push(format!("{name}: unknown bottle template '{t}'")),
            }
        }
        r.medals = p
            .all("medal")
            .map(|m| Medal {
                medal: m.text.trim().to_ascii_lowercase(),
                platform: m.attr("platform").unwrap_or("").to_string(),
                version: m.attr("version").unwrap_or("").to_string(),
                reports: m.attr("num").and_then(|n| n.parse().ok()).unwrap_or(0),
                last: m.attr("last").unwrap_or("").to_string(),
            })
            .collect();
        r.steam_id = p
            .text_of("steamid")
            .filter(|s| s.chars().all(|c| c.is_ascii_digit()));
        r.download_page = p.text_of("downloadpageurl");
        for g in p.texts_of("downloadglob") {
            push_unique(&mut r.download_globs, g);
        }
        let verify = VerifySpec {
            key_pattern: p.text_of("installedkeypattern"),
            display_pattern: p.text_of("installeddisplaypattern"),
            files: p
                .texts_of("installedfileglob")
                .iter()
                .map(|f| windows_path(f))
                .collect(),
            native_dlls: Vec::new(),
        };
        if !verify.is_empty() {
            r.verify = Some(verify);
        }
        if let Some(url) = p.text_of("downloadurl") {
            r.installer = Some(InstallerSpec {
                url: Some(url),
                ok_exit_codes: vec![0],
                ..Default::default()
            });
        }
    }
    for cd in app.all("cdprofile").flat_map(|c| c.all("cdglob")) {
        if let Some(g) = cd.text_of("glob") {
            let entry = match cd.text_of("pattern") {
                Some(p) => format!("{g}::{p}"),
                None => g,
            };
            push_unique(&mut r.cd_globs, entry);
        }
    }
    if let Some(p) = install {
        r.dependencies = p.texts_of("predependency");
        r.post_dependencies = p.texts_of("postdependency");
        r.post_install_reboot = p.first("postinstallreboot").is_some();
        r.install_notes = p.text_of("installnotes").map(|n| plain_text(&n));
        for g in p
            .texts_of("installerglob")
            .into_iter()
            .chain(p.texts_of("localinstallerglob"))
        {
            push_unique(&mut r.download_globs, g);
        }
        let mut spec = r.installer.clone().unwrap_or(InstallerSpec {
            ok_exit_codes: vec![0],
            ..Default::default()
        });
        let mut touched = false;
        for env in p
            .all("installerenvironment")
            .chain(p.all("preinstallenvironment"))
        {
            if let (Some(k), Some(v)) = (env.text_of("name"), env.text_of("value")) {
                spec.env.insert(k, v);
                touched = true;
            }
        }
        if let Some(d) = p.text_of("installerdlloverrides") {
            spec.dll_overrides = Some(d);
            touched = true;
        }
        if let Some(w) = p.text_of("installerwinver") {
            spec.winver = Some(w);
            touched = true;
        }
        for o in p.texts_of("installeroption") {
            spec.args.push(o);
            touched = true;
        }
        if touched || r.installer.is_some() {
            r.installer = Some(spec);
        }
        for (tag, when) in [
            ("preinstallregistry", "pre"),
            ("postinstallregistry", "post"),
        ] {
            for el in p.all(tag) {
                if let Some(content) = registry_text(el) {
                    r.registry.push(RegistryStep {
                        when: when.into(),
                        content,
                    });
                }
            }
        }
    }
    Some(r)
}

/// Converts a parsed C4P document. Revoked apps are skipped.
pub fn convert(root: &Element) -> ImportReport {
    let mut report = ImportReport::default();
    if root.name != "c4p" {
        report
            .warnings
            .push(format!("root element is <{}>, expected <c4p>", root.name));
    }
    let revoked: HashSet<&str> = root
        .all("revokelist")
        .flat_map(|r| r.all("revokeapp"))
        .filter_map(|a| a.attr("appid"))
        .collect();
    let featured: HashSet<&str> = root
        .all("highlightedapps")
        .flat_map(|h| h.all("highlightedapp"))
        .filter(|a| {
            a.attr("platform")
                .is_none_or(|p| p.eq_ignore_ascii_case("mac"))
        })
        .filter_map(|a| a.attr("appid"))
        .collect();
    let apps: Vec<&Element> = root
        .all("app")
        .chain(root.all("applications").flat_map(|a| a.all("app")))
        .collect();

    let mut used: HashSet<String> = HashSet::new();
    let mut id_of: HashMap<String, String> = HashMap::new();
    for app in apps {
        let appid = app.attr("appid").unwrap_or("");
        if revoked.contains(appid) {
            report.skipped.push(format!("{appid} (revoked)"));
            continue;
        }
        let Some(mut r) = convert_app(app, &mut report.warnings) else {
            report.skipped.push(format!("{appid} (no app id or name)"));
            continue;
        };
        let mut id = slug(&r.name);
        if !used.insert(id.clone()) {
            id = format!("{id}-{}", appid_number(appid));
            used.insert(id.clone());
        }
        r.id = id.clone();
        r.featured = featured.contains(appid);
        id_of.insert(appid.to_string(), id);
        report.recipes.push(r);
    }
    // Map dependency app ids to recipe ids; drop ones that are not in the file.
    for r in &mut report.recipes {
        for (list, kind) in [
            (&mut r.dependencies, "dependency"),
            (&mut r.post_dependencies, "post-dependency"),
        ] {
            let mut mapped = Vec::new();
            for d in list.drain(..) {
                match id_of.get(&d) {
                    Some(id) if *id != r.id => mapped.push(id.clone()),
                    Some(_) => {}
                    None => report
                        .warnings
                        .push(format!("{}: {kind} {d} is not in this file; dropped", r.id)),
                }
            }
            *list = mapped;
        }
    }
    // Keep only recipes that validate.
    let mut ok = Vec::with_capacity(report.recipes.len());
    for mut r in report.recipes.drain(..) {
        r.source = "crosstie".into();
        match r.validate() {
            Ok(()) => ok.push(r),
            Err(e) => report.skipped.push(e.to_string()),
        }
    }
    report.recipes = ok;
    report
}

/// Reads and converts a `.tie`/`.c4p` file.
pub fn import_file(path: &Path) -> Result<ImportReport> {
    let bytes = fs::read(path).at(path)?;
    let text = String::from_utf8_lossy(&bytes);
    let root = xml::parse(&text)?;
    Ok(convert(&root))
}

/// Writes converted recipes as `<user_dir>/recipes/<name>.toml` and
/// returns the file. `trusted` clears the `untrusted` mark.
pub fn save_bundle(
    user_dir: &Path,
    name: &str,
    recipes: &[Recipe],
    trusted: bool,
) -> Result<PathBuf> {
    let dir = user_dir.join(USER_RECIPES_DIR);
    fs::create_dir_all(&dir).at(&dir)?;
    let file = dir.join(format!("{}.toml", slug(name)));
    let bundle = RecipeBundle {
        featured: vec![],
        recipes: recipes
            .iter()
            .cloned()
            .map(|mut r| {
                if trusted {
                    r.untrusted = false;
                }
                r
            })
            .collect(),
    };
    let text = toml::to_string(&bundle)
        .map_err(|e| Error::Unsupported(format!("cannot write recipes: {e}")))?;
    let tmp = file.with_extension("toml.tmp");
    fs::write(
        &tmp,
        format!("# Converted by `crossreverse recipes import`; edit freely.\n{text}"),
    )
    .at(&tmp)?;
    fs::rename(&tmp, &file).at(&file)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<c4p>
  <highlightedapps>
    <highlightedapp appid="com.example.c4.1" platform="Mac"/>
    <highlightedapp appid="com.example.c4.2" platform="Linux"/>
  </highlightedapps>
  <revokelist><revokeapp appid="com.example.c4.9"/></revokelist>
  <applications>
    <app appid="com.example.c4.1" timestamp="x">
      <name>Great &amp; Game</name>
      <name lang="de">Tolles Spiel</name>
      <appprofile>
        <description>&lt;p&gt;Fun   game&lt;/p&gt;</description>
        <medal rating="5" platform="Mac" version="25.0.0" num="3" last="2025-01-01">gold</medal>
        <category>Games/Action Games</category>
        <flag>application</flag>
        <installedkeypattern>GreatGame_is1</installedkeypattern>
        <installedfileglob>%ProgramFiles%/Great/game.exe</installedfileglob>
        <bottletemplate>win7_64</bottletemplate>
        <downloadglob>great_setup*.exe</downloadglob>
        <downloadurl>https://example.com/great_setup.exe</downloadurl>
        <steamid>1234</steamid>
      </appprofile>
      <installprofile>
        <predependency>com.example.c4.2</predependency>
        <predependency>com.example.c4.404</predependency>
        <installerdlloverrides>wininet=b</installerdlloverrides>
        <installerwinver>winxp</installerwinver>
        <installerenvironment><name>A</name><value>1</value></installerenvironment>
        <preinstallregistry>
          <key>HKEY_CURRENT_USER\Software\Wine\DllOverrides</key>
          <value><name>x.exe</name><data>native, builtin</data></value>
        </preinstallregistry>
        <postinstallreboot/>
      </installprofile>
      <cdprofile><cdglob><glob>autorun.inf</glob><pattern>Great</pattern></cdglob></cdprofile>
    </app>
    <app appid="com.example.c4.2" timestamp="x">
      <name>Runtime Thing</name>
      <appprofile><flag>component</flag><bottletemplate>win98</bottletemplate></appprofile>
    </app>
    <app appid="com.example.c4.3" timestamp="x">
      <name>Runtime Thing</name>
      <appprofile><flag>virtual</flag></appprofile>
    </app>
    <app appid="com.example.c4.9" timestamp="x"><name>Revoked</name></app>
  </applications>
</c4p>"#;

    #[test]
    fn converts_profiles_dependencies_and_metadata() {
        let rep = convert(&xml::parse(SAMPLE).unwrap());
        assert_eq!(rep.recipes.len(), 3, "{:?}", rep.skipped);
        assert!(rep.skipped.iter().any(|s| s.contains("revoked")));
        let g = rep.recipes.iter().find(|r| r.id == "great-game").unwrap();
        assert_eq!(g.names["de"], "Tolles Spiel");
        assert_eq!(g.description, "Fun game");
        assert_eq!(g.template.as_deref(), Some("win7_64"));
        assert!(g.featured && g.untrusted && g.post_install_reboot);
        assert_eq!(g.dependencies, ["runtime-thing"]);
        assert!(rep.warnings.iter().any(|w| w.contains("c4.404")));
        let i = g.installer.as_ref().unwrap();
        assert_eq!(
            i.url.as_deref(),
            Some("https://example.com/great_setup.exe")
        );
        assert_eq!(i.dll_overrides.as_deref(), Some("wininet=b"));
        assert_eq!(i.winver.as_deref(), Some("winxp"));
        assert_eq!(i.env["A"], "1");
        assert!(g.registry[0]
            .content
            .contains("\"x.exe\"=\"native, builtin\""));
        assert!(g.registry[0]
            .content
            .starts_with("[HKEY_CURRENT_USER\\Software"));
        let v = g.verify.as_ref().unwrap();
        assert_eq!(v.key_pattern.as_deref(), Some("GreatGame_is1"));
        assert_eq!(v.files, ["%ProgramFiles%\\Great\\game.exe"]);
        assert_eq!(g.download_globs, ["great_setup*.exe"]);
        assert_eq!(g.cd_globs, ["autorun.inf::Great"]);
        assert_eq!(g.medals[0].medal, "gold");
        assert_eq!(g.steam_id.as_deref(), Some("1234"));
        assert!(!g.is_steam_game());
        // Name clash gets the app number.
        assert!(rep.recipes.iter().any(|r| r.id == "runtime-thing-3"));
        assert!(rep.recipes.iter().filter(|r| r.component).count() == 2);
    }

    #[test]
    fn saved_bundles_load_into_the_catalog() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("sample.c4p");
        fs::write(&src, SAMPLE).unwrap();
        let rep = import_file(&src).unwrap();
        let file = save_bundle(t.path(), "My Import", &rep.recipes, false).unwrap();
        assert!(file.ends_with("recipes/my-import.toml"));
        let c = crate::recipe::Catalog::load(t.path());
        assert!(c.warnings.is_empty(), "{:?}", c.warnings);
        let g = c.get("great-game").unwrap();
        assert!(g.untrusted);
        assert_eq!(
            c.by_crosstie_id("com.example.c4.1").unwrap().id,
            "great-game"
        );
        let order: Vec<_> = c
            .resolve("great-game")
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(order, ["runtime-thing", "great-game"]);
        assert!(c.featured().iter().any(|r| r.id == "great-game"));
    }

    #[test]
    fn helpers() {
        assert_eq!(plain_text("<p>a&amp;b</p>\n <b>c</b>"), "a&b c");
        assert_eq!(slug("  Ünïcode -- Game: 2! "), "n-code-game-2");
        assert_eq!(slug("???"), "app");
    }
}
