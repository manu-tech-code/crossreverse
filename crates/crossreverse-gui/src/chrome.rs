//! The window chrome of the "Container Yard" design: an ink header bar with
//! the section tabs and the Run Program button over a lane-marking stripe,
//! and the right-hand "gate office" (system status, update notice, and on
//! the Library the installers found on this Mac, the drop box and activity).

use super::*;

/// Height of the ink bar (it doubles as the title bar).
const BAR_HEIGHT: f32 = 60.0;
/// Height of the lane-marking stripe under it.
const STRIPE_HEIGHT: f32 = 6.0;
/// Height of the whole header.
pub const HEADER_HEIGHT: f32 = BAR_HEIGHT + STRIPE_HEIGHT;
/// Width the window keys take at the bar's left end (3 keys, gaps, margins).
const KEYS_WIDTH: f32 = 100.0;
/// Width of the right-hand sidebar.
pub const ASIDE_WIDTH: f32 = 332.0;

impl App {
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

    /// Sends `miniaturize:` or `zoom:` to the window being used.
    ///
    /// egui's `Minimized` and `Maximized` commands are not used on macOS:
    /// eframe records the state when it sends the command and never reads it
    /// back there (reading it at run time can deadlock). A window minimised by
    /// the command and restored from the Dock was therefore still "minimised"
    /// to egui, which then skipped every frame and left the window frozen. The
    /// zoom key also read that stale state and could not zoom back out. Asking
    /// AppKit leaves egui's state alone, and `zoom:` toggles by itself.
    #[cfg(target_os = "macos")]
    fn native_window_action(zoom: bool) -> bool {
        use objc2::runtime::AnyObject;
        use objc2::{class, msg_send};
        // SAFETY: plain AppKit messages, sent from the main (UI) thread to the
        // application's own key window, which is checked for nil first.
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            if app.is_null() {
                return false;
            }
            let win: *mut AnyObject = msg_send![app, keyWindow];
            if win.is_null() {
                return false;
            }
            let none: *const AnyObject = std::ptr::null();
            if zoom {
                let _: () = msg_send![win, zoom: none];
            } else {
                let _: () = msg_send![win, miniaturize: none];
            }
            true
        }
    }

    /// Zooms the window between its size and the screen, as the green
    /// button does.
    fn toggle_zoom(ctx: &egui::Context) {
        #[cfg(target_os = "macos")]
        if Self::native_window_action(true) {
            return;
        }
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }

    /// Minimises the window to the Dock.
    fn minimize(ctx: &egui::Context) {
        #[cfg(target_os = "macos")]
        if Self::native_window_action(false) {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }

    /// The window's own close, minimise and zoom keys, at the bar's left
    /// end (the native buttons are switched off in `main`). Flat squares
    /// like every other control: close is lane yellow, the others steel.
    fn window_keys(ui: &mut Ui, bar: egui::Rect) {
        #[derive(Clone, Copy)]
        enum Key {
            Close,
            Minimize,
            Zoom,
        }
        let focused = ui.ctx().input(|i| i.focused);
        let p = Palette::of(ui);
        let size = 20.0;
        for (n, (key, label)) in [
            (Key::Close, "Close"),
            (Key::Minimize, "Minimize"),
            (Key::Zoom, "Zoom"),
        ]
        .into_iter()
        .enumerate()
        {
            let r = egui::Rect::from_min_size(
                egui::pos2(
                    bar.left() + 14.0 + n as f32 * (size + 6.0),
                    bar.center().y - size / 2.0,
                ),
                Vec2::splat(size),
            );
            let resp = ui
                .interact(r, ui.scope_id().with(("window-key", label)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(label);
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label)
            });
            let down = resp.is_pointer_button_down_on();
            let (mut fill, mut glyph) = match key {
                Key::Close => (p.yellow, Color32::from_rgb(31, 35, 38)),
                _ => (
                    Color32::from_rgb(58, 65, 71),
                    Color32::from_rgb(211, 210, 205),
                ),
            };
            if resp.hovered() {
                fill = match key {
                    Key::Close => Color32::from_rgb(255, 215, 51),
                    _ => Color32::from_rgb(76, 84, 91),
                };
            }
            if down {
                fill = match key {
                    Key::Close => Color32::from_rgb(214, 175, 0),
                    _ => Color32::from_rgb(44, 50, 55),
                };
            }
            if !focused && !resp.hovered() {
                // Like the native buttons, step back when the window is not in front.
                fill = match key {
                    Key::Close => Color32::from_rgb(120, 106, 40),
                    _ => Color32::from_rgb(46, 51, 56),
                };
                glyph = Color32::from_rgb(140, 146, 150);
            }
            let painter = ui.painter();
            painter.rect_filled(r, CornerRadius::same(3), fill);
            // The 2px shade along the bottom edge.
            painter.rect_filled(
                egui::Rect::from_min_max(egui::pos2(r.left(), r.bottom() - 2.0), r.max),
                CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: 3,
                    se: 3,
                },
                Color32::from_black_alpha(70),
            );
            let c = r.center() - Vec2::new(0.0, 1.0);
            let s = Stroke::new(2.0, glyph);
            match key {
                Key::Close => {
                    painter.line_segment([c + Vec2::splat(-3.5), c + Vec2::splat(3.5)], s);
                    painter.line_segment([c + Vec2::new(3.5, -3.5), c + Vec2::new(-3.5, 3.5)], s);
                }
                Key::Minimize => {
                    painter.line_segment([c + Vec2::new(-4.0, 0.0), c + Vec2::new(4.0, 0.0)], s);
                }
                Key::Zoom => {
                    painter.rect_stroke(
                        egui::Rect::from_center_size(c, Vec2::splat(8.0)),
                        CornerRadius::ZERO,
                        s,
                        egui::StrokeKind::Inside,
                    );
                }
            }
            if resp.clicked() {
                let ctx = ui.ctx();
                match key {
                    Key::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                    Key::Minimize => Self::minimize(ctx),
                    Key::Zoom => Self::toggle_zoom(ctx),
                }
            }
        }
    }

    pub(crate) fn header(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        let full = ui.max_rect();
        let rect = egui::Rect::from_min_size(full.min, Vec2::new(full.width(), BAR_HEIGHT));
        ui.painter().rect_filled(rect, CornerRadius::ZERO, p.navy);
        // The lane-marking stripe: yellow bars on ink.
        let stripe = egui::Rect::from_min_max(
            egui::pos2(full.left(), rect.bottom()),
            egui::pos2(full.right(), rect.bottom() + STRIPE_HEIGHT),
        );
        ui.painter().rect_filled(stripe, CornerRadius::ZERO, p.navy);
        let mut x = stripe.left();
        while x < stripe.right() {
            ui.painter().rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x, stripe.top()),
                    egui::pos2((x + 36.0).min(stripe.right()), stripe.bottom()),
                ),
                CornerRadius::ZERO,
                p.yellow,
            );
            x += 60.0;
        }
        // The bar moves the window; a double click zooms it, as a title bar does.
        let drag = ui.interact(
            rect,
            ui.scope_id().with("header-drag"),
            Sense::click_and_drag(),
        );
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            Self::toggle_zoom(ui.ctx());
        }
        Self::window_keys(ui, rect);

        let logo = egui::Rect::from_min_size(
            egui::pos2(rect.left() + KEYS_WIDTH, rect.center().y - 16.0),
            Vec2::splat(32.0),
        );
        brand_mark(ui.painter(), logo);
        let name = theme::galley(ui, "CrossReverse", 16.0, 700.0);
        ui.painter().galley(
            egui::pos2(logo.right() + 12.0, rect.center().y - name.size().y / 2.0),
            name.clone(),
            Color32::WHITE,
        );

        // The four sections, as tabs on the bar.
        let mut x = logo.right() + 12.0 + name.size().x + 28.0;
        for (v, label) in [
            (View::Bottles, tr("Library")),
            (View::Install, tr("Install Software")),
            (View::Runtimes, tr("Runtimes")),
            (View::Settings, tr("Settings")),
        ] {
            let selected = self.view == v;
            let g = theme::galley(ui, label, 14.0, 700.0);
            let tab = egui::Rect::from_min_size(
                egui::pos2(x, rect.top()),
                Vec2::new(g.size().x + 32.0, BAR_HEIGHT),
            );
            let resp = ui
                .interact(tab, ui.scope_id().with(("tab", label)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let fg = if selected {
                Color32::WHITE
            } else if resp.hovered() {
                Color32::from_rgb(236, 237, 238)
            } else {
                Color32::from_rgb(211, 210, 205)
            };
            ui.painter().galley(
                egui::pos2(
                    tab.center().x - g.size().x / 2.0,
                    tab.center().y - g.size().y / 2.0,
                ),
                g,
                fg,
            );
            if selected {
                ui.painter().rect_filled(
                    egui::Rect::from_min_max(egui::pos2(tab.left(), tab.bottom() - 4.0), tab.max),
                    CornerRadius::ZERO,
                    p.yellow,
                );
            }
            if resp.clicked() {
                if v == View::Bottles {
                    self.go_library();
                } else {
                    self.view = v;
                }
            }
            x = tab.right();
        }

        // Run Program, at the right.
        let target = self.target_bottle();
        let slot = egui::Rect::from_min_max(
            egui::pos2(rect.right() - 20.0 - 260.0, rect.top()),
            egui::pos2(rect.right() - 20.0, rect.bottom()),
        );
        let mut clicked = false;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(slot)
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                clicked = ui
                    .add_enabled_ui(target.is_some(), |ui| {
                        theme::button_h(
                            ui,
                            Kind::Yellow,
                            Some(icon::PLAY),
                            tr("Run Program…"),
                            44.0,
                        )
                    })
                    .inner
                    .clicked();
            },
        );
        if let (true, Some(name)) = (clicked, target) {
            self.run_form = Some(self.run_form(&name));
        }
    }

    /// A hairline between the gate office's sections.
    fn gate_rule(ui: &mut Ui) {
        ui.add_space(12.0);
        theme::divider(ui);
        ui.add_space(12.0);
    }

    /// The right-hand gate office: system status, update notice and
    /// activity; on the Library also the installers found on this Mac and
    /// the drop box.
    pub(crate) fn aside(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        // The panel's left edge (the content rect is inset by its margin).
        let edge = ui.ctx().content_rect().right() - ASIDE_WIDTH;
        ui.painter().vline(
            edge + 0.5,
            ui.ctx().content_rect().y_range(),
            Stroke::new(1.0, p.border),
        );
        let on_library = self.view == View::Bottles && !self.bottle_open;

        egui::ScrollArea::vertical()
            .id_salt("gate-office")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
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
                let (glyph, fg, headline) = if fails > 0 {
                    (
                        icon::WARNING_CIRCLE,
                        p.danger,
                        format!("{fails} problem{}", plural(fails)),
                    )
                } else if warns > 0 {
                    (
                        icon::WARNING,
                        p.warning,
                        format!("{warns} warning{}", plural(warns)),
                    )
                } else {
                    (
                        icon::CHECK_CIRCLE,
                        p.success,
                        tr("System ready").to_string(),
                    )
                };
                // With no default chosen, new bottles use the first usable
                // runtime, so show that one.
                let rt = self
                    .ctx
                    .runtimes
                    .resolve(None, self.ctx.settings.default_runtime())
                    .map(|r| r.name)
                    .unwrap_or_else(|_| "no runtime".to_string());
                let status = ui
                    .horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        ui.label(RichText::new(glyph).size(24.0).color(fg));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(theme::weighted(headline, 15.0, 700.0));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("{}: {rt}", tr("Default runtime")))
                                        .size(13.0)
                                        .color(p.text_muted),
                                )
                                .truncate(),
                            );
                        });
                    })
                    .response
                    .interact(Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if status.clicked() {
                    self.view = View::Runtimes;
                }

                let shown = self.update_card(ui);
                if shown {
                    ui.add_space(0.0);
                }

                if on_library {
                    Self::gate_rule(ui);
                    self.found_panel(ui);
                    Self::gate_rule(ui);
                    self.drop_box(ui);
                }

                // Activity.
                Self::gate_rule(ui);
                let finished = self.tasks.finished();
                ui.horizontal(|ui| {
                    ui.label(theme::weighted(tr("Activity"), 16.0, 700.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if finished > 0
                            && theme::link_button(ui, tr("Clear Finished"), p.link).clicked()
                        {
                            self.tasks.clear_finished();
                        }
                    });
                });
                ui.add_space(2.0);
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
    }

    /// "CrossReverse x.y is available", with Update Now and Later. Returns
    /// whether the notice is showing.
    fn update_card(&mut self, ui: &mut Ui) -> bool {
        let p = Palette::of(ui);
        let (info, busy, error) = {
            let u = self.upd.lock().unwrap();
            if u.dismissed && !u.busy {
                return false;
            }
            (u.info.clone(), u.busy, u.error.clone())
        };
        let Some(info) = info else { return false };
        let mut install = false;
        let mut later = false;
        ui.add_space(12.0);
        Frame::new()
            .fill(p.note_bg)
            .corner_radius(CornerRadius::same(4))
            .inner_margin(Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(
                        RichText::new(icon::ARROW_CIRCLE_UP)
                            .size(20.0)
                            .color(p.warning),
                    );
                    ui.add(
                        egui::Label::new(
                            theme::weighted(
                                format!("CrossReverse {} is available", info.version),
                                14.0,
                                700.0,
                            )
                            .color(p.note_fg),
                        )
                        .wrap(),
                    );
                });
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
                        if theme::button(ui, Kind::Secondary, None, tr("Later")).clicked() {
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
        true
    }
}
