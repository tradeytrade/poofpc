//! The whole interface, driven by simulated mouse and keyboard input without a real window.

use super::*;
use eframe::egui::{Event, Modifiers, PointerButton, Pos2, RawInput};
use std::time::Instant;

struct Desk {
    _tmp: tempfile::TempDir,
    /// Stands in for `%LOCALAPPDATA%\PoofPC`.
    home: PathBuf,
    root: PathBuf,
    ctx: egui::Context,
    app: App,
    time: f64,
    shapes: Vec<egui::epaint::ClippedShape>,
    /// Stands in for the Windows clipboard.
    copied: String,
    paste_requested: bool,
    /// Windows asks the app to close in the next frame.
    close_requested: bool,
    /// Everything the app has asked of its real window.
    sent: Vec<egui::ViewportCommand>,
}

fn desk() -> Desk {
    desk_with(None)
}

/// `parent` is a window for a real browser.
fn desk_with(parent: Option<isize>) -> Desk {
    let tmp = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(tmp.path()).unwrap().join("PoofPC");
    let sessions = Arc::new(Sessions::start(&home.join("sessions")).unwrap());
    let ctx = egui::Context::default();
    let store = Store::new(home.clone());
    let app = App::new(&ctx, sessions, store, git::find(), parent);
    let root = app.machine.root.clone();
    let mut desk = Desk {
        _tmp: tmp,
        home,
        root,
        ctx,
        app,
        time: 0.0,
        shapes: Vec::new(),
        copied: String::new(),
        paste_requested: false,
        close_requested: false,
        sent: Vec::new(),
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
        if std::mem::take(&mut self.paste_requested) {
            events.push(Event::Paste(self.copied.clone()));
        }
        self.time += 0.05;
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100.0, 700.0))),
            time: Some(self.time),
            focused: true,
            events,
            ..Default::default()
        };
        if std::mem::take(&mut self.close_requested) {
            let window = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            window.events.push(egui::ViewportEvent::Close);
        }
        let app = &mut self.app;
        let mut output = self.ctx.run_ui(input, |ui| {
            app.update(ui.ctx());
            app.draw(ui);
        });
        output.textures_delta.clear();
        self.shapes = output.shapes;
        self.paste_requested = output
            .viewport_output
            .values()
            .any(|v| v.commands.contains(&egui::ViewportCommand::RequestPaste));
        for window in output.viewport_output.into_values() {
            self.sent.extend(window.commands);
        }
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

    /// Ctrl+V or Shift+Insert, once Windows has delivered the text.
    fn paste(&mut self, text: &str) {
        text.clone_into(&mut self.copied);
        self.frame(vec![Event::Paste(text.to_owned())]);
        self.frame(vec![]);
    }

    fn choose(&mut self, at: Pos2, item: &str) {
        self.click_with(at, PointerButton::Secondary, Modifiers::NONE);
        self.frame(vec![]);
        let item = self.find(item);
        self.click(item);
        self.frame(vec![]);
        self.frame(vec![]);
    }

    /// Right-clicks the text field that has the focus.
    fn choose_in_field(&mut self, item: &str) {
        let id = self.ctx.memory(|m| m.focused()).expect("a focused field");
        let rect = self.ctx.read_response(id).unwrap().rect;
        self.choose(rect.left_center() + vec2(12.0, 0.0), item);
    }

    fn select_all(&mut self) {
        self.key(Key::A, Modifiers::COMMAND);
    }

    fn terminal(&self) -> &Terminal {
        let terminal = self.app.windows.iter().find_map(|w| match &w.content {
            Content::Terminal(t) => Some(t),
            _ => None,
        });
        terminal.unwrap()
    }

    fn explorer(&self) -> &Explorer {
        let explorer = self.app.windows.iter().find_map(|w| match &w.content {
            Content::Explorer(e) => Some(e),
            _ => None,
        });
        explorer.unwrap()
    }

    fn output(&self) -> String {
        let texts = self.texts().into_iter().map(|(t, _)| t);
        texts.collect::<Vec<_>>().join("\n")
    }

    /// What every text field must do with the clipboard. `value` reads the focused field.
    fn check_clipboard(&mut self, value: impl Fn(&Self) -> String) {
        let long = format!("https://github.com/{}/{}", "o".repeat(39), "r".repeat(400));
        for text in ["el ñandú, un pingüino y ¿una canción?", &long] {
            self.select_all();
            self.paste(text);
            assert_eq!(value(self), text);
        }
        self.select_all();
        self.paste("uno\tdos\u{1b}[31m\r\ntres\u{7}\n");
        assert_eq!(value(self), "uno dos[31m tres ");

        // At the cursor, without touching the rest.
        self.key(Key::Home, Modifiers::NONE);
        self.paste("¡");
        assert_eq!(value(self), "¡uno dos[31m tres ");

        // The menu keeps the selection: Copy copies it and Paste replaces it.
        self.select_all();
        self.paste("uno dos");
        for _ in 0..3 {
            self.key(Key::ArrowLeft, Modifiers::SHIFT);
        }
        self.choose_in_field("Copy");
        assert_eq!(
            (self.copied.as_str(), value(self).as_str()),
            ("dos", "uno dos")
        );
        "años\n".clone_into(&mut self.copied);
        self.choose_in_field("Paste");
        assert_eq!(value(self), "uno años ");
        // Without a selection the cursor stays where it was, and the field keeps the focus.
        self.key(Key::End, Modifiers::NONE);
        "fin".clone_into(&mut self.copied);
        self.choose_in_field("Paste");
        self.typed("!");
        assert_eq!(value(self), "uno años fin!");

        self.select_all();
        self.frame(vec![Event::Copy]);
        assert_eq!(self.copied, "uno años fin!");
        self.frame(vec![Event::Cut]);
        assert_eq!(value(self), "");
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
    d.find("C:\\my docs>");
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
    d.wait_for_partial_clone();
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
fn a_context_menu_creates_folders() {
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

/// Simulated input cannot notice this: without egui's `clipboard` feature every test below
/// passes, but the real app only has a private clipboard that no other program can see.
#[test]
fn the_app_is_built_with_the_windows_clipboard() {
    let lock = include_str!("../Cargo.lock");
    assert!(lock.contains("name = \"clipboard-win\""));
}

#[test]
fn pasting_and_copying_work_in_the_terminal() {
    let mut d = desk();
    d.open_from_desktop("Terminal");
    d.check_clipboard(|d| d.terminal().input().to_owned());
    "ñ".clone_into(&mut d.copied);
    d.key(Key::V, Modifiers::COMMAND | Modifiers::SHIFT);
    d.frame(vec![]);
    assert_eq!(d.terminal().input(), "ñ");
}

#[test]
fn pasting_and_copying_work_in_the_address_bar() {
    let mut d = desk();
    d.open_from_desktop("Files");
    let address = d.find("C:\\");
    d.click(address);
    d.check_clipboard(|d| d.explorer().address().to_owned());
}

#[test]
fn pasting_and_copying_work_while_renaming() {
    let mut d = desk();
    std::fs::write(d.root.join("a.txt"), "x").unwrap();
    d.open_from_desktop("Files");
    let file = d.find("a.txt");
    d.click(file);
    d.key(Key::F2, Modifiers::NONE);
    d.frame(vec![]);
    d.check_clipboard(|d| d.explorer().new_name().to_owned());
    d.paste("ñandú.txt");
    d.key(Key::Enter, Modifiers::NONE);
    d.wait("the rename", |d| d.root.join("ñandú.txt").exists());
}

#[test]
fn a_new_folder_asks_for_its_name_and_a_pasted_one_replaces_the_suggestion() {
    let mut d = desk();
    d.open_from_desktop("Files");
    d.find("This folder is empty");
    let button = d.find("New folder");
    d.click(button);
    d.wait("the name field", |d| {
        d.ctx.memory(|m| m.focused().is_some())
    });
    assert_eq!(d.explorer().new_name(), "New folder");
    d.paste("Canción");
    assert_eq!(d.explorer().new_name(), "Canción");
    d.check_clipboard(|d| d.explorer().new_name().to_owned());
    d.paste("Año nuevo");
    d.key(Key::Enter, Modifiers::NONE);
    d.wait("the name", |d| d.root.join("Año nuevo").is_dir());
    assert!(!d.root.join("New folder").exists());
}

#[test]
fn pasting_and_copying_work_in_the_clone_form() {
    let mut d = desk();
    d.open_from_desktop("Clone a repo");
    d.frame(vec![]);
    d.check_clipboard(|d| match &d.app.windows[0].content {
        Content::Clone(form) => form.url.clone(),
        _ => panic!("the form closed"),
    });
}

#[test]
fn a_pasted_command_waits_for_enter() {
    let mut d = desk();
    d.open_from_desktop("Terminal");
    d.paste("mkdir uno\r\nmkdir dos\n");
    for _ in 0..5 {
        d.frame(vec![]);
    }
    assert_eq!(d.terminal().input(), "mkdir uno mkdir dos ");
    assert!(!d.terminal().is_busy());
    assert_eq!(std::fs::read_dir(&d.root).unwrap().count(), 0);
    d.key(Key::Enter, Modifiers::NONE);
    d.wait("the folders", |d| d.root.join("dos").is_dir());
}

#[test]
fn the_terminal_output_can_be_copied_and_pasting_there_goes_to_the_input() {
    let mut d = desk();
    d.open_from_desktop("Terminal");
    let output = d.find("PoofPC terminal. Type help to see the commands.");
    d.typed("echo ");
    d.click(output);
    d.paste("ñu");
    assert_eq!(d.terminal().input(), "echo ñu");
    " y más".clone_into(&mut d.copied);
    d.choose(output, "Paste");
    assert_eq!(d.terminal().input(), "echo ñu y más");
    // The empty space below the text belongs to the terminal too.
    "!".clone_into(&mut d.copied);
    d.choose(output + vec2(0.0, 250.0), "Paste");
    assert_eq!(d.terminal().input(), "echo ñu y más!");
    d.key(Key::Backspace, Modifiers::NONE);
    d.choose(output, "Select all");
    d.choose(output, "Copy");
    assert!(d.copied.starts_with("PoofPC terminal."), "{:?}", d.copied);

    // Only the latest of the two possible selections counts.
    d.select_all();
    d.frame(vec![]);
    d.frame(vec![Event::Copy]);
    assert_eq!(d.copied, "echo ñu y más");
    assert_eq!(
        d.terminal().input(),
        "echo ñu y más",
        "nothing was cancelled"
    );
}

#[test]
fn ctrl_c_cancels_only_when_nothing_is_selected() {
    let mut d = desk();
    d.open_from_desktop("Terminal");
    d.typed("git clone https://10.255.255.1/a/b");
    d.key(Key::Enter, Modifiers::NONE);
    d.find("Cancel");
    d.wait_for_partial_clone();
    let output = d.find("PoofPC terminal. Type help to see the commands.");
    d.choose(output, "Select all");
    d.frame(vec![Event::Copy]);
    d.frame(vec![]);
    assert!(d.copied.contains("git clone https://10.255.255.1/a/b"));
    assert!(d.terminal().is_busy() && !d.output().contains("Cancelled"));
    d.click(output);
    d.frame(vec![Event::Copy]);
    d.find("Cancelled. The partial clone was deleted.");
}

#[test]
fn explorer_shortcuts_follow_the_focus() {
    let mut d = desk();
    std::fs::write(d.root.join("a.txt"), "x").unwrap();
    d.open_from_desktop("Files");
    let file = d.find("a.txt");
    d.click(file);
    d.frame(vec![Event::Copy]);
    assert!(d.app.clipboard.as_ref().is_some_and(|c| !c.cut));

    // In the address bar the same shortcuts only touch text.
    let address = d.find("C:\\");
    d.click(address);
    d.select_all();
    d.frame(vec![Event::Copy]);
    assert_eq!(d.copied, "C:\\");
    d.frame(vec![Event::Cut]);
    assert_eq!(d.explorer().address(), "");
    d.paste("C:\\música");
    assert_eq!(d.explorer().address(), "C:\\música");
    assert!(d.app.clipboard.as_ref().is_some_and(|c| !c.cut));
    std::thread::sleep(Duration::from_millis(50));
    d.frame(vec![]);
    assert_eq!(std::fs::read_dir(&d.root).unwrap().count(), 1);

    // Back in the list they act on files again.
    d.click(file);
    d.paste("C:\\a.txt");
    d.find("a (2).txt");
    d.click(file);
    d.frame(vec![Event::Cut]);
    assert!(d.app.clipboard.as_ref().is_some_and(|c| c.cut));
}

#[test]
fn enter_in_the_address_bar_does_not_open_the_selected_folder() {
    let mut d = desk();
    std::fs::create_dir(d.root.join("música")).unwrap();
    std::fs::create_dir(d.root.join("other")).unwrap();
    d.open_from_desktop("Files");
    let other = d.find("other");
    d.click(other);
    let address = d.find("C:\\");
    d.click(address);
    d.select_all();
    d.paste("C:\\música\r\n");
    d.key(Key::Enter, Modifiers::NONE);
    assert_eq!(d.explorer().folder().to_string(), "C:\\música");
}

#[test]
fn copying_nothing_in_the_viewer_keeps_the_clipboard() {
    let mut d = desk();
    std::fs::write(d.root.join("a.txt"), "hola").unwrap();
    d.open_from_desktop("Files");
    let file = d.find("a.txt");
    d.double_click(file);
    let text = d.find("hola");
    "keep me".clone_into(&mut d.copied);
    d.frame(vec![Event::Copy]);
    assert_eq!(d.copied, "keep me");
    d.choose(text, "Select all");
    d.frame(vec![Event::Copy]);
    assert_eq!(d.copied, "hola");
}

fn browser_windows(d: &Desk) -> usize {
    let is_browser = |w: &&Window| matches!(w.content, Content::Browser);
    d.app.windows.iter().filter(is_browser).count()
}

#[test]
fn there_is_one_browser_window_and_it_says_how_long_data_is_kept() {
    let mut d = desk();
    let icon = d.find("Browser");
    d.double_click(icon);
    assert!(d.sees("Cookies and history are kept until you close PoofPC."));
    assert!(d.sees("It is not anonymous: websites still see your IP address."));
    assert!(d.sees("Clear browsing data"));
    d.app.open_terminal();
    d.frame(vec![]);
    d.double_click(icon);
    assert_eq!(browser_windows(&d), 1);
}

/// Needs Node and pnpm, like the feature.
#[test]
fn a_server_opens_once_and_can_be_opened_and_stopped_from_the_taskbar() {
    let mut d = desk();
    let project = d.root.join("web");
    std::fs::create_dir(&project).unwrap();
    let package = r#"{"name": "web", "scripts": {"dev": "node server.js"}}"#;
    std::fs::write(project.join("package.json"), package).unwrap();
    let server = "const s = require('http').createServer().listen(0, '127.0.0.1', () =>
        console.log(`http://localhost:${s.address().port}/`));";
    std::fs::write(project.join("server.js"), server).unwrap();
    d.app.open_terminal();
    d.frame(vec![]);
    d.command("cd web");
    assert_eq!(browser_windows(&d), 0);

    d.typed("pnpm dev");
    d.key(Key::Enter, Modifiers::NONE);
    let button = d.find("• localhost:");
    d.wait("the browser", |d| browser_windows(d) == 1);
    d.find("Starting…");

    // Closing the browser keeps the server, and Open brings the page back.
    d.app
        .windows
        .retain(|w| !matches!(w.content, Content::Browser));
    d.app.browser.leave();
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(50));
        d.frame(vec![]);
    }
    assert_eq!(browser_windows(&d), 0, "it opens by itself only once");
    d.click(button);
    d.frame(vec![]);
    let open = d.find("Open");
    d.click(open);
    d.frame(vec![]);
    assert_eq!(browser_windows(&d), 1);
    d.find("Starting…");

    d.click(button);
    d.frame(vec![]);
    let stop = d.find("Stop");
    d.click(stop);
    d.wait("the end of the server", |d| !d.sees("• localhost:"));
    assert!(!d.terminal().is_busy());
}

fn count(d: &Desk, program: Program) -> usize {
    let windows = d.app.windows.iter();
    windows.filter(|w| w.content.program() == program).count()
}

impl Desk {
    fn click_text(&mut self, text: &str) {
        let at = self.find(text);
        self.click(at);
        self.frame(vec![]);
    }

    fn open_start_menu(&mut self) {
        self.click(pos2(24.0, 677.0));
        self.frame(vec![]);
        assert!(self.app.start_menu.is_open());
    }

    fn notepad(&self) -> &Notepad {
        let notepad = self.app.windows.iter().find_map(|w| match &w.content {
            Content::Notepad(n) => Some(n),
            _ => None,
        });
        notepad.unwrap()
    }

    /// Opens a Notepad with some text that is not saved.
    fn write_note(&mut self, text: &str) {
        let ctx = self.ctx.clone();
        self.app.launch(&ctx, Program::Notepad);
        self.frame(vec![]);
        self.frame(vec![]);
        self.typed(text);
        assert!(self.notepad().is_unsaved());
    }

    /// Cancelling before Git has started would leave nothing to delete.
    fn wait_for_partial_clone(&mut self) {
        self.wait("a partial clone", |d| {
            std::fs::read_dir(&d.root).unwrap().count() > 0
        });
    }

    fn asked_to_close(&self) -> bool {
        self.sent.contains(&egui::ViewportCommand::Close)
    }
}

#[test]
fn the_start_menu_searches_opens_and_closes() {
    let mut d = desk();
    d.open_start_menu();
    assert!(d.sees("guest") && d.sees("Shut down") && d.sees("Restart"));
    d.typed("calc");
    d.find("No app has that name.");
    d.select_all();
    d.typed("note");
    d.key(Key::Enter, Modifiers::NONE);
    assert_eq!(count(&d, Program::Notepad), 1);
    assert!(!d.app.start_menu.is_open());

    d.open_start_menu();
    d.key(Key::Escape, Modifiers::NONE);
    d.frame(vec![]);
    assert!(!d.app.start_menu.is_open());
    d.open_start_menu();
    d.click(pos2(900.0, 600.0));
    d.frame(vec![]);
    assert!(!d.app.start_menu.is_open());
    d.open_start_menu();
    d.click(pos2(24.0, 677.0));
    assert!(!d.app.start_menu.is_open(), "the button closes it too");
}

#[test]
fn settings_apply_at_once_and_are_the_only_thing_kept() {
    let mut d = desk();
    d.open_start_menu();
    d.click_text("Settings");
    assert_eq!(count(&d, Program::Settings), 1);
    let name = d.find("guest");
    d.click(name);
    d.select_all();
    d.typed("Zoë Ñ");
    d.frame(vec![]);
    assert_eq!(d.app.machine.user, "Zoë Ñ");
    d.select_all();
    d.typed(r"..\x");
    d.find("1 to 20 letters");
    assert_eq!(d.app.machine.user, "Zoë Ñ", "a wrong name is not used");
    let mut settings = d.app.settings.clone();
    settings.desktop = vec![Program::Tasks];
    settings.startup = vec![Program::Notepad];
    let ctx = d.ctx.clone();
    d.app.apply_settings(&ctx, settings.clone());
    d.frame(vec![]);
    let texts = d
        .texts()
        .into_iter()
        .filter(|(_, at)| at.x < 110.0 && at.y < 640.0);
    let icons: Vec<_> = texts.map(|(text, _)| text).collect();
    assert_eq!(icons, ["Task manager"]);
    d.app.open_terminal();
    d.frame(vec![]);
    d.find("Zoë Ñ@poofpc C:\\>");

    d.app.store.finish();
    let file = std::fs::read_to_string(d.home.join("settings.json")).unwrap();
    for word in ["sessions", "C:", "AppData", "history"] {
        assert!(!file.contains(word), "{word} is in the settings");
    }
    // The next start uses them.
    let sessions = Arc::new(Sessions::start(&d.home.join("sessions")).unwrap());
    let store = Store::new(d.home.clone());
    let next = App::new(&egui::Context::default(), sessions, store, None, None);
    assert_eq!(next.settings, settings);
    assert_eq!(next.windows.len(), 1);
    assert_eq!(next.windows[0].content.program(), Program::Notepad);
}

#[test]
fn reset_brings_back_the_default_settings() {
    let mut d = desk();
    let ctx = d.ctx.clone();
    let other = Settings {
        user: "Other".into(),
        taskbar: Vec::new(),
        ..Settings::default()
    };
    d.app.apply_settings(&ctx, other);
    d.app.launch(&ctx, Program::Settings);
    d.frame(vec![]);
    d.frame(vec![]);
    d.app.windows[0].default_rect = Rect::from_min_size(pos2(100.0, 10.0), vec2(520.0, 620.0));
    for _ in 0..12 {
        d.frame(vec![
            Event::PointerMoved(pos2(400.0, 300.0)),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: vec2(0.0, -10.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    d.click_text("Reset settings");
    assert_eq!(d.app.settings, Settings::default());
    assert_eq!(d.app.machine.user, "guest");
}

#[test]
fn notepad_writes_finds_undoes_and_saves() {
    let mut d = desk();
    d.write_note("ñandú");
    d.key(Key::Enter, Modifiers::NONE);
    d.typed("segundo ñandú");
    d.find("* untitled");
    // Undo and redo with their buttons.
    d.time += 5.0;
    d.frame(vec![]);
    d.typed(" x");
    d.click_text("Undo");
    assert_eq!(d.notepad().text(), "ñandú\nsegundo ñandú");
    d.click_text("Redo");
    assert_eq!(d.notepad().text(), "ñandú\nsegundo ñandú x");

    d.click_text("Find");
    d.typed("ÑANDÚ");
    d.key(Key::Enter, Modifiers::NONE);
    assert_eq!(d.notepad().found(), Some((0, 5)));
    d.key(Key::Enter, Modifiers::NONE);
    assert_eq!(d.notepad().found(), Some((14, 19)));
    d.click_text("Close");

    d.key(Key::S, Modifiers::COMMAND);
    d.frame(vec![]);
    d.select_all();
    d.typed(r"C:\nota ñ.txt");
    d.key(Key::Enter, Modifiers::NONE);
    d.wait("the file", |d| d.root.join("nota ñ.txt").exists());
    d.wait("saved", |d| !d.notepad().is_unsaved());
    let saved = std::fs::read(d.root.join("nota ñ.txt")).unwrap();
    assert_eq!(saved, "ñandú\r\nsegundo ñandú x".as_bytes());
    d.find("nota ñ.txt – Notepad");
}

#[test]
fn notepad_replaces_another_file_only_after_a_click() {
    let mut d = desk();
    std::fs::write(d.root.join("mine.txt"), "mine").unwrap();
    d.write_note("new");
    d.key(Key::S, Modifiers::COMMAND);
    d.frame(vec![]);
    d.select_all();
    d.typed("mine.txt");
    d.key(Key::Enter, Modifiers::NONE);
    d.find("already exists");
    d.key(Key::Enter, Modifiers::NONE);
    for _ in 0..10 {
        d.frame(vec![]);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(std::fs::read(d.root.join("mine.txt")).unwrap(), b"mine");
    d.click_text("Replace");
    d.wait("saved", |d| !d.notepad().is_unsaved());
    assert_eq!(std::fs::read(d.root.join("mine.txt")).unwrap(), b"new");
}

#[test]
fn unsaved_text_is_never_lost_without_a_question() {
    let mut d = desk();
    d.write_note("important");
    let note = d.app.windows[0].process;
    let ctx = d.ctx.clone();

    // The window's own button, End task and taskkill.
    d.app.windows[0].open = false;
    d.frame(vec![]);
    d.find("Close without saving?");
    d.click_text("Cancel");
    assert!(d.app.windows[0].open && d.notepad().is_unsaved());
    d.app.answer(
        &ctx,
        Request::End {
            id: note,
            force: false,
        },
    );
    d.frame(vec![]);
    d.find("Close without saving?");
    // Nothing typed now reaches the text behind the question.
    d.key(Key::Enter, Modifiers::NONE);
    d.typed("x");
    d.key(Key::Escape, Modifiers::NONE);
    assert_eq!(d.app.windows.len(), 1);
    assert_eq!(d.notepad().text(), "important");

    // Shutting down from the menu, from the terminal and from Windows.
    d.open_start_menu();
    d.click_text("Shut down");
    d.find("Shut down without saving?");
    assert!(!d.asked_to_close());
    d.click_text("Cancel");
    d.app.answer(&ctx, Request::ShutDown);
    d.frame(vec![]);
    d.find("Shut down without saving?");
    d.click_text("Cancel");
    d.close_requested = true;
    d.frame(vec![]);
    assert!(d.sent.contains(&egui::ViewportCommand::CancelClose));
    d.find("Shut down without saving?");
    d.click_text("Cancel");

    // Restart mentions it as well.
    d.app.answer(&ctx, Request::Restart);
    d.frame(vec![]);
    d.find("has not been saved");
    d.click_text("Cancel");
    assert_eq!(d.notepad().text(), "important");

    d.app.answer(&ctx, Request::ShutDown);
    d.frame(vec![]);
    d.frame(vec![]);
    let button = d.texts().iter().rfind(|(t, _)| t == "Shut down").unwrap().1;
    d.click(button);
    assert!(d.asked_to_close());
    // Now Windows may close it.
    d.sent.clear();
    d.close_requested = true;
    d.frame(vec![]);
    assert!(!d.sent.contains(&egui::ViewportCommand::CancelClose));

    d.app.answer(
        &ctx,
        Request::End {
            id: note,
            force: true,
        },
    );
    d.frame(vec![]);
    assert!(d.app.windows.is_empty());
}

#[test]
fn shutting_down_without_unsaved_text_does_not_ask() {
    let mut d = desk();
    d.open_from_desktop("Terminal");
    d.command("shutdown");
    d.frame(vec![]);
    assert!(d.asked_to_close());
}

#[test]
fn the_task_manager_ends_only_what_runs_in_poofpc() {
    let mut d = desk();
    let ctx = d.ctx.clone();
    d.open_from_desktop("Terminal");
    d.typed("ping -n 100 1.1.1.1");
    d.key(Key::Enter, Modifiers::NONE);
    d.wait("a running command", |d| d.terminal().is_busy());
    d.app.launch(&ctx, Program::Tasks);
    d.frame(vec![]);
    d.frame(vec![]);
    let list = d.app.machine.processes.lock().unwrap().clone();
    let names: Vec<_> = list.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["poofpc", "terminal", "ping", "taskmgr"]);
    d.find("MB");

    // Real processes and PoofPC itself do not react to their numbers.
    for id in [0, 4, std::process::id()] {
        d.app.end(&ctx, id, true);
        d.frame(vec![]);
        assert_eq!(d.app.windows.len(), 2, "{id}");
    }
    let ping = list.iter().find(|p| p.name == "ping").unwrap().id;
    let row = d.find(&ping.to_string());
    let buttons = d.texts();
    let end = buttons
        .iter()
        .find(|(t, at)| t == "End task" && (at.y - row.y).abs() < 6.0);
    d.click(end.unwrap().1);
    d.wait("the end of ping", |d| !d.terminal().is_busy());
    assert_eq!(d.app.windows.len(), 2);
    let own = d.app.windows[1].process;
    d.app.end(&ctx, own, false);
    d.frame(vec![]);
    assert_eq!(count(&d, Program::Tasks), 0);
}

#[test]
fn restart_asks_first_and_then_shows_a_clean_desktop_at_once() {
    let mut d = desk();
    std::fs::write(d.root.join("a.txt"), "x").unwrap();
    let ctx = d.ctx.clone();
    let settings = Settings {
        user: "Ana".into(),
        startup: vec![Program::Files],
        ..Settings::default()
    };
    d.app.apply_settings(&ctx, settings);
    d.open_from_desktop("Terminal");
    d.command("set X=1 && cd . && restart");
    d.find("Restart PoofPC?");
    d.click_text("Cancel");
    assert!(d.root.join("a.txt").exists() && count(&d, Program::Terminal) == 1);

    d.command("restart");
    d.find("Restart PoofPC?");
    // Enter alone never erases anything.
    d.key(Key::Enter, Modifiers::NONE);
    assert!(d.app.question.is_some() && d.app.next.is_none());
    let old = d.root.clone();
    d.click_text("Erase and restart");
    d.wait("the new session", |d| d.app.machine.root != old);
    // Only the startup app is open, with an empty folder.
    d.frame(vec![]);
    assert_eq!((d.app.windows.len(), count(&d, Program::Files)), (1, 1));
    d.find("This folder is empty");
    assert_eq!(d.app.machine.user, "Ana");
    assert!(d.app.clipboard.is_none() && d.app.question.is_none());
    // The folder of the session goes last, after everything in it.
    let session = old.parent().unwrap().to_owned();
    d.wait("the deletion", |_| !session.exists());
    let left = std::fs::read_dir(d.home.join("sessions")).unwrap().count();
    assert_eq!(left, 1);
    d.app.sessions.finish();
    let left = std::fs::read_dir(d.home.join("sessions")).unwrap().count();
    assert_eq!(left, 0);
}

#[test]
fn restart_stops_running_work() {
    let mut d = desk();
    d.open_from_desktop("Terminal");
    d.typed("git clone https://10.255.255.1/a/b");
    d.key(Key::Enter, Modifiers::NONE);
    d.find("Cancel");
    let old = d.root.clone();
    let ctx = d.ctx.clone();
    d.app.restart(&ctx);
    d.wait("the new session", |d| d.app.machine.root != old);
    d.wait("the deletion", |_| !old.exists());
}

#[test]
fn a_restart_that_cannot_start_loses_nothing() {
    let mut d = desk();
    std::fs::write(d.root.join("a.txt"), "x").unwrap();
    d.app.sessions = Arc::new(Sessions::broken(&d.root.join("a.txt")));
    let ctx = d.ctx.clone();
    d.open_from_desktop("Terminal");
    d.app.restart(&ctx);
    d.find("PoofPC could not restart");
    assert!(d.sees("Nothing was erased."));
    d.click_text("OK");
    assert_eq!(count(&d, Program::Terminal), 1);
    assert!(d.root.join("a.txt").exists());
}
