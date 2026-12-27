//! The desktop: icons, windows and the taskbar.

use crate::explorer::{self, Clipboard, Explorer};
use crate::fsops::FsError;
use crate::lang::Lang;
use crate::shell::{Machine, Style};
use crate::tasks::{Task, Tasks};
use crate::terminal::Terminal;
use crate::text_view::TextView;
use crate::theme::{self, Icon};
use crate::vpath::VPath;
use crate::{clock, git};
use eframe::egui::{
    self, Align2, FontId, Id, Key, LayerId, Rect, RichText, Sense, TextEdit, Ui, pos2, vec2,
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const LOGO: &[u8] = include_bytes!("../assets/logo-256.png");
const TASKBAR: f32 = 46.0;

struct Viewer {
    title: String,
    view: TextView,
    loading: Option<Task<Result<(String, bool), FsError>>>,
}

#[derive(Default)]
struct CloneForm {
    url: String,
    full_history: bool,
    wants_focus: bool,
}

enum Content {
    Terminal(Box<Terminal>),
    Explorer(Box<Explorer>),
    Viewer(Viewer),
    Clone(CloneForm),
    About,
}

struct Window {
    id: Id,
    content: Content,
    open: bool,
    minimized: bool,
    default_rect: Rect,
    layer: Option<LayerId>,
}

pub struct App {
    pub machine: Machine,
    pub tasks: Tasks,
    pub lang: Lang,
    windows: Vec<Window>,
    opened: u64,
    /// Grows whenever files may have changed.
    version: u64,
    clipboard: Option<Clipboard>,
    selected_icon: Option<usize>,
    logo: egui::TextureHandle,
    was_focused: bool,
    #[cfg(feature = "dev")]
    pub dev: Option<crate::dev::Dev>,
}

impl App {
    pub fn new(ctx: &egui::Context, machine: Machine) -> Self {
        theme::apply(ctx);
        let logo = eframe::icon_data::from_png_bytes(LOGO).expect("the logo is a valid PNG");
        let size = [logo.width as usize, logo.height as usize];
        // Mipmaps keep the logo smooth when the taskbar shows it much smaller.
        let smooth = egui::TextureOptions {
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..egui::TextureOptions::LINEAR
        };
        let logo = egui::ColorImage::from_rgba_unmultiplied(size, &logo.rgba);
        Self {
            machine,
            tasks: Tasks::new(ctx.clone()),
            lang: Lang::of_system(),
            windows: Vec::new(),
            opened: 0,
            version: 0,
            clipboard: None,
            selected_icon: None,
            logo: ctx.load_texture("logo", logo, smooth),
            was_focused: true,
            #[cfg(feature = "dev")]
            dev: None,
        }
    }

    fn open(&mut self, content: Content, size: egui::Vec2) -> usize {
        self.opened += 1;
        let step = (self.opened % 6) as f32 * 28.0;
        self.windows.push(Window {
            id: Id::unique(("window", self.opened)),
            content,
            open: true,
            minimized: false,
            default_rect: Rect::from_min_size(pos2(130.0 + step, 24.0 + step), size),
            layer: None,
        });
        self.windows.len() - 1
    }

    /// Returns the index of the new window.
    pub fn open_terminal(&mut self) -> usize {
        let terminal = Terminal::new(self.lang);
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

    fn open_viewer(&mut self, path: VPath) {
        let title = path.name().unwrap_or_default().to_owned();
        let loading = explorer::load_text(&self.machine, &self.tasks, path);
        let viewer = Viewer {
            title,
            view: TextView::new(usize::MAX),
            loading,
        };
        self.open(Content::Viewer(viewer), vec2(620.0, 440.0));
    }

    fn launch(&mut self, icon: Icon) {
        match icon {
            Icon::Terminal => {
                self.open_terminal();
            }
            Icon::Folder => {
                self.open_explorer();
            }
            Icon::Clone => self.open_clone_form(),
            _ => {
                self.open(Content::About, vec2(420.0, 300.0));
            }
        }
    }

    pub fn run_in_terminal(&mut self, window: usize, line: &str) {
        if let Content::Terminal(t) = &mut self.windows[window].content {
            t.submit(line.to_owned(), &self.machine, self.lang, &self.tasks);
        }
    }

    /// Takes in the results of background work.
    fn update(&mut self, ctx: &egui::Context) {
        let mut changed = false;
        for window in &mut self.windows {
            match &mut window.content {
                Content::Terminal(t) => {
                    let outcome = t.update();
                    changed |= outcome.files_changed;
                    window.open &= !outcome.exit;
                }
                Content::Explorer(e) => changed |= e.update(self.lang).files_changed,
                Content::Viewer(v) => v.update(self.lang),
                Content::Clone(_) | Content::About => {}
            }
        }
        // Something else may have changed the files while the app was in the background.
        let focused = ctx.input(|i| i.focused);
        changed |= focused && !self.was_focused;
        self.was_focused = focused;
        self.version += u64::from(changed);

        self.windows.retain(|w| {
            if !w.open
                && let Content::Terminal(t) = &w.content
            {
                t.cancel();
            }
            w.open
        });
    }

    fn show_desktop(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        theme::wallpaper(ui.painter(), rect);
        if ui
            .interact(rect, Id::unique("desktop"), Sense::click())
            .clicked()
        {
            self.selected_icon = None;
        }
        let icons = [
            (Icon::Terminal, "Terminal"),
            (Icon::Folder, self.lang.t("Files", "Archivos")),
            (Icon::Clone, self.lang.t("Clone a repo", "Clonar un repo")),
            (Icon::About, self.lang.t("About", "Acerca de")),
        ];
        for (i, (icon, name)) in icons.into_iter().enumerate() {
            let cell = Rect::from_min_size(
                rect.min + vec2(14.0, 14.0 + i as f32 * 98.0),
                vec2(98.0, 90.0),
            );
            let response = ui.interact(cell, Id::unique(("icon", i)), Sense::click());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
            if self.selected_icon == Some(i) {
                ui.painter()
                    .rect_filled(cell, 10, egui::Color32::from_white_alpha(26));
            } else if response.hovered() {
                ui.painter()
                    .rect_filled(cell, 10, egui::Color32::from_white_alpha(13));
            }
            let square =
                Rect::from_center_size(cell.center_top() + vec2(0.0, 34.0), vec2(46.0, 46.0));
            theme::icon(ui.painter(), square, icon);
            ui.painter().text(
                cell.center_bottom() - vec2(0.0, 16.0),
                Align2::CENTER_CENTER,
                name,
                FontId::proportional(13.0),
                theme::TEXT,
            );
            if response.clicked() {
                self.selected_icon = Some(i);
            }
            let enter = response.has_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if response.double_clicked() || enter {
                self.launch(icon);
            }
        }
    }

    fn show_taskbar(&mut self, ui: &mut Ui) {
        let top = ui.ctx().top_layer_id();
        let mut launch = None;
        ui.horizontal_centered(|ui| {
            let logo = egui::Image::new(&self.logo).fit_to_exact_size(vec2(28.0, 28.0));
            if ui
                .add(egui::Button::image(logo).frame(false))
                .on_hover_text("PoofPC")
                .clicked()
            {
                launch = Some(Icon::About);
            }
            for (icon, name) in [
                (Icon::Terminal, "Terminal"),
                (Icon::Folder, self.lang.t("Files", "Archivos")),
                (Icon::Clone, self.lang.t("Clone a repo", "Clonar un repo")),
            ] {
                let (rect, response) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
                if response.hovered() {
                    ui.painter().rect_filled(rect, 7, theme::RAISED);
                }
                theme::icon(ui.painter(), rect.shrink(6.0), icon);
                if response.on_hover_text(name).clicked() {
                    launch = Some(icon);
                }
            }
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.show_clock(ui);
                let (code, other) = match self.lang {
                    Lang::En => ("EN", Lang::Es),
                    Lang::Es => ("ES", Lang::En),
                };
                let hint = self.lang.t("Cambiar a español", "Switch to English");
                if ui.button(code).on_hover_text(hint).clicked() {
                    self.lang = other;
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    self.show_window_buttons(ui, top);
                });
            });
        });
        if let Some(icon) = launch {
            self.launch(icon);
        }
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
            let title = RichText::new(window.title(self.lang)).size(12.5);
            let title = if window.minimized {
                title.weak()
            } else {
                title
            };
            let button = egui::Button::new(title)
                .truncate()
                .min_size(vec2(width, 30.0))
                .fill(if on_top {
                    theme::SELECTION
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
        for window in self.windows.iter_mut().filter(|w| !w.minimized) {
            let title = RichText::new(window.title(self.lang)).size(13.5).strong();
            let active = window.layer == top;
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
                        t.show(ui, window.id, active, &self.machine, self.lang, &self.tasks);
                    }
                    Content::Explorer(e) => {
                        let mut cx = explorer::Context {
                            machine: &self.machine,
                            lang: self.lang,
                            tasks: &self.tasks,
                            clipboard: &mut self.clipboard,
                            version: self.version,
                        };
                        if let Some(file) = e.show(ui, active, &mut cx) {
                            open_text = Some(file);
                        }
                    }
                    Content::Viewer(v) => {
                        if active && ui.input(|i| i.events.contains(&egui::Event::Copy)) {
                            ui.ctx().copy_text(v.view.selected_text());
                        }
                        v.view.show(ui, self.lang, |_| {});
                    }
                    Content::Clone(form) => {
                        if let Some(line) = form.show(ui, self.lang, self.machine.git.is_some()) {
                            clone = Some((window.id, line));
                        }
                    }
                    Content::About => show_about(ui, self.lang, &self.logo),
                });
            if let Some(shown) = shown {
                window.layer = Some(shown.response.layer_id);
            }
        }
        if let Some(path) = open_text {
            self.open_viewer(path);
        }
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
    fn title(&self, lang: Lang) -> String {
        match &self.content {
            Content::Terminal(_) => "Terminal".to_owned(),
            Content::Explorer(e) => {
                let name = e.folder().name().unwrap_or("C:\\");
                format!("{} – {name}", lang.t("Files", "Archivos"))
            }
            Content::Viewer(v) => v.title.clone(),
            Content::Clone(_) => lang
                .t("Clone a repository", "Clonar un repositorio")
                .to_owned(),
            Content::About => lang.t("About PoofPC", "Acerca de PoofPC").to_owned(),
        }
    }

    fn raise(&mut self, ctx: &egui::Context) {
        if let Some(layer) = self.layer {
            ctx.move_to_top(layer);
        }
        if let Content::Terminal(t) = &mut self.content {
            t.wants_focus = true;
        }
    }
}

impl Viewer {
    fn update(&mut self, lang: Lang) {
        let Some(task) = &self.loading else { return };
        let (results, done) = task.poll();
        if done {
            self.loading = None;
        }
        for result in results {
            match result {
                Ok((text, longer)) => {
                    for line in text.lines() {
                        self.view.push(Style::Normal, line);
                    }
                    if longer {
                        let note = lang.t(
                            "Only the first 1 MB is shown.",
                            "Solo se muestra el primer MB.",
                        );
                        self.view.push(Style::Dim, note);
                    }
                }
                Err(e) => self.view.push(Style::Error, &lang.fs_error(&e)),
            }
        }
    }
}

impl CloneForm {
    /// Returns the terminal command to run once the user confirms.
    fn show(&mut self, ui: &mut Ui, lang: Lang, has_git: bool) -> Option<String> {
        ui.label(lang.t(
            "Address of a public repository:",
            "Dirección de un repositorio público:",
        ));
        let edit = TextEdit::singleline(&mut self.url)
            .hint_text("https://github.com/owner/project")
            .desired_width(f32::INFINITY)
            .margin(vec2(8.0, 6.0));
        let response = ui.add(edit);
        if std::mem::take(&mut self.wants_focus) {
            response.request_focus();
        }
        let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.checkbox(
            &mut self.full_history,
            lang.t("Full history (slower)", "Historial completo (más lento)"),
        );
        let url = self.url.trim().to_owned();
        let refusal = git::filter(&["clone".to_owned(), url.clone()]).err();
        ui.add_space(4.0);
        let mut confirmed = enter;
        ui.horizontal(|ui| {
            let button = egui::Button::new(lang.t("Clone", "Clonar"));
            confirmed |= ui
                .add_enabled(refusal.is_none() && has_git, button)
                .clicked();
            if !has_git {
                let text = lang.t(
                    "Git is not installed on this PC.",
                    "Git no está instalado en este PC.",
                );
                ui.colored_label(theme::WARM, text);
            } else if let Some(refusal) = refusal.as_ref().filter(|_| !url.is_empty()) {
                ui.colored_label(theme::WARM, lang.git_refusal(refusal));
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

fn show_about(ui: &mut Ui, lang: Lang, logo: &egui::TextureHandle) {
    ui.vertical_centered(|ui| {
        ui.add_space(6.0);
        ui.add(egui::Image::new(logo).fit_to_exact_size(vec2(76.0, 76.0)));
        ui.heading("PoofPC");
        ui.weak(format!("{} {}", lang.t("Version", "Versión"), env!("CARGO_PKG_VERSION")));
        ui.add_space(6.0);
        ui.label(lang.t(
            "A tiny disposable PC. Close it and poof, it's gone.",
            "Un PC diminuto de usar y tirar. Ciérralo y, puf, desaparece.",
        ));
        ui.add_space(6.0);
        ui.weak(lang.t(
            "This is not a virtual machine or a security sandbox. It never runs the files you keep in it, \
             and closing it is normal deletion, not secure erasure.",
            "No es una máquina virtual ni un entorno aislado de seguridad. Nunca ejecuta los archivos que guardas, \
             y al cerrarlo se borran de forma normal, no con un borrado seguro.",
        ));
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
        });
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

    /// The window is closing. `main` deletes the session once it is gone.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.tasks.cancel_all();
    }
}

/// The whole interface, driven by simulated mouse and keyboard input without a real window.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell;
    use eframe::egui::{Event, Modifiers, PointerButton, Pos2, RawInput};
    use std::time::Instant;

    struct Desk {
        _tmp: tempfile::TempDir,
        root: std::path::PathBuf,
        ctx: egui::Context,
        app: App,
        time: f64,
        shapes: Vec<egui::epaint::ClippedShape>,
        copied: String,
    }

    fn desk() -> Desk {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap().join("files");
        std::fs::create_dir(&root).unwrap();
        let machine = Machine {
            root: root.clone(),
            address: shell::random_address(),
            git: git::find(),
        };
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, machine);
        app.lang = Lang::En;
        let mut desk = Desk {
            _tmp: tmp,
            root,
            ctx,
            app,
            time: 0.0,
            shapes: Vec::new(),
            copied: String::new(),
        };
        desk.frame(vec![]);
        desk
    }

    impl Desk {
        fn frame(&mut self, mut events: Vec<Event>) {
            let modifiers = events.iter().find_map(|e| match e {
                Event::Key { modifiers, .. } | Event::PointerButton { modifiers, .. } => {
                    Some(*modifiers)
                }
                _ => None,
            });
            events.insert(0, Event::ModifiersChanged(modifiers.unwrap_or_default()));
            self.time += 0.05;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100.0, 700.0))),
                time: Some(self.time),
                focused: true,
                events,
                ..Default::default()
            };
            let app = &mut self.app;
            let mut output = self.ctx.run_ui(input, |ui| {
                app.update(ui.ctx());
                app.draw(ui);
            });
            output.textures_delta.clear();
            self.shapes = output.shapes;
            for command in output.platform_output.commands {
                if let egui::OutputCommand::CopyText(text) = command {
                    self.copied = text;
                }
            }
        }

        fn key(&mut self, key: Key, modifiers: Modifiers) {
            for pressed in [true, false] {
                self.frame(vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                }]);
            }
        }

        fn typed(&mut self, text: &str) {
            self.frame(vec![Event::Text(text.to_owned())]);
        }

        fn button(&mut self, at: Pos2, button: PointerButton, pressed: bool, modifiers: Modifiers) {
            self.frame(vec![
                Event::PointerMoved(at),
                Event::PointerButton {
                    pos: at,
                    button,
                    pressed,
                    modifiers,
                },
            ]);
        }

        fn click(&mut self, at: Pos2) {
            self.click_with(at, PointerButton::Primary, Modifiers::NONE);
            // Far enough apart from the next click not to count as a double click.
            self.time += 1.0;
        }

        fn click_with(&mut self, at: Pos2, button: PointerButton, modifiers: Modifiers) {
            self.frame(vec![Event::PointerMoved(at)]);
            self.button(at, button, true, modifiers);
            self.button(at, button, false, modifiers);
        }

        fn double_click(&mut self, at: Pos2) {
            self.click_with(at, PointerButton::Primary, Modifiers::NONE);
            self.click_with(at, PointerButton::Primary, Modifiers::NONE);
            self.time += 1.0;
            self.frame(vec![]);
        }

        /// Every visible text and its position. The last match is the topmost one.
        fn texts(&self) -> Vec<(String, Pos2)> {
            fn collect(shape: &egui::Shape, clip: Rect, out: &mut Vec<(String, Pos2)>) {
                match shape {
                    egui::Shape::Text(t) => {
                        let center = t.visual_bounding_rect().center();
                        if clip.contains(center) {
                            out.push((t.galley.text().to_owned(), center));
                        }
                    }
                    egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, clip, out)),
                    _ => {}
                }
            }
            let mut out = Vec::new();
            for s in &self.shapes {
                collect(&s.shape, s.clip_rect, &mut out);
            }
            out
        }

        fn sees(&self, text: &str) -> bool {
            self.texts().iter().any(|(t, _)| t.contains(text))
        }

        /// Waits until background work has made `text` visible, and returns where it is.
        fn find(&mut self, text: &str) -> Pos2 {
            self.wait(text, |d| d.sees(text));
            let texts = self.texts();
            let exact = texts.iter().rev().find(|(t, _)| t == text);
            exact
                .or(texts.iter().rev().find(|(t, _)| t.contains(text)))
                .unwrap()
                .1
        }

        fn wait(&mut self, what: &str, ready: impl Fn(&Self) -> bool) {
            let end = Instant::now() + Duration::from_secs(10);
            while !ready(self) {
                assert!(
                    Instant::now() < end,
                    "waiting for {what:?}, saw {:?}",
                    self.texts()
                );
                std::thread::sleep(Duration::from_millis(2));
                self.frame(vec![]);
            }
        }

        fn command(&mut self, line: &str) {
            self.typed(line);
            self.key(Key::Enter, Modifiers::NONE);
            self.wait("an idle terminal", |d| {
                d.app
                    .windows
                    .iter()
                    .all(|w| !matches!(&w.content, Content::Terminal(t) if t.is_busy()))
            });
            self.frame(vec![]);
            self.frame(vec![]);
        }

        fn open_from_desktop(&mut self, name: &str) {
            // The desktop is painted first, so its icons are the first match.
            let texts = self.texts();
            let at = texts.iter().find(|(t, _)| t == name).unwrap().1;
            self.double_click(at);
            self.frame(vec![]);
        }
    }

    #[test]
    fn typing_in_the_terminal_updates_an_open_explorer() {
        let mut d = desk();
        d.open_from_desktop("Files");
        d.find("This folder is empty");
        d.app.open_terminal();
        d.frame(vec![]);
        d.frame(vec![]);
        d.command("mkdir fresh");
        d.app.windows[1].minimized = true;
        d.find("fresh");
        assert!(d.root.join("fresh").is_dir());
    }

    #[test]
    fn tab_completes_and_arrows_recall_history() {
        let mut d = desk();
        std::fs::create_dir(d.root.join("my docs")).unwrap();
        d.open_from_desktop("Terminal");
        d.typed("cd m");
        d.key(Key::Tab, Modifiers::NONE);
        d.find("cd \"my docs\"");
        d.command("");
        d.find("C:\\my docs> ");
        d.command("echo one");
        d.key(Key::ArrowUp, Modifiers::NONE);
        d.key(Key::ArrowUp, Modifiers::NONE);
        d.find("cd \"my docs\"");
    }

    #[test]
    fn ctrl_c_cancels_a_running_command_and_copies_a_selection() {
        let mut d = desk();
        d.open_from_desktop("Terminal");
        // Nothing answers at this private address, so the clone runs until it is cancelled.
        d.typed("git clone https://10.255.255.1/a/b");
        d.key(Key::Enter, Modifiers::NONE);
        d.find("Cancel");
        d.frame(vec![Event::Copy]);
        d.find("Cancelled. The partial clone was deleted.");
        assert_eq!(std::fs::read_dir(&d.root).unwrap().count(), 0);

        d.command("echo select this");
        let texts = d.texts();
        let line = texts.iter().find(|(t, _)| t == "select this").unwrap().1;
        d.button(
            line - vec2(300.0, 0.0),
            PointerButton::Primary,
            true,
            Modifiers::NONE,
        );
        let start = line - vec2(45.0, 0.0);
        d.button(start, PointerButton::Primary, false, Modifiers::NONE);
        d.button(start, PointerButton::Primary, true, Modifiers::NONE);
        d.frame(vec![Event::PointerMoved(line + vec2(60.0, 0.0))]);
        d.button(
            line + vec2(200.0, 0.0),
            PointerButton::Primary,
            false,
            Modifiers::NONE,
        );
        d.frame(vec![Event::Copy]);
        assert!(
            "select this".ends_with(&d.copied) && !d.copied.is_empty(),
            "{:?}",
            d.copied
        );
    }

    #[test]
    fn explorer_opens_folders_and_text_files() {
        let mut d = desk();
        std::fs::create_dir(d.root.join("docs")).unwrap();
        std::fs::write(d.root.join(r"docs\note.txt"), "hello from a file").unwrap();
        d.open_from_desktop("Files");
        let folder = d.find("docs");
        d.double_click(folder);
        d.find("C:\\docs");
        let file = d.find("note.txt");
        d.double_click(file);
        d.find("hello from a file");
        d.app.windows.pop();
        d.frame(vec![]);
        d.key(Key::Backspace, Modifiers::NONE);
        d.find("docs");
    }

    #[test]
    fn explorer_deletes_only_after_confirmation() {
        let mut d = desk();
        std::fs::write(d.root.join("a.txt"), "x").unwrap();
        std::fs::write(d.root.join("b.txt"), "x").unwrap();
        d.open_from_desktop("Files");
        let file = d.find("a.txt");
        d.click(file);
        d.key(Key::Delete, Modifiers::NONE);
        d.find("There is no recycle bin");
        d.key(Key::Escape, Modifiers::NONE);
        assert!(d.root.join("a.txt").exists());
        d.key(Key::Delete, Modifiers::NONE);
        d.find("There is no recycle bin");
        let delete = d.find("Delete");
        d.click(delete);
        d.find("Items: 1");
        assert!(!d.root.join("a.txt").exists() && d.root.join("b.txt").exists());
    }

    #[test]
    fn explorer_renames_copies_and_moves() {
        let mut d = desk();
        std::fs::create_dir(d.root.join("box")).unwrap();
        std::fs::write(d.root.join("a.txt"), "x").unwrap();
        d.open_from_desktop("Files");
        let file = d.find("a.txt");
        d.click(file);
        d.key(Key::F2, Modifiers::NONE);
        d.frame(vec![]);
        d.key(Key::A, Modifiers::COMMAND);
        d.typed("b.txt");
        d.key(Key::Enter, Modifiers::NONE);
        d.wait("the rename", |d| d.root.join("b.txt").exists());

        let file = d.find("b.txt");
        d.click(file);
        d.frame(vec![Event::Copy]);
        d.frame(vec![Event::Paste("x".into())]);
        d.find("b (2).txt");

        let file = d.find("b.txt");
        d.click(file);
        d.frame(vec![Event::Cut]);
        let folder = d.find("box");
        d.double_click(folder);
        d.find("This folder is empty");
        d.frame(vec![Event::Paste("x".into())]);
        d.wait("the move", |d| d.root.join(r"box\b.txt").exists());
        assert!(!d.root.join("b.txt").exists() && d.root.join("b (2).txt").exists());
    }

    #[test]
    fn a_context_menu_creates_folders_and_the_language_can_be_switched() {
        let mut d = desk();
        d.open_from_desktop("Files");
        let empty = d.find("This folder is empty");
        d.click_with(
            empty + vec2(0.0, 60.0),
            PointerButton::Secondary,
            Modifiers::NONE,
        );
        d.frame(vec![]);
        let item = d.find("New folder");
        d.click(item);
        d.wait("the folder", |d| d.root.join("New folder").is_dir());
        let language = d.find("EN");
        d.click(language);
        d.find("Archivos");
    }

    #[test]
    fn the_clone_form_only_accepts_public_https_addresses() {
        let mut d = desk();
        d.open_from_desktop("Clone a repo");
        d.frame(vec![]);
        d.typed("git@github.com:me/repo");
        d.key(Key::Enter, Modifiers::NONE);
        d.find("Only public https://");
        assert_eq!(d.app.windows.len(), 1);
        assert!(matches!(d.app.windows[0].content, Content::Clone(_)));
    }

    #[test]
    fn windows_minimise_from_the_taskbar_and_exit_closes_the_terminal() {
        let mut d = desk();
        d.open_from_desktop("Terminal");
        d.find("PoofPC terminal.");
        let button = d
            .texts()
            .iter()
            .rfind(|(t, p)| t == "Terminal" && p.y > 650.0)
            .unwrap()
            .1;
        d.click(button);
        d.frame(vec![]);
        assert!(!d.sees("PoofPC terminal."));
        d.click(button);
        d.find("PoofPC terminal.");
        d.frame(vec![]);
        d.typed("exit");
        d.key(Key::Enter, Modifiers::NONE);
        d.wait("the window to close", |d| d.app.windows.is_empty());
    }
}
