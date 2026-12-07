//! Control panels and system tools inside a bottle (CrossOver:
//! `ControlPanelDB` / `cxcplinfo`). The built-in list covers Wine's own
//! tools; Control Panel applets (`*.cpl`) that installed programs added to
//! `system32` are listed too.

use std::fs;

use crate::bottle::Bottle;
use crate::launcher::RunMode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Panel {
    pub id: String,
    pub name: String,
    pub description: String,
    pub program: String,
    pub args: Vec<String>,
}

impl Panel {
    pub fn mode(&self) -> RunMode {
        RunMode::Exe {
            program: self.program.clone(),
            args: self.args.clone(),
        }
    }
}

const BUILTIN: &[(&str, &str, &str, &str, &[&str])] = &[
    (
        "winecfg",
        "Wine Configuration",
        "Windows version, drives, audio, graphics and libraries",
        "winecfg",
        &[],
    ),
    (
        "control",
        "Control Panel",
        "The Windows Control Panel",
        "control",
        &[],
    ),
    (
        "uninstaller",
        "Add or Remove Programs",
        "Uninstall or change installed programs",
        "uninstaller",
        &[],
    ),
    (
        "taskmgr",
        "Task Manager",
        "See and end programs running in the bottle",
        "taskmgr",
        &[],
    ),
    (
        "regedit",
        "Registry Editor",
        "Edit the bottle's registry",
        "regedit",
        &[],
    ),
    (
        "explorer",
        "File Explorer",
        "Browse the bottle's drives",
        "explorer",
        &[],
    ),
    (
        "cmd",
        "Command Prompt",
        "A Windows command prompt",
        "wineconsole",
        &["cmd"],
    ),
    (
        "joystick",
        "Game Controllers",
        "Test and configure joysticks and gamepads",
        "control",
        &["joy.cpl"],
    ),
    (
        "internet",
        "Internet Settings",
        "Proxy, security and history settings",
        "control",
        &["inetcpl.cpl"],
    ),
    (
        "dxdiag",
        "DirectX Diagnostics",
        "DirectX and graphics information",
        "dxdiag",
        &[],
    ),
    ("notepad", "Notepad", "Wine's text editor", "notepad", &[]),
];

/// Wine's own `.cpl` files, already reachable through the built-ins.
const WINE_CPLS: &[&str] = &[
    "joy.cpl",
    "inetcpl.cpl",
    "appwiz.cpl",
    "timedate.cpl",
    "hdwwiz.cpl",
];

pub fn builtin() -> Vec<Panel> {
    BUILTIN
        .iter()
        .map(|(id, name, desc, prog, args)| Panel {
            id: id.to_string(),
            name: name.to_string(),
            description: desc.to_string(),
            program: prog.to_string(),
            args: args.iter().map(|a| a.to_string()).collect(),
        })
        .collect()
}

/// Built-ins plus extra Control Panel applets found in the bottle.
pub fn list(bottle: &Bottle) -> Vec<Panel> {
    let mut out = builtin();
    let sys = bottle.drive_c().join("windows/system32");
    let mut cpls: Vec<String> = fs::read_dir(&sys)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.to_ascii_lowercase().ends_with(".cpl"))
                .filter(|n| !WINE_CPLS.contains(&n.to_ascii_lowercase().as_str()))
                // Placeholders Wine creates are tiny stubs; real applets are not.
                .filter(|n| {
                    fs::metadata(sys.join(n))
                        .map(|m| m.len() > 4096)
                        .unwrap_or(false)
                })
                .collect()
        })
        .unwrap_or_default();
    cpls.sort();
    for c in cpls {
        let stem = c
            .trim_end_matches(".cpl")
            .trim_end_matches(".CPL")
            .to_string();
        out.push(Panel {
            id: stem.to_ascii_lowercase(),
            name: format!("{stem} (Control Panel applet)"),
            description: format!("Installed applet {c}"),
            program: "control".into(),
            args: vec![c],
        });
    }
    out
}

pub fn find(bottle: &Bottle, id: &str) -> Option<Panel> {
    list(bottle)
        .into_iter()
        .find(|p| p.id.eq_ignore_ascii_case(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_builtins_and_installed_applets() {
        let t = tempfile::tempdir().unwrap();
        let sys = t.path().join("drive_c/windows/system32");
        fs::create_dir_all(&sys).unwrap();
        fs::write(sys.join("joy.cpl"), vec![0u8; 9000]).unwrap();
        fs::write(sys.join("stub.cpl"), b"tiny").unwrap();
        fs::write(sys.join("NvCpl.cpl"), vec![0u8; 9000]).unwrap();
        fs::write(t.path().join("system.reg"), "").unwrap();
        let b = Bottle::open("b", t.path()).unwrap();
        let l = list(&b);
        assert_eq!(l.len(), BUILTIN.len() + 1);
        let nv = find(&b, "nvcpl").unwrap();
        assert_eq!(nv.args, ["NvCpl.cpl"]);
        assert_eq!(
            find(&b, "cmd").unwrap().mode(),
            RunMode::Exe {
                program: "wineconsole".into(),
                args: vec!["cmd".into()]
            }
        );
        assert!(find(&b, "nope").is_none());
    }
}
