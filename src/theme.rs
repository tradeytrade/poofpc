//! PoofPC's own look: colours, widget style and icons drawn as shapes.

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Margin, Painter, Pos2, Rect, Response, Role, Sense,
    Shadow, Shape, Stroke, StrokeKind, TextStyle, Ui, Vec2, WidgetInfo, epaint::Mesh, pos2, vec2,
};

pub const NIGHT: Color32 = Color32::from_rgb(0x0e, 0x16, 0x1b);
pub const SURFACE: Color32 = Color32::from_rgb(0x17, 0x22, 0x29);
pub const RAISED: Color32 = Color32::from_rgb(0x20, 0x2e, 0x37);
pub const LINE: Color32 = Color32::from_rgb(0x2f, 0x42, 0x4d);
pub const TEXT: Color32 = Color32::from_rgb(0xe6, 0xef, 0xef);
pub const DIM: Color32 = Color32::from_rgb(0x8f, 0xa6, 0xad);
pub const MINT: Color32 = Color32::from_rgb(0x3f, 0xc1, 0xa5);
pub const WARM: Color32 = Color32::from_rgb(0xff, 0x8a, 0x65);
pub const SAND: Color32 = Color32::from_rgb(0xf2, 0xc1, 0x6b);
pub const SELECTION: Color32 = Color32::from_rgb(0x24, 0x54, 0x55);
pub const MONO_SIZE: f32 = 13.5;

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        for (kind, size) in [
            (TextStyle::Small, 11.5),
            (TextStyle::Body, 14.0),
            (TextStyle::Button, 14.0),
            (TextStyle::Heading, 20.0),
        ] {
            style.text_styles.insert(kind, FontId::proportional(size));
        }
        let mono = FontId::monospace(MONO_SIZE);
        style.text_styles.insert(TextStyle::Monospace, mono);
        style.spacing.item_spacing = vec2(8.0, 6.0);
        style.spacing.button_padding = vec2(10.0, 5.0);
        style.spacing.window_margin = Margin::same(8);
        style.spacing.menu_margin = Margin::same(6);

        let v = &mut style.visuals;
        v.panel_fill = NIGHT;
        v.window_fill = SURFACE;
        v.window_stroke = Stroke::new(1.0, LINE);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(8);
        v.window_shadow = Shadow {
            offset: [0, 10],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(110),
        };
        v.popup_shadow = Shadow {
            offset: [0, 4],
            blur: 12,
            spread: 0,
            color: Color32::from_black_alpha(90),
        };
        v.extreme_bg_color = NIGHT;
        v.faint_bg_color = Color32::from_rgb(0x1b, 0x27, 0x2f);
        v.hyperlink_color = MINT;
        v.error_fg_color = WARM;
        v.warn_fg_color = SAND;
        v.selection.bg_fill = SELECTION;
        v.selection.stroke = Stroke::new(1.0, TEXT);
        v.weak_text_color = Some(DIM);
        let w = &mut v.widgets;
        for (state, fill, stroke, text) in [
            (&mut w.noninteractive, SURFACE, LINE, TEXT),
            (&mut w.inactive, RAISED, RAISED, TEXT),
            (
                &mut w.hovered,
                Color32::from_rgb(0x2a, 0x3c, 0x46),
                MINT,
                TEXT,
            ),
            (
                &mut w.active,
                Color32::from_rgb(0x1d, 0x4a, 0x47),
                MINT,
                TEXT,
            ),
            (&mut w.open, RAISED, LINE, TEXT),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::new(1.0, stroke);
            state.fg_stroke = Stroke::new(1.0, text);
            state.corner_radius = CornerRadius::same(6);
            state.expansion = 0.0;
        }
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Terminal,
    Folder,
    File,
    Link,
    Clone,
    Browser,
    About,
}

/// Draws an icon inside a square.
pub fn icon(painter: &Painter, square: Rect, icon: Icon) {
    let s = square.width();
    let at = |x: f32, y: f32| square.min + vec2(x * s, y * s);
    let area = |x0, y0, x1, y1| Rect::from_min_max(at(x0, y0), at(x1, y1));
    let round = |r: f32| CornerRadius::same((r * s).round().max(1.0) as u8);
    let pen = |w: f32, c| Stroke::new((w * s).max(1.0), c);
    match icon {
        Icon::Terminal => {
            painter.rect_filled(area(0.06, 0.12, 0.94, 0.88), round(0.14), NIGHT);
            painter.rect_stroke(
                area(0.06, 0.12, 0.94, 0.88),
                round(0.14),
                pen(0.05, MINT),
                StrokeKind::Inside,
            );
            let prompt = vec![at(0.24, 0.36), at(0.40, 0.50), at(0.24, 0.64)];
            painter.add(Shape::line(prompt, pen(0.07, MINT)));
            painter.line_segment([at(0.48, 0.66), at(0.72, 0.66)], pen(0.07, TEXT));
        }
        Icon::Folder => {
            painter.rect_filled(
                area(0.08, 0.18, 0.48, 0.50),
                round(0.08),
                Color32::from_rgb(0xc9, 0x93, 0x3f),
            );
            painter.rect_filled(area(0.08, 0.28, 0.92, 0.84), round(0.09), SAND);
            let shine = Color32::from_white_alpha(45);
            painter.rect_filled(area(0.08, 0.28, 0.92, 0.38), round(0.05), shine);
        }
        Icon::File | Icon::Link => {
            painter.rect_filled(
                area(0.20, 0.10, 0.80, 0.90),
                round(0.08),
                Color32::from_rgb(0xc4, 0xd3, 0xd6),
            );
            let ink = if icon == Icon::File { DIM } else { WARM };
            for (y, x1) in [(0.32, 0.66), (0.48, 0.66), (0.64, 0.54)] {
                painter.line_segment([at(0.32, y), at(x1, y)], pen(0.05, ink));
            }
        }
        Icon::Clone => {
            painter.line_segment([at(0.32, 0.24), at(0.32, 0.76)], pen(0.07, DIM));
            let branch = vec![at(0.32, 0.62), at(0.56, 0.54), at(0.70, 0.36)];
            painter.add(Shape::line(branch, pen(0.07, DIM)));
            for (p, c) in [
                (at(0.32, 0.20), MINT),
                (at(0.32, 0.80), MINT),
                (at(0.71, 0.30), WARM),
            ] {
                painter.circle_filled(p, 0.12 * s, c);
                painter.circle_filled(p, 0.05 * s, NIGHT);
            }
        }
        Icon::Browser => {
            let planet = at(0.5, 0.5);
            painter.circle_filled(planet, 0.38 * s, NIGHT);
            let line = pen(0.045, DIM);
            painter.line_segment([at(0.12, 0.5), at(0.88, 0.5)], line);
            painter.line_segment([at(0.5, 0.12), at(0.5, 0.88)], line);
            let middle = vec2(0.17 * s, 0.38 * s);
            painter.add(egui::epaint::EllipseShape::stroke(planet, middle, line));
            painter.circle_stroke(planet, 0.38 * s, pen(0.06, MINT));
        }
        Icon::About => {
            painter.circle_stroke(at(0.5, 0.5), 0.38 * s, pen(0.06, MINT));
            painter.circle_filled(at(0.5, 0.31), 0.055 * s, TEXT);
            painter.line_segment([at(0.5, 0.45), at(0.5, 0.70)], pen(0.09, TEXT));
        }
    }
}

/// A quiet night sky with one large puff drifting apart.
pub fn wallpaper(painter: &Painter, rect: Rect) {
    let mut mesh = Mesh::default();
    let top = Color32::from_rgb(0x15, 0x2a, 0x32);
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), Color32::from_rgb(0x19, 0x30, 0x37));
    mesh.colored_vertex(rect.right_bottom(), Color32::from_rgb(0x12, 0x1c, 0x23));
    mesh.colored_vertex(rect.left_bottom(), NIGHT);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(mesh);

    let unit = rect.height().min(rect.width());
    let center = pos2(rect.right() - unit * 0.40, rect.bottom() - unit * 0.42);
    // (x, y, radius) around the centre, from the dense core to the loose particles.
    const CORE: &[(f32, f32, f32)] =
        &[(-0.16, 0.06, 0.17), (0.02, -0.04, 0.20), (0.13, 0.09, 0.14)];
    const PARTICLES: &[(f32, f32, f32)] = &[
        (0.22, -0.15, 0.060),
        (0.28, 0.00, 0.042),
        (0.29, -0.22, 0.030),
        (0.15, -0.28, 0.026),
        (0.35, -0.10, 0.018),
    ];
    const SPARKS: &[(f32, f32, f32)] = &[
        (0.37, -0.27, 0.011),
        (0.24, -0.34, 0.009),
        (0.33, 0.06, 0.008),
    ];
    for (group, color) in [
        (CORE, MINT.gamma_multiply(0.07)),
        (PARTICLES, MINT.gamma_multiply(0.16)),
        (SPARKS, WARM.gamma_multiply(0.75)),
    ] {
        for &(x, y, r) in group {
            painter.circle_filled(center + vec2(x, y) * unit, r * unit, color);
        }
    }
}

#[derive(Clone, Copy)]
pub enum Glyph {
    Left,
    Right,
    Up,
    Refresh,
    Stop,
    Home,
}

/// A button with a drawn symbol, so that it does not depend on any font.
pub fn glyph_button(ui: &mut Ui, enabled: bool, glyph: Glyph, name: &str) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(34.0, 27.0), sense);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    let look = ui.style().interact(&response);
    let fill = if enabled { look.weak_bg_fill } else { SURFACE };
    ui.painter().rect_filled(rect, 6, fill);
    let pen = Stroke::new(1.6, if enabled { TEXT } else { LINE });
    let c = rect.center();
    match glyph {
        Glyph::Left | Glyph::Right => {
            let tip = if matches!(glyph, Glyph::Left) {
                -5.5
            } else {
                5.5
            };
            ui.painter()
                .line_segment([c - vec2(5.5, 0.0), c + vec2(5.5, 0.0)], pen);
            let head = vec![
                c + vec2(tip * 0.2, -4.5),
                c + vec2(tip, 0.0),
                c + vec2(tip * 0.2, 4.5),
            ];
            ui.painter().add(Shape::line(head, pen));
        }
        Glyph::Up => {
            ui.painter()
                .line_segment([c - vec2(0.0, 5.5), c + vec2(0.0, 5.5)], pen);
            let head = vec![
                c + vec2(-4.5, -1.0),
                c - vec2(0.0, 5.5),
                c + vec2(4.5, -1.0),
            ];
            ui.painter().add(Shape::line(head, pen));
        }
        Glyph::Stop => {
            for side in [1.0, -1.0] {
                let corner = vec2(4.5, 4.5 * side);
                ui.painter().line_segment([c - corner, c + corner], pen);
            }
        }
        Glyph::Home => {
            let points = [
                (-6.0, 0.0),
                (0.0, -5.5),
                (6.0, 0.0),
                (4.0, 0.0),
                (4.0, 5.5),
                (-4.0, 5.5),
                (-4.0, 0.0),
                (-6.0, 0.0),
            ];
            let house = points.map(|(x, y)| c + vec2(x, y)).to_vec();
            ui.painter().add(Shape::line(house, pen));
        }
        Glyph::Refresh => {
            let point = |degrees: i32| c + Vec2::angled((degrees as f32).to_radians()) * 5.5;
            let arc = (-20..=270).step_by(15).map(point).collect();
            ui.painter().add(Shape::line(arc, pen));
            let tip = point(270);
            let head = vec![
                tip + vec2(-0.5, -3.5),
                tip + vec2(4.0, 0.0),
                tip + vec2(-0.5, 3.5),
            ];
            ui.painter()
                .add(Shape::convex_polygon(head, pen.color, Stroke::NONE));
        }
    }
    response
}

/// The small triangle next to the column that a list is sorted by.
pub fn sort_mark(painter: &Painter, at: Pos2, descending: bool) {
    let tip = if descending { 2.5 } else { -2.5 };
    let points = vec![
        at + vec2(-4.0, -tip),
        at + vec2(4.0, -tip),
        at + vec2(0.0, tip),
    ];
    painter.add(Shape::convex_polygon(points, MINT, Stroke::NONE));
}
