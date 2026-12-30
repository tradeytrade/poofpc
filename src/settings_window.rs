//! The settings window. Every change applies at once.

use crate::settings::{Accent, LONGEST_USER, Program, Settings, Wallpaper, is_valid_user};
use crate::text_field;
use crate::theme;
use eframe::egui::{
    self, Color32, FontId, Rect, Response, RichText, Role, Sense, Stroke, StrokeKind, Ui, Vec2,
    WidgetInfo, vec2,
};

pub struct SettingsWindow {
    /// What is being typed. It only becomes the user name while it is valid.
    name: String,
}

impl SettingsWindow {
    pub fn new(settings: &Settings) -> Self {
        Self {
            name: settings.user.clone(),
        }
    }

    pub fn show(&mut self, ui: &mut Ui, settings: &mut Settings) {
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| self.contents(ui, settings));
    }

    fn contents(&mut self, ui: &mut Ui, settings: &mut Settings) {
        ui.strong("User name");
        ui.horizontal(|ui| {
            let id = ui.scope_id().with("name");
            text_field::show(ui, id, &mut self.name, |ui, edit| {
                let edit = edit.char_limit(LONGEST_USER * 2);
                ui.add(edit.desired_width(200.0).margin(vec2(8.0, 6.0)))
            });
            if is_valid_user(&self.name) {
                settings.user.clone_from(&self.name);
            } else {
                let rule = "1 to 20 letters, digits, spaces, dots, - or _";
                ui.colored_label(theme::WARM, rule);
            }
        });
        ui.weak("Only used inside PoofPC: in the start menu, the terminal and whoami.");

        section(ui, "Wallpaper");
        ui.horizontal_wrapped(|ui| {
            for wallpaper in Wallpaper::ALL {
                let chosen = settings.wallpaper == wallpaper;
                let response = choice(
                    ui,
                    vec2(104.0, 62.0),
                    wallpaper.name(),
                    chosen,
                    |ui, rect| {
                        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                        theme::wallpaper(&painter, rect, wallpaper);
                    },
                );
                if response.clicked() {
                    settings.wallpaper = wallpaper;
                }
            }
        });

        section(ui, "Accent color");
        ui.horizontal_wrapped(|ui| {
            for accent in Accent::ALL {
                let chosen = settings.accent == accent;
                let response = choice(ui, vec2(46.0, 28.0), accent.name(), chosen, |ui, rect| {
                    let color = theme::accent_color(accent);
                    ui.painter().rect_filled(rect.shrink(4.0), 5, color);
                });
                if response.on_hover_text(accent.name()).clicked() {
                    settings.accent = accent;
                }
            }
        });

        section(ui, "Apps");
        egui::Grid::new("apps")
            .num_columns(4)
            .spacing(vec2(26.0, 6.0))
            .show(ui, |ui| {
                ui.label("");
                for title in ["Desktop", "Taskbar", "Open at startup"] {
                    ui.label(RichText::new(title).size(12.0).color(theme::DIM));
                }
                ui.end_row();
                for program in Program::ALL {
                    ui.label(program.title());
                    for (place, list) in [
                        ("desktop", &mut settings.desktop),
                        ("taskbar", &mut settings.taskbar),
                        ("startup", &mut settings.startup),
                    ] {
                        let mut on = list.contains(&program);
                        let response = ui.checkbox(&mut on, "");
                        let name = format!("{} {place}", program.title());
                        response
                            .widget_info(|| WidgetInfo::selected(Role::CheckBox, true, on, &name));
                        if response.changed() {
                            list.retain(|p| *p != program);
                            if on {
                                list.push(program);
                            }
                            // The order is always the same one, like in the file.
                            list.sort_by_key(|p| Program::ALL.iter().position(|a| a == p));
                        }
                    }
                    ui.end_row();
                }
            });

        ui.add_space(12.0);
        ui.separator();
        if ui.button("Reset settings").clicked() {
            *settings = Settings::default();
            self.name.clone_from(&settings.user);
        }
        ui.weak("Settings are the only thing PoofPC keeps after closing. They are in:");
        ui.label(
            RichText::new(r"%LOCALAPPDATA%\PoofPC\settings.json").font(FontId::monospace(12.5)),
        );
    }
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(12.0);
    ui.strong(title);
}

/// A picture that can be chosen.
fn choice(
    ui: &mut Ui,
    size: Vec2,
    name: &str,
    chosen: bool,
    paint: impl FnOnce(&Ui, Rect),
) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, name));
    paint(ui, rect);
    let color = match (chosen, response.hovered() || response.has_focus()) {
        (true, _) => theme::accent(),
        (false, true) => theme::TEXT,
        (false, false) => Color32::TRANSPARENT,
    };
    let pen = Stroke::new(2.0, color);
    ui.painter().rect_stroke(rect, 5, pen, StrokeKind::Inside);
    response
}
