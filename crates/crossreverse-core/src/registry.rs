//! Read-only parser for Wine's text registry hives (`system.reg`,
//! `user.reg`). Used to mirror Windows file associations onto launchers
//! (CrossOver's `cxassoc` reads the same data through Wine).

use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Str(String),
    Dword(u32),
    Other,
}

#[derive(Debug, Default, Clone)]
pub struct Hive {
    /// Lower-cased key path → (lower-cased value name → value). The default
    /// value is stored under "".
    keys: HashMap<String, HashMap<String, Value>>,
}

impl Hive {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .map(|b| Self::parse(&String::from_utf8_lossy(&b)))
            .unwrap_or_default()
    }

    pub fn parse(text: &str) -> Self {
        let mut keys: HashMap<String, HashMap<String, Value>> = HashMap::new();
        let mut current: Option<String> = None;
        let mut pending = String::new();
        for raw in text.lines() {
            // Hex values continue on the next line with a trailing backslash.
            if !pending.is_empty() {
                pending.push_str(raw.trim_start());
                if pending.ends_with('\\') {
                    pending.pop();
                    continue;
                }
            } else if raw.trim_end().ends_with('\\')
                && !raw.starts_with('[')
                && raw.contains("=hex")
            {
                pending = raw.trim_end().trim_end_matches('\\').to_string();
                continue;
            }
            let line = if pending.is_empty() {
                raw.to_string()
            } else {
                std::mem::take(&mut pending)
            };
            let line = line.trim_end();
            if let Some(rest) = line.strip_prefix('[') {
                if let Some(end) = find_unescaped(rest, ']') {
                    let path = unescape(&rest[..end]).to_ascii_lowercase();
                    keys.entry(path.clone()).or_default();
                    current = Some(path);
                }
                continue;
            }
            let Some(key) = &current else { continue };
            let (name, value) = if let Some(v) = line.strip_prefix("@=") {
                (String::new(), v)
            } else if let Some(rest) = line.strip_prefix('"') {
                let Some(end) = find_unescaped(rest, '"') else {
                    continue;
                };
                let name = unescape(&rest[..end]);
                let Some(v) = rest[end + 1..].strip_prefix('=') else {
                    continue;
                };
                (name.to_ascii_lowercase(), v)
            } else {
                continue;
            };
            let parsed = if let Some(s) = value.strip_prefix('"') {
                match find_unescaped(s, '"') {
                    Some(end) => Value::Str(unescape(&s[..end])),
                    None => continue,
                }
            } else if let Some(s) = value.strip_prefix("str(2):\"") {
                Value::Str(unescape(s.trim_end_matches('"')))
            } else if let Some(h) = value.strip_prefix("dword:") {
                u32::from_str_radix(h.trim(), 16)
                    .map(Value::Dword)
                    .unwrap_or(Value::Other)
            } else {
                Value::Other
            };
            keys.get_mut(key)
                .expect("key inserted")
                .insert(name, parsed);
        }
        Hive { keys }
    }

    pub fn get(&self, key: &str, name: &str) -> Option<&Value> {
        self.keys
            .get(&key.to_ascii_lowercase())?
            .get(&name.to_ascii_lowercase())
    }

    pub fn get_str(&self, key: &str, name: &str) -> Option<&str> {
        match self.get(key, name)? {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn key_names(&self) -> impl Iterator<Item = &str> {
        self.keys.keys().map(String::as_str)
    }
}

fn find_unescaped(s: &str, ch: char) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == ch {
            return Some(i);
        }
    }
    None
}

/// Undoes Wine's escaping: `\\`, `\"`, `\n`, `\r`, `\t`, `\0`, `\xHHHH`.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('0') => out.push('\0'),
            Some('x') => {
                let mut hex = String::new();
                while hex.len() < 4 && chars.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                    hex.push(chars.next().unwrap());
                }
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// A file association: extension → Windows command that opens it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Association {
    /// Without the dot, lower-case.
    pub extension: String,
    pub progid: String,
    pub command: String,
    /// The program path pulled out of `command`.
    pub program: String,
}

/// Extensions whose `open` verb is registered in the bottle. `user` entries
/// (HKCU) override `system` (HKLM), as on Windows.
pub fn associations(system: &Hive, user: &Hive) -> Vec<Association> {
    let lookup = |key: &str| -> Option<String> {
        let k = format!("software\\classes\\{key}");
        user.get_str(&k, "")
            .or_else(|| system.get_str(&k, ""))
            .map(str::to_string)
    };
    let mut exts: Vec<String> = Vec::new();
    for hive in [system, user] {
        for k in hive.key_names() {
            if let Some(rest) = k.strip_prefix("software\\classes\\.") {
                if !rest.contains('\\') && !exts.iter().any(|e| e == rest) {
                    exts.push(rest.to_string());
                }
            }
        }
    }
    exts.sort();
    let mut out = Vec::new();
    for ext in exts {
        let Some(progid) = lookup(&format!(".{ext}")).filter(|p| !p.is_empty()) else {
            continue;
        };
        let Some(command) =
            lookup(&format!("{progid}\\shell\\open\\command")).filter(|c| !c.is_empty())
        else {
            continue;
        };
        let program = command_program(&command);
        out.push(Association {
            extension: ext,
            progid,
            command,
            program,
        });
    }
    out
}

/// `"C:\x\app.exe" "%1"` → `C:\x\app.exe`; `C:\x\app.exe /o %1` → `C:\x\app.exe`.
pub fn command_program(cmd: &str) -> String {
    let cmd = cmd.trim();
    if let Some(rest) = cmd.strip_prefix('"') {
        return rest.split('"').next().unwrap_or("").to_string();
    }
    let lower = cmd.to_ascii_lowercase();
    if let Some(i) = lower.find(".exe") {
        return cmd[..i + 4].to_string();
    }
    cmd.split_whitespace().next().unwrap_or("").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYSTEM: &str = r#"WINE REGISTRY Version 2
;; All keys relative to \\Machine

[Software\\Classes\\.txt] 1796520127
#time=1dd85203579c9c6
@="txtfile"
"Content Type"="text/plain"

[Software\\Classes\\txtfile\\shell\\open\\command] 1796520127
@="\"C:\\windows\\system32\\notepad.exe\" \"%1\""

[Software\\Classes\\.foo] 1
@="foofile"

[Software\\Classes\\foofile\\shell\\open\\command] 1
@=str(2):"%ProgramFiles%\\Foo\\foo.exe %1"

[Software\\Test] 1
"Num"=dword:0000002a
"Bin"=hex:01,02,\
  03,04
"Uni"="caf\xe9"
"#;

    const USER: &str = "WINE REGISTRY Version 2\n\n[Software\\\\Classes\\\\.txt] 1\n@=\"mytxt\"\n\n[Software\\\\Classes\\\\mytxt\\\\shell\\\\open\\\\command] 1\n@=\"C:\\\\Apps\\\\Editor.exe %1\"\n";

    #[test]
    fn parses_values_and_types() {
        let h = Hive::parse(SYSTEM);
        assert_eq!(h.get_str("Software\\Classes\\.TXT", ""), Some("txtfile"));
        assert_eq!(
            h.get_str("software\\classes\\.txt", "content type"),
            Some("text/plain")
        );
        assert_eq!(h.get("Software\\Test", "Num"), Some(&Value::Dword(42)));
        assert_eq!(h.get("Software\\Test", "Bin"), Some(&Value::Other));
        assert_eq!(h.get_str("Software\\Test", "Uni"), Some("café"));
    }

    #[test]
    fn user_associations_override_system() {
        let a = associations(&Hive::parse(SYSTEM), &Hive::parse(USER));
        let txt = a.iter().find(|x| x.extension == "txt").unwrap();
        assert_eq!(txt.program, "C:\\Apps\\Editor.exe");
        let foo = a.iter().find(|x| x.extension == "foo").unwrap();
        assert_eq!(foo.program, "%ProgramFiles%\\Foo\\foo.exe");
        let sys_only = associations(&Hive::parse(SYSTEM), &Hive::default());
        assert_eq!(
            sys_only
                .iter()
                .find(|x| x.extension == "txt")
                .unwrap()
                .program,
            "C:\\windows\\system32\\notepad.exe"
        );
    }

    #[test]
    fn command_program_cases() {
        assert_eq!(
            command_program("\"C:\\a b\\x.exe\" \"%1\""),
            "C:\\a b\\x.exe"
        );
        assert_eq!(command_program("C:\\a b\\x.EXE /n %1"), "C:\\a b\\x.EXE");
        assert_eq!(command_program("rundll32 foo"), "rundll32");
    }
}
