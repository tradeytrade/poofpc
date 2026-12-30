//! Read-only monospaced text with selection. Only the visible rows are laid out and painted.

use crate::shell::Style;
use crate::theme;
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Rect, Sense, Ui, pos2, vec2};
use std::collections::VecDeque;

/// A place in the text. `line` counts from the first line ever added, so it survives trimming.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    line: usize,
    column: usize,
}

struct Line {
    style: Style,
    text: String,
    chars: usize,
    /// The number of rows above this line, counted from the first line ever added.
    top: usize,
}

pub struct TextView {
    lines: VecDeque<Line>,
    max_lines: usize,
    /// How many lines have been dropped from the start.
    dropped: usize,
    /// Characters per row.
    columns: usize,
    selection: Option<(Place, Place)>,
    pub scroll_to_end: bool,
    /// The rows that fit in the window.
    pub visible_rows: usize,
    /// The color of normal text, if it is not the usual one.
    pub color: Option<Color32>,
    /// The size of all lines together.
    bytes: usize,
}

/// Very long lines count as well, so that a program cannot fill the memory.
const MAX_BYTES: usize = 32 << 20;

impl TextView {
    pub fn new(max_lines: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            max_lines,
            dropped: 0,
            columns: 80,
            selection: None,
            scroll_to_end: false,
            visible_rows: 24,
            color: None,
            bytes: 0,
        }
    }

    pub fn clear(&mut self) {
        *self = Self {
            columns: self.columns,
            visible_rows: self.visible_rows,
            color: self.color,
            ..Self::new(self.max_lines)
        };
    }

    pub fn push(&mut self, style: Style, text: &str) {
        let text: String = text
            .replace('\t', "    ")
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let top = self.lines.back().map_or(0, |l| l.top + self.rows(l.chars));
        self.bytes += text.len();
        self.lines.push_back(Line {
            style,
            chars: text.chars().count(),
            text,
            top,
        });
        while self.lines.len() > self.max_lines || self.bytes > MAX_BYTES && self.lines.len() > 1 {
            let dropped = self.lines.pop_front();
            self.bytes -= dropped.map_or(0, |l| l.text.len());
            self.dropped += 1;
        }
    }

    fn rows(&self, chars: usize) -> usize {
        chars.div_ceil(self.columns).max(1)
    }

    fn set_columns(&mut self, columns: usize) {
        if columns == self.columns {
            return;
        }
        self.columns = columns;
        let mut top = 0;
        for line in &mut self.lines {
            line.top = top;
            top += line.chars.div_ceil(columns).max(1);
        }
    }

    fn total_rows(&self) -> usize {
        match (self.lines.front(), self.lines.back()) {
            (Some(first), Some(last)) => last.top + self.rows(last.chars) - first.top,
            _ => 0,
        }
    }

    /// The line shown at `row`, and which of its rows that is.
    fn line_at(&self, row: usize) -> Option<(usize, usize)> {
        let row = row + self.lines.front()?.top;
        let index = self
            .lines
            .partition_point(|l| l.top <= row)
            .checked_sub(1)?;
        Some((index, row - self.lines[index].top))
    }

    fn row_text(&self, index: usize, sub_row: usize) -> String {
        let line = &self.lines[index];
        let start = sub_row * self.columns;
        if line.chars == line.text.len() {
            // Plain ASCII: characters are bytes, so very long lines stay fast.
            return line.text[start..(start + self.columns).min(line.chars)].to_owned();
        }
        line.text.chars().skip(start).take(self.columns).collect()
    }

    fn selected(&self) -> Option<(Place, Place)> {
        let (a, b) = self.selection?;
        (a != b).then(|| (a.min(b), a.max(b)))
    }

    pub fn has_selection(&self) -> bool {
        self.selected().is_some()
    }

    pub fn selected_text(&self) -> String {
        let Some((from, to)) = self.selected() else {
            return String::new();
        };
        let mut out = Vec::new();
        for number in from.line.max(self.dropped)..=to.line {
            let Some(line) = self.lines.get(number - self.dropped) else {
                break;
            };
            let start = if number == from.line { from.column } else { 0 };
            let end = if number == to.line {
                to.column
            } else {
                line.chars
            };
            out.push(
                line.text
                    .chars()
                    .skip(start)
                    .take(end.saturating_sub(start))
                    .collect::<String>(),
            );
        }
        out.join("\n")
    }

    pub fn select_all(&mut self) {
        if let Some(last) = self.lines.back() {
            let end = Place {
                line: self.dropped + self.lines.len() - 1,
                column: last.chars,
            };
            let start = Place {
                line: self.dropped,
                column: 0,
            };
            self.selection = Some((start, end));
        }
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    /// Shows the text, with `footer` right below its last line. `menu` adds to the right-click menu.
    pub fn show(&mut self, ui: &mut Ui, menu: impl FnOnce(&mut Ui), footer: impl FnOnce(&mut Ui)) {
        let font = FontId::monospace(theme::MONO_SIZE);
        let (char_width, row_height) =
            ui.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font) + 2.0));
        let scroll_bar = ui.spacing().scroll.allocated_width() + 4.0;
        let columns = ((ui.available_width() - scroll_bar) / char_width) as usize;
        self.set_columns(columns.max(10));
        self.visible_rows = (ui.available_height() / row_height) as usize;
        let text_height = self.total_rows() as f32 * row_height;

        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .scroll_source(egui::containers::scroll_area::ScrollSource {
                drag: egui::containers::scroll_area::DragScroll::Never,
                ..Default::default()
            })
            .stick_to_bottom(true)
            .show_viewport(ui, |ui, viewport| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let width = ui.available_width();
                let size = vec2(width, text_height);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                // The empty space below the text reacts to the mouse as well.
                let bottom = rect.bottom().max(ui.clip_rect().bottom());
                let response = ui
                    .interact(
                        rect.with_max_y(bottom),
                        ui.scope_id().with("text"),
                        Sense::click_and_drag(),
                    )
                    .on_hover_cursor(CursorIcon::Text);
                let place_at = |view: &Self, p: egui::Pos2| {
                    let row = ((p.y - rect.top()) / row_height).max(0.0) as usize;
                    let row = row.min(view.total_rows().saturating_sub(1));
                    let (index, sub_row) = view.line_at(row)?;
                    let column = ((p.x - rect.left()) / char_width).round().max(0.0) as usize;
                    let column = sub_row * view.columns + column.min(view.columns);
                    Some(Place {
                        line: view.dropped + index,
                        column: column.min(view.lines[index].chars),
                    })
                };
                if let Some(pointer) = response.interact_pointer_pos() {
                    let place = place_at(self, pointer);
                    if response.drag_started_by(egui::PointerButton::Primary) {
                        let origin = ui.input(|i| i.pointer.press_origin());
                        let start = origin.and_then(|p| place_at(self, p)).or(place);
                        self.selection = start.zip(place);
                    } else if response.dragged_by(egui::PointerButton::Primary) {
                        if let (Some(s), Some(place)) = (&mut self.selection, place) {
                            s.1 = place;
                        }
                        let visible = ui.clip_rect();
                        let beyond = (visible.top() - pointer.y).max(0.0)
                            - (pointer.y - visible.bottom()).max(0.0);
                        if beyond != 0.0 {
                            ui.scroll_with_delta(vec2(0.0, beyond));
                            ui.ctx().request_repaint();
                        }
                    } else if response.clicked() {
                        self.selection = None;
                    }
                }
                response.context_menu(|ui| {
                    let copy = egui::Button::new("Copy");
                    if ui.add_enabled(self.has_selection(), copy).clicked() {
                        ui.ctx().copy_text(self.selected_text());
                        ui.close();
                    }
                    menu(ui);
                    if ui.button("Select all").clicked() {
                        self.select_all();
                        ui.close();
                    }
                });

                let first = (viewport.top() / row_height).max(0.0) as usize;
                let count = (viewport.height() / row_height) as usize + 2;
                let selected = self.selected();
                for row in first..(first + count).min(self.total_rows()) {
                    let Some((index, sub_row)) = self.line_at(row) else {
                        break;
                    };
                    let line = &self.lines[index];
                    let at = pos2(rect.left(), rect.top() + row as f32 * row_height);
                    if let Some((from, to)) = selected {
                        let number = self.dropped + index;
                        let base = sub_row * self.columns;
                        let start = if number > from.line { 0 } else { from.column };
                        let end = if number < to.line {
                            line.chars + 1
                        } else {
                            to.column
                        };
                        let start = start.max(base);
                        let end = end.min(base + self.columns);
                        if (from.line..=to.line).contains(&number) && start < end {
                            let x = |column| at.x + (column - base) as f32 * char_width;
                            let bottom = at.y + row_height;
                            let area =
                                Rect::from_min_max(pos2(x(start), at.y), pos2(x(end), bottom));
                            ui.painter().rect_filled(area, 0, theme::selection());
                        }
                    }
                    let text = self.row_text(index, sub_row);
                    let color = match line.style {
                        Style::Normal => self.color.unwrap_or(theme::TEXT),
                        Style::Dim => theme::DIM,
                        Style::Error => theme::WARM,
                        Style::Input => theme::accent(),
                    };
                    ui.painter().text(
                        at + vec2(0.0, 1.0),
                        Align2::LEFT_TOP,
                        text,
                        font.clone(),
                        color,
                    );
                }
                let below = ui.scope(footer).response.rect;
                if std::mem::take(&mut self.scroll_to_end) {
                    ui.scroll_to_rect(below, None);
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(lines: &[&str], columns: usize, max_lines: usize) -> TextView {
        let mut v = TextView::new(max_lines);
        v.set_columns(columns);
        for l in lines {
            v.push(Style::Normal, l);
        }
        v
    }

    fn rows(v: &TextView) -> Vec<String> {
        (0..v.total_rows())
            .map(|r| v.line_at(r).map(|(i, s)| v.row_text(i, s)).unwrap())
            .collect()
    }

    #[test]
    fn long_lines_wrap_and_rewrap_when_the_width_changes() {
        let mut v = view(&["abcdefg", "", "ñandú x"], 3, 100);
        assert_eq!(rows(&v), ["abc", "def", "g", "", "ñan", "dú ", "x"]);
        v.set_columns(10);
        assert_eq!(rows(&v), ["abcdefg", "", "ñandú x"]);
    }

    #[test]
    fn scrollback_is_capped_and_keeps_the_newest_lines() {
        let v = view(&["one one", "two", "three", "four"], 4, 2);
        assert_eq!(v.lines.len(), 2);
        assert_eq!(rows(&v), ["thre", "e", "four"]);
    }

    #[test]
    fn huge_lines_do_not_fill_the_memory() {
        let line = "x".repeat(MAX_BYTES / 4);
        let v = view(&[line.as_str(); 9], 80, 100);
        assert_eq!((v.lines.len(), v.bytes), (4, MAX_BYTES));
    }

    #[test]
    fn selection_copies_across_lines_in_either_direction() {
        let mut v = view(&["hello", "ñandú", "world"], 80, 100);
        let (a, b) = (Place { line: 0, column: 3 }, Place { line: 2, column: 2 });
        v.selection = Some((b, a));
        assert_eq!(v.selected_text(), "lo\nñandú\nwo");
        v.select_all();
        assert_eq!(v.selected_text(), "hello\nñandú\nworld");
    }

    #[test]
    fn selection_survives_lines_dropping_off_the_start() {
        let mut v = view(&["a", "b", "c"], 80, 3);
        v.selection = Some((Place { line: 0, column: 0 }, Place { line: 2, column: 1 }));
        v.push(Style::Normal, "d");
        assert_eq!(v.selected_text(), "b\nc");
    }

    #[test]
    fn tabs_and_control_characters_are_cleaned() {
        let v = view(&["a\tb\u{1b}[0m\r"], 80, 10);
        assert_eq!(rows(&v), ["a    b[0m"]);
    }
}
