//! Hook scripts, as in CrossOver (`CXBottle::run_bottle_hooks`): executables
//! named `NN.name` in `<user_dir>/scripts.d` and `<bottle>/scripts.d`, run in
//! sorted order with the event name and bottle path as arguments.
//!
//! Events: `create`, `upgrade`, `install <recipe-id>`, `pre-delete`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const HOOKS_DIR: &str = "scripts.d";

fn is_hook_name(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() > 3
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2] == b'.'
        && !name[3..].contains('.')
        && !name.ends_with('~')
}

/// Hook executables that would run, in order.
pub fn hooks(user_dir: &Path, bottle_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for dir in [user_dir.join(HOOKS_DIR), bottle_dir.join(HOOKS_DIR)] {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut found: Vec<PathBuf> = rd
            .filter_map(|e| e.ok())
            .filter(|e| is_hook_name(&e.file_name().to_string_lossy()))
            .map(|e| e.path())
            .filter(|p| {
                fs::metadata(p)
                    .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                    .unwrap_or(false)
            })
            .collect();
        found.sort();
        out.extend(found);
    }
    out
}

/// Hook executables stored inside the bottle itself. They travel with an
/// archive, so a bottle restored from someone else's `.crbottle` can carry
/// scripts that run on its next create, upgrade, install or delete.
pub fn bottle_hooks(bottle_dir: &Path) -> Vec<PathBuf> {
    hooks(Path::new("/nonexistent-user-dir"), bottle_dir)
}

/// Runs hooks for `event`; failures are returned as messages, never fatal.
pub fn run(
    user_dir: &Path,
    bottle_dir: &Path,
    bottle_name: &str,
    event: &str,
    extra: &[&str],
) -> Vec<String> {
    let mut problems = Vec::new();
    for hook in hooks(user_dir, bottle_dir) {
        let status = Command::new(&hook)
            .arg(event)
            .arg(bottle_dir)
            .args(extra)
            .env("WINEPREFIX", bottle_dir)
            .env("CR_BOTTLE", bottle_name)
            .env("CR_EVENT", event)
            .status();
        match status {
            Ok(s) if s.success() => {}
            Ok(s) => problems.push(format!("hook {} exited with {s}", hook.display())),
            Err(e) => problems.push(format!("hook {} failed: {e}", hook.display())),
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_numbered_executables_in_order() {
        let t = tempfile::tempdir().unwrap();
        let (user, bottle) = (t.path().join("u"), t.path().join("b"));
        let log = t.path().join("log");
        for (dir, name, body) in [
            (
                &user,
                "20.second",
                format!("echo second $1 $3 >> {}", log.display()),
            ),
            (
                &user,
                "10.first",
                format!("echo first $CR_EVENT >> {}", log.display()),
            ),
            (
                &bottle,
                "05.bottle",
                format!("echo bottle >> {}", log.display()),
            ),
            (&user, "30.skip.sh", "exit 1".to_string()),
            (&user, "README", "exit 1".to_string()),
        ] {
            fs::create_dir_all(dir.join(HOOKS_DIR)).unwrap();
            let p = dir.join(HOOKS_DIR).join(name);
            fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let failing = user.join(HOOKS_DIR).join("40.fail");
        fs::write(&failing, "#!/bin/sh\nexit 3\n").unwrap();
        fs::set_permissions(&failing, fs::Permissions::from_mode(0o755)).unwrap();

        let problems = run(&user, &bottle, "b", "install", &["app-id"]);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(
            fs::read_to_string(&log).unwrap(),
            "first install\nsecond install app-id\nbottle\n"
        );
    }
}
