//! What every editable text field shares: safe pasting and a right-click menu.

use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::{Button, Context, Event, Id, Response, TextEdit, Ui, ViewportCommand};

/// Shows a one-line text field. `add` finishes its look and places it.
pub fn show(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    add: impl FnOnce(&mut Ui, TextEdit) -> Response,
) -> Response {
    let focused = ui.memory(|m| m.has_focus(id));
    if focused {
        ui.input_mut(|i| {
            for event in &mut i.events {
                if let Event::Paste(pasted) = event {
                    *pasted = one_line(pasted);
                }
            }
        });
    }
    with_menu(ui, id, text, |ui, text| {
        add(ui, TextEdit::singleline(text).id(id))
    })
}

/// Adds the right-click menu to any text field.
pub fn with_menu(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    add: impl FnOnce(&mut Ui, &mut String) -> Response,
) -> Response {
    let ctx = ui.ctx().clone();
    let focused = ctx.memory(|m| m.has_focus(id));

    // egui moves the cursor on a right-click. Keep the selection instead, for Copy and Paste.
    let kept_id = id.with("selection before the menu");
    if ctx.input(|i| i.pointer.secondary_pressed()) {
        let kept = focused.then(|| range(&ctx, id)).flatten();
        ctx.data_mut(|d| d.insert_temp(kept_id, kept));
    }
    let response = add(ui, text);
    let menu_open = response.context_menu_opened();
    if menu_open || response.secondary_clicked() || ctx.input(|i| i.pointer.secondary_down()) {
        let kept = ctx.data(|d| d.get_temp::<Option<CCursorRange>>(kept_id));
        if let Some(kept) = kept.flatten() {
            select(&ctx, id, kept);
        }
    }
    // Clicking in the menu must not count as leaving the field.
    if menu_open || response.secondary_clicked() {
        response.request_focus();
    }
    response.context_menu(|ui| {
        let selected = selected_text(&ctx, id, text);
        let copy = Button::new("Copy");
        if ui.add_enabled(!selected.is_empty(), copy).clicked() {
            ctx.copy_text(selected);
            ui.close();
        }
        if ui.button("Paste").clicked() {
            request_paste(&ctx);
            ui.close();
        }
        if ui.button("Select all").clicked() {
            select_all(&ctx, id, text);
            ui.close();
        }
    });
    response
}

/// Makes the text on the Windows clipboard arrive at the focused field in the next frame.
pub fn request_paste(ctx: &Context) {
    ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
}

/// Line breaks and tabs become spaces and other control characters go, so a paste can never press Enter.
fn one_line(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .map(|c| match c {
            '\n' | '\r' | '\t' | '\u{85}' | '\u{2028}' | '\u{2029}' => ' ',
            c => c,
        })
        .filter(|c| !c.is_control())
        .collect()
}

fn range(ctx: &Context, id: Id) -> Option<CCursorRange> {
    TextEdit::load_state(ctx, id)?.cursor.char_range()
}

pub fn select(ctx: &Context, id: Id, range: CCursorRange) {
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(range));
    state.store(ctx, id);
}

pub fn select_all(ctx: &Context, id: Id, text: &str) {
    let end = CCursor::new(text.chars().count());
    select(ctx, id, CCursorRange::two(CCursor::new(0), end));
}

pub fn move_to_end(ctx: &Context, id: Id, text: &str) {
    let end = CCursor::new(text.chars().count());
    select(ctx, id, CCursorRange::one(end));
}

pub fn selected_text(ctx: &Context, id: Id, text: &str) -> String {
    let Some(range) = range(ctx, id) else {
        return String::new();
    };
    let (a, b) = (range.primary.index.0, range.secondary.index.0);
    text.chars().skip(a.min(b)).take(a.abs_diff(b)).collect()
}

#[cfg(test)]
mod tests {
    use super::one_line;

    #[test]
    fn pasted_text_becomes_one_line_without_control_characters() {
        assert_eq!(one_line("a\r\nb\nc\rd\u{2028}e\u{85}f"), "a b c d e f");
        assert_eq!(
            one_line("\u{1b}[31mx\u{0}\u{7}\u{8}y\u{7f}\u{9b}"),
            "[31mxy"
        );
        assert_eq!(one_line("a\tb\t\tc"), "a b  c");
        let url = format!("https://github.com/{}?a=1&b=%20#ñ", "x".repeat(5000));
        assert_eq!(one_line(&url), url);
        let spanish = "áéíóú ÁÉÍÓÚ ñÑ üÜ ¿¡ e\u{301} 😀";
        assert_eq!(one_line(spanish), spanish);
    }
}
