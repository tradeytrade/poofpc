//! The browser window: toolbar, start page, downloads and the place where the web engine draws.
//!
//! The engine draws above everything of egui. While something of PoofPC's own covers the page, the
//! engine is hidden and a picture of the page takes its place.

use crate::downloads;
use crate::fsops::FsError;
use crate::shell::{self, Machine};
use crate::tasks::{Task, Tasks};
use crate::text_field;
use crate::theme::{self, Glyph};
use crate::vpath::VPath;
use crate::webview::{Download, Engine, Event, Failure, HOME, Page, Progress};
use eframe::egui::{self, Align2, Context, FontId, Id, Key, LayerId, Pos2, Rect, Sense, Ui, vec2};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const SEARCH: &str = "https://duckduckgo.com/?q=";
const KEPT: &str = "Cookies and history are kept until you close PoofPC.";
/// How long the page may stay above a menu while its picture is being taken.
const PATIENCE: Duration = Duration::from_millis(250);

/// When a picture is given up.
const LATEST_PICTURE: Duration = Duration::from_secs(10);

/// One for the whole app. It outlives its window, so that cookies survive closing the window.
pub struct Browser {
    /// The window that the engine draws in. There is none in tests.
    parent: Option<isize>,
    data: PathBuf,
    engine: Option<Engine>,
    page: Page,
    /// What to open once the engine is ready.
    waiting: Option<String>,
    address: String,
    wants_address: bool,
    note: String,
    downloads: Vec<Saving>,
    choosing: Option<Task<Result<(VPath, PathBuf), FsError>>>,
    /// Where the page belongs in this frame, if it is visible.
    place: Option<Rect>,
    cover: Cover,
    /// How long the page may stay above a menu while its picture is being taken.
    patience: Duration,
    picture: Option<egui::TextureHandle>,
    /// The page has the keyboard, or gets it back when PoofPC returns to the front.
    page_has_focus: bool,
    was_focused: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Cover {
    None,
    /// The page is still visible while its picture is being taken.
    Freezing(Instant),
    Frozen,
}

struct Saving {
    download: Download,
    name: String,
    path: Option<VPath>,
    /// Why it could not start.
    error: Option<String>,
    progress: Progress,
}

#[derive(Default)]
pub struct Outcome {
    pub files_changed: bool,
    /// The user clicked into the page, so its window belongs in front.
    pub clicked: bool,
}

/// What a line typed into the address bar opens. `None` for addresses that are not from the web.
fn destination(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let lower = typed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(typed.to_owned());
    }
    let search = || Some(format!("{SEARCH}{}", percent_encode(typed)));
    if typed.contains(char::is_whitespace) {
        return search();
    }
    let host = typed.split(['/', '?', '#']).next().unwrap_or_default();
    let (name, port) = match host.rsplit_once(':') {
        Some((name, port)) if !name.ends_with(':') && port.parse::<u16>().is_ok() => (name, true),
        _ => (host, false),
    };
    let is_ip =
        name.parse::<std::net::Ipv4Addr>().is_ok() || name.starts_with('[') && name.ends_with(']');
    if is_ip || name.eq_ignore_ascii_case("localhost") {
        return Some(format!("http://{typed}"));
    }
    let label = |l: &str| !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '-');
    let last = name.rsplit('.').next().unwrap_or_default();
    let is_domain = name.contains('.')
        && name.split('.').all(label)
        && last.chars().count() > 1
        && !last.starts_with(|c: char| c.is_ascii_digit());
    if is_domain || port && label(name) {
        return Some(format!("https://{typed}"));
    }
    match typed.split_once(':') {
        Some((scheme, rest))
            if scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
                && !rest.starts_with(':') =>
        {
            None
        }
        _ => search(),
    }
}

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte.into());
            }
            _ => out += &format!("%{byte:02X}"),
        }
    }
    out
}

/// Whether anything visible lies above `rect`, which belongs to `layer`.
fn is_covered(ctx: &Context, layer: LayerId, rect: Rect) -> bool {
    ctx.memory(|m| {
        let above = m.layer_ids().skip_while(|l| *l != layer).skip(1);
        // A question to the user blocks everything below it.
        m.top_modal_layer().is_some()
            || above
                .filter(|l| m.areas().is_visible(l))
                .filter_map(|l| m.area_rect(l.id))
                .any(|r| r.intersects(rect))
    })
}

impl Browser {
    pub fn new(parent: Option<isize>, data: PathBuf) -> Self {
        Self {
            parent,
            data,
            engine: None,
            page: Page::default(),
            waiting: None,
            address: String::new(),
            wants_address: false,
            note: String::new(),
            downloads: Vec::new(),
            choosing: None,
            place: None,
            cover: Cover::None,
            patience: PATIENCE,
            picture: None,
            page_has_focus: false,
            was_focused: true,
        }
    }

    /// Starts the engine, unless it is running already.
    pub fn open(&mut self, ctx: &Context) {
        let failed = self.engine.as_ref().is_some_and(|e| e.failure().is_some());
        if let Some(parent) = self.parent
            && (self.engine.is_none() || failed)
        {
            let ctx = ctx.clone();
            let wake = move |within| ctx.request_repaint_after(within);
            self.engine = Some(Engine::start(parent, &self.data, wake));
        }
        self.wants_address = true;
    }

    /// Opens an address of the web, now or as soon as the engine is ready.
    pub fn go(&mut self, address: String) {
        self.note.clear();
        match self.engine.as_ref().filter(|e| e.is_ready()) {
            Some(engine) => engine.go(&address),
            None => self.waiting = Some(address),
        }
        self.wants_address = false;
        self.page_has_focus = true;
    }

    /// The window was closed. The engine stays, with an empty page.
    pub fn leave(&mut self) {
        if let Some(engine) = &self.engine {
            engine.go(HOME);
        }
        self.waiting = None;
        self.note.clear();
    }

    pub fn is_running(&self) -> bool {
        self.engine.as_ref().is_some_and(Engine::is_ready)
    }

    /// Ends the engine and everything it runs. Opening the browser again starts a new one.
    pub fn end(&mut self) {
        let data = self.data.clone();
        let Some(processes) = self.engine.as_ref().and_then(Engine::retire) else {
            return;
        };
        self.renew(data);
        // The next engine waits for these before it uses the same data.
        processes.expect();
        std::thread::spawn(move || processes.end(Duration::from_secs(3)));
    }

    /// Starts over with other data. Returns the old engine, which has to be retired.
    pub fn renew(&mut self, data: PathBuf) -> Option<Engine> {
        std::mem::replace(self, Self::new(self.parent, data)).engine
    }

    /// Hides the window of the app at once, because closing the engine takes a moment.
    pub fn close(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
        if let Some(parent) = self.parent {
            // SAFETY: the window still exists and belongs to this thread.
            unsafe { ShowWindow(parent as *mut _, SW_HIDE) };
        }
        if let Some(engine) = self.engine.take() {
            engine.close();
        }
    }

    /// A screenshot of the app does not include the page itself, only the picture behind it.
    #[cfg(feature = "dev")]
    pub fn take_picture(&mut self) {
        self.picture = None;
        if let Some(engine) = &self.engine {
            engine.capture();
        }
    }

    #[cfg(feature = "dev")]
    pub fn has_picture(&self) -> bool {
        self.picture.is_some()
    }

    pub fn title(&self) -> &str {
        if self.is_home() || self.page.title.is_empty() {
            "Browser"
        } else {
            &self.page.title
        }
    }

    fn is_home(&self) -> bool {
        self.page.address == HOME || self.page.address.is_empty()
    }

    /// Takes in what has happened since the last frame.
    pub fn update(&mut self, ctx: &Context, machine: &Machine, tasks: &Tasks) -> Outcome {
        let mut outcome = Outcome::default();
        self.place = None;
        let Some(engine) = &self.engine else {
            return outcome;
        };
        engine.update();
        for event in engine.events() {
            match event {
                Event::Ready => {
                    if let Some(address) = self.waiting.take().filter(|_| engine.is_ready()) {
                        engine.go(&address);
                    }
                }
                Event::Focused => {
                    self.page_has_focus = true;
                    outcome.clicked = true;
                    ctx.memory_mut(|m| {
                        if let Some(id) = m.focused() {
                            m.surrender_focus(id);
                        }
                    });
                }
                Event::WantsAddress => {
                    engine.unfocus();
                    self.page_has_focus = false;
                    self.wants_address = true;
                }
                Event::Blocked => {
                    "Only http and https pages can be opened.".clone_into(&mut self.note);
                }
                Event::Download(download) => self.downloads.push(Saving {
                    name: downloads::safe_name(&download.suggested),
                    download,
                    path: None,
                    error: None,
                    progress: Progress::Running {
                        received: 0,
                        total: None,
                    },
                }),
                Event::Picture(image) => {
                    if let Ok(image) = eframe::icon_data::from_png_bytes(&image) {
                        let size = [image.width as usize, image.height as usize];
                        let image = egui::ColorImage::from_rgba_unmultiplied(size, &image.rgba);
                        let look = egui::TextureOptions::LINEAR;
                        self.picture = Some(ctx.load_texture("page", image, look));
                    }
                    if self.cover != Cover::None {
                        self.cover = Cover::Frozen;
                    }
                }
                Event::Cleared(done) => {
                    let text = if done {
                        "Browsing data cleared."
                    } else {
                        "The browsing data could not be cleared."
                    };
                    text.clone_into(&mut self.note);
                }
            }
        }
        let page = engine.page();
        if page.address != self.page.address {
            // The address of the start page means nothing to the user.
            let shown = Some(&page.address).filter(|a| *a != HOME);
            self.address = shown.cloned().unwrap_or_default();
        }
        self.page = page;

        let (focused, pressed) = ctx.input(|i| (i.focused, i.pointer.any_pressed()));
        if pressed && self.page_has_focus {
            self.page_has_focus = false;
            engine.unfocus();
        }
        if focused && !self.was_focused && self.page_has_focus && self.cover == Cover::None {
            engine.focus();
        }
        self.was_focused = focused;

        outcome.files_changed = self.update_downloads(machine, tasks);
        outcome
    }

    /// Returns whether a download has finished.
    fn update_downloads(&mut self, machine: &Machine, tasks: &Tasks) -> bool {
        // One at a time finds its place on the disk, so that no two get the same.
        let is_new = |d: &&mut Saving| d.path.is_none() && d.error.is_none();
        if let Some(result) = self.choosing.as_ref().and_then(Task::result) {
            self.choosing = None;
            if let Some(saving) = self.downloads.iter_mut().find(is_new) {
                match result {
                    Some(Ok((path, real))) => {
                        saving.download.save_to(Some(&real));
                        path.name().unwrap_or_default().clone_into(&mut saving.name);
                        saving.path = Some(path);
                    }
                    result => {
                        saving.download.save_to(None);
                        let error = result.and_then(Result::err).unwrap_or(FsError::Cancelled);
                        saving.error = Some(error.to_string());
                    }
                }
            }
        }
        if self.choosing.is_none()
            && let Some(saving) = self.downloads.iter_mut().find(is_new)
        {
            let name = saving.name.clone();
            let taking: Vec<VPath> = self
                .downloads
                .iter()
                .filter_map(|d| d.path.clone())
                .collect();
            let root = machine.root.clone();
            let work = move |_: &_, emit: &mut dyn FnMut(_)| {
                emit(downloads::choose(&root, &name, &taking));
            };
            self.choosing = tasks.start(work).ok();
        }
        let mut finished = false;
        for saving in self.downloads.iter_mut().filter(|d| d.path.is_some()) {
            let progress = saving.download.progress();
            finished |= progress == Progress::Done && saving.progress != Progress::Done;
            saving.progress = progress;
        }
        finished
    }

    pub fn show(&mut self, ui: &mut Ui) {
        self.show_toolbar(ui);
        self.show_footer(ui);
        let failure = self.engine.as_ref().and_then(Engine::failure);
        if let Some(failure) = failure {
            self.show_failure(ui, &failure);
        } else if self.is_home() {
            self.show_start_page(ui);
        } else {
            let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click());
            self.place = Some(rect);
            ui.painter().rect_filled(rect, 0, theme::NIGHT);
            if let Some(picture) = &self.picture {
                let size = picture.resolution_vec2() / ui.ctx().pixels_per_point();
                let whole = Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0));
                let at = Rect::from_min_size(rect.min, size);
                let painter = ui.painter().with_clip_rect(rect);
                painter.image(picture.id(), at, whole, egui::Color32::WHITE);
            }
            // Only the picture can be clicked. The real page gets its clicks from Windows.
            if response.clicked() {
                self.page_has_focus = true;
            }
        }
    }

    fn show_toolbar(&mut self, ui: &mut Ui) {
        let ready = self.engine.as_ref().is_some_and(Engine::is_ready);
        let mut action: Option<fn(&Engine)> = None;
        ui.horizontal(|ui| {
            let (page, home) = (&self.page, self.is_home());
            let mut button = |enabled, glyph, name: &str, act: fn(&Engine)| {
                // Without a tooltip, which would cover the page.
                if theme::glyph_button(ui, ready && enabled, glyph, name).clicked() {
                    action = Some(act);
                }
            };
            button(page.can_go_back, Glyph::Left, "Back", Engine::back);
            button(
                page.can_go_forward,
                Glyph::Right,
                "Forward",
                Engine::forward,
            );
            if page.loading {
                button(true, Glyph::Stop, "Stop", Engine::stop);
            } else {
                button(!home, Glyph::Refresh, "Reload", Engine::reload);
            }
            button(!home, Glyph::Home, "Home", |e| e.go(HOME));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let clear = egui::Button::new("Clear browsing data");
                if ui.add_enabled(ready, clear).clicked() {
                    self.clear_data();
                }
                self.show_address(ui);
            });
        });
        ui.add_space(2.0);
        if let (Some(engine), Some(act)) = (&self.engine, action) {
            act(engine);
        }
    }

    fn clear_data(&mut self) {
        if let Some(engine) = &self.engine {
            engine.go(HOME);
            engine.clear_data();
            "Clearing…".clone_into(&mut self.note);
        }
    }

    fn show_address(&mut self, ui: &mut Ui) {
        let id = Id::unique("browser address");
        let response = text_field::show(ui, id, &mut self.address, |ui, edit| {
            let edit = edit.hint_text("Search with DuckDuckGo or type an address");
            ui.add(edit.desired_width(f32::INFINITY).margin(vec2(8.0, 5.0)))
        });
        if std::mem::take(&mut self.wants_address) {
            response.request_focus();
        }
        if response.gained_focus() {
            text_field::select_all(ui.ctx(), id, &self.address);
        }
        if response.lost_focus() {
            let entered = ui.input(|i| i.key_pressed(Key::Enter));
            if entered && !self.address.trim().is_empty() {
                match destination(&self.address) {
                    Some(address) => self.go(address),
                    None => {
                        "Only http and https pages can be opened.".clone_into(&mut self.note);
                    }
                }
            } else if ui.input(|i| i.key_pressed(Key::Escape)) && !self.is_home() {
                self.address.clone_from(&self.page.address);
            }
        }
    }

    fn show_footer(&mut self, ui: &mut Ui) {
        egui::Panel::bottom(ui.scope_id().with("footer"))
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 4)))
            .show(ui, |ui| {
                self.downloads
                    .retain_mut(|saving| show_download(ui, saving));
                ui.horizontal(|ui| {
                    if self.note.is_empty() {
                        ui.weak(KEPT);
                    } else {
                        ui.colored_label(theme::SAND, &self.note);
                    }
                });
            });
    }

    fn show_start_page(&self, ui: &mut Ui) {
        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, Sense::hover());
        ui.painter().rect_filled(rect, 8, theme::NIGHT);
        let icon = Rect::from_center_size(rect.center() - vec2(0.0, 44.0), vec2(64.0, 64.0));
        theme::icon(ui.painter(), icon, theme::Icon::Browser);
        let starting =
            self.engine.as_ref().is_some_and(|e| !e.is_ready()) || self.waiting.is_some();
        for (y, size, color, text) in [
            (
                8.0,
                18.0,
                theme::TEXT,
                if starting {
                    "Starting…"
                } else {
                    "Disposable browser"
                },
            ),
            (
                34.0,
                13.5,
                theme::DIM,
                "Close PoofPC and everything it stored is gone.",
            ),
            (
                54.0,
                13.5,
                theme::DIM,
                "It is not anonymous: websites still see your IP address.",
            ),
        ] {
            ui.painter().text(
                rect.center() + vec2(0.0, y),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(size),
                color,
            );
        }
    }

    fn show_failure(&mut self, ui: &mut Ui, failure: &Failure) {
        let text = match failure {
            Failure::Missing => {
                "The browser needs Microsoft Edge WebView2, which is not installed on this PC.\n\
                 You can get it at https://developer.microsoft.com/microsoft-edge/webview2\n\
                 Everything else in PoofPC works without it."
            }
            Failure::Unsafe => {
                "The browser cannot keep its data inside this session, so it does not start."
            }
            Failure::Outside => "The browser did not start as a part of PoofPC. Try again.",
            Failure::Crashed => "The browser stopped unexpectedly.",
            Failure::Other(e) => &format!("The browser could not start ({e})."),
        };
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.3);
            ui.label(text);
            ui.add_space(8.0);
            if ui.button("Try again").clicked() {
                self.open(ui.ctx());
            }
        });
    }

    /// Puts the real page where `show` left room for it, unless something of the app covers it.
    /// Comes after everything else of the frame. `layer` is the browser window.
    pub fn arrange(&mut self, ctx: &Context, layer: Option<LayerId>) {
        let Some(engine) = &self.engine else { return };
        let place = self.place.filter(|r| r.width() >= 1.0 && r.height() >= 1.0);
        let minimized = ctx.input(|i| i.viewport().minimized == Some(true));
        let (Some(layer), Some(rect), false) = (layer, place, minimized) else {
            engine.place(None);
            self.cover = Cover::None;
            self.picture = None;
            return;
        };
        let scale = ctx.pixels_per_point();
        let pixels = [rect.left(), rect.top(), rect.right(), rect.bottom()];
        let pixels = pixels.map(|p| (p * scale).round() as i32);
        if !is_covered(ctx, layer, rect) {
            engine.place(Some(pixels));
            if self.cover != Cover::None {
                self.cover = Cover::None;
                if self.page_has_focus {
                    engine.focus();
                }
            }
            return;
        }
        match self.cover {
            Cover::None => {
                engine.place(Some(pixels));
                engine.capture();
                self.cover = Cover::Freezing(Instant::now());
                ctx.request_repaint_after(self.patience);
            }
            Cover::Freezing(since) if since.elapsed() < self.patience => {
                ctx.request_repaint_after(self.patience - since.elapsed());
            }
            // A hidden page never finishes its picture, so it waits for it outside the window.
            Cover::Freezing(since) if since.elapsed() < LATEST_PICTURE => {
                let [left, top, right, bottom] = pixels;
                engine.place(Some([left - right - 1, top, -1, bottom]));
                engine.unfocus();
                ctx.request_repaint_after(LATEST_PICTURE - since.elapsed());
            }
            _ => {
                self.cover = Cover::Frozen;
                engine.place(None);
            }
        }
    }
}

/// Returns whether the download stays in the list.
fn show_download(ui: &mut Ui, saving: &mut Saving) -> bool {
    let mut keep = true;
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let running = matches!(saving.progress, Progress::Running { .. });
            if running && saving.error.is_none() {
                if ui.small_button("Cancel").clicked() {
                    saving.download.cancel();
                    if saving.path.is_none() {
                        saving.error = Some(FsError::Cancelled.to_string());
                    }
                }
            } else if ui.small_button("Hide").clicked() {
                keep = false;
            }
            if let Progress::Running {
                received,
                total: Some(total),
            } = saving.progress
                && saving.error.is_none()
            {
                let part = received as f32 / total as f32;
                let bar = egui::ProgressBar::new(part).fill(theme::selection());
                ui.add(bar.desired_width(140.0).show_percentage());
            }
            let state = match (&saving.error, saving.progress) {
                (Some(error), _) => error.clone(),
                (None, Progress::Running { received, total }) => match total {
                    Some(total) => format!("{} of {}", shell::size(received), shell::size(total)),
                    None => shell::size(received),
                },
                (None, Progress::Done) => "saved in C:\\Downloads".to_owned(),
                (None, Progress::Cancelled) => FsError::Cancelled.to_string(),
                (None, Progress::Failed) => "the download failed".to_owned(),
            };
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(format!("{}  ·  {state}", saving.name)).truncate());
            });
        });
    });
    keep
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_bar_opens_addresses_and_searches_for_the_rest() {
        for (typed, opened) in [
            ("https://example.com/a?b#c", "https://example.com/a?b#c"),
            (" HTTP://example.com ", "HTTP://example.com"),
            ("example.com", "https://example.com"),
            (
                "sub.example.com:8080/x y".trim_end_matches(" y"),
                "https://sub.example.com:8080/x",
            ),
            ("español.es/ñandú", "https://español.es/ñandú"),
            ("localhost:5173/", "http://localhost:5173/"),
            ("LOCALHOST", "http://LOCALHOST"),
            ("127.0.0.1:3000", "http://127.0.0.1:3000"),
            ("[::1]:3000", "http://[::1]:3000"),
            ("devbox:3000", "https://devbox:3000"),
            ("weather", "https://duckduckgo.com/?q=weather"),
            (
                "what is rust?",
                "https://duckduckgo.com/?q=what%20is%20rust%3F",
            ),
            (
                "canción & más",
                "https://duckduckgo.com/?q=canci%C3%B3n%20%26%20m%C3%A1s",
            ),
            (
                "note: file.txt",
                "https://duckduckgo.com/?q=note%3A%20file.txt",
            ),
            ("std::fs", "https://duckduckgo.com/?q=std%3A%3Afs"),
            ("3.14", "https://duckduckgo.com/?q=3.14"),
            (
                "me@example.com",
                "https://duckduckgo.com/?q=me%40example.com",
            ),
        ] {
            assert_eq!(destination(typed).as_deref(), Some(opened), "{typed:?}");
        }
        for typed in [
            "file:///C:/Windows/win.ini",
            "FILE:C:/x",
            r"C:\Windows",
            "javascript:alert(1)",
            "data:text/html,hi",
            "mailto:me@example.com",
            "ms-settings:privacy",
            "edge://settings",
            "view-source:https://example.com",
            "about:blank",
            "ftp://example.com",
        ] {
            assert_eq!(destination(typed), None, "{typed:?}");
        }
    }

    #[test]
    fn only_what_lies_above_the_page_covers_it() {
        let ctx = Context::default();
        let page = Rect::from_min_size(egui::pos2(100.0, 100.0), vec2(200.0, 200.0));
        let covered = |windows: &[(&'static str, f32)], modal: bool| {
            let mut layers = Vec::new();
            for _ in 0..3 {
                layers.clear();
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    for (name, x) in windows {
                        let area = egui::Area::new(Id::unique(name))
                            .order(egui::Order::Middle)
                            .fixed_pos(egui::pos2(*x, 120.0))
                            .show(ui.ctx(), |ui| ui.allocate_space(vec2(50.0, 50.0)));
                        layers.push(area.response.layer_id);
                    }
                    if modal {
                        egui::Modal::new(Id::unique("modal")).show(ui.ctx(), |ui| ui.label("?"));
                    }
                });
                output.textures_delta.clear();
            }
            move |i: usize| layers[i]
        };
        let windows = [("page", 100.0), ("far", 400.0), ("near", 250.0)];
        let layer = covered(&windows, false);
        assert!(is_covered(&ctx, layer(0), page), "near is above it");
        assert!(!is_covered(&ctx, layer(2), page), "near is the top one");
        ctx.move_to_top(layer(0));
        let layer = covered(&windows, false);
        assert!(
            !is_covered(&ctx, layer(0), page),
            "windows below do not count"
        );
        let layer = covered(&windows[..2], false);
        assert!(
            !is_covered(&ctx, layer(0), page),
            "closed or far windows do not count"
        );
        let layer = covered(&windows[..1], true);
        assert!(
            is_covered(&ctx, layer(0), page),
            "a question covers everything"
        );
    }
}

/// Tests with the real engine, in a file of their own.
#[cfg(test)]
#[path = "browser_tests.rs"]
pub mod engine_tests;
