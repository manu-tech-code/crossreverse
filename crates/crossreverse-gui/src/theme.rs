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
///
/// The "Crossing" direction is a warm paper page with white cards, a teal
/// primary, a yellow call to action and a dark navy for floating chrome.
#[derive(Clone, Copy)]
pub struct Palette {
    /// Page background.
    pub bg: Color32,
    /// The right-hand sidebar.
    pub sidebar: Color32,
    /// Cards, dialogs, menus.
    pub surface: Color32,
    /// Inputs and quiet fills inside cards (program rows, Advanced bars).
    pub field: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    /// Hairlines.
    pub border: Color32,
    /// Outlines of buttons and inputs.
    pub border_strong: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub text_faint: Color32,
    /// Teal: primary buttons, selection.
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_pressed: Color32,
    /// Selection background (list rows, icon badges).
    pub accent_soft: Color32,
    pub on_accent: Color32,
    /// Teal for text links and quiet buttons.
    pub link: Color32,
    /// The yellow call to action and its text.
    pub yellow: Color32,
    pub on_yellow: Color32,
    /// Floating navigation and the Destination card.
    pub navy: Color32,
    /// Dashed outline of the drop box.
    pub dashed: Color32,
    /// "System ready" panel.
    pub ready_bg: Color32,
    pub ready_fg: Color32,
    /// Update notice, and the yellow "Found on this Mac" panel.
    pub note_bg: Color32,
    pub note_fg: Color32,
    pub found_bg: Color32,
    pub found_inner: Color32,
    pub found_sub: Color32,
    /// The "Default" badge.
    pub badge_bg: Color32,
    /// Switch track when off.
    pub track: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
}

pub const DARK: Palette = Palette {
    bg: Color32::from_rgb(15, 28, 33),
    sidebar: Color32::from_rgb(21, 36, 43),
    surface: Color32::from_rgb(24, 40, 47),
    field: Color32::from_rgb(33, 54, 62),
    hover: Color32::from_rgb(40, 64, 73),
    pressed: Color32::from_rgb(48, 76, 87),
    border: Color32::from_rgb(40, 62, 70),
    border_strong: Color32::from_rgb(62, 90, 100),
    text: Color32::from_rgb(232, 240, 242),
    text_muted: Color32::from_rgb(150, 175, 184),
    text_faint: Color32::from_rgb(112, 137, 147),
    accent: Color32::from_rgb(28, 132, 152),
    accent_hover: Color32::from_rgb(36, 150, 170),
    accent_pressed: Color32::from_rgb(22, 114, 132),
    accent_soft: Color32::from_rgb(30, 62, 72),
    on_accent: Color32::WHITE,
    link: Color32::from_rgb(112, 200, 214),
    yellow: Color32::from_rgb(255, 201, 77),
    on_yellow: Color32::from_rgb(36, 26, 0),
    navy: Color32::from_rgb(10, 46, 58),
    dashed: Color32::from_rgb(79, 143, 146),
    ready_bg: Color32::from_rgb(22, 64, 44),
    ready_fg: Color32::from_rgb(160, 224, 186),
    note_bg: Color32::from_rgb(78, 62, 20),
    note_fg: Color32::from_rgb(255, 236, 190),
    found_bg: Color32::from_rgb(88, 68, 22),
    found_inner: Color32::from_rgb(62, 49, 16),
    found_sub: Color32::from_rgb(222, 202, 146),
    badge_bg: Color32::from_rgb(104, 82, 26),
    track: Color32::from_rgb(70, 96, 106),
    success: Color32::from_rgb(90, 200, 140),
    warning: Color32::from_rgb(240, 180, 76),
    danger: Color32::from_rgb(242, 110, 100),
};

pub const LIGHT: Palette = Palette {
    bg: Color32::from_rgb(247, 245, 239),
    sidebar: Color32::WHITE,
    surface: Color32::WHITE,
    field: Color32::from_rgb(232, 241, 240),
    hover: Color32::from_rgb(220, 234, 232),
    pressed: Color32::from_rgb(207, 226, 224),
    border: Color32::from_rgb(219, 231, 230),
    border_strong: Color32::from_rgb(196, 214, 212),
    text: Color32::from_rgb(16, 38, 47),
    text_muted: Color32::from_rgb(74, 99, 112),
    text_faint: Color32::from_rgb(110, 132, 143),
    accent: Color32::from_rgb(15, 106, 122),
    accent_hover: Color32::from_rgb(11, 95, 109),
    accent_pressed: Color32::from_rgb(8, 80, 92),
    accent_soft: Color32::from_rgb(226, 237, 236),
    on_accent: Color32::WHITE,
    link: Color32::from_rgb(11, 95, 109),
    yellow: Color32::from_rgb(255, 201, 77),
    on_yellow: Color32::from_rgb(36, 26, 0),
    navy: Color32::from_rgb(13, 58, 74),
    dashed: Color32::from_rgb(79, 143, 146),
    ready_bg: Color32::from_rgb(225, 242, 232),
    ready_fg: Color32::from_rgb(20, 73, 44),
    note_bg: Color32::from_rgb(255, 240, 196),
    note_fg: Color32::from_rgb(43, 32, 0),
    found_bg: Color32::from_rgb(255, 231, 174),
    found_inner: Color32::from_rgb(255, 248, 230),
    found_sub: Color32::from_rgb(94, 74, 29),
    badge_bg: Color32::from_rgb(255, 233, 173),
    track: Color32::from_rgb(185, 201, 200),
    success: Color32::from_rgb(23, 105, 63),
    warning: Color32::from_rgb(138, 90, 0),
    danger: Color32::from_rgb(192, 57, 43),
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
    v.window_corner_radius = CornerRadius::same(24);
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
    v.menu_corner_radius = CornerRadius::same(14);
    v.extreme_bg_color = p.surface;
    v.text_edit_bg_color = Some(p.surface);
    v.faint_bg_color = p.field;
    v.hyperlink_color = p.link;
    v.warn_fg_color = p.warning;
    v.error_fg_color = p.danger;
    v.weak_text_color = Some(p.text_muted);
    v.selection.bg_fill = p.accent_soft;
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.text_cursor.stroke = Stroke::new(2.0, p.accent);
    v.collapsing_header_frame = false;
    v.indent_has_left_vline = false;

    // Inputs and drop-downs are rounded rectangles; buttons are pills and
    // draw themselves (`button`).
    let radius = CornerRadius::same(14);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.surface;
    w.noninteractive.weak_bg_fill = p.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = radius;

    w.inactive.bg_fill = p.surface;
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
    sp.button_padding = Vec2::new(14.0, 9.0);
    sp.interact_size = Vec2::new(40.0, 38.0);
    sp.window_margin = Margin::same(24);
    sp.menu_margin = Margin::same(8);
    sp.combo_height = 260.0;
    sp.indent = 16.0;
    sp.icon_spacing = 6.0;
    sp.scroll = egui::style::ScrollStyle::floating();

    s.text_styles = [
        (TextStyle::Heading, FontId::proportional(22.0)),
        (TextStyle::Body, FontId::proportional(14.0)),
        (TextStyle::Button, FontId::proportional(14.0)),
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();
    s
}

// ---------- text ----------

/// Bold text (the system font is variable; this sets its weight axis).
pub fn strong(text: impl Into<String>) -> RichText {
    RichText::new(text).variation("wght", 680.0)
}

/// Text at an explicit weight on the variable system font.
pub fn weighted(text: impl Into<String>, size: f32, wght: f32) -> RichText {
    RichText::new(text).size(size).variation("wght", wght)
}

/// The page title (28 px, extra bold).
pub fn title(text: impl Into<String>) -> RichText {
    weighted(text, 28.0, 800.0)
}

/// A section heading (22 px, bold).
pub fn heading(text: impl Into<String>) -> RichText {
    weighted(text, 22.0, 700.0)
}

/// Lays out one line of bold text without wrapping; paint it with `Painter::galley`.
pub fn galley(ui: &Ui, text: &str, size: f32, wght: f32) -> Arc<egui::Galley> {
    egui::WidgetText::from(weighted(text, size, wght).color(Color32::PLACEHOLDER)).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        TextStyle::Button,
    )
}

/// Small uppercase label above a group.
pub fn overline(ui: &mut Ui, text: &str) {
    let p = Palette::of(ui);
    ui.label(
        RichText::new(text.to_uppercase())
            .size(11.0)
            .variation("wght", 700.0)
            .extra_letter_spacing(0.6)
            .color(p.text_faint),
    );
}

pub fn muted(ui: &mut Ui, text: impl Into<String>) -> Response {
    let p = Palette::of(ui);
    ui.label(RichText::new(text).color(p.text_muted))
}

/// Muted 13 px text, for hints under a heading.
pub fn hint(ui: &mut Ui, text: impl Into<String>) -> Response {
    let p = Palette::of(ui);
    ui.label(RichText::new(text).size(13.0).color(p.text_muted))
}

// ---------- containers ----------

pub fn card_frame(ui: &Ui) -> Frame {
    let p = Palette::of(ui);
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(24))
        .inner_margin(Margin::same(18))
}

/// A card with a 2 px teal outline (the default bottle, the default runtime).
pub fn card_frame_selected(ui: &Ui) -> Frame {
    let p = Palette::of(ui);
    card_frame(ui)
        .stroke(Stroke::new(2.0, p.accent))
        .inner_margin(Margin::same(16))
}

/// A card filling the available width.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    card_frame(ui)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A card with a title row (and optional hint).
pub fn section<R>(
    ui: &mut Ui,
    heading: &str,
    subtitle: Option<&str>,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    card(ui, |ui| {
        ui.label(weighted(heading, 17.0, 700.0));
        if let Some(s) = subtitle {
            ui.add_space(-4.0);
            hint(ui, s);
        }
        ui.add_space(8.0);
        add(ui)
    })
}

/// The page title and actions at the top of every view. The subtitle sits
/// beside the title.
pub fn page_header(ui: &mut Ui, heading: &str, subtitle: &str, actions: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(title(heading));
        if !subtitle.is_empty() {
            hint(ui, subtitle).on_hover_text(subtitle);
        }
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
        let h = if help.is_some() { 42.0 } else { 38.0 };
        let (rect, _) = ui.allocate_exact_size(Vec2::new(LABEL_WIDTH, h), Sense::hover());
        let max_w = LABEL_WIDTH - 14.0;
        let title = single_line(ui, label, 14.0, p.text, max_w);
        match help {
            Some(help) => {
                let sub = single_line(ui, help, 12.0, p.text_faint, max_w);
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

/// A label above a full-width control, for the two-column cards.
pub fn field(ui: &mut Ui, label: &str, help: Option<&str>, control: impl FnOnce(&mut Ui)) {
    ui.label(weighted(label, 13.0, 650.0));
    ui.add_space(-4.0);
    control(ui);
    if let Some(h) = help {
        ui.add_space(-2.0);
        hint(ui, h);
    }
    ui.add_space(4.0);
}

/// A label (and optional help) on the left, a control at the right edge.
pub fn switch_row(ui: &mut Ui, label: &str, help: Option<&str>, control: impl FnOnce(&mut Ui)) {
    let p = Palette::of(ui);
    switch_row_on(ui, label, help, p.text, p.text_muted, control);
}

/// `switch_row` with explicit text colours (for the dark card).
pub fn switch_row_on(
    ui: &mut Ui,
    label: &str,
    help: Option<&str>,
    fg: Color32,
    sub_fg: Color32,
    control: impl FnOnce(&mut Ui),
) {
    let h = if help.is_some() { 42.0 } else { 32.0 };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
    let max_w = rect.width() - 60.0;
    let title = single_line_weighted(ui, label, 14.0, fg, max_w);
    let sub = help.map(|h| single_line(ui, h, 13.0, sub_fg, max_w));
    let total = title.size().y + sub.as_ref().map_or(0.0, |s| s.size().y);
    let top = rect.center().y - total / 2.0;
    let below = top + title.size().y;
    ui.painter().galley(egui::pos2(rect.left(), top), title, fg);
    if let Some(sub) = sub {
        ui.painter()
            .galley(egui::pos2(rect.left(), below), sub, sub_fg);
    }
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::right_to_left(Align::Center)),
        control,
    );
    ui.add_space(2.0);
}

/// The inside of a card (heading and hint) when something else draws the card.
pub fn section_body<R>(
    ui: &mut Ui,
    heading: &str,
    subtitle: Option<&str>,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    ui.label(weighted(heading, 17.0, 700.0));
    if let Some(s) = subtitle {
        ui.add_space(-4.0);
        hint(ui, s);
    }
    ui.add_space(8.0);
    add(ui)
}

// ---------- drawing helpers ----------

/// Fills `rect` with a linear gradient at a CSS-style `angle_deg` (0 is up,
/// 90 is right).
pub fn gradient_rect(
    painter: &egui::Painter,
    rect: egui::Rect,
    a: Color32,
    b: Color32,
    angle_deg: f32,
) {
    let t = angle_deg.to_radians();
    let dir = Vec2::new(t.sin(), -t.cos());
    let len = (rect.width() * t.sin()).abs() + (rect.height() * t.cos()).abs();
    let at = |p: egui::Pos2| -> Color32 {
        let k = ((p - rect.center()).dot(dir) / len + 0.5).clamp(0.0, 1.0);
        Color32::from_rgb(
            egui::lerp(a.r() as f32..=b.r() as f32, k) as u8,
            egui::lerp(a.g() as f32..=b.g() as f32, k) as u8,
            egui::lerp(a.b() as f32..=b.b() as f32, k) as u8,
        )
    };
    let mut mesh = egui::Mesh::default();
    for p in [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ] {
        mesh.colored_vertex(p, at(p));
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// A dashed rounded-rectangle outline.
pub fn dashed_round_rect_shape(
    rect: egui::Rect,
    radius: f32,
    stroke: Stroke,
    dash: f32,
    gap: f32,
) -> egui::Shape {
    use std::f32::consts::{FRAC_PI_2, PI};
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let mut pts: Vec<egui::Pos2> = Vec::new();
    // Corners, clockwise from the top-left, each an arc of 90 degrees.
    let corners = [
        (rect.left() + r, rect.top() + r, PI),
        (rect.right() - r, rect.top() + r, PI * 1.5),
        (rect.right() - r, rect.bottom() - r, 0.0),
        (rect.left() + r, rect.bottom() - r, FRAC_PI_2),
    ];
    for (cx, cy, start) in corners {
        for i in 0..=8 {
            let a = start + FRAC_PI_2 * i as f32 / 8.0;
            pts.push(egui::pos2(cx + r * a.cos(), cy + r * a.sin()));
        }
    }
    pts.push(pts[0]);
    egui::Shape::Vec(egui::Shape::dashed_line(&pts, stroke, dash, gap))
}

/// Draws a row of `widths.len()` columns side by side whose backgrounds all
/// reach the height of the tallest one. `content` draws column `i` inside
/// `pad` of its edge; `background` makes the shape behind it.
pub fn equal_columns(
    ui: &mut Ui,
    widths: &[f32],
    gap: f32,
    pad: f32,
    min_height: f32,
    background: impl Fn(usize, egui::Rect) -> egui::Shape,
    mut content: impl FnMut(usize, &mut Ui),
) {
    let top = ui.cursor().min;
    let mut x = top.x;
    let mut cells: Vec<(egui::layers::ShapeIdx, f32, f32)> = Vec::new();
    let mut height = min_height;
    for (i, w) in widths.iter().enumerate() {
        let slot = ui.painter().add(egui::Shape::Noop);
        let area = egui::Rect::from_min_size(
            egui::pos2(x + pad, top.y + pad),
            Vec2::new((w - pad * 2.0).max(10.0), 4000.0),
        );
        let used = ui
            .scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                ui.set_width(area.width());
                content(i, ui);
            })
            .response
            .rect;
        height = height.max(used.height() + pad * 2.0);
        cells.push((slot, x, *w));
        x += w + gap;
    }
    for (i, (slot, x, w)) in cells.into_iter().enumerate() {
        let rect = egui::Rect::from_min_size(egui::pos2(x, top.y), Vec2::new(w, height));
        ui.painter().set(slot, background(i, rect));
    }
    ui.advance_cursor_after_rect(egui::Rect::from_min_size(
        top,
        Vec2::new(x - gap - top.x, height),
    ));
}

/// A filled rounded rectangle with an optional outline, as one shape.
pub fn round_rect_shape(
    rect: egui::Rect,
    radius: u8,
    fill: Color32,
    stroke: Stroke,
) -> egui::Shape {
    egui::Shape::Rect(egui::epaint::RectShape::new(
        rect,
        CornerRadius::same(radius),
        fill,
        stroke,
        StrokeKind::Inside,
    ))
}

// ---------- buttons ----------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Teal fill.
    Primary,
    /// White with an outline.
    Secondary,
    /// No frame; teal text.
    Ghost,
    Danger,
    /// The yellow call to action.
    Yellow,
    /// Near-black fill, for "Use".
    Dark,
    /// Dark brown fill, for "Update Now" on its yellow panel.
    Ink,
}

/// Width of an icon-only button (menus use the same).
pub const ICON_BUTTON: f32 = 36.0;

/// A pill button with an optional leading icon, 40 px tall.
pub fn button(ui: &mut Ui, kind: Kind, glyph: Option<&str>, label: &str) -> Response {
    button_h(ui, kind, glyph, label, 40.0)
}

/// A pill button of a given height (44 for the main calls to action).
pub fn button_h(ui: &mut Ui, kind: Kind, glyph: Option<&str>, label: &str, h: f32) -> Response {
    button_sized(ui, kind, glyph, label, h, None)
}

/// A pill button as wide as the space it is in.
pub fn button_full(ui: &mut Ui, kind: Kind, glyph: Option<&str>, label: &str, h: f32) -> Response {
    let w = ui.available_width();
    button_sized(ui, kind, glyph, label, h, Some(w))
}

fn button_sized(
    ui: &mut Ui,
    kind: Kind,
    glyph: Option<&str>,
    label: &str,
    h: f32,
    full: Option<f32>,
) -> Response {
    let p = Palette::of(ui);
    let icon_only = glyph.is_some() && label.is_empty();
    let text = match (glyph, label.is_empty()) {
        (Some(g), true) => g.to_string(),
        (Some(g), false) => format!("{g}  {label}"),
        (None, _) => label.to_string(),
    };
    let size = if icon_only { 17.0 } else { 14.0 };
    let galley = galley(ui, &text, size, 700.0);
    let pad = if kind == Kind::Ghost { 10.0 } else { h / 2.0 };
    let width = if let Some(w) = full {
        w
    } else if icon_only {
        ICON_BUTTON.max(h * 0.9)
    } else {
        galley.size().x + pad * 2.0
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, h), Sense::click());
    if ui.is_rect_visible(rect) {
        let (hovered, pressed) = (resp.hovered(), resp.is_pointer_button_down_on());
        let dark = ui.visuals().dark_mode;
        let ink = if dark {
            p.navy
        } else {
            Color32::from_rgb(16, 38, 47)
        };
        let pick = |base: Color32, hover: Color32, press: Color32| {
            if pressed {
                press
            } else if hovered {
                hover
            } else {
                base
            }
        };
        let (fill, stroke, fg) = match kind {
            Kind::Primary => (
                pick(p.accent, p.accent_hover, p.accent_pressed),
                Stroke::NONE,
                p.on_accent,
            ),
            Kind::Secondary => (
                pick(p.surface, p.field, p.hover),
                Stroke::new(1.0, p.border_strong),
                p.text,
            ),
            Kind::Ghost => (
                pick(Color32::TRANSPARENT, p.field, p.hover),
                Stroke::NONE,
                if icon_only { p.text_muted } else { p.link },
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
            Kind::Yellow => (
                pick(
                    p.yellow,
                    Color32::from_rgb(255, 213, 110),
                    Color32::from_rgb(245, 188, 55),
                ),
                Stroke::NONE,
                p.on_yellow,
            ),
            Kind::Dark => (
                pick(ink, ink.gamma_multiply(0.85), ink.gamma_multiply(0.7)),
                Stroke::NONE,
                Color32::WHITE,
            ),
            Kind::Ink => (
                pick(
                    p.on_yellow,
                    p.on_yellow.gamma_multiply(0.85),
                    p.on_yellow.gamma_multiply(0.7),
                ),
                Stroke::NONE,
                Color32::WHITE,
            ),
        };
        let fg = if ui.is_enabled() {
            fg
        } else {
            fg.gamma_multiply(0.45)
        };
        let painter = ui.painter();
        painter.rect(
            rect,
            CornerRadius::same((h / 2.0) as u8),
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

/// A text-only button in a given colour (for "Scan Again" on the yellow panel).
pub fn link_button(ui: &mut Ui, label: &str, color: Color32) -> egui::Response {
    let g = galley(ui, label, 14.0, 700.0);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(g.size().x, 32.0), Sense::click());
    let color = if resp.hovered() {
        color.gamma_multiply(0.7)
    } else {
        color
    };
    ui.painter().galley(r.center() - g.size() / 2.0, g, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A "+ New bottle"-style button: teal text on a dashed teal outline.
pub fn dashed_button(ui: &mut Ui, label: &str) -> Response {
    let p = Palette::of(ui);
    let g = galley(ui, label, 14.0, 700.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 40.0, 40.0), Sense::click());
    let fill = if resp.hovered() {
        p.field
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(20), fill);
    ui.painter().add(dashed_round_rect_shape(
        rect.shrink(0.5),
        20.0,
        Stroke::new(1.0, p.dashed),
        5.0,
        4.0,
    ));
    ui.painter()
        .galley(rect.center() - g.size() / 2.0, g, p.link);
    resp.on_hover_cursor(CursorIcon::PointingHand)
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
            Tone::Accent => p.link,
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
    let galley = galley(ui, text, 12.0, 650.0);
    let size = Vec2::new(galley.size().x + 20.0, 24.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let bg = if matches!(tone, Tone::Neutral) {
        p.field
    } else {
        fg.gamma_multiply(if ui.visuals().dark_mode { 0.16 } else { 0.11 })
    };
    ui.painter().rect_filled(rect, CornerRadius::same(12), bg);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, fg);
    resp
}

/// The yellow "Default" badge.
pub fn default_badge(ui: &mut Ui, text: &str) -> Response {
    let p = Palette::of(ui);
    let g = galley(ui, text, 12.0, 700.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 20.0, 20.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(10), p.badge_bg);
    ui.painter()
        .galley(rect.center() - g.size() / 2.0, g, p.text);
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
        Color32::from_rgb(15, 106, 122),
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

/// Like `single_line`, in bold.
pub fn single_line_weighted(
    ui: &Ui,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
) -> Arc<egui::Galley> {
    egui::WidgetText::from(weighted(text, size, 700.0).color(color)).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        max_w.max(10.0),
        TextStyle::Button,
    )
}

/// Segmented control. Returns true when the selection changed. On a dark
/// card (`on_dark`) the selected option is yellow.
pub fn segmented_styled<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str)],
    on_dark: bool,
) -> bool {
    let p = Palette::of(ui);
    let mut changed = false;
    let (track, sel_fill, sel_fg, fg) = if on_dark {
        (
            Color32::from_white_alpha(36),
            p.yellow,
            p.on_yellow,
            Color32::WHITE,
        )
    } else {
        (p.field, p.accent, p.on_accent, p.text)
    };
    Frame::new()
        .fill(track)
        .corner_radius(CornerRadius::same(21))
        .inner_margin(Margin::same(4))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.horizontal(|ui| {
                for (v, label) in options {
                    let selected = *value == *v;
                    let galley = galley(ui, label, 13.0, 700.0);
                    let (rect, resp) = ui.allocate_exact_size(
                        Vec2::new(galley.size().x + 28.0, 34.0),
                        Sense::click(),
                    );
                    if selected {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(17), sel_fill);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(17),
                            Color32::from_black_alpha(14),
                        );
                    }
                    ui.painter().galley(
                        rect.center() - galley.size() / 2.0,
                        galley,
                        if selected { sel_fg } else { fg },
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

pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    segmented_styled(ui, value, options, false)
}

/// Tabs as separate pills; the selected one is solid ink. Returns true when
/// the selection changed.
pub fn pill_tabs<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let p = Palette::of(ui);
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
        for (v, label) in options {
            let selected = *value == *v;
            let g = galley(ui, label, 14.0, if selected { 700.0 } else { 500.0 });
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(g.size().x + 40.0, 40.0), Sense::click());
            if selected {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(20), p.text);
            } else if resp.hovered() {
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(20), p.hover);
            }
            ui.painter().galley(
                rect.center() - g.size() / 2.0,
                g,
                if selected { p.bg } else { p.text },
            );
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !selected {
                *value = *v;
                changed = true;
            }
        }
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
        CornerRadius::same(20),
        if hovered { p.field } else { p.surface },
        Stroke::NONE,
        StrokeKind::Inside,
    );
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + 14.0 + 26.0),
        Vec2::splat(52.0),
    );
    paint_icon(ui, icon_rect);
    let mut job = egui::text::LayoutJob::simple(
        label.to_string(),
        FontId::proportional(13.0),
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
        .fill(c.gamma_multiply(if ui.visuals().dark_mode { 0.14 } else { 0.09 }))
        .stroke(Stroke::new(1.0, c.gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::symmetric(14, 12))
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
            .margin(Margin::symmetric(12, 11))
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

/// A full-width quiet bar that opens and closes a body ("Advanced: …").
/// Returns whether it is open; the caller draws the body when it is.
pub fn advanced_bar(ui: &mut Ui, id: &str, label: &str) -> bool {
    let p = Palette::of(ui);
    let key = ui.scope_id().with(("advanced", id));
    let mut open = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    let g = single_line(ui, label, 14.0, p.text, ui.available_width() - 70.0);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 46.0), Sense::click());
    let fill = if resp.hovered() { p.hover } else { p.field };
    ui.painter().rect_filled(rect, CornerRadius::same(23), fill);
    ui.painter().galley(
        egui::pos2(rect.left() + 20.0, rect.center().y - g.size().y / 2.0),
        g,
        p.text,
    );
    ui.painter().text(
        egui::pos2(rect.right() - 24.0, rect.center().y),
        Align2::CENTER_CENTER,
        if open {
            icon::CARET_UP
        } else {
            icon::CARET_DOWN
        },
        FontId::proportional(14.0),
        p.text,
    );
    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(key, open));
    }
    open
}

/// A two-line row with an avatar (the dropped-installer dialog uses it).
pub fn list_row(ui: &mut Ui, name: &str, subtitle: &str) -> Response {
    let p = Palette::of(ui);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::click());
    let fill = if resp.hovered() { p.hover } else { p.field };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(16), fill);
    let av =
        egui::Rect::from_center_size(rect.left_center() + Vec2::new(26.0, 0.0), Vec2::splat(32.0));
    painter.rect_filled(av, CornerRadius::same(9), seeded_color(name));
    painter.text(
        av.center(),
        Align2::CENTER_CENTER,
        initial(name),
        FontId::proportional(14.0),
        Color32::WHITE,
    );
    let x = av.right() + 12.0;
    let max_w = rect.right() - x - 12.0;
    painter.galley(
        egui::pos2(x, rect.center().y - 17.0),
        single_line(ui, name, 14.0, p.text, max_w),
        p.text,
    );
    painter.text(
        egui::pos2(x, rect.center().y + 10.0),
        Align2::LEFT_CENTER,
        subtitle,
        FontId::proportional(12.0),
        p.text_muted,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}
