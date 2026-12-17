//! The Library page of the "Crossing" design: a drop box for installers
//! beside the installers found on this Mac, then one card per bottle.

use super::*;

/// A bottle as the Library card shows it.
struct Card {
    name: String,
    default: bool,
    shared: bool,
    summary: String,
    programs: Vec<MenuEntry>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Drop,
    Found,
}

impl App {
    pub(crate) fn library_view(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical()
            .id_salt("library")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let avail = ui.available_width();
                let gap = 14.0;
                if avail >= 620.0 {
                    let found = ((avail - gap) * 0.395).max(280.0);
                    self.top_row(
                        ui,
                        &[Pane::Drop, Pane::Found],
                        &[avail - gap - found, found],
                    );
                } else {
                    self.top_row(ui, &[Pane::Drop], &[avail]);
                    ui.add_space(gap);
                    self.top_row(ui, &[Pane::Found], &[avail]);
                }
                ui.add_space(16.0);

                ui.horizontal(|ui| {
                    ui.label(theme::heading(tr("Your bottles")));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::dashed_button(ui, &format!("+ {}", tr("New bottle"))).clicked() {
                            self.new_bottle = Some(self.new_bottle_form());
                        }
                    });
                });
                ui.add_space(6.0);
                self.bottle_cards(ui);
                // Room for the floating navigation bar.
                ui.add_space(100.0);
            });
    }

    fn top_row(&mut self, ui: &mut Ui, panes: &[Pane], widths: &[f32]) {
        let p = Palette::of(ui);
        let hovering_file = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        let panes_bg = panes.to_vec();
        theme::equal_columns(
            ui,
            widths,
            14.0,
            20.0,
            211.0,
            move |i, rect| match panes_bg[i] {
                Pane::Drop => {
                    let fill = if hovering_file { p.note_bg } else { p.surface };
                    egui::Shape::Vec(vec![
                        theme::round_rect_shape(rect, 26, fill, Stroke::NONE),
                        theme::dashed_round_rect_shape(
                            rect.shrink(1.0),
                            26.0,
                            Stroke::new(2.0, p.dashed),
                            8.0,
                            6.0,
                        ),
                    ])
                }
                Pane::Found => theme::round_rect_shape(rect, 26, p.found_bg, Stroke::NONE),
            },
            |i, ui| match panes[i] {
                Pane::Drop => self.drop_box(ui),
                Pane::Found => self.found_panel(ui),
            },
        );
    }

    fn drop_box(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        let w = ui.available_width();
        ui.add_space(30.0);
        ui.vertical_centered(|ui| {
            ui.label(theme::title(tr("Drop a Windows installer here")));
            ui.add(
                egui::Label::new(
                    RichText::new(tr(
                        "CrossReverse asks which bottle to run it in, or installs it as a new app.",
                    ))
                    .size(14.0)
                    .color(p.text_muted),
                )
                .wrap(),
            );
        });
        ui.add_space(10.0);
        let labels = [tr("Install Software"), tr("Add Program…")];
        let total: f32 = labels
            .iter()
            .map(|l| theme::galley(ui, l, 14.0, 700.0).size().x + 44.0)
            .sum::<f32>()
            + 10.0;
        ui.horizontal(|ui| {
            ui.add_space(((w - total) / 2.0).max(0.0));
            ui.spacing_mut().item_spacing.x = 10.0;
            if theme::button_h(ui, Kind::Primary, None, labels[0], 44.0).clicked() {
                self.view = View::Install;
            }
            let target = self.target_bottle();
            if ui
                .add_enabled_ui(target.is_some(), |ui| {
                    theme::button_h(ui, Kind::Secondary, None, labels[1], 44.0)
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
    }

    pub(crate) fn found_panel(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.label(theme::weighted(tr("Found on this Mac"), 19.0, 700.0).color(p.note_fg));
        ui.add(
            egui::Label::new(
                RichText::new(tr(
                    "Windows installers in your Downloads and Desktop folders.",
                ))
                .size(13.0)
                .color(p.found_sub),
            )
            .wrap(),
        );
        ui.add_space(2.0);
        let found = self.found.clone();
        if found.is_empty() {
            ui.label(
                RichText::new(tr("No installers found."))
                    .size(13.0)
                    .color(p.found_sub),
            );
        }
        for f in found.iter().take(3) {
            let recipe = f
                .recipe
                .as_deref()
                .and_then(|id| self.catalog.get(id))
                .cloned();
            Frame::new()
                .fill(p.found_inner)
                .corner_radius(CornerRadius::same(16))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let left = (ui.available_width() - 76.0).max(60.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(left, 40.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.add(
                                    egui::Label::new(
                                        theme::strong(
                                            f.path
                                                .file_name()
                                                .unwrap_or_default()
                                                .to_string_lossy(),
                                        )
                                        .color(p.note_fg),
                                    )
                                    .truncate(),
                                );
                                let sub = match &recipe {
                                    Some(r) => {
                                        format!("{} · {:.1} MB", r.name, f.size as f64 / 1e6)
                                    }
                                    None => format!("Unlisted · {:.1} MB", f.size as f64 / 1e6),
                                };
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(sub).size(13.0).color(p.found_sub),
                                    )
                                    .truncate(),
                                );
                            },
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::button_h(ui, Kind::Dark, None, tr("Use"), 44.0).clicked() {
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
                });
        }
        if theme::link_button(ui, tr("Scan Again"), p.note_fg).clicked() {
            self.rescan_found();
        }
    }

    fn bottle_cards(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        if self.bottles.is_empty() {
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
            return;
        }

        let bottles = self.bottles.clone();
        let cards: Vec<Card> = bottles
            .iter()
            .map(|b| {
                let rt = b
                    .runtime_name()
                    .or(self.ctx.settings.default_runtime())
                    .unwrap_or("none");
                let graphics = match b.graphics_backend().ok().flatten() {
                    Some(g) => g.to_string(),
                    None if b.flag(FLAG_AUTO_GRAPHICS).unwrap_or(false) => "Best".into(),
                    None => "Auto".into(),
                };
                let bits = if b.arch() == crossreverse_core::WineArch::Win64 {
                    "64-bit"
                } else {
                    "32-bit"
                };
                Card {
                    name: b.name.clone(),
                    default: self.default_bottle.as_deref() == Some(b.name.as_str()),
                    shared: b.is_managed(),
                    summary: format!(
                        "{} · {} · {} · {}: {}",
                        pretty_winver(b.windows_version().unwrap_or("")),
                        bits,
                        rt,
                        tr("Graphics"),
                        graphics
                    ),
                    programs: self
                        .menus_for(b)
                        .into_iter()
                        .filter(|e| !e.hidden)
                        .collect(),
                }
            })
            .collect();

        let gap = 14.0;
        let avail = ui.available_width();
        let cols = (((avail + gap) / (264.0 + gap)).floor() as usize).clamp(1, 4);
        let width = (avail - gap * (cols as f32 - 1.0)) / cols as f32;
        let defaults: Vec<bool> = cards.iter().map(|c| c.default).collect();
        for (n, chunk) in cards.chunks(cols).enumerate() {
            if n > 0 {
                ui.add_space(gap);
            }
            let first = n * cols;
            let widths = vec![width; chunk.len()];
            let defaults = defaults.clone();
            theme::equal_columns(
                ui,
                &widths,
                gap,
                18.0,
                0.0,
                move |i, rect| {
                    let outline = if defaults[first + i] {
                        Stroke::new(2.0, p.accent)
                    } else {
                        Stroke::NONE
                    };
                    theme::round_rect_shape(rect, 24, p.surface, outline)
                },
                |i, ui| self.bottle_card(ui, &chunk[i]),
            );
        }
    }

    fn bottle_card(&mut self, ui: &mut Ui, card: &Card) {
        let p = Palette::of(ui);
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(theme::weighted(&card.name, 19.0, 700.0)).truncate());
            if card.default {
                theme::default_badge(ui, tr("Default"));
            }
            if card.shared {
                theme::chip(ui, tr("Shared"), Tone::Warning);
            }
        });
        ui.add(
            egui::Label::new(RichText::new(&card.summary).size(13.0).color(p.text_muted)).wrap(),
        );
        ui.add_space(2.0);

        if card.programs.is_empty() {
            theme::muted(ui, tr("No programs yet"));
            if theme::button_h(ui, Kind::Secondary, None, tr("Add Program…"), 44.0).clicked() {
                self.pick_program(&card.name);
            }
        }
        for e in card.programs.iter().take(3) {
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
            let fill = if resp.hovered() { p.hover } else { p.field };
            ui.painter().rect_filled(rect, CornerRadius::same(14), fill);
            let open = theme::galley(ui, tr("Open"), 14.0, 700.0);
            let name = theme::single_line_weighted(
                ui,
                &e.name,
                14.0,
                p.text,
                rect.width() - 28.0 - open.size().x - 12.0,
            );
            ui.painter().galley(
                egui::pos2(rect.left() + 14.0, rect.center().y - name.size().y / 2.0),
                name,
                p.text,
            );
            ui.painter().galley(
                egui::pos2(
                    rect.right() - 14.0 - open.size().x,
                    rect.center().y - open.size().y / 2.0,
                ),
                open,
                p.link,
            );
            if resp
                .on_hover_text(e.target.clone().unwrap_or_default())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                self.launch(
                    &card.name,
                    RunMode::Start {
                        document: e.lnk.to_string_lossy().into_owned(),
                    },
                    true,
                    format!("Open {}", e.name),
                );
            }
        }
        if card.programs.len() > 3 {
            theme::hint(ui, format!("+ {} more", card.programs.len() - 3));
        }
        ui.add_space(2.0);
        if theme::link_button(ui, &format!("{} ›", tr("Open bottle")), p.link).clicked() {
            self.selected = Some(card.name.clone());
            self.bottle_open = true;
            self.bottle_tab = BottleTab::Programs;
        }
    }
}
