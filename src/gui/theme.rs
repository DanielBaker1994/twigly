//! Visual language: palette, typography, and small custom-painted widgets
//! (icon buttons, pills, status dots) so the UI doesn't depend on glyph coverage.

use eframe::egui::{
    self, pos2, vec2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Painter, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, Ui, Vec2, Widget,
};
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Liquid Glass tokens (same look as Lens: ~/glass-lens LensTheme.swift / LensSurface.swift).
// Every colour in the GUI comes from here. Translucent whites are built premultiplied by hand:
// `Color32::from_white_alpha` goes through linear space and comes out ~3x stronger.
// ---------------------------------------------------------------------------

/// `a` (0..1) as an alpha byte.
const fn a8(a: f32) -> u8 {
    (a * 255.0 + 0.5) as u8
}
/// White at opacity `a`, premultiplied.
pub const fn white(a: f32) -> Color32 {
    let v = a8(a);
    Color32::from_rgba_premultiplied(v, v, v, v)
}
/// Black at opacity `a`.
pub const fn black(a: f32) -> Color32 {
    Color32::from_rgba_premultiplied(0, 0, 0, a8(a))
}
/// An opaque colour `(r, g, b)` at opacity `a`, premultiplied.
const fn tint(r: u8, g: u8, b: u8, a: f32) -> Color32 {
    let al = a8(a);
    Color32::from_rgba_premultiplied(
        ((r as u16 * al as u16 + 127) / 255) as u8,
        ((g as u16 * al as u16 + 127) / 255) as u8,
        ((b as u16 * al as u16 + 127) / 255) as u8,
        al,
    )
}

/// The panel's violet-navy `#12102A`, and its opacity over the blur (0.5 gives white text only 3.5:1 over a white page).
pub const PANEL_RGB: [u8; 3] = [0x12, 0x10, 0x2A];
pub const PANEL_TINT_ALPHA: f32 = 0.90;
/// Panel surface (replaces the old opaque fill).
pub const BG: Color32 = tint(PANEL_RGB[0], PANEL_RGB[1], PANEL_RGB[2], PANEL_TINT_ALPHA);
/// Dialogs and menus sit on top of the panel: the same violet, lifted a little and nearly opaque.
pub const POPUP_FILL: Color32 = tint(0x24, 0x21, 0x48, 0.97);

/// Cards: white-alpha glass. Rows / hover plates / badges / key caps: white 12 %. Inputs and the log well: black 20 %.
pub const SURFACE: Color32 = white(0.07);
pub const SURFACE_HI: Color32 = white(0.12);
pub const SURFACE_LO: Color32 = black(0.20);
pub const BORDER: Color32 = white(0.12);
pub const BORDER_HI: Color32 = white(0.20);
/// Behind modal dialogs.
pub const SCRIM: Color32 = black(0.45);
/// Hover plate on rows and icon buttons.
pub const HOVER: Color32 = white(0.10);
/// Selected row fill (white 16 %), its inner ring (14 %) and top highlight (30 % to 0 over 35 %).
pub const SELECTED: Color32 = white(0.16);
pub const SELECTED_RING: Color32 = white(0.14);
pub const SELECTED_TOP: f32 = 0.30;
/// Pill strip: track white 8 %, border white 14 %. Active pill: white gradient, 42 % to 20 % in Lens; here 30 % to 14 %,
/// the most that keeps white text >= 4.5:1 over a white page (see the contrast test).
pub const PILL_TRACK: Color32 = white(0.08);
pub const PILL_BORDER: Color32 = white(0.14);
pub const PILL_ON_TOP: f32 = 0.30;
pub const PILL_ON_BOTTOM: f32 = 0.14;
/// Panel specular top edge: white 45 % fading to 0 over the top 22 %.
/// Outline of unticked checkboxes.
pub const CONTROL_EDGE: Color32 = white(0.40);
pub const SPECULAR_TOP: f32 = 0.45;
pub const SPECULAR_SPAN: f32 = 0.22;

pub const TEXT: Color32 = Color32::WHITE;
/// Dim text: white 74 %.
pub const TEXT_DIM: Color32 = white(0.74);
/// Section headers, hints, disabled: white 62 %.
pub const TEXT_FAINT: Color32 = white(0.62);

/// Cyan accent (replaces mint), violet accent2, gold warning.
pub const ACCENT: Color32 = Color32::from_rgb(0x7F, 0xE0, 0xFF);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0xA6, 0xEA, 0xFF);
pub const ACCENT_PRESSED: Color32 = Color32::from_rgb(0x5E, 0xC4, 0xE6);
/// Text on a solid accent: the panel navy.
pub const ACCENT_INK: Color32 = Color32::from_rgb(PANEL_RGB[0], PANEL_RGB[1], PANEL_RGB[2]);
pub const ACCENT2: Color32 = Color32::from_rgb(0xB1, 0x8C, 0xFF);
pub const WARN: Color32 = Color32::from_rgb(0xFF, 0xC4, 0x6B);
/// Danger as text / icon / border: Lens's "removed" red (255,168,163). The solid fill behind white text is DANGER_FILL.
pub const DANGER: Color32 = Color32::from_rgb(255, 168, 163);
pub const DANGER_FILL: Color32 = Color32::from_rgb(178, 50, 58);
pub const DANGER_FILL_HOVER: Color32 = Color32::from_rgb(200, 60, 68);
/// Violet ink for text (branch pills, `$` commands in the log): accent2 lightened until it reads on cards (4.5:1).
pub const INFO: Color32 = Color32::from_rgb(0xCB, 0xB4, 0xFF);

/// Coloured pills ("locked", "branch x"): black 40 % backing + the ink at `PILL_WASH` / 255.
pub const PILL_BACKING: Color32 = black(0.40);
pub const PILL_WASH: u8 = 40;

/// Translucent fill of a coloured pill / banner / chip: `color` at `alpha` (0..255).
/// Premultiplied by hand (`from_rgba_unmultiplied` goes through linear space and comes out much stronger).
pub const fn wash(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_premultiplied(
        ((color.r() as u16 * alpha as u16 + 127) / 255) as u8,
        ((color.g() as u16 * alpha as u16 + 127) / 255) as u8,
        ((color.b() as u16 * alpha as u16 + 127) / 255) as u8,
        alpha,
    )
}

/// Window and panel radii.
pub const RADIUS_PANEL: u8 = 26;
pub const RADIUS_CARD: u8 = 20;
pub const RADIUS_ROW: u8 = 16;
pub const RADIUS_BADGE: u8 = 8;
pub const RADIUS: u8 = 14;

pub const SIZE_TITLE: f32 = 15.0;
pub const SIZE_TASK: f32 = 15.0;
pub const SIZE_BODY: f32 = 13.0;
pub const SIZE_SMALL: f32 = 11.5;
pub const SIZE_MONO: f32 = 11.5;

pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);

    // Pin the theme: egui otherwise follows the OS appearance, and on a Mac in light
    // mode it would apply its own light style (white popups, dark-grey text) to
    // anything not explicitly themed here, such as the "..." menu.
    ctx.set_theme(egui::ThemePreference::Dark);

    let mut style = (*ctx.style()).clone();
    let mut v = egui::Visuals::dark();
    v.panel_fill = Color32::TRANSPARENT;
    v.window_fill = POPUP_FILL;
    v.window_stroke = Stroke::new(1.0, BORDER_HI);
    v.window_corner_radius = CornerRadius::same(RADIUS_CARD);
    v.window_shadow = egui::epaint::Shadow {
        offset: [0, 12],
        blur: 32,
        spread: 0,
        color: Color32::from_black_alpha(140),
    };
    v.popup_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };
    v.menu_corner_radius = CornerRadius::same(RADIUS);
    v.extreme_bg_color = SURFACE_LO;
    v.faint_bg_color = SURFACE;
    v.hyperlink_color = ACCENT;
    v.override_text_color = None;

    let cr = CornerRadius::same(RADIUS_ROW);
    v.widgets.noninteractive.bg_fill = SURFACE;
    v.widgets.noninteractive.weak_bg_fill = SURFACE;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_DIM);
    v.widgets.noninteractive.corner_radius = cr;

    v.widgets.inactive.bg_fill = SURFACE_HI;
    v.widgets.inactive.weak_bg_fill = SURFACE_HI;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.inactive.corner_radius = cr;

    v.widgets.hovered.bg_fill = white(0.18);
    v.widgets.hovered.weak_bg_fill = white(0.18);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, BORDER_HI);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.hovered.corner_radius = cr;
    v.widgets.hovered.expansion = 0.0;

    v.widgets.active.bg_fill = white(0.24);
    v.widgets.active.weak_bg_fill = white(0.24);
    v.widgets.active.bg_stroke = Stroke::new(1.0, BORDER_HI);
    v.widgets.active.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.active.corner_radius = cr;
    v.widgets.active.expansion = 0.0;

    v.widgets.open = v.widgets.active;

    v.selection.bg_fill = wash(ACCENT, 60);
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.text_cursor.stroke = Stroke::new(2.0, ACCENT);
    style.visuals = v;

    style.spacing.item_spacing = vec2(8.0, 6.0);
    style.spacing.button_padding = vec2(10.0, 5.0);
    style.spacing.interact_size = vec2(24.0, 26.0);
    style.spacing.menu_margin = egui::Margin::same(8);
    style.spacing.window_margin = egui::Margin::same(20);
    style.spacing.scroll = egui::style::ScrollStyle::floating();

    use egui::TextStyle as T;
    style.text_styles = [
        (T::Heading, FontId::proportional(SIZE_TITLE)),
        (T::Body, FontId::proportional(SIZE_BODY)),
        (T::Button, FontId::proportional(SIZE_BODY)),
        (T::Small, FontId::proportional(SIZE_SMALL)),
        (T::Monospace, FontId::monospace(SIZE_MONO)),
    ]
    .into();
    ctx.set_style(style);
}

/// Prefers the macOS system fonts (SF Pro / SF Mono) and keeps egui's bundled
/// fonts as fallbacks for any glyphs they lack.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates: [(&str, &str, FontFamily); 3] = [
        ("sf-pro", "/System/Library/Fonts/SFNS.ttf", FontFamily::Proportional),
        ("sf-mono", "/System/Library/Fonts/SFNSMono.ttf", FontFamily::Monospace),
        ("apple-symbols", "/System/Library/Fonts/Apple Symbols.ttf", FontFamily::Proportional),
    ];
    for (name, path, family) in candidates {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        fonts
            .font_data
            .insert(name.to_string(), Arc::new(FontData::from_owned(bytes)));
        let list = fonts.families.entry(family).or_default();
        if name == "apple-symbols" {
            list.push(name.to_string());
        } else {
            list.insert(0, name.to_string());
        }
    }
    ctx.set_fonts(fonts);
}

// ---------------------------------------------------------------------------
// Icons
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Plus,
    Refresh,
    More,
    Close,
    ChevronRight,
    ChevronDown,
    Check,
    Cross,
    Warn,
    Search,
    Folder,
}

pub fn paint_icon(p: &Painter, icon: Icon, center: Pos2, size: f32, color: Color32) {
    let s = size / 2.0;
    let stroke = Stroke::new((size / 9.0).clamp(1.3, 2.0), color);
    match icon {
        Icon::Plus => {
            p.line_segment([center - vec2(s * 0.7, 0.0), center + vec2(s * 0.7, 0.0)], stroke);
            p.line_segment([center - vec2(0.0, s * 0.7), center + vec2(0.0, s * 0.7)], stroke);
        }
        Icon::Close | Icon::Cross => {
            let k = if icon == Icon::Close { 0.55 } else { 0.5 };
            p.line_segment([center + vec2(-s * k, -s * k), center + vec2(s * k, s * k)], stroke);
            p.line_segment([center + vec2(s * k, -s * k), center + vec2(-s * k, s * k)], stroke);
        }
        Icon::More => {
            for dx in [-0.6, 0.0, 0.6] {
                p.circle_filled(center + vec2(s * dx, 0.0), size / 11.0 + 0.4, color);
            }
        }
        Icon::ChevronRight => {
            let pts = vec![
                center + vec2(-s * 0.2, -s * 0.45),
                center + vec2(s * 0.25, 0.0),
                center + vec2(-s * 0.2, s * 0.45),
            ];
            p.add(Shape::line(pts, stroke));
        }
        Icon::ChevronDown => {
            let pts = vec![
                center + vec2(-s * 0.45, -s * 0.2),
                center + vec2(0.0, s * 0.25),
                center + vec2(s * 0.45, -s * 0.2),
            ];
            p.add(Shape::line(pts, stroke));
        }
        Icon::Check => {
            let pts = vec![
                center + vec2(-s * 0.55, 0.0),
                center + vec2(-s * 0.15, s * 0.42),
                center + vec2(s * 0.6, -s * 0.45),
            ];
            p.add(Shape::line(pts, stroke));
        }
        Icon::Warn => {
            let pts = vec![
                center + vec2(0.0, -s * 0.7),
                center + vec2(s * 0.75, s * 0.6),
                center + vec2(-s * 0.75, s * 0.6),
            ];
            p.add(Shape::closed_line(pts, stroke));
            p.line_segment([center + vec2(0.0, -s * 0.2), center + vec2(0.0, s * 0.18)], stroke);
            p.circle_filled(center + vec2(0.0, s * 0.38), stroke.width * 0.6, color);
        }
        Icon::Refresh => {
            let r = s * 0.62;
            let start = -0.4_f32;
            let end = start + std::f32::consts::TAU * 0.8;
            let n = 20;
            let pts: Vec<Pos2> = (0..=n)
                .map(|i| {
                    let a = start + (end - start) * i as f32 / n as f32;
                    center + vec2(a.cos() * r, a.sin() * r)
                })
                .collect();
            let tip = *pts.last().unwrap();
            p.add(Shape::line(pts, stroke));
            // Arrow head at the end of the arc, pointing along the tangent.
            let a = end;
            let tangent = vec2(-a.sin(), a.cos());
            let normal = vec2(a.cos(), a.sin());
            let h = s * 0.42;
            p.add(Shape::line(
                vec![
                    tip - tangent * h * 0.2 + normal * h * 0.55,
                    tip + tangent * h * 0.45,
                    tip - tangent * h * 0.2 - normal * h * 0.55,
                ],
                stroke,
            ));
        }
        Icon::Search => {
            let r = s * 0.45;
            let c = center - vec2(s * 0.12, s * 0.12);
            p.circle_stroke(c, r, stroke);
            let d = vec2(1.0, 1.0).normalized();
            p.line_segment([c + d * r, c + d * (r + s * 0.45)], stroke);
        }
        Icon::Folder => {
            let w = s * 0.8;
            let h = s * 0.58;
            let body = Rect::from_center_size(center + vec2(0.0, s * 0.08), vec2(w * 2.0, h * 2.0));
            p.rect_stroke(body, CornerRadius::same(2), stroke, egui::StrokeKind::Middle);
            p.line_segment(
                [
                    body.left_top() + vec2(0.0, -s * 0.18),
                    body.left_top() + vec2(w * 0.8, -s * 0.18),
                ],
                stroke,
            );
        }
    }
}

/// A square, borderless icon button with a hover plate.
pub fn icon_button(ui: &mut Ui, icon: Icon, tooltip: &str) -> Response {
    icon_button_sized(ui, icon, tooltip, 26.0, true)
}

pub fn icon_button_sized(ui: &mut Ui, icon: Icon, tooltip: &str, side: f32, enabled: bool) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), sense);
    if ui.is_rect_visible(rect) {
        let hovered = enabled && resp.hovered();
        if hovered || resp.is_pointer_button_down_on() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(RADIUS_BADGE), if resp.is_pointer_button_down_on() { SURFACE_HI } else { HOVER });
        }
        let color = if !enabled {
            TEXT_FAINT
        } else if hovered {
            TEXT
        } else {
            TEXT_DIM
        };
        paint_icon(ui.painter(), icon, rect.center(), side * 0.55, color);
    }
    if tooltip.is_empty() {
        resp
    } else {
        resp.on_hover_text(tooltip)
    }
}

// ---------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Primary,
    Danger,
    Secondary,
    Ghost,
}

/// A button with consistent height and tone. `leading` draws an icon before the text.
pub struct Btn {
    text: String,
    tone: Tone,
    leading: Option<Icon>,
    enabled: bool,
    min_width: f32,
}

impl Btn {
    pub fn new(text: impl Into<String>, tone: Tone) -> Self {
        Self {
            text: text.into(),
            tone,
            leading: None,
            enabled: true,
            min_width: 0.0,
        }
    }
    pub fn icon(mut self, icon: Icon) -> Self {
        self.leading = Some(icon);
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    pub fn min_width(mut self, w: f32) -> Self {
        self.min_width = w;
        self
    }
}

impl Widget for Btn {
    fn ui(self, ui: &mut Ui) -> Response {
        let font = FontId::proportional(SIZE_BODY);
        let galley = ui
            .painter()
            .layout_no_wrap(self.text.clone(), font, Color32::PLACEHOLDER);
        let icon_w = if self.leading.is_some() { 18.0 } else { 0.0 };
        let pad = 12.0;
        let width = (galley.size().x + icon_w + pad * 2.0).max(self.min_width);
        let height = 28.0;
        let sense = if self.enabled { Sense::click() } else { Sense::hover() };
        let (rect, resp) = ui.allocate_exact_size(vec2(width, height), sense);

        if ui.is_rect_visible(rect) {
            let hovered = self.enabled && resp.hovered();
            let pressed = self.enabled && resp.is_pointer_button_down_on();
            let (fill, stroke, text) = match (self.tone, self.enabled) {
                (_, false) => (white(0.06), Stroke::new(1.0, BORDER), TEXT_FAINT),
                (Tone::Primary, _) => (
                    if pressed {
                        ACCENT_PRESSED
                    } else if hovered {
                        ACCENT_HOVER
                    } else {
                        ACCENT
                    },
                    Stroke::NONE,
                    ACCENT_INK,
                ),
                (Tone::Danger, _) => (
                    if hovered { DANGER_FILL_HOVER } else { DANGER_FILL },
                    Stroke::NONE,
                    TEXT,
                ),
                (Tone::Secondary, _) => (
                    if pressed { white(0.24) } else if hovered { white(0.18) } else { SURFACE_HI },
                    Stroke::new(1.0, if hovered { BORDER_HI } else { PILL_BORDER }),
                    TEXT,
                ),
                (Tone::Ghost, _) => (
                    if hovered { HOVER } else { Color32::TRANSPARENT },
                    Stroke::NONE,
                    if hovered { TEXT } else { TEXT_DIM },
                ),
            };
            let p = ui.painter();
            p.rect(rect, CornerRadius::same(255), fill, stroke, egui::StrokeKind::Inside);
            let content_w = galley.size().x + icon_w;
            let mut x = rect.center().x - content_w / 2.0;
            if let Some(icon) = self.leading {
                paint_icon(p, icon, pos2(x + 7.0, rect.center().y), 13.0, text);
                x += icon_w;
            }
            p.galley(
                pos2(x, rect.center().y - galley.size().y / 2.0),
                galley,
                text,
            );
        }
        resp
    }
}

// ---------------------------------------------------------------------------
// Small text helpers
// ---------------------------------------------------------------------------

pub fn dim(text: impl Into<String>) -> RichText {
    RichText::new(text).color(TEXT_DIM).size(SIZE_SMALL)
}

pub fn faint(text: impl Into<String>) -> RichText {
    RichText::new(text).color(TEXT_FAINT).size(SIZE_SMALL)
}

/// A filled circle used as a per-row state indicator.
pub fn status_dot(ui: &mut Ui, color: Color32, hollow: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(10.0, 16.0), Sense::hover());
    let c = rect.center();
    if hollow {
        ui.painter().circle_stroke(c, 3.5, Stroke::new(1.2, color));
    } else {
        ui.painter().circle_filled(c, 4.0, color);
    }
    resp
}

/// Small rounded label, e.g. "LOCKED".
pub fn pill(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        FontId::proportional(10.5),
        color,
    );
    let size = galley.size() + vec2(12.0, 4.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    // A dark backing under the coloured wash keeps the ink readable on any surface (cards, selected rows).
    ui.painter().rect_filled(rect, CornerRadius::same(255), PILL_BACKING);
    ui.painter().rect_filled(rect, CornerRadius::same(255), wash(color, PILL_WASH));
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
    resp
}

/// Thin horizontal rule spanning the available width.
pub fn hairline(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        Stroke::new(1.0, BORDER),
    );
}

// ---------------------------------------------------------------------------
// Glass surfaces (gradients are vertex-coloured meshes: egui has no gradient fill)
// ---------------------------------------------------------------------------

/// Outline of a rounded rectangle, clockwise from the top-left arc. The point count depends only on `steps`,
/// so two outlines with different radii pair up vertex by vertex (see `ring`).
fn round_pts(rect: Rect, radius: f32, steps: usize) -> Vec<Pos2> {
    let r = radius.clamp(0.0, rect.width().min(rect.height()) / 2.0);
    let corners = [
        (pos2(rect.left() + r, rect.top() + r), std::f32::consts::PI),
        (pos2(rect.right() - r, rect.top() + r), std::f32::consts::PI * 1.5),
        (pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (pos2(rect.left() + r, rect.bottom() - r), std::f32::consts::PI * 0.5),
    ];
    let mut pts = Vec::with_capacity(4 * (steps + 1));
    for (c, start) in corners {
        for i in 0..=steps {
            let a = start + std::f32::consts::FRAC_PI_2 * i as f32 / steps as f32;
            pts.push(c + vec2(a.cos(), a.sin()) * r);
        }
    }
    pts
}

/// Fills a rounded rectangle with a vertical gradient: `f(t)` is the colour at `t` = 0 (top) .. 1 (bottom).
/// `f` must be linear in `t` for the fan triangulation to be exact (two-stop gradients are).
fn vgradient(rect: Rect, radius: f32, f: impl Fn(f32) -> Color32) -> Shape {
    let pts = round_pts(rect, radius, 8);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.center(), f(0.5));
    for pt in &pts {
        mesh.colored_vertex(*pt, f(((pt.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0)));
    }
    let n = pts.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    Shape::mesh(mesh)
}

/// A `width`-thick ring just inside `rect`, coloured by `f(t)` down the height (any `f`: it has no centre vertex).
fn ring(rect: Rect, radius: f32, width: f32, f: impl Fn(f32) -> Color32) -> Shape {
    let outer = round_pts(rect, radius, 8);
    let inner = round_pts(rect.shrink(width), (radius - width).max(0.0), 8);
    let mut mesh = egui::Mesh::default();
    let t = |y: f32| ((y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
    for (o, i) in outer.iter().zip(&inner) {
        mesh.colored_vertex(*o, f(t(o.y)));
        mesh.colored_vertex(*i, f(t(i.y)));
    }
    let n = outer.len() as u32;
    for k in 0..n {
        let (a, b, c, d) = (2 * k, 2 * k + 1, 2 * ((k + 1) % n), 2 * ((k + 1) % n) + 1);
        mesh.add_triangle(a, b, c);
        mesh.add_triangle(b, d, c);
    }
    Shape::mesh(mesh)
}

/// White that fades from `top` (opacity) at t = 0 to nothing at t = `span`.
fn fade_white(top: f32, span: f32) -> impl Fn(f32) -> Color32 {
    move |t| white(top * (1.0 - t / span).max(0.0))
}

/// The panel's tint, to be drawn first (the photo goes on top of it, then `panel_edges`).
pub fn panel_fill(p: &Painter, rect: Rect) {
    p.rect_filled(rect, CornerRadius::same(RADIUS_PANEL), BG);
}

/// 1 px border (white 20 %) and the specular top edge (inner 1 px, white 45 % fading to 0 over the top 22 %).
pub fn panel_edges(p: &Painter, rect: Rect) {
    p.rect_stroke(rect.shrink(0.5), CornerRadius::same(RADIUS_PANEL), Stroke::new(1.0, BORDER_HI), egui::StrokeKind::Inside);
    p.add(ring(rect.shrink(1.0), RADIUS_PANEL as f32 - 1.0, 1.0, fade_white(SPECULAR_TOP, SPECULAR_SPAN)));
}

/// The same border + specular edge for a dialog (`radius` = its corner radius).
pub fn popup_edges(p: &Painter, rect: Rect, radius: u8) {
    p.add(ring(rect.shrink(1.0), radius as f32 - 1.0, 1.0, fade_white(SPECULAR_TOP, SPECULAR_SPAN)));
}

/// A card's faint top catch-light (the fill and border come from its `Frame`).
pub fn card_catchlight(p: &Painter, rect: Rect) {
    p.add(ring(rect.shrink(1.0), RADIUS_CARD as f32 - 1.0, 1.0, fade_white(0.14, 0.30)));
}

/// A selected row: white 16 % fill, inner ring white 14 %, top highlight white 30 % to 0 over 35 %.
pub fn selected_row_shapes(rect: Rect) -> Vec<Shape> {
    let cr = CornerRadius::same(RADIUS_ROW);
    vec![
        Shape::rect_filled(rect, cr, SELECTED),
        Shape::rect_stroke(rect.shrink(0.5), cr, Stroke::new(1.0, SELECTED_RING), egui::StrokeKind::Inside),
        ring(rect.shrink(1.0), RADIUS_ROW as f32 - 1.0, 1.0, fade_white(SELECTED_TOP, 0.35)),
    ]
}

/// The active pill: white vertical gradient (`PILL_ON_TOP` to `PILL_ON_BOTTOM`), inner top highlight, small shadow.
pub fn pill_on_shapes(rect: Rect) -> Vec<Shape> {
    let r = rect.height() / 2.0;
    vec![
        egui::epaint::Shadow { offset: [0, 2], blur: 4, spread: 0, color: black(0.25) }
            .as_shape(rect, CornerRadius::same(255))
            .into(),
        vgradient(rect, r, |t| white(PILL_ON_TOP + (PILL_ON_BOTTOM - PILL_ON_TOP) * t)),
        ring(rect.shrink(0.5), r - 0.5, 1.0, |t| white(0.55 + (0.06 - 0.55) * t)),
    ]
}

#[cfg(test)]
mod tests {
    //! Every text / background pair the UI draws must reach 4.5:1 composited over a pure white and a pure black
    //! window backdrop (like `LensTheme.pairs` in Lens). Colours come straight from the tokens above.
    use super::*;

    type Rgb = [f32; 3];

    /// `top` (premultiplied) over an opaque `base`.
    fn over(top: Color32, base: Rgb) -> Rgb {
        let k = 1.0 - top.a() as f32 / 255.0;
        [top.r() as f32 + base[0] * k, top.g() as f32 + base[1] * k, top.b() as f32 + base[2] * k]
    }

    fn luminance(c: Rgb) -> f32 {
        let lin = |v: f32| {
            let v = v / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
    }

    fn contrast(a: Rgb, b: Rgb) -> f32 {
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    fn solid(c: Color32) -> Rgb {
        over(c, [0.0; 3])
    }

    /// (name, foreground, background) for one backdrop.
    fn pairs(backdrop: Rgb) -> Vec<(String, Rgb, Rgb)> {
        let panel = over(BG, backdrop);
        let card = over(SURFACE, panel);
        let selected = over(SELECTED, card);
        let input = over(SURFACE_LO, card);
        let badge = over(SURFACE_HI, card);
        let hover = over(HOVER, card);
        let popup = over(POPUP_FILL, panel);
        let track = over(PILL_TRACK, panel);
        let pill_top = over(white(PILL_ON_TOP), track);
        let pill_bottom = over(white(PILL_ON_BOTTOM), track);
        // Text sits on the middle of the pill, but check both ends: the worst case is the lighter top edge.
        let surfaces: [(&str, Rgb); 11] = [
            ("panel", panel),
            ("card", card),
            ("selected row", selected),
            ("input", input),
            ("badge", badge),
            ("hover", hover),
            ("popup", popup),
            ("popup card", over(SURFACE, popup)),
            ("track", track),
            ("active pill top", pill_top),
            ("active pill bottom", pill_bottom),
        ];
        let mut out = Vec::new();
        for (sn, s) in surfaces {
            let is_pill = sn.starts_with("active pill");
            // Rows (selected / hover / badge) and the active pill are brighter: text there is text or dim, never faint.
            let bright = is_pill || matches!(sn, "selected row" | "badge" | "hover");
            out.push((format!("text on {sn}"), over(TEXT, s), s));
            if !is_pill {
                out.push((format!("dim on {sn}"), over(TEXT_DIM, s), s));
            }
            if !bright {
                out.push((format!("faint on {sn}"), over(TEXT_FAINT, s), s));
            }
            // Coloured text: on the dark surfaces. On rows only the light inks (gold, cyan) appear as bare text;
            // red and violet go inside pills (below).
            if !bright || sn == "selected row" {
                for (tn, t) in [("accent", ACCENT), ("warning", WARN)] {
                    out.push((format!("{tn} on {sn}"), over(t, s), s));
                }
            }
            if !bright {
                for (tn, t) in [("danger", DANGER), ("info", INFO)] {
                    out.push((format!("{tn} on {sn}"), over(t, s), s));
                }
            }
            // Coloured pills: ink over its own wash over the dark backing, on a card and on a selected row.
            if matches!(sn, "card" | "selected row" | "popup") {
                for (n, c) in [("warning", WARN), ("danger", DANGER), ("info", INFO), ("accent", ACCENT)] {
                    let bg = over(wash(c, PILL_WASH), over(PILL_BACKING, s));
                    out.push((format!("{n} pill on {sn}"), over(c, bg), bg));
                }
            }
        }
        // The accent2 violet itself (icons, never text): only checked as a pill ink via INFO above.
        let _ = ACCENT2;
        // Buttons.
        for (n, fill) in [("accent", ACCENT), ("accent hover", ACCENT_HOVER), ("accent pressed", ACCENT_PRESSED)] {
            out.push((format!("ink on {n} button"), solid(ACCENT_INK), solid(fill)));
        }
        for (n, fill) in [("danger", DANGER_FILL), ("danger hover", DANGER_FILL_HOVER)] {
            out.push((format!("white on {n} button"), solid(TEXT), solid(fill)));
        }
        for (n, fill) in [("secondary", SURFACE_HI), ("secondary hover", white(0.18)), ("secondary pressed", white(0.24)), ("disabled", white(0.06))] {
            let bg = over(fill, popup);
            let fg = if n == "disabled" { TEXT_FAINT } else { TEXT };
            out.push((format!("{n} button on popup"), over(fg, bg), bg));
            let bg = over(fill, panel);
            out.push((format!("{n} button on panel"), over(fg, bg), bg));
        }
        out
    }

    #[test]
    fn all_text_pairs_pass_4_5_over_white_and_black() {
        let mut failures = Vec::new();
        for (bn, backdrop) in [("white", [255.0; 3]), ("black", [0.0; 3])] {
            for (name, fg, bg) in pairs(backdrop) {
                let c = contrast(fg, bg);
                if c < 4.5 {
                    failures.push(format!("{name} over {bn}: {c:.2}:1"));
                }
            }
        }
        assert!(failures.is_empty(), "contrast below 4.5:1:\n{}", failures.join("\n"));
    }

    #[test]
    fn white_tints_are_premultiplied_by_hand() {
        // from_white_alpha(0.12 * 255) would give ~3x the alpha-weighted value; ours is exactly a*alpha.
        let c = white(0.12);
        assert_eq!((c.r(), c.a()), (31, 31));
        assert_eq!(BG.a(), 230);
    }
}
