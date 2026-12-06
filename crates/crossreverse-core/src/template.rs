//! Bottle templates. CrossOver has one Perl module per Windows version
//! (`bottle_templates/win10_64/CXBT_win10_64.pm`) that runs its INF through
//! setupapi. Phase 1 uses Wine's own mechanisms instead: `wineboot --init`
//! with `WINEARCH`, then `winecfg -v <version>`.

use crate::bottle::WineArch;
use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Template {
    pub id: &'static str,
    /// Value for `winecfg -v`.
    pub windows_version: &'static str,
    pub arch: WineArch,
    pub description: &'static str,
}

pub const TEMPLATES: &[Template] = &[
    Template {
        id: "win11_64",
        windows_version: "win11",
        arch: WineArch::Win64,
        description: "Windows 11 64-bit",
    },
    Template {
        id: "win10_64",
        windows_version: "win10",
        arch: WineArch::Win64,
        description: "Windows 10 64-bit",
    },
    Template {
        id: "win7_64",
        windows_version: "win7",
        arch: WineArch::Win64,
        description: "Windows 7 64-bit",
    },
    Template {
        id: "win10",
        windows_version: "win10",
        arch: WineArch::Win32,
        description: "Windows 10 32-bit",
    },
    Template {
        id: "winxp",
        windows_version: "winxp",
        arch: WineArch::Win32,
        description: "Windows XP 32-bit",
    },
];

pub fn find(id: &str) -> Result<&'static Template> {
    TEMPLATES
        .iter()
        .find(|t| t.id.eq_ignore_ascii_case(id))
        .ok_or_else(|| Error::UnknownTemplate(id.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_templates_case_insensitively() {
        assert_eq!(find("WIN10_64").unwrap().windows_version, "win10");
        assert_eq!(find("winxp").unwrap().arch, WineArch::Win32);
        assert!(find("win95").is_err());
    }
}
