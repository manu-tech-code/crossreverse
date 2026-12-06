//! Finds and manages bottles on disk.
//!
//! Like CrossOver: bottles live in one or more root directories, a directory
//! is a bottle iff it contains `system.reg`, and the default bottle is a
//! `default` symlink inside the first root. The bottle's name is its
//! directory name; there is no central database.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use crate::bottle::{Bottle, BOTTLE_MARKER};
use crate::error::{Error, IoContext, Result};

pub const DEFAULT_LINK: &str = "default";

#[derive(Debug, Clone)]
pub struct BottleStore {
    roots: Vec<PathBuf>,
}

impl BottleStore {
    /// `roots[0]` is where new bottles and the `default` link go.
    pub fn new(roots: Vec<PathBuf>) -> Self {
        assert!(!roots.is_empty(), "at least one bottle root is required");
        BottleStore { roots }
    }

    pub fn primary_root(&self) -> &Path {
        &self.roots[0]
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    pub fn validate_name(name: &str) -> Result<()> {
        let bad = |reason| Err(Error::InvalidBottleName { name: name.to_string(), reason });
        if name.is_empty() {
            return bad("empty");
        }
        if name.len() > 128 {
            return bad("longer than 128 bytes");
        }
        if name.contains('/') || name.contains('\0') {
            return bad("contains '/'");
        }
        if name.starts_with('.') {
            return bad("starts with '.'");
        }
        if name.eq_ignore_ascii_case(DEFAULT_LINK) {
            return bad("'default' is reserved");
        }
        Ok(())
    }

    /// All bottles across roots; the first root wins on name clashes.
    pub fn list(&self) -> Result<Vec<Bottle>> {
        let mut out: Vec<Bottle> = Vec::new();
        for root in &self.roots {
            let entries = match fs::read_dir(root) {
                Ok(e) => e,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(Error::Io { path: root.clone(), source: e }),
            };
            for entry in entries {
                let entry = entry.at(root)?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == DEFAULT_LINK || name.starts_with('.') {
                    continue;
                }
                let path = entry.path();
                if path.join(BOTTLE_MARKER).is_file() && !out.iter().any(|b| b.name == name) {
                    out.push(Bottle::open(&name, &path)?);
                }
            }
        }
        out.sort_by_key(|b| b.name.to_lowercase());
        Ok(out)
    }

    fn locate(&self, name: &str) -> Option<PathBuf> {
        self.roots.iter().map(|r| r.join(name)).find(|p| p.join(BOTTLE_MARKER).is_file())
    }

    /// Opens a bottle by name; `"default"` (or `None`) follows the default link.
    pub fn open(&self, name: Option<&str>) -> Result<Bottle> {
        let name = match name {
            None => self.default_name()?.ok_or(Error::NoDefaultBottle)?,
            Some(n) if n == DEFAULT_LINK => self.default_name()?.ok_or(Error::NoDefaultBottle)?,
            Some(n) => n.to_string(),
        };
        let path = self.locate(&name).ok_or_else(|| Error::BottleNotFound(name.clone()))?;
        Bottle::open(&name, &path)
    }

    pub fn exists(&self, name: &str) -> bool {
        self.roots.iter().any(|r| fs::symlink_metadata(r.join(name)).is_ok())
    }

    /// Creates the empty directory for a new bottle in the primary root.
    pub fn create_dir(&self, name: &str) -> Result<PathBuf> {
        Self::validate_name(name)?;
        if self.exists(name) {
            return Err(Error::BottleExists(name.to_string()));
        }
        let path = self.primary_root().join(name);
        fs::create_dir_all(&path).at(&path)?;
        Ok(path)
    }

    pub fn default_name(&self) -> Result<Option<String>> {
        let link = self.primary_root().join(DEFAULT_LINK);
        match fs::read_link(&link) {
            Ok(target) => {
                let name = target.file_name().map(|n| n.to_string_lossy().into_owned());
                Ok(name.filter(|n| self.locate(n).is_some()))
            }
            Err(_) => Ok(None),
        }
    }

    pub fn set_default(&self, name: &str) -> Result<()> {
        if self.locate(name).is_none() {
            return Err(Error::BottleNotFound(name.to_string()));
        }
        let root = self.primary_root();
        fs::create_dir_all(root).at(root)?;
        let link = root.join(DEFAULT_LINK);
        let tmp = root.join(".default.tmp");
        let _ = fs::remove_file(&tmp);
        // Relative target so the Bottles folder stays relocatable.
        symlink(name, &tmp).at(&tmp)?;
        fs::rename(&tmp, &link).at(&link)
    }

    pub fn clear_default(&self) -> Result<()> {
        let link = self.primary_root().join(DEFAULT_LINK);
        match fs::remove_file(&link) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Error::Io { path: link, source: e }),
        }
    }

    pub fn rename(&self, old: &str, new: &str) -> Result<PathBuf> {
        Self::validate_name(new)?;
        let from = self.locate(old).ok_or_else(|| Error::BottleNotFound(old.to_string()))?;
        if self.exists(new) {
            return Err(Error::BottleExists(new.to_string()));
        }
        let to = from.parent().expect("bottle has a parent").join(new);
        let was_default = self.default_name()?.as_deref() == Some(old);
        fs::rename(&from, &to).at(&from)?;
        if was_default {
            self.set_default(new)?;
        }
        Ok(to)
    }

    /// Moves the bottle to `trash_dir` (normally `~/.Trash`) instead of
    /// deleting it, so a mistaken delete can be undone from Finder.
    pub fn trash(&self, name: &str, trash_dir: &Path) -> Result<PathBuf> {
        let from = self.locate(name).ok_or_else(|| Error::BottleNotFound(name.to_string()))?;
        let was_default = self.default_name()?.as_deref() == Some(name);
        fs::create_dir_all(trash_dir).at(trash_dir)?;
        let mut dest = trash_dir.join(format!("{name} (crossreverse bottle)"));
        let mut n = 2;
        while fs::symlink_metadata(&dest).is_ok() {
            dest = trash_dir.join(format!("{name} (crossreverse bottle {n})"));
            n += 1;
        }
        fs::rename(&from, &dest).at(&from)?;
        if was_default {
            self.clear_default()?;
        }
        Ok(dest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(store: &BottleStore, name: &str) {
        let p = store.create_dir(name).unwrap();
        fs::write(p.join(BOTTLE_MARKER), "WINE REGISTRY Version 2\n").unwrap();
    }

    #[test]
    fn create_list_open_and_default() {
        let t = tempfile::tempdir().unwrap();
        let store = BottleStore::new(vec![t.path().join("Bottles")]);
        assert!(store.list().unwrap().is_empty());
        make(&store, "Steam");
        make(&store, "office");
        fs::create_dir_all(t.path().join("Bottles/not-a-bottle")).unwrap();
        let names: Vec<_> = store.list().unwrap().into_iter().map(|b| b.name).collect();
        assert_eq!(names, ["office", "Steam"]);

        assert!(matches!(store.open(None), Err(Error::NoDefaultBottle)));
        store.set_default("Steam").unwrap();
        assert_eq!(store.open(None).unwrap().name, "Steam");
        assert_eq!(store.open(Some("default")).unwrap().name, "Steam");
        assert!(matches!(store.open(Some("nope")), Err(Error::BottleNotFound(_))));
        assert!(matches!(store.create_dir("Steam"), Err(Error::BottleExists(_))));
        // The default link itself is not listed as a bottle.
        assert_eq!(store.list().unwrap().len(), 2);
    }

    #[test]
    fn rejects_bad_names() {
        for n in ["", "a/b", ".hidden", "default", "DEFAULT"] {
            assert!(BottleStore::validate_name(n).is_err(), "{n:?}");
        }
        assert!(BottleStore::validate_name("My Games 2").is_ok());
    }

    #[test]
    fn rename_keeps_default_and_trash_clears_it() {
        let t = tempfile::tempdir().unwrap();
        let store = BottleStore::new(vec![t.path().join("Bottles")]);
        make(&store, "a");
        store.set_default("a").unwrap();
        store.rename("a", "b").unwrap();
        assert_eq!(store.default_name().unwrap().as_deref(), Some("b"));
        let trash = t.path().join("Trash");
        let dest = store.trash("b", &trash).unwrap();
        assert!(dest.join(BOTTLE_MARKER).is_file());
        assert_eq!(store.default_name().unwrap(), None);
        make(&store, "b");
        let dest2 = store.trash("b", &trash).unwrap();
        assert_ne!(dest, dest2);
    }

    #[test]
    fn first_root_wins_and_extra_roots_are_searched() {
        let t = tempfile::tempdir().unwrap();
        let (r1, r2) = (t.path().join("r1"), t.path().join("r2"));
        for (r, n) in [(&r1, "same"), (&r2, "same"), (&r2, "other")] {
            fs::create_dir_all(r.join(n)).unwrap();
            fs::write(r.join(n).join(BOTTLE_MARKER), "").unwrap();
        }
        let store = BottleStore::new(vec![r1.clone(), r2]);
        let bottles = store.list().unwrap();
        assert_eq!(bottles.len(), 2);
        assert_eq!(store.open(Some("same")).unwrap().path, r1.join("same"));
        assert!(store.open(Some("other")).is_ok());
    }
}
