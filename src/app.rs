//! The desktop: icons, windows, the taskbar and the questions before something is lost.

use crate::browser::Browser;
use crate::explorer::{self, Clipboard, Explorer};
use crate::job::{self, Leaving};
use crate::notepad::Notepad;
use crate::processes::{Kind, Process, SYSTEM_ID, new_id};
use crate::restart::{PATIENCE, Remains, Sessions};
use crate::session::Session;
use crate::settings::{Program, Settings, Store};
use crate::settings_window::SettingsWindow;
use crate::shell::{Machine, Request};
use crate::start_menu::{Choice, StartMenu};
use crate::task_manager::TaskManager;
use crate::tasks::Tasks;
use crate::terminal::Terminal;
use crate::text_field;
use crate::theme::{self, Icon};
use crate::vpath::VPath;
use crate::webview::Engine;
use crate::{clock, git, messages};
use eframe::egui::{
    self, Align2, FontId, Id, Key, LayerId, Rect, RichText, Sense, Ui, ViewportCommand, pos2, vec2,
};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const LOGO: &[u8] = include_bytes!("../assets/logo-256.png");
const TASKBAR: f32 = 46.0;

#[derive(Default)]
struct CloneForm {
    url: String,
    full_history: bool,
    wants_focus: bool,
}

enum Content {
    Terminal(Box<Terminal>),
    Explorer(Box<Explorer>),
    Notepad(Box<Notepad>),
    Clone(CloneForm),
    Browser,
    Tasks(TaskManager),
    Settings(SettingsWindow),
    About,
}

impl Content {
    fn program(&self) -> Program {
        match self {
            Content::Terminal(_) => Program::Terminal,
            Content::Explorer(_) => Program::Files,
            Content::Notepad(_) => Program::Notepad,
            Content::Clone(_) => Program::Clone,
            Content::Browser => Program::Browser,
            Content::Tasks(_) => Program::Tasks,
            Content::Settings(_) => Program::Settings,
            Content::About => Program::About,
        }
    }

    fn is_unsaved(&self) -> bool {
        matches!(self, Content::Notepad(n) if n.is_unsaved())
    }
}

/// What the user has to confirm, or to know.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Question {
    Restart,
    /// Only asked if there is unsaved text.
    ShutDown,
    CloseNote(Id),
    /// Restarting did not work, and why. Nothing was lost.
    CannotRestart(String),
}

struct Window {
    id: Id,
    /// Its number in the task manager.
    process: u32,
    content: Content,
    open: bool,
    /// Unsaved text may be lost.
    forced: bool,
    minimized: bool,
    default_rect: Rect,
    layer: Option<LayerId>,
}

pub struct App {
    pub machine: Machine,
    pub tasks: Tasks,
    pub browser: Browser,
    sessions: Arc<Sessions>,
    settings: Settings,
    store: Store,
    /// Brings the session that comes after a restart.
    next: Option<Receiver<io::Result<Session>>>,
    /// Browsers of earlier sessions that could not be closed yet, because they were still starting.
    retiring: Vec<(Engine, Sender<Leaving>)>,
    question: Option<Question>,
    /// Shutting down was confirmed.
    sure: bool,
    start_menu: StartMenu,
    windows: Vec<Window>,
    opened: u64,
    browser_process: u32,
    /// Grows whenever files may have changed.
    version: u64,
    clipboard: Option<Clipboard>,
    selected_icon: Option<Program>,
    logo: egui::TextureHandle,
    was_focused: bool,
    #[cfg(feature = "dev")]
    pub dev: Option<crate::dev::Dev>,
}

impl App {
    /// Uses the current one of the `sessions`. `parent` is the real window, which tests do not have.
    pub fn new(
        ctx: &egui::Context,
        sessions: Arc<Sessions>,
        store: Store,
        git: Option<PathBuf>,
        parent: Option<isize>,
    ) -> Self {
        let settings = store.load();
        theme::set_accent(ctx, settings.accent);
        let (files, data) = sessions.folders();
        let mut machine = Machine::new(files, git);
        machine.user.clone_from(&settings.user);
        let logo = eframe::icon_data::from_png_bytes(LOGO).expect("the logo is a valid PNG");
        let size = [logo.width as usize, logo.height as usize];
        // Mipmaps keep the logo smooth when the taskbar shows it much smaller.
        let smooth = egui::TextureOptions {
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..egui::TextureOptions::LINEAR
        };
        let logo = egui::ColorImage::from_rgba_unmultiplied(size, &logo.rgba);
        let mut app = Self {
            machine,
            tasks: Tasks::new(ctx.clone()),
            browser: Browser::new(parent, data),
            sessions,
            settings,
            store,
            next: None,
            retiring: Vec::new(),
            question: None,
            sure: false,
            start_menu: StartMenu::default(),
            windows: Vec::new(),
            opened: 0,
            browser_process: new_id(),
            version: 0,
            clipboard: None,
            selected_icon: None,
            logo: ctx.load_texture("logo", logo, smooth),
            was_focused: true,
            #[cfg(feature = "dev")]
            dev: None,
        };
        app.open_startup_apps(ctx);
        app
    }

    fn open_startup_apps(&mut self, ctx: &egui::Context) {
        for program in self.settings.startup.clone() {
            self.launch(ctx, program);
        }
        self.list_processes();
    }

    fn open(&mut self, content: Content, size: egui::Vec2) -> usize {
        self.opened += 1;
        let step = (self.opened % 6) as f32 * 28.0;
        self.windows.push(Window {
            id: Id::unique(("window", self.opened)),
            process: new_id(),
            content,
            open: true,
            forced: false,
            minimized: false,
            default_rect: Rect::from_min_size(pos2(130.0 + step, 24.0 + step), size),
            layer: None,
        });
        self.windows.len() - 1
    }

    /// Returns the index of the new window.
    pub fn open_terminal(&mut self) -> usize {
        let terminal = Terminal::new();
        self.open(Content::Terminal(Box::new(terminal)), vec2(700.0, 420.0))
    }

    pub fn open_explorer(&mut self) -> usize {
        self.open(
            Content::Explorer(Box::new(Explorer::new())),
            vec2(660.0, 420.0),
        )
    }

    fn open_clone_form(&mut self) {
        let form = CloneForm {
            wants_focus: true,
            ..Default::default()
        };
        self.open(Content::Clone(form), vec2(440.0, 190.0));
    }

    fn open_notepad(&mut self, file: Option<VPath>) {
        let notepad = Notepad::new(file, &self.machine, &self.tasks);
        self.open(Content::Notepad(Box::new(notepad)), vec2(640.0, 460.0));
    }

    /// Brings the window of an app to the front, if there is one.
    fn raise(&mut self, ctx: &egui::Context, program: Program) -> bool {
        let is_it = |w: &&mut Window| w.content.program() == program;
        let found = self.windows.iter_mut().find(is_it);
        if let Some(window) = found {
            window.minimized = false;
            window.raise(ctx);
            return true;
        }
        false
    }

    /// There is only one browser window. This opens it or brings it to the front.
    pub fn open_browser(&mut self, ctx: &egui::Context) {
        self.browser.open(ctx);
        if !self.raise(ctx, Program::Browser) {
            self.open(Content::Browser, vec2(860.0, 560.0));
        }
    }

    fn show_page(&mut self, ctx: &egui::Context, address: String) {
        self.open_browser(ctx);
        self.browser.go(address);
    }

    fn launch(&mut self, ctx: &egui::Context, program: Program) {
        match program {
            Program::Terminal => {
                self.open_terminal();
            }
            Program::Files => {
                self.open_explorer();
            }
            Program::Notepad => self.open_notepad(None),
            Program::Clone => self.open_clone_form(),
            Program::Browser => self.open_browser(ctx),
            Program::Tasks | Program::Settings | Program::About => {
                if self.raise(ctx, program) {
                    return;
                }
                let (content, size) = match program {
                    Program::Tasks => {
                        let manager = TaskManager::new(&self.machine.processes, &self.tasks);
                        (Content::Tasks(manager), vec2(640.0, 360.0))
                    }
                    Program::Settings => {
                        let window = SettingsWindow::new(&self.settings);
                        (Content::Settings(window), vec2(520.0, 520.0))
                    }
                    _ => (Content::About, vec2(420.0, 300.0)),
                };
                self.open(content, size);
            }
        }
    }

    /// What a command in the terminal asked for.
    fn answer(&mut self, ctx: &egui::Context, request: Request) {
        match request {
            Request::End { id, force } => self.end(ctx, id, force),
            Request::ShutDown => self.shut_down(ctx),
            Request::Restart => self.ask(Question::Restart),
            Request::Edit(file) => self.open_notepad(file),
            Request::OpenFolder(folder) => {
                let window = self.open_explorer();
                if let Content::Explorer(e) = &mut self.windows[window].content {
                    e.open(folder);
                }
            }
            Request::OpenPage(address) => self.show_page(ctx, address),
        }
    }

    /// Ends something from the list of processes. Any other number does nothing.
    fn end(&mut self, ctx: &egui::Context, id: u32, force: bool) {
        if id == self.browser_process {
            self.browser.end();
            self.windows
                .retain(|w| !matches!(w.content, Content::Browser));
            return;
        }
        for window in &mut self.windows {
            if window.process == id {
                if window.content.is_unsaved() && !force {
                    window.minimized = false;
                    window.raise(ctx);
                    self.question = Some(Question::CloseNote(window.id));
                } else {
                    window.close_for_good();
                }
                return;
            }
            if let Content::Terminal(t) = &window.content
                && t.processes().iter().any(|p| p.id == id)
            {
                t.cancel();
                return;
            }
        }
    }

    /// Updates what the terminal and the task manager can see.
    fn list_processes(&mut self) {
        let mut list = vec![Process::new(SYSTEM_ID, Kind::System, "poofpc", "This app")];
        if self.browser.is_running() {
            let detail = "Web pages";
            let engine = Process::new(self.browser_process, Kind::Browser, "webview", detail);
            list.push(engine);
        }
        for window in &self.windows {
            let title = window.title(&self.browser);
            let name = window.content.program().key();
            list.push(Process::new(window.process, Kind::App, name, &title));
            if let Content::Terminal(t) = &window.content {
                list.extend(t.processes());
            }
        }
        *self.machine.processes.lock().unwrap() = list;
    }

    fn has_unsaved_text(&self) -> bool {
        self.windows.iter().any(|w| w.content.is_unsaved())
    }

    /// Only the first question counts: another one must not take its place under the mouse.
    fn ask(&mut self, question: Question) {
        self.start_menu.close();
        if self.question.is_none() && self.next.is_none() {
            self.question = Some(question);
        }
    }

    fn shut_down(&mut self, ctx: &egui::Context) {
        if self.has_unsaved_text() {
            self.ask(Question::ShutDown);
        } else {
            self.close(ctx);
        }
    }

    fn close(&mut self, ctx: &egui::Context) {
        self.sure = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    /// Creates the next session first, so that nothing is lost if that fails.
    fn restart(&mut self, ctx: &egui::Context) {
        let (send, next) = channel();
        let (sessions, ctx) = (self.sessions.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = send.send(sessions.prepare());
            ctx.request_repaint();
        });
        self.next = Some(next);
    }

    /// Shows the clean desktop at once. The old session ends and is erased in the background.
    fn start_over(&mut self, ctx: &egui::Context, next: Session) {
        self.tasks.cancel_all();
        let engine = self.browser.renew(next.browser());
        let (send, browser) = channel();
        let remains = Remains {
            tasks: std::mem::replace(&mut self.tasks, Tasks::new(ctx.clone())),
            processes: job::leave(),
            browser,
        };
        if let Some(engine) = engine {
            self.retiring.push((engine, send));
            self.retire_browsers();
        }
        let mut machine = Machine::new(next.files().to_owned(), self.machine.git.take());
        machine.user.clone_from(&self.settings.user);
        self.machine = machine;
        self.sessions.switch(next, remains, PATIENCE);

        self.windows.clear();
        self.clipboard = None;
        self.selected_icon = None;
        self.question = None;
        self.version += 1;
        self.browser_process = new_id();
        self.open_startup_apps(ctx);
    }

    fn retire_browsers(&mut self) {
        self.retiring.retain(|(engine, send)| {
            engine.update();
            let Some(processes) = engine.retire() else {
                return true;
            };
            let _ = send.send(processes);
            false
        });
    }

    fn apply_settings(&mut self, ctx: &egui::Context, settings: Settings) {
        if settings == self.settings {
            return;
        }
        if settings.accent != self.settings.accent {
            theme::set_accent(ctx, settings.accent);
        }
        self.machine.user.clone_from(&settings.user);
        self.store.save(&settings);
        self.settings = settings;
    }

    pub fn run_in_terminal(&mut self, window: usize, line: &str) {
        if let Content::Terminal(t) = &mut self.windows[window].content {
            t.submit(line.to_owned(), &self.machine, &self.tasks);
        }
    }

    /// Takes in the results of background work.
    fn update(&mut self, ctx: &egui::Context) {
        self.retire_browsers();
        let next = self.next.as_ref().and_then(|next| next.try_recv().ok());
        if let Some(next) = next {
            self.next = None;
            match next {
                Ok(session) => self.start_over(ctx, session),
                Err(e) => {
                    self.question = Some(Question::CannotRestart(messages::io_error(&e)));
                }
            }
        }
        let closing = ctx.input(|i| i.viewport().close_requested());
        if closing && !self.sure && self.has_unsaved_text() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.question = Some(Question::ShutDown);
        }

        let mut changed = false;
        let mut page = None;
        let mut requests = Vec::new();
        for window in &mut self.windows {
            match &mut window.content {
                Content::Terminal(t) => {
                    let outcome = t.update();
                    changed |= outcome.files_changed;
                    window.open &= !outcome.exit;
                    page = page.or(outcome.page);
                    requests.extend(outcome.requests);
                }
                Content::Explorer(e) => changed |= e.update().files_changed,
                Content::Notepad(n) => changed |= n.update().files_changed,
                Content::Tasks(t) => t.update(),
                Content::Clone(_) | Content::Browser | Content::Settings(_) | Content::About => {}
            }
        }
        if let Some(address) = page {
            self.show_page(ctx, address);
        }
        for request in requests {
            self.answer(ctx, request);
        }
        let outcome = self.browser.update(ctx, &self.machine, &self.tasks);
        changed |= outcome.files_changed;
        if outcome.clicked {
            self.start_menu.close();
            let browser = |w: &&mut Window| matches!(w.content, Content::Browser);
            if let Some(window) = self.windows.iter_mut().find(browser) {
                window.raise(ctx);
            }
        }
        // Something else may have changed the files while the app was in the background.
        let focused = ctx.input(|i| i.focused);
        changed |= focused && !self.was_focused;
        self.was_focused = focused;
        self.version += u64::from(changed);

        for window in &mut self.windows {
            if !window.open && !window.forced && window.content.is_unsaved() {
                window.open = true;
                self.question = Some(Question::CloseNote(window.id));
            }
        }
        self.windows.retain(|w| {
            match &w.content {
                Content::Terminal(t) if !w.open => t.cancel(),
                Content::Tasks(t) if !w.open => t.stop(),
                Content::Browser if !w.open => self.browser.leave(),
                _ => {}
            }
            w.open
        });
        self.list_processes();
    }

    fn show_desktop(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        theme::wallpaper(ui.painter(), rect, self.settings.wallpaper);
        if ui
            .interact(rect, Id::unique("desktop"), Sense::click())
            .clicked()
        {
            self.selected_icon = None;
        }
        let rows = (((rect.height() - 14.0) / 98.0) as usize).max(1);
        for (i, program) in self.settings.desktop.clone().into_iter().enumerate() {
            let name = program.title();
            let (column, row) = ((i / rows) as f32, (i % rows) as f32);
            let cell = Rect::from_min_size(
                rect.min + vec2(14.0 + column * 106.0, 14.0 + row * 98.0),
                vec2(98.0, 90.0),
            );
            let response = ui.interact(cell, Id::unique(("icon", program.key())), Sense::click());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
            if self.selected_icon == Some(program) {
                ui.painter()
                    .rect_filled(cell, 10, egui::Color32::from_white_alpha(26));
            } else if response.hovered() {
                ui.painter()
                    .rect_filled(cell, 10, egui::Color32::from_white_alpha(13));
            }
            let square =
                Rect::from_center_size(cell.center_top() + vec2(0.0, 34.0), vec2(46.0, 46.0));
            theme::icon(ui.painter(), square, Icon::of(program));
            ui.painter().text(
                cell.center_bottom() - vec2(0.0, 16.0),
                Align2::CENTER_CENTER,
                name,
                FontId::proportional(13.0),
                theme::TEXT,
            );
            if response.clicked() {
                self.selected_icon = Some(program);
            }
            let enter = response.has_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if response.double_clicked() || enter {
                self.launch(ui.ctx(), program);
            }
        }
    }

    fn show_taskbar(&mut self, ui: &mut Ui) {
        let top = ui.ctx().top_layer_id();
        let mut launch = None;
        let mut page = None;
        ui.horizontal_centered(|ui| {
            let logo = egui::Image::new(&self.logo).fit_to_exact_size(vec2(28.0, 28.0));
            let mut start = ui.add(egui::Button::image(logo).frame(false));
            start.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Start"));
            if !self.start_menu.is_open() {
                start = start.on_hover_text("Start");
            }
            if start.clicked() {
                self.start_menu.toggle();
            }
            for program in self.settings.taskbar.clone() {
                let name = program.title();
                let (rect, response) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
                if response.hovered() {
                    ui.painter().rect_filled(rect, 7, theme::RAISED);
                }
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                theme::icon(ui.painter(), rect.shrink(6.0), Icon::of(program));
                if response.on_hover_text(name).clicked() {
                    launch = Some(program);
                }
            }
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.show_clock(ui);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    page = self.show_servers(ui);
                    self.show_window_buttons(ui, top);
                });
            });
        });
        if let Some(program) = launch {
            self.launch(ui.ctx(), program);
        }
        if let Some(address) = page {
            self.show_page(ui.ctx(), address);
        }
    }

    /// The running servers, each with a menu. Returns the address to open.
    fn show_servers(&self, ui: &mut Ui) -> Option<String> {
        let mut page = None;
        for window in &self.windows {
            let Content::Terminal(terminal) = &window.content else {
                continue;
            };
            for address in terminal.servers() {
                let name = address.split('/').nth(2).unwrap_or(address);
                let title = RichText::new(format!("• {name}")).size(12.5);
                ui.menu_button(title.color(theme::accent()), |ui| {
                    if ui.button("Open").clicked() {
                        page = Some(address.to_owned());
                        ui.close();
                    }
                    if ui.button("Stop").clicked() {
                        terminal.cancel();
                        ui.close();
                    }
                });
            }
        }
        page
    }

    fn show_clock(&self, ui: &mut Ui) {
        let now = SystemTime::now();
        let text = clock::date_time(now);
        let (date, time) = text.split_once(' ').unwrap_or_default();
        ui.label(time).on_hover_text(date);
        // Wake up when the minute changes, and not before.
        let seconds = now.duration_since(UNIX_EPOCH).unwrap_or_default();
        let into_minute = Duration::from_millis((seconds.as_millis() % 60_000) as u64);
        ui.ctx()
            .request_repaint_after(Duration::from_millis(60_050) - into_minute);
    }

    fn show_window_buttons(&mut self, ui: &mut Ui, top: Option<LayerId>) {
        let width =
            (ui.available_width() / self.windows.len().max(1) as f32 - 8.0).clamp(36.0, 150.0);
        for window in &mut self.windows {
            let on_top = window.layer == top && !window.minimized;
            let title = RichText::new(window.title(&self.browser)).size(12.5);
            let title = if window.minimized {
                title.weak()
            } else {
                title
            };
            let button = egui::Button::new(title)
                .truncate()
                .min_size(vec2(width, 30.0))
                .fill(if on_top {
                    theme::selection()
                } else {
                    theme::RAISED
                });
            if ui.add_sized(vec2(width, 30.0), button).clicked() {
                window.minimized = on_top;
                if !on_top {
                    window.raise(ui.ctx());
                }
            }
        }
    }

    fn show_windows(&mut self, ui: &Ui, area: Rect) {
        let ctx = ui.ctx();
        let top = ctx.top_layer_id();
        let mut open_text = None;
        let mut clone = None;
        let mut end = None;
        let mut settings = self.settings.clone();
        let running = self.machine.processes.lock().unwrap().clone();
        let free = self.question.is_none() && !self.start_menu.is_open();
        for window in self.windows.iter_mut().filter(|w| !w.minimized) {
            let title = RichText::new(window.title(&self.browser))
                .size(13.5)
                .strong();
            // A question or the start menu gets everything that is typed.
            let active = window.layer == top && free;
            let resizable = !matches!(window.content, Content::About | Content::Clone(_));
            let shown = egui::Window::new(title)
                .id(window.id)
                .open(&mut window.open)
                .collapsible(false)
                .resizable(resizable)
                .default_rect(window.default_rect)
                .min_size(vec2(360.0, 160.0))
                .constrain_to(area)
                .show(ctx, |ui| match &mut window.content {
                    Content::Terminal(t) => {
                        t.show(ui, window.id, active, &self.machine, &self.tasks);
                    }
                    Content::Explorer(e) => {
                        let mut cx = explorer::Context {
                            machine: &self.machine,
                            tasks: &self.tasks,
                            clipboard: &mut self.clipboard,
                            version: self.version,
                        };
                        if let Some(file) = e.show(ui, active, &mut cx) {
                            open_text = Some(file);
                        }
                    }
                    Content::Notepad(n) => {
                        let file = n.show(ui, window.id, active, &self.machine, &self.tasks);
                        open_text = open_text.take().or(file);
                    }
                    Content::Clone(form) => {
                        if let Some(line) = form.show(ui, self.machine.git.is_some()) {
                            clone = Some((window.id, line));
                        }
                    }
                    Content::Browser => self.browser.show(ui),
                    Content::Tasks(t) => end = end.or(t.show(ui, &running)),
                    Content::Settings(s) => s.show(ui, &mut settings),
                    Content::About => show_about(ui, &self.logo),
                });
            if let Some(shown) = shown {
                window.layer = Some(shown.response.layer_id);
            }
        }
        if let Some(path) = open_text {
            self.open_notepad(Some(path));
        }
        if let Some(id) = end {
            self.end(ctx, id, false);
        }
        self.apply_settings(ctx, settings);
        if let Some((form, line)) = clone {
            self.windows.retain(|w| w.id != form);
            let terminal = self.open_terminal();
            self.run_in_terminal(terminal, &line);
        }
    }
}

/// Remote control for the developer tools.
#[cfg(feature = "dev")]
impl App {
    pub fn place(&mut self, window: usize, rect: Rect) {
        self.windows[window].default_rect = rect;
    }

    pub fn has_server(&self, window: usize) -> bool {
        self.terminal(window)
            .is_some_and(|t| t.servers().next().is_some())
    }

    pub fn start(&mut self, ctx: &egui::Context, program: Program) {
        self.launch(ctx, program);
    }

    pub fn edit(&mut self, file: VPath) {
        self.open_notepad(Some(file));
    }

    pub fn toggle_start_menu(&mut self) {
        self.start_menu.toggle();
    }

    pub fn close_all(&mut self) {
        self.windows.clear();
    }

    pub fn browse(&mut self, window: usize, folder: VPath) {
        if let Content::Explorer(e) = &mut self.windows[window].content {
            e.open(folder);
        }
    }

    pub fn listed(&self, window: usize) -> usize {
        match &self.windows[window].content {
            Content::Explorer(e) => e.listed(),
            _ => 0,
        }
    }

    pub fn scroll_to_row(&mut self, window: usize, row: usize) {
        if let Content::Explorer(e) = &mut self.windows[window].content {
            e.scroll_to_row(row);
        }
    }

    fn terminal(&self, window: usize) -> Option<&Terminal> {
        match &self.windows.get(window)?.content {
            Content::Terminal(t) => Some(t),
            _ => None,
        }
    }

    pub fn is_busy(&self, window: usize) -> bool {
        self.terminal(window).is_some_and(Terminal::is_busy)
    }

    pub fn progress(&self, window: usize) -> Option<&git::Progress> {
        self.terminal(window)?.progress()
    }

    pub fn cancel(&self, window: usize) {
        if let Some(t) = self.terminal(window) {
            t.cancel();
        }
    }
}

impl Window {
    fn title(&self, browser: &Browser) -> String {
        match &self.content {
            Content::Terminal(t) => t.title().to_owned(),
            Content::Explorer(e) => {
                let name = e.folder().name().unwrap_or("C:\\");
                format!("Files – {name}")
            }
            Content::Notepad(n) => format!("{} – Notepad", n.title()),
            Content::Clone(_) => "Clone a repository".to_owned(),
            Content::Browser => browser.title().to_owned(),
            Content::Tasks(_) | Content::Settings(_) => self.content.program().title().to_owned(),
            Content::About => "About PoofPC".to_owned(),
        }
    }

    /// Without asking about unsaved text.
    fn close_for_good(&mut self) {
        self.open = false;
        self.forced = true;
    }

    fn raise(&mut self, ctx: &egui::Context) {
        if let Some(layer) = self.layer {
            ctx.move_to_top(layer);
        }
    }
}

impl CloneForm {
    /// Returns the terminal command to run once the user confirms.
    fn show(&mut self, ui: &mut Ui, has_git: bool) -> Option<String> {
        ui.label("Address of a public repository:");
        let id = ui.scope_id().with("url");
        let response = text_field::show(ui, id, &mut self.url, |ui, edit| {
            let edit = edit.hint_text("https://github.com/owner/project");
            ui.add(edit.desired_width(f32::INFINITY).margin(vec2(8.0, 6.0)))
        });
        if std::mem::take(&mut self.wants_focus) {
            response.request_focus();
        }
        let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.checkbox(&mut self.full_history, "Full history (slower)");
        let url = self.url.trim().to_owned();
        let refusal = git::filter(&["clone".to_owned(), url.clone()]).err();
        ui.add_space(4.0);
        let mut confirmed = enter;
        ui.horizontal(|ui| {
            let button = egui::Button::new("Clone");
            confirmed |= ui
                .add_enabled(refusal.is_none() && has_git, button)
                .clicked();
            if !has_git {
                let text = "Git is not installed on this PC.";
                ui.colored_label(theme::WARM, text);
            } else if let Some(refusal) = refusal.as_ref().filter(|_| !url.is_empty()) {
                ui.colored_label(theme::WARM, refusal.to_string());
            }
        });
        let flag = if self.full_history {
            "--full-history "
        } else {
            ""
        };
        (confirmed && refusal.is_none() && has_git).then(|| format!("git clone {flag}\"{url}\""))
    }
}

fn show_about(ui: &mut Ui, logo: &egui::TextureHandle) {
    ui.vertical_centered(|ui| {
        ui.add_space(6.0);
        ui.add(egui::Image::new(logo).fit_to_exact_size(vec2(76.0, 76.0)));
        ui.heading("PoofPC");
        ui.weak(concat!("Version ", env!("CARGO_PKG_VERSION")));
        ui.add_space(6.0);
        ui.label("A tiny disposable PC. Close it and poof, it's gone.");
        ui.add_space(6.0);
        ui.weak(
            "This is not a virtual machine or a security sandbox, \
             and closing it is normal deletion, not secure erasure.",
        );
        ui.add_space(6.0);
    });
}

impl App {
    fn draw(&mut self, ui: &mut Ui) {
        let bar = egui::Frame::NONE
            .fill(theme::SURFACE)
            .inner_margin(egui::Margin::symmetric(10, 4));
        egui::Panel::bottom("taskbar")
            .exact_size(TASKBAR)
            .frame(bar)
            .show(ui, |ui| self.show_taskbar(ui));
        egui::CentralPanel::no_frame().show(ui, |ui| {
            self.show_desktop(ui);
            self.show_windows(ui, ui.max_rect());
            let corner = ui.max_rect().left_bottom() + vec2(8.0, -8.0);
            match self.start_menu.show(ui.ctx(), corner, &self.settings.user) {
                Some(Choice::Open(program)) => self.launch(ui.ctx(), program),
                Some(Choice::Restart) => self.ask(Question::Restart),
                Some(Choice::ShutDown) => self.shut_down(ui.ctx()),
                None => {}
            }
        });
        self.show_question(ui.ctx());
        let browser = |w: &&Window| matches!(w.content, Content::Browser);
        let layer = self.windows.iter().find(browser).and_then(|w| w.layer);
        self.browser.arrange(ui.ctx(), layer);
        self.list_processes();
    }

    fn show_question(&mut self, ctx: &egui::Context) {
        let Some(question) = self.question.clone() else {
            return;
        };
        let unsaved = "Some text in Notepad has not been saved.";
        let everything = "All files, programs and browsing data of this session will be erased. \
                          Your settings are kept.";
        let (title, lines, button) = match &question {
            Question::Restart => {
                let warning = self.has_unsaved_text().then_some(unsaved);
                let lines = std::iter::once(everything).chain(warning).collect();
                ("Restart PoofPC?", lines, "Erase and restart")
            }
            Question::ShutDown => (
                "Shut down without saving?",
                vec![unsaved, everything],
                "Shut down",
            ),
            Question::CloseNote(_) => (
                "Close without saving?",
                vec!["The changes in this text will be lost."],
                "Close without saving",
            ),
            Question::CannotRestart(reason) => (
                "PoofPC could not restart",
                vec!["Nothing was erased.", reason.as_str()],
                "",
            ),
        };
        let mut answer = None;
        let modal = egui::Modal::new(Id::unique("question")).show(ctx, |ui| {
            ui.set_max_width(360.0);
            ui.heading(title);
            for line in lines {
                ui.label(line);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let text = RichText::new(button).color(theme::NIGHT);
                // Enter does not confirm: it may still be down from the command that asked.
                if !button.is_empty() && ui.add(egui::Button::new(text).fill(theme::WARM)).clicked()
                {
                    answer = Some(true);
                }
                let back = if button.is_empty() { "OK" } else { "Cancel" };
                if ui.button(back).clicked() {
                    answer = Some(false);
                }
            });
        });
        if modal.should_close() {
            answer = answer.or(Some(false));
        }
        let Some(confirmed) = answer else { return };
        self.question = None;
        if !confirmed {
            return;
        }
        match question {
            Question::Restart => self.restart(ctx),
            Question::ShutDown => self.close(ctx),
            Question::CloseNote(id) => {
                if let Some(window) = self.windows.iter_mut().find(|w| w.id == id) {
                    window.close_for_good();
                    ctx.request_repaint();
                }
            }
            Question::CannotRestart(_) => {}
        }
    }
}

#[cfg(test)]
impl App {
    fn run_frame(&mut self, ui: &mut Ui) {
        self.update(ui.ctx());
        self.draw(ui);
    }

    fn servers(&self) -> Vec<String> {
        let list = self.machine.processes.lock().unwrap();
        let servers = list.iter().filter(|p| p.kind == Kind::Server);
        servers.map(|p| p.detail.clone()).collect()
    }

    fn is_working(&self) -> bool {
        let list = self.machine.processes.lock().unwrap();
        list.iter().any(|p| p.kind == Kind::Command)
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.update(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        #[cfg(feature = "dev")]
        crate::dev::step(self, ui.ctx());
        self.draw(ui);
    }

    /// The app is closing, but its window still exists. `main` deletes the session afterwards.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.tasks.cancel_all();
        self.browser.close();
        for (engine, send) in self.retiring.drain(..) {
            let _ = send.send(engine.close());
        }
        // A restart that had just begun: its session is still empty.
        if let Some(Ok(Ok(session))) = self.next.take().map(|next| next.recv()) {
            let _ = session.close();
        }
        self.store.finish();
    }
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "restart_tests.rs"]
mod restart_tests;
