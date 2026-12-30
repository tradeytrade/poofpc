#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod archive;
mod browser;
mod clock;
mod command_line;
#[cfg(feature = "dev")]
mod dev;
mod downloads;
mod explorer;
mod fsops;
mod git;
mod help;
mod job;
mod links;
mod messages;
mod network;
mod notepad;
mod pnpm;
mod processes;
mod restart;
mod session;
mod settings;
mod settings_window;
mod shell;
mod start_menu;
mod task_manager;
mod tasks;
mod terminal;
mod text;
mod text_field;
mod text_view;
mod theme;
mod vpath;
mod webview;

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use restart::Sessions;
use settings::Store;
use std::sync::Arc;

fn main() {
    if let Err(message) = run() {
        show_error(&message);
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let (sessions, settings) = session::sessions_root(std::env::var_os("LOCALAPPDATA"))
        .and_then(|root| {
            let sessions = Sessions::start(&root)?;
            let settings = root.parent().map(|app| Store::new(app.to_owned()));
            std::thread::spawn(move || session::clean_leftovers(&root));
            Ok((Arc::new(sessions), settings.unwrap_or_default()))
        })
        .map_err(|e| {
            let text = "PoofPC could not create its session folder.";
            format!("{text}\n{}", messages::io_error(&e))
        })?;
    let git = git::find();

    let parent = |cc: &eframe::CreationContext| match cc.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(window) => Some(window.hwnd.get()),
        _ => None,
    };

    let icon = eframe::icon_data::from_png_bytes(app::LOGO).unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("PoofPC")
            .with_icon(icon)
            .with_inner_size([1100.0, 700.0])
            .with_min_inner_size([640.0, 420.0]),
        renderer: eframe::Renderer::Glow,
        centered: true,
        ..Default::default()
    };
    let used = sessions.clone();
    let result = eframe::run_native(
        "PoofPC",
        options,
        Box::new(|cc| {
            #[allow(unused_mut)]
            let mut app = app::App::new(&cc.egui_ctx, used, settings, git, parent(cc));
            #[cfg(feature = "dev")]
            dev::attach(&mut app);
            Ok(Box::new(app))
        }),
    );

    // The window is gone and all tasks are cancelled. The browser needs a moment to exit. If a file
    // is still locked after that, the next start finishes the deletion.
    job::end_family(std::time::Duration::from_secs(10));
    sessions.finish();
    result.map_err(|e| {
        let text = "PoofPC could not open its window. It needs OpenGL 2.1 or newer.";
        format!("{text}\n{e}")
    })
}

fn show_error(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, title) = (wide(message), wide("PoofPC"));
    // SAFETY: both texts end with a zero and outlive the call; no owner window is needed.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_ICONERROR,
        )
    };
}
