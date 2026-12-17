//! The window chrome of the "Crossing" design: a gradient header bar with
//! the page name and the Run Program button, a floating navigation pill at
//! the bottom, and the right-hand sidebar (system status, update notice and
//! activity).

use super::*;

/// Height of the header bar (it doubles as the title bar).
pub const HEADER_HEIGHT: f32 = 64.0;
/// Width of the right-hand sidebar.
pub const ASIDE_WIDTH: f32 = 307.0;

const GRADIENT_FROM: Color32 = Color32::from_rgb(11, 114, 88);
const GRADIENT_TO: Color32 = Color32::from_rgb(18, 74, 138);

impl App {
    /// The name of the current page, after the "Library" crumb.
    fn crumb(&self) -> String {
        match self.view {
            View::Bottles if self.bottle_open => {
                format!("› {}", self.selected.as_deref().unwrap_or(""))
            }
            View::Bottles => tr("all bottles").to_string(),
            View::Install => format!("› {}", tr("Install Software")),
            View::Runtimes => format!("› {}", tr("Runtimes")),
            View::Settings => format!("› {}", tr("Settings")),
        }
    }

    /// Goes to the Library overview.
    pub(crate) fn go_library(&mut self) {
        self.view = View::Bottles;
        self.bottle_open = false;
    }

    /// The bottle that Run Program and Add Program act on: the open one,
    /// else the selected (default) one.
    pub(crate) fn target_bottle(&self) -> Option<String> {
        self.selected
            .clone()
            .filter(|n| self.bottle(n).is_some())
            .or_else(|| self.bottles.first().map(|b| b.name.clone()))
    }

    pub(crate) fn header(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        theme::gradient_rect(ui.painter(), rect, GRADIENT_FROM, GRADIENT_TO, 120.0);
        // The traffic lights sit at the left edge; the bar moves the window.
        let drag = ui.interact(rect, ui.scope_id().with("header-drag"), Sense::drag());
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }

        let logo = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 88.0, rect.center().y - 16.0),
            Vec2::splat(32.0),
        );
        brand_mark(ui.painter(), logo);

        // "Library" is a link home; the rest names the page.
        let home = theme::galley(ui, tr("Library"), 19.0, 700.0);
        let home_rect = egui::Rect::from_min_size(
            egui::pos2(logo.right() + 12.0, rect.center().y - 20.0),
            Vec2::new(home.size().x, 40.0),
        );
        let resp = ui
            .interact(home_rect, ui.scope_id().with("header-home"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        ui.painter().galley(
            egui::pos2(home_rect.left(), rect.center().y - home.size().y / 2.0),
            home.clone(),
            Color32::WHITE,
        );
        if resp.clicked() {
            self.go_library();
        }
        let crumb = theme::galley(ui, &self.crumb(), 19.0, 450.0);
        ui.painter().galley(
            egui::pos2(
                home_rect.right() + 12.0,
                rect.center().y - crumb.size().y / 2.0,
            ),
            crumb,
            Color32::from_white_alpha(235),
        );

        // Run Program, at the right.
        let target = self.target_bottle();
        let slot = egui::Rect::from_min_max(
            egui::pos2(rect.right() - 24.0 - 260.0, rect.top()),
            egui::pos2(rect.right() - 24.0, rect.bottom()),
        );
        let mut clicked = false;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(slot)
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                clicked = ui
                    .add_enabled_ui(target.is_some(), |ui| {
                        theme::button_h(ui, Kind::Yellow, None, tr("Run Program…"), 44.0)
                    })
                    .inner
                    .clicked();
            },
        );
        if let (true, Some(name)) = (clicked, target) {
            self.run_form = Some(self.run_form(&name));
        }
    }

    /// The floating dark navigation pill, centred at the bottom of `area`.
    pub(crate) fn nav_pill(&mut self, ctx: &egui::Context, area: egui::Rect) {
        egui::Area::new(egui::Id::unique("nav-pill"))
            .order(egui::Order::Foreground)
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(egui::pos2(area.center().x, area.bottom() - 16.0))
            .show(ctx, |ui| {
                let p = Palette::of(ui);
                Frame::new()
                    .fill(p.navy)
                    .corner_radius(CornerRadius::same(40))
                    .inner_margin(Margin::same(8))
                    .shadow(egui::Shadow {
                        offset: [0, 10],
                        blur: 30,
                        spread: 0,
                        color: Color32::from_rgba_unmultiplied(13, 58, 74, 68),
                    })
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.horizontal(|ui| {
                            for (v, label) in [
                                (View::Bottles, tr("Library")),
                                (View::Install, tr("Install Software")),
                                (View::Runtimes, tr("Runtimes")),
                                (View::Settings, tr("Settings")),
                            ] {
                                let selected = self.view == v;
                                let g = theme::galley(ui, label, 14.0, 700.0);
                                let (r, resp) = ui.allocate_exact_size(
                                    Vec2::new(g.size().x + 40.0, 44.0),
                                    Sense::click(),
                                );
                                if selected {
                                    ui.painter()
                                        .rect_filled(r, CornerRadius::same(22), p.yellow);
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(
                                        r,
                                        CornerRadius::same(22),
                                        Color32::from_white_alpha(26),
                                    );
                                }
                                ui.painter().galley(
                                    r.center() - g.size() / 2.0,
                                    g,
                                    if selected {
                                        p.on_yellow
                                    } else {
                                        Color32::WHITE
                                    },
                                );
                                if resp
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    if v == View::Bottles {
                                        self.go_library();
                                    } else {
                                        self.view = v;
                                    }
                                }
                            }
                        });
                    });
            });
    }

    /// The right-hand sidebar: system status, update notice, activity.
    pub(crate) fn aside(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        // The panel's left edge (the content rect is inset by its margin).
        let edge = ui.ctx().content_rect().right() - ASIDE_WIDTH;
        ui.painter().vline(
            edge + 0.5,
            ui.ctx().content_rect().y_range(),
            Stroke::new(1.0, p.border),
        );

        // System status. Clicking it opens Runtimes.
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
        let (bg, fg, headline) = if fails > 0 {
            (
                p.danger.gamma_multiply(0.14),
                p.danger,
                format!("{fails} problem{}", plural(fails)),
            )
        } else if warns > 0 {
            (
                p.note_bg,
                p.note_fg,
                format!("{warns} warning{}", plural(warns)),
            )
        } else {
            (p.ready_bg, p.ready_fg, tr("System ready").to_string())
        };
        // With no default chosen, new bottles use the first usable runtime,
        // so show that one.
        let rt = self
            .ctx
            .runtimes
            .resolve(None, self.ctx.settings.default_runtime())
            .map(|r| r.name)
            .unwrap_or_else(|_| "no runtime".to_string());
        let status = Frame::new()
            .fill(bg)
            .corner_radius(CornerRadius::same(20))
            .inner_margin(Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(theme::weighted(headline, 17.0, 700.0).color(fg));
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("{}: {rt}", tr("Default runtime")))
                            .size(13.0)
                            .color(fg),
                    )
                    .truncate(),
                );
            })
            .response
            .interact(Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if status.clicked() {
            self.view = View::Runtimes;
        }
        ui.add_space(6.0);

        self.update_card(ui);

        // Activity.
        ui.add_space(6.0);
        ui.label(theme::weighted(tr("Activity"), 16.0, 700.0));
        ui.add_space(2.0);
        let finished = self.tasks.finished();
        let reserve = if finished > 0 { 44.0 } else { 0.0 };
        egui::ScrollArea::vertical()
            .id_salt("activity")
            .max_height((ui.available_height() - reserve).max(60.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if !self.status.is_empty() {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(RichText::new(icon::INFO).size(14.0).color(p.link));
                        ui.add(
                            egui::Label::new(
                                RichText::new(&self.status).size(13.0).color(p.text_muted),
                            )
                            .wrap(),
                        );
                    });
                    ui.add_space(4.0);
                }
                self.tasks.show(ui);
            });
        if finished > 0 && theme::link_button(ui, tr("Clear Finished"), p.link).clicked() {
            self.tasks.clear_finished();
        }
    }

    /// "CrossReverse x.y is available", with Update Now and Later.
    fn update_card(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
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
        Frame::new()
            .fill(p.note_bg)
            .corner_radius(CornerRadius::same(20))
            .inner_margin(Margin::symmetric(14, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    theme::weighted(
                        format!("CrossReverse {} is available", info.version),
                        14.0,
                        700.0,
                    )
                    .color(p.note_fg),
                );
                let sub = if busy {
                    Some(
                        "Downloading and installing. CrossReverse restarts when it is done."
                            .to_string(),
                    )
                } else {
                    info.notes.clone().filter(|n| !n.is_empty())
                };
                if let Some(sub) = sub {
                    ui.add(egui::Label::new(RichText::new(sub).size(13.0).color(p.note_fg)).wrap());
                }
                if let Some(e) = &error {
                    ui.colored_label(p.danger, format!("Update failed: {e}"));
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if busy {
                        ui.spinner();
                    } else {
                        if theme::button(ui, Kind::Ink, None, tr("Update Now")).clicked() {
                            install = true;
                        }
                        let later_g = theme::galley(ui, tr("Later"), 14.0, 500.0);
                        let (r, resp) = ui.allocate_exact_size(
                            Vec2::new(later_g.size().x + 20.0, 40.0),
                            Sense::click(),
                        );
                        ui.painter()
                            .galley(r.center() - later_g.size() / 2.0, later_g, p.note_fg);
                        if resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            later = true;
                        }
                    }
                });
            });
        if later {
            self.upd.lock().unwrap().dismissed = true;
        }
        if install {
            self.install_update(info);
        }
    }
}
