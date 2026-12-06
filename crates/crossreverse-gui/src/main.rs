//! CrossReverse desktop app. Like CrossOver's GUI, it is a thin client over
//! the same core engine the `crossreverse` CLI uses: bottles, launchers,
//! recipes, runtimes and settings all go through `crossreverse-core`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod tasks;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use crossreverse_core::bottle::{SECTION_DLL, SECTION_ENV};
use crossreverse_core::desktop::{self, MenuEntry};
use crossreverse_core::doctor::{self, Check, Status};
use crossreverse_core::install::{InstallRequest, Installer, Progress, Target};
use crossreverse_core::launcher::cli_executable;
use crossreverse_core::recipe::Catalog;
use crossreverse_core::settings::user_dir;
use crossreverse_core::{
    provision, template, update, Bottle, BottleStore, GraphicsBackend, LaunchOptions, Launcher,
    RunMode, RuntimeRegistry, Settings,
};
use eframe::egui::{self, Color32, RichText, Vec2};
use tasks::{TaskLog, Tasks};

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("CrossReverse")
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([820.0, 520.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "CrossReverse",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}

/// Everything loaded from disk; cheap to clone into worker threads.
#[derive(Clone)]
struct Ctx {
    settings: Settings,
    store: BottleStore,
    runtimes: RuntimeRegistry,
}

impl Ctx {
    fn load() -> Result<Self, String> {
        let dir = user_dir();
        let settings = Settings::load(&dir).map_err(|e| e.to_string())?;
        let store = BottleStore::new(settings.bottle_roots());
        let runtimes = RuntimeRegistry::load(&dir).map_err(|e| e.to_string())?;
        Ok(Ctx {
            settings,
            store,
            runtimes,
        })
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum View {
    Bottles,
    Install,
    Runtimes,
    Settings,
}

#[derive(Default)]
struct NewBottleForm {
    name: String,
    template: String,
    runtime: String,
    description: String,
}

struct RunForm {
    bottle: String,
    program: String,
    args: String,
}

#[derive(Default)]
struct InstallForm {
    search: String,
    selected: Option<String>,
    new_bottle: bool,
    new_name: String,
    existing: String,
    installer_file: Option<PathBuf>,
    unlisted_args: String,
}

struct App {
    ctx: Ctx,
    load_error: Option<String>,
    catalog: Catalog,
    view: View,
    bottles: Vec<Bottle>,
    default_bottle: Option<String>,
    selected: Option<String>,
    menus: HashMap<String, Vec<MenuEntry>>,
    icons: HashMap<PathBuf, Option<egui::TextureHandle>>,
    tasks: Tasks,
    new_bottle: Option<NewBottleForm>,
    run_form: Option<RunForm>,
    confirm_delete: Option<String>,
    rename: Option<(String, String)>,
    copy: Option<(String, String)>,
    dropped: Option<PathBuf>,
    install: InstallForm,
    runtime_name: String,
    runtime_source: String,
    component_name: String,
    component_source: String,
    doctor: Vec<Check>,
    env_key: String,
    env_val: String,
    dll_key: String,
    dll_val: String,
    feed_url: String,
    status: String,
    /// Debug: `CROSSREVERSE_GUI_SCREENSHOT=out.png` saves one frame and quits.
    screenshot: Option<PathBuf>,
    frames: u32,
    auto_create: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx
            .set_pixels_per_point(cc.egui_ctx.pixels_per_point().max(1.0));
        let (ctx, load_error) = match Ctx::load() {
            Ok(c) => (c, None),
            Err(e) => {
                let dir = std::env::temp_dir().join("crossreverse-fallback");
                let settings = Settings::load(&dir).expect("empty settings");
                let store = BottleStore::new(settings.bottle_roots());
                let runtimes = RuntimeRegistry::load(&dir).expect("empty registry");
                (
                    Ctx {
                        settings,
                        store,
                        runtimes,
                    },
                    Some(e),
                )
            }
        };
        let feed_url = update::feed_url(&ctx.settings).unwrap_or_default();
        let mut app = App {
            catalog: Catalog::load(&ctx.settings.user_dir),
            ctx,
            load_error,
            view: View::Bottles,
            bottles: Vec::new(),
            default_bottle: None,
            selected: None,
            menus: HashMap::new(),
            icons: HashMap::new(),
            tasks: Tasks::new(cc.egui_ctx.clone()),
            new_bottle: None,
            run_form: None,
            confirm_delete: None,
            rename: None,
            copy: None,
            dropped: None,
            install: InstallForm {
                new_bottle: true,
                ..Default::default()
            },
            runtime_name: String::new(),
            runtime_source: String::new(),
            component_name: "dxvk".into(),
            component_source: String::new(),
            doctor: Vec::new(),
            env_key: String::new(),
            env_val: String::new(),
            dll_key: String::new(),
            dll_val: String::new(),
            feed_url,
            status: String::new(),
            screenshot: std::env::var_os("CROSSREVERSE_GUI_SCREENSHOT").map(PathBuf::from),
            frames: 0,
            auto_create: false,
        };
        app.view = match std::env::var("CROSSREVERSE_GUI_VIEW").as_deref() {
            Ok("install") => View::Install,
            Ok("runtimes") => View::Runtimes,
            Ok("settings") => View::Settings,
            _ => View::Bottles,
        };
        // Debug: create a bottle through the normal dialog path at startup.
        if let Ok(name) = std::env::var("CROSSREVERSE_GUI_CREATE") {
            app.new_bottle = Some(NewBottleForm {
                name,
                template: "win10_64".into(),
                ..Default::default()
            });
            app.auto_create = true;
        }
        if let Ok(sel) = std::env::var("CROSSREVERSE_GUI_RECIPE") {
            app.install.new_name = app
                .catalog
                .get(&sel)
                .map(|r| r.name.clone())
                .unwrap_or_default();
            app.install.selected = Some(sel);
        }
        app.refresh();
        app.doctor = doctor::run(&app.ctx.settings, &app.ctx.store, &app.ctx.runtimes);
        app
    }

    /// Reloads settings, runtimes and bottles from disk.
    fn refresh(&mut self) {
        if let Ok(c) = Ctx::load() {
            self.ctx = c;
        }
        self.catalog = Catalog::load(&self.ctx.settings.user_dir);
        self.bottles = self.ctx.store.list().unwrap_or_default();
        self.default_bottle = self.ctx.store.default_name().ok().flatten();
        self.menus.clear();
        if self
            .selected
            .as_ref()
            .is_none_or(|s| !self.bottles.iter().any(|b| &b.name == s))
        {
            self.selected = self
                .default_bottle
                .clone()
                .or_else(|| self.bottles.first().map(|b| b.name.clone()));
        }
    }

    fn bottle(&self, name: &str) -> Option<&Bottle> {
        self.bottles.iter().find(|b| b.name == name)
    }

    fn menus_for(&mut self, b: &Bottle) -> Vec<MenuEntry> {
        if !self.menus.contains_key(&b.name) {
            let mut m = desktop::load_menus(b);
            if m.is_empty() {
                m = desktop::scan(b);
            }
            self.menus.insert(b.name.clone(), m);
        }
        self.menus[&b.name].clone()
    }

    fn icon(&mut self, ctx: &egui::Context, png: &Path) -> Option<egui::TextureHandle> {
        if let Some(t) = self.icons.get(png) {
            return t.clone();
        }
        let tex = image::open(png).ok().map(|img| {
            let img = img.to_rgba8();
            let size = [img.width() as usize, img.height() as usize];
            ctx.load_texture(
                png.to_string_lossy(),
                egui::ColorImage::from_rgba_unmultiplied(size, &img),
                egui::TextureOptions::LINEAR,
            )
        });
        self.icons.insert(png.to_path_buf(), tex.clone());
        tex
    }

    // ---------- actions ----------

    fn spawn<F>(&mut self, title: impl Into<String>, job: F)
    where
        F: FnOnce(Ctx, &TaskLog) -> Result<String, String> + Send + 'static,
    {
        let ctx = self.ctx.clone();
        self.tasks.spawn(title.into(), move |log| job(ctx, log));
    }

    fn launch(&mut self, bottle: &str, mode: RunMode, detach: bool, title: String) {
        let bottle = bottle.to_string();
        self.spawn(title, move |c, log| {
            let launcher = Launcher::new(&c.settings, &c.store, &c.runtimes);
            let opts = LaunchOptions {
                detach,
                ..Default::default()
            };
            let p = launcher
                .prepare(Some(&bottle), mode, &opts)
                .map_err(|e| e.to_string())?;
            for w in &p.warnings {
                log.line(format!("warning: {w}"));
            }
            if let Some(r) = &p.compat_rule {
                log.line(format!("compatibility rule: {r}"));
            }
            log.line(format!("graphics: {}", p.backend));
            let status = launcher.execute(p).map_err(|e| e.to_string())?;
            if detach {
                Ok("started".into())
            } else {
                let b = c.store.open(Some(&bottle)).map_err(|e| e.to_string())?;
                if let Ok(r) = desktop::sync(&b, &c.settings.launchers_dir(), &cli_executable()) {
                    if !r.created.is_empty() {
                        log.line(format!("{} launcher(s) added", r.created.len()));
                    }
                }
                Ok(format!("exited ({status})"))
            }
        });
    }

    fn open_in_terminal(&mut self, bottle: &str) {
        let cli = cli_executable();
        let q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
        let mut cmd = format!("{} shell --bottle {}", q(&cli.to_string_lossy()), q(bottle));
        if let Some(h) = std::env::var_os("CROSSREVERSE_HOME") {
            cmd = format!("CROSSREVERSE_HOME={} {cmd}", q(&h.to_string_lossy()));
        }
        let script = format!(
            "tell application \"Terminal\"\nactivate\ndo script \"{}\"\nend tell",
            cmd.replace('\\', "\\\\").replace('"', "\\\"")
        );
        let _ = Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(script)
            .spawn();
    }

    fn save_bottle(&mut self, b: &Bottle) {
        match b.save() {
            Ok(()) => self.status = format!("Saved settings for '{}'", b.name),
            Err(e) => self.status = format!("Could not save: {e}"),
        }
        self.refresh();
    }

    // ---------- views ----------

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.heading("CrossReverse");
        ui.add_space(6.0);
        for (v, label) in [
            (View::Bottles, "Bottles"),
            (View::Install, "Install"),
            (View::Runtimes, "Runtimes"),
            (View::Settings, "Settings"),
        ] {
            if ui
                .selectable_label(self.view == v, RichText::new(label).size(15.0))
                .clicked()
            {
                self.view = v;
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new("BOTTLES").small().weak());
            if ui.small_button("+").on_hover_text("New bottle").clicked() {
                self.new_bottle = Some(NewBottleForm {
                    template: self.ctx.settings.default_template().to_string(),
                    ..Default::default()
                });
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("bottle-list")
            .show(ui, |ui| {
                let names: Vec<String> = self.bottles.iter().map(|b| b.name.clone()).collect();
                for name in names {
                    let star = if self.default_bottle.as_deref() == Some(name.as_str()) {
                        " ★"
                    } else {
                        ""
                    };
                    let sel = self.view == View::Bottles
                        && self.selected.as_deref() == Some(name.as_str());
                    if ui.selectable_label(sel, format!("{name}{star}")).clicked() {
                        self.selected = Some(name);
                        self.view = View::Bottles;
                    }
                }
                if self.bottles.is_empty() {
                    ui.weak("No bottles yet");
                }
            });
    }

    fn bottles_view(&mut self, ui: &mut egui::Ui) {
        let Some(name) = self.selected.clone() else {
            ui.vertical_centered(|ui| {
                ui.add_space(80.0);
                ui.heading("No bottle selected");
                ui.label("A bottle is a self-contained Windows environment.");
                if ui.button("Create a bottle").clicked() {
                    self.new_bottle = Some(NewBottleForm {
                        template: self.ctx.settings.default_template().to_string(),
                        ..Default::default()
                    });
                }
                ui.label("or drop a Windows installer (.exe / .msi) onto this window.");
            });
            return;
        };
        let Some(b) = self.bottle(&name).cloned() else {
            return;
        };
        ui.horizontal(|ui| {
            ui.heading(&b.name);
            ui.weak(format!(
                "{} · {} · runtime {}",
                b.template().unwrap_or("?"),
                b.arch().as_str(),
                b.runtime_name().unwrap_or("default")
            ));
        });
        if let Some(d) = b.description() {
            ui.label(d);
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Run Command…").clicked() {
                self.run_form = Some(RunForm {
                    bottle: b.name.clone(),
                    program: String::new(),
                    args: String::new(),
                });
            }
            if ui.button("Install Software…").clicked() {
                self.install.new_bottle = false;
                self.install.existing = b.name.clone();
                self.view = View::Install;
            }
            if ui.button("Open C: Drive").clicked() {
                let _ = Command::new("/usr/bin/open").arg(b.drive_c()).spawn();
            }
            if ui.button("Open Terminal").clicked() {
                self.open_in_terminal(&b.name);
            }
            if ui.button("Sync Launchers").clicked() {
                let n = b.name.clone();
                self.spawn(format!("Sync launchers: {n}"), move |c, _| {
                    let b = c.store.open(Some(&n)).map_err(|e| e.to_string())?;
                    let r = desktop::sync(&b, &c.settings.launchers_dir(), &cli_executable())
                        .map_err(|e| e.to_string())?;
                    Ok(format!(
                        "{} created, {} removed, {} unchanged",
                        r.created.len(),
                        r.removed.len(),
                        r.unchanged
                    ))
                });
            }
            if ui.button("Show Launchers in Finder").clicked() {
                let dir = self.ctx.settings.launchers_dir().join(&b.name);
                let _ = std::fs::create_dir_all(&dir);
                let _ = Command::new("/usr/bin/open").arg(dir).spawn();
            }
            if ui
                .button("Quit")
                .on_hover_text("Ask Windows programs to close")
                .clicked()
            {
                self.launch(
                    &b.name,
                    RunMode::Exe {
                        program: "wineboot".into(),
                        args: vec!["--end-session".into()],
                    },
                    false,
                    format!("Quit {}", b.name),
                );
            }
            if ui
                .button("Force Quit")
                .on_hover_text("Kill everything in this bottle")
                .clicked()
            {
                self.launch(
                    &b.name,
                    RunMode::Wineserver {
                        args: vec!["-k".into()],
                    },
                    false,
                    format!("Force quit {}", b.name),
                );
            }
            ui.menu_button("More", |ui| {
                if ui.button("Make Default").clicked() {
                    let _ = self.ctx.store.set_default(&b.name);
                    self.refresh();
                    ui.close();
                }
                if ui.button("Rename…").clicked() {
                    self.rename = Some((b.name.clone(), b.name.clone()));
                    ui.close();
                }
                if ui.button("Duplicate…").clicked() {
                    self.copy = Some((b.name.clone(), format!("{} copy", b.name)));
                    ui.close();
                }
                if ui.button("Archive…").clicked() {
                    if let Some(dest) = rfd::FileDialog::new()
                        .set_file_name(format!("{}.crbottle", b.name))
                        .save_file()
                    {
                        let n = b.name.clone();
                        self.spawn(format!("Archive {n}"), move |c, _| {
                            c.store.archive(&n, &dest).map_err(|e| e.to_string())?;
                            Ok(format!("saved {}", dest.display()))
                        });
                    }
                    ui.close();
                }
                ui.separator();
                if ui
                    .button(RichText::new("Delete Bottle…").color(Color32::LIGHT_RED))
                    .clicked()
                {
                    self.confirm_delete = Some(b.name.clone());
                    ui.close();
                }
            });
        });
        ui.separator();

        let ctx = ui.ctx().clone();
        egui::ScrollArea::vertical()
            .id_salt("bottle-view")
            .show(ui, |ui| {
                // Launchers grid.
                ui.label(RichText::new("Programs").strong());
                let entries: Vec<MenuEntry> = self
                    .menus_for(&b)
                    .into_iter()
                    .filter(|e| !e.hidden)
                    .collect();
                if entries.is_empty() {
                    ui.weak(
                        "No programs yet. Install software, or use Run Command to start a program.",
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    for e in entries {
                        let png = b.desktopdata().join("icons").join(format!("{}.png", e.id));
                        let tex = if png.is_file() {
                            self.icon(&ctx, &png)
                        } else {
                            None
                        };
                        let resp = ui
                            .allocate_ui(Vec2::new(96.0, 104.0), |ui| {
                                ui.vertical_centered(|ui| {
                                    let r = match &tex {
                                        Some(t) => ui.add(
                                            egui::Image::from_texture(t)
                                                .fit_to_exact_size(Vec2::splat(56.0))
                                                .sense(egui::Sense::click()),
                                        ),
                                        None => ui.add(
                                            egui::Button::new(RichText::new("▣").size(36.0))
                                                .min_size(Vec2::splat(56.0)),
                                        ),
                                    };
                                    ui.add(egui::Label::new(RichText::new(&e.name).small()).wrap());
                                    r
                                })
                                .inner
                            })
                            .inner;
                        let resp = resp.on_hover_text(e.target.clone().unwrap_or_default());
                        if resp.double_clicked() || resp.clicked() {
                            self.launch(
                                &b.name,
                                RunMode::Start {
                                    document: e.lnk.to_string_lossy().into_owned(),
                                },
                                true,
                                format!("Open {}", e.name),
                            );
                        }
                    }
                });
                ui.add_space(10.0);
                ui.collapsing("Windows tools", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (label, prog) in [
                            ("Wine Configuration", "winecfg"),
                            ("Registry Editor", "regedit"),
                            ("Task Manager", "taskmgr"),
                            ("Control Panel", "control"),
                            ("File Explorer", "explorer"),
                            ("Command Prompt", "wineconsole"),
                            ("Uninstall Programs", "uninstaller"),
                        ] {
                            if ui.button(label).clicked() {
                                self.launch(
                                    &b.name,
                                    RunMode::Exe {
                                        program: prog.into(),
                                        args: vec![],
                                    },
                                    true,
                                    format!("{label} ({})", b.name),
                                );
                            }
                        }
                    });
                });
                ui.add_space(6.0);
                egui::CollapsingHeader::new("Bottle settings")
                    .default_open(true)
                    .show(ui, |ui| self.bottle_settings(ui, &b));
            });
    }

    fn bottle_settings(&mut self, ui: &mut egui::Ui, b: &Bottle) {
        let mut b = b.clone();
        egui::Grid::new("bottle-settings")
            .num_columns(2)
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                ui.label("Graphics");
                let current = b.graphics_backend().ok().flatten();
                let label = current
                    .map(|g| g.to_string())
                    .unwrap_or_else(|| "auto".into());
                let rt = self
                    .ctx
                    .runtimes
                    .resolve(b.runtime_name(), self.ctx.settings.default_runtime())
                    .ok();
                egui::ComboBox::from_id_salt("graphics")
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        let auto_label = match &rt {
                            Some(r) => format!(
                                "auto ({})",
                                crossreverse_core::graphics::default_backend(r)
                            ),
                            None => "auto".into(),
                        };
                        if ui.selectable_label(current.is_none(), auto_label).clicked() {
                            b.set_graphics_backend(None);
                            self.save_bottle(&b);
                        }
                        for g in GraphicsBackend::ALL {
                            let usable = rt.as_ref().is_some_and(|r| {
                                crossreverse_core::graphics::resolve(
                                    g,
                                    r,
                                    b.arch() == crossreverse_core::WineArch::Win64,
                                    |n| self.ctx.runtimes.component(n),
                                )
                                .is_ok()
                            });
                            let text = if usable {
                                g.to_string()
                            } else {
                                format!("{g} (unavailable)")
                            };
                            if ui.selectable_label(current == Some(g), text).clicked() {
                                b.set_graphics_backend(Some(g));
                                self.save_bottle(&b);
                            }
                        }
                    });
                ui.end_row();

                ui.label("Sync");
                let mode = b.sync_mode();
                egui::ComboBox::from_id_salt("sync")
                    .selected_text(mode)
                    .show_ui(ui, |ui| {
                        for m in ["msync", "esync", "none"] {
                            if ui.selectable_label(mode == m, m).clicked() && b.set_sync(m).is_ok()
                            {
                                self.save_bottle(&b);
                            }
                        }
                    });
                ui.end_row();

                ui.label("Windows version");
                let winver = b.windows_version().unwrap_or("?").to_string();
                egui::ComboBox::from_id_salt("winver")
                    .selected_text(&winver)
                    .show_ui(ui, |ui| {
                        for v in ["win11", "win10", "win81", "win8", "win7", "vista", "winxp"] {
                            if ui.selectable_label(winver == v, v).clicked() {
                                let n = b.name.clone();
                                let v = v.to_string();
                                self.spawn(format!("Set Windows version {v}"), move |c, _| {
                                    let launcher =
                                        Launcher::new(&c.settings, &c.store, &c.runtimes);
                                    let p = launcher
                                        .prepare(
                                            Some(&n),
                                            RunMode::Exe {
                                                program: "winecfg".into(),
                                                args: vec!["-v".into(), v.clone()],
                                            },
                                            &LaunchOptions::default(),
                                        )
                                        .map_err(|e| e.to_string())?;
                                    launcher.execute(p).map_err(|e| e.to_string())?;
                                    let mut b =
                                        c.store.open(Some(&n)).map_err(|e| e.to_string())?;
                                    b.set_bottle_value("WindowsVersion", &v);
                                    b.save().map_err(|e| e.to_string())?;
                                    Ok(format!("now {v}"))
                                });
                            }
                        }
                    });
                ui.end_row();

                ui.label("Runtime");
                let rname = b.runtime_name().unwrap_or("").to_string();
                egui::ComboBox::from_id_salt("runtime")
                    .selected_text(if rname.is_empty() { "default" } else { &rname })
                    .show_ui(ui, |ui| {
                        for r in self.ctx.runtimes.list().into_iter().flatten() {
                            if ui.selectable_label(rname == r.name, &r.name).clicked() {
                                b.set_bottle_value("Runtime", &r.name);
                                self.save_bottle(&b);
                            }
                        }
                    });
                ui.end_row();

                ui.label("Description");
                let mut desc = b.description().unwrap_or("").to_string();
                if ui.text_edit_singleline(&mut desc).lost_focus()
                    && Some(desc.as_str()) != b.description()
                {
                    b.set_bottle_value("Description", &desc);
                    self.save_bottle(&b);
                }
                ui.end_row();

                ui.label("Retina mode");
                let mut retina = b
                    .config
                    .get(SECTION_ENV, "CR_RETINA")
                    .is_some_and(crossreverse_core::config::parse_bool);
                if ui
                    .checkbox(
                        &mut retina,
                        "High resolution (Windows apps see the full pixel count)",
                    )
                    .changed()
                {
                    if retina {
                        b.config.set(SECTION_ENV, "CR_RETINA", "1");
                    } else {
                        b.config.remove(SECTION_ENV, "CR_RETINA");
                    }
                    self.save_bottle(&b);
                    let n = b.name.clone();
                    let reg = format!(
                        "[HKEY_CURRENT_USER\\Software\\Wine\\Mac Driver]\n\"RetinaMode\"=\"{}\"\n",
                        if retina { "y" } else { "n" }
                    );
                    self.spawn("Retina mode", move |c, _| apply_reg(&c, &n, &reg));
                }
                ui.end_row();
            });

        ui.add_space(6.0);
        ui.label(RichText::new("Environment variables").strong());
        let mut changed = false;
        for (k, v) in b.config.entries(SECTION_ENV) {
            ui.horizontal(|ui| {
                ui.monospace(format!("{k}={v}"));
                if ui.small_button("✕").clicked() {
                    b.config.remove(SECTION_ENV, &k);
                    changed = true;
                }
            });
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.env_key)
                    .hint_text("NAME")
                    .desired_width(160.0),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.env_val)
                    .hint_text("value")
                    .desired_width(200.0),
            );
            if ui.button("Add").clicked() && !self.env_key.trim().is_empty() {
                b.config
                    .set(SECTION_ENV, self.env_key.trim(), self.env_val.trim());
                self.env_key.clear();
                self.env_val.clear();
                changed = true;
            }
        });
        ui.add_space(6.0);
        ui.label(RichText::new("DLL overrides").strong());
        for (k, v) in b.config.entries(SECTION_DLL) {
            ui.horizontal(|ui| {
                ui.monospace(format!("{k} = {v}"));
                if ui.small_button("✕").clicked() {
                    b.config.remove(SECTION_DLL, &k);
                    changed = true;
                }
            });
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.dll_key)
                    .hint_text("dll (e.g. d3d11)")
                    .desired_width(160.0),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.dll_val)
                    .hint_text("n,b | b | n | d")
                    .desired_width(120.0),
            );
            if ui.button("Add").clicked() && !self.dll_key.trim().is_empty() {
                b.config
                    .set(SECTION_DLL, self.dll_key.trim(), self.dll_val.trim());
                self.dll_key.clear();
                self.dll_val.clear();
                changed = true;
            }
        });
        if changed {
            self.save_bottle(&b);
        }
        ui.add_space(4.0);
        ui.weak(format!("Location: {}", b.path.display()));
        let recipes = b.installed_recipes();
        if !recipes.is_empty() {
            ui.weak(format!("Installed recipes: {}", recipes.join(", ")));
        }
    }

    fn install_view(&mut self, ui: &mut egui::Ui) {
        ui.heading("Install Windows software");
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.install.search)
                    .hint_text("Search apps…")
                    .desired_width(260.0),
            );
            if ui
                .button("Install an unlisted app…")
                .on_hover_text("Pick any setup.exe or .msi")
                .clicked()
            {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("Windows installer", &["exe", "msi"])
                    .pick_file()
                {
                    self.install.selected = None;
                    self.install.installer_file = Some(f.clone());
                    self.install.new_name = f
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                }
            }
        });
        ui.separator();
        let recipes: Vec<_> = if self.install.search.trim().is_empty() {
            self.catalog
                .all()
                .iter()
                .filter(|r| !r.component)
                .cloned()
                .collect()
        } else {
            self.catalog
                .search(&self.install.search)
                .into_iter()
                .cloned()
                .collect()
        };
        egui::Panel::left("recipe-list")
            .default_size(260.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("recipes")
                    .show(ui, |ui| {
                        for r in &recipes {
                            let sel = self.install.selected.as_deref() == Some(r.id.as_str());
                            let text = format!(
                                "{}{}",
                                r.name,
                                if r.category.is_empty() {
                                    String::new()
                                } else {
                                    format!("  ·  {}", r.category)
                                }
                            );
                            if ui.selectable_label(sel, text).clicked() {
                                self.install.selected = Some(r.id.clone());
                                self.install.installer_file = None;
                                self.install.new_name = r.name.clone();
                            }
                        }
                    });
            });
        egui::CentralPanel::default().show(ui, |ui| {
            let recipe = self.install.selected.as_ref().and_then(|id| self.catalog.get(id)).cloned();
            match (&recipe, &self.install.installer_file) {
                (None, None) => {
                    ui.weak("Choose an app on the left, or install an unlisted app from its installer.");
                    return;
                }
                (Some(r), _) => {
                    ui.heading(&r.name);
                    if !r.description.is_empty() {
                        ui.label(&r.description);
                    }
                    if let Some(h) = &r.homepage {
                        ui.hyperlink(h);
                    }
                    if let Some(n) = &r.notes {
                        ui.label(RichText::new(n).italics());
                    }
                    if let Ok(plan) = self.catalog.resolve(&r.id) {
                        if plan.len() > 1 {
                            ui.label(format!("Also installs: {}", plan[..plan.len() - 1].iter().map(|x| x.name.clone()).collect::<Vec<_>>().join(", ")));
                        }
                    }
                    if let Some(i) = &r.installer {
                        ui.weak(format!("Installer: {}", i.url.as_deref().unwrap_or("you provide it")));
                        if i.sha256.is_none() {
                            ui.weak("No pinned checksum: the download's SHA-256 is shown after it finishes.");
                        }
                    }
                }
                (None, Some(f)) => {
                    ui.heading("Unlisted application");
                    ui.label(format!("Installer: {}", f.display()));
                    ui.horizontal(|ui| {
                        ui.label("Installer arguments");
                        ui.text_edit_singleline(&mut self.install.unlisted_args);
                    });
                }
            }
            ui.add_space(8.0);
            ui.radio_value(&mut self.install.new_bottle, true, "Into a new bottle");
            if self.install.new_bottle {
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut self.install.new_name);
                });
            }
            ui.radio_value(&mut self.install.new_bottle, false, "Into an existing bottle");
            if !self.install.new_bottle {
                let names: Vec<String> = self.bottles.iter().map(|b| b.name.clone()).collect();
                egui::ComboBox::from_id_salt("install-target").selected_text(&self.install.existing).show_ui(ui, |ui| {
                    for n in names {
                        ui.selectable_value(&mut self.install.existing, n.clone(), n);
                    }
                });
            }
            if recipe.is_some() {
                ui.horizontal(|ui| {
                    let label = match &self.install.installer_file {
                        Some(f) => format!("Local installer: {}", f.file_name().unwrap_or_default().to_string_lossy()),
                        None => "Download automatically".into(),
                    };
                    ui.label(label);
                    if ui.small_button("Choose file…").clicked() {
                        self.install.installer_file = rfd::FileDialog::new().pick_file();
                    }
                });
            }
            ui.add_space(8.0);
            let ready = if self.install.new_bottle { !self.install.new_name.trim().is_empty() } else { !self.install.existing.is_empty() };
            if ui.add_enabled(ready, egui::Button::new(RichText::new("Install").strong())).clicked() {
                let target = if self.install.new_bottle {
                    Target::New { name: self.install.new_name.trim().to_string(), template: None }
                } else {
                    Target::Existing(self.install.existing.clone())
                };
                let req = InstallRequest {
                    recipe: recipe.as_ref().map(|r| r.id.clone()),
                    target,
                    installer_file: self.install.installer_file.clone(),
                    installer_args: self.install.unlisted_args.split_whitespace().map(str::to_string).collect(),
                    skip_dependencies: false,
                    runtime: None,
                };
                let title = format!("Install {}", recipe.as_ref().map(|r| r.name.clone()).unwrap_or_else(|| self.install.new_name.clone()));
                let catalog = self.catalog.clone();
                self.spawn(title, move |c, log| {
                    let launcher = Launcher::new(&c.settings, &c.store, &c.runtimes);
                    let engine = Installer::new(&launcher, &catalog);
                    let report = engine
                        .install(&req, &mut |p| match p {
                            Progress::Step(m) => log.line(format!("▸ {m}")),
                            Progress::Info(m) => log.line(m),
                            Progress::Warning(m) => log.line(format!("warning: {m}")),
                        })
                        .map_err(|e| e.to_string())?;
                    if c.store.default_name().ok().flatten().is_none() {
                        let _ = c.store.set_default(&report.bottle);
                    }
                    Ok(format!("installed into '{}' ({} launchers)", report.bottle, report.launchers.created.len()))
                });
                self.view = View::Bottles;
                if let Target::New { name, .. } = &req_target_name(&self.install) {
                    self.selected = Some(name.clone());
                }
            }
        });
    }

    fn runtimes_view(&mut self, ui: &mut egui::Ui) {
        ui.heading("Runtimes and components");
        if !doctor::rosetta_available() {
            ui.colored_label(Color32::LIGHT_RED, format!("Rosetta 2 is not installed. Wine needs it on Apple silicon. Run in Terminal:  {}", doctor::ROSETTA_FIX));
        }
        ui.add_space(4.0);
        let default = self.ctx.settings.default_runtime().map(str::to_string);
        egui::Grid::new("runtimes")
            .striped(true)
            .num_columns(4)
            .show(ui, |ui| {
                for r in self.ctx.runtimes.list() {
                    match r {
                        Ok(rt) => {
                            let star = if default.as_deref() == Some(rt.name.as_str()) {
                                "★ "
                            } else {
                                ""
                            };
                            ui.label(RichText::new(format!("{star}{}", rt.name)).strong());
                            let mut feats = vec![rt.layout.as_str().to_string()];
                            for (on, f) in [
                                (rt.has_d3dmetal, "D3DMetal"),
                                (rt.has_wined3d, "wined3d"),
                                (rt.has_vulkan, "Vulkan"),
                                (rt.has_winemetal, "DXMT-ready"),
                            ] {
                                if on {
                                    feats.push(f.into());
                                }
                            }
                            ui.label(feats.join(", "));
                            ui.weak(rt.root.display().to_string());
                            ui.horizontal(|ui| {
                                if ui.small_button("Make default").clicked() {
                                    self.ctx.settings.file.set("Defaults", "Runtime", &rt.name);
                                    let _ = self.ctx.settings.save();
                                    self.refresh();
                                }
                                if !rt.discovered && ui.small_button("Remove").clicked() {
                                    self.ctx.runtimes.remove(&rt.name);
                                    let _ = self.ctx.runtimes.save();
                                    self.refresh();
                                }
                            });
                        }
                        Err((name, e)) => {
                            ui.label(RichText::new(name).strong());
                            ui.colored_label(Color32::LIGHT_RED, e.to_string());
                            ui.label("");
                            ui.label("");
                        }
                    }
                    ui.end_row();
                }
            });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Add runtime folder…").clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    let name = dir
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_lowercase()
                        .replace(' ', "-");
                    match self
                        .ctx
                        .runtimes
                        .add(&name, &dir)
                        .and_then(|_| self.ctx.runtimes.save())
                    {
                        Ok(()) => self.status = format!("Added runtime '{name}'"),
                        Err(e) => self.status = e.to_string(),
                    }
                    self.refresh();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.runtime_name)
                    .hint_text("name")
                    .desired_width(120.0),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.runtime_source)
                    .hint_text("URL or archive path of a Wine build")
                    .desired_width(360.0),
            );
            if ui.button("Install runtime").clicked()
                && !self.runtime_name.is_empty()
                && !self.runtime_source.is_empty()
            {
                let (n, s) = (self.runtime_name.clone(), self.runtime_source.clone());
                self.spawn(format!("Install runtime {n}"), move |mut c, log| {
                    let rt = provision::install_runtime(
                        &n,
                        &s,
                        None,
                        &c.settings,
                        &mut c.runtimes,
                        &mut |p| log.progress(p),
                    )
                    .map_err(|e| e.to_string())?;
                    Ok(format!("installed at {}", rt.root.display()))
                });
            }
        });
        ui.separator();
        ui.label(RichText::new("Graphics components (DXVK, DXMT)").strong());
        for c in self.ctx.runtimes.components() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&c.name).strong());
                ui.weak(c.root.display().to_string());
            });
        }
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("component")
                .selected_text(&self.component_name)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.component_name, "dxvk".into(), "dxvk");
                    ui.selectable_value(&mut self.component_name, "dxmt".into(), "dxmt");
                });
            ui.add(
                egui::TextEdit::singleline(&mut self.component_source)
                    .hint_text("URL, archive or folder")
                    .desired_width(320.0),
            );
            if ui.button("Install component").clicked() && !self.component_source.is_empty() {
                let (n, s) = (self.component_name.clone(), self.component_source.clone());
                self.spawn(format!("Install {n}"), move |mut c, log| {
                    let comp = provision::install_component(
                        &n,
                        &s,
                        None,
                        &c.settings,
                        &mut c.runtimes,
                        &mut |p| log.progress(p),
                    )
                    .map_err(|e| e.to_string())?;
                    Ok(format!("installed at {}", comp.root.display()))
                });
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new("System check").strong());
            if ui.small_button("Run again").clicked() {
                self.doctor = doctor::run(&self.ctx.settings, &self.ctx.store, &self.ctx.runtimes);
            }
        });
        for c in &self.doctor {
            let (tag, color) = match c.status {
                Status::Ok => ("✔", Color32::from_rgb(90, 190, 110)),
                Status::Warn => ("⚠", Color32::from_rgb(230, 180, 60)),
                Status::Fail => ("✖", Color32::LIGHT_RED),
            };
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(color, tag);
                ui.label(RichText::new(&c.name).strong());
                ui.label(&c.detail);
            });
            if let Some(f) = &c.fix {
                ui.weak(format!("    fix: {f}"));
            }
        }
    }

    fn settings_view(&mut self, ui: &mut egui::Ui) {
        ui.heading("Settings");
        egui::Grid::new("settings")
            .num_columns(2)
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                ui.label("Data folder");
                ui.horizontal(|ui| {
                    ui.monospace(self.ctx.settings.user_dir.display().to_string());
                    if ui.small_button("Show").clicked() {
                        let _ = std::fs::create_dir_all(&self.ctx.settings.user_dir);
                        let _ = Command::new("/usr/bin/open")
                            .arg(&self.ctx.settings.user_dir)
                            .spawn();
                    }
                });
                ui.end_row();
                ui.label("Launchers folder");
                ui.monospace(self.ctx.settings.launchers_dir().display().to_string());
                ui.end_row();
                ui.label("Default template");
                let cur = self.ctx.settings.default_template().to_string();
                egui::ComboBox::from_id_salt("default-template")
                    .selected_text(&cur)
                    .show_ui(ui, |ui| {
                        for t in template::TEMPLATES {
                            if ui
                                .selectable_label(
                                    cur == t.id,
                                    format!("{} ({})", t.id, t.description),
                                )
                                .clicked()
                            {
                                self.ctx.settings.file.set("Defaults", "Template", t.id);
                                let _ = self.ctx.settings.save();
                            }
                        }
                    });
                ui.end_row();
                ui.label("Update feed");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.feed_url)
                            .hint_text("https://…/latest.json")
                            .desired_width(320.0),
                    );
                    if ui.button("Save").clicked() {
                        self.ctx
                            .settings
                            .file
                            .set("Updates", "FeedURL", self.feed_url.trim());
                        let _ = self.ctx.settings.save();
                    }
                    if ui.button("Check now").clicked() {
                        let feed = self.feed_url.trim().to_string();
                        self.spawn("Check for updates", move |_, _| {
                            match update::check(&feed) {
                                Ok(None) => Ok(format!(
                                    "CrossReverse {} is up to date",
                                    update::CURRENT_VERSION
                                )),
                                Ok(Some(i)) => {
                                    Ok(format!("version {} is available: {}", i.version, i.url))
                                }
                                Err(e) => Err(e.to_string()),
                            }
                        });
                    }
                });
                ui.end_row();
                ui.label("Version");
                ui.label(format!("CrossReverse {}", update::CURRENT_VERSION));
                ui.end_row();
            });
        ui.add_space(10.0);
        ui.weak("Recipes: built-in ones plus your own in the data folder's recipes/ directory. Compatibility rules go in compat.d/, hook scripts in scripts.d/.");
    }

    // ---------- dialogs ----------

    fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(form) = &mut self.new_bottle {
            let mut open = true;
            let mut create = false;
            egui::Window::new("New bottle")
                .collapsible(false)
                .resizable(false)
                .open(&mut open)
                .show(ctx, |ui| {
                    egui::Grid::new("nb").num_columns(2).show(ui, |ui| {
                        ui.label("Name");
                        ui.text_edit_singleline(&mut form.name);
                        ui.end_row();
                        ui.label("Template");
                        egui::ComboBox::from_id_salt("nb-template")
                            .selected_text(&form.template)
                            .show_ui(ui, |ui| {
                                for t in template::TEMPLATES {
                                    ui.selectable_value(
                                        &mut form.template,
                                        t.id.to_string(),
                                        format!("{} ({})", t.id, t.description),
                                    );
                                }
                            });
                        ui.end_row();
                        ui.label("Runtime");
                        let shown = if form.runtime.is_empty() {
                            "default".to_string()
                        } else {
                            form.runtime.clone()
                        };
                        egui::ComboBox::from_id_salt("nb-runtime")
                            .selected_text(shown)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut form.runtime, String::new(), "default");
                                for r in self.ctx.runtimes.list().into_iter().flatten() {
                                    ui.selectable_value(&mut form.runtime, r.name.clone(), r.name);
                                }
                            });
                        ui.end_row();
                        ui.label("Description");
                        ui.text_edit_singleline(&mut form.description);
                        ui.end_row();
                    });
                    create = ui
                        .add_enabled(!form.name.trim().is_empty(), egui::Button::new("Create"))
                        .clicked()
                        || std::mem::take(&mut self.auto_create);
                });
            if create {
                let (name, tpl, rt, desc) = (
                    form.name.trim().to_string(),
                    form.template.clone(),
                    form.runtime.clone(),
                    form.description.clone(),
                );
                self.selected = Some(name.clone());
                self.spawn(format!("Create bottle {name}"), move |c, log| {
                    let t = template::find(&tpl).map_err(|e| e.to_string())?;
                    log.line(format!("Initialising {} prefix…", t.description));
                    let launcher = Launcher::new(&c.settings, &c.store, &c.runtimes);
                    let b = launcher
                        .create_bottle(
                            &name,
                            t,
                            (!rt.is_empty()).then_some(rt.as_str()),
                            (!desc.is_empty()).then_some(desc.as_str()),
                            Some("mscoree,mshtml="),
                        )
                        .map_err(|e| e.to_string())?;
                    if c.store.default_name().ok().flatten().is_none() {
                        let _ = c.store.set_default(&b.name);
                    }
                    Ok(format!("created at {}", b.path.display()))
                });
                self.new_bottle = None;
            } else if !open {
                self.new_bottle = None;
            }
        }

        if let Some(form) = &mut self.run_form {
            let mut open = true;
            let mut run = false;
            egui::Window::new(format!("Run in {}", form.bottle))
                .collapsible(false)
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut form.program)
                                .hint_text("program.exe or C:\\path\\app.exe")
                                .desired_width(320.0),
                        );
                        if ui.button("Browse…").clicked() {
                            if let Some(f) = rfd::FileDialog::new()
                                .add_filter("Windows programs", &["exe", "msi", "bat", "lnk"])
                                .pick_file()
                            {
                                form.program = f.to_string_lossy().into_owned();
                            }
                        }
                    });
                    ui.add(
                        egui::TextEdit::singleline(&mut form.args)
                            .hint_text("arguments")
                            .desired_width(320.0),
                    );
                    run = ui
                        .add_enabled(!form.program.trim().is_empty(), egui::Button::new("Run"))
                        .clicked();
                });
            if run {
                let bottle = form.bottle.clone();
                let program = form.program.trim().to_string();
                let args: Vec<String> = form.args.split_whitespace().map(str::to_string).collect();
                let mode = if program.to_ascii_lowercase().ends_with(".lnk") {
                    RunMode::Start {
                        document: program.clone(),
                    }
                } else {
                    RunMode::Exe {
                        program: program.clone(),
                        args,
                    }
                };
                self.launch(
                    &bottle,
                    mode,
                    false,
                    format!(
                        "Run {}",
                        Path::new(&program)
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                    ),
                );
                self.run_form = None;
            } else if !open {
                self.run_form = None;
            }
        }

        if let Some(name) = self.confirm_delete.clone() {
            let modal = egui::Modal::new(egui::Id::unique("confirm-delete")).show(ctx, |ui| {
                ui.heading(format!("Delete '{name}'?"));
                ui.label("The bottle and everything installed in it move to the Trash. Its launchers are removed.");
                let mut close = false;
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                    if ui.button(RichText::new("Move to Trash").color(Color32::LIGHT_RED)).clicked() {
                        let n = name.clone();
                        self.spawn(format!("Delete {n}"), move |c, _| {
                            let b = c.store.open(Some(&n)).map_err(|e| e.to_string())?;
                            let _ = crossreverse_core::hooks::run(&c.settings.user_dir, &b.path, &b.name, "pre-delete", &[]);
                            desktop::remove_all_launchers(&b).map_err(|e| e.to_string())?;
                            let trash = PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".Trash");
                            let dest = c.store.trash(&n, &trash).map_err(|e| e.to_string())?;
                            Ok(format!("moved to {}", dest.display()))
                        });
                        close = true;
                    }
                });
                close
            });
            if modal.inner || modal.should_close() {
                self.confirm_delete = None;
            }
        }

        for (kind, slot) in [("Rename", 0), ("Duplicate", 1)] {
            let pair = if slot == 0 {
                self.rename.clone()
            } else {
                self.copy.clone()
            };
            let Some((from, mut to)) = pair else { continue };
            let mut open = true;
            let mut go = false;
            egui::Window::new(format!("{kind} '{from}'"))
                .collapsible(false)
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.text_edit_singleline(&mut to);
                    go = ui.button(kind).clicked();
                });
            if go {
                let (f, t) = (from.clone(), to.trim().to_string());
                if slot == 0 {
                    self.spawn(format!("Rename {f}"), move |c, _| {
                        c.store.rename(&f, &t).map_err(|e| e.to_string())?;
                        let b = c.store.open(Some(&t)).map_err(|e| e.to_string())?;
                        if b.desktopdata().join(desktop::LAUNCHERS_STATE).exists() {
                            let _ =
                                desktop::sync(&b, &c.settings.launchers_dir(), &cli_executable());
                        }
                        Ok(format!("now '{t}'"))
                    });
                    self.selected = Some(to.trim().to_string());
                } else {
                    self.spawn(format!("Duplicate {f}"), move |c, _| {
                        c.store.copy(&f, &t).map_err(|e| e.to_string())?;
                        Ok(format!("copied to '{t}'"))
                    });
                }
                open = false;
            }
            let value = open.then_some((from, to));
            if slot == 0 {
                self.rename = value;
            } else {
                self.copy = value;
            }
        }

        if let Some(file) = self.dropped.clone() {
            let mut open = true;
            egui::Window::new("Windows program dropped")
                .collapsible(false)
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label(file.file_name().unwrap_or_default().to_string_lossy());
                    let names: Vec<String> = self.bottles.iter().map(|b| b.name.clone()).collect();
                    if !names.is_empty() {
                        ui.label("Run it in:");
                        ui.horizontal_wrapped(|ui| {
                            for n in names {
                                if ui.button(&n).clicked() {
                                    self.launch(
                                        &n,
                                        RunMode::Exe {
                                            program: file.to_string_lossy().into_owned(),
                                            args: vec![],
                                        },
                                        false,
                                        format!(
                                            "Run {}",
                                            file.file_name().unwrap_or_default().to_string_lossy()
                                        ),
                                    );
                                    self.dropped = None;
                                }
                            }
                        });
                    }
                    if ui.button("Install it as a new app…").clicked() {
                        self.install.selected = None;
                        self.install.installer_file = Some(file.clone());
                        self.install.new_bottle = true;
                        self.install.new_name = file
                            .file_stem()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        self.view = View::Install;
                        self.dropped = None;
                    }
                });
            if !open {
                self.dropped = None;
            }
        }
    }
}

fn req_target_name(f: &InstallForm) -> Target {
    if f.new_bottle {
        Target::New {
            name: f.new_name.trim().to_string(),
            template: None,
        }
    } else {
        Target::Existing(f.existing.clone())
    }
}

/// Imports a .reg snippet into a bottle through regedit.
fn apply_reg(c: &Ctx, bottle: &str, content: &str) -> Result<String, String> {
    let b = c.store.open(Some(bottle)).map_err(|e| e.to_string())?;
    let file = b.path.join("crossreverse-gui.reg");
    std::fs::write(
        &file,
        format!("Windows Registry Editor Version 5.00\n\n{content}"),
    )
    .map_err(|e| e.to_string())?;
    let launcher = Launcher::new(&c.settings, &c.store, &c.runtimes);
    let p = launcher
        .prepare(
            Some(bottle),
            RunMode::Exe {
                program: "regedit".into(),
                args: vec!["/S".into(), crossreverse_core::install::z_path(&file)],
            },
            &LaunchOptions::default(),
        )
        .map_err(|e| e.to_string())?;
    let r = launcher.execute(p).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&file);
    r.map(|s| format!("regedit {s}"))
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.tasks.poll() {
            self.refresh();
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if let Some(f) = dropped.into_iter().find(|p| {
            p.extension().is_some_and(|e| {
                ["exe", "msi"].contains(&e.to_string_lossy().to_ascii_lowercase().as_str())
            })
        }) {
            self.dropped = Some(f);
        }

        egui::Panel::left("sidebar")
            .default_size(210.0)
            .resizable(true)
            .show(ui, |ui| self.sidebar(ui));
        egui::Panel::bottom("activity")
            .resizable(true)
            .default_size(130.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Activity").strong());
                    if !self.status.is_empty() {
                        ui.weak(&self.status);
                    }
                    if self.tasks.running() > 0 {
                        ui.spinner();
                    }
                });
                self.tasks.show(ui);
            });
        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(e) = &self.load_error {
                ui.colored_label(Color32::LIGHT_RED, format!("Could not load settings: {e}"));
            }
            match self.view {
                View::Bottles => self.bottles_view(ui),
                View::Install => self.install_view(ui),
                View::Runtimes => self.runtimes_view(ui),
                View::Settings => self.settings_view(ui),
            }
        });
        self.dialogs(&ctx);

        self.frames += 1;
        if let Some(out) = self.screenshot.clone() {
            // Wait for background jobs so the shot shows their result.
            if self.tasks.running() > 0 || self.auto_create {
                self.frames = self.frames.min(10);
            }
            if self.frames == 20 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                    egui::ScreenshotCallback::new(move |img| {
                        let [w, h] = img.resolution();
                        let rgba: Vec<u8> =
                            img.pixels().iter().flat_map(|c| c.to_array()).collect();
                        let _ = image::save_buffer(
                            &out,
                            &rgba,
                            w as u32,
                            h as u32,
                            image::ColorType::Rgba8,
                        );
                        std::process::exit(0);
                    }),
                ));
            }
            ctx.request_repaint();
        }
    }
}
