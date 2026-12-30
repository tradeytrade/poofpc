//! The start menu: apps with a search field, the user, and ways to restart and shut down.

use crate::settings::Program;
use crate::text_field;
use crate::theme::{self, Icon};
use eframe::egui::{
    self, Align, Align2, Area, Context, FontId, Id, Key, Layout, Modifiers, Order, Pos2, RichText,
    Sense, Ui, vec2,
};

const WIDTH: f32 = 330.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Open(Program),
    Restart,
    ShutDown,
}

#[derive(Default)]
pub struct StartMenu {
    open: bool,
    search: String,
    /// The app that Enter opens.
    chosen: usize,
    wants_focus: bool,
}

/// The apps whose name contains the text. All of them if it is empty.
fn matching(search: &str) -> Vec<Program> {
    let search = search.trim().to_lowercase();
    let fits = |p: &Program| {
        p.title().to_lowercase().contains(&search) || p.key().contains(search.as_str())
    };
    Program::ALL.into_iter().filter(fits).collect()
}

impl StartMenu {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn toggle(&mut self) {
        *self = Self {
            open: !self.open,
            wants_focus: true,
            ..Self::default()
        };
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    /// `corner` is the lower left corner of the menu.
    pub fn show(&mut self, ctx: &Context, corner: Pos2, user: &str) -> Option<Choice> {
        if !self.open {
            return None;
        }
        let id = Id::unique("start menu");
        // The click that opened the menu was outside of it too.
        let is_new = self.wants_focus;
        let mut choice = None;
        let shown = Area::new(id)
            .order(Order::Foreground)
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(corner)
            .show(ctx, |ui| {
                egui::Frame::window(ui.style())
                    .inner_margin(14)
                    .show(ui, |ui| {
                        ui.set_width(WIDTH);
                        choice = self.contents(ui, id, user);
                    });
            });
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        if choice.is_some() || escape || !is_new && shown.response.clicked_elsewhere() {
            self.close();
        }
        choice
    }

    fn contents(&mut self, ui: &mut Ui, id: Id, user: &str) -> Option<Choice> {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
            ui.painter()
                .circle_filled(rect.center(), 17.0, theme::selection());
            let initial: String = user.chars().take(1).flat_map(char::to_uppercase).collect();
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                initial,
                FontId::proportional(16.0),
                theme::TEXT,
            );
            ui.label(RichText::new(user).size(16.0).strong());
        });
        ui.add_space(6.0);

        let found = matching(&self.search);
        let field = id.with("search");
        let listening = ui.memory(|m| m.has_focus(field));
        let pressed = |key| listening && ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let last = found.len().saturating_sub(1);
        if pressed(Key::ArrowDown) {
            self.chosen = (self.chosen + 1).min(last);
        }
        if pressed(Key::ArrowUp) {
            self.chosen = self.chosen.saturating_sub(1);
        }
        let enter = pressed(Key::Enter);
        let response = text_field::show(ui, field, &mut self.search, |ui, edit| {
            let edit = edit.hint_text("Search apps").char_limit(50);
            ui.add(edit.desired_width(f32::INFINITY).margin(vec2(8.0, 6.0)))
        });
        if response.changed() {
            self.chosen = 0;
        }
        if std::mem::take(&mut self.wants_focus) {
            response.request_focus();
        }
        ui.add_space(4.0);

        let mut choice = None;
        for (i, program) in found.iter().enumerate() {
            let size = vec2(ui.available_width(), 32.0);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let name = program.title();
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
            if response.hovered() || i == self.chosen {
                let fill = if response.hovered() {
                    theme::RAISED
                } else {
                    theme::selection().gamma_multiply(0.6)
                };
                ui.painter().rect_filled(rect, 6, fill);
            }
            let square = egui::Rect::from_center_size(
                rect.left_center() + vec2(20.0, 0.0),
                vec2(22.0, 22.0),
            );
            theme::icon(ui.painter(), square, Icon::of(*program));
            ui.painter().text(
                rect.left_center() + vec2(42.0, 0.0),
                Align2::LEFT_CENTER,
                name,
                FontId::proportional(14.0),
                theme::TEXT,
            );
            if response.clicked() || enter && i == self.chosen {
                choice = Some(Choice::Open(*program));
            }
        }
        if found.is_empty() {
            ui.weak("No app has that name.");
        }
        ui.add_space(4.0);
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Settings").clicked() {
                choice = Some(Choice::Open(Program::Settings));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Shut down").clicked() {
                    choice = Some(Choice::ShutDown);
                }
                if ui.button("Restart").clicked() {
                    choice = Some(Choice::Restart);
                }
            });
        });
        choice
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_finds_apps_by_any_part_of_their_name() {
        assert_eq!(matching(" ").len(), Program::ALL.len());
        assert_eq!(matching("TERM"), [Program::Terminal]);
        assert_eq!(matching("taskmgr"), [Program::Tasks]);
        assert_eq!(matching("manager"), [Program::Tasks]);
        assert!(matching("ñ").is_empty());
    }
}
