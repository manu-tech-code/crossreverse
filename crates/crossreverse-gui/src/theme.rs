//! Design system: colour palettes for light and dark mode, typography
//! (the macOS system font when available), and the small set of custom
//! widgets every view is built from (cards, buttons, chips, rows, tiles).

use std::sync::Arc;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily,
    FontId, Frame, Layout, Margin, Response, RichText, Sense, Shadow, Stroke, StrokeKind, Style,
    TextStyle, Theme, Ui, Vec2, Visuals,
};

pub use egui_phosphor::regular as icon;

/// Every colour the app paints with. One palette per appearance.
#[derive(Clone, Copy)]
pub struct Palette {
    /// Main content background.
    pub bg: Color32,
    pub sidebar: Color32,
    /// Cards, dialogs, menus.
    pub surface: Color32,
    /// Inputs and quiet fills inside cards.
    pub field: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub text_faint: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_pressed: Color32,
    /// Selection background (nav items, list rows).
    pub accent_soft: Color32,
    pub on_accent: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
}

pub const DARK: Palette = Palette {
    bg: Color32::from_rgb(23, 24, 27),
    sidebar: Color32::from_rgb(30, 31, 35),
    surface: Color32::from_rgb(33, 34, 38),
    field: Color32::from_rgb(27, 28, 32),
    hover: Color32::from_rgb(43, 45, 50),
    pressed: Color32::from_rgb(52, 54, 60),
    border: Color32::from_rgb(48, 50, 56),
    border_strong: Color32::from_rgb(66, 69, 76),
    text: Color32::from_rgb(236, 237, 240),
    text_muted: Color32::from_rgb(160, 164, 172),
    text_faint: Color32::from_rgb(110, 114, 122),
    accent: Color32::from_rgb(92, 124, 250),
    accent_hover: Color32::from_rgb(115, 143, 251),
    accent_pressed: Color32::from_rgb(76, 106, 228),
    accent_soft: Color32::from_rgb(37, 46, 80),
    on_accent: Color32::WHITE,
    success: Color32::from_rgb(64, 196, 128),
    warning: Color32::from_rgb(240, 180, 76),
    danger: Color32::from_rgb(242, 100, 93),
};

pub const LIGHT: Palette = Palette {
    bg: Color32::from_rgb(247, 247, 249),
    sidebar: Color32::from_rgb(238, 239, 243),
    surface: Color32::WHITE,
    field: Color32::from_rgb(244, 245, 248),
    hover: Color32::from_rgb(233, 235, 239),
    pressed: Color32::from_rgb(223, 226, 231),
    border: Color32::from_rgb(226, 228, 233),
    border_strong: Color32::from_rgb(205, 209, 216),
    text: Color32::from_rgb(22, 24, 28),
    text_muted: Color32::from_rgb(92, 97, 106),
    text_faint: Color32::from_rgb(142, 147, 156),
    accent: Color32::from_rgb(59, 99, 243),
    accent_hover: Color32::from_rgb(47, 85, 224),
    accent_pressed: Color32::from_rgb(38, 72, 200),
    accent_soft: Color32::from_rgb(227, 233, 254),
    on_accent: Color32::WHITE,
    success: Color32::from_rgb(31, 157, 91),
    warning: Color32::from_rgb(183, 128, 10),
    danger: Color32::from_rgb(216, 69, 61),
};

impl Palette {
    pub fn of(ui: &Ui) -> Palette {
        if ui.visuals().dark_mode {
            DARK
        } else {
            LIGHT
        }
    }
}

// ---------- installation ----------

/// Installs fonts and both light and dark styles; the app follows the
/// system appearance.
pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_style_of(Theme::Dark, style(&DARK, true));
    ctx.set_style_of(Theme::Light, style(&LIGHT, false));
    ctx.set_theme(egui::ThemePreference::System);
}

fn fonts() -> FontDefinitions {
    let mut f = FontDefinitions::default();
    for (name, path, family) in [
        (
            "sf-pro",
            "/System/Library/Fonts/SFNS.ttf",
            FontFamily::Proportional,
        ),
        (
            "sf-mono",
            "/System/Library/Fonts/SFNSMono.ttf",
            FontFamily::Monospace,
        ),
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            f.font_data
                .insert(name.into(), Arc::new(FontData::from_owned(bytes)));
            if let Some(list) = f.families.get_mut(&family) {
                list.insert(0, name.into());
            }
        }
    }
    egui_phosphor::add_to_fonts(&mut f, egui_phosphor::Variant::Regular);
    f
}

fn style(p: &Palette, dark: bool) -> Style {
    let mut s = Style::default();
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    v.panel_fill = p.bg;
    v.window_fill = p.surface;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(14);
    v.window_shadow = Shadow {
        offset: [0, 12],
        blur: 36,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 140 } else { 45 }),
    };
    v.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 90 } else { 30 }),
    };
    v.menu_corner_radius = CornerRadius::same(10);
    v.extreme_bg_color = p.field;
    v.text_edit_bg_color = Some(p.field);
    v.faint_bg_color = p.field;
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warning;
    v.error_fg_color = p.danger;
    v.weak_text_color = Some(p.text_muted);
    v.selection.bg_fill = p.accent_soft;
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.text_cursor.stroke = Stroke::new(2.0, p.accent);
    v.collapsing_header_frame = false;
    v.indent_has_left_vline = false;

    let radius = CornerRadius::same(7);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.surface;
    w.noninteractive.weak_bg_fill = p.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = radius;

    w.inactive.bg_fill = p.field;
    w.inactive.weak_bg_fill = p.surface;
    w.inactive.bg_stroke = Stroke::new(1.0, p.border_strong);
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = radius;

    w.hovered.bg_fill = p.hover;
    w.hovered.weak_bg_fill = p.hover;
    w.hovered.bg_stroke = Stroke::new(1.0, p.border_strong);
    w.hovered.fg_stroke = Stroke::new(1.0, p.text);
    w.hovered.corner_radius = radius;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = p.pressed;
    w.active.weak_bg_fill = p.pressed;
    w.active.bg_stroke = Stroke::new(1.0, p.border_strong);
    w.active.fg_stroke = Stroke::new(1.0, p.text);
    w.active.corner_radius = radius;
    w.active.expansion = 0.0;

    w.open = w.hovered;
    s.visuals = v;

    let sp = &mut s.spacing;
    sp.item_spacing = Vec2::new(8.0, 8.0);
    sp.button_padding = Vec2::new(12.0, 6.0);
    sp.interact_size = Vec2::new(40.0, 30.0);
    sp.window_margin = Margin::same(22);
    sp.menu_margin = Margin::same(6);
    sp.combo_height = 260.0;
    sp.indent = 16.0;
    sp.icon_spacing = 6.0;
    sp.scroll = egui::style::ScrollStyle::floating();

    s.text_styles = [
        (TextStyle::Heading, FontId::proportional(22.0)),
        (TextStyle::Body, FontId::proportional(13.5)),
        (TextStyle::Button, FontId::proportional(13.5)),
        (TextStyle::Small, FontId::proportional(11.5)),
        (TextStyle::Monospace, FontId::monospace(12.5)),
    ]
    .into();
    s
}

// ---------- text ----------

/// Semibold text (the system font is variable; this sets its weight axis).
pub fn strong(text: impl Into<String>) -> RichText {
    RichText::new(text).variation("wght", 620.0)
}

pub fn title(text: impl Into<String>) -> RichText {
    strong(text).size(24.0)
}

/// Small uppercase label above a group.
pub fn overline(ui: &mut Ui, text: &str) {
    let p = Palette::of(ui);
    ui.label(
        RichText::new(text.to_uppercase())
            .size(10.5)
            .variation("wght", 640.0)
            .extra_letter_spacing(0.6)
            .color(p.text_faint),
    );
}

pub fn muted(ui: &mut Ui, text: impl Into<String>) -> Response {
    let p = Palette::of(ui);
    ui.label(RichText::new(text).color(p.text_muted))
}

// ---------- containers ----------

pub fn card_frame(ui: &Ui) -> Frame {
    let p = Palette::of(ui);
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(18))
}

/// A bordered card filling the available width.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    card_frame(ui)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A card with a title row (and optional right-aligned controls).
pub fn section<R>(
    ui: &mut Ui,
    heading: &str,
    subtitle: Option<&str>,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    card(ui, |ui| {
        ui.label(strong(heading).size(15.0));
        if let Some(s) = subtitle {
            ui.add_space(-4.0);
            muted(ui, s);
        }
        ui.add_space(8.0);
        add(ui)
    })
}

/// The page title, subtitle and actions at the top of every view.
pub fn page_header(ui: &mut Ui, heading: &str, subtitle: &str, actions: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(title(heading));
            ui.add_space(-4.0);
            muted(ui, subtitle);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), actions);
    });
    ui.add_space(14.0);
}

/// Thin horizontal rule in the border colour.
pub fn divider(ui: &mut Ui) {
    let p = Palette::of(ui);
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
    ui.painter()
        .hline(r.x_range(), r.center().y, Stroke::new(1.0, p.border));
}

/// Width of the label column in settings rows and dialogs.
pub const LABEL_WIDTH: f32 = 220.0;

/// One label/control row inside a settings card: a fixed-width label column
/// (with optional help line) so controls line up down the card.
pub fn form_row(ui: &mut Ui, label: &str, help: Option<&str>, control: impl FnOnce(&mut Ui)) {
    let p = Palette::of(ui);
    ui.horizontal(|ui| {
        let h = if help.is_some() { 40.0 } else { 34.0 };
        let (rect, _) = ui.allocate_exact_size(Vec2::new(LABEL_WIDTH, h), Sense::hover());
        let max_w = LABEL_WIDTH - 14.0;
        let title = single_line(ui, label, 13.5, p.text, max_w);
        match help {
            Some(help) => {
                let sub = single_line(ui, help, 11.5, p.text_faint, max_w);
                let top = rect.center().y - (title.size().y + sub.size().y) / 2.0;
                let sub_y = top + title.size().y;
                ui.painter()
                    .galley(egui::pos2(rect.left(), top), title, p.text);
                ui.painter()
                    .galley(egui::pos2(rect.left(), sub_y), sub, p.text_faint);
            }
            None => {
                let y = rect.center().y - title.size().y / 2.0;
                ui.painter()
                    .galley(egui::pos2(rect.left(), y), title, p.text);
            }
        }
        control(ui);
    });
}

// ---------- buttons ----------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// Width of an icon-only button (menus use the same).
pub const ICON_BUTTON: f32 = 34.0;

/// A button with an optional leading icon. Primary is the accent-filled
/// call to action; Ghost has no frame until hovered.
pub fn button(ui: &mut Ui, kind: Kind, glyph: Option<&str>, label: &str) -> Response {
    let p = Palette::of(ui);
    let text = match (glyph, label.is_empty()) {
        (Some(g), true) => g.to_string(),
        (Some(g), false) => format!("{g}  {label}"),
        (None, _) => label.to_string(),
    };
    let size = if glyph.is_some() && label.is_empty() {
        16.0
    } else {
        13.5
    };
    let galley =
        ui.painter()
            .layout_no_wrap(text, FontId::proportional(size), Color32::PLACEHOLDER);
    let width = if label.is_empty() {
        ICON_BUTTON
    } else {
        galley.size().x + 26.0
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let (hovered, pressed) = (resp.hovered(), resp.is_pointer_button_down_on());
        let (fill, stroke, fg) = match kind {
            Kind::Primary => (
                if pressed {
                    p.accent_pressed
                } else if hovered {
                    p.accent_hover
                } else {
                    p.accent
                },
                Stroke::NONE,
                p.on_accent,
            ),
            Kind::Secondary => (
                if pressed {
                    p.pressed
                } else if hovered {
                    p.hover
                } else {
                    p.surface
                },
                Stroke::new(1.0, p.border_strong),
                p.text,
            ),
            Kind::Ghost => (
                if pressed {
                    p.pressed
                } else if hovered {
                    p.hover
                } else {
                    Color32::TRANSPARENT
                },
                Stroke::NONE,
                if hovered { p.text } else { p.text_muted },
            ),
            Kind::Danger => (
                if pressed || hovered {
                    p.danger
                } else {
                    p.surface
                },
                Stroke::new(1.0, p.danger),
                if pressed || hovered {
                    Color32::WHITE
                } else {
                    p.danger
                },
            ),
        };
        let painter = ui.painter();
        painter.rect(
            rect,
            CornerRadius::same(7),
            fill,
            stroke,
            StrokeKind::Inside,
        );
        painter.galley(rect.center() - galley.size() / 2.0, galley, fg);
    }
    if ui.is_enabled() {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

pub fn primary(ui: &mut Ui, glyph: &str, label: &str) -> Response {
    button(ui, Kind::Primary, Some(glyph), label)
}

pub fn secondary(ui: &mut Ui, glyph: &str, label: &str) -> Response {
    button(ui, Kind::Secondary, Some(glyph), label)
}

pub fn icon_button(ui: &mut Ui, glyph: &str, tip: &str) -> Response {
    button(ui, Kind::Ghost, Some(glyph), "").on_hover_text(tip)
}

// ---------- chips and status ----------

#[derive(Clone, Copy)]
#[allow(dead_code)]
pub enum Tone {
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
}

impl Tone {
    pub fn color(self, p: &Palette) -> Color32 {
        match self {
            Tone::Neutral => p.text_muted,
            Tone::Accent => p.accent,
            Tone::Success => p.success,
            Tone::Warning => p.warning,
            Tone::Danger => p.danger,
        }
    }
}

/// A small rounded tag.
pub fn chip(ui: &mut Ui, text: &str, tone: Tone) -> Response {
    let p = Palette::of(ui);
    let fg = tone.color(&p);
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        FontId::proportional(11.5),
        Color32::PLACEHOLDER,
    );
    let size = Vec2::new(galley.size().x + 16.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let bg = if matches!(tone, Tone::Neutral) {
        p.field
    } else {
        fg.gamma_multiply(if ui.visuals().dark_mode { 0.16 } else { 0.11 })
    };
    let stroke = if matches!(tone, Tone::Neutral) {
        Stroke::new(1.0, p.border)
    } else {
        Stroke::NONE
    };
    ui.painter()
        .rect(rect, CornerRadius::same(11), bg, stroke, StrokeKind::Inside);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, fg);
    resp
}

pub fn status_dot(ui: &mut Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 4.0, color);
}

/// A rounded square with a glyph or initial, tinted by `seed`.
pub fn avatar(ui: &mut Ui, text: &str, size: f32, seed: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let color = seeded_color(seed);
    ui.painter()
        .rect_filled(rect, CornerRadius::same((size * 0.26) as u8), color);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(size * 0.46),
        Color32::WHITE,
    );
    resp
}

pub fn initial(name: &str) -> String {
    name.chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".into())
}

fn seeded_color(seed: &str) -> Color32 {
    const COLORS: [Color32; 8] = [
        Color32::from_rgb(92, 124, 250),
        Color32::from_rgb(132, 94, 247),
        Color32::from_rgb(214, 82, 154),
        Color32::from_rgb(232, 110, 72),
        Color32::from_rgb(216, 158, 30),
        Color32::from_rgb(46, 170, 120),
        Color32::from_rgb(28, 160, 190),
        Color32::from_rgb(98, 110, 130),
    ];
    let h = seed
        .bytes()
        .fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    COLORS[h as usize % COLORS.len()]
}

// ---------- navigation ----------

/// A full-width sidebar row: icon + label, highlighted when selected.
pub fn nav_item(ui: &mut Ui, glyph: &str, label: &str, selected: bool) -> Response {
    let p = Palette::of(ui);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
    let fill = if selected {
        p.accent_soft
    } else if resp.hovered() {
        p.hover
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(7), fill);
    let fg = if selected { p.accent } else { p.text };
    ui.painter().text(
        rect.left_center() + Vec2::new(12.0, 0.0),
        Align2::LEFT_CENTER,
        glyph,
        FontId::proportional(16.0),
        if selected { p.accent } else { p.text_muted },
    );
    ui.painter().text(
        rect.left_center() + Vec2::new(38.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.5),
        fg,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A two-line sidebar row with an avatar (used for bottles).
pub fn list_row(
    ui: &mut Ui,
    name: &str,
    subtitle: &str,
    selected: bool,
    starred: bool,
) -> Response {
    let p = Palette::of(ui);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
    let fill = if selected {
        p.accent_soft
    } else if resp.hovered() {
        p.hover
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(8), fill);
    let av =
        egui::Rect::from_center_size(rect.left_center() + Vec2::new(22.0, 0.0), Vec2::splat(28.0));
    painter.rect_filled(av, CornerRadius::same(7), seeded_color(name));
    painter.text(
        av.center(),
        Align2::CENTER_CENTER,
        initial(name),
        FontId::proportional(13.0),
        Color32::WHITE,
    );
    let x = av.right() + 10.0;
    let max_w = rect.right() - x - 26.0;
    let name_color = if selected { p.accent } else { p.text };
    painter.galley(
        egui::pos2(x, rect.center().y - 15.0),
        single_line(ui, name, 13.5, name_color, max_w),
        name_color,
    );
    painter.text(
        egui::pos2(x, rect.center().y + 9.0),
        Align2::LEFT_CENTER,
        subtitle,
        FontId::proportional(11.5),
        p.text_faint,
    );
    if starred {
        painter.text(
            rect.right_center() - Vec2::new(14.0, 0.0),
            Align2::CENTER_CENTER,
            icon::STAR,
            FontId::proportional(12.0),
            p.warning,
        );
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Lays out one line of text, truncated with an ellipsis at `max_w`.
pub fn single_line(
    ui: &Ui,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_string(),
        FontId::proportional(size),
        color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w.max(10.0));
    ui.ctx().fonts_mut(|f| f.layout_job(job))
}

/// Segmented control (tabs). Returns true when the selection changed.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let p = Palette::of(ui);
    let mut changed = false;
    Frame::new()
        .fill(p.field)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                for (v, label) in options {
                    let selected = *value == *v;
                    let galley = ui.painter().layout_no_wrap(
                        label.to_string(),
                        FontId::proportional(13.0),
                        Color32::PLACEHOLDER,
                    );
                    let (rect, resp) = ui.allocate_exact_size(
                        Vec2::new(galley.size().x + 28.0, 26.0),
                        Sense::click(),
                    );
                    if selected {
                        ui.painter().rect(
                            rect,
                            CornerRadius::same(7),
                            p.surface,
                            Stroke::new(1.0, p.border_strong),
                            StrokeKind::Inside,
                        );
                    } else if resp.hovered() {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(7), p.hover);
                    }
                    ui.painter().galley(
                        rect.center() - galley.size() / 2.0,
                        galley,
                        if selected { p.text } else { p.text_muted },
                    );
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !selected {
                        *value = *v;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// A clickable square tile: big glyph or image above a label.
pub fn tile(
    ui: &mut Ui,
    size: Vec2,
    label: &str,
    paint_icon: impl FnOnce(&mut Ui, egui::Rect),
) -> Response {
    let p = Palette::of(ui);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    ui.painter().rect(
        rect,
        CornerRadius::same(12),
        if hovered { p.hover } else { p.surface },
        Stroke::new(1.0, if hovered { p.border_strong } else { p.border }),
        StrokeKind::Inside,
    );
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + 14.0 + 26.0),
        Vec2::splat(52.0),
    );
    paint_icon(ui, icon_rect);
    let mut job = egui::text::LayoutJob::simple(
        label.to_string(),
        FontId::proportional(12.0),
        p.text,
        size.x - 16.0,
    );
    job.halign = Align::Center;
    job.wrap.max_rows = 2;
    job.wrap.break_anywhere = false;
    let g = ui.ctx().fonts_mut(|f| f.layout_job(job));
    ui.painter().galley(
        egui::pos2(rect.center().x, icon_rect.bottom() + 10.0),
        g,
        p.text,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A callout box for warnings and notes.
pub fn callout(ui: &mut Ui, tone: Tone, glyph: &str, add: impl FnOnce(&mut Ui)) {
    let p = Palette::of(ui);
    let c = tone.color(&p);
    Frame::new()
        .fill(c.gamma_multiply(if ui.visuals().dark_mode { 0.12 } else { 0.08 }))
        .stroke(Stroke::new(1.0, c.gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(glyph).size(16.0).color(c));
                ui.vertical(add);
            });
        });
}

/// Single-line text field with a consistent height.
pub fn text_field(ui: &mut Ui, value: &mut String, hint: &str, width: f32) -> Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .margin(Margin::symmetric(10, 7))
            .desired_width(width),
    )
}

/// A path shown in monospace, truncated from the left-hand side.
pub fn path_label(ui: &mut Ui, path: &str) -> Response {
    let p = Palette::of(ui);
    ui.add(
        egui::Label::new(
            RichText::new(path)
                .monospace()
                .size(12.0)
                .color(p.text_muted),
        )
        .truncate(),
    )
    .on_hover_text(path)
}
