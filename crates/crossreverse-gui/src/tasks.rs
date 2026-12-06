//! Background jobs with live log lines, so long operations (creating
//! bottles, installs, downloads) never block the UI.

use std::sync::mpsc::{channel, Receiver, Sender};

use crossreverse_core::install::Progress;
use eframe::egui::{self, Color32, RichText};

enum Msg {
    Line(usize, String),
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

    pub fn progress(&self, p: Progress) {
        match p {
            Progress::Step(m) => self.line(format!("▸ {m}")),
            Progress::Info(m) => self.line(m),
            Progress::Warning(m) => self.line(format!("warning: {m}")),
        }
    }
}

struct Task {
    title: String,
    lines: Vec<String>,
    result: Option<Result<String, String>>,
}

pub struct Tasks {
    tasks: Vec<Task>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: egui::Context,
}

impl Tasks {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        Tasks {
            tasks: Vec::new(),
            tx,
            rx,
            ctx,
        }
    }

    pub fn spawn<F>(&mut self, title: String, job: F)
    where
        F: FnOnce(&TaskLog) -> Result<String, String> + Send + 'static,
    {
        let id = self.tasks.len();
        self.tasks.push(Task {
            title,
            lines: Vec::new(),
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

    /// Applies pending messages; returns true if a task finished.
    pub fn poll(&mut self) -> bool {
        let mut finished = false;
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Line(id, s) => self.tasks[id].lines.push(s),
                Msg::Done(id, r) => {
                    self.tasks[id].result = Some(r);
                    finished = true;
                }
            }
        }
        finished
    }

    pub fn running(&self) -> usize {
        self.tasks.iter().filter(|t| t.result.is_none()).count()
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().id_salt("tasks").stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
            if self.tasks.is_empty() {
                ui.weak("Nothing yet. Long jobs (bottle creation, installs, downloads) show their progress here.");
            }
            for t in &self.tasks {
                let (mark, color) = match &t.result {
                    None => ("…", Color32::GRAY),
                    Some(Ok(_)) => ("✔", Color32::from_rgb(90, 190, 110)),
                    Some(Err(_)) => ("✖", Color32::LIGHT_RED),
                };
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(color, mark);
                    ui.label(RichText::new(&t.title).strong());
                    match &t.result {
                        Some(Ok(m)) => {
                            ui.label(m);
                        }
                        Some(Err(e)) => {
                            ui.colored_label(Color32::LIGHT_RED, e);
                        }
                        None => {
                            if let Some(l) = t.lines.last() {
                                ui.weak(l);
                            }
                        }
                    }
                });
                if t.result.is_some() && !t.lines.is_empty() {
                    ui.indent(ui.scope_id().with(&t.title), |ui| {
                        for l in t.lines.iter().rev().take(4).rev() {
                            ui.weak(l);
                        }
                    });
                }
            }
        });
    }
}
