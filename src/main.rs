#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod clock;
mod command_line;
#[cfg(feature = "dev")]
mod dev;
mod explorer;
mod fsops;
mod git;
mod job;
mod lang;
mod session;
mod shell;
mod tasks;
mod terminal;
mod text_field;
mod text_view;
mod theme;
mod vpath;
mod webview;

use eframe::egui;
use lang::Lang;
use session::Session;

fn main() {
    if let Err(message) = run() {
        show_error(&message);
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let lang = Lang::of_system();
    let session = session::sessions_root(std::env::var_os("LOCALAPPDATA"))
        .and_then(|root| {
            let session = Session::create(&root)?;
            std::thread::spawn(move || session::clean_leftovers(&root));
            Ok(session)
        })
        .map_err(|e| {
            let text = lang.t(
                "PoofPC could not create its session folder.",
                "PoofPC no pudo crear la carpeta de su sesión.",
            );
            format!("{text}\n{e}")
        })?;
    let machine = shell::Machine {
        root: session.files().to_owned(),
        address: shell::random_address(),
        git: git::find(),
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
    let result = eframe::run_native(
        "PoofPC",
        options,
        Box::new(|cc| {
            #[allow(unused_mut)]
            let mut app = app::App::new(&cc.egui_ctx, machine);
            #[cfg(feature = "dev")]
            dev::attach(&mut app);
            Ok(Box::new(app))
        }),
    );

    // The window is gone and all tasks are cancelled. If a file is still locked, the next start
    // finishes the deletion.
    let _ = session.close();
    result.map_err(|e| {
        let text = lang.t(
            "PoofPC could not open its window. It needs OpenGL 2.1 or newer.",
            "PoofPC no pudo abrir su ventana. Necesita OpenGL 2.1 o posterior.",
        );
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
