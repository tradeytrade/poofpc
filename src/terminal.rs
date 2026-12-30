//! The terminal window.

use crate::command_line;
use crate::git::Progress;
use crate::job::Job;
use crate::network::PC_NAME;
use crate::processes::{Kind, Process, new_id};
use crate::shell::{self, Env, Event, Machine, More, Request, Shell, Style};
use crate::tasks::{Task, Tasks};
use crate::text_field;
use crate::text_view::TextView;
use crate::theme;
use crate::vpath::VPath;
use eframe::egui::{self, EventFilter, FontId, Id, Key, Modifiers, RichText, Ui};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::SyncSender;

const SCROLLBACK: usize = 10_000;
const LONGEST_HISTORY: usize = 1_000;

/// The command that is running.
struct Running {
    id: u32,
    line: String,
    task: Task<Event>,
}

pub struct Terminal {
    view: TextView,
    cwd: VPath,
    input: String,
    history: Vec<String>,
    variables: BTreeMap<String, String>,
    title: Option<String>,
    /// Background and text, chosen with `color`.
    colors: Option<(u8, u8)>,
    /// Which history entry is shown, if any.
    recalled: Option<usize>,
    running: Option<Running>,
    progress: Option<Progress>,
    /// `more` waits for a key. The number says how many lines are left.
    more: Option<(usize, SyncSender<More>)>,
    /// The pages that the running command offers, each with its own process number.
    servers: Vec<(u32, String)>,
    completing: Option<Task<Vec<String>>>,
    /// The offered completions and which one is in the input.
    offers: Option<(Vec<String>, usize)>,
    /// The input was replaced, so the cursor belongs at its end.
    replaced: bool,
}

/// What the app has to do after a terminal has made progress.
#[derive(Default)]
pub struct Outcome {
    pub files_changed: bool,
    pub exit: bool,
    /// A page to show in the browser.
    pub page: Option<String>,
    pub requests: Vec<Request>,
}

impl Terminal {
    pub fn new() -> Self {
        let mut view = TextView::new(SCROLLBACK);
        view.push(
            Style::Dim,
            "PoofPC terminal. Type help to see the commands.",
        );
        Self {
            view,
            cwd: VPath::default(),
            input: String::new(),
            history: Vec::new(),
            variables: BTreeMap::new(),
            title: None,
            colors: None,
            recalled: None,
            running: None,
            progress: None,
            more: None,
            servers: Vec::new(),
            completing: None,
            offers: None,
            replaced: false,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.running.is_some()
    }

    pub fn cancel(&self) {
        if let Some(running) = &self.running {
            running.task.job.cancel();
        }
    }

    pub fn title(&self) -> &str {
        self.title.as_deref().unwrap_or("Terminal")
    }

    pub fn servers(&self) -> impl Iterator<Item = &str> {
        self.servers.iter().map(|(_, address)| address.as_str())
    }

    /// The running command and its servers.
    pub fn processes(&self) -> Vec<Process> {
        let Some(running) = &self.running else {
            return Vec::new();
        };
        let name = running.line.split_whitespace().next().unwrap_or_default();
        let mut command = Process::new(running.id, Kind::Command, name, &running.line);
        command.job = Arc::downgrade(&running.task.job);
        let servers = self.servers.iter();
        let servers =
            servers.map(|(id, address)| Process::new(*id, Kind::Server, "server", address));
        std::iter::once(command).chain(servers).collect()
    }

    fn prompt(&self, machine: &Machine) -> String {
        format!("{}@{PC_NAME} {}>", machine.user, self.cwd)
    }

    #[cfg(test)]
    pub fn input(&self) -> &str {
        &self.input
    }

    #[cfg(feature = "dev")]
    pub fn progress(&self) -> Option<&Progress> {
        self.progress.as_ref()
    }

    /// Runs a line as if the user had typed it.
    pub fn submit(&mut self, line: String, machine: &Machine, tasks: &Tasks) {
        self.view
            .push(Style::Input, &format!("{} {line}", self.prompt(machine)));
        self.view.scroll_to_end = true;
        self.recalled = None;
        self.offers = None;
        if line.trim().is_empty() {
            return;
        }
        if self.history.last() != Some(&line) {
            self.history.push(line.clone());
            if self.history.len() > LONGEST_HISTORY {
                self.history.remove(0);
            }
        }
        let machine = machine.clone();
        let cwd = self.cwd.clone();
        let env = Env {
            history: self.history.clone(),
            variables: self.variables.clone(),
            rows: Some(self.view.visible_rows),
        };
        let typed = line.clone();
        let started = tasks.start(move |job: &Job, emit| {
            Shell::new(&machine, job, cwd, env, emit).run(&line);
        });
        match started {
            Ok(task) => {
                self.running = Some(Running {
                    id: new_id(),
                    line: typed.trim().to_owned(),
                    task,
                });
            }
            Err(e) => self.view.push(Style::Error, &e.to_string()),
        }
    }

    /// Takes in the results of background work.
    pub fn update(&mut self) -> Outcome {
        let mut outcome = Outcome::default();
        if let Some(running) = &self.running {
            let (events, done) = running.task.poll();
            for event in events {
                match event {
                    Event::Line(style, text) => self.view.push(style, &text),
                    Event::Clear => self.view.clear(),
                    Event::Folder(folder) => self.cwd = folder,
                    Event::Progress(p) => self.progress = Some(p),
                    Event::Server(address) => {
                        // Only the first one opens by itself.
                        if self.servers.is_empty() {
                            outcome.page = Some(address.clone());
                        }
                        self.servers.push((new_id(), address));
                    }
                    Event::Exit => outcome.exit = true,
                    Event::Variable(name, Some(value)) => {
                        self.variables.insert(name, value);
                    }
                    Event::Variable(name, None) => {
                        self.variables.remove(&name);
                    }
                    Event::ForgetHistory => self.history.clear(),
                    Event::Title(title) => self.title = title,
                    Event::Colors(colors) => {
                        self.colors = colors;
                        let text = colors.map(|c| theme::PALETTE[usize::from(c.1 % 16)]);
                        self.view.color = text;
                    }
                    Event::More(left, reply) => {
                        self.more = Some((left, reply));
                        self.view.scroll_to_end = true;
                    }
                    Event::Ask(request) => outcome.requests.push(request),
                }
            }
            if done {
                self.running = None;
                self.more = None;
                self.progress = None;
                self.servers.clear();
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
                self.replaced = true;
            }
        }
        outcome
    }

    pub fn show(&mut self, ui: &mut Ui, id: Id, active: bool, machine: &Machine, tasks: &Tasks) {
        if let Some((back, _)) = self.colors {
            let color = theme::PALETTE[usize::from(back % 16)];
            ui.painter()
                .rect_filled(ui.max_rect().expand(6.0), 6, color);
        }
        if self.is_busy() {
            self.show_progress(ui, active);
        }
        let input_id = id.with("input");
        if active {
            self.handle_copy(ui, input_id, machine);
        }
        let mut submitted = false;
        let mut view = std::mem::replace(&mut self.view, TextView::new(0));
        let busy = self.is_busy();
        let had_selection = view.has_selection();
        let mut paste = false;
        let menu = |ui: &mut Ui| {
            let button = egui::Button::new("Paste");
            if ui.add_enabled(!busy, button).clicked() {
                paste = true;
                ui.close();
            }
        };
        view.show(ui, menu, |ui| {
            if !busy {
                submitted = self.show_input(ui, input_id, active, machine, tasks);
            }
        });
        if paste {
            ui.memory_mut(|m| m.request_focus(input_id));
            text_field::request_paste(ui.ctx());
        }
        // Only the latest selection counts: the one in the output or the one in the input.
        if view.has_selection() && self.has_selected_input(ui, input_id) {
            if had_selection {
                view.clear_selection();
            } else {
                text_field::move_to_end(ui.ctx(), input_id, &self.input);
            }
        }
        self.view = view;
        if submitted {
            let line = std::mem::take(&mut self.input);
            self.submit(line, machine, tasks);
        }
    }

    /// The key that `more` waits for.
    fn page_key(&mut self, ui: &mut Ui, active: bool) {
        if active && ui.memory(|m| m.focused().is_none()) {
            let keys = [
                (Key::Space, More::Page),
                (Key::Enter, More::Line),
                (Key::Q, More::Quit),
                (Key::Escape, More::Quit),
            ];
            let pressed = keys
                .iter()
                .find(|(key, _)| ui.input_mut(|i| i.consume_key(Modifiers::NONE, *key)));
            if let Some((_, answer)) = pressed
                && let Some((_, reply)) = self.more.take()
            {
                let _ = reply.try_send(*answer);
            }
        }
    }

    fn show_progress(&mut self, ui: &mut Ui, active: bool) {
        self.page_key(ui, active);
        egui::Panel::bottom(ui.scope_id().with("progress"))
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(0, 6)))
            .show(ui, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Cancel").clicked() {
                        self.cancel();
                    }
                    let waiting = self.more.as_ref().map(|(left, _)| {
                        format!("{left} more lines. Space: next page   Enter: next line   Q: end")
                    });
                    match &self.progress {
                        _ if waiting.is_some() => {
                            let left = egui::Layout::left_to_right(egui::Align::Center);
                            ui.with_layout(left, |ui| ui.weak(waiting.unwrap_or_default()));
                        }
                        Some(p) => {
                            let bar = egui::ProgressBar::new(f32::from(p.percent) / 100.0)
                                .fill(theme::selection())
                                .text(RichText::new(&p.label).size(12.0));
                            ui.add(bar);
                        }
                        None => {
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.weak("Working…");
                                },
                            );
                        }
                    }
                });
            });
    }

    /// Ctrl+C copies the selected output. Without a selection it cancels the running command.
    fn handle_copy(&mut self, ui: &Ui, input_id: Id, machine: &Machine) {
        if !ui.input(|i| i.events.contains(&egui::Event::Copy)) {
            return;
        }
        if self.view.has_selection() {
            ui.ctx().copy_text(self.view.selected_text());
        } else if self.is_busy() {
            self.cancel();
        } else if !self.has_selected_input(ui, input_id) {
            self.view.push(
                Style::Input,
                &format!("{} {}^C", self.prompt(machine), self.input),
            );
            self.input.clear();
        }
    }

    fn has_selected_input(&self, ui: &Ui, input_id: Id) -> bool {
        !text_field::selected_text(ui.ctx(), input_id, &self.input).is_empty()
    }

    fn show_input(
        &mut self,
        ui: &mut Ui,
        id: Id,
        active: bool,
        machine: &Machine,
        tasks: &Tasks,
    ) -> bool {
        let mut submitted = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let font = FontId::monospace(theme::MONO_SIZE);
            let prompt = RichText::new(format!("{} ", self.prompt(machine))).font(font.clone());
            ui.label(prompt.color(theme::accent()));

            // Typing and pasting always work in the front terminal, wherever it was last clicked.
            if active && ui.memory(|m| m.focused().is_none()) {
                ui.memory_mut(|m| m.request_focus(id));
            }
            let listening = ui.memory(|m| m.has_focus(id)) && !egui::Popup::is_any_open(ui.ctx());
            let pressed = |key| listening && ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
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
            if std::mem::take(&mut self.replaced) || self.input != before {
                text_field::move_to_end(ui.ctx(), id, &self.input);
            }
            let paste = Modifiers::COMMAND | Modifiers::SHIFT;
            if listening && ui.input_mut(|i| i.consume_key(paste, Key::V)) {
                text_field::request_paste(ui.ctx());
            }
            let response = text_field::show(ui, id, &mut self.input, |ui, edit| {
                let edit = edit
                    .font(font)
                    .char_limit(command_line::LONGEST)
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .desired_width(f32::INFINITY)
                    .event_filter(EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    });
                ui.add(edit)
            });
            if response.changed() {
                self.offers = None;
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                submitted = true;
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
    fn a_terminal_remembers_its_variables_title_and_colors_until_it_is_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let machine = Machine::new(std::fs::canonicalize(tmp.path()).unwrap(), None);
        let tasks = Tasks::new(egui::Context::default());
        let mut t = Terminal::new();
        let run = |t: &mut Terminal, line: &str| {
            t.submit(line.to_owned(), &machine, &tasks);
            let mut requests = Vec::new();
            while t.is_busy() {
                requests.extend(t.update().requests);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            requests
        };
        run(&mut t, "set NAME=ñ");
        run(&mut t, "title Window %NAME%");
        run(&mut t, "color 1f");
        assert_eq!((t.title(), t.colors), ("Window ñ", Some((1, 15))));
        assert_eq!(run(&mut t, "restart"), [Request::Restart]);
        run(&mut t, "history /c");
        assert!(t.history.is_empty());
        assert_eq!(
            (Terminal::new().title(), Terminal::new().colors),
            ("Terminal", None)
        );
        assert!(t.processes().is_empty());
    }

    #[test]
    fn history_moves_both_ways_and_ends_with_an_empty_line() {
        let mut t = Terminal::new();
        t.history = vec!["one".into(), "two".into()];
        let mut step = |by| {
            t.recall(by);
            t.input.clone()
        };
        assert_eq!([step(-1), step(-1), step(-1)], ["two", "one", "one"]);
        assert_eq!([step(1), step(1), step(1)], ["two", "", ""]);
    }
}
