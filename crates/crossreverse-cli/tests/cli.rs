//! End-to-end tests of the `crossreverse` binary against a fake Wine runtime
//! (shell scripts that record what they were asked to do). The real-Wine
//! smoke test lives in `scripts/smoke-gptk.sh`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FAKE_WINE: &str = r#"#!/bin/sh
# Fake wine loader: records each call into $WINEPREFIX/calls.log
echo "wine $*" >> "$WINEPREFIX/calls.log"
case "$1" in
  wineboot)
    mkdir -p "$WINEPREFIX/drive_c/windows/system32" "$WINEPREFIX/dosdevices"
    echo "arch=$WINEARCH" > "$WINEPREFIX/wineboot.txt"
    printf 'WINE REGISTRY Version 2\n' > "$WINEPREFIX/user.reg" ;;
  winecfg) echo "$3" > "$WINEPREFIX/winver.txt" ;;
  *) env | sort > "$WINEPREFIX/last-env.txt"; exit "${FAKE_EXIT:-0}" ;;
esac
"#;

const FAKE_WINESERVER: &str = "#!/bin/sh\necho \"wineserver $*\" >> \"$WINEPREFIX/calls.log\"\n";

struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new(unix_libs: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let rt = dir.path().join("runtime");
        fs::create_dir_all(rt.join("bin")).unwrap();
        fs::create_dir_all(rt.join("lib/wine/x86_64-unix")).unwrap();
        fs::create_dir_all(rt.join("lib/wine/i386-windows")).unwrap();
        for lib in unix_libs {
            fs::write(rt.join("lib/wine/x86_64-unix").join(lib), b"").unwrap();
        }
        for (name, body) in [("wine", FAKE_WINE), ("wineserver", FAKE_WINESERVER)] {
            let p = rt.join("bin").join(name);
            fs::write(&p, body).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Fixture { dir }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn bottle(&self, name: &str) -> PathBuf {
        self.path().join("home/Bottles").join(name)
    }

    fn cr(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_crossreverse"))
            .args(args)
            .env("CROSSREVERSE_HOME", self.path().join("home"))
            .env("CROSSREVERSE_NO_DISCOVERY", "1")
            .env("HOME", self.path())
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.cr(args);
        assert!(
            out.status.success(),
            "crossreverse {args:?} failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn err(&self, args: &[&str]) -> String {
        let out = self.cr(args);
        assert!(!out.status.success(), "crossreverse {args:?} unexpectedly succeeded");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }
}

#[test]
fn full_bottle_lifecycle_with_fake_runtime() {
    let f = Fixture::new(&["wined3d.so", "winevulkan.so"]);
    let rt = f.path().join("runtime");
    assert!(f.ok(&["runtime", "list"]).contains("No runtimes"));
    f.ok(&["runtime", "add", "fake", rt.to_str().unwrap()]);
    let list = f.ok(&["runtime", "list"]);
    assert!(list.contains("fake") && list.contains("wow64") && list.contains("vulkan"), "{list}");

    // Create: wineboot --init with WINEARCH, winecfg -v, wineserver -w.
    f.ok(&["bottle", "create", "Games", "--template", "win10_64", "--description", "Test games"]);
    let b = f.bottle("Games");
    assert_eq!(fs::read_to_string(b.join("wineboot.txt")).unwrap().trim(), "arch=win64");
    assert_eq!(fs::read_to_string(b.join("winver.txt")).unwrap().trim(), "win10");
    let calls = fs::read_to_string(b.join("calls.log")).unwrap();
    assert_eq!(calls, "wine wineboot --init\nwine winecfg -v win10\nwineserver -w\n");
    let conf = fs::read_to_string(b.join("bottle.conf")).unwrap();
    for needle in ["\"Template\" = \"win10_64\"", "\"WineArch\" = \"win64\"", "\"Runtime\" = \"fake\"", "\"RuntimeStamp\"", "\"BottleID\""] {
        assert!(conf.contains(needle), "missing {needle} in\n{conf}");
    }
    // First bottle becomes the default.
    assert_eq!(f.ok(&["bottle", "default"]).trim(), "Games");
    assert!(f.ok(&["bottle", "list"]).contains("* Games"));

    // Settings and env.
    f.ok(&["bottle", "set", "Games", "sync", "msync"]);
    f.ok(&["bottle", "env-var", "Games", "MY_FLAG=on"]);
    f.ok(&["bottle", "dll", "Games", "mshtml=d"]);
    let env = f.ok(&["env"]);
    assert!(env.contains("WINEMSYNC=1") && env.contains("MY_FLAG=on") && env.contains("CR_BOTTLE=Games"), "{env}");
    assert!(env.contains("mshtml=d"), "{env}");

    // Run: no upgrade (stamp matches), env reaches the program.
    f.ok(&["run", "notepad.exe", "readme.txt"]);
    let run_env = fs::read_to_string(b.join("last-env.txt")).unwrap();
    assert!(run_env.contains(&format!("WINEPREFIX={}", b.display())), "{run_env}");
    assert!(run_env.contains("CR_ACTIVE_GRAPHICS_BACKEND=wined3d"));
    assert!(run_env.contains("ROSETTA_ADVERTISE_AVX=1"));
    let calls = fs::read_to_string(b.join("calls.log")).unwrap();
    assert!(calls.ends_with("wine notepad.exe readme.txt\n"), "{calls}");
    assert!(!calls.contains("wineboot -u"));

    // Exit codes propagate.
    let out = Command::new(env!("CARGO_BIN_EXE_crossreverse"))
        .args(["run", "fail.exe"])
        .env("CROSSREVERSE_HOME", f.path().join("home"))
        .env("CROSSREVERSE_NO_DISCOVERY", "1")
        .env("FAKE_EXIT", "3")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));

    // Quit and rename keep working through the default link.
    f.ok(&["quit"]);
    assert!(fs::read_to_string(b.join("calls.log")).unwrap().ends_with("wineserver -k\n"));
    f.ok(&["bottle", "rename", "Games", "Play"]);
    assert_eq!(f.ok(&["bottle", "default"]).trim(), "Play");

    // Delete needs --yes and goes to the Trash.
    assert!(f.err(&["bottle", "delete", "Play"]).contains("--yes"));
    f.ok(&["bottle", "delete", "Play", "--yes"]);
    assert!(f.path().join(".Trash/Play (crossreverse bottle)/bottle.conf").is_file());
    assert!(f.ok(&["bottle", "list"]).contains("No bottles"));
}

#[test]
fn runtime_change_triggers_wineboot_update() {
    let f = Fixture::new(&["wined3d.so"]);
    f.ok(&["runtime", "add", "fake", f.path().join("runtime").to_str().unwrap()]);
    f.ok(&["bottle", "create", "b"]);
    // Simulate a runtime update by clearing the stamp.
    let conf_path = f.bottle("b").join("bottle.conf");
    let conf = fs::read_to_string(&conf_path).unwrap();
    let conf: String = conf.lines().filter(|l| !l.contains("RuntimeStamp")).map(|l| format!("{l}\n")).collect();
    fs::write(&conf_path, conf).unwrap();

    let dry = f.ok(&["run", "--dry-run", "cmd", "/c", "ver"]);
    assert!(dry.contains("upgrade:  wineboot -u first") && dry.contains("command:"), "{dry}");
    f.ok(&["run", "cmd", "/c", "ver"]);
    let calls = fs::read_to_string(f.bottle("b").join("calls.log")).unwrap();
    assert!(calls.ends_with("wine wineboot -u\nwineserver -w\nwine cmd /c ver\n"), "{calls}");
    assert!(fs::read_to_string(&conf_path).unwrap().contains("RuntimeStamp"));
}

#[test]
fn dxvk_backend_links_dlls_and_falls_back_cleanly() {
    let f = Fixture::new(&["wined3d.so", "winevulkan.so"]);
    f.ok(&["runtime", "add", "fake", f.path().join("runtime").to_str().unwrap()]);
    f.ok(&["bottle", "create", "g"]);

    // Asking for dxvk before registering it warns and falls back.
    f.ok(&["bottle", "set", "g", "graphics", "dxvk"]);
    let out = f.cr(&["run", "--dry-run", "game.exe"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("falling back to wined3d"));

    let dxvk = f.path().join("dxvk-2.4");
    fs::create_dir_all(dxvk.join("x64")).unwrap();
    fs::create_dir_all(dxvk.join("x32")).unwrap();
    for d in ["x64", "x32"] {
        for dll in ["d3d11.dll", "dxgi.dll"] {
            fs::write(dxvk.join(d).join(dll), format!("dxvk {d}")).unwrap();
        }
    }
    f.ok(&["component", "add", "dxvk", dxvk.to_str().unwrap()]);
    let sys32 = f.bottle("g").join("drive_c/windows/system32");
    fs::write(sys32.join("d3d11.dll"), "placeholder").unwrap();

    f.ok(&["run", "game.exe"]);
    assert_eq!(fs::read_to_string(sys32.join("d3d11.dll")).unwrap(), "dxvk x64");
    assert_eq!(fs::read_to_string(f.bottle("g").join("drive_c/windows/syswow64/dxgi.dll")).unwrap(), "dxvk x32");
    let env = fs::read_to_string(f.bottle("g").join("last-env.txt")).unwrap();
    assert!(env.contains("CR_ACTIVE_GRAPHICS_BACKEND=dxvk"), "{env}");
    assert!(env.contains("WINEDLLOVERRIDES=d3d11,dxgi=n,b"), "{env}");

    // Back to auto: links removed, placeholder restored.
    f.ok(&["bottle", "set", "g", "graphics", "auto"]);
    f.ok(&["run", "game.exe"]);
    assert_eq!(fs::read_to_string(sys32.join("d3d11.dll")).unwrap(), "placeholder");
    assert!(!sys32.join("dxgi.dll").exists());
}

#[test]
fn helpful_errors() {
    let f = Fixture::new(&[]);
    assert!(f.err(&["run", "x.exe"]).contains("no default bottle"));
    assert!(f.err(&["bottle", "create", "x"]).contains("no Wine runtime available"));
    f.ok(&["runtime", "add", "fake", f.path().join("runtime").to_str().unwrap()]);
    assert!(f.err(&["bottle", "create", "x", "--template", "win95"]).contains("unknown template"));
    assert!(f.err(&["bottle", "create", "default"]).contains("reserved"));
    assert!(f.err(&["bottle", "set", "nope", "graphics", "dxvk"]).contains("not found"));
    let bad = f.path().join("not-wine");
    fs::create_dir_all(&bad).unwrap();
    assert!(f.err(&["runtime", "add", "bad", bad.to_str().unwrap()]).contains("not a usable Wine runtime"));
}
