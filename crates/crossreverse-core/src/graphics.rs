//! Per-bottle graphics backend selection.
//!
//! CrossOver stores `CX_GRAPHICS_BACKEND` in a bottle's
//! `[EnvironmentVariables]`; its patched `cxcompatdb.so` redirects d3d DLL
//! loads to `lib/dxvk`, `lib/dxmt` or `lib64/apple_gptk/wine`. Upstream Wine
//! has no such hook, so crossreverse resolves the choice *before* launch into
//! a [`BackendPlan`]: DLL overrides plus symlinks of the add-on DLLs into the
//! bottle's `system32`/`syswow64` (the setup DXVK and DXMT document).

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use crate::error::{Error, Result};
use crate::runtime::{Component, WineRuntime};

/// Bottle env var holding the requested backend.
pub const BACKEND_VAR: &str = "CR_GRAPHICS_BACKEND";
/// Exported to the launched process: the backend actually in effect.
pub const ACTIVE_BACKEND_VAR: &str = "CR_ACTIVE_GRAPHICS_BACKEND";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GraphicsBackend {
    /// Wine's built-in D3D → OpenGL translation.
    Wined3d,
    /// DXVK (D3D9-11 → Vulkan) on MoltenVK.
    Dxvk,
    /// DXMT (D3D10/11 → Metal).
    Dxmt,
    /// Apple D3DMetal (D3D11/12 → Metal), from the user's own GPTK install.
    D3DMetal,
    /// wined3d with its Vulkan renderer on MoltenVK (D3D1-11 → Vulkan →
    /// Metal) without DXVK; CrossOver's "MoltenVK Vulkan backend".
    MoltenVk,
}

impl GraphicsBackend {
    pub const ALL: [GraphicsBackend; 5] = [
        GraphicsBackend::Wined3d,
        GraphicsBackend::Dxvk,
        GraphicsBackend::Dxmt,
        GraphicsBackend::D3DMetal,
        GraphicsBackend::MoltenVk,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            GraphicsBackend::Wined3d => "wined3d",
            GraphicsBackend::Dxvk => "dxvk",
            GraphicsBackend::Dxmt => "dxmt",
            GraphicsBackend::D3DMetal => "d3dmetal",
            GraphicsBackend::MoltenVk => "moltenvk",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            GraphicsBackend::Wined3d => "OpenGL (wined3d)",
            GraphicsBackend::Dxvk => "DXVK (Vulkan)",
            GraphicsBackend::Dxmt => "DXMT (Metal)",
            GraphicsBackend::D3DMetal => "D3DMetal (Metal)",
            GraphicsBackend::MoltenVk => "MoltenVK (wined3d Vulkan)",
        }
    }

    /// Supports DLSS through MetalFX.
    pub fn supports_dlss(self) -> bool {
        matches!(self, GraphicsBackend::D3DMetal | GraphicsBackend::Dxmt)
    }
}

impl fmt::Display for GraphicsBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for GraphicsBackend {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "wined3d" | "opengl" => Ok(GraphicsBackend::Wined3d),
            "dxvk" | "vulkan" => Ok(GraphicsBackend::Dxvk),
            "dxmt" => Ok(GraphicsBackend::Dxmt),
            "d3dmetal" | "gptk" => Ok(GraphicsBackend::D3DMetal),
            "moltenvk" | "mtlvk" | "wined3d-vulkan" => Ok(GraphicsBackend::MoltenVk),
            other => Err(Error::UnknownBackend(other.to_string())),
        }
    }
}

/// A DLL to expose inside the bottle, as a symlink.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DllLink {
    pub source: PathBuf,
    /// Relative to `drive_c`, e.g. `windows/system32/d3d11.dll`.
    pub dest: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendPlan {
    pub backend: GraphicsBackend,
    /// `(dll stem, mode)` pairs for `WINEDLLOVERRIDES`, e.g. `("d3d11", "n,b")`.
    pub overrides: Vec<(String, String)>,
    pub links: Vec<DllLink>,
    /// Environment the backend needs (e.g. `WINE_D3D_CONFIG`).
    pub env: Vec<(String, String)>,
}

/// The backend a runtime uses when the bottle does not ask for one.
pub fn default_backend(rt: &WineRuntime) -> GraphicsBackend {
    if rt.has_d3dmetal {
        GraphicsBackend::D3DMetal
    } else {
        GraphicsBackend::Wined3d
    }
}

/// The DLLs each add-on replaces. Only files that exist are linked.
const DXVK_DLLS: &[&str] = &["d3d9", "d3d10", "d3d10_1", "d3d10core", "d3d11", "dxgi"];
const DXMT_DLLS: &[&str] = &[
    "d3d10core",
    "d3d11",
    "dxgi",
    "winemetal",
    "nvapi64",
    "nvngx",
];
const WINED3D_DLLS: &[&str] = &[
    "d3d8",
    "d3d9",
    "d3d10",
    "d3d10_1",
    "d3d10core",
    "d3d11",
    "dxgi",
];

/// Resolves `backend` for a bottle running on `rt`.
/// `component` is the registered add-on for DXVK/DXMT (looked up by name).
pub fn resolve(
    backend: GraphicsBackend,
    rt: &WineRuntime,
    win64: bool,
    component: impl Fn(&str) -> Result<Component>,
) -> Result<BackendPlan> {
    let unavailable = |reason: String| Error::BackendUnavailable {
        backend: backend.to_string(),
        reason,
    };
    match backend {
        GraphicsBackend::D3DMetal => {
            if !rt.has_d3dmetal {
                return Err(unavailable(format!(
                    "runtime '{}' has no D3DMetal; use Apple's Game Porting Toolkit runtime",
                    rt.name
                )));
            }
            // D3DMetal is the runtime's builtin d3d11/d3d12/dxgi.
            Ok(BackendPlan {
                backend,
                overrides: ["d3d11", "d3d12", "dxgi"]
                    .iter()
                    .map(|d| (d.to_string(), "b".to_string()))
                    .collect(),
                links: Vec::new(),
                env: Vec::new(),
            })
        }
        GraphicsBackend::Wined3d => {
            if !rt.has_wined3d {
                return Err(unavailable(format!(
                    "runtime '{}' replaces wined3d with another D3D layer",
                    rt.name
                )));
            }
            Ok(BackendPlan {
                backend,
                overrides: WINED3D_DLLS
                    .iter()
                    .map(|d| (d.to_string(), "b".to_string()))
                    .collect(),
                links: Vec::new(),
                env: Vec::new(),
            })
        }
        GraphicsBackend::Dxvk | GraphicsBackend::Dxmt => {
            let (name, dlls) = if backend == GraphicsBackend::Dxvk {
                ("dxvk", DXVK_DLLS)
            } else {
                ("dxmt", DXMT_DLLS)
            };
            if backend == GraphicsBackend::Dxvk && !rt.has_vulkan {
                return Err(unavailable(format!(
                    "runtime '{}' has no winevulkan (needed for MoltenVK)",
                    rt.name
                )));
            }
            if backend == GraphicsBackend::Dxmt && !rt.has_winemetal {
                return Err(unavailable(format!(
                    "runtime '{}' lacks DXMT's winemetal.so in lib/wine/{}",
                    rt.name,
                    rt.unix_dir_name()
                )));
            }
            let comp = component(name).map_err(|e| unavailable(e.to_string()))?;
            // (source dir, destination dir inside drive_c)
            let mut pairs = Vec::new();
            if win64 {
                if let Some(d) = comp.dir64() {
                    pairs.push((d, "windows/system32"));
                }
                if let Some(d) = comp.dir32() {
                    pairs.push((d, "windows/syswow64"));
                }
            } else if let Some(d) = comp.dir32() {
                pairs.push((d, "windows/system32"));
            }
            let mut links = Vec::new();
            let mut stems: Vec<String> = Vec::new();
            for (src_dir, dest_dir) in pairs {
                for stem in dlls {
                    let src = src_dir.join(format!("{stem}.dll"));
                    if src.is_file() {
                        links.push(DllLink {
                            source: src,
                            dest: PathBuf::from(dest_dir).join(format!("{stem}.dll")),
                        });
                        if !stems.iter().any(|s| s == stem) {
                            stems.push(stem.to_string());
                        }
                    }
                }
            }
            if links.is_empty() {
                return Err(unavailable(format!(
                    "component '{name}' at {} has no matching DLLs",
                    comp.root.display()
                )));
            }
            Ok(BackendPlan {
                backend,
                overrides: stems.into_iter().map(|s| (s, "n,b".to_string())).collect(),
                links,
                env: Vec::new(),
            })
        }
        GraphicsBackend::MoltenVk => {
            if !rt.has_wined3d || !rt.has_vulkan {
                return Err(unavailable(format!(
                    "runtime '{}' needs both wined3d and winevulkan",
                    rt.name
                )));
            }
            Ok(BackendPlan {
                backend,
                overrides: WINED3D_DLLS
                    .iter()
                    .map(|d| (d.to_string(), "b".to_string()))
                    .collect(),
                links: Vec::new(),
                env: vec![("WINE_D3D_CONFIG".into(), "renderer=vulkan".into())],
            })
        }
    }
}

/// `MoltenVK_icd.json` inside a registered `moltenvk` component (a newer
/// MoltenVK than the runtime bundles), searched up to three levels deep.
pub fn moltenvk_icd(comp: &Component) -> Option<PathBuf> {
    fn walk(dir: &std::path::Path, depth: u32) -> Option<PathBuf> {
        let p = dir.join("MoltenVK_icd.json");
        if p.is_file() {
            return Some(p);
        }
        if depth == 0 {
            return None;
        }
        let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
            .ok()?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        subdirs.sort();
        subdirs.into_iter().find_map(|d| walk(&d, depth - 1))
    }
    walk(&comp.root, 3)
}

/// "Automatically use the best graphics backend": picks from the program's
/// DirectX imports and what is installed. D3D12 → D3DMetal; D3D10/11 →
/// D3DMetal, else DXMT, else DXVK; D3D9 and older → DXVK when available
/// (wined3d otherwise); anything else → `None` (runtime default).
pub fn best_backend(
    info: &crate::pe::PeInfo,
    rt: &WineRuntime,
    has_component: impl Fn(&str) -> bool,
) -> Option<GraphicsBackend> {
    let dxvk = rt.has_vulkan && has_component("dxvk");
    let dxmt = rt.has_winemetal && has_component("dxmt");
    if info.imports_any(&["d3d12.dll", "d3d12core.dll"]) {
        rt.has_d3dmetal.then_some(GraphicsBackend::D3DMetal)
    } else if crate::pe::is_old_directx(info) {
        if dxvk && info.imports_any(&["d3d9.dll"]) {
            Some(GraphicsBackend::Dxvk)
        } else if rt.has_wined3d {
            Some(GraphicsBackend::Wined3d)
        } else {
            None
        }
    } else if info.imports_any(&["d3d11.dll", "dxgi.dll", "d3d10.dll", "d3d10_1.dll"]) {
        if rt.has_d3dmetal {
            Some(GraphicsBackend::D3DMetal)
        } else if dxmt {
            Some(GraphicsBackend::Dxmt)
        } else if dxvk {
            Some(GraphicsBackend::Dxvk)
        } else {
            None
        }
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::testutil::fake_runtime;
    use std::fs;

    fn rt(dir: &std::path::Path, libs: &[&str], extra: &[&str]) -> WineRuntime {
        fake_runtime(dir, &["wine", "wineserver"], libs, extra);
        WineRuntime::detect("t", dir).unwrap()
    }

    #[test]
    fn parses_names_and_aliases() {
        assert_eq!(
            "DXVK".parse::<GraphicsBackend>().unwrap(),
            GraphicsBackend::Dxvk
        );
        assert_eq!(
            "gptk".parse::<GraphicsBackend>().unwrap(),
            GraphicsBackend::D3DMetal
        );
        assert!("vulkan2".parse::<GraphicsBackend>().is_err());
        for b in GraphicsBackend::ALL {
            assert_eq!(b.as_str().parse::<GraphicsBackend>().unwrap(), b);
        }
    }

    #[test]
    fn d3dmetal_needs_gptk_runtime() {
        let t = tempfile::tempdir().unwrap();
        let plain = rt(&t.path().join("a"), &["wined3d.so"], &[]);
        assert_eq!(default_backend(&plain), GraphicsBackend::Wined3d);
        assert!(resolve(GraphicsBackend::D3DMetal, &plain, true, |_| unreachable!()).is_err());
        let gptk = rt(
            &t.path().join("b"),
            &["d3d11.so"],
            &["lib/external/D3DMetal.framework"],
        );
        assert_eq!(default_backend(&gptk), GraphicsBackend::D3DMetal);
        let plan = resolve(GraphicsBackend::D3DMetal, &gptk, true, |_| unreachable!()).unwrap();
        assert!(plan.links.is_empty());
        assert!(resolve(GraphicsBackend::Wined3d, &gptk, true, |_| unreachable!()).is_err());
    }

    #[test]
    fn dxvk_links_64_and_32_bit_dlls_for_win64_bottles() {
        let t = tempfile::tempdir().unwrap();
        let r = rt(&t.path().join("rt"), &["winevulkan.so"], &[]);
        let comp_root = t.path().join("dxvk");
        for (d, files) in [
            ("x64", vec!["d3d11.dll", "dxgi.dll", "readme.txt"]),
            ("x32", vec!["d3d9.dll"]),
        ] {
            fs::create_dir_all(comp_root.join(d)).unwrap();
            for f in files {
                fs::write(comp_root.join(d).join(f), b"MZ").unwrap();
            }
        }
        let lookup = |n: &str| {
            assert_eq!(n, "dxvk");
            Ok(Component {
                name: n.into(),
                root: comp_root.clone(),
            })
        };
        let plan = resolve(GraphicsBackend::Dxvk, &r, true, lookup).unwrap();
        let dests: Vec<_> = plan
            .links
            .iter()
            .map(|l| l.dest.to_string_lossy().to_string())
            .collect();
        assert_eq!(
            dests,
            [
                "windows/system32/d3d11.dll",
                "windows/system32/dxgi.dll",
                "windows/syswow64/d3d9.dll"
            ]
        );
        assert_eq!(plan.overrides.len(), 3);
        assert!(plan.overrides.iter().all(|(_, m)| m == "n,b"));

        let plan32 = resolve(GraphicsBackend::Dxvk, &r, false, lookup).unwrap();
        assert_eq!(plan32.links.len(), 1);
        assert_eq!(
            plan32.links[0].dest,
            PathBuf::from("windows/system32/d3d9.dll")
        );
    }

    #[test]
    fn dxvk_and_dxmt_report_missing_prerequisites() {
        let t = tempfile::tempdir().unwrap();
        let r = rt(&t.path().join("rt"), &[], &[]);
        let e = resolve(GraphicsBackend::Dxvk, &r, true, |_| unreachable!())
            .unwrap_err()
            .to_string();
        assert!(e.contains("winevulkan"), "{e}");
        let e = resolve(GraphicsBackend::Dxmt, &r, true, |_| unreachable!())
            .unwrap_err()
            .to_string();
        assert!(e.contains("winemetal"), "{e}");
        let r2 = rt(&t.path().join("rt2"), &["winevulkan.so"], &[]);
        let e = resolve(GraphicsBackend::Dxvk, &r2, true, |n| {
            Err(Error::ComponentNotFound(n.into()))
        })
        .unwrap_err()
        .to_string();
        assert!(e.contains("component add dxvk"), "{e}");
    }
}
