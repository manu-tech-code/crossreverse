//! CrossReverse desktop app. Like CrossOver's GUI, it is a thin client over
//! the same core engine the `crossreverse` CLI uses: bottles, launchers,
//! recipes, runtimes and settings all go through `crossreverse-core`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod i18n;
mod tasks;
mod theme;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use crossreverse_core::base;
use crossreverse_core::bottle::{
    FLAG_AUTO_GRAPHICS, FLAG_DLSS, FLAG_HIGH_RES, FLAG_METAL_HUD, SECTION_DLL, SECTION_ENV,
};
use crossreverse_core::desktop::{self, MenuEntry};
use crossreverse_core::detect::{self, FoundInstaller, InstalledApp};
use crossreverse_core::doctor::{self, Check, Status};
use crossreverse_core::install::{InstallRequest, Installer, Progress, Target};
use crossreverse_core::launcher::{cli_executable, APP_WATCH};
use crossreverse_core::ratings::{self, RatingsFile};
use crossreverse_core::recipe::Catalog;
use crossreverse_core::settings::user_dir;
use crossreverse_core::{crosstie, feed, logs, maintenance, panels, support, urlscheme};
use crossreverse_core::{
    provision, template, update, Bottle, BottleStore, GraphicsBackend, LaunchOptions, Launcher,
    RunMode, RuntimeRegistry, Settings,
};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText, Sense,
    Stroke, Ui, Vec2,
};
use i18n::tr;
use tasks::{TaskLog, TaskState, Tasks};
use theme::{icon, Kind, Palette, Tone};

fn main() -> eframe::Result {
    // Debug: `CROSSREVERSE_GUI_SCALE=2` renders a larger window at the same layout, for sharp screenshots.
    let scale = shot_scale();
    // Debug: `CROSSREVERSE_GUI_POS=x,y` opens the window there (to pick a Retina display).
    let pos = std::env::var("CROSSREVERSE_GUI_POS").ok().and_then(|v| {
        let (x, y) = v.split_once(',')?;
        Some([x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?])
    });
    let mut viewport = egui::ViewportBuilder::default();
    if let Some(p) = pos {
        viewport = viewport.with_position(p);
    }
    let options = eframe::NativeOptions {
        viewport: viewport
            .with_title("CrossReverse")
            // An empty icon tells eframe not to set one. Left unset, it replaces the
            // Dock icon from the app bundle with its own default while we run.
            .with_icon(egui::IconData::default())
            .with_inner_size([1180.0 * scale, 760.0 * scale])
            .with_min_inner_size([920.0, 600.0])
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "CrossReverse",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}

/// The app icon (packaging/make-icon.swift) painted into `r`: a window and an app
/// tile with two arrows passing between them. Same artwork, in a flat colour.
fn brand_mark(painter: &egui::Painter, r: egui::Rect) {
    let k = r.width() / 224.0; // the artwork is drawn on a 224 unit tile
    let pt = |x: f32, y: f32| egui::pos2(r.min.x + (x - 16.0) * k, r.min.y + (y - 16.0) * k);
    let rc = |x: f32, y: f32, w: f32, h: f32| {
        egui::Rect::from_min_size(pt(x, y), Vec2::new(w * k, h * k))
    };
    let white = Color32::WHITE;
    let amber = Color32::from_rgb(255, 201, 77);
    painter.rect_filled(r, CornerRadius::same(8), Color32::from_rgb(15, 106, 122));
    for dx in [0.0, 31.0] {
        for dy in [0.0, 31.0] {
            painter.rect_filled(
                rc(44.0 + dx, 100.0 + dy, 25.0, 25.0),
                CornerRadius::same(1),
                white,
            );
        }
    }
    painter.rect_stroke(
        rc(166.0, 98.0, 50.0, 62.0),
        CornerRadius::same((20.0 * k).round() as u8),
        Stroke::new(10.0 * k, white),
        egui::StrokeKind::Middle,
    );
    painter.circle_filled(pt(191.0, 129.0), 8.0 * k, white);
    let line = Stroke::new(9.0 * k, white);
    painter.line_segment([pt(106.0, 116.0), pt(146.0, 116.0)], line);
    painter.add(egui::Shape::line(
        vec![pt(136.0, 106.0), pt(148.0, 116.0), pt(136.0, 126.0)],
        line,
    ));
    let line = Stroke::new(9.0 * k, amber);
    painter.line_segment([pt(150.0, 144.0), pt(110.0, 144.0)], line);
    painter.add(egui::Shape::line(
        vec![pt(120.0, 134.0), pt(108.0, 144.0), pt(120.0, 154.0)],
        line,
    ));
}

/// A runtime with its `wine --version`, or the name of an unusable one and why.
type RuntimeEntry =
    Result<(crossreverse_core::runtime::WineRuntime, Option<String>), (String, String)>;

/// Everything the Runtimes page needs from disk and from child processes.
struct RuntimesSnapshot {
    rosetta: bool,
    /// Each runtime with its `wine --version`, or a name and the reason it is unusable.
    runtimes: Vec<RuntimeEntry>,
    /// Each graphics component with whether its DLL hashes match, and why.
    components: Vec<(crossreverse_core::runtime::Component, Tone, String)>,
}

impl RuntimesSnapshot {
    fn gather(registry: &RuntimeRegistry) -> Self {
        let components = registry
            .components()
            .into_iter()
            .map(|c| {
                let (tone, tip) = match c.verify_manifest() {
                    Ok(Some(p)) if p.is_empty() => (Tone::Success, "DLL hashes match".to_string()),
                    Ok(Some(p)) => (
                        Tone::Warning,
                        format!("Changed since it was added:\n{}", p.join("\n")),
                    ),
                    _ => (Tone::Neutral, "No hash manifest yet".to_string()),
                };
                (c, tone, tip)
            })
            .collect();
        RuntimesSnapshot {
            rosetta: doctor::rosetta_available(),
            runtimes: registry
                .list()
                .into_iter()
                .map(|r| match r {
                    Ok(rt) => {
                        let version = rt.version();
                        Ok((rt, version))
                    }
                    Err((name, e)) => Err((name, e.to_string())),
                })
                .collect(),
            components,
        }
    }
}

/// Height of the macOS title bar area the content extends under.
const TITLEBAR: f32 = 30.0;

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

#[derive(PartialEq, Eq, Clone, Copy)]
enum BottleTab {
    Programs,
    Installed,
    Tools,
    Logs,
    Settings,
}

#[derive(Default)]
struct NewBottleForm {
    name: String,
    template: String,
    runtime: String,
    description: String,
    visual_cpp: bool,
    dotnet48: bool,
}

struct RunForm {
    bottle: String,
    program: String,
    args: String,
    /// Debug-channel preset ("" = no log).
    debug: String,
}

/// "Add Program": a shortcut for a program that has none (a game copied
/// into the bottle or kept anywhere on the Mac).
struct AddProgramForm {
    bottle: String,
    exe: String,
    name: String,
    args: String,
}

/// The log viewer window.
struct LogView {
    path: PathBuf,
    text: String,
    filter: logs::Filter,
    grep: String,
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

/// What the update banner shows; shared with the background jobs.
#[derive(Default)]
struct UpdateUi {
    info: Option<update::UpdateInfo>,
    /// "Later" was pressed for this run.
    dismissed: bool,
    /// Downloading or installing.
    busy: bool,
    error: Option<String>,
    /// The new version is in place; close so the helper can swap and relaunch.
    quit: bool,
}

struct App {
    ctx: Ctx,
    upd: Arc<Mutex<UpdateUi>>,
    load_error: Option<String>,
    catalog: Catalog,
    view: View,
    bottle_tab: BottleTab,
    bottles: Vec<Bottle>,
    default_bottle: Option<String>,
    selected: Option<String>,
    menus: HashMap<String, Vec<MenuEntry>>,
    icons: HashMap<PathBuf, Option<egui::TextureHandle>>,
    /// What the Runtimes page shows. Gathering it spawns processes and hashes
    /// files, so it is done once on a background thread, not on every frame.
    runtimes_snap: Option<Arc<RuntimesSnapshot>>,
    runtimes_job: Option<std::sync::mpsc::Receiver<RuntimesSnapshot>>,
    tasks: Tasks,
    activity_open: bool,
    new_bottle: Option<NewBottleForm>,
    run_form: Option<RunForm>,
    add_program: Option<AddProgramForm>,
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
    recipe_feed_url: String,
    av_command: String,
    ratings: RatingsFile,
    found: Vec<FoundInstaller>,
    show_featured: bool,
    trust_ok: bool,
    force_ok: bool,
    apps_cache: HashMap<String, Vec<InstalledApp>>,
    log_view: Option<LogView>,
    status: String,
    /// Debug: `CROSSREVERSE_GUI_SCREENSHOT=out.png` saves one frame and quits.
    screenshot: Option<PathBuf>,
    frames: u32,
    auto_create: bool,
}

fn shot_scale() -> f32 {
    std::env::var("CROSSREVERSE_GUI_SCALE")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .filter(|v| (1.0..=4.0).contains(v))
        .unwrap_or(1.0)
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx
            .set_pixels_per_point(cc.egui_ctx.pixels_per_point().max(1.0));
        if shot_scale() > 1.0 {
            cc.egui_ctx.set_zoom_factor(shot_scale());
        }
        theme::install(&cc.egui_ctx);
        match std::env::var("CROSSREVERSE_GUI_THEME").as_deref() {
            Ok("light") => cc.egui_ctx.set_theme(egui::Theme::Light),
            Ok("dark") => cc.egui_ctx.set_theme(egui::Theme::Dark),
            _ => {}
        }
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
        let recipe_feed_url = feed::feed_url(&ctx.settings).unwrap_or_default();
        let av_command = ctx
            .settings
            .file
            .get(crossreverse_core::security::SECTION, "AntiVirusCommand")
            .unwrap_or("")
            .to_string();
        i18n::set_language(ctx.settings.language());
        let mut app = App {
            upd: Arc::default(),
            catalog: Catalog::load(&ctx.settings.user_dir),
            ctx,
            load_error,
            view: View::Bottles,
            bottle_tab: BottleTab::Programs,
            bottles: Vec::new(),
            default_bottle: None,
            selected: None,
            menus: HashMap::new(),
            icons: HashMap::new(),
            runtimes_snap: None,
            runtimes_job: None,
            tasks: Tasks::new(cc.egui_ctx.clone()),
            activity_open: false,
            new_bottle: None,
            run_form: None,
            add_program: None,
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
            recipe_feed_url,
            av_command,
            ratings: RatingsFile::default(),
            found: Vec::new(),
            show_featured: false,
            trust_ok: false,
            force_ok: false,
            apps_cache: HashMap::new(),
            log_view: None,
            status: String::new(),
            screenshot: std::env::var_os("CROSSREVERSE_GUI_SCREENSHOT").map(PathBuf::from),
            frames: 0,
            auto_create: false,
        };
        app.view = match std::env::var("CROSSREVERSE_GUI_VIEW").as_deref() {
            Ok("install") => View::Install,
            Ok("runtimes") => View::Runtimes,
            Ok("settings") => View::Settings,
            Ok("tools") => {
                app.bottle_tab = BottleTab::Tools;
                View::Bottles
            }
            Ok("bottle-settings") => {
                app.bottle_tab = BottleTab::Settings;
                View::Bottles
            }
            Ok("installed") => {
                app.bottle_tab = BottleTab::Installed;
                View::Bottles
            }
            Ok("logs") => {
                app.bottle_tab = BottleTab::Logs;
                View::Bottles
            }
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
        if std::env::var_os("CROSSREVERSE_GUI_DIALOG").is_some() {
            app.new_bottle = Some(NewBottleForm {
                template: app.ctx.settings.default_template().to_string(),
                ..Default::default()
            });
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
        app.rescan_found();
        // Background maintenance, like CrossOver's recipe auto-update and
        // Sparkle's launch-time check.
        if feed::due(&app.ctx.settings) && app.screenshot.is_none() {
            app.spawn("Update recipes", |mut c, log| {
                let r = feed::update(&mut c.settings, &mut |p| log.progress(p))
                    .map_err(|e| e.to_string())?;
                c.settings.save().map_err(|e| e.to_string())?;
                Ok(format!("{} recipes", r.recipes))
            });
        }
        if update::auto_check(&app.ctx.settings)
            && (app.screenshot.is_none()
                || std::env::var_os("CROSSREVERSE_GUI_UPDATE_CHECK").is_some())
        {
            app.check_for_update();
        }
        app
    }

    /// Looks at the update feed; a newer version shows the banner.
    fn check_for_update(&mut self) {
        let Some(feed) = update::feed_url(&self.ctx.settings) else {
            return;
        };
        let upd = self.upd.clone();
        self.spawn("Check for updates", move |_, _| {
            match update::check(&feed) {
                Ok(None) => Ok(format!(
                    "CrossReverse {} is up to date",
                    update::CURRENT_VERSION
                )),
                Ok(Some(i)) => {
                    let msg = format!("version {} is available", i.version);
                    let mut u = upd.lock().unwrap();
                    u.info = Some(i);
                    u.dismissed = false;
                    Ok(msg)
                }
                Err(e) => Err(e.to_string()),
            }
        });
    }

    /// Downloads, verifies and installs the update, then closes the app so
    /// the helper can swap it in and open the new version.
    fn install_update(&mut self, info: update::UpdateInfo) {
        let upd = self.upd.clone();
        {
            let mut u = upd.lock().unwrap();
            u.busy = true;
            u.error = None;
        }
        let cache = self.ctx.settings.cache_dir();
        self.spawn(format!("Update to {}", info.version), move |_, log| {
            let r = update::download(&info, &cache, &mut |p| log.progress(p))
                .and_then(|archive| update::install(&archive, &mut |p| log.progress(p)));
            let mut u = upd.lock().unwrap();
            match r {
                Ok(()) => {
                    u.quit = true;
                    Ok("Restarting into the new version".into())
                }
                Err(e) => {
                    u.busy = false;
                    u.error = Some(e.to_string());
                    Err(e.to_string())
                }
            }
        });
    }

    fn update_banner(&mut self, ui: &mut Ui) {
        let (info, busy, error) = {
            let u = self.upd.lock().unwrap();
            if u.dismissed && !u.busy {
                return;
            }
            (u.info.clone(), u.busy, u.error.clone())
        };
        let Some(info) = info else { return };
        let mut install = false;
        let mut later = false;
        theme::callout(ui, Tone::Accent, icon::ARROW_CIRCLE_DOWN, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(theme::strong(format!(
                        "CrossReverse {} is available",
                        info.version
                    )));
                    let sub = if busy {
                        "Downloading and installing. CrossReverse restarts when it is done."
                            .to_string()
                    } else {
                        match &info.notes {
                            Some(n) if !n.is_empty() => n.clone(),
                            _ => format!("You have {}.", update::CURRENT_VERSION),
                        }
                    };
                    theme::muted(ui, sub);
                    if let Some(e) = &error {
                        ui.colored_label(Palette::of(ui).danger, format!("Update failed: {e}"));
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if busy {
                        ui.spinner();
                    } else {
                        if theme::button(ui, Kind::Primary, None, "Update Now").clicked() {
                            install = true;
                        }
                        if theme::button(ui, Kind::Ghost, None, "Later").clicked() {
                            later = true;
                        }
                    }
                });
            });
        });
        ui.add_space(10.0);
        if later {
            self.upd.lock().unwrap().dismissed = true;
        }
        if install {
            self.install_update(info);
        }
    }

    fn rescan_found(&mut self) {
        self.found = detect::scan_downloads(
            &detect::download_dirs(&self.ctx.settings),
            &self.catalog,
            30,
        );
    }

    fn apps_for(&mut self, b: &Bottle) -> Vec<InstalledApp> {
        self.apps_cache
            .entry(b.name.clone())
            .or_insert_with(|| detect::installed_apps(b))
            .clone()
    }

    fn run_form(&self, bottle: &str) -> RunForm {
        RunForm {
            bottle: bottle.to_string(),
            program: String::new(),
            args: String::new(),
            debug: String::new(),
        }
    }

    /// Picks a Windows program and opens the Add Program sheet for it.
    fn pick_program(&mut self, bottle: &str) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Choose the program to add")
            .add_filter("Windows programs", &["exe", "bat"]);
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            let games = home.join("Games");
            dialog = dialog.set_directory(if games.is_dir() { games } else { home });
        }
        if let Some(f) = dialog.pick_file() {
            self.add_program = Some(AddProgramForm {
                bottle: bottle.to_string(),
                name: desktop::suggest_program_name(&f),
                exe: f.to_string_lossy().into_owned(),
                args: String::new(),
            });
        }
    }

    /// Rescans a bottle's shortcuts now (so the Programs list is current at
    /// once) and refreshes its launchers and icons in the background.
    fn rescan_programs(&mut self, b: &Bottle) {
        let _ = desktop::save_menus(b, &desktop::scan(b));
        self.menus.remove(&b.name);
        self.sync_launchers(&b.name);
    }

    /// Reloads settings, runtimes and bottles from disk.
    fn refresh(&mut self) {
        if let Ok(c) = Ctx::load() {
            self.ctx = c;
        }
        self.catalog = Catalog::load(&self.ctx.settings.user_dir);
        self.ratings = RatingsFile::load(&self.ctx.settings.user_dir);
        self.apps_cache.clear();
        self.runtimes_snap = None;
        self.runtimes_job = None;
        self.bottles = self.ctx.store.list().unwrap_or_default();
        self.default_bottle = self.ctx.store.default_name().ok().flatten();
        self.menus.clear();
        // Icons made since (by a launcher sync) should show up.
        self.icons.retain(|_, t| t.is_some());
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

    /// The Runtimes page's data, or `None` while it is still being gathered
    /// (a repaint is requested when it is ready).
    fn runtimes_snapshot(&mut self, egui_ctx: &egui::Context) -> Option<Arc<RuntimesSnapshot>> {
        if let Some(rx) = &self.runtimes_job {
            if let Ok(snap) = rx.try_recv() {
                self.runtimes_snap = Some(Arc::new(snap));
                self.runtimes_job = None;
            }
        }
        if self.runtimes_snap.is_none() && self.runtimes_job.is_none() {
            let registry = self.ctx.runtimes.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            let egui_ctx = egui_ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(RuntimesSnapshot::gather(&registry));
                egui_ctx.request_repaint();
            });
            self.runtimes_job = Some(rx);
        }
        self.runtimes_snap.clone()
    }

    fn new_bottle_form(&self) -> NewBottleForm {
        NewBottleForm {
            template: self.ctx.settings.default_template().to_string(),
            visual_cpp: base::terms_accepted(&self.ctx.settings),
            ..Default::default()
        }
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
        self.launch_with(bottle, mode, detach, title, None);
    }

    /// Launches, optionally with a debug-channel preset logged to the
    /// bottle's log folder. A shared (managed) bottle gets a private copy
    /// first.
    fn launch_with(
        &mut self,
        bottle: &str,
        mode: RunMode,
        detach: bool,
        title: String,
        debug_preset: Option<String>,
    ) {
        let bottle = bottle.to_string();
        self.spawn(title, move |c, log| {
            if let Ok(b) = c.store.open(Some(&bottle)) {
                if b.is_managed() && !matches!(mode, RunMode::Unix { .. }) {
                    log.line("Making your private copy of this shared bottle…");
                    maintenance::adopt_managed(&c.store, &bottle).map_err(|e| e.to_string())?;
                }
            }
            let launcher = Launcher::new(&c.settings, &c.store, &c.runtimes);
            let mut opts = LaunchOptions {
                detach,
                // No terminal here: keep the output so a failure can be
                // explained.
                capture: true,
                ..Default::default()
            };
            // `start` normally hands the program off and exits at once; waiting
            // makes the watched process last as long as the program does.
            let watch = detach && matches!(mode, RunMode::Exe { .. } | RunMode::Start { .. });
            opts.wait = watch;
            if let Some(ch) = debug_preset.as_deref().and_then(logs::channels) {
                let b = c.store.open(Some(&bottle)).map_err(|e| e.to_string())?;
                let label = match &mode {
                    RunMode::Exe { program, .. } => program.clone(),
                    RunMode::Start { document } => document.clone(),
                    _ => "session".into(),
                };
                let path = logs::new_log_path(&b, &label).map_err(|e| e.to_string())?;
                log.line(format!("logging to {}", path.display()));
                opts.debug = Some(ch);
                opts.log_file = Some(path);
            }
            let mut p = launcher
                .prepare(Some(&bottle), mode, &opts)
                .map_err(|e| e.to_string())?;
            if watch {
                p.watch = APP_WATCH;
            }
            for w in &p.warnings {
                log.line(format!("warning: {w}"));
            }
            if let Some(r) = &p.compat_rule {
                log.line(format!("compatibility rule: {r}"));
            }
            log.line(format!(
                "graphics: {}{}",
                p.backend.label(),
                if p.auto_backend.is_some() {
                    " (best for this program)"
                } else {
                    ""
                }
            ));
            let report = launcher.execute_reported(p).map_err(|e| e.to_string())?;
            if let Some(l) = &report.log_file {
                log.set_log(l.clone());
            }
            if report.failed() {
                // Say why, in the task list, instead of a bare exit code.
                for f in &report.diagnosis.findings {
                    log.line(format!("✗ {}", f.title));
                    if !f.hint.is_empty() {
                        log.line(format!("   {}", f.hint));
                    }
                }
                for l in &report.diagnosis.excerpt {
                    log.line(format!("   {l}"));
                }
                if let Some(l) = &report.log_file {
                    log.line(format!("   full output: {}", l.display()));
                }
                return Err(report
                    .diagnosis
                    .headline()
                    .unwrap_or_else(|| "The program did not run".into()));
            }
            if report.running() {
                return Ok("running".into());
            }
            let b = c.store.open(Some(&bottle)).map_err(|e| e.to_string())?;
            if let Ok(r) = desktop::sync(&b, &c.settings.launchers_dir(), &cli_executable()) {
                if !r.created.is_empty() {
                    log.line(format!("{} launcher(s) added", r.created.len()));
                }
            }
            Ok(match report.status {
                Some(s) => format!("exited ({s})"),
                None => "finished".into(),
            })
        });
    }

    fn sync_launchers(&mut self, name: &str) {
        let n = name.to_string();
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

    fn pick_installer(&mut self) {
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

    // ---------- chrome ----------

    fn sidebar(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        // The traffic lights sit here; let the strip move the window.
        let (_, drag) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), TITLEBAR), Sense::drag());
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }

        ui.horizontal(|ui| {
            ui.add_space(4.0);
            let (r, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
            brand_mark(ui.painter(), r);
            ui.add_space(2.0);
            ui.vertical(|ui| {
                ui.add_space(-1.0);
                ui.label(theme::strong("CrossReverse").size(14.5));
                ui.add_space(-7.0);
                ui.label(
                    RichText::new(format!("Version {}", update::CURRENT_VERSION))
                        .size(11.0)
                        .color(p.text_faint),
                );
            });
        });
        ui.add_space(18.0);

        ui.spacing_mut().item_spacing.y = 2.0;
        for (v, glyph, label) in [
            (View::Bottles, icon::SQUARES_FOUR, tr("Library")),
            (View::Install, icon::DOWNLOAD_SIMPLE, tr("Install Software")),
            (View::Runtimes, icon::CPU, tr("Runtimes")),
            (View::Settings, icon::GEAR_SIX, tr("Settings")),
        ] {
            if theme::nav_item(ui, glyph, label, self.view == v).clicked() {
                self.view = v;
            }
        }
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.add_space(20.0);

        // Footer: system health, pinned to the bottom.
        egui::Panel::bottom("sidebar-footer")
            .frame(Frame::new().inner_margin(Margin::symmetric(0, 10)))
            .show_separator_line(false)
            .show(ui, |ui| {
                let fails = self
                    .doctor
                    .iter()
                    .filter(|c| c.status == Status::Fail)
                    .count();
                let warns = self
                    .doctor
                    .iter()
                    .filter(|c| c.status == Status::Warn)
                    .count();
                let (color, text) = if fails > 0 {
                    (p.danger, format!("{fails} problem{}", plural(fails)))
                } else if warns > 0 {
                    (p.warning, format!("{warns} warning{}", plural(warns)))
                } else {
                    (p.success, tr("System ready").to_string())
                };
                let resp = Frame::new()
                    .fill(p.surface)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            theme::status_dot(ui, color);
                            ui.vertical(|ui| {
                                ui.label(theme::strong(text).size(12.5));
                                ui.add_space(-7.0);
                                // With no default chosen, new bottles use the first
                                // usable runtime, so show that one.
                                let rt = self
                                    .ctx
                                    .runtimes
                                    .resolve(None, self.ctx.settings.default_runtime())
                                    .map(|r| r.name)
                                    .unwrap_or_else(|_| "no runtime".to_string());
                                ui.label(
                                    RichText::new(format!("Default runtime: {rt}"))
                                        .size(11.0)
                                        .color(p.text_faint),
                                );
                            });
                        });
                    })
                    .response
                    .interact(Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.clicked() {
                    self.view = View::Runtimes;
                }
            });

        ui.horizontal(|ui| {
            ui.add_space(8.0);
            theme::overline(ui, tr("Bottles"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::icon_button(ui, icon::PLUS, tr("New bottle")).clicked() {
                    self.new_bottle = Some(self.new_bottle_form());
                }
            });
        });
        egui::ScrollArea::vertical()
            .id_salt("bottle-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let rows: Vec<(String, String)> = self
                    .bottles
                    .iter()
                    .map(|b| {
                        (
                            b.name.clone(),
                            format!(
                                "{} · {}{}",
                                pretty_winver(b.windows_version().unwrap_or("")),
                                b.runtime_name().unwrap_or("default runtime"),
                                if b.is_managed() { " · shared" } else { "" }
                            ),
                        )
                    })
                    .collect();
                for (name, sub) in rows {
                    let sel = self.view == View::Bottles
                        && self.selected.as_deref() == Some(name.as_str());
                    let star = self.default_bottle.as_deref() == Some(name.as_str());
                    if theme::list_row(ui, &name, &sub, sel, star).clicked() {
                        self.selected = Some(name);
                        self.view = View::Bottles;
                    }
                }
                if self.bottles.is_empty() {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        theme::muted(ui, tr("No bottles yet"));
                    });
                }
            });
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        ui.horizontal_centered(|ui| {
            match self.tasks.latest() {
                Some((TaskState::Running, title, detail)) => {
                    ui.add(egui::Spinner::new().size(13.0).color(p.accent));
                    ui.label(theme::strong(title).size(12.5));
                    if !detail.is_empty() {
                        ui.add(
                            egui::Label::new(RichText::new(detail).size(12.5).color(p.text_muted))
                                .truncate(),
                        );
                    }
                }
                Some((state, title, detail)) => {
                    let (g, c) = if state == TaskState::Failed {
                        (icon::X_CIRCLE, p.danger)
                    } else {
                        (icon::CHECK_CIRCLE, p.success)
                    };
                    ui.label(RichText::new(g).size(14.0).color(c));
                    ui.label(theme::strong(title).size(12.5));
                    ui.add(
                        egui::Label::new(RichText::new(detail).size(12.5).color(p.text_muted))
                            .truncate(),
                    );
                }
                None => {
                    ui.label(
                        RichText::new(icon::CHECK_CIRCLE)
                            .size(14.0)
                            .color(p.text_faint),
                    );
                    ui.label(
                        RichText::new(if self.status.is_empty() {
                            tr("Ready")
                        } else {
                            self.status.as_str()
                        })
                        .size(12.5)
                        .color(p.text_muted),
                    );
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let running = self.tasks.running();
                let label = if running > 0 {
                    format!("Activity ({running})")
                } else {
                    tr("Activity").to_string()
                };
                let glyph = if self.activity_open {
                    icon::CARET_DOWN
                } else {
                    icon::CARET_UP
                };
                if theme::button(ui, Kind::Ghost, Some(glyph), &label).clicked() {
                    self.activity_open = !self.activity_open;
                }
            });
        });
    }

    // ---------- bottles ----------

    fn bottles_view(&mut self, ui: &mut Ui) {
        let Some(name) = self.selected.clone() else {
            self.empty_library(ui);
            return;
        };
        let Some(b) = self.bottle(&name).cloned() else {
            return;
        };
        let p = Palette::of(ui);
        let is_default = self.default_bottle.as_deref() == Some(b.name.as_str());
        let rt_name = b
            .runtime_name()
            .or(self.ctx.settings.default_runtime())
            .unwrap_or("none")
            .to_string();
        let graphics = match b.graphics_backend().ok().flatten() {
            Some(g) => g.to_string(),
            None if b.flag(FLAG_AUTO_GRAPHICS).unwrap_or(false) => "Best".into(),
            None => "Auto".into(),
        };

        // Header.
        ui.horizontal(|ui| {
            theme::avatar(ui, &theme::initial(&b.name), 56.0, &b.name);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(theme::title(&b.name));
                    if is_default {
                        theme::chip(ui, tr("Default"), Tone::Accent);
                    }
                    if b.is_managed() {
                        theme::chip(ui, tr("Shared"), Tone::Warning);
                    }
                });
                ui.add_space(-4.0);
                let desc = b.description().filter(|d| *d != b.name).unwrap_or("");
                if !desc.is_empty() {
                    theme::muted(ui, desc);
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    theme::chip(
                        ui,
                        &pretty_winver(b.windows_version().unwrap_or("")),
                        Tone::Neutral,
                    );
                    theme::chip(
                        ui,
                        if b.arch() == crossreverse_core::WineArch::Win64 {
                            "64-bit"
                        } else {
                            "32-bit"
                        },
                        Tone::Neutral,
                    );
                    theme::chip(ui, &format!("Runtime: {rt_name}"), Tone::Neutral);
                    theme::chip(ui, &format!("Graphics: {graphics}"), Tone::Neutral);
                });
            });
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                ui.add_space(2.0);
                if theme::primary(ui, icon::PLAY, tr("Run Program…")).clicked() {
                    self.run_form = Some(self.run_form(&b.name));
                }
                if theme::secondary(ui, icon::DOWNLOAD_SIMPLE, tr("Install…")).clicked() {
                    self.install.new_bottle = false;
                    self.install.existing = b.name.clone();
                    self.view = View::Install;
                }
                ui.add_space(4.0);
                self.bottle_menu(ui, &b);
                icon_menu(ui, icon::POWER, tr("Quit programs"), |ui| {
                    if ui
                        .button(format!("{}  {}", icon::STOP_CIRCLE, tr("Quit Programs")))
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
                        .button(format!("{}  {}", icon::ARROWS_CLOCKWISE, tr("Reboot")))
                        .on_hover_text("Restart like Windows does (runs pending setup steps)")
                        .clicked()
                    {
                        self.launch(
                            &b.name,
                            RunMode::Exe {
                                program: "wineboot".into(),
                                args: vec!["-r".into()],
                            },
                            false,
                            format!("Reboot {}", b.name),
                        );
                    }
                    if ui
                        .button(
                            RichText::new(format!("{}  {}", icon::POWER, tr("Force Quit")))
                                .color(p.danger),
                        )
                        .on_hover_text("Kill everything in this bottle at once")
                        .clicked()
                    {
                        self.launch(
                            &b.name,
                            RunMode::Wineserver {
                                args: vec!["-k9".into()],
                            },
                            false,
                            format!("Force quit {}", b.name),
                        );
                    }
                });
                if theme::icon_button(ui, icon::TERMINAL_WINDOW, tr("Open Terminal")).clicked() {
                    self.open_in_terminal(&b.name);
                }
                if theme::icon_button(ui, icon::FOLDER_OPEN, tr("Open C: Drive")).clicked() {
                    let _ = Command::new("/usr/bin/open").arg(b.drive_c()).spawn();
                }
            });
        });
        ui.add_space(18.0);
        if b.is_managed() {
            theme::callout(ui, Tone::Warning, icon::INFO, |ui| {
                ui.label(
                    "This bottle is shared with every user of this Mac. Opening a program makes your private copy first.",
                );
            });
            ui.add_space(10.0);
        }
        theme::segmented(
            ui,
            &mut self.bottle_tab,
            &[
                (BottleTab::Programs, tr("Programs")),
                (BottleTab::Installed, tr("Installed")),
                (BottleTab::Tools, tr("Windows Tools")),
                (BottleTab::Logs, tr("Logs")),
                (BottleTab::Settings, tr("Settings")),
            ],
        );
        ui.add_space(14.0);

        egui::ScrollArea::vertical()
            .id_salt("bottle-view")
            .auto_shrink([false, false])
            .show(ui, |ui| match self.bottle_tab {
                BottleTab::Programs => self.programs(ui, &b),
                BottleTab::Installed => self.installed(ui, &b),
                BottleTab::Tools => self.tools(ui, &b),
                BottleTab::Logs => self.logs_tab(ui, &b),
                BottleTab::Settings => self.bottle_settings(ui, &b),
            });
    }

    fn bottle_menu(&mut self, ui: &mut Ui, b: &Bottle) {
        let p = Palette::of(ui);
        icon_menu(ui, icon::DOTS_THREE, tr("More actions"), |ui| {
            if ui
                .button(format!("{}  {}", icon::PLUS, tr("Add Program…")))
                .clicked()
            {
                self.pick_program(&b.name);
            }
            if ui
                .button(format!(
                    "{}  {}",
                    icon::ARROWS_CLOCKWISE,
                    tr("Sync Launchers")
                ))
                .clicked()
            {
                self.sync_launchers(&b.name);
            }
            if ui
                .button(format!(
                    "{}  {}",
                    icon::ARROW_SQUARE_OUT,
                    tr("Show Launchers in Finder")
                ))
                .clicked()
            {
                let dir = self.ctx.settings.launchers_dir().join(&b.name);
                let _ = std::fs::create_dir_all(&dir);
                let _ = Command::new("/usr/bin/open").arg(dir).spawn();
            }
            ui.separator();
            if self.default_bottle.as_deref() != Some(b.name.as_str())
                && ui
                    .button(format!("{}  {}", icon::STAR, tr("Make Default")))
                    .clicked()
            {
                let _ = self.ctx.store.set_default(&b.name);
                self.refresh();
            }
            if ui
                .button(format!("{}  {}", icon::PENCIL_SIMPLE, tr("Rename…")))
                .clicked()
            {
                self.rename = Some((b.name.clone(), b.name.clone()));
            }
            if ui
                .button(format!("{}  {}", icon::COPY, tr("Duplicate…")))
                .clicked()
            {
                self.copy = Some((b.name.clone(), format!("{} copy", b.name)));
            }
            if ui
                .button(format!("{}  {}", icon::ARCHIVE, tr("Archive…")))
                .clicked()
            {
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
            }
            ui.separator();
            if ui
                .button(format!("{}  {}", icon::WRENCH, tr("Repair Bottle")))
                .on_hover_text("Restore Windows system files removed by anti-virus or quarantine")
                .clicked()
            {
                let n = b.name.clone();
                self.spawn(format!("Repair {n}"), move |c, log| {
                    let l = Launcher::new(&c.settings, &c.store, &c.runtimes);
                    let r = maintenance::repair(&l, &n).map_err(|e| e.to_string())?;
                    for a in &r.actions {
                        log.line(a.clone());
                    }
                    Ok(format!(
                        "{} missing system files before, {} after",
                        r.missing_before.len(),
                        r.missing_after.len()
                    ))
                });
                self.activity_open = true;
            }
            if ui
                .button(format!("{}  {}", icon::ARROWS_CLOCKWISE, tr("Upgrade Now")))
                .on_hover_text("Apply pending bottle template upgrades")
                .clicked()
            {
                let n = b.name.clone();
                self.spawn(format!("Upgrade {n}"), move |c, _| {
                    let mut bb = c.store.open(Some(&n)).map_err(|e| e.to_string())?;
                    bb.set_bottle_value("TemplateRevision", "1");
                    bb.save().map_err(|e| e.to_string())?;
                    let l = Launcher::new(&c.settings, &c.store, &c.runtimes);
                    let p = l
                        .prepare(
                            Some(&n),
                            RunMode::Wineserver {
                                args: vec!["-w".into()],
                            },
                            &LaunchOptions::default(),
                        )
                        .map_err(|e| e.to_string())?;
                    let steps = p.template_steps.len();
                    l.execute(p).map_err(|e| e.to_string())?;
                    Ok(format!("{steps} step(s) applied"))
                });
            }
            if ui
                .button(format!("{}  {}", icon::PENCIL_SIMPLE, tr("New Bottle ID")))
                .on_hover_text("Give the bottle a new identity; its launchers are rebuilt")
                .clicked()
            {
                let n = b.name.clone();
                self.spawn(format!("New id for {n}"), move |c, _| {
                    let (id, had) =
                        maintenance::set_uuid(&c.store, &n, None).map_err(|e| e.to_string())?;
                    if had {
                        let bb = c.store.open(Some(&n)).map_err(|e| e.to_string())?;
                        let _ = desktop::sync(&bb, &c.settings.launchers_dir(), &cli_executable());
                    }
                    Ok(format!("id {id}"))
                });
            }
            ui.separator();
            if !b.is_managed()
                && ui
                    .button(format!("{}  {}", icon::GLOBE, tr("Share with All Users")))
                    .on_hover_text(maintenance::SHARED_ROOT)
                    .clicked()
            {
                let n = b.name.clone();
                self.spawn(format!("Share {n}"), move |c, _| {
                    let d = maintenance::publish(
                        &c.store,
                        &n,
                        Path::new(maintenance::SHARED_ROOT),
                        false,
                    )
                    .map_err(|e| e.to_string())?;
                    Ok(format!("shared at {}", d.display()))
                });
            }
            if ui
                .button(format!(
                    "{}  {}",
                    icon::PACKAGE,
                    tr("Export Installer Package…")
                ))
                .on_hover_text("A macOS .pkg that installs this bottle for all users")
                .clicked()
            {
                if let Some(dest) = rfd::FileDialog::new()
                    .set_file_name(format!("{}.pkg", b.name))
                    .save_file()
                {
                    let n = b.name.clone();
                    self.spawn(format!("Package {n}"), move |c, _| {
                        maintenance::package(&c.store, &n, &dest, "1.0")
                            .map_err(|e| e.to_string())?;
                        Ok(format!("saved {}", dest.display()))
                    });
                }
            }
            ui.separator();
            if ui
                .button(
                    RichText::new(format!("{}  {}", icon::TRASH, tr("Delete Bottle…")))
                        .color(p.danger),
                )
                .clicked()
            {
                self.confirm_delete = Some(b.name.clone());
            }
        });
    }

    fn empty_library(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        ui.add_space(ui.available_height() * 0.18);
        ui.vertical_centered(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(72.0), Sense::hover());
            ui.painter()
                .rect_filled(r, CornerRadius::same(20), p.accent_soft);
            ui.painter().text(
                r.center(),
                Align2::CENTER_CENTER,
                icon::WINE,
                FontId::proportional(34.0),
                p.accent,
            );
            ui.add_space(12.0);
            ui.label(theme::title("Run Windows apps on your Mac"));
            ui.add_space(-2.0);
            theme::muted(
                ui,
                "A bottle is a self-contained Windows environment. Create one, or install an app and a bottle is made for it.",
            );
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                let w = 170.0 + 175.0 + 8.0;
                ui.add_space((ui.available_width() - w).max(0.0) / 2.0);
                if theme::primary(ui, icon::PLUS, "Create a Bottle").clicked() {
                    self.new_bottle = Some(self.new_bottle_form());
                }
                if theme::secondary(ui, icon::DOWNLOAD_SIMPLE, "Install Software").clicked() {
                    self.view = View::Install;
                }
            });
            ui.add_space(10.0);
            ui.label(
                RichText::new("You can also drop a Windows installer (.exe or .msi) onto this window.")
                    .size(12.0)
                    .color(p.text_faint),
            );
        });
    }

    fn programs(&mut self, ui: &mut Ui, b: &Bottle) {
        let p = Palette::of(ui);
        let ctx = ui.ctx().clone();
        let entries: Vec<MenuEntry> = self
            .menus_for(b)
            .into_iter()
            .filter(|e| !e.hidden)
            .collect();
        if entries.is_empty() {
            theme::card(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(18.0);
                    ui.label(
                        RichText::new(icon::APP_WINDOW)
                            .size(34.0)
                            .color(p.text_faint),
                    );
                    ui.label(theme::strong(tr("No programs yet")).size(15.0));
                    theme::muted(
                        ui,
                        "Add a game or program you already have, install software, or run a program directly.",
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add_space((ui.available_width() - 440.0).max(0.0) / 2.0);
                        if theme::secondary(ui, icon::PLUS, tr("Add Program…"))
                            .on_hover_text("A game or program that is already on this Mac or in the bottle")
                            .clicked()
                        {
                            self.pick_program(&b.name);
                        }
                        if theme::secondary(ui, icon::DOWNLOAD_SIMPLE, "Install Software").clicked()
                        {
                            self.install.new_bottle = false;
                            self.install.existing = b.name.clone();
                            self.view = View::Install;
                        }
                        if theme::secondary(ui, icon::PLAY, tr("Run Program…")).clicked() {
                            self.run_form = Some(self.run_form(&b.name));
                        }
                    });
                    ui.add_space(18.0);
                });
            });
            return;
        }
        ui.horizontal(|ui| {
            theme::overline(
                ui,
                &format!("{} program{}", entries.len(), plural(entries.len())),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::button(ui, Kind::Secondary, Some(icon::PLUS), tr("Add Program…"))
                    .on_hover_text("A game or program that is already on this Mac or in the bottle")
                    .clicked()
                {
                    self.pick_program(&b.name);
                }
            });
        });
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(12.0);
            for e in entries {
                let png = b.desktopdata().join("icons").join(format!("{}.png", e.id));
                let tex = if png.is_file() {
                    self.icon(&ctx, &png)
                } else {
                    None
                };
                let resp = theme::tile(ui, Vec2::new(132.0, 124.0), &e.name, |ui, r| match &tex {
                    Some(t) => {
                        egui::Image::from_texture(t)
                            .fit_to_exact_size(r.size())
                            .paint_at(ui, r);
                    }
                    None => {
                        ui.painter().rect_filled(r, CornerRadius::same(12), p.field);
                        ui.painter().text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            icon::APP_WINDOW,
                            FontId::proportional(28.0),
                            p.text_faint,
                        );
                    }
                });
                let mut remove = false;
                resp.context_menu(|ui| {
                    if ui
                        .button(format!("{}  {}", icon::PLAY, tr("Open")))
                        .clicked()
                    {
                        self.launch(
                            &b.name,
                            RunMode::Start {
                                document: e.lnk.to_string_lossy().into_owned(),
                            },
                            true,
                            format!("Open {}", e.name),
                        );
                        ui.close();
                    }
                    if let Some(t) = e.target_unix.as_ref().filter(|t| t.exists()) {
                        if ui
                            .button(format!("{}  {}", icon::FOLDER_OPEN, tr("Show in Finder")))
                            .clicked()
                        {
                            let _ = Command::new("/usr/bin/open").arg("-R").arg(t).spawn();
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui
                        .button(format!(
                            "{}  {}",
                            icon::MINUS_CIRCLE,
                            tr("Remove from Programs")
                        ))
                        .on_hover_text("Deletes only the shortcut; the program stays where it is")
                        .clicked()
                    {
                        remove = true;
                        ui.close();
                    }
                });
                if remove {
                    match std::fs::remove_file(&e.lnk) {
                        Ok(()) => {
                            self.status = format!("Removed '{}' from Programs", e.name);
                            self.rescan_programs(b);
                        }
                        Err(err) => self.status = format!("Could not remove '{}': {err}", e.name),
                    }
                    continue;
                }
                if resp
                    .on_hover_text(e.target.clone().unwrap_or_default())
                    .clicked()
                {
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
    }

    fn tools(&mut self, ui: &mut Ui, b: &Bottle) {
        let p = Palette::of(ui);
        theme::overline(ui, tr("Control panels"));
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(12.0);
            for panel in panels::list(b) {
                let glyph = match panel.id.as_str() {
                    "winecfg" => icon::SLIDERS,
                    "regedit" => icon::TREE_STRUCTURE,
                    "taskmgr" => icon::PULSE,
                    "control" => icon::GEAR_SIX,
                    "explorer" => icon::FOLDER_OPEN,
                    "cmd" => icon::TERMINAL,
                    "uninstaller" => icon::TRASH,
                    "joystick" => icon::GAME_CONTROLLER,
                    "internet" => icon::GLOBE,
                    "dxdiag" => icon::INFO,
                    "notepad" => icon::PENCIL_SIMPLE,
                    _ => icon::WRENCH,
                };
                let resp = theme::tile(ui, Vec2::new(132.0, 124.0), &panel.name, |ui, r| {
                    let r = egui::Rect::from_center_size(r.center(), Vec2::splat(46.0));
                    ui.painter()
                        .rect_filled(r, CornerRadius::same(12), p.accent_soft);
                    ui.painter().text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        glyph,
                        FontId::proportional(22.0),
                        p.accent,
                    );
                });
                if resp.on_hover_text(&panel.description).clicked() {
                    self.launch(
                        &b.name,
                        panel.mode(),
                        true,
                        format!("{} ({})", panel.name, b.name),
                    );
                }
            }
        });
    }

    fn installed(&mut self, ui: &mut Ui, b: &Bottle) {
        let p = Palette::of(ui);
        let apps = self.apps_for(b);
        theme::section(
            ui,
            tr("Installed programs"),
            Some("From Windows' Add/Remove Programs list in this bottle."),
            |ui| {
                if apps.is_empty() {
                    theme::muted(ui, "No programs are registered yet.");
                }
                for (i, a) in apps.iter().enumerate() {
                    if i > 0 {
                        theme::divider(ui);
                    }
                    ui.horizontal(|ui| {
                        ui.set_min_height(34.0);
                        category_badge(ui, "", 30.0);
                        ui.vertical(|ui| {
                            ui.label(theme::strong(&a.display_name));
                            ui.add_space(-6.0);
                            let mut sub: Vec<&str> = Vec::new();
                            if !a.version.is_empty() {
                                sub.push(&a.version);
                            }
                            if !a.publisher.is_empty() {
                                sub.push(&a.publisher);
                            }
                            ui.label(
                                RichText::new(sub.join(" · "))
                                    .size(11.5)
                                    .color(p.text_faint),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if !a.uninstall.is_empty()
                                && theme::button(ui, Kind::Ghost, Some(icon::TRASH), "")
                                    .on_hover_text("Uninstall")
                                    .clicked()
                            {
                                self.launch(
                                    &b.name,
                                    RunMode::Exe {
                                        program: "uninstaller".into(),
                                        args: vec!["--remove".into(), a.key.clone()],
                                    },
                                    false,
                                    format!("Uninstall {}", a.display_name),
                                );
                            }
                            theme::chip(
                                ui,
                                if a.scope == "user" {
                                    "this user"
                                } else {
                                    "all users"
                                },
                                Tone::Neutral,
                            );
                        });
                    });
                }
            },
        );
    }

    fn logs_tab(&mut self, ui: &mut Ui, b: &Bottle) {
        let p = Palette::of(ui);
        theme::section(
            ui,
            tr("Debug logs"),
            Some("Pick a preset in Run Program to record what Wine does."),
            |ui| {
                let list = logs::list(b);
                if list.is_empty() {
                    theme::muted(ui, "No logs yet.");
                }
                for (i, l) in list.into_iter().take(20).enumerate() {
                    if i > 0 {
                        theme::divider(ui);
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon::FILE_PLUS).color(p.text_faint));
                        ui.label(
                            RichText::new(l.path.file_name().unwrap_or_default().to_string_lossy())
                                .monospace()
                                .size(12.5),
                        );
                        theme::chip(ui, &format!("{} KB", l.size / 1024), Tone::Neutral);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::button(ui, Kind::Secondary, None, tr("Open")).clicked() {
                                let text = logs::tail(&l.path, 8 * 1024 * 1024).unwrap_or_default();
                                self.log_view = Some(LogView {
                                    path: l.path.clone(),
                                    text,
                                    filter: logs::Filter {
                                        collapse: true,
                                        ..Default::default()
                                    },
                                    grep: String::new(),
                                });
                            }
                        });
                    });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::button(ui, Kind::Ghost, Some(icon::TRASH), tr("Delete Logs"))
                            .clicked()
                        {
                            let n = logs::prune(b, 0);
                            self.status = format!("Deleted {n} log(s)");
                        }
                        if theme::button(
                            ui,
                            Kind::Ghost,
                            Some(icon::ARROW_SQUARE_OUT),
                            tr("Show in Finder"),
                        )
                        .clicked()
                        {
                            let dir = logs::logs_dir(b);
                            let _ = std::fs::create_dir_all(&dir);
                            let _ = Command::new("/usr/bin/open").arg(dir).spawn();
                        }
                    });
                });
            },
        );
    }

    fn bottle_settings(&mut self, ui: &mut Ui, b: &Bottle) {
        let p = Palette::of(ui);
        let mut b = b.clone();
        let rt = self
            .ctx
            .runtimes
            .resolve(b.runtime_name(), self.ctx.settings.default_runtime())
            .ok();

        theme::section(
            ui,
            tr("Compatibility"),
            Some("How Windows programs in this bottle are run."),
            |ui| {
                theme::form_row(
                    ui,
                    tr("Runtime"),
                    Some("The Wine build this bottle uses"),
                    |ui| {
                        let rname = b.runtime_name().unwrap_or("").to_string();
                        egui::ComboBox::from_id_salt("runtime")
                            .width(220.0)
                            .selected_text(if rname.is_empty() { "Default" } else { &rname })
                            .show_ui(ui, |ui| {
                                for r in self.ctx.runtimes.list().into_iter().flatten() {
                                    if ui.selectable_label(rname == r.name, &r.name).clicked() {
                                        b.set_bottle_value("Runtime", &r.name);
                                        self.save_bottle(&b);
                                    }
                                }
                            });
                    },
                );
                theme::divider(ui);
                theme::form_row(
                    ui,
                    tr("Windows version"),
                    Some("Reported to programs"),
                    |ui| {
                        let winver = b.windows_version().unwrap_or("?").to_string();
                        egui::ComboBox::from_id_salt("winver")
                            .width(220.0)
                            .selected_text(pretty_winver(&winver))
                            .show_ui(ui, |ui| {
                                for v in [
                                    "win11", "win10", "win81", "win8", "win7", "vista", "winxp64",
                                    "winxp", "win2k", "win98",
                                ] {
                                    if ui.selectable_label(winver == v, pretty_winver(v)).clicked()
                                    {
                                        let n = b.name.clone();
                                        let v = v.to_string();
                                        self.spawn(
                                            format!("Set Windows version {v}"),
                                            move |c, _| {
                                                let launcher = Launcher::new(
                                                    &c.settings,
                                                    &c.store,
                                                    &c.runtimes,
                                                );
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
                                                let mut b = c
                                                    .store
                                                    .open(Some(&n))
                                                    .map_err(|e| e.to_string())?;
                                                b.set_bottle_value("WindowsVersion", &v);
                                                b.save().map_err(|e| e.to_string())?;
                                                Ok(format!("now {v}"))
                                            },
                                        );
                                    }
                                }
                            });
                    },
                );
                theme::divider(ui);
                theme::form_row(
                    ui,
                    tr("Graphics"),
                    Some("How DirectX is translated"),
                    |ui| {
                        let current = b.graphics_backend().ok().flatten();
                        let best = b.flag(FLAG_AUTO_GRAPHICS).unwrap_or(false);
                        let label = match (current, best) {
                            (Some(g), _) => g.label().to_string(),
                            (None, true) => tr("Best backend for each program").to_string(),
                            (None, false) => "Automatic".into(),
                        };
                        egui::ComboBox::from_id_salt("graphics")
                        .width(220.0)
                        .selected_text(label)
                        .show_ui(ui, |ui| {
                            let auto_label = match &rt {
                                Some(r) => format!(
                                    "Automatic ({})",
                                    crossreverse_core::graphics::default_backend(r)
                                ),
                                None => "Automatic".into(),
                            };
                            if ui
                                .selectable_label(
                                    current.is_none() && best,
                                    tr("Best backend for each program"),
                                )
                                .on_hover_text(
                                    "Picks D3DMetal, DXMT, DXVK or OpenGL from each program's DirectX version",
                                )
                                .clicked()
                            {
                                b.set_graphics_backend(None);
                                b.set_flag(FLAG_AUTO_GRAPHICS, Some(true));
                                self.save_bottle(&b);
                            }
                            if ui
                                .selectable_label(current.is_none() && !best, auto_label)
                                .clicked()
                            {
                                b.set_graphics_backend(None);
                                b.set_flag(FLAG_AUTO_GRAPHICS, Some(false));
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
                                    g.label().to_string()
                                } else {
                                    format!("{} (unavailable)", g.label())
                                };
                                if ui.selectable_label(current == Some(g), text).clicked() {
                                    b.set_graphics_backend(Some(g));
                                    self.save_bottle(&b);
                                }
                            }
                        });
                    },
                );
                theme::divider(ui);
                theme::form_row(
                    ui,
                    tr("Synchronization"),
                    Some("msync is fastest on macOS"),
                    |ui| {
                        let mode = b.sync_mode();
                        egui::ComboBox::from_id_salt("sync")
                            .width(220.0)
                            .selected_text(mode)
                            .show_ui(ui, |ui| {
                                for m in ["msync", "esync", "none"] {
                                    if ui.selectable_label(mode == m, m).clicked()
                                        && b.set_sync(m).is_ok()
                                    {
                                        self.save_bottle(&b);
                                    }
                                }
                            });
                    },
                );
            },
        );
        ui.add_space(12.0);

        theme::section(
            ui,
            tr("Display"),
            Some("Applied the next time a program starts."),
            |ui| {
                let emu = b.mode_emulation();
                let supported = rt.as_ref().is_some_and(|r| r.supports_mode_emulation());
                let label = |v: Option<bool>| match v {
                    None => "Automatic (old DirectX games)",
                    Some(true) => "On",
                    Some(false) => "Off",
                };
                theme::form_row(
                    ui,
                    tr("Classic resolutions"),
                    Some(if supported {
                        "Fakes 640x480 and similar for old 4:3 games"
                    } else {
                        "Needs Wine 10+; turning it on switches the runtime"
                    }),
                    |ui| {
                        egui::ComboBox::from_id_salt("emulate-modes")
                            .width(220.0)
                            .selected_text(label(emu))
                            .show_ui(ui, |ui| {
                                for v in [None, Some(true), Some(false)] {
                                    if ui.selectable_label(emu == v, label(v)).clicked() && emu != v
                                    {
                                        let n = b.name.clone();
                                        self.spawn(
                                            format!("Classic resolutions: {}", label(v)),
                                            move |c, log| {
                                                let launcher = Launcher::new(
                                                    &c.settings,
                                                    &c.store,
                                                    &c.runtimes,
                                                );
                                                if let Some(rt) = launcher
                                                    .set_mode_emulation(&n, v)
                                                    .map_err(|e| e.to_string())?
                                                {
                                                    log.line(format!(
                                                        "moved '{n}' to runtime '{rt}'; it is upgraded on the next launch"
                                                    ));
                                                }
                                                Ok(format!("now {}", label(v)))
                                            },
                                        );
                                    }
                                }
                            });
                    },
                );
                theme::divider(ui);
                for (i, (flag, label, help)) in [
                    (
                        FLAG_HIGH_RES,
                        tr("High resolution (Retina) mode"),
                        "Programs see the screen's full pixel count",
                    ),
                    (
                        FLAG_METAL_HUD,
                        tr("Metal performance HUD"),
                        "Frame rate and GPU timing overlay",
                    ),
                    (
                        FLAG_DLSS,
                        tr("DLSS (via MetalFX)"),
                        "D3DMetal or DXMT, Apple silicon, macOS 14+",
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    if i > 0 {
                        theme::divider(ui);
                    }
                    theme::form_row(ui, label, Some(help), |ui| {
                        let mut on = b.flag(flag).unwrap_or(false);
                        if toggle(ui, &mut on).changed() {
                            b.set_flag(flag, Some(on));
                            self.save_bottle(&b);
                        }
                    });
                }
            },
        );
        ui.add_space(12.0);

        theme::section(ui, tr("General"), None, |ui| {
            theme::form_row(ui, tr("Description"), None, |ui| {
                let mut desc = b.description().unwrap_or("").to_string();
                if theme::text_field(ui, &mut desc, "What this bottle is for", 320.0).lost_focus()
                    && Some(desc.as_str()) != b.description()
                {
                    b.set_bottle_value("Description", &desc);
                    self.save_bottle(&b);
                }
            });
            theme::divider(ui);
            theme::form_row(ui, "Location", None, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::icon_button(ui, icon::ARROW_SQUARE_OUT, "Show in Finder").clicked() {
                        let _ = Command::new("/usr/bin/open").arg(&b.path).spawn();
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        theme::path_label(ui, &b.path.display().to_string());
                    });
                });
            });
            let recipes = b.installed_recipes();
            if !recipes.is_empty() {
                theme::divider(ui);
                theme::form_row(ui, "Installed recipes", None, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for r in &recipes {
                            theme::chip(ui, r, Tone::Neutral);
                        }
                    });
                });
            }
        });
        ui.add_space(12.0);

        let sys = crossreverse_core::registry::Hive::load(&b.path.join("system.reg"));
        let user = crossreverse_core::registry::Hive::load(&b.path.join("user.reg"));
        let assocs = crossreverse_core::registry::associations(&sys, &user);
        if !assocs.is_empty() {
            let mut toggled = false;
            theme::section(
                ui,
                tr("File associations"),
                Some("Checked types open in this bottle when you double-click them in Finder."),
                |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for a in &assocs {
                            let mut on = b.association_enabled(&a.extension);
                            if ui
                                .checkbox(&mut on, format!(".{}", a.extension))
                                .on_hover_text(&a.program)
                                .changed()
                            {
                                b.set_association(&a.extension, on);
                                toggled = true;
                            }
                        }
                    });
                },
            );
            if toggled {
                self.save_bottle(&b);
                let n = b.name.clone();
                self.spawn("Update file associations", move |c, _| {
                    let bb = c.store.open(Some(&n)).map_err(|e| e.to_string())?;
                    let r = desktop::sync(&bb, &c.settings.launchers_dir(), &cli_executable())
                        .map_err(|e| e.to_string())?;
                    Ok(format!("{} launcher(s) rebuilt", r.created.len()))
                });
            }
            ui.add_space(12.0);
        }

        let mut changed = false;
        ui.columns(2, |cols| {
            changed |= key_value_card(
                &mut cols[0],
                tr("Environment variables"),
                "Set for every program in this bottle.",
                &mut b,
                SECTION_ENV,
                "=",
                (&mut self.env_key, "NAME"),
                (&mut self.env_val, "value"),
            );
            changed |= key_value_card(
                &mut cols[1],
                tr("DLL overrides"),
                "native (n), builtin (b), or disabled.",
                &mut b,
                SECTION_DLL,
                " = ",
                (&mut self.dll_key, "dll, e.g. d3d11"),
                (&mut self.dll_val, "n,b"),
            );
        });
        if changed {
            self.save_bottle(&b);
        }
        let _ = p;
        ui.add_space(12.0);
    }

    // ---------- install ----------

    fn install_view(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        theme::page_header(
            ui,
            tr("Install Software"),
            tr("Pick an app from the catalog, or run any Windows installer."),
            |ui| {
                if theme::secondary(ui, icon::FILE_PLUS, tr("Choose Installer…"))
                    .on_hover_text("Pick any setup.exe or .msi")
                    .clicked()
                {
                    self.pick_installer();
                }
                if theme::button(ui, Kind::Ghost, Some(icon::ARCHIVE), tr("Import CrossTie…"))
                    .on_hover_text("Convert a .tie or .c4p file into recipes (marked untrusted)")
                    .clicked()
                {
                    if let Some(f) = rfd::FileDialog::new()
                        .add_filter("CrossTie", &["tie", "c4p", "xml"])
                        .pick_file()
                    {
                        self.spawn("Import CrossTie file", move |c, log| {
                            let rep = crosstie::import_file(&f).map_err(|e| e.to_string())?;
                            for w in rep.warnings.iter().take(5) {
                                log.line(format!("warning: {w}"));
                            }
                            let name = format!(
                                "crosstie-{}",
                                f.file_stem().unwrap_or_default().to_string_lossy()
                            );
                            let out = crosstie::save_bundle(
                                &c.settings.user_dir,
                                &name,
                                &rep.recipes,
                                false,
                            )
                            .map_err(|e| e.to_string())?;
                            Ok(format!(
                                "{} recipes into {}",
                                rep.recipes.len(),
                                out.display()
                            ))
                        });
                    }
                }
                let last = match feed::last_updated(&self.ctx.settings) {
                    Some(t) => format!("Last updated at unix time {t}"),
                    None if feed::feed_url(&self.ctx.settings).is_some() => "Never updated".into(),
                    None => "Set a recipe feed in Settings first".into(),
                };
                if theme::button(
                    ui,
                    Kind::Ghost,
                    Some(icon::ARROWS_CLOCKWISE),
                    tr("Update Recipes"),
                )
                .on_hover_text(last)
                .clicked()
                {
                    self.spawn("Update recipes", |mut c, log| {
                        let r = feed::update(&mut c.settings, &mut |p| log.progress(p))
                            .map_err(|e| e.to_string())?;
                        c.settings.save().map_err(|e| e.to_string())?;
                        Ok(format!("{} recipes", r.recipes))
                    });
                    self.activity_open = true;
                }
            },
        );
        let lang = i18n::language();
        let recipes: Vec<_> = if self.show_featured {
            self.catalog.featured().into_iter().cloned().collect()
        } else if self.install.search.trim().is_empty() {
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
            .default_size(290.0)
            .size_range(240.0..=420.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().inner_margin(Margin {
                left: 0,
                right: 16,
                top: 0,
                bottom: 0,
            }))
            .show(ui, |ui| {
                theme::card_frame(ui)
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_min_height(ui.available_height());
                        theme::segmented(
                            ui,
                            &mut self.show_featured,
                            &[(false, tr("All Apps")), (true, tr("Featured"))],
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add_space(2.0);
                            theme::text_field(
                                ui,
                                &mut self.install.search,
                                &format!("{}  Search apps", icon::MAGNIFYING_GLASS),
                                ui.available_width() - 4.0,
                            );
                        });
                        ui.add_space(6.0);
                        egui::ScrollArea::vertical()
                            .id_salt("recipes")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                if recipes.is_empty() {
                                    ui.add_space(8.0);
                                    ui.vertical_centered(|ui| {
                                        theme::muted(ui, tr("No matching apps"))
                                    });
                                }
                                // Imported catalogues can hold thousands of apps.
                                for r in recipes.iter().take(600) {
                                    let sel =
                                        self.install.selected.as_deref() == Some(r.id.as_str());
                                    let mut sub = if r.category.is_empty() {
                                        "App".to_string()
                                    } else {
                                        r.category.clone()
                                    };
                                    if let Some(v) = ratings::verdict(r, &self.ratings) {
                                        sub = format!("{sub} · {}", tr(v.level.label()));
                                    }
                                    if recipe_row(ui, r.display_name(&lang), &r.category, &sub, sel)
                                        .clicked()
                                    {
                                        self.trust_ok = false;
                                        self.force_ok = false;
                                        self.install.selected = Some(r.id.clone());
                                        self.install.installer_file = None;
                                        self.install.new_name = r.name.clone();
                                    }
                                }
                            });
                    });
            });

        egui::CentralPanel::default()
            .frame(Frame::new())
            .show(ui, |ui| {
                let recipe = self
                    .install
                    .selected
                    .as_ref()
                    .and_then(|id| self.catalog.get(id))
                    .cloned();
                egui::ScrollArea::vertical()
                    .id_salt("install-detail")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        match (&recipe, &self.install.installer_file) {
                            (None, None) => {
                                if !self.found.is_empty() {
                                    let found = self.found.clone();
                                    theme::section(
                                        ui,
                                        tr("Found on this Mac"),
                                        Some("Windows installers in your Downloads and Desktop folders."),
                                        |ui| {
                                            for (i, f) in found.iter().take(8).enumerate() {
                                                if i > 0 {
                                                    theme::divider(ui);
                                                }
                                                let recipe = f.recipe.as_deref().and_then(|id| self.catalog.get(id)).cloned();
                                                ui.horizontal(|ui| {
                                                    category_badge(ui, recipe.as_ref().map(|r| r.category.as_str()).unwrap_or(""), 30.0);
                                                    ui.vertical(|ui| {
                                                        ui.label(theme::strong(f.path.file_name().unwrap_or_default().to_string_lossy()));
                                                        ui.add_space(-6.0);
                                                        ui.label(
                                                            RichText::new(match &recipe {
                                                                Some(r) => format!("{} · {:.1} MB", r.name, f.size as f64 / 1e6),
                                                                None => format!("Unlisted · {:.1} MB", f.size as f64 / 1e6),
                                                            })
                                                            .size(11.5)
                                                            .color(p.text_faint),
                                                        );
                                                    });
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        if theme::button(ui, Kind::Secondary, None, tr("Use")).clicked() {
                                                            self.install.selected = f.recipe.clone();
                                                            self.install.installer_file = Some(f.path.clone());
                                                            self.install.new_name = match &recipe {
                                                                Some(r) => r.name.clone(),
                                                                None => f.path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
                                                            };
                                                        }
                                                    });
                                                });
                                            }
                                            ui.horizontal(|ui| {
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    if theme::button(ui, Kind::Ghost, Some(icon::ARROWS_CLOCKWISE), tr("Scan Again")).clicked() {
                                                        self.rescan_found();
                                                    }
                                                });
                                            });
                                        },
                                    );
                                    ui.add_space(12.0);
                                }
                                theme::card(ui, |ui| {
                                    ui.vertical_centered(|ui| {
                                        ui.add_space(40.0);
                                        ui.label(
                                            RichText::new(icon::PACKAGE)
                                                .size(40.0)
                                                .color(p.text_faint),
                                        );
                                        ui.label(theme::strong(tr("Choose an app")).size(16.0));
                                        theme::muted(
                                            ui,
                                            "Select an app from the catalog, or choose an installer from your Mac.",
                                        );
                                        ui.add_space(10.0);
                                        ui.horizontal(|ui| {
                                            ui.add_space((ui.available_width() - 170.0).max(0.0) / 2.0);
                                            if theme::secondary(ui, icon::FILE_PLUS, "Choose Installer…")
                                                .clicked()
                                            {
                                                self.pick_installer();
                                            }
                                        });
                                        ui.add_space(40.0);
                                    });
                                });
                                return;
                            }
                            (Some(r), _) => {
                                theme::card(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        category_badge(ui, &r.category, 52.0);
                                        ui.add_space(4.0);
                                        ui.vertical(|ui| {
                                            ui.label(theme::title(r.display_name(&lang)));
                                            ui.add_space(-4.0);
                                            ui.horizontal(|ui| {
                                                if !r.category.is_empty() {
                                                    theme::chip(ui, &r.category, Tone::Accent);
                                                }
                                                if let Some(h) = &r.homepage {
                                                    ui.hyperlink_to(
                                                        format!("{}  Website", icon::GLOBE),
                                                        h,
                                                    );
                                                }
                                            });
                                        });
                                    });
                                    if let Some(v) = ratings::verdict(r, &self.ratings) {
                                        ui.add_space(8.0);
                                        ui.horizontal(|ui| {
                                            let tone = match v.level {
                                                ratings::Level::RunsGreat | ratings::Level::RunsWell => Tone::Success,
                                                ratings::Level::Limited => Tone::Warning,
                                                ratings::Level::WillNotWork => Tone::Danger,
                                                ratings::Level::Untested => Tone::Neutral,
                                            };
                                            theme::chip(ui, tr(v.level.label()), tone);
                                            ui.label(RichText::new(&v.basis).size(11.5).color(p.text_faint));
                                        });
                                    }
                                    if !r.description.is_empty() {
                                        ui.add_space(8.0);
                                        ui.label(r.display_description(&lang));
                                    }
                                    if let Some(n) = &r.install_notes {
                                        ui.add_space(6.0);
                                        theme::callout(ui, Tone::Neutral, icon::INFO, |ui| {
                                            ui.label(n);
                                        });
                                    }
                                    if r.is_steam_game() {
                                        ui.add_space(6.0);
                                        theme::callout(ui, Tone::Accent, icon::GAME_CONTROLLER, |ui| {
                                            ui.label(format!(
                                                "Installed through Steam (app {}). Steam is set up in the bottle first.",
                                                r.steam_id.as_deref().unwrap_or("?")
                                            ));
                                        });
                                    }
                                    if let Some(page) = &r.download_page {
                                        ui.add_space(4.0);
                                        ui.hyperlink_to(format!("{}  Download page", icon::LINK), page);
                                    }
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(tr("Your rating")).size(12.0).color(p.text_muted));
                                        let mine = self.ratings.get(&r.id).map(|x| x.medal.clone());
                                        for (medal, label) in [
                                            ("gold", tr("Runs Great")),
                                            ("silver", tr("Runs Well")),
                                            ("bronze", tr("Runs With Problems")),
                                            ("knownnottowork", tr("Will Not Install")),
                                        ] {
                                            let kind = if mine.as_deref() == Some(medal) { Kind::Secondary } else { Kind::Ghost };
                                            if theme::button(ui, kind, None, label).clicked() {
                                                let rt = self
                                                    .ctx
                                                    .runtimes
                                                    .resolve(None, self.ctx.settings.default_runtime())
                                                    .map(|x| x.name)
                                                    .unwrap_or_default();
                                                if self.ratings.rate(&r.id, medal, "", &rt).is_ok() {
                                                    let _ = self.ratings.save(&self.ctx.settings.user_dir);
                                                }
                                            }
                                        }
                                    });
                                    if let Some(n) = &r.notes {
                                        ui.add_space(6.0);
                                        theme::callout(ui, Tone::Accent, icon::INFO, |ui| {
                                            ui.label(n);
                                        });
                                    }
                                    if let Ok(plan) = self.catalog.resolve(&r.id) {
                                        if plan.len() > 1 {
                                            ui.add_space(8.0);
                                            ui.horizontal_wrapped(|ui| {
                                                theme::muted(ui, tr("Also installs"));
                                                for x in &plan[..plan.len() - 1] {
                                                    theme::chip(ui, &x.name, Tone::Neutral);
                                                }
                                            });
                                        }
                                    }
                                    if let Some(i) = &r.installer {
                                        ui.add_space(8.0);
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(icon::LINK).color(p.text_faint),
                                            );
                                            theme::path_label(
                                                ui,
                                                i.url.as_deref().unwrap_or("You provide the installer"),
                                            );
                                        });
                                        if i.sha256.is_none() {
                                            ui.label(
                                                RichText::new(
                                                    "No pinned checksum: the download's SHA-256 is shown after it finishes.",
                                                )
                                                .size(11.5)
                                                .color(p.text_faint),
                                            );
                                        } else {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(icon::SHIELD_CHECK)
                                                        .color(p.success),
                                                );
                                                ui.label(
                                                    RichText::new("Download is verified with SHA-256")
                                                        .size(11.5)
                                                        .color(p.text_faint),
                                                );
                                            });
                                        }
                                    }
                                });
                            }
                            (None, Some(f)) => {
                                theme::card(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        category_badge(ui, "", 52.0);
                                        ui.add_space(4.0);
                                        ui.vertical(|ui| {
                                            ui.label(theme::title("Unlisted app"));
                                            ui.add_space(-4.0);
                                            theme::path_label(ui, &f.display().to_string());
                                        });
                                    });
                                    ui.add_space(10.0);
                                    theme::form_row(ui, "Installer arguments", Some("Optional"), |ui| {
                                        theme::text_field(
                                            ui,
                                            &mut self.install.unlisted_args,
                                            "/S",
                                            280.0,
                                        );
                                    });
                                });
                            }
                        }
                        ui.add_space(12.0);

                        theme::section(ui, tr("Destination"), None, |ui| {
                            theme::segmented(
                                ui,
                                &mut self.install.new_bottle,
                                &[(true, tr("New bottle")), (false, tr("Existing bottle"))],
                            );
                            ui.add_space(6.0);
                            if self.install.new_bottle {
                                theme::form_row(ui, "Bottle name", None, |ui| {
                                    theme::text_field(ui, &mut self.install.new_name, "Name", 280.0);
                                });
                            } else {
                                theme::form_row(ui, "Bottle", None, |ui| {
                                    let names: Vec<String> =
                                        self.bottles.iter().map(|b| b.name.clone()).collect();
                                    egui::ComboBox::from_id_salt("install-target")
                                        .width(280.0)
                                        .selected_text(if self.install.existing.is_empty() {
                                            "Choose a bottle"
                                        } else {
                                            &self.install.existing
                                        })
                                        .show_ui(ui, |ui| {
                                            for n in names {
                                                ui.selectable_value(
                                                    &mut self.install.existing,
                                                    n.clone(),
                                                    n,
                                                );
                                            }
                                        });
                                });
                            }
                            if recipe.is_some() {
                                theme::form_row(ui, "Installer", None, |ui| {
                                    let label = match &self.install.installer_file {
                                        Some(f) => f
                                            .file_name()
                                            .unwrap_or_default()
                                            .to_string_lossy()
                                            .into_owned(),
                                        None => "Download automatically".into(),
                                    };
                                    ui.label(label);
                                    if theme::button(ui, Kind::Ghost, None, "Choose File…").clicked() {
                                        self.install.installer_file =
                                            rfd::FileDialog::new().pick_file();
                                    }
                                });
                            }
                            let untrusted = recipe.as_ref().is_some_and(|r| {
                                self.catalog
                                    .resolve(&r.id)
                                    .map(|plan| plan.iter().any(|x| x.untrusted))
                                    .unwrap_or(r.untrusted)
                            });
                            let blocked = recipe.as_ref().is_some_and(|r| {
                                matches!(
                                    ratings::gate(r, ratings::verdict(r, &self.ratings).as_ref()),
                                    ratings::Gate::Block(_)
                                )
                            });
                            if untrusted {
                                ui.add_space(6.0);
                                theme::callout(ui, Tone::Warning, icon::WARNING, |ui| {
                                    ui.label(theme::strong("Third-party recipe"));
                                    ui.label("It was imported from a file whose signature CrossReverse cannot check.");
                                });
                                theme::form_row(ui, tr("I trust this recipe"), None, |ui| {
                                    toggle(ui, &mut self.trust_ok);
                                });
                            }
                            if blocked {
                                ui.add_space(6.0);
                                theme::callout(ui, Tone::Danger, icon::X_CIRCLE, |ui| {
                                    ui.label(theme::strong("Reported not to work on macOS"));
                                    ui.label("You can still try it.");
                                });
                                theme::form_row(ui, tr("Install anyway"), None, |ui| {
                                    toggle(ui, &mut self.force_ok);
                                });
                            }
                            ui.add_space(8.0);
                            theme::divider(ui);
                            ui.add_space(8.0);
                            let ready = (if self.install.new_bottle {
                                !self.install.new_name.trim().is_empty()
                            } else {
                                !self.install.existing.is_empty()
                            }) && (!untrusted || self.trust_ok)
                                && (!blocked || self.force_ok);
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let go = ui
                                        .add_enabled_ui(ready, |ui| {
                                            theme::primary(ui, icon::DOWNLOAD_SIMPLE, tr("Install"))
                                        })
                                        .inner
                                        .clicked();
                                    if go {
                                        self.start_install(recipe.as_ref());
                                    }
                                });
                            });
                        });
                    });
            });
    }

    fn start_install(&mut self, recipe: Option<&crossreverse_core::recipe::Recipe>) {
        let target = req_target_name(&self.install);
        let mut req = InstallRequest::new(recipe.map(|r| r.id.clone()), target.clone());
        req.installer_file = self.install.installer_file.clone();
        req.installer_args = self
            .install
            .unlisted_args
            .split_whitespace()
            .map(str::to_string)
            .collect();
        req.allow_untrusted = self.trust_ok;
        req.force = self.force_ok;
        let title = format!(
            "Install {}",
            recipe
                .map(|r| r.name.clone())
                .unwrap_or_else(|| self.install.new_name.clone())
        );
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
            for w in &report.warnings {
                log.line(format!("warning: {w}"));
            }
            for v in &report.verified {
                log.line(format!("verified {v}"));
            }
            for a in &report.new_apps {
                log.line(format!("new program: {} {}", a.display_name, a.version));
            }
            for g in &report.steam_pending {
                log.line(format!("{g}: finish the download in Steam"));
            }
            Ok(format!(
                "installed into '{}' ({} launchers)",
                report.bottle,
                report.launchers.created.len()
            ))
        });
        self.activity_open = true;
        self.view = View::Bottles;
        self.bottle_tab = BottleTab::Programs;
        match target {
            Target::New { name, .. } => self.selected = Some(name),
            Target::Existing(name) => self.selected = Some(name),
        }
    }

    // ---------- runtimes ----------

    fn runtimes_view(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        theme::page_header(
            ui,
            tr("Runtimes"),
            tr("Wine builds and graphics components CrossReverse can use."),
            |ui| {
                if theme::secondary(ui, icon::FOLDER_OPEN, tr("Add Runtime Folder…")).clicked() {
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
            },
        );
        egui::ScrollArea::vertical()
            .id_salt("runtimes")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let Some(snap) = self.runtimes_snapshot(ui.ctx()) else {
                    theme::muted(ui, "Looking for runtimes…");
                    return;
                };
                if !snap.rosetta {
                    let mut install = false;
                    theme::callout(ui, Tone::Danger, icon::WARNING, |ui| {
                        ui.label(theme::strong("Rosetta 2 is not installed"));
                        ui.label("Wine needs it on Apple silicon. macOS asks for an administrator password if needed.");
                        install = theme::primary(ui, icon::DOWNLOAD_SIMPLE, tr("Install Rosetta")).clicked();
                    });
                    if install {
                        self.spawn("Install Rosetta 2", |_, _| {
                            doctor::install_rosetta().map_err(|e| e.to_string())?;
                            Ok("installed".into())
                        });
                        self.activity_open = true;
                    }
                    ui.add_space(12.0);
                }

                let default = self.ctx.settings.default_runtime().map(str::to_string);
                theme::section(ui, tr("Wine runtimes"), None, |ui| {
                    let list = &snap.runtimes;
                    if list.is_empty() {
                        theme::muted(
                            ui,
                            "No runtimes yet. Install Wine or the Game Porting Toolkit into /Applications, or add a folder.",
                        );
                    }
                    for (i, r) in list.iter().enumerate() {
                        if i > 0 {
                            theme::divider(ui);
                        }
                        ui.add_space(4.0);
                        match r {
                            Ok((rt, version)) => {
                                let is_default = default.as_deref() == Some(rt.name.as_str());
                                ui.horizontal(|ui| {
                                    let (r, _) =
                                        ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                                    ui.painter()
                                        .rect_filled(r, CornerRadius::same(10), p.accent_soft);
                                    ui.painter().text(
                                        r.center(),
                                        Align2::CENTER_CENTER,
                                        if rt.has_d3dmetal {
                                            icon::GAME_CONTROLLER
                                        } else {
                                            icon::WINE
                                        },
                                        FontId::proportional(20.0),
                                        p.accent,
                                    );
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(theme::strong(&rt.name).size(14.5));
                                            if is_default {
                                                theme::chip(ui, "Default", Tone::Accent);
                                            }
                                            if rt.discovered {
                                                theme::chip(ui, "Found automatically", Tone::Neutral);
                                            }
                                        });
                                        ui.add_space(-4.0);
                                        theme::muted(
                                            ui,
                                            version.as_deref().unwrap_or("version unknown"),
                                        );
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if !rt.discovered
                                            && theme::button(ui, Kind::Ghost, Some(icon::TRASH), "")
                                                .on_hover_text("Remove runtime")
                                                .clicked()
                                        {
                                            self.ctx.runtimes.remove(&rt.name);
                                            let _ = self.ctx.runtimes.save();
                                            self.refresh();
                                        }
                                        if !is_default
                                            && theme::button(ui, Kind::Secondary, None, "Make Default")
                                                .clicked()
                                        {
                                            self.ctx.settings.file.set("Defaults", "Runtime", &rt.name);
                                            let _ = self.ctx.settings.save();
                                            self.refresh();
                                        }
                                    });
                                });
                                ui.horizontal_wrapped(|ui| {
                                    ui.add_space(48.0);
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    theme::chip(ui, rt.layout.as_str(), Tone::Neutral);
                                    theme::chip(ui, rt.host_arch.as_str(), Tone::Neutral);
                                    for (on, f) in [
                                        (rt.has_d3dmetal, "D3DMetal"),
                                        (rt.has_wined3d, "wined3d"),
                                        (rt.has_vulkan, "Vulkan"),
                                        (rt.has_winemetal, "DXMT-ready"),
                                    ] {
                                        if on {
                                            theme::chip(ui, f, Tone::Success);
                                        }
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.add_space(48.0);
                                    theme::path_label(ui, &rt.root.display().to_string());
                                });
                            }
                            Err((name, e)) => {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(icon::WARNING).size(18.0).color(p.danger));
                                    ui.label(theme::strong(name));
                                    ui.label(RichText::new(e.to_string()).color(p.danger));
                                });
                            }
                        }
                        ui.add_space(4.0);
                    }
                });
                ui.add_space(12.0);

                ui.columns(2, |cols| {
                    theme::section(
                        &mut cols[0],
                        "Install a runtime",
                        Some("Download or unpack a Wine build."),
                        |ui| {
                            theme::text_field(ui, &mut self.runtime_name, "Name, e.g. staging", f32::INFINITY);
                            theme::text_field(
                                ui,
                                &mut self.runtime_source,
                                "URL or path of a Wine archive",
                                f32::INFINITY,
                            );
                            ui.add_space(4.0);
                            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                                let ready = !self.runtime_name.is_empty()
                                    && !self.runtime_source.is_empty();
                                if ui
                                    .add_enabled_ui(ready, |ui| {
                                        theme::primary(ui, icon::DOWNLOAD_SIMPLE, "Install Runtime")
                                    })
                                    .inner
                                    .clicked()
                                {
                                    let (n, s) =
                                        (self.runtime_name.clone(), self.runtime_source.clone());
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
                                    self.activity_open = true;
                                }
                            });
                        },
                    );
                    theme::section(
                        &mut cols[1],
                        tr("Graphics components"),
                        Some("DXVK, DXMT and a newer MoltenVK. DLL hashes are checked."),
                        |ui| {
                            for (c, tone, tip) in &snap.components {
                                ui.horizontal(|ui| {
                                    theme::chip(ui, &c.name, *tone).on_hover_text(tip);
                                    theme::path_label(ui, &c.root.display().to_string());
                                });
                            }
                            ui.horizontal(|ui| {
                                egui::ComboBox::from_id_salt("component")
                                    .width(90.0)
                                    .selected_text(&self.component_name)
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut self.component_name,
                                            "dxvk".into(),
                                            "dxvk",
                                        );
                                        ui.selectable_value(
                                            &mut self.component_name,
                                            "dxmt".into(),
                                            "dxmt",
                                        );
                                        ui.selectable_value(
                                            &mut self.component_name,
                                            "moltenvk".into(),
                                            "moltenvk",
                                        );
                                    });
                                theme::text_field(
                                    ui,
                                    &mut self.component_source,
                                    "URL, archive or folder",
                                    f32::INFINITY,
                                );
                            });
                            ui.add_space(4.0);
                            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                                if ui
                                    .add_enabled_ui(!self.component_source.is_empty(), |ui| {
                                        theme::secondary(ui, icon::DOWNLOAD_SIMPLE, "Install Component")
                                    })
                                    .inner
                                    .clicked()
                                {
                                    let (n, s) =
                                        (self.component_name.clone(), self.component_source.clone());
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
                                    self.activity_open = true;
                                }
                            });
                        },
                    );
                });
                ui.add_space(12.0);

                theme::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(theme::strong(tr("System check")).size(15.0));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::button(ui, Kind::Ghost, Some(icon::ARCHIVE), tr("Create Support Bundle…"))
                                .on_hover_text("A .zip with system information, these results and the selected bottle's logs. Nothing is uploaded.")
                                .clicked()
                            {
                                if let Some(dest) = rfd::FileDialog::new()
                                    .set_file_name("crossreverse-support.zip")
                                    .save_file()
                                {
                                    let bottle = self.selected.clone();
                                    self.spawn("Support bundle", move |c, _| {
                                        support::bundle(&c.settings, &c.store, &c.runtimes, bottle.as_deref(), &dest)
                                            .map_err(|e| e.to_string())?;
                                        Ok(format!("saved {}", dest.display()))
                                    });
                                }
                            }
                            if theme::button(ui, Kind::Ghost, Some(icon::ARROWS_CLOCKWISE), tr("Run Again"))
                                .clicked()
                            {
                                self.doctor = doctor::run(
                                    &self.ctx.settings,
                                    &self.ctx.store,
                                    &self.ctx.runtimes,
                                );
                            }
                        });
                    });
                    ui.add_space(4.0);
                    let mut apply: Option<doctor::Fix> = None;
                    for (i, c) in self.doctor.iter().enumerate() {
                        if i > 0 {
                            theme::divider(ui);
                        }
                        let (g, color) = match c.status {
                            Status::Ok => (icon::CHECK_CIRCLE, p.success),
                            Status::Warn => (icon::WARNING, p.warning),
                            Status::Fail => (icon::X_CIRCLE, p.danger),
                        };
                        ui.horizontal(|ui| {
                            ui.set_min_height(30.0);
                            ui.label(RichText::new(g).size(17.0).color(color));
                            ui.allocate_ui_with_layout(
                                Vec2::new(170.0, 20.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.label(theme::strong(&c.name));
                                },
                            );
                            if let Some(a) = c.action.as_ref().filter(|_| c.status != Status::Ok) {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if theme::button(ui, Kind::Secondary, Some(icon::WRENCH), tr("Fix"))
                                        .on_hover_text(a.describe())
                                        .clicked()
                                    {
                                        apply = Some(a.clone());
                                    }
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        ui.add(
                                            egui::Label::new(RichText::new(&c.detail).color(p.text_muted))
                                                .truncate(),
                                        )
                                        .on_hover_text(&c.detail);
                                    });
                                });
                            } else {
                                ui.add(
                                    egui::Label::new(RichText::new(&c.detail).color(p.text_muted))
                                        .truncate(),
                                )
                                .on_hover_text(&c.detail);
                            }
                        });
                        if let Some(f) = &c.fix {
                            ui.horizontal(|ui| {
                                ui.add_space(30.0);
                                ui.label(
                                    RichText::new(format!("Fix: {f}"))
                                        .monospace()
                                        .size(12.0)
                                        .color(p.text_muted),
                                );
                            });
                        }
                    }
                    if let Some(fix) = apply {
                        self.spawn(fix.describe(), move |mut c, _| {
                            doctor::apply(&fix, &mut c.settings, &c.store, &c.runtimes)
                                .map_err(|e| e.to_string())
                        });
                        self.activity_open = true;
                    }
                });
                ui.add_space(12.0);
            });
    }

    // ---------- settings ----------

    fn settings_view(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        theme::page_header(
            ui,
            tr("Settings"),
            tr("Preferences for CrossReverse."),
            |_| {},
        );
        egui::ScrollArea::vertical()
            .id_salt("settings")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                theme::section(ui, tr("Interface"), None, |ui| {
                    theme::form_row(ui, tr("Language"), Some("Recipe names follow it when translated"), |ui| {
                        let cur = self.ctx.settings.language().map(str::to_string);
                        let shown = match &cur {
                            Some(c) => i18n::LANGUAGES
                                .iter()
                                .find(|(l, _)| l == c)
                                .map(|(_, n)| n.to_string())
                                .unwrap_or(c.clone()),
                            None => tr("System default").to_string(),
                        };
                        egui::ComboBox::from_id_salt("language")
                            .width(280.0)
                            .selected_text(shown)
                            .show_ui(ui, |ui| {
                                if ui.selectable_label(cur.is_none(), tr("System default")).clicked() {
                                    self.ctx.settings.file.set("Interface", "Language", "system");
                                    let _ = self.ctx.settings.save();
                                    i18n::set_language(None);
                                }
                                for (code, native) in i18n::LANGUAGES {
                                    if ui
                                        .selectable_label(cur.as_deref() == Some(*code), *native)
                                        .clicked()
                                    {
                                        self.ctx.settings.file.set("Interface", "Language", code);
                                        let _ = self.ctx.settings.save();
                                        i18n::set_language(Some(code));
                                    }
                                }
                            });
                    });
                });
                ui.add_space(12.0);
                theme::section(ui, tr("Storage"), None, |ui| {
                    for (label, path) in [
                        ("Data folder", self.ctx.settings.user_dir.clone()),
                        ("Launchers folder", self.ctx.settings.launchers_dir()),
                    ] {
                        theme::form_row(ui, label, None, |ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if theme::icon_button(ui, icon::ARROW_SQUARE_OUT, "Show in Finder")
                                    .clicked()
                                {
                                    let _ = std::fs::create_dir_all(&path);
                                    let _ = Command::new("/usr/bin/open").arg(&path).spawn();
                                }
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    theme::path_label(ui, &path.display().to_string());
                                });
                            });
                        });
                        if label == "Data folder" {
                            theme::divider(ui);
                        }
                    }
                });
                ui.add_space(12.0);
                theme::section(ui, tr("New bottles"), None, |ui| {
                    theme::form_row(
                        ui,
                        "Default template",
                        Some("Used when you create a bottle"),
                        |ui| {
                            let cur = self.ctx.settings.default_template().to_string();
                            let cur_label = template::TEMPLATES
                                .iter()
                                .find(|t| t.id == cur)
                                .map(|t| t.description.to_string())
                                .unwrap_or(cur.clone());
                            egui::ComboBox::from_id_salt("default-template")
                                .width(280.0)
                                .selected_text(cur_label)
                                .show_ui(ui, |ui| {
                                    for t in template::TEMPLATES {
                                        if ui.selectable_label(cur == t.id, t.description).clicked()
                                        {
                                            self.ctx.settings.file.set(
                                                "Defaults",
                                                "Template",
                                                t.id,
                                            );
                                            let _ = self.ctx.settings.save();
                                        }
                                    }
                                });
                        },
                    );
                });
                ui.add_space(12.0);
                theme::section(ui, tr("Updates"), None, |ui| {
                    theme::form_row(ui, "Version", None, |ui| {
                        ui.label(format!("CrossReverse {}", update::CURRENT_VERSION));
                    });
                    theme::divider(ui);
                    theme::form_row(ui, "Update feed", Some("A JSON feed URL"), |ui| {
                        theme::text_field(ui, &mut self.feed_url, "https://…/latest.json", 320.0);
                        if theme::button(ui, Kind::Secondary, None, "Save").clicked() {
                            self.ctx
                                .settings
                                .file
                                .set("Updates", "FeedURL", self.feed_url.trim());
                            let _ = self.ctx.settings.save();
                            self.status = "Saved update feed".into();
                        }
                        if theme::button(ui, Kind::Ghost, Some(icon::ARROWS_CLOCKWISE), "Check Now")
                            .clicked()
                        {
                            self.ctx
                                .settings
                                .file
                                .set("Updates", "FeedURL", self.feed_url.trim());
                            self.check_for_update();
                        }
                    });
                    theme::divider(ui);
                    theme::form_row(ui, tr("Check for app updates at launch"), None, |ui| {
                        let mut auto = update::auto_check(&self.ctx.settings);
                        if toggle(ui, &mut auto).changed() {
                            self.ctx
                                .settings
                                .file
                                .set("Updates", "AutoCheck", if auto { "on" } else { "off" });
                            let _ = self.ctx.settings.save();
                        }
                    });
                });
                ui.add_space(12.0);
                theme::section(
                    ui,
                    tr("Recipes"),
                    Some("A feed of install recipes: a TOML bundle or a CrossTie catalogue."),
                    |ui| {
                        theme::form_row(ui, tr("Recipe feed"), Some("URL"), |ui| {
                            theme::text_field(
                                ui,
                                &mut self.recipe_feed_url,
                                "https://…/recipes.toml",
                                320.0,
                            );
                            if theme::button(ui, Kind::Secondary, None, tr("Save")).clicked() {
                                self.ctx.settings.file.set(
                                    feed::SECTION,
                                    "FeedURL",
                                    self.recipe_feed_url.trim(),
                                );
                                let _ = self.ctx.settings.save();
                                self.status = "Saved recipe feed".into();
                            }
                        });
                        theme::divider(ui);
                        let last = match feed::last_updated(&self.ctx.settings) {
                            Some(t) => format!("Last updated at unix time {t}"),
                            None => "Never updated".into(),
                        };
                        theme::form_row(ui, tr("Update automatically"), Some(&last), |ui| {
                            let mut auto = feed::auto_update(&self.ctx.settings);
                            if toggle(ui, &mut auto).changed() {
                                self.ctx.settings.file.set(
                                    feed::SECTION,
                                    "AutoUpdate",
                                    if auto { "on" } else { "off" },
                                );
                                let _ = self.ctx.settings.save();
                            }
                            ui.add_space(8.0);
                            if theme::button(ui, Kind::Ghost, Some(icon::ARROWS_CLOCKWISE), tr("Update Now"))
                                .clicked()
                            {
                                self.spawn("Update recipes", |mut c, log| {
                                    let r = feed::update(&mut c.settings, &mut |p| log.progress(p))
                                        .map_err(|e| e.to_string())?;
                                    c.settings.save().map_err(|e| e.to_string())?;
                                    Ok(format!("{} recipes", r.recipes))
                                });
                            }
                        });
                    },
                );
                ui.add_space(12.0);
                theme::section(ui, tr("Security"), None, |ui| {
                    theme::form_row(
                        ui,
                        tr("Antivirus command"),
                        Some("Scans each installer first; %f is the file"),
                        |ui| {
                            theme::text_field(
                                ui,
                                &mut self.av_command,
                                "/opt/homebrew/bin/clamscan --no-summary %f",
                                320.0,
                            );
                            if theme::button(ui, Kind::Secondary, None, tr("Save")).clicked() {
                                let sec = crossreverse_core::security::SECTION;
                                if self.av_command.trim().is_empty() {
                                    self.ctx.settings.file.remove(sec, "AntiVirusCommand");
                                    self.ctx.settings.file.remove(sec, "AntiVirusScan");
                                } else {
                                    self.ctx.settings.file.set(
                                        sec,
                                        "AntiVirusCommand",
                                        self.av_command.trim(),
                                    );
                                    self.ctx.settings.file.set(sec, "AntiVirusScan", "on");
                                }
                                let _ = self.ctx.settings.save();
                                self.status = "Saved antivirus command".into();
                            }
                        },
                    );
                    theme::divider(ui);
                    theme::form_row(
                        ui,
                        tr("crossreverse:// links"),
                        Some("One-click installs from web pages; each link asks first"),
                        |ui| {
                            if theme::button(ui, Kind::Secondary, Some(icon::LINK), tr("Install Link Handler"))
                                .clicked()
                            {
                                let app = self
                                    .ctx
                                    .settings
                                    .launchers_dir()
                                    .join(urlscheme::HANDLER_APP);
                                match urlscheme::install_handler(&cli_executable(), &app) {
                                    Ok(()) => self.status = format!("Installed {}", app.display()),
                                    Err(e) => self.status = e.to_string(),
                                }
                            }
                        },
                    );
                });
                ui.add_space(12.0);
                theme::section(
                    ui,
                    tr("Customization"),
                    Some("Folders inside the data folder that CrossReverse reads."),
                    |ui| {
                        for (dir, what) in [
                            ("recipes/", "Your own install recipes; they override built-ins with the same id"),
                            ("compat.d/", "Compatibility rules applied to matching programs"),
                            ("scripts.d/", "Hook scripts run on create, upgrade, install and delete"),
                        ] {
                            ui.horizontal(|ui| {
                                ui.allocate_ui_with_layout(
                                    Vec2::new(110.0, 22.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.label(RichText::new(dir).monospace().color(p.accent));
                                    },
                                );
                                theme::muted(ui, what);
                            });
                        }
                    },
                );
                ui.add_space(12.0);
            });
    }

    // ---------- dialogs ----------

    fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(mut form) = self.new_bottle.take() {
            let mut create = std::mem::take(&mut self.auto_create);
            let mut cancel = false;
            let runtimes: Vec<String> = self
                .ctx
                .runtimes
                .list()
                .into_iter()
                .flatten()
                .map(|r| r.name)
                .collect();
            let default_rt = self
                .ctx
                .settings
                .default_runtime()
                .unwrap_or("none")
                .to_string();
            let m = modal(ctx, "new-bottle", |ui| {
                dialog_title(
                    ui,
                    icon::PLUS,
                    "New Bottle",
                    "A fresh, self-contained Windows environment.",
                );
                theme::form_row(ui, "Name", None, |ui| {
                    theme::text_field(ui, &mut form.name, "My Windows Apps", 260.0).request_focus();
                });
                theme::form_row(ui, "Windows", None, |ui| {
                    let cur = template::TEMPLATES
                        .iter()
                        .find(|t| t.id == form.template)
                        .map(|t| t.description.to_string())
                        .unwrap_or(form.template.clone());
                    egui::ComboBox::from_id_salt("nb-template")
                        .width(260.0)
                        .selected_text(cur)
                        .show_ui(ui, |ui| {
                            for t in template::TEMPLATES {
                                ui.selectable_value(
                                    &mut form.template,
                                    t.id.to_string(),
                                    t.description,
                                );
                            }
                        });
                });
                theme::form_row(ui, "Runtime", None, |ui| {
                    egui::ComboBox::from_id_salt("nb-runtime")
                        .width(260.0)
                        .selected_text(if form.runtime.is_empty() {
                            format!("Default ({default_rt})")
                        } else {
                            form.runtime.clone()
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut form.runtime,
                                String::new(),
                                format!("Default ({default_rt})"),
                            );
                            for r in &runtimes {
                                ui.selectable_value(&mut form.runtime, r.clone(), r);
                            }
                        });
                });
                theme::form_row(ui, "Description", Some("Optional"), |ui| {
                    theme::text_field(ui, &mut form.description, "", 260.0);
                });
                theme::form_row(ui, "Include", Some("Wine Mono is built in"), |ui| {
                    ui.vertical(|ui| {
                        ui.checkbox(&mut form.visual_cpp, "Visual C++ 2015–2022");
                        ui.add_enabled(
                            form.visual_cpp,
                            egui::Checkbox::new(&mut form.dotnet48, ".NET Framework 4.8"),
                        )
                        .on_hover_text("Slow to install, and turns Wine Mono off");
                        ui.hyperlink_to(
                            "Ticking these accepts Microsoft's license terms",
                            if form.dotnet48 {
                                base::DOTNET_TERMS_URL
                            } else {
                                base::VC_TERMS_URL
                            },
                        );
                    });
                });
                dialog_footer(ui, |ui| {
                    let ok = !form.name.trim().is_empty();
                    create |= ui
                        .add_enabled_ui(ok, |ui| theme::primary(ui, icon::CHECK, "Create"))
                        .inner
                        .clicked()
                        || (ok && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    cancel = theme::button(ui, Kind::Secondary, None, "Cancel").clicked();
                });
            });
            if create {
                let (name, tpl, rt, desc) = (
                    form.name.trim().to_string(),
                    form.template.clone(),
                    form.runtime.clone(),
                    form.description.clone(),
                );
                let deps = base::Dependencies {
                    visual_cpp: form.visual_cpp,
                    dotnet48: form.visual_cpp && form.dotnet48,
                };
                self.selected = Some(name.clone());
                self.view = View::Bottles;
                self.spawn(format!("Create bottle {name}"), move |c, log| {
                    let t = template::find(&tpl).map_err(|e| e.to_string())?;
                    log.line(format!("Initialising {} prefix…", t.description));
                    let launcher = Launcher::new(&c.settings, &c.store, &c.runtimes);
                    if deps.visual_cpp {
                        base::accept_terms(&c.settings).map_err(|e| e.to_string())?;
                    }
                    let new = base::NewBottle {
                        name: &name,
                        template: t,
                        runtime: (!rt.is_empty()).then_some(rt.as_str()),
                        description: (!desc.is_empty()).then_some(desc.as_str()),
                    };
                    let catalog = Catalog::load(&c.settings.user_dir);
                    let created = base::create_bottle(&launcher, &catalog, &new, deps, &mut |p| {
                        log.progress(p)
                    })
                    .map_err(|e| e.to_string())?;
                    let b = created.bottle;
                    if c.store.default_name().ok().flatten().is_none() {
                        let _ = c.store.set_default(&b.name);
                    }
                    Ok(match created.warnings.first() {
                        Some(w) => format!("created, but {w}"),
                        None => format!("created at {}", b.path.display()),
                    })
                });
            } else if !(cancel || m.should_close()) {
                self.new_bottle = Some(form);
            }
        }

        if let Some(mut form) = self.add_program.take() {
            let mut add = false;
            let mut cancel = false;
            let m = modal(ctx, "add-program", |ui| {
                dialog_title(
                    ui,
                    icon::PLUS,
                    tr("Add Program"),
                    &format!(
                        "Show a program in “{}” and give it a launcher. Nothing is copied or moved.",
                        form.bottle
                    ),
                );
                theme::form_row(ui, "Program", None, |ui| {
                    theme::text_field(ui, &mut form.exe, "/path/to/game.exe", 230.0);
                    if theme::button(ui, Kind::Secondary, None, "Browse…").clicked() {
                        if let Some(f) = rfd::FileDialog::new()
                            .add_filter("Windows programs", &["exe", "bat"])
                            .pick_file()
                        {
                            form.name = desktop::suggest_program_name(&f);
                            form.exe = f.to_string_lossy().into_owned();
                        }
                    }
                });
                theme::form_row(ui, tr("Name"), None, |ui| {
                    theme::text_field(ui, &mut form.name, "", 320.0).request_focus();
                });
                theme::form_row(ui, tr("Arguments"), Some("Optional"), |ui| {
                    theme::text_field(ui, &mut form.args, "", 320.0);
                });
                dialog_footer(ui, |ui| {
                    let ok = Path::new(form.exe.trim()).is_file() && !form.name.trim().is_empty();
                    add = ui
                        .add_enabled_ui(ok, |ui| theme::primary(ui, icon::PLUS, "Add"))
                        .inner
                        .clicked()
                        || (ok && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    cancel = theme::button(ui, Kind::Secondary, None, "Cancel").clicked();
                });
            });
            if add {
                let added = self
                    .bottle(&form.bottle)
                    .cloned()
                    .ok_or_else(|| "the bottle is gone".to_string())
                    .and_then(|b| {
                        desktop::add_program(&b, Path::new(form.exe.trim()), &form.name, &form.args)
                            .map(|_| b)
                            .map_err(|e| e.to_string())
                    });
                match added {
                    Ok(b) => {
                        self.status = format!("Added '{}' to {}", form.name.trim(), b.name);
                        self.bottle_tab = BottleTab::Programs;
                        self.rescan_programs(&b);
                    }
                    Err(e) => {
                        self.status = format!("Could not add the program: {e}");
                        self.add_program = Some(form);
                    }
                }
            } else if !(cancel || m.should_close()) {
                self.add_program = Some(form);
            }
        }

        if let Some(mut form) = self.run_form.take() {
            let mut run = false;
            let mut cancel = false;
            let m = modal(ctx, "run-form", |ui| {
                dialog_title(
                    ui,
                    icon::PLAY,
                    tr("Run Program"),
                    &format!("Start a Windows program in “{}”.", form.bottle),
                );
                theme::form_row(ui, "Program", None, |ui| {
                    theme::text_field(ui, &mut form.program, "app.exe or C:\\path\\app.exe", 230.0)
                        .request_focus();
                    if theme::button(ui, Kind::Secondary, None, "Browse…").clicked() {
                        if let Some(f) = rfd::FileDialog::new()
                            .add_filter("Windows programs", &["exe", "msi", "bat", "lnk"])
                            .pick_file()
                        {
                            form.program = f.to_string_lossy().into_owned();
                        }
                    }
                });
                theme::form_row(ui, tr("Arguments"), Some("Optional"), |ui| {
                    theme::text_field(ui, &mut form.args, "", 320.0);
                });
                theme::form_row(ui, tr("Debug log"), Some("Records Wine's messages"), |ui| {
                    egui::ComboBox::from_id_salt("run-debug")
                        .width(220.0)
                        .selected_text(if form.debug.is_empty() {
                            "Off".to_string()
                        } else {
                            form.debug.clone()
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut form.debug, String::new(), "Off");
                            for (n, d, _) in logs::PRESETS {
                                ui.selectable_value(&mut form.debug, n.to_string(), *n)
                                    .on_hover_text(*d);
                            }
                        });
                });
                dialog_footer(ui, |ui| {
                    let ok = !form.program.trim().is_empty();
                    run = ui
                        .add_enabled_ui(ok, |ui| theme::primary(ui, icon::PLAY, "Run"))
                        .inner
                        .clicked()
                        || (ok && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    cancel = theme::button(ui, Kind::Secondary, None, "Cancel").clicked();
                });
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
                let preset = (!form.debug.is_empty()).then(|| form.debug.clone());
                self.launch_with(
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
                    preset,
                );
            } else if !(cancel || m.should_close()) {
                self.run_form = Some(form);
            }
        }

        if let Some(name) = self.confirm_delete.clone() {
            let mut close = false;
            let m = modal(ctx, "confirm-delete", |ui| {
                let p = Palette::of(ui);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                    ui.painter().rect_filled(
                        r,
                        CornerRadius::same(10),
                        p.danger.gamma_multiply(0.15),
                    );
                    ui.painter().text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        icon::TRASH,
                        FontId::proportional(20.0),
                        p.danger,
                    );
                    ui.vertical(|ui| {
                        ui.label(theme::strong(format!("Delete “{name}”?")).size(17.0));
                        ui.add_space(-4.0);
                        theme::muted(
                            ui,
                            "The bottle and everything installed in it move to the Trash.\nIts launchers are removed.",
                        );
                    });
                });
                dialog_footer(ui, |ui| {
                    if theme::button(ui, Kind::Danger, Some(icon::TRASH), "Move to Trash").clicked()
                    {
                        let n = name.clone();
                        self.spawn(format!("Delete {n}"), move |c, _| {
                            let b = c.store.open(Some(&n)).map_err(|e| e.to_string())?;
                            let _ = crossreverse_core::hooks::run(
                                &c.settings.user_dir,
                                &b.path,
                                &b.name,
                                "pre-delete",
                                &[],
                            );
                            desktop::remove_all_launchers(&b).map_err(|e| e.to_string())?;
                            let trash = PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                                .join(".Trash");
                            let dest = c.store.trash(&n, &trash).map_err(|e| e.to_string())?;
                            Ok(format!("moved to {}", dest.display()))
                        });
                        close = true;
                    }
                    if theme::button(ui, Kind::Secondary, None, "Cancel").clicked() {
                        close = true;
                    }
                });
            });
            if close || m.should_close() {
                self.confirm_delete = None;
            }
        }

        for slot in 0..2 {
            let (kind, glyph) = if slot == 0 {
                ("Rename", icon::PENCIL_SIMPLE)
            } else {
                ("Duplicate", icon::COPY)
            };
            let pair = if slot == 0 {
                self.rename.take()
            } else {
                self.copy.take()
            };
            let Some((from, mut to)) = pair else { continue };
            let mut go = false;
            let mut cancel = false;
            let m = modal(ctx, kind, |ui| {
                dialog_title(ui, glyph, &format!("{kind} Bottle"), &format!("“{from}”"));
                theme::form_row(ui, "New name", None, |ui| {
                    theme::text_field(ui, &mut to, "", 260.0).request_focus();
                });
                dialog_footer(ui, |ui| {
                    let ok = !to.trim().is_empty() && to.trim() != from;
                    go = ui
                        .add_enabled_ui(ok, |ui| theme::primary(ui, icon::CHECK, kind))
                        .inner
                        .clicked()
                        || (ok && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    cancel = theme::button(ui, Kind::Secondary, None, "Cancel").clicked();
                });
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
            } else if !(cancel || m.should_close()) {
                if slot == 0 {
                    self.rename = Some((from, to));
                } else {
                    self.copy = Some((from, to));
                }
            }
        }

        if let Some(mut view) = self.log_view.take() {
            let mut close = false;
            let m = modal(ctx, "log-view", |ui| {
                ui.set_width(820.0);
                dialog_title(
                    ui,
                    icon::FILE_PLUS,
                    tr("Debug log"),
                    &view.path.file_name().unwrap_or_default().to_string_lossy(),
                );
                ui.horizontal_wrapped(|ui| {
                    for (label, on) in [
                        ("Errors only", &mut view.filter.errors_only),
                        ("Hide fixme", &mut view.filter.no_fixme),
                        ("Collapse repeats", &mut view.filter.collapse),
                    ] {
                        toggle(ui, on);
                        ui.label(label);
                        ui.add_space(8.0);
                    }
                    theme::text_field(
                        ui,
                        &mut view.grep,
                        &format!("{}  Find", icon::MAGNIFYING_GLASS),
                        200.0,
                    );
                });
                view.filter.grep =
                    (!view.grep.trim().is_empty()).then(|| view.grep.trim().to_string());
                let shown = logs::filter(&view.text, &view.filter);
                let busiest = logs::channel_summary(&view.text)
                    .into_iter()
                    .take(4)
                    .map(|(c, n)| format!("{c} ({n})"))
                    .collect::<Vec<_>>()
                    .join(", ");
                ui.label(
                    RichText::new(format!(
                        "{} lines shown · busiest channels: {}",
                        shown.lines().count(),
                        if busiest.is_empty() {
                            "none".into()
                        } else {
                            busiest
                        }
                    ))
                    .size(11.5)
                    .color(Palette::of(ui).text_faint),
                );
                ui.add_space(6.0);
                theme::card_frame(ui)
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        egui::ScrollArea::both()
                            .max_height(420.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let mut text = shown.as_str();
                                ui.add(
                                    egui::TextEdit::multiline(&mut text)
                                        .font(egui::TextStyle::Monospace)
                                        .desired_width(f32::INFINITY),
                                );
                            });
                    });
                dialog_footer(ui, |ui| {
                    if theme::primary(ui, icon::CHECK, tr("Done")).clicked() {
                        close = true;
                    }
                    if theme::button(
                        ui,
                        Kind::Secondary,
                        Some(icon::ARROW_SQUARE_OUT),
                        tr("Show in Finder"),
                    )
                    .clicked()
                    {
                        let _ = Command::new("/usr/bin/open")
                            .arg("-R")
                            .arg(&view.path)
                            .spawn();
                    }
                });
            });
            if !(close || m.should_close()) {
                self.log_view = Some(view);
            }
        }

        if let Some(file) = self.dropped.clone() {
            let mut close = false;
            let m = modal(ctx, "dropped", |ui| {
                dialog_title(
                    ui,
                    icon::APP_WINDOW,
                    &file.file_name().unwrap_or_default().to_string_lossy(),
                    "What would you like to do with this Windows program?",
                );
                let names: Vec<String> = self.bottles.iter().map(|b| b.name.clone()).collect();
                if !names.is_empty() {
                    theme::overline(ui, "Run it in");
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for n in names {
                        let sub = self
                            .bottle(&n)
                            .map(|b| pretty_winver(b.windows_version().unwrap_or("")))
                            .unwrap_or_default();
                        if theme::list_row(ui, &n, &sub, false, false).clicked() {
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
                            close = true;
                        }
                    }
                    ui.spacing_mut().item_spacing.y = 8.0;
                }
                dialog_footer(ui, |ui| {
                    if theme::primary(ui, icon::DOWNLOAD_SIMPLE, "Install as New App…").clicked()
                    {
                        self.install.selected = None;
                        self.install.installer_file = Some(file.clone());
                        self.install.new_bottle = true;
                        self.install.new_name = file
                            .file_stem()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        self.view = View::Install;
                        close = true;
                    }
                    if theme::button(ui, Kind::Secondary, None, "Cancel").clicked() {
                        close = true;
                    }
                });
            });
            if close || m.should_close() {
                self.dropped = None;
            }
        }
    }
}

// ---------- small view helpers ----------

/// Shows a centred modal dialog with the app's window styling.
fn modal<R>(
    ctx: &egui::Context,
    id: &str,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::ModalResponse<R> {
    let style = ctx.global_style();
    let p = if ctx.theme() == egui::Theme::Dark {
        theme::DARK
    } else {
        theme::LIGHT
    };
    egui::Modal::new(egui::Id::unique(("modal", id)))
        .backdrop_color(Color32::from_black_alpha(110))
        .frame(
            Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(CornerRadius::same(16))
                .shadow(style.visuals.window_shadow)
                .inner_margin(Margin::same(24)),
        )
        .show(ctx, |ui| {
            ui.set_width(theme::LABEL_WIDTH + 300.0);
            add(ui)
        })
}

fn dialog_title(ui: &mut Ui, glyph: &str, heading: &str, subtitle: &str) {
    let p = Palette::of(ui);
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
        ui.painter()
            .rect_filled(r, CornerRadius::same(10), p.accent_soft);
        ui.painter().text(
            r.center(),
            Align2::CENTER_CENTER,
            glyph,
            FontId::proportional(20.0),
            p.accent,
        );
        ui.vertical(|ui| {
            ui.label(theme::strong(heading).size(17.0));
            ui.add_space(-4.0);
            theme::muted(ui, subtitle);
        });
    });
    ui.add_space(12.0);
}

fn dialog_footer(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), add);
    });
}

/// An icon-only menu button, the same size as the ghost icon buttons.
fn icon_menu(ui: &mut Ui, glyph: &str, tip: &str, add: impl FnOnce(&mut Ui)) {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = Vec2::new(0.0, 6.0);
        let button = egui::Button::new(RichText::new(glyph).size(16.0))
            .frame_when_inactive(false)
            .min_size(Vec2::new(theme::ICON_BUTTON, 30.0));
        egui::containers::menu::MenuButton::from_button(button)
            .ui(ui, |ui| {
                ui.set_min_width(210.0);
                add(ui)
            })
            .0
            .on_hover_text(tip);
    });
}

/// A macOS-style switch.
fn toggle(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let p = Palette::of(ui);
    let size = Vec2::new(38.0, 22.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let bg = if *on { p.accent } else { p.border_strong };
    ui.painter().rect_filled(rect, CornerRadius::same(11), bg);
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    ui.painter()
        .circle_filled(egui::pos2(x, rect.center().y), 9.0, Color32::WHITE);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn category_glyph(category: &str) -> &'static str {
    // CrossTie categories look like "Games/Action Games".
    let top = category.split('/').next().unwrap_or("");
    match top.to_ascii_lowercase().as_str() {
        "games" | "game" => icon::GAME_CONTROLLER,
        "utilities" | "utility" => icon::WRENCH,
        "productivity" | "office" => icon::PENCIL_SIMPLE,
        "development" | "developer tools" | "programming" => icon::CODE,
        "runtimes" | "non-applications" => icon::CPU,
        "internet" | "web" => icon::GLOBE,
        "" => icon::FILE_PLUS,
        _ => icon::PACKAGE,
    }
}

fn category_badge(ui: &mut Ui, category: &str, size: f32) {
    let p = Palette::of(ui);
    let (r, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    ui.painter()
        .rect_filled(r, CornerRadius::same((size * 0.25) as u8), p.accent_soft);
    ui.painter().text(
        r.center(),
        Align2::CENTER_CENTER,
        category_glyph(category),
        FontId::proportional(size * 0.46),
        p.accent,
    );
}

fn recipe_row(
    ui: &mut Ui,
    name: &str,
    category: &str,
    subtitle: &str,
    selected: bool,
) -> egui::Response {
    let p = Palette::of(ui);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 46.0), Sense::click());
    let fill = if selected {
        p.accent_soft
    } else if resp.hovered() {
        p.hover
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    let badge =
        egui::Rect::from_center_size(rect.left_center() + Vec2::new(22.0, 0.0), Vec2::splat(30.0));
    ui.painter().rect_filled(
        badge,
        CornerRadius::same(8),
        if selected { p.surface } else { p.field },
    );
    ui.painter().text(
        badge.center(),
        Align2::CENTER_CENTER,
        category_glyph(category),
        FontId::proportional(15.0),
        p.accent,
    );
    let x = badge.right() + 10.0;
    ui.painter().text(
        egui::pos2(x, rect.center().y - 8.0),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(13.5),
        if selected { p.accent } else { p.text },
    );
    ui.painter().text(
        egui::pos2(x, rect.center().y + 9.0),
        Align2::LEFT_CENTER,
        subtitle,
        FontId::proportional(11.5),
        p.text_faint,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A card listing `section` entries of a bottle with remove buttons and an
/// add row. Returns true when the bottle changed.
#[allow(clippy::too_many_arguments)]
fn key_value_card(
    ui: &mut Ui,
    heading: &str,
    subtitle: &str,
    b: &mut Bottle,
    section: &str,
    sep: &str,
    key: (&mut String, &str),
    val: (&mut String, &str),
) -> bool {
    let p = Palette::of(ui);
    let mut changed = false;
    theme::section(ui, heading, Some(subtitle), |ui| {
        let entries = b.config.entries(section);
        if entries.is_empty() {
            ui.label(RichText::new("None").color(p.text_faint));
        }
        for (k, v) in entries {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{k}{sep}{v}"))
                        .monospace()
                        .color(p.text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::icon_button(ui, icon::X, "Remove").clicked() {
                        b.config.remove(section, &k);
                        changed = true;
                    }
                });
            });
        }
        ui.add_space(4.0);
        theme::divider(ui);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 46.0) / 2.0;
            theme::text_field(ui, key.0, key.1, w);
            theme::text_field(ui, val.0, val.1, w - 8.0);
            if theme::button(ui, Kind::Secondary, Some(icon::PLUS), "")
                .on_hover_text("Add")
                .clicked()
                && !key.0.trim().is_empty()
            {
                b.config.set(section, key.0.trim(), val.0.trim());
                key.0.clear();
                val.0.clear();
                changed = true;
            }
        });
    });
    changed
}

fn pretty_winver(v: &str) -> String {
    match v {
        "win11" => "Windows 11",
        "win10" => "Windows 10",
        "win81" => "Windows 8.1",
        "win8" => "Windows 8",
        "win7" => "Windows 7",
        "vista" => "Windows Vista",
        "winxp" | "winxp64" => "Windows XP",
        "win2k" => "Windows 2000",
        "win98" => "Windows 98",
        "" => "Windows",
        other => other,
    }
    .to_string()
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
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

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let p = Palette::of(ui);
        if self.tasks.poll() {
            if self
                .tasks
                .latest()
                .is_some_and(|(s, _, _)| s == TaskState::Failed)
            {
                self.activity_open = true;
            }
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
            .exact_size(248.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(p.sidebar)
                    .stroke(Stroke::new(1.0, p.border))
                    .inner_margin(Margin {
                        left: 12,
                        right: 12,
                        top: 0,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| self.sidebar(ui));
        egui::Panel::bottom("statusbar")
            .exact_size(34.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(p.bg)
                    .stroke(Stroke::new(1.0, p.border))
                    .inner_margin(Margin::symmetric(16, 0)),
            )
            .show(ui, |ui| self.status_bar(ui));
        if self.activity_open {
            egui::Panel::bottom("activity")
                .resizable(true)
                .default_size(190.0)
                .size_range(110.0..=420.0)
                .show_separator_line(false)
                .frame(
                    Frame::new()
                        .fill(p.sidebar)
                        .stroke(Stroke::new(1.0, p.border))
                        .inner_margin(Margin::symmetric(20, 12)),
                )
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(theme::strong("Activity").size(14.0));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::icon_button(ui, icon::X, "Hide activity").clicked() {
                                self.activity_open = false;
                            }
                            if self.tasks.finished() > 0
                                && theme::button(ui, Kind::Ghost, None, "Clear Finished").clicked()
                            {
                                self.tasks.clear_finished();
                            }
                        });
                    });
                    ui.add_space(4.0);
                    self.tasks.show(ui);
                });
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.bg).inner_margin(Margin {
                left: 32,
                right: 32,
                top: 0,
                bottom: 12,
            }))
            .show(ui, |ui| {
                let (_, drag) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), TITLEBAR + 8.0),
                    Sense::drag(),
                );
                if drag.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if let Some(e) = &self.load_error {
                    theme::callout(ui, Tone::Danger, icon::WARNING, |ui| {
                        ui.label(format!("Could not load settings: {e}"));
                    });
                    ui.add_space(10.0);
                }
                self.update_banner(ui);
                match self.view {
                    View::Bottles => self.bottles_view(ui),
                    View::Install => self.install_view(ui),
                    View::Runtimes => self.runtimes_view(ui),
                    View::Settings => self.settings_view(ui),
                }
            });
        self.dialogs(&ctx);
        if self.upd.lock().unwrap().quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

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
