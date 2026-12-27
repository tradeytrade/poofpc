//! The terminal window.

use crate::git::Progress;
use crate::lang::Lang;
use crate::shell::{self, Event, Machine, Shell, Style};
use crate::tasks::{Task, Tasks};
use crate::text_view::TextView;
use crate::theme;
use crate::vpath::VPath;
use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::{self, EventFilter, FontId, Id, Key, Modifiers, RichText, TextEdit, Ui};

const SCROLLBACK: usize = 10_000;

pub struct Terminal {
    view: TextView,
    cwd: VPath,
    input: String,
    history: Vec<String>,
    /// Which history entry is shown, if any.
    recalled: Option<usize>,
    task: Option<Task<Event>>,
    progress: Option<Progress>,
    completing: Option<Task<Vec<String>>>,
    /// The offered completions and which one is in the input.
    offers: Option<(Vec<String>, usize)>,
    pub wants_focus: bool,
}

/// What the app has to do after a terminal has made progress.
#[derive(Default)]
pub struct Outcome {
    pub files_changed: bool,
    pub exit: bool,
}

impl Terminal {
    pub fn new(lang: Lang) -> Self {
        let mut view = TextView::new(SCROLLBACK);
        view.push(
            Style::Dim,
            lang.t(
                "PoofPC terminal. Type help to see the commands.",
                "Terminal de PoofPC. Escribe help para ver los comandos.",
            ),
        );
        Self {
            view,
            cwd: VPath::default(),
            input: String::new(),
            history: Vec::new(),
            recalled: None,
            task: None,
            progress: None,
            completing: None,
            offers: None,
            wants_focus: true,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.task.is_some()
    }

    pub fn cancel(&self) {
        if let Some(task) = &self.task {
            task.job.cancel();
        }
    }

    #[cfg(feature = "dev")]
    pub fn progress(&self) -> Option<&Progress> {
        self.progress.as_ref()
    }

    /// Runs a line as if the user had typed it.
    pub fn submit(&mut self, line: String, machine: &Machine, lang: Lang, tasks: &Tasks) {
        self.view
            .push(Style::Input, &format!("{}> {line}", self.cwd));
        self.view.scroll_to_end = true;
        self.recalled = None;
        self.offers = None;
        if line.trim().is_empty() {
            return;
        }
        if self.history.last() != Some(&line) {
            self.history.push(line.clone());
        }
        let machine = machine.clone();
        let cwd = self.cwd.clone();
        let started = tasks.start(move |job, emit| {
            Shell {
                machine: &machine,
                lang,
                job,
                cwd,
                emit,
            }
            .run(&line);
        });
        match started {
            Ok(task) => self.task = Some(task),
            Err(e) => self.view.push(Style::Error, &e.to_string()),
        }
    }

    /// Takes in the results of background work.
    pub fn update(&mut self) -> Outcome {
        let mut outcome = Outcome::default();
        if let Some(task) = &self.task {
            let (events, done) = task.poll();
            for event in events {
                match event {
                    Event::Line(style, text) => self.view.push(style, &text),
                    Event::Clear => self.view.clear(),
                    Event::Folder(folder) => self.cwd = folder,
                    Event::Progress(p) => self.progress = Some(p),
                    Event::Exit => outcome.exit = true,
                }
            }
            if done {
                self.task = None;
                self.progress = None;
                self.wants_focus = true;
                self.view.scroll_to_end = true;
                outcome.files_changed = true;
            }
        }
        if let Some(task) = &self.completing {
            let (mut offers, done) = task.poll();
            if done {
                self.completing = None;
            }
            if let Some(offers) = offers.pop()
                && let Some(first) = offers.first()
            {
                self.input.clone_from(first);
                self.offers = Some((offers, 0));
                self.wants_focus = true;
            }
        }
        outcome
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        id: Id,
        active: bool,
        machine: &Machine,
        lang: Lang,
        tasks: &Tasks,
    ) {
        if self.is_busy() {
            self.show_progress(ui, lang);
        }
        let input_id = id.with("input");
        if active {
            self.handle_copy(ui, input_id);
        }
        let mut submitted = false;
        let mut view = std::mem::replace(&mut self.view, TextView::new(0));
        view.show(ui, lang, |ui| {
            if !self.is_busy() {
                submitted = self.show_input(ui, input_id, machine, tasks);
            }
        });
        self.view = view;
        if submitted {
            let line = std::mem::take(&mut self.input);
            self.submit(line, machine, lang, tasks);
        }
    }

    fn show_progress(&mut self, ui: &mut Ui, lang: Lang) {
        egui::Panel::bottom(ui.scope_id().with("progress"))
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(0, 6)))
            .show(ui, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(lang.t("Cancel", "Cancelar")).clicked() {
                        self.cancel();
                    }
                    match &self.progress {
                        Some(p) => {
                            let bar = egui::ProgressBar::new(f32::from(p.percent) / 100.0)
                                .fill(theme::SELECTION)
                                .text(RichText::new(&p.label).size(12.0));
                            ui.add(bar);
                        }
                        None => {
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.weak(lang.t("Working…", "Trabajando…"));
                                },
                            );
                        }
                    }
                });
            });
    }

    /// Ctrl+C copies the selected output. Without a selection it cancels the running command.
    fn handle_copy(&mut self, ui: &Ui, input_id: Id) {
        if !ui.input(|i| i.events.contains(&egui::Event::Copy)) {
            return;
        }
        let selected_in_input = TextEdit::load_state(ui.ctx(), input_id)
            .and_then(|s| s.cursor.char_range())
            .is_some_and(|r| !r.is_empty());
        if self.view.has_selection() {
            ui.ctx().copy_text(self.view.selected_text());
        } else if self.is_busy() {
            self.cancel();
        } else if !selected_in_input {
            self.view
                .push(Style::Input, &format!("{}> {}^C", self.cwd, self.input));
            self.input.clear();
        }
    }

    fn show_input(&mut self, ui: &mut Ui, id: Id, machine: &Machine, tasks: &Tasks) -> bool {
        let mut submitted = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let font = FontId::monospace(theme::MONO_SIZE);
            let prompt = RichText::new(format!("{}> ", self.cwd)).font(font.clone());
            ui.label(prompt.color(theme::MINT));

            let focused = ui.memory(|m| m.has_focus(id));
            let pressed = |key| focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
            let before = self.input.clone();
            if pressed(Key::Tab) {
                self.complete(machine, tasks);
            }
            if pressed(Key::ArrowUp) {
                self.recall(-1);
            }
            if pressed(Key::ArrowDown) {
                self.recall(1);
            }
            if pressed(Key::Escape) {
                self.input.clear();
            }
            if self.input != before || self.wants_focus {
                let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                let end = CCursor::new(self.input.chars().count());
                state.cursor.set_char_range(Some(CCursorRange::one(end)));
                state.store(ui.ctx(), id);
            }
            let edit = TextEdit::singleline(&mut self.input)
                .id(id)
                .font(font)
                .frame(egui::Frame::NONE)
                .margin(egui::Margin::ZERO)
                .desired_width(f32::INFINITY)
                .event_filter(EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                });
            let response = ui.add(edit);
            if response.changed() {
                self.offers = None;
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                submitted = true;
            }
            if std::mem::take(&mut self.wants_focus) {
                response.request_focus();
            }
        });
        submitted
    }

    fn recall(&mut self, step: isize) {
        let current = self.recalled.unwrap_or(self.history.len());
        let next = current.saturating_add_signed(step).min(self.history.len());
        self.recalled = Some(next);
        self.input = self.history.get(next).cloned().unwrap_or_default();
        self.offers = None;
    }

    /// The first Tab looks up completions in the background; the next ones cycle through them.
    fn complete(&mut self, machine: &Machine, tasks: &Tasks) {
        if let Some((offers, shown)) = &mut self.offers {
            *shown = (*shown + 1) % offers.len();
            self.input.clone_from(&offers[*shown]);
            return;
        }
        let (root, cwd, line) = (machine.root.clone(), self.cwd.clone(), self.input.clone());
        self.completing = tasks
            .start(move |_, emit| emit(shell::completions(&root, &cwd, &line)))
            .ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_moves_both_ways_and_ends_with_an_empty_line() {
        let mut t = Terminal::new(Lang::En);
        t.history = vec!["one".into(), "two".into()];
        let mut step = |by| {
            t.recall(by);
            t.input.clone()
        };
        assert_eq!([step(-1), step(-1), step(-1)], ["two", "one", "one"]);
        assert_eq!([step(1), step(1), step(1)], ["two", "", ""]);
    }
}
