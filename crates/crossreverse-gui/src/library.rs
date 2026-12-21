//! The Library page of the "Container Yard" design: every bottle is a
//! shipping container in its own paint, with its programs listed on the
//! open door end. The installers found on this Mac and the drop box live in
//! the gate office on the right (`chrome::aside`).

use super::*;
use crate::yard;

/// A bottle as the Library shows it.
pub(crate) struct Card {
    pub name: String,
    pub default: bool,
    pub shared: bool,
    /// "10 · 64-bit"
    pub windows: String,
    pub runtime: String,
    pub graphics: String,
    pub programs: Vec<MenuEntry>,
}

impl App {
    pub(crate) fn cards(&mut self) -> Vec<Card> {
        let mut bottles = self.bottles.clone();
        // The default bottle leads the yard.
        bottles.sort_by_key(|b| {
            (
                self.default_bottle.as_deref() != Some(b.name.as_str()),
                b.name.to_lowercase(),
            )
        });
        bottles
            .iter()
            .map(|b| {
                let rt = b
                    .runtime_name()
                    .or(self.ctx.settings.default_runtime())
                    .unwrap_or("none");
                let graphics = match b.graphics_backend().ok().flatten() {
                    Some(g) => g.to_string(),
                    None if b.flag(FLAG_AUTO_GRAPHICS).unwrap_or(false) => {
                        "Best backend for each program".into()
                    }
                    None => "Automatic".into(),
                };
                let bits = if b.arch() == crossreverse_core::WineArch::Win64 {
                    "64-bit"
                } else {
                    "32-bit"
                };
                let ver = pretty_winver(b.windows_version().unwrap_or(""));
                Card {
                    name: b.name.clone(),
                    default: self.default_bottle.as_deref() == Some(b.name.as_str()),
                    shared: b.is_managed(),
                    windows: format!("{} · {}", ver.trim_start_matches("Windows "), bits),
                    runtime: rt.to_string(),
                    graphics,
                    programs: self
                        .menus_for(b)
                        .into_iter()
                        .filter(|e| !e.hidden)
                        .collect(),
                }
            })
            .collect()
    }

    pub(crate) fn library_view(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        theme::joints(ui, rect);
        egui::ScrollArea::vertical()
            .id_salt("library")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let p = Palette::of(ui);
                let cards = self.cards();
                let programs: usize = cards.iter().map(|c| c.programs.len()).sum();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    ui.label(theme::title(tr("Library")));
                    if !cards.is_empty() {
                        ui.label(
                            RichText::new(format!(
                                "{} bottle{} · {} program{}",
                                cards.len(),
                                plural(cards.len()),
                                programs,
                                plural(programs)
                            ))
                            .color(p.text_muted),
                        );
                    }
                });
                ui.add_space(12.0);
                if cards.is_empty() {
                    self.first_run(ui);
                } else {
                    for (i, card) in cards.iter().enumerate() {
                        if i > 0 {
                            ui.add_space(16.0);
                        }
                        self.container(ui, card, false);
                    }
                    ui.add_space(16.0);
                    self.new_bottle_slot(ui);
                }
                ui.add_space(24.0);
            });
    }

    /// The Library with no bottles yet.
    fn first_run(&mut self, ui: &mut Ui) {
        theme::card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(14.0);
                ui.label(theme::heading("Run Windows apps on your Mac"));
                theme::muted(
                    ui,
                    "A bottle is a self-contained Windows environment. Create one, or install an app and a bottle is made for it.",
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 370.0).max(0.0) / 2.0);
                    if theme::button_h(ui, Kind::Primary, Some(icon::PLUS), "Create a Bottle", 44.0)
                        .clicked()
                    {
                        self.new_bottle = Some(self.new_bottle_form());
                    }
                    if theme::button_h(
                        ui,
                        Kind::Secondary,
                        Some(icon::DOWNLOAD_SIMPLE),
                        "Install Software",
                        44.0,
                    )
                    .clicked()
                    {
                        self.view = View::Install;
                    }
                });
                ui.add_space(14.0);
            });
        });
    }

    /// The dashed "+ New bottle" bay under the last container.
    fn new_bottle_slot(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        let (rect, resp) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), Sense::click());
        let fill = if resp.hovered() {
            Color32::from_white_alpha(70)
        } else {
            Color32::from_white_alpha(if ui.visuals().dark_mode { 10 } else { 90 })
        };
        ui.painter().rect_filled(rect, CornerRadius::same(4), fill);
        ui.painter().add(theme::dashed_round_rect_shape(
            rect.shrink(1.0),
            4.0,
            Stroke::new(2.0, p.dashed),
            8.0,
            6.0,
        ));
        let chip = egui::Rect::from_center_size(
            rect.left_center() + Vec2::new(36.0, 0.0),
            Vec2::splat(32.0),
        );
        ui.painter()
            .rect_filled(chip, CornerRadius::same(4), p.yellow);
        ui.painter().text(
            chip.center(),
            Align2::CENTER_CENTER,
            icon::PLUS,
            FontId::proportional(20.0),
            p.on_yellow,
        );
        let name = theme::galley(ui, tr("New bottle"), 16.0, 700.0);
        let x = chip.right() + 14.0;
        ui.painter().galley(
            egui::pos2(x, rect.center().y - name.size().y / 2.0),
            name.clone(),
            p.text,
        );
        let hint = theme::galley(
            ui,
            "A fresh, self-contained Windows environment.",
            14.0,
            400.0,
        );
        ui.painter().galley(
            egui::pos2(
                x + name.size().x + 14.0,
                rect.center().y - hint.size().y / 2.0,
            ),
            hint,
            p.text_muted,
        );
        if resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            self.new_bottle = Some(self.new_bottle_form());
        }
    }

    /// One bottle, drawn as a container.
    pub(crate) fn container(&mut self, ui: &mut Ui, card: &Card, compact: bool) {
        let paint = yard::bottle_paint(&card.name);
        let shown = card.programs.len().min(3);
        let h = if compact {
            176.0
        } else if card.programs.len() >= 3 {
            192.0
        } else {
            164.0
        };
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
        if !ui.is_rect_visible(r) {
            return;
        }
        let door_w = (r.width() * 0.45).clamp(270.0, 340.0);
        let open = !card.programs.is_empty();
        let inner = yard::paint_body(ui.painter(), r, paint, door_w, open);

        // Name, stencilled; it shrinks before it collides with the door.
        let left = r.left() + 38.0;
        let zone_right = r.right() - door_w - 16.0;
        let top = r.top() + if h > 170.0 { 22.0 } else { 20.0 };
        let name_w = (zone_right - left).max(80.0);
        let mut size = 44.0;
        let mut g = theme::stencil_galley(ui, &card.name, size);
        while g.size().x > name_w && size > 22.0 {
            size -= 4.0;
            g = theme::stencil_galley(ui, &card.name, size);
        }
        ui.painter()
            .galley(egui::pos2(left, top), g.clone(), paint.text);
        let rows = [
            ("Windows", card.windows.as_str()),
            ("Runtime", card.runtime.as_str()),
            ("Graphics", card.graphics.as_str()),
        ];
        let plate = yard::plate_size(ui, &rows);
        let wide = zone_right - left - 230.0 >= plate.x;
        let wall_right = if wide {
            zone_right - plate.x - 12.0
        } else {
            zone_right
        };
        let mut y = top + g.size().y + 6.0;
        if card.default {
            let dw = theme::galley(ui, tr("Default"), 14.0, 700.0).size().x + 32.0;
            if left + g.size().x + 14.0 + dw <= wall_right {
                // Beside the name, on its baseline.
                yard::paint_default_plate(
                    ui,
                    egui::pos2(left + g.size().x + 14.0, top + g.size().y - 40.0),
                    tr("Default"),
                );
            } else {
                yard::paint_default_plate(ui, egui::pos2(left, y), tr("Default"));
                y += 34.0;
            }
        }
        if card.shared {
            let g = theme::galley(ui, tr("Shared"), 12.0, 700.0);
            ui.painter()
                .galley(egui::pos2(left + 6.0, y), g, paint.text);
        }

        // The data plate, when the wall is wide enough; else one line.
        if wide {
            yard::paint_plate(
                ui,
                egui::pos2(zone_right - plate.x, r.center().y - plate.y / 2.0 - 6.0),
                &rows,
            );
        }

        // "Open bottle ›", with what does not fit beside it.
        let label = if compact {
            String::new()
        } else {
            format!("{} ›", tr("Open bottle"))
        };
        let g = theme::galley(ui, &label, 14.0, 700.0);
        let btn = egui::Rect::from_min_size(
            egui::pos2(left, r.bottom() - 12.0 - 20.0 - 36.0),
            Vec2::new(if compact { 0.0 } else { g.size().x + 32.0 }, 36.0),
        );
        if !compact {
            let resp = ui
                .interact(
                    btn,
                    ui.scope_id().with((&card.name, "bottle")),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let edge = if paint.text == Color32::WHITE {
                Color32::WHITE
            } else {
                Color32::from_rgb(28, 31, 34)
            };
            if resp.hovered() {
                ui.painter().rect_filled(
                    btn,
                    CornerRadius::same(4),
                    Color32::from_white_alpha(if paint.text == Color32::WHITE { 28 } else { 40 }),
                );
            }
            ui.painter().rect_stroke(
                btn,
                CornerRadius::same(4),
                Stroke::new(1.5, edge),
                egui::StrokeKind::Inside,
            );
            ui.painter().galley(btn.center() - g.size() / 2.0, g, edge);
            if resp.clicked() {
                self.selected = Some(card.name.clone());
                self.bottle_open = true;
                self.bottle_tab = BottleTab::Programs;
            }
        }
        let mut note = String::new();
        if !wide {
            note = format!("{} · {}", card.windows, card.runtime);
        }
        if card.programs.len() > 3 {
            if !note.is_empty() {
                note.push_str(" · ");
            }
            note.push_str(&format!("+ {} more", card.programs.len() - 3));
        }
        if !note.is_empty() {
            let g = single_note(
                ui,
                &note,
                (zone_right - btn.right() - 12.0).max(40.0),
                paint.text,
            );
            ui.painter().galley(
                egui::pos2(btn.right() + 12.0, btn.center().y - g.size().y / 2.0),
                g,
                paint.text,
            );
        }

        // The door end.
        if open {
            self.manifest(ui, card, paint, inner, shown, compact);
        } else {
            let plate = egui::Rect::from_center_size(inner.center(), Vec2::new(226.0, 96.0));
            ui.painter()
                .rect_filled(plate, CornerRadius::same(3), Color32::WHITE);
            let ink = Color32::from_rgb(28, 31, 34);
            let g = theme::galley(ui, tr("No programs yet"), 14.0, 700.0);
            ui.painter().text(
                egui::pos2(plate.left() + 26.0, plate.top() + 26.0),
                Align2::CENTER_CENTER,
                icon::LOCK_SIMPLE,
                FontId::proportional(22.0),
                ink,
            );
            ui.painter().galley(
                egui::pos2(plate.left() + 44.0, plate.top() + 26.0 - g.size().y / 2.0),
                g,
                ink,
            );
            let add = egui::Rect::from_min_size(
                egui::pos2(plate.left() + 14.0, plate.bottom() - 14.0 - 36.0),
                Vec2::new(plate.width() - 28.0, 36.0),
            );
            let resp = ui
                .interact(add, ui.scope_id().with((&card.name, "add")), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            ui.painter().rect_filled(
                add,
                CornerRadius::same(4),
                if resp.hovered() {
                    Color32::from_rgb(52, 57, 61)
                } else {
                    ink
                },
            );
            let g = theme::galley(
                ui,
                &format!("{}  {}", icon::PLUS, tr("Add Program…")),
                14.0,
                700.0,
            );
            ui.painter()
                .galley(add.center() - g.size() / 2.0, g, Color32::WHITE);
            if resp.clicked() {
                self.pick_program(&card.name);
            }
        }
    }

    /// The programs stowed behind the open doors, one launch away.
    fn manifest(
        &mut self,
        ui: &mut Ui,
        card: &Card,
        paint: yard::Paint,
        inner: egui::Rect,
        shown: usize,
        compact: bool,
    ) {
        let p = Palette::of(ui);
        let ink = Color32::from_rgb(28, 31, 34);
        let body = egui::Rect::from_min_max(
            egui::pos2(inner.left() + 22.0 + 4.0, inner.top()),
            egui::pos2(inner.right() - 18.0, inner.bottom()),
        );
        let row_h = if compact { 48.0 } else { 52.0 };
        let total = row_h * shown as f32;
        let mut y = body.center().y - total / 2.0;
        for (i, e) in card.programs.iter().take(3).enumerate() {
            let row = egui::Rect::from_min_size(
                egui::pos2(body.left(), y),
                Vec2::new(body.width(), row_h),
            );
            let resp = ui
                .interact(
                    row,
                    ui.scope_id().with((&card.name, "program", i)),
                    Sense::click(),
                )
                .on_hover_text(e.target.clone().unwrap_or_default())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if i > 0 {
                ui.painter().hline(
                    row.x_range(),
                    row.top(),
                    Stroke::new(1.0, Color32::from_rgb(227, 226, 222)),
                );
            }
            // The program's mark: its initial on the bottle's paint.
            let badge = egui::Rect::from_center_size(
                row.left_center() + Vec2::new(20.0, 0.0),
                Vec2::splat(40.0),
            );
            ui.painter()
                .rect_filled(badge, CornerRadius::same(9), paint.base);
            let init = theme::stencil_galley(ui, &theme::initial(&e.name), 22.0);
            ui.painter()
                .galley(badge.center() - init.size() / 2.0, init, paint.text);
            // Open: the next one to launch is yellow, the rest ink.
            let first = card.default && i == 0;
            let btn = egui::Rect::from_center_size(
                egui::pos2(row.right() - 30.0, row.center().y),
                Vec2::new(60.0, 36.0),
            );
            let (fill, stroke) = if first {
                (
                    if resp.hovered() {
                        Color32::from_rgb(255, 213, 51)
                    } else {
                        p.yellow
                    },
                    Stroke::new(1.5, ink),
                )
            } else {
                (
                    if resp.hovered() {
                        Color32::from_rgb(52, 57, 61)
                    } else {
                        ink
                    },
                    Stroke::NONE,
                )
            };
            ui.painter().rect(
                btn,
                CornerRadius::same(4),
                fill,
                stroke,
                egui::StrokeKind::Inside,
            );
            let og = theme::galley(ui, tr("Open"), 14.0, 700.0);
            ui.painter().galley(
                btn.center() - og.size() / 2.0,
                og,
                if first { ink } else { Color32::WHITE },
            );
            let name = theme::single_line_weighted(
                ui,
                &e.name,
                14.0,
                ink,
                btn.left() - (badge.right() + 10.0) - 10.0,
            );
            ui.painter().galley(
                egui::pos2(badge.right() + 10.0, row.center().y - name.size().y / 2.0),
                name,
                ink,
            );
            if resp.clicked() {
                self.launch(
                    &card.name,
                    RunMode::Start {
                        document: e.lnk.to_string_lossy().into_owned(),
                    },
                    true,
                    format!("Open {}", e.name),
                );
            }
            y += row_h;
        }
    }

    /// Installers found on this Mac (gate office, Library only).
    pub(crate) fn found_panel(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            ui.label(theme::weighted(tr("Found on this Mac"), 16.0, 700.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::link_button(ui, tr("Scan Again"), p.link).clicked() {
                    self.rescan_found();
                }
            });
        });
        let found = self.found.clone();
        if found.is_empty() {
            ui.label(
                RichText::new(tr("No installers found."))
                    .size(13.0)
                    .color(p.text_muted),
            );
        }
        for f in found.iter().take(3) {
            let recipe = f
                .recipe
                .as_deref()
                .and_then(|id| self.catalog.get(id))
                .cloned();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let (chip, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
                ui.painter()
                    .rect_filled(chip, CornerRadius::same(4), p.border);
                ui.painter().text(
                    chip.center(),
                    Align2::CENTER_CENTER,
                    icon::FILE,
                    FontId::proportional(20.0),
                    p.text,
                );
                let left = (ui.available_width() - 70.0).max(60.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(left, 40.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add(
                            egui::Label::new(theme::strong(
                                f.path.file_name().unwrap_or_default().to_string_lossy(),
                            ))
                            .truncate(),
                        );
                        let sub = match &recipe {
                            Some(r) => format!("{} · {:.1} MB", r.name, f.size as f64 / 1e6),
                            None => format!("Unlisted · {:.1} MB", f.size as f64 / 1e6),
                        };
                        ui.add(
                            egui::Label::new(RichText::new(sub).size(12.0).color(p.text_muted))
                                .truncate(),
                        );
                    },
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::button_h(ui, Kind::Secondary, None, tr("Use"), 36.0).clicked() {
                        self.install.selected = f.recipe.clone();
                        self.install.installer_file = Some(f.path.clone());
                        self.install.new_name = match &recipe {
                            Some(r) => r.name.clone(),
                            None => f
                                .path
                                .file_stem()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned(),
                        };
                        self.view = View::Install;
                    }
                });
            });
        }
    }

    /// The drop box: dashed, with the two ways to bring a program in.
    pub(crate) fn drop_box(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        let hovering_file = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        let frame = Frame::new()
            .fill(if hovering_file { p.note_bg } else { p.field })
            .corner_radius(CornerRadius::same(4))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let (chip, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
                    ui.painter().rect_filled(chip, CornerRadius::same(4), p.yellow);
                    ui.painter().text(
                        chip.center(),
                        Align2::CENTER_CENTER,
                        icon::TRAY_ARROW_DOWN,
                        FontId::proportional(20.0),
                        p.on_yellow,
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "{}. {}",
                                tr("Drop a Windows installer here"),
                                tr("CrossReverse asks which bottle to run it in, or installs it as a new app.")
                            ))
                            .color(p.text),
                        )
                        .wrap(),
                    );
                });
                ui.add_space(4.0);
                let full = ui.available_width();
                let half = (full - 8.0) / 2.0;
                let (_, row) = ui.allocate_space(Vec2::new(full, 40.0));
                let left = egui::Rect::from_min_size(row.min, Vec2::new(half, 40.0));
                let right = egui::Rect::from_min_size(
                    row.min + Vec2::new(half + 8.0, 0.0),
                    Vec2::new(half, 40.0),
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
                    if theme::button_full(ui, Kind::Secondary, None, tr("Install Software"), 40.0)
                        .clicked()
                    {
                        self.view = View::Install;
                    }
                });
                let target = self.target_bottle();
                ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
                    if ui
                        .add_enabled_ui(target.is_some(), |ui| {
                            theme::button_full(ui, Kind::Secondary, None, tr("Add Program…"), 40.0)
                        })
                        .inner
                        .on_hover_text("A game or program that is already on this Mac or in the bottle")
                        .clicked()
                    {
                        if let Some(name) = target {
                            self.pick_program(&name);
                        }
                    }
                });
            });
        ui.painter().add(theme::dashed_round_rect_shape(
            frame.response.rect.shrink(1.0),
            4.0,
            Stroke::new(2.0, p.dashed),
            8.0,
            6.0,
        ));
    }
}

/// A short note that truncates at `max_w`.
fn single_note(ui: &Ui, text: &str, max_w: f32, color: Color32) -> Arc<egui::Galley> {
    theme::single_line(ui, text, 12.0, color, max_w)
}
