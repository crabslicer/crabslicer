// SPDX-License-Identifier: AGPL-3.0-only

//! The look: colors, sizes, and the few parts that egui does not have.

use crabslicer_view::{Color, LineKind, Palette};
use eframe::egui::{
    Align2, Color32, Context, CornerRadius, FontId, Margin, Mesh, Rect, Response, Role, Sense, Shape, Stroke,
    StrokeKind, TextStyle, Theme, ThemePreference, Ui, UiBuilder, Vec2, Visuals, WidgetInfo, epaint::CubicBezierShape,
    pos2, vec2,
};

pub struct Look {
    pub bar: Color32,
    pub bar_ink: Color32,
    pub bar_accent: Color32,
    pub panel: Color32,
    pub rule: Color32,
    pub field: Color32,
    pub ink: Color32,
    pub dim: Color32,
    pub hover: Color32,
    pub accent: Color32,
    pub on_accent: Color32,

    /// Behind what is chosen.
    pub chosen: Color32,
    pub error: Color32,
    pub backdrop: [Color32; 2],
    pub bed: Color32,
    pub grid: [Color32; 3],
    pub model: Color32,
    pub travel: Color32,
    pub wipe: Color32,

    /// Where the filament is pushed forward again. Where it is pulled back, it is `error`.
    pub restart: Color32,
    pub seam: Color32,
}

const DARK: Look = Look {
    bar: Color32::from_rgb(0x19, 0x1d, 0x26),
    bar_ink: Color32::from_rgb(0xe6, 0xe9, 0xef),
    bar_accent: Color32::from_rgb(0xff, 0xb3, 0x94),
    panel: Color32::from_rgb(0x26, 0x2b, 0x35),
    rule: Color32::from_rgb(0x40, 0x48, 0x57),
    field: Color32::from_rgb(0x1b, 0x1f, 0x28),
    ink: Color32::from_rgb(0xe6, 0xe9, 0xef),
    dim: Color32::from_rgb(0xa9, 0xb1, 0xc0),
    hover: Color32::from_rgb(0x36, 0x3d, 0x4b),
    accent: Color32::from_rgb(0xf0, 0x69, 0x3b),
    on_accent: Color32::from_rgb(0x1d, 0x0b, 0x04),
    chosen: Color32::from_rgb(0x4a, 0x2f, 0x29),
    error: Color32::from_rgb(0xff, 0x9a, 0x8a),
    backdrop: [Color32::from_rgb(0x34, 0x3a, 0x47), Color32::from_rgb(0x26, 0x2b, 0x35)],
    bed: Color32::from_rgb(0x2b, 0x30, 0x3b),
    grid: [
        Color32::from_rgb(0x3d, 0x44, 0x52),
        Color32::from_rgb(0x50, 0x59, 0x69),
        Color32::from_rgb(0x6d, 0x78, 0x8c),
    ],
    model: Color32::from_rgb(0xa8, 0xb6, 0xcd),
    travel: Color32::from_rgb(0x6c, 0xb6, 0xff),
    wipe: Color32::from_rgb(0x5f, 0xe0, 0xd0),
    restart: Color32::from_rgb(0x8c, 0xe0, 0x7a),
    seam: Color32::from_rgb(0xd9, 0x4c, 0xf5),
};

const LIGHT: Look = Look {
    bar: Color32::from_rgb(0x2b, 0x30, 0x3b),
    bar_ink: Color32::from_rgb(0xe6, 0xe9, 0xef),
    bar_accent: Color32::from_rgb(0xff, 0xb3, 0x94),
    panel: Color32::from_rgb(0xf8, 0xf9, 0xfb),
    rule: Color32::from_rgb(0xcd, 0xd3, 0xdd),
    field: Color32::WHITE,
    ink: Color32::from_rgb(0x1f, 0x25, 0x30),
    dim: Color32::from_rgb(0x56, 0x60, 0x72),
    hover: Color32::from_rgb(0xe6, 0xea, 0xf1),
    accent: Color32::from_rgb(0xc4, 0x43, 0x1a),
    on_accent: Color32::WHITE,
    chosen: Color32::from_rgb(0xfb, 0xe3, 0xda),
    error: Color32::from_rgb(0xb3, 0x26, 0x1e),
    backdrop: [Color32::from_rgb(0xe9, 0xed, 0xf3), Color32::from_rgb(0xcc, 0xd3, 0xde)],
    bed: Color32::from_rgb(0xdd, 0xe2, 0xea),
    grid: [
        Color32::from_rgb(0xc8, 0xcf, 0xda),
        Color32::from_rgb(0xad, 0xb7, 0xc6),
        Color32::from_rgb(0x7f, 0x8b, 0x9e),
    ],
    model: Color32::from_rgb(0x92, 0xa6, 0xc4),
    travel: Color32::from_rgb(0x1f, 0x6f, 0xb5),
    wipe: Color32::from_rgb(0x0b, 0x80, 0x74),
    restart: Color32::from_rgb(0x2b, 0x80, 0x2b),
    seam: Color32::from_rgb(0xb0, 0x1c, 0xd0),
};

/// Of the lines, by their kind.
const LINES: [Color32; LineKind::ALL.len()] = [
    Color32::from_rgb(0xdf, 0xe5, 0xee),
    Color32::from_rgb(0x7d, 0x8b, 0xa3),
    Color32::from_rgb(0xe0, 0x4f, 0x8a),
    Color32::from_rgb(0xd9, 0xac, 0x3f),
    Color32::from_rgb(0x7f, 0xa0, 0x63),
    Color32::from_rgb(0xf0, 0x69, 0x3b),
    Color32::from_rgb(0x3f, 0xa9, 0xbe),
    Color32::from_rgb(0xa4, 0x81, 0xdc),
    Color32::from_rgb(0x4c, 0xb2, 0x86),
    Color32::from_rgb(0xa9, 0xd6, 0x5c),
    Color32::from_rgb(0x8d, 0x95, 0xa3),
];

/// Of the axes: x, y and z.
pub const AXES: [Color32; 3] =
    [Color32::from_rgb(0xe5, 0x48, 0x4d), Color32::from_rgb(0x3f, 0xa8, 0x5a), Color32::from_rgb(0x3d, 0x8b, 0xe8)];

/// Of what is painted on a model: where supports should be, and where not.
pub const PAINTS: [Color32; 2] = [Color32::from_rgb(0x3d, 0x8b, 0xe8), Color32::from_rgb(0xe5, 0x48, 0x4d)];

/// The same for seams.
pub const SEAMS: [Color32; 2] = [Color32::from_rgb(0x12, 0xa5, 0x94), Color32::from_rgb(0xe0, 0x8a, 0x1e)];

/// Of shapes around a model: what is cut out of it, and where it has other settings.
pub const PARTS: [Color32; 2] = [Color32::from_rgb(0x6f, 0x76, 0x80), Color32::from_rgb(0xa8, 0x5c, 0xe0)];

/// Of discs of brim that were put at a model.
pub const EARS: Color32 = Color32::from_rgb(0x3f, 0xa8, 0x5a);

/// From the lowest value to the highest.
pub const SCALE: [Color32; 3] =
    [Color32::from_rgb(0x3a, 0x7a, 0xbe), Color32::from_rgb(0xd6, 0xc4, 0x78), Color32::from_rgb(0xe8, 0x56, 0x2c)];

const NOZZLE: [Color32; 2] = [Color32::from_rgb(0xd8, 0xa2, 0x3a), Color32::from_rgb(0x9a, 0xa3, 0xb2)];

/// For what is as it should be.
#[cfg(not(target_arch = "wasm32"))]
pub fn good(look: &Look) -> Color32 {
    look.restart
}

pub fn line_color(kind: LineKind) -> Color32 {
    LINES[kind as usize]
}

impl Look {
    pub fn of(theme: Theme) -> &'static Self {
        match theme {
            Theme::Dark => &DARK,
            Theme::Light => &LIGHT,
        }
    }

    pub fn palette(&self) -> Palette {
        Palette {
            backdrop: self.backdrop.map(screen),
            bed: screen(self.bed),
            grid: self.grid.map(screen),
            model: screen(self.model),
            lines: LINES.map(screen),
            scale: SCALE.map(screen),
            travel: screen(self.travel),
            wipe: screen(self.wipe),
            marks: [self.error, self.restart, self.seam].map(screen),
            nozzle: NOZZLE.map(screen),
        }
    }

    /// Gives egui's own parts the same look.
    fn visuals(&self, theme: Theme) -> Visuals {
        let mut visuals = theme.default_visuals();
        let radius = CornerRadius::same(6);

        visuals.override_text_color = Some(self.ink);
        visuals.weak_text_color = Some(self.dim);
        visuals.selection.bg_fill = self.chosen;
        visuals.selection.stroke = Stroke::new(1.5, self.ink);
        visuals.window_fill = self.panel;
        visuals.hyperlink_color = self.accent;
        visuals.window_stroke = Stroke::new(1.0, self.rule);
        visuals.panel_fill = self.panel;
        visuals.extreme_bg_color = self.field;
        visuals.text_edit_bg_color = Some(self.field);
        visuals.slider_trailing_fill = true;

        for (widget, fill, rule) in [
            (&mut visuals.widgets.noninteractive, self.panel, self.rule),
            (&mut visuals.widgets.inactive, self.field, self.rule),
            (&mut visuals.widgets.hovered, self.hover, self.dim),
            (&mut visuals.widgets.active, self.hover, self.accent),
            (&mut visuals.widgets.open, self.hover, self.dim),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::new(1.0, rule);
            widget.fg_stroke = Stroke::new(1.5, self.ink);
            widget.corner_radius = radius;
            widget.expansion = 0.0;
        }

        visuals
    }
}

pub fn screen(color: Color32) -> Color {
    [color.r(), color.g(), color.b()].map(|value| f32::from(value) / 255.0)
}

pub fn install(context: &Context) {
    // Dark, unless something was chosen an earlier time.
    if context.options(|options| options.theme_preference) == ThemePreference::System {
        context.set_theme(Theme::Dark);
    }

    for theme in [Theme::Dark, Theme::Light] {
        context.set_visuals_of(theme, Look::of(theme).visuals(theme));
    }

    context.all_styles_mut(|style| {
        style.text_styles.insert(TextStyle::Body, FontId::proportional(13.5));
        style.text_styles.insert(TextStyle::Button, FontId::proportional(13.5));
        style.text_styles.insert(TextStyle::Heading, FontId::proportional(15.0));
        style.text_styles.insert(TextStyle::Small, FontId::proportional(12.0));
        style.spacing.item_spacing = vec2(8.0, 6.0);
        style.spacing.button_padding = vec2(9.0, 5.0);
        style.spacing.interact_size.y = 28.0;
        style.spacing.window_margin = Margin::same(14);
        style.interaction.selectable_labels = false;
    });
}

/// The same as docs/logo-simple.svg, as high as it is told to be.
pub fn logo(ui: &mut Ui, height: f32) {
    const COLOR: Color32 = Color32::from_rgb(0xe2, 0x56, 0x2c);

    // The drawing goes from 8 to 248, and from 20 to 198.
    let scale = height / 178.0;
    let (place, _) = ui.allocate_exact_size(vec2(240.0, 178.0) * scale, Sense::hover());
    let at = |x: f32, y: f32| place.min + vec2(x - 8.0, y - 20.0) * scale;
    let painter = ui.painter();

    for side in [-1.0, 1.0] {
        let mirrored = |x: f32, y: f32| at(128.0 + side * x, y);

        // A claw is a disc with a slice taken out. egui fills it from its first point, so that is the middle.
        let edge = (0..=40).map(|step| {
            let angle = (-29.0 + 290.0 * step as f32 / 40.0).to_radians();

            mirrored(82.0 - 38.0 * angle.cos(), 58.0 + 38.0 * angle.sin())
        });

        let mut claw: Vec<_> = std::iter::once(mirrored(82.0, 58.0)).chain(edge).collect();

        // egui wants the points clockwise.
        if side > 0.0 {
            claw[1..].reverse();
        }

        painter.add(Shape::convex_polygon(claw, COLOR, Stroke::NONE));
        painter.circle_filled(mirrored(20.0, 82.0), 10.0 * scale, COLOR);

        let arm = [(86.0, 90.0), (86.0, 116.0), (78.0, 134.0), (66.0, 148.0)].map(|(x, y)| mirrored(x, y));
        let stroke = Stroke::new(14.0 * scale, COLOR);
        painter.add(CubicBezierShape::from_points_stroke(arm, false, Color32::TRANSPARENT, stroke));
        painter.circle_filled(arm[0], 7.0 * scale, COLOR);
    }

    // The shell, layer by layer.
    for (left, top) in [(70.0, 104.0), (44.0, 138.0), (70.0, 172.0)] {
        painter.rect_filled(Rect::from_min_max(at(left, top), at(256.0 - left, top + 26.0)), 13.0 * scale, COLOR);
    }
}

/// A box that floats over the 3D view and keeps the pointer from it.
pub fn panel<R>(ui: &mut Ui, look: &Look, name: &str, rect: Rect, margin: Vec2, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.interact(rect, ui.scope_id().with(name), Sense::click_and_drag());
    ui.painter().rect(rect, 9.0, look.panel, Stroke::new(1.0, look.rule), StrokeKind::Inside);

    // An id of its own. Otherwise it changes with how much is drawn before, and a button in it loses a click when that
    // happens between the press and the release.
    let id = ui.scope_id().with((name, "inside"));

    ui.scope_builder(UiBuilder::new().scope_id(id).max_rect(rect.shrink2(margin)), |ui| {
        ui.set_clip_rect(rect.shrink(1.0));

        add(ui)
    })
    .inner
}

/// The one button that matters most.
pub fn main_button(ui: &mut Ui, look: &Look, text: &str) -> Response {
    let font = FontId::proportional(15.0);
    let width = ui.painter().layout_no_wrap(text.into(), font.clone(), look.on_accent).size().x + 44.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 42.0), Sense::click());
    let fill = if response.hovered() { look.accent.gamma_multiply(0.88) } else { look.accent };

    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, text));
    ui.painter().rect_filled(rect, 7.0, fill);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, font, look.on_accent);
    focus_ring(ui, look, &response);

    response
}

/// Lines from point to point, in a square of 24 by 24.
pub type Icon = &'static [&'static [[f32; 2]]];

/// The colors of low to high values, from left to right.
pub fn color_scale(ui: &Ui, rect: Rect) {
    let mut mesh = Mesh::default();

    for (index, color) in SCALE.into_iter().enumerate() {
        let x = rect.left() + rect.width() * index as f32 / 2.0;
        mesh.colored_vertex(pos2(x, rect.top()), color);
        mesh.colored_vertex(pos2(x, rect.bottom()), color);
    }

    mesh.indices = vec![0, 1, 2, 2, 1, 3, 2, 3, 4, 4, 3, 5];
    ui.painter().add(mesh);
}

/// With less than this around the names of buttons, in points, tools are as narrow as they can be.
pub const NARROW: f32 = 2.0;

/// A button with an icon above its name. One that is not enabled says why when pointed at.
pub fn tool(ui: &mut Ui, look: &Look, icon: Icon, name: &str, is_chosen: bool, is_enabled: bool) -> Response {
    let font = TextStyle::Button.resolve(ui.style());
    // Closer together in a small window, where there is less between the groups too.
    let (around, least) = if ui.spacing().button_padding.x < NARROW { (6.0, 46.0) } else { (18.0, 56.0) };
    let width = ui.painter().layout_no_wrap(name.into(), font.clone(), look.ink).size().x + around;
    let sense = if is_enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(width.max(least), 54.0), sense);
    let ink = if is_enabled { look.ink } else { look.dim.gamma_multiply(0.7) };

    response.widget_info(|| WidgetInfo::selected(Role::Button, is_enabled, is_chosen, name));

    if is_chosen {
        ui.painter().rect_filled(rect, 6.0, look.chosen);
    } else if is_enabled && response.hovered() {
        ui.painter().rect_filled(rect, 6.0, look.hover);
    }

    draw_icon(ui, icon, rect.center_top() + vec2(0.0, 18.0), 21.0, ink);
    ui.painter().text(rect.center_bottom() - vec2(0.0, 7.0), Align2::CENTER_BOTTOM, name, font, ink);
    focus_ring(ui, look, &response);

    response
}

pub fn draw_icon(ui: &Ui, icon: Icon, center: eframe::egui::Pos2, size: f32, color: Color32) {
    for line in icon {
        let points = line.iter().map(|&[x, y]| center + vec2(x - 12.0, y - 12.0) * size / 24.0).collect();
        ui.painter().add(Shape::line(points, Stroke::new(1.5, color)));
    }
}

/// Filled shapes without dents, in a square of 24 by 24.
pub type Solid = &'static [&'static [[f32; 2]]];

pub fn draw_solid(ui: &Ui, shape: Solid, center: eframe::egui::Pos2, size: f32, color: Color32) {
    for part in shape {
        let points = part.iter().map(|&[x, y]| center + vec2(x - 12.0, y - 12.0) * size / 24.0).collect();
        ui.painter().add(Shape::convex_polygon(points, color, Stroke::NONE));
    }
}

/// So that it can be seen where the keyboard is.
pub fn focus_ring(ui: &Ui, look: &Look, response: &Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(response.rect, 7.0, Stroke::new(2.0, look.accent), StrokeKind::Outside);
    }
}

/// A line below the tab that is chosen.
pub fn tab(ui: &mut Ui, look: &Look, name: &str, is_chosen: bool) -> Response {
    let font = TextStyle::Button.resolve(ui.style());
    let color = if is_chosen { look.ink } else { look.dim };
    let width = ui.painter().layout_no_wrap(name.into(), font.clone(), color).size().x;
    let (rect, response) = ui.allocate_exact_size(vec2(width + 12.0, 30.0), Sense::click());

    response.widget_info(|| WidgetInfo::selected(Role::Tab, true, is_chosen, name));

    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        name,
        font,
        if response.hovered() { look.ink } else { color },
    );

    if is_chosen {
        let line = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 2.0), rect.right_bottom());
        ui.painter().rect_filled(line, 1.0, look.accent);
    }

    focus_ring(ui, look, &response);

    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_dark_until_light_is_chosen() {
        let context = Context::default();
        install(&context);

        assert_eq!(context.options(|options| options.theme_preference), ThemePreference::Dark);

        // The choice is there again the next time.
        context.set_theme(Theme::Light);
        install(&context);

        assert_eq!(context.options(|options| options.theme_preference), ThemePreference::Light);
    }
}
