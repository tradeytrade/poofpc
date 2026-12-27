//! The file explorer window. Folders are read, sorted and changed on background threads only.

use crate::fsops::{self, Delete, Entry, FsError, SortBy};
use crate::lang::Lang;
use crate::shell::{self, Machine};
use crate::tasks::{Task, Tasks};
use crate::text_field;
use crate::theme::{self, Glyph, Icon};
use crate::vpath::VPath;
use crate::{clock, vpath};
use eframe::egui::{self, Align2, FontId, Key, Modifiers, Rect, Sense, Ui, pos2, vec2};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

const ROW: f32 = 28.0;
const MAX_CACHED: usize = 32;

/// Files waiting to be pasted. Shared by all explorer windows.
pub struct Clipboard {
    items: Vec<VPath>,
    pub cut: bool,
}

/// What an explorer window needs from the app.
pub struct Context<'a> {
    pub machine: &'a Machine,
    pub lang: Lang,
    pub tasks: &'a Tasks,
    pub clipboard: &'a mut Option<Clipboard>,
    /// Grows whenever files may have changed, which makes cached folders stale.
    pub version: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Order {
    by: SortBy,
    descending: bool,
}

#[derive(Clone)]
struct Listing {
    entries: Arc<Vec<Entry>>,
    order: Order,
    version: u64,
}

struct Loaded {
    folder: VPath,
    order: Order,
    version: u64,
    result: Result<Vec<Entry>, FsError>,
}

pub struct Explorer {
    folder: VPath,
    back: Vec<VPath>,
    address: String,
    order: Order,
    cache: HashMap<VPath, Listing>,
    loading: Option<Task<Loaded>>,
    /// May report a folder it created, which then asks for its name.
    working: Option<Task<Result<Option<VPath>, FsError>>>,
    error: Option<String>,
    selected: HashSet<String>,
    /// Where a Shift+click range starts.
    anchor: usize,
    renaming: Option<Renaming>,
    confirming: Option<Vec<String>>,
    /// Scroll so that this row is visible.
    reveal: Option<usize>,
}

struct Renaming {
    old: String,
    new: String,
    /// A folder that was just created. Its whole name starts out selected.
    created: bool,
}

#[derive(Default)]
pub struct Outcome {
    pub files_changed: bool,
}

/// Things chosen while drawing, done once drawing is over.
enum Action {
    Open(VPath),
    OpenText(VPath),
    Back,
    NewFolder,
    Copy { cut: bool },
    Paste,
    AskDelete,
    StartRename,
    Refresh,
}

impl Explorer {
    pub fn new() -> Self {
        let folder = VPath::default();
        Self {
            address: folder.to_string(),
            folder,
            back: Vec::new(),
            order: Order {
                by: SortBy::Name,
                descending: false,
            },
            cache: HashMap::new(),
            loading: None,
            working: None,
            error: None,
            selected: HashSet::new(),
            anchor: 0,
            renaming: None,
            confirming: None,
            reveal: None,
        }
    }

    pub fn folder(&self) -> &VPath {
        &self.folder
    }

    #[cfg(test)]
    pub fn address(&self) -> &str {
        &self.address
    }

    /// The name being typed, or nothing.
    #[cfg(test)]
    pub fn new_name(&self) -> &str {
        self.renaming.as_ref().map_or("", |r| &r.new)
    }

    #[cfg(feature = "dev")]
    pub fn listed(&self) -> usize {
        self.cache.get(&self.folder).map_or(0, |l| l.entries.len())
    }

    #[cfg(feature = "dev")]
    pub fn scroll_to_row(&mut self, row: usize) {
        self.reveal = Some(row);
    }

    /// Takes in the results of background work.
    pub fn update(&mut self, lang: Lang) -> Outcome {
        if let Some(task) = &self.loading {
            let (mut loaded, done) = task.poll();
            if done {
                self.loading = None;
            }
            if let Some(loaded) = loaded.pop() {
                self.take_listing(loaded, lang);
            }
        }
        let mut outcome = Outcome::default();
        if let Some(task) = &self.working {
            let (results, done) = task.poll();
            match results.into_iter().next() {
                Some(Ok(Some(created))) => self.name_new_folder(&created),
                Some(Err(e)) => self.error = Some(lang.fs_error(&e)),
                _ => {}
            }
            if done {
                self.working = None;
                outcome.files_changed = true;
            }
        }
        outcome
    }

    fn name_new_folder(&mut self, created: &VPath) {
        let here = created.parent().is_some_and(|p| p.same_as(&self.folder));
        if let Some(name) = created.name().filter(|_| here) {
            self.renaming = Some(Renaming {
                old: name.to_owned(),
                new: name.to_owned(),
                created: true,
            });
        }
    }

    fn take_listing(&mut self, loaded: Loaded, lang: Lang) {
        match loaded.result {
            Ok(entries) => {
                if loaded.folder == self.folder {
                    let names: HashSet<&str> = entries.iter().map(|e| e.name.as_str()).collect();
                    self.selected.retain(|n| names.contains(n.as_str()));
                }
                if let Some(r) = self.renaming.as_ref().filter(|r| r.created) {
                    self.reveal = entries.iter().position(|e| e.name == r.old);
                }
                if self.cache.len() >= MAX_CACHED {
                    self.cache.retain(|folder, _| *folder == self.folder);
                }
                let listing = Listing {
                    entries: Arc::new(entries),
                    order: loaded.order,
                    version: loaded.version,
                };
                self.cache.insert(loaded.folder, listing);
            }
            Err(e) => {
                self.cache.remove(&loaded.folder);
                if loaded.folder != self.folder {
                    return;
                }
                // The folder is gone, for example deleted from the terminal.
                match self.folder.parent() {
                    Some(parent) if matches!(e, FsError::NotFound) && !self.back.is_empty() => {
                        self.enter(parent);
                    }
                    _ => self.error = Some(lang.fs_error(&e)),
                }
            }
        }
    }

    pub fn open(&mut self, folder: VPath) {
        if folder != self.folder {
            self.back.push(self.folder.clone());
            self.enter(folder);
        }
    }

    fn enter(&mut self, folder: VPath) {
        self.address = folder.to_string();
        self.folder = folder;
        self.selected.clear();
        self.anchor = 0;
        self.renaming = None;
        self.error = None;
        self.loading = None;
        self.reveal = Some(0);
    }

    /// Starts a background load unless the current folder is up to date.
    fn load_if_needed(&mut self, cx: &Context) {
        let cached = self.cache.get(&self.folder);
        let fresh = cached.is_some_and(|l| l.version == cx.version);
        if self.loading.is_some()
            || self.error.is_some() && cached.is_none()
            || fresh && cached.is_some_and(|l| l.order == self.order)
        {
            return;
        }
        // Changing the order does not need the disk.
        let known = cached.filter(|_| fresh).map(|l| l.entries.clone());
        let root = cx.machine.root.clone();
        let (folder, order, version) = (self.folder.clone(), self.order, cx.version);
        let task = cx.tasks.start(move |_, emit| {
            let mut result = match known {
                Some(entries) => Ok(entries.to_vec()),
                None => fsops::list(&root, &folder),
            };
            if let Ok(entries) = &mut result {
                fsops::sort(entries, order.by, order.descending);
            }
            emit(Loaded {
                folder,
                order,
                version,
                result,
            });
        });
        self.loading = task.ok();
    }

    /// Runs a file operation in the background, one at a time.
    fn work(
        &mut self,
        cx: &Context,
        work: impl FnOnce(&Path, &AtomicBool) -> Result<Option<VPath>, FsError> + Send + 'static,
    ) {
        if self.working.is_some() {
            return;
        }
        self.error = None;
        let root = cx.machine.root.clone();
        let task = cx
            .tasks
            .start(move |job, emit| emit(work(&root, &job.cancelled)));
        self.working = task.ok();
    }

    /// Shows the window contents. Returns a text file the user wants to read.
    pub fn show(&mut self, ui: &mut Ui, active: bool, cx: &mut Context) -> Option<VPath> {
        self.load_if_needed(cx);
        let lang = cx.lang;
        let mut action = None;
        // Checked before and after: the Enter that ends typing in the address bar also ends its focus.
        let was_typing = ui.ctx().egui_wants_keyboard_input();
        self.show_toolbar(ui, lang, &mut action);
        let entries = self.cache.get(&self.folder).map(|l| l.entries.clone());
        self.show_status(ui, lang, entries.as_deref());
        let entries = entries.unwrap_or_default();
        let typing = was_typing || ui.ctx().egui_wants_keyboard_input();
        if active && !typing && self.confirming.is_none() {
            self.handle_keys(ui, &entries, &mut action);
        }
        self.show_header(ui, lang);
        self.show_rows(ui, lang, cx, &entries, &mut action);
        self.show_confirmation(ui, cx);
        self.act(action?, ui, cx)
    }

    fn act(&mut self, action: Action, ui: &Ui, cx: &mut Context) -> Option<VPath> {
        match action {
            Action::Open(folder) => self.open(folder),
            Action::OpenText(file) => return Some(file),
            Action::Back => {
                if let Some(folder) = self.back.pop() {
                    self.enter(folder);
                }
            }
            Action::Refresh => {
                self.error = None;
                self.cache.remove(&self.folder);
            }
            Action::NewFolder => {
                let folder = self.folder.clone();
                let name = cx.lang.t("New folder", "Nueva carpeta").to_owned();
                self.work(cx, move |root, _| {
                    let created = fsops::free_name(root, &folder, &name)?;
                    fsops::create_folder(root, &created)?;
                    Ok(Some(created))
                });
            }
            Action::Copy { cut } => {
                let items = self.selected_paths();
                if !items.is_empty() {
                    // Text on the system clipboard also makes sure that Ctrl+V reaches the app.
                    let names: Vec<_> = items.iter().map(VPath::to_string).collect();
                    ui.ctx().copy_text(names.join("\n"));
                    *cx.clipboard = Some(Clipboard { items, cut });
                }
            }
            Action::Paste => {
                let cut = cx.clipboard.as_ref().is_some_and(|c| c.cut);
                let clipboard = if cut {
                    cx.clipboard.take()
                } else {
                    cx.clipboard.as_ref().map(|c| Clipboard {
                        items: c.items.clone(),
                        cut,
                    })
                };
                let folder = self.folder.clone();
                if let Some(clipboard) = clipboard {
                    self.work(cx, move |root, cancel| {
                        for item in &clipboard.items {
                            let same_place = item.parent().is_some_and(|p| p.same_as(&folder));
                            if clipboard.cut && same_place {
                                continue;
                            }
                            let target =
                                fsops::free_name(root, &folder, item.name().unwrap_or(""))?;
                            if clipboard.cut {
                                fsops::rename(root, item, &target)?;
                            } else {
                                fsops::copy(root, item, &target, cancel)?;
                            }
                        }
                        Ok(None)
                    });
                }
            }
            Action::AskDelete => {
                let mut names: Vec<_> = self.selected.iter().cloned().collect();
                names.sort();
                self.confirming = (!names.is_empty()).then_some(names);
            }
            Action::StartRename => {
                if let Some(name) = self.selected.iter().next()
                    && self.selected.len() == 1
                {
                    self.renaming = Some(Renaming {
                        old: name.clone(),
                        new: name.clone(),
                        created: false,
                    });
                }
            }
        }
        None
    }

    fn selected_paths(&self) -> Vec<VPath> {
        let mut names: Vec<_> = self.selected.iter().collect();
        names.sort();
        names
            .into_iter()
            .filter_map(|n| self.folder.child(n).ok())
            .collect()
    }

    fn show_toolbar(&mut self, ui: &mut Ui, lang: Lang, action: &mut Option<Action>) {
        ui.horizontal(|ui| {
            let button = |ui: &mut Ui, enabled, glyph, name: &str| {
                theme::glyph_button(ui, enabled, glyph, name).clicked()
            };
            if button(
                ui,
                !self.back.is_empty(),
                Glyph::Left,
                lang.t("Back", "Atrás"),
            ) {
                *action = Some(Action::Back);
            }
            if button(ui, !self.folder.is_root(), Glyph::Up, lang.t("Up", "Subir")) {
                *action = self.folder.parent().map(Action::Open);
            }
            if button(ui, true, Glyph::Refresh, lang.t("Refresh", "Actualizar")) {
                *action = Some(Action::Refresh);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let new_folder = egui::Button::new(lang.t("New folder", "Nueva carpeta"));
                if ui.add_enabled(self.working.is_none(), new_folder).clicked() {
                    *action = Some(Action::NewFolder);
                }
                let id = ui.scope_id().with("address");
                let response = text_field::show(ui, lang, id, &mut self.address, |ui, edit| {
                    ui.add(edit.desired_width(f32::INFINITY).margin(vec2(8.0, 5.0)))
                });
                if response.lost_focus() {
                    if ui.input(|i| i.key_pressed(Key::Enter)) {
                        match self.folder.join(self.address.trim()) {
                            Ok(folder) => *action = Some(Action::Open(folder)),
                            Err(e) => self.error = Some(lang.path_error(&e)),
                        }
                    }
                    self.address = self.folder.to_string();
                }
            });
        });
        ui.add_space(2.0);
    }

    fn show_status(&mut self, ui: &mut Ui, lang: Lang, entries: Option<&Vec<Entry>>) {
        egui::Panel::bottom(ui.scope_id().with("status"))
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 4)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(work) = &self.working {
                        ui.weak(lang.t("Working…", "Trabajando…"));
                        if ui.small_button(lang.t("Cancel", "Cancelar")).clicked() {
                            work.job.cancel();
                        }
                    } else if let Some(error) = &self.error {
                        ui.colored_label(theme::WARM, error);
                    } else if let Some(entries) = entries {
                        let mut text =
                            format!("{}: {}", lang.t("Items", "Elementos"), entries.len());
                        if !self.selected.is_empty() {
                            let selected = lang.t("Selected", "Seleccionados");
                            text += &format!("  ·  {selected}: {}", self.selected.len());
                        }
                        ui.weak(text);
                    } else {
                        ui.weak(lang.t("Loading…", "Cargando…"));
                    }
                });
            });
    }

    fn handle_keys(&mut self, ui: &Ui, entries: &[Entry], action: &mut Option<Action>) {
        let (copy, cut, paste) = ui.input(|i| {
            let has = |f: fn(&egui::Event) -> bool| i.events.iter().any(f);
            (
                has(|e| matches!(e, egui::Event::Copy)),
                has(|e| matches!(e, egui::Event::Cut)),
                has(|e| matches!(e, egui::Event::Paste(_))),
            )
        });
        let pressed = |modifiers, key| ui.input_mut(|i| i.consume_key(modifiers, key));
        if copy || cut {
            *action = Some(Action::Copy { cut });
        } else if paste {
            *action = Some(Action::Paste);
        } else if pressed(Modifiers::NONE, Key::Delete) {
            *action = Some(Action::AskDelete);
        } else if pressed(Modifiers::NONE, Key::F2) {
            *action = Some(Action::StartRename);
        } else if pressed(Modifiers::NONE, Key::F5) {
            *action = Some(Action::Refresh);
        } else if pressed(Modifiers::NONE, Key::Backspace) {
            *action = self.folder.parent().map(Action::Open);
        } else if pressed(Modifiers::COMMAND, Key::A) {
            self.selected = entries.iter().map(|e| e.name.clone()).collect();
        } else if pressed(Modifiers::NONE, Key::Enter) {
            let chosen = entries.get(self.anchor);
            *action = chosen
                .filter(|e| self.selected.contains(&e.name))
                .and_then(|e| self.open_action(e));
        } else {
            let step = i32::from(pressed(Modifiers::NONE, Key::ArrowDown))
                - i32::from(pressed(Modifiers::NONE, Key::ArrowUp));
            if step != 0 && !entries.is_empty() {
                let next = if self.selected.is_empty() {
                    0
                } else {
                    self.anchor.saturating_add_signed(step as isize)
                };
                self.select_only(entries, next.min(entries.len() - 1));
                self.reveal = Some(self.anchor);
            }
        }
    }

    fn select_only(&mut self, entries: &[Entry], row: usize) {
        self.anchor = row;
        self.selected = HashSet::from([entries[row].name.clone()]);
    }

    fn open_action(&self, entry: &Entry) -> Option<Action> {
        let path = self.folder.child(&entry.name).ok()?;
        Some(if entry.is_dir {
            Action::Open(path)
        } else {
            Action::OpenText(path)
        })
    }

    fn show_header(&mut self, ui: &mut Ui, lang: Lang) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
        let columns = Columns::of(rect);
        for (by, text, x, align) in [
            (
                SortBy::Name,
                lang.t("Name", "Nombre"),
                columns.name,
                Align2::LEFT_CENTER,
            ),
            (
                SortBy::Size,
                lang.t("Size", "Tamaño"),
                columns.size,
                Align2::RIGHT_CENTER,
            ),
            (
                SortBy::Date,
                lang.t("Date", "Fecha"),
                columns.date,
                Align2::LEFT_CENTER,
            ),
        ] {
            let left = if by == SortBy::Size { x - 80.0 } else { x };
            let right = match by {
                SortBy::Name => columns.size - 90.0,
                SortBy::Size => x,
                SortBy::Date => rect.right(),
            };
            let area = Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom()));
            let response = ui.interact(area, ui.scope_id().with(text), Sense::click());
            if response.clicked() {
                self.order = Order {
                    by,
                    descending: self.order.by == by && !self.order.descending,
                };
            }
            let color = if response.hovered() {
                theme::TEXT
            } else {
                theme::DIM
            };
            let at = pos2(x, rect.center().y);
            let font = FontId::proportional(12.5);
            let shown = ui.painter().text(at, align, text, font, color);
            if self.order.by == by {
                let side = if by == SortBy::Size {
                    shown.left() - 10.0
                } else {
                    shown.right() + 10.0
                };
                theme::sort_mark(ui.painter(), pos2(side, at.y), self.order.descending);
            }
        }
        let line = egui::Stroke::new(1.0, theme::LINE);
        ui.painter().hline(rect.x_range(), rect.bottom(), line);
    }

    fn show_rows(
        &mut self,
        ui: &mut Ui,
        lang: Lang,
        cx: &Context,
        entries: &[Entry],
        action: &mut Option<Action>,
    ) {
        let height = ui.available_height();
        let mut area = egui::ScrollArea::vertical()
            .id_salt(self.folder.to_string())
            .auto_shrink(false);
        ui.spacing_mut().item_spacing.y = 0.0;
        if let Some(row) = self.reveal.take() {
            let id = ui.scope_id().with("offset");
            let offset: f32 = ui.data(|d| d.get_temp(id)).unwrap_or_default();
            let top = row as f32 * ROW;
            if top < offset || row == 0 {
                area = area.vertical_scroll_offset(top);
            } else if top + ROW > offset + height {
                area = area.vertical_scroll_offset(top + ROW - height);
            }
        }
        let background = ui.interact(
            ui.available_rect_before_wrap(),
            ui.scope_id().with("background"),
            Sense::click(),
        );
        if background.clicked() {
            self.selected.clear();
        }
        background.context_menu(|ui| {
            self.menu(ui, lang, cx.clipboard.is_some(), None, action);
        });
        if entries.is_empty() && self.cache.contains_key(&self.folder) {
            ui.painter().text(
                background.rect.center(),
                Align2::CENTER_CENTER,
                lang.t("This folder is empty", "Esta carpeta está vacía"),
                FontId::proportional(14.0),
                theme::DIM,
            );
        }
        let output = area.show_rows(ui, ROW, entries.len(), |ui, visible| {
            for row in visible {
                self.show_row(ui, lang, cx, entries, row, action);
            }
        });
        let offset = output.state.clamped_offset().y;
        let id = ui.scope_id().with("offset");
        ui.data_mut(|d| d.insert_temp(id, offset));
    }

    fn show_row(
        &mut self,
        ui: &mut Ui,
        lang: Lang,
        cx: &Context,
        entries: &[Entry],
        row: usize,
        action: &mut Option<Action>,
    ) {
        let entry = &entries[row];
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
        let selected = self.selected.contains(&entry.name);
        if selected {
            ui.painter()
                .rect_filled(rect.shrink(1.0), 5, theme::SELECTION);
        } else if response.hovered() {
            ui.painter().rect_filled(rect.shrink(1.0), 5, theme::RAISED);
        }
        let columns = Columns::of(rect);
        let icon = if entry.is_dir {
            Icon::Folder
        } else if entry.is_link {
            Icon::Link
        } else {
            Icon::File
        };
        let icon_center = pos2(rect.left() + 16.0, rect.center().y);
        theme::icon(
            ui.painter(),
            Rect::from_center_size(icon_center, vec2(18.0, 18.0)),
            icon,
        );

        if self.renaming.as_ref().is_some_and(|r| r.old == entry.name) {
            let area = Rect::from_min_max(
                pos2(columns.name - 6.0, rect.top() + 2.0),
                pos2(columns.size - 84.0, rect.bottom() - 2.0),
            );
            self.show_rename(ui, cx, area);
        } else {
            let color = if entry.is_link {
                theme::DIM
            } else {
                theme::TEXT
            };
            let font = FontId::proportional(14.0);
            let mut job = egui::text::LayoutJob::simple_singleline(entry.name.clone(), font, color);
            job.wrap =
                egui::text::TextWrapping::truncate_at_width(columns.size - 90.0 - columns.name);
            let galley = ui.painter().layout_job(job);
            let y = rect.center().y - galley.size().y / 2.0;
            ui.painter().galley(pos2(columns.name, y), galley, color);
        }
        let small = FontId::proportional(12.5);
        let detail = |x, align, text: String| {
            let at = pos2(x, rect.center().y);
            ui.painter()
                .text(at, align, text, small.clone(), theme::DIM);
        };
        if !entry.is_dir && !entry.is_link {
            detail(columns.size, Align2::RIGHT_CENTER, shell::size(entry.size));
        }
        let date = entry.modified.map(clock::date_time).unwrap_or_default();
        detail(columns.date, Align2::LEFT_CENTER, date);

        if response.clicked() {
            let modifiers = ui.input(|i| i.modifiers);
            if modifiers.command {
                if !self.selected.remove(&entry.name) {
                    self.selected.insert(entry.name.clone());
                }
                self.anchor = row;
            } else if modifiers.shift && self.anchor < entries.len() {
                let range = self.anchor.min(row)..=self.anchor.max(row);
                self.selected = entries[range].iter().map(|e| e.name.clone()).collect();
            } else {
                self.select_only(entries, row);
            }
        }
        if response.double_clicked() {
            *action = self.open_action(entry);
        }
        if response.secondary_clicked() && !selected {
            self.select_only(entries, row);
        }
        response.context_menu(|ui| {
            self.menu(ui, lang, cx.clipboard.is_some(), Some(entry), action);
        });
    }

    fn menu(
        &self,
        ui: &mut Ui,
        lang: Lang,
        can_paste: bool,
        entry: Option<&Entry>,
        action: &mut Option<Action>,
    ) {
        let mut item = |ui: &mut Ui, enabled, text: &str, chosen: Option<Action>| {
            if ui.add_enabled(enabled, egui::Button::new(text)).clicked() {
                *action = chosen;
                ui.close();
            }
        };
        if let Some(entry) = entry {
            let one = self.selected.len() == 1;
            item(ui, one, lang.t("Open", "Abrir"), self.open_action(entry));
            item(
                ui,
                true,
                lang.t("Copy", "Copiar"),
                Some(Action::Copy { cut: false }),
            );
            item(
                ui,
                true,
                lang.t("Cut", "Cortar"),
                Some(Action::Copy { cut: true }),
            );
            item(
                ui,
                one,
                lang.t("Rename", "Cambiar nombre"),
                Some(Action::StartRename),
            );
            item(
                ui,
                true,
                lang.t("Delete", "Eliminar"),
                Some(Action::AskDelete),
            );
        } else {
            item(
                ui,
                true,
                lang.t("New folder", "Nueva carpeta"),
                Some(Action::NewFolder),
            );
        }
        item(ui, can_paste, lang.t("Paste", "Pegar"), Some(Action::Paste));
    }

    fn show_rename(&mut self, ui: &mut Ui, cx: &Context, area: Rect) {
        let Some(Renaming { old, new, created }) = &mut self.renaming else {
            return;
        };
        let id = ui.scope_id().with("rename");
        let first_time = egui::TextEdit::load_state(ui.ctx(), id).is_none();
        let response = text_field::show(ui, cx.lang, id, new, |ui, edit| ui.put(area, edit));
        if first_time {
            response.request_focus();
            if *created {
                text_field::select_all(ui.ctx(), id, new);
            }
        }
        if response.lost_focus() {
            ui.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(id));
            let (old, new) = (old.clone(), new.trim().to_owned());
            self.renaming = None;
            if !ui.input(|i| i.key_pressed(Key::Enter)) || new == old {
                return;
            }
            let paths = self
                .folder
                .child(&old)
                .and_then(|a| Ok((a, self.folder.child(&new)?)));
            match paths {
                Ok((from, to)) => {
                    self.selected = HashSet::from([new]);
                    self.work(cx, move |root, _| {
                        fsops::rename(root, &from, &to).map(|()| None)
                    });
                }
                Err(e) => self.error = Some(cx.lang.path_error(&e)),
            }
        }
    }

    fn show_confirmation(&mut self, ui: &Ui, cx: &Context) {
        let Some(names) = &self.confirming else {
            return;
        };
        let lang = cx.lang;
        let mut answer = None;
        let modal = egui::Modal::new(ui.scope_id().with("confirm")).show(ui.ctx(), |ui| {
            ui.set_max_width(340.0);
            ui.heading(lang.t("Delete?", "¿Eliminar?"));
            let what = match names.as_slice() {
                [one] => format!("“{one}”"),
                many => format!("{} {}", many.len(), lang.t("items", "elementos")),
            };
            ui.label(what);
            ui.weak(lang.t(
                "There is no recycle bin. This cannot be undone.",
                "No hay papelera. No se puede deshacer.",
            ));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let delete = egui::RichText::new(lang.t("Delete", "Eliminar")).color(theme::NIGHT);
                if ui
                    .add(egui::Button::new(delete).fill(theme::WARM))
                    .clicked()
                {
                    answer = Some(true);
                }
                if ui.button(lang.t("Cancel", "Cancelar")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if ui.input(|i| i.key_pressed(Key::Enter)) {
            answer = Some(true);
        } else if modal.should_close() {
            answer = answer.or(Some(false));
        }
        let Some(confirmed) = answer else { return };
        let names = self.confirming.take().unwrap_or_default();
        if confirmed {
            let folder = self.folder.clone();
            self.work(cx, move |root, cancel| {
                for name in &names {
                    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                        return Err(FsError::Cancelled);
                    }
                    let path = folder.child(name)?;
                    match fsops::delete(root, &path, Delete::Any) {
                        Ok(()) | Err(FsError::NotFound) => {}
                        Err(e) => return Err(e),
                    }
                }
                Ok(None)
            });
        }
    }
}

/// Horizontal positions of the text in each column.
struct Columns {
    name: f32,
    size: f32,
    date: f32,
}

impl Columns {
    fn of(rect: Rect) -> Self {
        let date = rect.right() - 128.0;
        Self {
            name: rect.left() + 34.0,
            size: date - 18.0,
            date,
        }
    }
}

/// Reads a text file for the viewer in the background.
pub fn load_text(
    machine: &Machine,
    tasks: &Tasks,
    path: VPath,
) -> Option<Task<Result<(String, bool), FsError>>> {
    const LIMIT: u64 = 1 << 20;
    let root = machine.root.clone();
    tasks
        .start(move |_, emit| {
            let result = vpath::resolve(&root, &path)
                .map_err(FsError::Path)
                .and_then(|_| fsops::read_text(&root, &path, LIMIT));
            emit(result);
        })
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// The explorer picks up a change made elsewhere as soon as the version grows.
    #[test]
    fn a_new_version_reloads_the_folder_and_a_deleted_folder_moves_up() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        std::fs::create_dir(root.join("a")).unwrap();
        let machine = Machine {
            root: root.clone(),
            address: shell::random_address(),
            git: None,
        };
        let tasks = Tasks::new(egui::Context::default());
        let mut explorer = Explorer::new();
        let settle = |explorer: &mut Explorer, version| {
            let end = Instant::now() + Duration::from_secs(5);
            let mut clipboard = None;
            loop {
                assert!(Instant::now() < end, "did not settle");
                explorer.update(Lang::En);
                explorer.load_if_needed(&Context {
                    machine: &machine,
                    lang: Lang::En,
                    tasks: &tasks,
                    clipboard: &mut clipboard,
                    version,
                });
                if explorer.loading.is_none() {
                    let listing = &explorer.cache[&explorer.folder];
                    let names = listing.entries.iter().map(|e| e.name.clone());
                    return names.collect::<Vec<_>>().join(" ");
                }
            }
        };
        assert_eq!(settle(&mut explorer, 1), "a");
        std::fs::write(root.join("b.txt"), "").unwrap();
        assert_eq!(settle(&mut explorer, 1), "a", "served from the cache");
        assert_eq!(settle(&mut explorer, 2), "a b.txt");
        explorer.open(VPath::default().child("a").unwrap());
        assert_eq!(settle(&mut explorer, 2), "");
        std::fs::remove_dir(root.join("a")).unwrap();
        assert_eq!(settle(&mut explorer, 3), "b.txt");
        assert_eq!(explorer.folder().to_string(), "C:\\");
    }
}
