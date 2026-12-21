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
    [ -e "$WINEPREFIX/dosdevices/c:" ] || ln -s ../drive_c "$WINEPREFIX/dosdevices/c:"
    echo "arch=$WINEARCH" > "$WINEPREFIX/wineboot.txt"
    printf 'WINE REGISTRY Version 2\n' > "$WINEPREFIX/user.reg" ;;
  winecfg) echo "$3" > "$WINEPREFIX/winver.txt" ;;
  *) env | sort > "$WINEPREFIX/last-env.txt"
     [ -n "$FAKE_ERR" ] && echo "$FAKE_ERR" >&2
     exit "${FAKE_EXIT:-0}" ;;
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
        assert!(
            !out.status.success(),
            "crossreverse {args:?} unexpectedly succeeded"
        );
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
    assert!(
        list.contains("fake") && list.contains("wow64") && list.contains("vulkan"),
        "{list}"
    );

    // Create: wineboot --init with WINEARCH, winecfg -v, wineserver -w.
    f.ok(&[
        "bottle",
        "create",
        "Games",
        "--template",
        "win10_64",
        "--description",
        "Test games",
    ]);
    let b = f.bottle("Games");
    assert_eq!(
        fs::read_to_string(b.join("wineboot.txt")).unwrap().trim(),
        "arch=win64"
    );
    assert_eq!(
        fs::read_to_string(b.join("winver.txt")).unwrap().trim(),
        "win10"
    );
    let calls = fs::read_to_string(b.join("calls.log")).unwrap();
    assert_eq!(
        calls,
        "wine wineboot --init\nwine winecfg -v win10\nwineserver -w\n"
    );
    let conf = fs::read_to_string(b.join("bottle.conf")).unwrap();
    for needle in [
        "\"Template\" = \"win10_64\"",
        "\"WineArch\" = \"win64\"",
        "\"Runtime\" = \"fake\"",
        "\"RuntimeStamp\"",
        "\"BottleID\"",
    ] {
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
    assert!(
        env.contains("WINEMSYNC=1")
            && env.contains("MY_FLAG=on")
            && env.contains("CR_BOTTLE=Games"),
        "{env}"
    );
    assert!(env.contains("mshtml=d"), "{env}");

    // Run: no upgrade (stamp matches), env reaches the program.
    f.ok(&["run", "notepad.exe", "readme.txt"]);
    let run_env = fs::read_to_string(b.join("last-env.txt")).unwrap();
    assert!(
        run_env.contains(&format!("WINEPREFIX={}", b.display())),
        "{run_env}"
    );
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
    assert!(fs::read_to_string(b.join("calls.log"))
        .unwrap()
        .ends_with("wineserver -k\n"));
    f.ok(&["bottle", "rename", "Games", "Play"]);
    assert_eq!(f.ok(&["bottle", "default"]).trim(), "Play");

    // Delete needs --yes and goes to the Trash.
    assert!(f.err(&["bottle", "delete", "Play"]).contains("--yes"));
    f.ok(&["bottle", "delete", "Play", "--yes"]);
    assert!(f
        .path()
        .join(".Trash/Play (crossreverse bottle)/bottle.conf")
        .is_file());
    assert!(f.ok(&["bottle", "list"]).contains("No bottles"));
}

#[test]
fn runtime_change_triggers_wineboot_update() {
    let f = Fixture::new(&["wined3d.so"]);
    f.ok(&[
        "runtime",
        "add",
        "fake",
        f.path().join("runtime").to_str().unwrap(),
    ]);
    f.ok(&["bottle", "create", "b"]);
    // Simulate a runtime update by clearing the stamp.
    let conf_path = f.bottle("b").join("bottle.conf");
    let conf = fs::read_to_string(&conf_path).unwrap();
    let conf: String = conf
        .lines()
        .filter(|l| !l.contains("RuntimeStamp"))
        .map(|l| format!("{l}\n"))
        .collect();
    fs::write(&conf_path, conf).unwrap();

    let dry = f.ok(&["run", "--dry-run", "cmd", "/c", "ver"]);
    assert!(
        dry.contains("upgrade:  wineboot -u first") && dry.contains("command:"),
        "{dry}"
    );
    f.ok(&["run", "cmd", "/c", "ver"]);
    let calls = fs::read_to_string(f.bottle("b").join("calls.log")).unwrap();
    assert!(
        calls.ends_with("wine wineboot -u\nwineserver -w\nwine cmd /c ver\n"),
        "{calls}"
    );
    assert!(fs::read_to_string(&conf_path)
        .unwrap()
        .contains("RuntimeStamp"));
}

#[test]
fn dxvk_backend_links_dlls_and_falls_back_cleanly() {
    let f = Fixture::new(&["wined3d.so", "winevulkan.so"]);
    f.ok(&[
        "runtime",
        "add",
        "fake",
        f.path().join("runtime").to_str().unwrap(),
    ]);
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
    assert_eq!(
        fs::read_to_string(sys32.join("d3d11.dll")).unwrap(),
        "dxvk x64"
    );
    assert_eq!(
        fs::read_to_string(f.bottle("g").join("drive_c/windows/syswow64/dxgi.dll")).unwrap(),
        "dxvk x32"
    );
    let env = fs::read_to_string(f.bottle("g").join("last-env.txt")).unwrap();
    assert!(env.contains("CR_ACTIVE_GRAPHICS_BACKEND=dxvk"), "{env}");
    assert!(env.contains("WINEDLLOVERRIDES=d3d11,dxgi=n,b"), "{env}");

    // Back to auto: links removed, placeholder restored.
    f.ok(&["bottle", "set", "g", "graphics", "auto"]);
    f.ok(&["run", "game.exe"]);
    assert_eq!(
        fs::read_to_string(sys32.join("d3d11.dll")).unwrap(),
        "placeholder"
    );
    assert!(!sys32.join("dxgi.dll").exists());
}

#[test]
fn helpful_errors() {
    let f = Fixture::new(&[]);
    assert!(f.err(&["run", "x.exe"]).contains("no default bottle"));
    assert!(f
        .err(&["bottle", "create", "x"])
        .contains("no Wine runtime available"));
    f.ok(&[
        "runtime",
        "add",
        "fake",
        f.path().join("runtime").to_str().unwrap(),
    ]);
    assert!(f
        .err(&["bottle", "create", "x", "--template", "win95"])
        .contains("unknown template"));
    assert!(f.err(&["bottle", "create", "default"]).contains("reserved"));
    assert!(f
        .err(&["bottle", "set", "nope", "graphics", "dxvk"])
        .contains("not found"));
    let bad = f.path().join("not-wine");
    fs::create_dir_all(&bad).unwrap();
    assert!(f
        .err(&["runtime", "add", "bad", bad.to_str().unwrap()])
        .contains("not a usable Wine runtime"));
}

#[test]
fn failed_runs_say_why() {
    let f = Fixture::new(&["wined3d.so"]);
    f.ok(&[
        "runtime",
        "add",
        "fake",
        f.path().join("runtime").to_str().unwrap(),
    ]);
    f.ok(&["bottle", "create", "b"]);
    let run = |err: &str, code: &str| {
        Command::new(env!("CARGO_BIN_EXE_crossreverse"))
            .args(["run", "app.exe"])
            .env("CROSSREVERSE_HOME", f.path().join("home"))
            .env("CROSSREVERSE_NO_DISCOVERY", "1")
            .env("HOME", f.path())
            .env("FAKE_ERR", err)
            .env("FAKE_EXIT", code)
            .output()
            .unwrap()
    };

    // A named cause, with what to try and where the log is.
    let out = run(
        "err:module:import_dll Library MSVCP140.dll (which is needed by app.exe) not found",
        "1",
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        err.contains("did not run") && err.contains("MSVCP140.dll") && err.contains("vcrun2022"),
        "{err}"
    );
    let log = err
        .lines()
        .find_map(|l| l.strip_prefix("Log: "))
        .expect(&err);
    assert!(Path::new(log).exists());

    // No output at all still produces an explanation.
    let out = run("", "9");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("exit code 9"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // A clean run is silent.
    let out = run("", "0");
    assert!(out.status.success() && out.stderr.is_empty());
}

/// Unicode .lnk with a LinkInfo local base path (MS-SHLLINK).
fn lnk_bytes(target: &str) -> Vec<u8> {
    let mut d = vec![0u8; 0x4c];
    d[0..4].copy_from_slice(&0x4cu32.to_le_bytes());
    d[0x14..0x18].copy_from_slice(&(0x2u32 | 0x80).to_le_bytes());
    let mut li = vec![0u8; 0x1c];
    let mut base = target.as_bytes().to_vec();
    base.push(0);
    li[4..8].copy_from_slice(&0x1cu32.to_le_bytes());
    li[8..12].copy_from_slice(&1u32.to_le_bytes());
    li[16..20].copy_from_slice(&0x1cu32.to_le_bytes());
    li[24..28].copy_from_slice(&((0x1c + base.len()) as u32).to_le_bytes());
    li.extend_from_slice(&base);
    li.push(0);
    let n = li.len() as u32;
    li[0..4].copy_from_slice(&n.to_le_bytes());
    d.extend_from_slice(&li);
    d
}

#[test]
fn sync_creates_and_removes_launcher_apps() {
    let f = Fixture::new(&["wined3d.so"]);
    f.ok(&[
        "runtime",
        "add",
        "fake",
        f.path().join("runtime").to_str().unwrap(),
    ]);
    f.ok(&["bottle", "create", "apps"]);
    let b = f.bottle("apps");
    fs::create_dir_all(b.join("drive_c/Tools")).unwrap();
    fs::write(b.join("drive_c/Tools/tool.exe"), b"MZ").unwrap();
    let sm = b.join("drive_c/ProgramData/Microsoft/Windows/Start Menu/Programs/Tools");
    fs::create_dir_all(&sm).unwrap();
    fs::write(sm.join("Tool.lnk"), lnk_bytes("C:\\Tools\\tool.exe")).unwrap();
    fs::write(
        sm.join("Uninstall Tool.lnk"),
        lnk_bytes("C:\\Tools\\unins000.exe"),
    )
    .unwrap();

    let menus = f.ok(&["bottle", "menus", "apps"]);
    assert!(
        menus.contains("Tools/Tool  -> C:\\Tools\\tool.exe") && !menus.contains("Uninstall"),
        "{menus}"
    );
    let out = f.ok(&["bottle", "sync", "apps"]);
    assert!(out.contains("1 launchers created"), "{out}");
    let app = f.path().join("home/Applications/apps/Tool.app");
    let script = Command::new("/usr/bin/osadecompile")
        .arg(app.join("Contents/Resources/Scripts/main.scpt"))
        .output()
        .unwrap();
    let script = String::from_utf8_lossy(&script.stdout);
    assert!(
        script.contains("start --detach --bottle 'apps'") && script.contains("Tool.lnk"),
        "{script}"
    );
    assert!(f.ok(&["bottle", "sync", "apps"]).contains("1 unchanged"));
    assert!(b.join("desktopdata/menus.json").is_file());

    // Shortcut removed -> launcher removed.
    fs::remove_file(sm.join("Tool.lnk")).unwrap();
    assert!(f.ok(&["bottle", "sync", "apps"]).contains("1 removed"));
    assert!(!app.exists());

    // Manual launcher + delete removes it.
    f.ok(&[
        "bottle",
        "launcher",
        "apps",
        "C:\\Tools\\tool.exe",
        "--title",
        "My Tool",
    ]);
    assert!(f.path().join("home/Applications/apps/My Tool.app").exists());
}

#[test]
fn archive_restore_copy() {
    let f = Fixture::new(&["wined3d.so"]);
    f.ok(&[
        "runtime",
        "add",
        "fake",
        f.path().join("runtime").to_str().unwrap(),
    ]);
    f.ok(&["bottle", "create", "orig"]);
    fs::write(f.bottle("orig").join("drive_c/note.txt"), "hi").unwrap();
    let arc = f.path().join("orig.crbottle");
    f.ok(&["bottle", "archive", "orig", arc.to_str().unwrap()]);
    f.ok(&["bottle", "restore", arc.to_str().unwrap(), "--as", "back"]);
    f.ok(&["bottle", "copy", "orig", "twin"]);
    for n in ["back", "twin"] {
        assert_eq!(
            fs::read_to_string(f.bottle(n).join("drive_c/note.txt")).unwrap(),
            "hi"
        );
    }
    let list = f.ok(&["bottle", "list"]);
    assert!(
        list.contains("back") && list.contains("twin") && list.contains("orig"),
        "{list}"
    );
}

#[test]
fn install_recipe_with_dependency_hooks_and_compat() {
    let f = Fixture::new(&["wined3d.so"]);
    f.ok(&[
        "runtime",
        "add",
        "fake",
        f.path().join("runtime").to_str().unwrap(),
    ]);
    // Hook records events.
    let hooks = f.path().join("home/scripts.d");
    fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("10.record");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\necho \"$1 $3\" >> {}\n",
            f.path().join("hooks.log").display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

    let setup = f.path().join("setup.exe");
    fs::write(&setup, "installer").unwrap();
    let dep_setup = f.path().join("dep.exe");
    fs::write(&dep_setup, "dep").unwrap();
    let recipes = f.path().join("home/recipes");
    fs::create_dir_all(&recipes).unwrap();
    fs::write(
        recipes.join("dep.toml"),
        format!("id = \"testdep\"\nname = \"Test Dep\"\ncomponent = true\n[installer]\nurl = \"file://{}\"\nargs = [\"/q\"]\n", dep_setup.display()),
    )
    .unwrap();
    let app = f.path().join("app.toml");
    fs::write(
        &app,
        format!(
            r#"id = "testapp"
name = "Test App"
template = "win10_64"
dependencies = ["testdep"]
sync = "msync"
env = {{ APP_MODE = "fast" }}
dll_overrides = {{ mshtml = "d" }}
[installer]
url = "file://{}"
args = ["/S"]
[[registry]]
when = "post"
content = """
[HKEY_CURRENT_USER\\Software\\TestApp]
"Installed"="1"
"""
[[launchers]]
name = "Test App"
exe = 'C:\Program Files\Test\app.exe'
[[compat]]
id = "testapp-rule"
exe = "app.exe"
env = {{ RULE_ON = "1" }}
"#,
            setup.display()
        ),
    )
    .unwrap();

    assert!(f
        .ok(&["recipes", "show", app.to_str().unwrap()])
        .contains("plan:      testdep -> testapp"));
    let out = f.cr(&["install", app.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(stderr.contains("no pinned checksum"), "{stderr}");
    let b = f.bottle("Test App");
    let calls = fs::read_to_string(b.join("calls.log")).unwrap();
    let dep_pos = calls.find("dep.exe /q").expect("dependency ran");
    let app_pos = calls.find("setup.exe /S").expect("app installer ran");
    assert!(dep_pos < app_pos, "{calls}");
    assert!(calls.contains("wine regedit /S Z:"), "{calls}");
    let conf = fs::read_to_string(b.join("bottle.conf")).unwrap();
    for needle in [
        "[Recipes]",
        "\"testdep\"",
        "\"testapp\"",
        "\"WINEMSYNC\" = \"1\"",
        "\"APP_MODE\" = \"fast\"",
        "\"mshtml\" = \"d\"",
    ] {
        assert!(conf.contains(needle), "missing {needle}\n{conf}");
    }
    assert!(b
        .join("drive_c/ProgramData/Microsoft/Windows/Start Menu/Programs/Test App.lnk")
        .is_file());
    assert!(f
        .ok(&[
            "compat",
            "check",
            "-b",
            "Test App",
            "C:\\Program Files\\Test\\app.exe"
        ])
        .contains("testapp-rule"));
    let hooks_log = fs::read_to_string(f.path().join("hooks.log")).unwrap();
    assert!(
        hooks_log.contains("create win10_64") && hooks_log.contains("install testapp"),
        "{hooks_log}"
    );

    // Installing again into the same bottle skips the dependency.
    let out = f.cr(&["install", app.to_str().unwrap(), "--bottle", "Test App"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("Already present: testdep"));
}

#[test]
fn unlisted_install_and_recipe_listing() {
    let f = Fixture::new(&["wined3d.so"]);
    f.ok(&[
        "runtime",
        "add",
        "fake",
        f.path().join("runtime").to_str().unwrap(),
    ]);
    let list = f.ok(&["recipes", "list"]);
    assert!(
        list.contains("steam") && !list.contains("vcrun2022"),
        "{list}"
    );
    assert!(f.ok(&["recipes", "list", "--all"]).contains("vcrun2022"));
    assert!(f.ok(&["recipes", "search", "zip"]).contains("7zip"));
    let setup = f.path().join("MySetup.exe");
    fs::write(&setup, "x").unwrap();
    f.ok(&[
        "install",
        "--installer",
        setup.to_str().unwrap(),
        "--installer-arg",
        "/VERYSILENT",
        "--new-bottle",
        "Mine",
    ]);
    let calls = fs::read_to_string(f.bottle("Mine").join("calls.log")).unwrap();
    assert!(calls.contains("MySetup.exe /VERYSILENT"), "{calls}");
    assert!(fs::read_to_string(f.bottle("Mine").join("bottle.conf"))
        .unwrap()
        .contains("\"unlisted\""));
    assert!(f.err(&["install"]).contains("--installer"));
}

/// A fake runtime with one recipe at `home/recipes/t.toml` and its installer.
fn recipe_fixture(recipe_body: &str) -> Fixture {
    let f = Fixture::new(&["wined3d.so"]);
    f.ok(&[
        "runtime",
        "add",
        "fake",
        f.path().join("runtime").to_str().unwrap(),
    ]);
    let setup = f.path().join("setup.exe");
    fs::write(&setup, "installer").unwrap();
    let recipes = f.path().join("home/recipes");
    fs::create_dir_all(&recipes).unwrap();
    fs::write(
        recipes.join("t.toml"),
        recipe_body.replace("URL", &format!("file://{}", setup.display())),
    )
    .unwrap();
    f.ok(&["bottle", "create", "T", "--template", "win10_64"]);
    f
}

impl Fixture {
    fn install_t(&self, installer_exit: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_crossreverse"))
            .args(["install", "t", "--bottle", "T"])
            .env("CROSSREVERSE_HOME", self.path().join("home"))
            .env("CROSSREVERSE_NO_DISCOVERY", "1")
            .env("HOME", self.path())
            .env("FAKE_EXIT", installer_exit)
            .output()
            .unwrap()
    }

    fn read(&self, bottle_file: &str) -> String {
        fs::read_to_string(self.bottle("T").join(bottle_file)).unwrap()
    }
}

const NEEDS_DLL: &str = r#"id = "t"
name = "T"
dll_overrides = { mscoree = "n" }
[installer]
url = "URL"
winver = "win7"
ok_exit_codes = [0, 3010]
[verify]
native_dlls = ['C:\windows\system32\d3dx9_43.dll']
"#;

/// Wine's stand-in DLL: the signature sits right after the DOS header.
fn write_dll(f: &Fixture, signature: &[u8]) {
    let mut bytes = vec![0u8; 0x40];
    bytes[..2].copy_from_slice(b"MZ");
    bytes.extend_from_slice(signature);
    bytes.resize(0x80, 0);
    let dir = f.bottle("T").join("drive_c/windows/system32");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("d3dx9_43.dll"), bytes).unwrap();
}

#[test]
fn truncated_reboot_exit_code_succeeds_and_restarts() {
    let f = recipe_fixture(NEEDS_DLL);
    write_dll(&f, b"real code");
    // 3010 as Wine reports it.
    let out = f.install_t("194");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(f.read("calls.log").contains("wine wineboot -r"));
    assert_eq!(f.read("winver.txt").trim(), "win10");
    assert!(f.read("bottle.conf").contains("\"mscoree\""));
}

#[test]
fn failed_installer_restores_windows_version_and_overrides() {
    let f = recipe_fixture(NEEDS_DLL);
    let out = f.install_t("67"); // 1603
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("exit code 67"), "{err}");
    let calls = f.read("calls.log");
    assert!(calls.contains("winecfg -v win7"), "{calls}");
    assert_eq!(f.read("winver.txt").trim(), "win10");
    let conf = f.read("bottle.conf");
    assert!(
        !conf.contains("mscoree") && !conf.contains("\"t\""),
        "{conf}"
    );
}

#[test]
fn silent_no_op_fails_verification() {
    let f = recipe_fixture(NEEDS_DLL);
    for signature in [&b"Wine builtin DLL"[..], b"Wine placeholder DLL"] {
        write_dll(&f, signature);
        let out = f.install_t("0");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success());
        assert!(err.contains("still Wine's own DLL"), "{err}");
        assert!(!f.read("bottle.conf").contains("mscoree"));
    }
}

#[test]
fn dependency_recorded_but_missing_is_installed_again() {
    let f = recipe_fixture(
        r#"id = "t"
name = "T"
[installer]
url = "URL"
[verify]
files = ['C:\marker.txt']
"#,
    );
    let marker = f.bottle("T").join("drive_c/marker.txt");
    fs::write(&marker, "x").unwrap();
    assert!(f.install_t("0").status.success());
    fs::write(
        f.path().join("home/recipes/app.toml"),
        "id = \"app\"\nname = \"App\"\ndependencies = [\"t\"]\n",
    )
    .unwrap();
    let out = f.ok(&["install", "app", "--bottle", "T"]);
    assert!(out.contains("Already present: t"), "{out}");
    fs::remove_file(&marker).unwrap();
    let err = f.err(&["install", "app", "--bottle", "T"]);
    assert!(err.contains("marker.txt"), "{err}");
}
