//! Developer tools, compiled only with `--features dev`.
//!
//! `--screenshots <dir>` fills a session with harmless sample data and captures the real interface.
//! `--measure <file>` times the first frame, scrolling through 50,000 files and a large clone.

use crate::app::App;
use crate::fsops;
use crate::lang::Lang;
use crate::vpath::VPath;
use eframe::egui::{self, Rect, ViewportCommand, pos2, vec2};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BIG_REPOSITORY: &str = "git clone https://github.com/rust-lang/rust";

pub struct Dev {
    mode: Mode,
    stage: u32,
    since: Instant,
    /// Set by background work that a stage waits for.
    ready: Arc<AtomicBool>,
    last_frame: Option<Instant>,
    frames: Vec<f32>,
    report: Vec<String>,
}

enum Mode {
    Screenshots(PathBuf),
    Measure(PathBuf),
}

pub fn attach(app: &mut App) {
    let args: Vec<String> = std::env::args().collect();
    let value = |name: &str| {
        let i = args.iter().position(|a| a == name)?;
        args.get(i + 1).map(PathBuf::from)
    };
    let mode = match (value("--screenshots"), value("--measure")) {
        (Some(dir), _) => Mode::Screenshots(dir),
        (_, Some(file)) => Mode::Measure(file),
        _ => return,
    };
    app.lang = if args.iter().any(|a| a == "--es") {
        Lang::Es
    } else {
        Lang::En
    };
    app.dev = Some(Dev {
        mode,
        stage: 0,
        since: Instant::now(),
        ready: Arc::default(),
        last_frame: None,
        frames: Vec::new(),
        report: Vec::new(),
    });
}

/// Called at the start of every frame.
pub fn step(app: &mut App, ctx: &egui::Context) {
    let Some(mut dev) = app.dev.take() else {
        return;
    };
    ctx.request_repaint();
    let next = match &dev.mode {
        Mode::Screenshots(dir) => {
            let dir = dir.clone();
            screenshots(app, ctx, &dir, &dev)
        }
        Mode::Measure(file) => {
            let file = file.clone();
            measure(app, ctx, &file, &mut dev)
        }
    };
    if next {
        dev.stage += 1;
        dev.since = Instant::now();
        dev.last_frame = None;
        dev.frames.clear();
    }
    app.dev = Some(dev);
}

fn capture(ctx: &egui::Context, file: PathBuf, ready: &Arc<AtomicBool>) {
    let ready = ready.clone();
    let save = move |image: Arc<egui::ColorImage>| {
        let [w, h] = image.resolution();
        let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
        image::save_buffer(file, &bytes, w as u32, h as u32, image::ColorType::Rgba8)
            .expect("write the screenshot");
        ready.store(true, Ordering::SeqCst);
    };
    ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(
        save,
    )));
}

/// Returns whether to go on to the next stage.
fn screenshots(app: &mut App, ctx: &egui::Context, dir: &Path, dev: &Dev) -> bool {
    let waited = |ms| dev.since.elapsed() > Duration::from_millis(ms);
    let saved = || dev.ready.swap(false, Ordering::SeqCst);
    let suffix = app.lang.t("", "-es");
    let shot = |name: &str| capture(ctx, dir.join(format!("{name}{suffix}.png")), &dev.ready);
    let left = Rect::from_min_size(pos2(128.0, 26.0), vec2(520.0, 440.0));
    let right = Rect::from_min_size(pos2(596.0, 200.0), vec2(560.0, 400.0));
    let middle = Rect::from_min_size(pos2(200.0, 80.0), vec2(800.0, 440.0));
    match dev.stage {
        0 => {
            std::fs::create_dir_all(dir).expect("create the screenshot folder");
            sample_files(&app.machine.root, app.lang);
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(1180.0, 720.0)));
            true
        }
        1 | 4 | 8 => waited(900),
        2 => {
            shot("desktop");
            true
        }
        3 => {
            if !saved() {
                return false;
            }
            let terminal = app.open_terminal();
            app.place(terminal, left);
            app.run_in_terminal(terminal, app.lang.t("cd projects", "cd proyectos"));
            true
        }
        5..=7 => {
            // One command after another, each once the previous one has finished.
            let lines = [
                "tree",
                app.lang.t(
                    "echo Remember the milk > todo.txt",
                    "echo Comprar leche > tareas.txt",
                ),
                "dir",
            ];
            if app.is_busy(0) {
                return false;
            }
            app.run_in_terminal(0, lines[dev.stage as usize - 5]);
            if dev.stage == 7 {
                let explorer = app.open_explorer();
                app.place(explorer, right);
                let folder = app.lang.t("projects", "proyectos");
                app.browse(explorer, VPath::default().child(folder).unwrap());
            }
            true
        }
        9 => {
            shot("terminal-and-explorer");
            true
        }
        10 => {
            if !saved() {
                return false;
            }
            app.close_all();
            let terminal = app.open_terminal();
            app.place(terminal, middle);
            app.run_in_terminal(terminal, BIG_REPOSITORY);
            true
        }
        11 => {
            assert!(!waited(90_000), "the clone did not make progress");
            app.progress(0)
                .is_some_and(|p| p.label.starts_with("Receiving") && (35..90).contains(&p.percent))
        }
        12 => {
            shot("clone");
            true
        }
        13 => {
            if saved() {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return true;
            }
            false
        }
        _ => false,
    }
}

fn sample_files(root: &Path, lang: Lang) {
    let p = |path: &str| VPath::default().join(path).expect("a valid sample path");
    let projects = lang.t("projects", "proyectos");
    let photos = lang.t("photos", "fotos");
    for folder in [
        format!(r"{projects}\{}", lang.t("weather-app", "app-del-tiempo")),
        format!(r"{projects}\{}", lang.t("recipes", "recetas")),
        photos.to_owned(),
    ] {
        fsops::create_folder(root, &p(&folder)).expect("create a sample folder");
    }
    let readme = format!(
        r"{projects}\{}\README.md",
        lang.t("weather-app", "app-del-tiempo")
    );
    let pasta = format!(r"{projects}\{0}\pasta.txt", lang.t("recipes", "recetas"));
    let bread = format!(
        r"{projects}\{}\{}.txt",
        lang.t("recipes", "recetas"),
        lang.t("bread", "pan")
    );
    let plan = format!(r"{projects}\plan.md");
    for (path, size) in [(readme, 900), (pasta, 400), (bread, 2_300), (plan, 5_600)] {
        let text = "Sample text for the screenshots.\r\n".repeat(size / 34 + 1);
        fsops::write(root, &p(&path), &text, false).expect("write a sample file");
    }
}

/// Returns whether to go on to the next stage.
fn measure(app: &mut App, ctx: &egui::Context, file: &Path, dev: &mut Dev) -> bool {
    let now = Instant::now();
    let recording = matches!(dev.stage, 4 | 7);
    if let Some(last) = dev.last_frame.replace(now)
        && recording
    {
        dev.frames.push(last.elapsed().as_secs_f32() * 1000.0);
    }
    let waited = |ms| dev.since.elapsed() > Duration::from_millis(ms);
    match dev.stage {
        0 => {
            // The second frame starts right after the first one has been shown.
            dev.report.push(format!(
                "first frame shown after: {:.0} ms",
                since_process_start()
            ));
            let root = app.machine.root.clone();
            let ready = dev.ready.clone();
            std::thread::spawn(move || {
                let dir = root.join("many");
                std::fs::create_dir(&dir).expect("create the folder");
                for i in 0..50_000 {
                    std::fs::write(dir.join(format!("file-{i:05}.txt")), "").expect("write a file");
                }
                ready.store(true, Ordering::SeqCst);
            });
            true
        }
        1 => dev.ready.swap(false, Ordering::SeqCst),
        2 => {
            let explorer = app.open_explorer();
            app.browse(explorer, VPath::default().child("many").unwrap());
            true
        }
        3 => {
            let loaded = app.listed(0) == 50_000;
            if loaded {
                let ms = dev.since.elapsed().as_millis();
                dev.report
                    .push(format!("50,000 files listed and sorted after: {ms} ms"));
            }
            loaded
        }
        4 => {
            app.scroll_to_row(
                0,
                (dev.since.elapsed().as_secs_f32() / 6.0 * 50_000.0) as usize,
            );
            let done = waited(6_000);
            if done {
                dev.report
                    .push(frames("scrolling 50,000 files", &dev.frames));
            }
            done
        }
        5 => {
            app.close_all();
            let terminal = app.open_terminal();
            app.run_in_terminal(terminal, BIG_REPOSITORY);
            true
        }
        6 => app.progress(0).is_some() || waited(30_000),
        7 => {
            let done = waited(12_000) || !app.is_busy(0);
            if done {
                dev.report
                    .push(frames("cloning rust-lang/rust", &dev.frames));
                app.cancel(0);
            }
            done
        }
        8 => {
            if app.is_busy(0) {
                return false;
            }
            let ms = dev.since.elapsed().as_millis();
            let left = app.machine.root.join("rust").exists();
            dev.report.push(format!(
                "clone cancelled and deleted after: {ms} ms, folder left: {left}"
            ));
            std::fs::write(file, dev.report.join("\n") + "\n").expect("write the report");
            ctx.send_viewport_cmd(ViewportCommand::Close);
            true
        }
        _ => false,
    }
}

fn frames(what: &str, times: &[f32]) -> String {
    let mut sorted = times.to_vec();
    sorted.sort_by(f32::total_cmp);
    let at = |q: f32| sorted[((sorted.len() - 1) as f32 * q) as usize];
    let total: f32 = sorted.iter().sum();
    format!(
        "{what}: {} frames, {:.1} fps average, frame time median {:.1} ms, 99% {:.1} ms, worst {:.1} ms",
        sorted.len(),
        sorted.len() as f32 / total * 1000.0,
        at(0.5),
        at(0.99),
        at(1.0)
    )
}

fn since_process_start() -> f64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: the pseudo handle is always valid and all pointers refer to live values.
    unsafe { GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) };
    let ticks = u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    now.as_secs_f64() * 1000.0 - (ticks as f64 / 10_000.0 - 11_644_473_600_000.0)
}
