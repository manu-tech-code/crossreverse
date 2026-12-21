//! Bottle templates. CrossOver has one Perl module per Windows version
//! (`bottle_templates/win10_64/CXBT_win10_64.pm`) that runs its INF through
//! setupapi and carries upgrade logic (`upgrade_dxvk`,
//! `upgrade_graphics_settings`, `needs_resync`). crossreverse uses Wine's own
//! mechanisms (`wineboot --init` with `WINEARCH`, then `winecfg -v`) and the
//! same 13 template names, so CrossTie recipes map one to one.
//!
//! Upgrades: each bottle records `[Bottle] TemplateRevision`. When it is
//! older than [`TEMPLATE_REVISION`], the launcher applies the
//! [`upgrade_steps`] in between before the next launch (and `crossreverse
//! bottle upgrade` forces them).

use crate::bottle::WineArch;
use crate::error::{Error, Result};

/// Bumped whenever a new [`UpgradeStep`] is added.
pub const TEMPLATE_REVISION: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Template {
    pub id: &'static str,
    /// Value for `winecfg -v`.
    pub windows_version: &'static str,
    pub arch: WineArch,
    pub description: &'static str,
}

const fn t(
    id: &'static str,
    windows_version: &'static str,
    arch: WineArch,
    description: &'static str,
) -> Template {
    Template {
        id,
        windows_version,
        arch,
        description,
    }
}

pub const TEMPLATES: &[Template] = &[
    t("win11_64", "win11", WineArch::Win64, "Windows 11 64-bit"),
    t("win10_64", "win10", WineArch::Win64, "Windows 10 64-bit"),
    t("win10", "win10", WineArch::Win32, "Windows 10 32-bit"),
    t("win8_64", "win8", WineArch::Win64, "Windows 8 64-bit"),
    t("win8", "win8", WineArch::Win32, "Windows 8 32-bit"),
    t("win7_64", "win7", WineArch::Win64, "Windows 7 64-bit"),
    t("win7", "win7", WineArch::Win32, "Windows 7 32-bit"),
    t(
        "winvista_64",
        "vista",
        WineArch::Win64,
        "Windows Vista 64-bit",
    ),
    t("winvista", "vista", WineArch::Win32, "Windows Vista 32-bit"),
    t("winxp_64", "winxp64", WineArch::Win64, "Windows XP 64-bit"),
    t("winxp", "winxp", WineArch::Win32, "Windows XP 32-bit"),
    t("win2000", "win2k", WineArch::Win32, "Windows 2000"),
    t("win98", "win98", WineArch::Win32, "Windows 98"),
];

pub fn find(id: &str) -> Result<&'static Template> {
    TEMPLATES
        .iter()
        .find(|t| t.id.eq_ignore_ascii_case(id))
        .ok_or_else(|| Error::UnknownTemplate(id.to_string()))
}

/// One migration applied to bottles made by an older template revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpgradeStep {
    /// Revision 2: bottles made before `MenuMode` keep launchers in sync.
    EnsureMenuMode,
    /// Revision 2: re-apply the template's Windows version (`winecfg -v`).
    ReapplyWindowsVersion,
    /// Revision 3: re-create graphics add-on links (checks DXVK/DXMT DLL
    /// hashes against the component manifest) and rebuild launchers.
    RefreshBackendLinks,
    ResyncLaunchers,
    /// Revision 4: the DirectX 9 recipe used to pin `xinput1_3` to
    /// Microsoft's DLL, which cannot see controllers under Wine; switch it
    /// back to Wine's built-in (see [`builtin_xinput`]).
    BuiltinXInput,
}

/// The override the DirectX 9 recipe wrote for `xinput1_3` before revision 4.
pub const OLD_RECIPE_XINPUT: &str = "native,builtin";

/// Rewrites the old DirectX 9 recipe's `xinput1_3=native,builtin` to
/// `builtin`. Microsoft's xinput1_3 looks for the Windows XUSB driver, which
/// Wine does not have, so games that import it never see a controller.
/// Returns whether anything changed.
pub fn builtin_xinput(overrides: &mut [(String, String)]) -> bool {
    let mut changed = false;
    for (dll, mode) in overrides.iter_mut() {
        if dll.eq_ignore_ascii_case("xinput1_3") && mode.as_str() == OLD_RECIPE_XINPUT {
            *mode = "builtin".into();
            changed = true;
        }
    }
    changed
}

/// Steps needed to bring a bottle from `from` to [`TEMPLATE_REVISION`].
pub fn upgrade_steps(from: u32) -> Vec<UpgradeStep> {
    let mut v = Vec::new();
    if from < 2 {
        v.push(UpgradeStep::EnsureMenuMode);
        v.push(UpgradeStep::ReapplyWindowsVersion);
    }
    if from < 3 {
        v.push(UpgradeStep::RefreshBackendLinks);
        v.push(UpgradeStep::ResyncLaunchers);
    }
    if from < 4 {
        v.push(UpgradeStep::BuiltinXInput);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_templates_case_insensitively() {
        assert_eq!(find("WIN10_64").unwrap().windows_version, "win10");
        assert_eq!(find("winxp").unwrap().arch, WineArch::Win32);
        assert_eq!(find("win2000").unwrap().windows_version, "win2k");
        assert!(find("win95").is_err());
        assert_eq!(TEMPLATES.len(), 13);
    }

    #[test]
    fn upgrade_steps_by_revision() {
        assert_eq!(upgrade_steps(TEMPLATE_REVISION), vec![]);
        assert_eq!(upgrade_steps(3), vec![UpgradeStep::BuiltinXInput]);
        assert_eq!(upgrade_steps(2).len(), 3);
        assert_eq!(upgrade_steps(0).len(), 5);
    }

    #[test]
    fn old_recipe_xinput_goes_builtin() {
        let mut o = vec![
            ("xinput1_3".to_string(), OLD_RECIPE_XINPUT.to_string()),
            ("d3dx9_43".to_string(), "native,builtin".to_string()),
        ];
        assert!(builtin_xinput(&mut o));
        assert_eq!(o[0].1, "builtin");
        assert_eq!(o[1].1, "native,builtin");
        // A deliberate choice in another form is left alone.
        let mut o = vec![("xinput1_3".to_string(), "n".to_string())];
        assert!(!builtin_xinput(&mut o));
    }
}
