//! Background jobs with live log lines, so long operations (creating
//! bottles, installs, downloads) never block the UI.

use std::sync::mpsc::{channel, Receiver, Sender};

use crossreverse_core::install::Progress;
use eframe::egui::{self, CornerRadius, Frame, Margin, RichText, Stroke};

use crate::theme::{self, icon, Palette};

enum Msg {
    Line(usize, String),
    Log(usize, std::path::PathBuf),
    Done(usize, Result<String, String>),
}

/// Handle a job uses to report progress.
pub struct TaskLog {
    id: usize,
    tx: Sender<Msg>,
    ctx: egui::Context,
}

impl TaskLog {
    pub fn line(&self, s: impl Into<String>) {
        let _ = self.tx.send(Msg::Line(self.id, s.into()));
        self.ctx.request_repaint();
    }

    /// Records where this job's full output went, so the list can offer it.
    pub fn set_log(&self, path: std::path::PathBuf) {
        let _ = self.tx.send(Msg::Log(self.id, path));
        self.ctx.request_repaint();
    }

    pub fn progress(&self, p: Progress) {
        match p {
            Progress::Step(m) => self.line(format!("▸ {m}")),
            Progress::Info(m) => self.line(m),
            Progress::Warning(m) => self.line(format!("warning: {m}")),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Running,
    Done,
    Failed,
}

struct Task {
    id: usize,
    title: String,
    lines: Vec<String>,
    log: Option<std::path::PathBuf>,
    result: Option<Result<String, String>>,
}

impl Task {
    fn state(&self) -> TaskState {
        match &self.result {
            None => TaskState::Running,
            Some(Ok(_)) => TaskState::Done,
            Some(Err(_)) => TaskState::Failed,
        }
    }

    /// The most useful one-line description of where the task is.
    fn detail(&self) -> String {
        match &self.result {
            Some(Ok(m)) | Some(Err(m)) => m.clone(),
            None => self.lines.last().cloned().unwrap_or_default(),
        }
    }
}

pub struct Tasks {
    tasks: Vec<Task>,
    next_id: usize,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: egui::Context,
}

impl Tasks {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        Tasks {
            tasks: Vec::new(),
            next_id: 0,
            tx,
            rx,
            ctx,
        }
    }

    pub fn spawn<F>(&mut self, title: String, job: F)
    where
        F: FnOnce(&TaskLog) -> Result<String, String> + Send + 'static,
    {
        let id = self.next_id;
        self.next_id += 1;
        self.tasks.push(Task {
            id,
            title,
            lines: Vec::new(),
            log: None,
            result: None,
        });
        let log = TaskLog {
            id,
            tx: self.tx.clone(),
            ctx: self.ctx.clone(),
        };
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&log)))
                .unwrap_or_else(|_| Err("internal error".into()));
            let _ = log.tx.send(Msg::Done(log.id, result));
            log.ctx.request_repaint();
        });
    }

    fn get(&mut self, id: usize) -> Option<&mut Task> {
        self.tasks.iter_mut().find(|t| t.id == id)
    }

    /// Applies pending messages; returns true if a task finished.
    pub fn poll(&mut self) -> bool {
        let mut finished = false;
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Line(id, s) => {
                    if let Some(t) = self.get(id) {
                        t.lines.push(s);
                    }
                }
                Msg::Log(id, path) => {
                    if let Some(t) = self.get(id) {
                        t.log = Some(path);
                    }
                }
                Msg::Done(id, r) => {
                    if let Some(t) = self.get(id) {
                        t.result = Some(r);
                    }
                    finished = true;
                }
            }
        }
        finished
    }

    pub fn running(&self) -> usize {
        self.tasks.iter().filter(|t| t.result.is_none()).count()
    }

    pub fn finished(&self) -> usize {
        self.tasks.len() - self.running()
    }

    pub fn clear_finished(&mut self) {
        self.tasks.retain(|t| t.result.is_none());
    }

    /// The task to show in the status bar: the newest running one, else the
    /// newest finished one.
    pub fn latest(&self) -> Option<(TaskState, String, String)> {
        self.tasks
            .iter()
            .rev()
            .find(|t| t.result.is_none())
            .or_else(|| self.tasks.last())
            .map(|t| (t.state(), t.title.clone(), t.detail()))
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        egui::ScrollArea::vertical()
            .id_salt("tasks")
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.tasks.is_empty() {
                    theme::muted(
                        ui,
                        "Nothing yet. Long jobs (bottle creation, installs, downloads) show their progress here.",
                    );
                }
                for t in &self.tasks {
                    Frame::new()
                        .fill(p.surface)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                match t.state() {
                                    TaskState::Running => {
                                        ui.add(egui::Spinner::new().size(14.0).color(p.accent));
                                    }
                                    TaskState::Done => {
                                        ui.label(
                                            RichText::new(icon::CHECK_CIRCLE)
                                                .size(16.0)
                                                .color(p.success),
                                        );
                                    }
                                    TaskState::Failed => {
                                        ui.label(
                                            RichText::new(icon::X_CIRCLE)
                                                .size(16.0)
                                                .color(p.danger),
                                        );
                                    }
                                }
                                ui.label(theme::strong(&t.title));
                                let color = if t.state() == TaskState::Failed {
                                    p.danger
                                } else {
                                    p.text_muted
                                };
                                ui.add(
                                    egui::Label::new(RichText::new(t.detail()).color(color))
                                        .truncate(),
                                );
                            });
                            if t.result.is_some() && !t.lines.is_empty() {
                                // A failure shows everything it explained;
                                // a success just its last few lines.
                                let keep = if t.state() == TaskState::Failed { 14 } else { 4 };
                                for l in t.lines.iter().rev().take(keep).rev() {
                                    ui.horizontal(|ui| {
                                        ui.add_space(26.0);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(l)
                                                    .monospace()
                                                    .size(11.5)
                                                    .color(p.text_faint),
                                            )
                                            .wrap(),
                                        );
                                    });
                                }
                            }
                            if let (Some(log), true) = (&t.log, t.state() == TaskState::Failed) {
                                ui.horizontal(|ui| {
                                    ui.add_space(26.0);
                                    if ui.small_button("Open log").clicked() {
                                        let _ = std::process::Command::new("/usr/bin/open")
                                            .arg(log)
                                            .spawn();
                                    }
                                });
                            }
                        });
                    ui.add_space(2.0);
                }
            });
    }
}
