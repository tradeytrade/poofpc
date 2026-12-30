//! Notepad: writes and edits text files of the session.

use crate::fsops::{self, FsError};
use crate::shell::{Machine, Style};
use crate::tasks::{Task, Tasks};
use crate::text_field;
use crate::text_view::TextView;
use crate::theme;
use crate::vpath::VPath;
use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::{
    self, Align, Color32, FontId, Id, Key, Layout, Modifiers, Rect, RichText, TextEdit, Ui, vec2,
};
use std::io::Read;
use std::path::Path;

/// Larger files are only shown: writing in them would not be fluent.
const EDITABLE: u64 = 512 << 10;
/// How much is shown of them.
const SHOWN: u64 = 1 << 20;
const BOM: &str = "\u{feff}";

/// How the text is written in the file. The editor itself only knows `\n`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Format {
    bom: bool,
    crlf: bool,
}

const NEW: Format = Format {
    bom: false,
    crlf: true,
};

#[derive(Debug, PartialEq, Eq)]
enum Loaded {
    Text {
        text: String,
        format: Format,
        /// The file mixes both kinds of line breaks, and saving will not.
        mixed: bool,
    },
    /// Why it can only be read, and what it says.
    ReadOnly(&'static str, String),
}

enum Bar {
    None,
    Find(String),
    /// The path typed for Save as. The flag tells that the file exists and may be replaced.
    SaveAs(String, bool),
    Open(String),
}

struct Saving {
    path: VPath,
    text: String,
    task: Task<Result<(), FsError>>,
}

pub struct Notepad {
    path: Option<VPath>,
    text: String,
    /// The text as the file has it.
    saved: String,
    format: Format,
    /// The file is known to exist, so saving may replace it.
    exists: bool,
    loading: Option<(VPath, Task<Result<Loaded, FsError>>)>,
    saving: Option<Saving>,
    /// For files that can only be read.
    view: Option<TextView>,
    bar: Bar,
    /// The place of the last match, in characters.
    found: Option<(usize, usize)>,
    note: (Style, String),
    wants_focus: bool,
}

/// What the app has to do.
#[derive(Default)]
pub struct Outcome {
    pub files_changed: bool,
}

fn read(root: &Path, path: &VPath) -> Result<Loaded, FsError> {
    let mut bytes = Vec::new();
    fsops::open(root, path)?
        .take(SHOWN + 1)
        .read_to_end(&mut bytes)?;
    if bytes.contains(&0) {
        return Err(FsError::Binary);
    }
    if bytes.len() as u64 > EDITABLE {
        let why = if bytes.len() as u64 > SHOWN {
            "Too large to edit. Only the first 1 MB is shown."
        } else {
            "Too large to edit."
        };
        bytes.truncate(SHOWN as usize);
        let text = String::from_utf8_lossy(&bytes).into_owned();
        return Ok(Loaded::ReadOnly(why, text));
    }
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) => {
            let why = "Not UTF-8, so saving it here would damage it.";
            let text = String::from_utf8_lossy(e.as_bytes()).into_owned();
            return Ok(Loaded::ReadOnly(why, text));
        }
    };
    let bom = text.starts_with(BOM);
    let raw = text.strip_prefix(BOM).unwrap_or(&text);
    let text = raw.replace("\r\n", "\n");
    let crlf = raw.contains("\r\n") || !raw.contains('\n');
    let format = Format { bom, crlf };
    Ok(Loaded::Text {
        mixed: crlf && text.replace('\n', "\r\n") != raw,
        text,
        format,
    })
}

fn write(
    root: &Path,
    path: &VPath,
    text: &str,
    format: Format,
    replace: bool,
) -> Result<(), FsError> {
    if !replace {
        // Fails if there is something already, also if it has appeared just now.
        drop(fsops::create_file(root, path)?);
    }
    let mut out = String::with_capacity(text.len() + text.len() / 16);
    if format.bom {
        out += BOM;
    }
    if format.crlf {
        out += &text.replace("\r\n", "\n").replace('\n', "\r\n");
    } else {
        out += text;
    }
    fsops::write(root, path, &out, false)
}

/// The next place of `needle` after `from`, or the last one before it, going around at the end.
/// Upper and lower case count as the same. Everything is counted in characters.
fn find(text: &str, needle: &str, from: usize, back: bool) -> Option<(usize, usize)> {
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let text: Vec<char> = text.chars().map(lower).collect();
    let needle: Vec<char> = needle.chars().map(lower).collect();
    if needle.is_empty() || needle.len() > text.len() {
        return None;
    }
    let fits = |i: &usize| text[*i..].starts_with(&needle);
    let ends = text.len() - needle.len() + 1;
    let from = from.min(ends);
    let start = if back {
        (0..from).rev().chain((from..ends).rev()).find(fits)
    } else {
        (from..ends).chain(0..from).find(fits)
    }?;
    Some((start, start + needle.len()))
}

impl Notepad {
    pub fn new(path: Option<VPath>, machine: &Machine, tasks: &Tasks) -> Self {
        let mut notepad = Self {
            path: None,
            text: String::new(),
            saved: String::new(),
            format: NEW,
            exists: false,
            loading: None,
            saving: None,
            view: None,
            bar: Bar::None,
            found: None,
            note: (Style::Dim, String::new()),
            wants_focus: true,
        };
        if let Some(path) = path {
            notepad.load(path, machine, tasks);
        }
        notepad
    }

    fn load(&mut self, path: VPath, machine: &Machine, tasks: &Tasks) {
        let (root, from) = (machine.root.clone(), path.clone());
        let task = tasks.start(move |_, emit| emit(read(&root, &from)));
        match task {
            Ok(task) => self.loading = Some((path.clone(), task)),
            Err(e) => self.note = (Style::Error, FsError::from(e).to_string()),
        }
        self.path = Some(path);
    }

    pub fn is_unsaved(&self) -> bool {
        self.text != self.saved
    }

    #[cfg(test)]
    pub fn text(&self) -> &str {
        &self.text
    }

    #[cfg(test)]
    pub fn found(&self) -> Option<(usize, usize)> {
        self.found
    }

    fn name(&self) -> &str {
        let name = self.path.as_ref().and_then(VPath::name);
        name.unwrap_or("untitled")
    }

    pub fn title(&self) -> String {
        let mark = if self.is_unsaved() { "* " } else { "" };
        format!("{mark}{}", self.name())
    }

    /// Takes in the results of background work.
    pub fn update(&mut self) -> Outcome {
        let mut outcome = Outcome::default();
        if let Some((path, task)) = &self.loading {
            let (mut results, done) = task.poll();
            let path = path.clone();
            if done {
                self.loading = None;
            }
            match results.pop() {
                Some(Ok(Loaded::Text {
                    text,
                    format,
                    mixed,
                })) => {
                    self.saved.clone_from(&text);
                    self.text = text;
                    self.format = format;
                    self.exists = true;
                    if mixed {
                        let note = "Mixed line breaks. Saving makes them all alike.";
                        self.note = (Style::Dim, note.to_owned());
                    }
                }
                Some(Ok(Loaded::ReadOnly(why, text))) => {
                    let mut view = TextView::new(usize::MAX);
                    for line in text.lines() {
                        view.push(Style::Normal, line);
                    }
                    self.view = Some(view);
                    self.note = (Style::Dim, why.to_owned());
                }
                Some(Err(FsError::NotFound)) => {
                    self.note = (Style::Dim, "New file".to_owned());
                }
                Some(Err(e)) => {
                    self.note = (Style::Error, format!("{path}: {e}"));
                    self.path = None;
                }
                None => {}
            }
        }
        if let Some(saving) = &self.saving {
            let result = saving.task.result();
            if let Some(result) = result
                && let Some(saving) = self.saving.take()
            {
                let result = result.unwrap_or(Err(FsError::Cancelled));
                outcome.files_changed = result.is_ok();
                self.finish_saving(saving, result);
            }
        }
        outcome
    }

    fn finish_saving(&mut self, saving: Saving, result: Result<(), FsError>) {
        match result {
            Ok(()) => {
                // Something may have been typed in the meantime. That is still unsaved.
                self.saved = saving.text;
                self.path = Some(saving.path);
                self.exists = true;
                self.bar = Bar::None;
                self.note = (Style::Dim, "Saved".to_owned());
                self.wants_focus = true;
            }
            Err(FsError::Exists) => {
                self.bar = Bar::SaveAs(saving.path.to_string(), true);
                let note = format!("{} already exists.", saving.path);
                self.note = (Style::Error, note);
            }
            Err(e) => self.note = (Style::Error, format!("Not saved. {e}")),
        }
    }

    fn save_to(&mut self, path: VPath, replace: bool, machine: &Machine, tasks: &Tasks) {
        if self.saving.is_some() || self.view.is_some() {
            return;
        }
        let (root, to) = (machine.root.clone(), path.clone());
        let (text, format) = (self.text.clone(), self.format);
        let copy = text.clone();
        let task = tasks.start(move |_, emit| emit(write(&root, &to, &copy, format, replace)));
        match task {
            Ok(task) => self.saving = Some(Saving { path, text, task }),
            Err(e) => self.note = (Style::Error, FsError::from(e).to_string()),
        }
    }

    fn save(&mut self, machine: &Machine, tasks: &Tasks) {
        match self.path.clone() {
            Some(path) => self.save_to(path, self.exists, machine, tasks),
            None => self.ask_where_to_save(),
        }
    }

    fn ask_where_to_save(&mut self) {
        let path = self.path.as_ref().map(VPath::to_string);
        self.bar = Bar::SaveAs(path.unwrap_or(r"C:\untitled.txt".to_owned()), false);
    }

    fn find_next(&mut self, back: bool) {
        let Bar::Find(needle) = &self.bar else { return };
        let from = match (self.found, back) {
            (Some((start, _)), false) => start + 1,
            (Some((start, _)), true) => start,
            (None, _) => 0,
        };
        self.found = find(&self.text, needle, from, back);
        let note = if self.found.is_none() && !needle.is_empty() {
            "Not found"
        } else {
            ""
        };
        self.note = (Style::Dim, note.to_owned());
    }

    /// Goes one step back or forward in what the text field remembers.
    fn step(&mut self, ctx: &egui::Context, id: Id, back: bool) {
        let Some(mut state) = TextEdit::load_state(ctx, id) else {
            return;
        };
        let now = (
            state.cursor.char_range().unwrap_or_default(),
            self.text.clone(),
        );
        let mut history = state.undoer();
        let other = if back {
            history.undo(&now)
        } else {
            history.redo(&now)
        };
        if let Some((cursor, text)) = other.cloned() {
            self.text = text;
            state.cursor.set_char_range(Some(cursor));
        }
        state.set_undoer(history);
        state.store(ctx, id);
        self.wants_focus = true;
    }

    /// Returns a file that the user wants to open.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        id: Id,
        active: bool,
        machine: &Machine,
        tasks: &Tasks,
    ) -> Option<VPath> {
        let editor = id.with("text");
        let editable = self.view.is_none() && self.loading.is_none();
        if active && !egui::Popup::is_any_open(ui.ctx()) {
            let pressed = |modifiers, key| ui.input_mut(|i| i.consume_key(modifiers, key));
            // The longer shortcut first, because the other one would match it too.
            if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::S) && editable {
                self.ask_where_to_save();
            } else if pressed(Modifiers::COMMAND, Key::S) && editable {
                self.save(machine, tasks);
            }
            if pressed(Modifiers::COMMAND, Key::O) {
                self.bar = Bar::Open(r"C:\".to_owned());
            }
            if pressed(Modifiers::COMMAND, Key::F) && editable {
                self.bar = Bar::Find(text_field::selected_text(ui.ctx(), editor, &self.text));
                self.found = None;
            }
            if pressed(Modifiers::SHIFT, Key::F3) {
                self.find_next(true);
            } else if pressed(Modifiers::NONE, Key::F3) {
                self.find_next(false);
            }
            if !matches!(self.bar, Bar::None) && pressed(Modifiers::NONE, Key::Escape) {
                self.close_bar();
            }
        }
        self.show_buttons(ui, editor, editable, machine, tasks);
        let open = self.show_bar(ui, id, machine, tasks);
        egui::Panel::bottom(id.with("status"))
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(0, 4)))
            .show(ui, |ui| self.show_status(ui));
        if let Some(view) = &mut self.view {
            if active && view.has_selection() && ui.input(|i| i.events.contains(&egui::Event::Copy))
            {
                ui.ctx().copy_text(view.selected_text());
            }
            view.show(ui, |_| {}, |_| {});
        } else if self.loading.is_some() {
            ui.weak("Opening…");
        } else {
            self.show_editor(ui, editor, active);
        }
        open
    }

    fn close_bar(&mut self) {
        self.bar = Bar::None;
        self.found = None;
        self.wants_focus = true;
    }

    fn show_buttons(
        &mut self,
        ui: &mut Ui,
        editor: Id,
        editable: bool,
        machine: &Machine,
        tasks: &Tasks,
    ) {
        ui.horizontal(|ui| {
            if ui.button("Open").clicked() {
                self.bar = Bar::Open(r"C:\".to_owned());
            }
            ui.add_enabled_ui(editable && self.saving.is_none(), |ui| {
                if ui.button("Save").clicked() {
                    self.save(machine, tasks);
                }
                if ui.button("Save as").clicked() {
                    self.ask_where_to_save();
                }
                if ui.button("Find").clicked() {
                    self.bar = Bar::Find(String::new());
                    self.found = None;
                }
                if ui.button("Undo").clicked() {
                    self.step(ui.ctx(), editor, true);
                }
                if ui.button("Redo").clicked() {
                    self.step(ui.ctx(), editor, false);
                }
            });
        });
    }

    fn show_bar(&mut self, ui: &mut Ui, id: Id, machine: &Machine, tasks: &Tasks) -> Option<VPath> {
        let (label, action) = match &self.bar {
            Bar::None => return None,
            Bar::Find(_) => ("Find:", "Next"),
            Bar::Open(_) => ("Open:", "Open"),
            Bar::SaveAs(_, false) => ("Save as:", "Save"),
            Bar::SaveAs(_, true) => ("Save as:", "Replace"),
        };
        let field = id.with(label);
        let (mut confirmed, mut previous, mut closed) = (false, false, false);
        ui.horizontal(|ui| {
            ui.label(label);
            let text = match &mut self.bar {
                Bar::Find(text) | Bar::Open(text) | Bar::SaveAs(text, _) => text,
                Bar::None => return,
            };
            let is_new = ui.ctx().read_response(field).is_none();
            let response = text_field::show(ui, field, text, |ui, edit| {
                let edit = edit.char_limit(1000).desired_width(240.0);
                ui.add(edit.margin(vec2(8.0, 5.0)))
            });
            if is_new {
                response.request_focus();
                text_field::move_to_end(ui.ctx(), field, text);
            }
            let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if response.changed() {
                self.found = None;
                self.note.1.clear();
                if let Bar::SaveAs(_, replace) = &mut self.bar {
                    *replace = false;
                }
            }
            let button = ui.button(action);
            // Replacing a file takes a click, so that a second Enter cannot do it by accident.
            let replaces = matches!(self.bar, Bar::SaveAs(_, true));
            confirmed = button.clicked() || enter && !replaces;
            if let Bar::Find(_) = self.bar {
                previous = ui.button("Previous").clicked();
                if enter {
                    response.request_focus();
                }
            }
            closed = ui.button("Close").clicked();
        });
        if closed {
            self.close_bar();
            return None;
        }
        if previous {
            self.find_next(true);
        }
        if !confirmed {
            return None;
        }
        let typed = match &self.bar {
            Bar::Find(_) => {
                self.find_next(false);
                return None;
            }
            Bar::Open(typed) | Bar::SaveAs(typed, _) => typed.trim().to_owned(),
            Bar::None => return None,
        };
        let path = match VPath::default().join(&typed) {
            Ok(path) if !path.is_root() => path,
            Ok(_) => {
                self.note = (Style::Error, "Write the name of a file.".to_owned());
                return None;
            }
            Err(e) => {
                self.note = (Style::Error, e.to_string());
                return None;
            }
        };
        match self.bar {
            Bar::SaveAs(_, replace) => {
                // The file that is open may always be replaced by its own new text.
                let own = self.exists && self.path.as_ref().is_some_and(|p| p.same_as(&path));
                self.save_to(path, replace || own, machine, tasks);
                None
            }
            _ => {
                self.close_bar();
                let blank = self.path.is_none() && self.text.is_empty() && self.view.is_none();
                if blank {
                    self.load(path, machine, tasks);
                    return None;
                }
                Some(path)
            }
        }
    }

    fn show_status(&self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (style, note) = &self.note;
            let color = if *style == Style::Error {
                theme::WARM
            } else {
                theme::DIM
            };
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let format = match self.format {
                    _ if self.view.is_some() => "Read-only",
                    Format { crlf: true, .. } => "UTF-8   CRLF",
                    Format { crlf: false, .. } => "UTF-8   LF",
                };
                ui.label(RichText::new(format).size(12.0).color(theme::DIM));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let path = self.path.as_ref().map(VPath::to_string).unwrap_or_default();
                    let text = if note.is_empty() { &path } else { note };
                    ui.add(
                        egui::Label::new(RichText::new(text).size(12.0).color(color)).truncate(),
                    );
                });
            });
        });
    }

    fn show_editor(&mut self, ui: &mut Ui, id: Id, active: bool) {
        let free = active && ui.memory(|m| m.focused().is_none());
        if std::mem::take(&mut self.wants_focus) || free && matches!(self.bar, Bar::None) {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let height = ui.available_height();
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                let mut shown = None;
                text_field::with_menu(ui, id, &mut self.text, |ui, text| {
                    let output = TextEdit::multiline(text)
                        .id(id)
                        .font(FontId::monospace(theme::MONO_SIZE))
                        .frame(egui::Frame::NONE)
                        .lock_focus(true)
                        .char_limit(2 * EDITABLE as usize)
                        .desired_width(f32::INFINITY)
                        .min_size(vec2(0.0, height - 8.0))
                        .show(ui);
                    let response = output.response.response.clone();
                    shown = Some((output.galley, output.galley_pos));
                    response
                });
                let (Some((start, end)), Some((galley, at))) = (self.found, shown) else {
                    return;
                };
                let place = |index| galley.pos_from_cursor(CCursor::new(index));
                let (from, to) = (place(start), place(end));
                let right = if from.top() == to.top() {
                    to.left()
                } else {
                    galley.rect.right()
                };
                let mark = Rect::from_min_max(from.min, egui::pos2(right, from.bottom()));
                let mark = mark.translate(at.to_vec2());
                let accent = theme::accent();
                let glow = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 90);
                ui.painter().rect_filled(mark, 2, glow);
                let cursor = CCursorRange::two(CCursor::new(start), CCursor::new(end));
                let known = TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range());
                if known != Some(cursor) {
                    text_field::select(ui.ctx(), id, cursor);
                    ui.scroll_to_rect(mark.expand(40.0), None);
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn root() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        (tmp, root)
    }

    fn v(path: &str) -> VPath {
        VPath::default().join(path).unwrap()
    }

    #[test]
    fn saving_without_changes_gives_the_same_bytes() {
        let (_tmp, root) = root();
        for content in [
            "",
            "one",
            "ñandú\r\n\r\ndos\r\n",
            "unix\nlines\n",
            "\u{feff}with bom\r\n",
            "\u{feff}",
            "tab\there\u{b}",
        ] {
            fs::write(root.join("a.txt"), content).unwrap();
            let Loaded::Text {
                text,
                format,
                mixed,
            } = read(&root, &v("a.txt")).unwrap()
            else {
                panic!("{content:?} cannot be edited");
            };
            assert!(!mixed && !text.contains('\r'), "{content:?}");
            write(&root, &v("a.txt"), &text, format, true).unwrap();
            let after = fs::read(root.join("a.txt")).unwrap();
            assert_eq!(after, content.as_bytes(), "{content:?}");
        }
        fs::write(root.join("m.txt"), "a\r\nb\nc").unwrap();
        let mixed = read(&root, &v("m.txt")).unwrap();
        assert!(matches!(mixed, Loaded::Text { mixed: true, .. }));
    }

    #[test]
    fn files_that_would_be_damaged_can_only_be_read() {
        let (_tmp, root) = root();
        fs::write(root.join("latin.txt"), b"a\xf1o").unwrap();
        fs::write(root.join("large.txt"), "x".repeat(EDITABLE as usize + 1)).unwrap();
        for name in ["latin.txt", "large.txt"] {
            let loaded = read(&root, &v(name)).unwrap();
            assert!(matches!(loaded, Loaded::ReadOnly(..)), "{name}");
        }
        fs::write(root.join("huge.txt"), "x".repeat(SHOWN as usize * 3)).unwrap();
        let Ok(Loaded::ReadOnly(why, text)) = read(&root, &v("huge.txt")) else {
            panic!("it could be edited");
        };
        assert!(why.contains("first 1 MB") && text.len() as u64 == SHOWN);
        fs::write(root.join("image.png"), b"\x89PNG\0").unwrap();
        assert!(matches!(read(&root, &v("image.png")), Err(FsError::Binary)));
    }

    #[test]
    fn a_file_is_only_replaced_on_purpose_and_never_outside_the_session() {
        let (tmp, root) = root();
        fs::write(root.join("mine.txt"), "mine").unwrap();
        let got = write(&root, &v("mine.txt"), "new", NEW, false);
        assert!(matches!(got, Err(FsError::Exists)));
        assert_eq!(fs::read(root.join("mine.txt")).unwrap(), b"mine");
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("canary.txt"), "alive").unwrap();
        junction::create(outside.path(), tmp.path().join("jump")).unwrap();
        for replace in [false, true] {
            assert!(write(&root, &v(r"jump\canary.txt"), "x", NEW, replace).is_err());
            assert!(write(&root, &v(r"jump\new.txt"), "x", NEW, replace).is_err());
            assert!(write(&root, &v(r".git\config"), "x", NEW, replace).is_err());
        }
        assert!(read(&root, &v(r"jump\canary.txt")).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
        assert_eq!(
            fs::read(outside.path().join("canary.txt")).unwrap(),
            b"alive"
        );
    }

    #[test]
    fn finding_goes_around_and_ignores_case() {
        let text = "Ñu one ñu\nÑU";
        assert_eq!(find(text, "ñu", 0, false), Some((0, 2)));
        assert_eq!(find(text, "ñu", 1, false), Some((7, 9)));
        assert_eq!(find(text, "ñu", 11, false), Some((0, 2)));
        assert_eq!(find(text, "ñu", 0, true), Some((10, 12)));
        assert_eq!(find(text, "ñu", 7, true), Some((0, 2)));
        assert_eq!(find(text, "zzz", 0, false), None);
        assert_eq!(find(text, "", 0, false), None);
        assert_eq!(find("a", "aa", 5, true), None);
    }
}
