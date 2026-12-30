//! PoofPC's own look: colours, widget style and icons drawn as shapes.

use crate::settings::{Accent, Program, Wallpaper};
use eframe::egui::{
    self, Color32, CornerRadius, FontId, Margin, Painter, Pos2, Rect, Response, Role, Sense,
    Shadow, Shape, Stroke, StrokeKind, TextStyle, Ui, Vec2, WidgetInfo, epaint::Mesh, pos2, vec2,
};
use std::sync::atomic::{AtomicUsize, Ordering};

pub const NIGHT: Color32 = Color32::from_rgb(0x0e, 0x16, 0x1b);
pub const SURFACE: Color32 = Color32::from_rgb(0x17, 0x22, 0x29);
pub const RAISED: Color32 = Color32::from_rgb(0x20, 0x2e, 0x37);
pub const LINE: Color32 = Color32::from_rgb(0x2f, 0x42, 0x4d);
pub const TEXT: Color32 = Color32::from_rgb(0xe6, 0xef, 0xef);
pub const DIM: Color32 = Color32::from_rgb(0x8f, 0xa6, 0xad);
pub const WARM: Color32 = Color32::from_rgb(0xff, 0x8a, 0x65);
pub const SAND: Color32 = Color32::from_rgb(0xf2, 0xc1, 0x6b);
pub const MONO_SIZE: f32 = 13.5;

static ACCENT: AtomicUsize = AtomicUsize::new(0);

pub fn accent_color(accent: Accent) -> Color32 {
    let [r, g, b] = match accent {
        Accent::Mint => [0x3f, 0xc1, 0xa5],
        Accent::Sky => [0x5a, 0xb4, 0xf0],
        Accent::Lilac => [0xa9, 0x97, 0xf2],
        Accent::Rose => [0xe8, 0x86, 0xb4],
        Accent::Amber => [0xe3, 0xb3, 0x4f],
        Accent::Silver => [0xb4, 0xc4, 0xca],
    };
    Color32::from_rgb(r, g, b)
}

/// The color chosen in Settings.
pub fn accent() -> Color32 {
    accent_color(Accent::ALL[ACCENT.load(Ordering::Relaxed)])
}

pub fn selection() -> Color32 {
    mixed(0.38)
}

/// The accent, darkened towards the background.
fn mixed(amount: f32) -> Color32 {
    NIGHT.lerp_to_gamma(accent(), amount)
}

/// The colors of the terminal's `color` command.
pub const PALETTE: [Color32; 16] = [
    NIGHT,
    Color32::from_rgb(0x1f, 0x3b, 0x73),
    Color32::from_rgb(0x1e, 0x5b, 0x3a),
    Color32::from_rgb(0x1b, 0x5a, 0x63),
    Color32::from_rgb(0x7a, 0x26, 0x2b),
    Color32::from_rgb(0x55, 0x2f, 0x73),
    Color32::from_rgb(0x8a, 0x6a, 0x1e),
    Color32::from_rgb(0xb7, 0xc4, 0xc8),
    Color32::from_rgb(0x5d, 0x70, 0x78),
    Color32::from_rgb(0x7a, 0xb2, 0xff),
    Color32::from_rgb(0x7d, 0xe0, 0x8f),
    Color32::from_rgb(0x74, 0xdb, 0xe2),
    Color32::from_rgb(0xff, 0x8f, 0x8a),
    Color32::from_rgb(0xe6, 0x9d, 0xf0),
    Color32::from_rgb(0xf5, 0xe0, 0x7a),
    Color32::from_rgb(0xf4, 0xf8, 0xf8),
];

/// Uses this accent from now on.
pub fn set_accent(ctx: &egui::Context, accent: Accent) {
    let index = Accent::ALL.iter().position(|a| *a == accent);
    ACCENT.store(index.unwrap_or(0), Ordering::Relaxed);
    apply(ctx);
}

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
        v.hyperlink_color = accent();
        v.error_fg_color = WARM;
        v.warn_fg_color = SAND;
        v.selection.bg_fill = selection();
        v.selection.stroke = Stroke::new(1.0, TEXT);
        v.weak_text_color = Some(DIM);
        let w = &mut v.widgets;
        for (state, fill, stroke, text) in [
            (&mut w.noninteractive, SURFACE, LINE, TEXT),
            (&mut w.inactive, RAISED, RAISED, TEXT),
            (
                &mut w.hovered,
                Color32::from_rgb(0x2a, 0x3c, 0x46),
                accent(),
                TEXT,
            ),
            (&mut w.active, mixed(0.3), accent(), TEXT),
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
    Notepad,
    Tasks,
    Settings,
    About,
}

impl Icon {
    pub fn of(program: Program) -> Self {
        match program {
            Program::Terminal => Icon::Terminal,
            Program::Files => Icon::Folder,
            Program::Browser => Icon::Browser,
            Program::Notepad => Icon::Notepad,
            Program::Clone => Icon::Clone,
            Program::Tasks => Icon::Tasks,
            Program::Settings => Icon::Settings,
            Program::About => Icon::About,
        }
    }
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
                pen(0.05, accent()),
                StrokeKind::Inside,
            );
            let prompt = vec![at(0.24, 0.36), at(0.40, 0.50), at(0.24, 0.64)];
            painter.add(Shape::line(prompt, pen(0.07, accent())));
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
                (at(0.32, 0.20), accent()),
                (at(0.32, 0.80), accent()),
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
            painter.circle_stroke(planet, 0.38 * s, pen(0.06, accent()));
        }
        Icon::Notepad => {
            let paper = area(0.16, 0.12, 0.76, 0.90);
            painter.rect_filled(paper, round(0.08), TEXT);
            for y in [0.32, 0.46, 0.60] {
                painter.line_segment([at(0.27, y), at(0.62, y)], pen(0.045, DIM));
            }
            painter.line_segment([at(0.88, 0.40), at(0.58, 0.76)], pen(0.11, accent()));
            painter.circle_filled(at(0.56, 0.785), 0.035 * s, NIGHT);
        }
        Icon::Tasks => {
            painter.rect_filled(area(0.08, 0.14, 0.92, 0.86), round(0.12), NIGHT);
            painter.rect_stroke(
                area(0.08, 0.14, 0.92, 0.86),
                round(0.12),
                pen(0.05, DIM),
                StrokeKind::Inside,
            );
            for (x, y, c) in [
                (0.30, 0.52, accent()),
                (0.50, 0.32, SAND),
                (0.70, 0.60, WARM),
            ] {
                painter.line_segment([at(x, 0.74), at(x, y)], pen(0.11, c));
            }
        }
        Icon::Settings => {
            for (y, x) in [(0.26, 0.66), (0.50, 0.34), (0.74, 0.58)] {
                painter.line_segment([at(0.12, y), at(0.88, y)], pen(0.07, DIM));
                painter.circle_filled(at(x, y), 0.12 * s, accent());
                painter.circle_filled(at(x, y), 0.05 * s, NIGHT);
            }
        }
        Icon::About => {
            painter.circle_stroke(at(0.5, 0.5), 0.38 * s, pen(0.06, accent()));
            painter.circle_filled(at(0.5, 0.31), 0.055 * s, TEXT);
            painter.line_segment([at(0.5, 0.45), at(0.5, 0.70)], pen(0.09, TEXT));
        }
    }
}

/// The backgrounds are drawn, so they add nothing to the size of the app and are always sharp.
pub fn wallpaper(painter: &Painter, rect: Rect, wallpaper: Wallpaper) {
    let rgb = Color32::from_rgb;
    let (top, bottom) = match wallpaper {
        Wallpaper::Puff | Wallpaper::Grid | Wallpaper::Plain => (rgb(0x17, 0x2d, 0x35), NIGHT),
        Wallpaper::Dunes => (rgb(0x2b, 0x2a, 0x45), rgb(0x6b, 0x47, 0x4c)),
        Wallpaper::Night => (rgb(0x08, 0x0d, 0x18), rgb(0x16, 0x25, 0x38)),
        Wallpaper::Waves => (rgb(0x12, 0x2b, 0x3c), rgb(0x0c, 0x19, 0x26)),
    };
    let mut sky = Mesh::default();
    sky.colored_vertex(rect.left_top(), top);
    sky.colored_vertex(rect.right_top(), top);
    sky.colored_vertex(rect.right_bottom(), bottom);
    sky.colored_vertex(rect.left_bottom(), bottom);
    sky.add_triangle(0, 1, 2);
    sky.add_triangle(0, 2, 3);
    painter.add(sky);

    let unit = rect.height().min(rect.width());
    let at = |x: f32, y: f32| rect.min + vec2(x * rect.width(), y * rect.height());
    match wallpaper {
        Wallpaper::Puff => puff(painter, rect, unit),
        Wallpaper::Plain => {}
        Wallpaper::Dunes => {
            painter.circle_filled(at(0.74, 0.30), unit * 0.09, rgb(0xf4, 0xd6, 0xa4));
            for (base, height, phase, color) in [
                (0.62, 0.05, 0.4, rgb(0x5a, 0x3c, 0x4d)),
                (0.74, 0.07, 2.1, rgb(0x43, 0x2e, 0x42)),
                (0.87, 0.06, 4.0, rgb(0x2a, 0x20, 0x33)),
            ] {
                hill(painter, rect, color, |x| {
                    base + height * ((x * 5.0 + phase).sin() + 0.4 * (x * 11.0 + phase).sin())
                });
            }
        }
        Wallpaper::Night => {
            // The golden ratio spreads the stars without a visible pattern. They are smaller in the
            // small picture of the settings.
            let scale = (unit / 650.0).clamp(0.35, 1.6);
            for i in 0..90_u8 {
                let i = f32::from(i);
                let (x, y) = ((i * 0.618_034).fract(), (i * 0.754_878 + 0.13).fract());
                let light = (i * 0.569_84).fract();
                let color = Color32::from_white_alpha(40 + (light * 150.0) as u8);
                painter.circle_filled(at(x, y * 0.85), scale * (0.6 + light * 1.1), color);
            }
            let moon = at(0.78, 0.26);
            painter.circle_filled(moon, unit * 0.10, accent().gamma_multiply(0.10));
            painter.circle_filled(moon, unit * 0.065, rgb(0xdc, 0xe6, 0xe8));
            let shade = rgb(0x0c, 0x14, 0x21);
            painter.circle_filled(moon + vec2(0.026, -0.012) * unit, unit * 0.057, shade);
            hill(painter, rect, rgb(0x0a, 0x12, 0x1c), |x| {
                0.88 + 0.035 * ((x * 7.0).sin() + (x * 17.0 + 1.0).sin() * 0.4)
            });
        }
        Wallpaper::Waves => {
            for i in 0..6_u8 {
                let i = f32::from(i);
                let color = accent().gamma_multiply(0.05 + i * 0.02);
                hill(painter, rect, color, |x| {
                    0.42 + i * 0.10 + 0.045 * (x * (6.0 - i * 0.5) + i * 1.3).sin()
                });
            }
        }
        Wallpaper::Grid => {
            let step = unit * 0.075;
            let (columns, rows) = (rect.width() / step, rect.height() / step);
            for row in 0..=rows as u32 {
                for column in 0..=columns as u32 {
                    let (x, y) = (column as f32 / columns, row as f32 / rows);
                    let glow = 1.0 - (vec2(x - 0.72, y - 0.62).length() * 1.5).min(1.0);
                    let color = accent().gamma_multiply(0.10 + 0.5 * glow);
                    painter.circle_filled(at(x, y), unit * (0.0022 + 0.003 * glow), color);
                }
            }
        }
    }
}

/// Fills everything below a line. `height` goes from 0 at the top to 1 at the bottom.
fn hill(painter: &Painter, rect: Rect, color: Color32, height: impl Fn(f32) -> f32) {
    const STEPS: u32 = 64;
    let mut mesh = Mesh::default();
    for i in 0..=STEPS {
        let x = i as f32 / STEPS as f32;
        let left = rect.left() + x * rect.width();
        mesh.colored_vertex(pos2(left, rect.top() + height(x) * rect.height()), color);
        mesh.colored_vertex(pos2(left, rect.bottom()), color);
        if i > 0 {
            let n = i * 2;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n - 1, n, n + 1);
        }
    }
    painter.add(mesh);
}

/// One large puff drifting apart.
fn puff(painter: &Painter, rect: Rect, unit: f32) {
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
        (CORE, accent().gamma_multiply(0.07)),
        (PARTICLES, accent().gamma_multiply(0.16)),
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
    painter.add(Shape::convex_polygon(points, accent(), Stroke::NONE));
}
