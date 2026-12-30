//! Restart in the whole app with the real browser and a real server started by pnpm. The app is a
//! helper process without a visible window, as in real use.

use crate::app::App;
use crate::browser::engine_tests::{has_runtime, hidden_window, take_turn};
use crate::job::tests::{ends_within, family_ids, watch};
use crate::restart::Sessions;
use crate::settings::{Settings, Store};
use crate::webview::handle_messages;
use eframe::App as _;
use eframe::egui;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(40);

struct Pc {
    ctx: egui::Context,
    app: App,
    root: PathBuf,
    /// What the last frame showed.
    texts: Vec<String>,
}

impl Pc {
    fn frame(&mut self) {
        handle_messages();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100.0, 700.0),
            )),
            focused: true,
            ..Default::default()
        };
        let app = &mut self.app;
        let mut output = self.ctx.run_ui(input, |ui| app.run_frame(ui));
        output.textures_delta.clear();
        let texts = output.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        });
        self.texts = texts.collect();
        std::thread::sleep(Duration::from_millis(10));
    }

    fn wait(&mut self, what: &str, ready: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !ready(self) {
            if start.elapsed() > WAIT {
                let list = self.app.machine.processes.lock().unwrap().clone();
                let list: Vec<_> = list.iter().map(|p| (&p.name, &p.detail)).collect();
                let title = self.app.browser.title();
                panic!("waiting for {what}: {title:?}, {list:?}, {:?}", self.texts);
            }
            self.frame();
        }
    }

    fn sessions(&self) -> usize {
        fs::read_dir(&self.root).unwrap().count()
    }

    /// Restarts and returns how long the old desktop was still there, and where the old session was.
    fn restart(&mut self) -> (Duration, PathBuf) {
        let old = self.app.machine.root.clone();
        let start = Instant::now();
        self.app.restart(&self.ctx.clone());
        self.wait("the new desktop", |pc| pc.app.machine.root != old);
        (start.elapsed(), old.parent().unwrap().to_owned())
    }

    /// Starts a server with pnpm and waits until its page is open in the browser.
    fn serve(&mut self) -> String {
        let project = self.app.machine.root.join("web");
        fs::create_dir(&project).unwrap();
        let package = r#"{"name": "web", "scripts": {"dev": "node server.js"}}"#;
        fs::write(project.join("package.json"), package).unwrap();
        let server = "const s = require('http').createServer((q, r) => {
            r.setHeader('Content-Type', 'text/html'); r.end('<title>served</title>');
        }).listen(0, '127.0.0.1', () => console.log(`http://localhost:${s.address().port}/`));";
        fs::write(project.join("server.js"), server).unwrap();
        let terminal = self.app.open_terminal();
        self.app.run_in_terminal(terminal, "cd web");
        self.frame();
        self.wait("cd", |pc| !pc.app.is_working());
        self.app.run_in_terminal(terminal, "pnpm dev");
        self.wait("the page", |pc| pc.app.browser.title() == "served");
        let address = self.app.servers()[0].clone();
        address
            .split('/')
            .nth(2)
            .unwrap()
            .replace("localhost", "127.0.0.1")
    }
}

/// Not a test by itself.
#[test]
fn helper_restart() {
    let Some(home) = std::env::var_os("POOFPC_TEST_RESTART") else {
        return;
    };
    let mode = std::env::var("POOFPC_TEST_MODE").unwrap();
    let home = PathBuf::from(home);
    let root = home.join("sessions");
    let sessions = Arc::new(Sessions::start(&root).unwrap());
    let ctx = egui::Context::default();
    let mut store = Store::new(home.clone());
    let settings = Settings {
        user: "Kept".into(),
        ..Settings::default()
    };
    store.save(&settings);
    store.finish();
    let window = Some(hidden_window());
    let app = App::new(&ctx, sessions.clone(), store, None, window);
    let mut pc = Pc {
        ctx,
        app,
        root,
        texts: Vec::new(),
    };

    if mode == "starting" {
        // The browser is still starting when the restart comes.
        for _ in 0..3 {
            pc.app.open_browser(&pc.ctx.clone());
            pc.frame();
            let (shown, old) = pc.restart();
            assert!(shown < Duration::from_secs(1), "it took {shown:?}");
            pc.wait("the deletion", |_| !old.exists());
        }
        assert_eq!(family_ids(), [] as [u32; 0]);
    } else {
        for round in 0..2 {
            let server = pc.serve();
            assert!(TcpStream::connect(&server).is_ok());
            let before = family_ids();
            assert!(before.len() >= 4, "{before:?}");
            let processes: Vec<_> = before.iter().map(|id| watch(*id)).collect();
            let (shown, old) = pc.restart();
            assert!(shown < Duration::from_secs(1), "it took {shown:?}");
            assert!(pc.app.servers().is_empty());
            // The next session is usable at once, while the old one is still ending.
            let note = pc.app.machine.root.join("new.txt");
            fs::write(&note, "new").unwrap();
            if round == 0 {
                pc.app.open_browser(&pc.ctx.clone());
                pc.wait("the next browser", |pc| pc.app.browser.is_running());
                assert_eq!(pc.app.browser.title(), "Browser", "a page survived");
            }
            pc.wait("the deletion", |_| !old.exists());
            assert!(processes.iter().all(|p| ends_within(p, Duration::ZERO)));
            assert!(TcpStream::connect(&server).is_err(), "the server survived");
            assert_eq!(fs::read(&note).unwrap(), b"new");
            assert_eq!(pc.app.machine.user, "Kept");
            if round == 0 {
                assert!(
                    pc.app.browser.is_running(),
                    "the next browser was ended too"
                );
                assert!(!family_ids().is_empty());
            }
            println!("\nROUND {round} shown after {shown:?}");
        }
    }
    assert_eq!(pc.sessions(), 1);
    if mode == "exit" {
        // PoofPC closes while the old session is still ending.
        pc.serve();
        pc.restart();
    }
    pc.app.on_exit(None);
    crate::job::end_family(Duration::from_secs(10));
    sessions.finish();
    assert_eq!(fs::read_dir(&pc.root).unwrap().count(), 0);
    assert!(home.join("settings.json").exists());
    println!("\nDONE");
}

fn run(mode: &str) {
    if !has_runtime() {
        return;
    }
    let _turn = take_turn();
    let tmp = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap().join("PoofPC");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "app::restart_tests::helper_restart",
            "--nocapture",
        ])
        .env("POOFPC_TEST_RESTART", &home)
        .env("POOFPC_TEST_MODE", mode)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut seen = Vec::new();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        seen.push(line.unwrap());
    }
    let _ = std::io::stderr().flush();
    assert!(child.wait().unwrap().success(), "{seen:#?}");
    assert!(seen.iter().any(|l| l == "DONE"), "{seen:#?}");
    assert!(
        !Path::new(&home)
            .join("sessions")
            .read_dir()
            .unwrap()
            .any(|_| true)
    );
}

#[test]
fn restart_ends_the_browser_and_a_pnpm_server_and_erases_their_session() {
    run("server");
}

#[test]
fn restart_works_while_the_browser_is_still_starting() {
    run("starting");
}

#[test]
fn closing_right_after_a_restart_erases_both_sessions() {
    run("exit");
}
