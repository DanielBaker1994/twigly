//! Visual language: palette, typography, and small custom-painted widgets
//! (icon buttons, pills, status dots) so the UI doesn't depend on glyph coverage.

use eframe::egui::{
    self, pos2, vec2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Painter, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, Ui, Vec2, Widget,
};
use std::sync::Arc;

// Neutral, low-contrast dark palette with a single mint accent.
pub const BG: Color32 = Color32::from_rgb(22, 23, 26);
pub const SURFACE: Color32 = Color32::from_rgb(30, 31, 35);
pub const SURFACE_HI: Color32 = Color32::from_rgb(38, 39, 44);
pub const SURFACE_LO: Color32 = Color32::from_rgb(17, 18, 20);
pub const BORDER: Color32 = Color32::from_rgb(46, 47, 53);
pub const BORDER_HI: Color32 = Color32::from_rgb(64, 66, 74);

pub const TEXT: Color32 = Color32::from_rgb(236, 237, 240);
pub const TEXT_DIM: Color32 = Color32::from_rgb(160, 163, 172);
pub const TEXT_FAINT: Color32 = Color32::from_rgb(104, 107, 116);

pub const ACCENT: Color32 = Color32::from_rgb(110, 231, 183);
pub const ACCENT_INK: Color32 = Color32::from_rgb(8, 34, 24);
pub const WARN: Color32 = Color32::from_rgb(242, 186, 84);
pub const DANGER: Color32 = Color32::from_rgb(244, 112, 112);
pub const DANGER_FILL: Color32 = Color32::from_rgb(178, 50, 58);
pub const INFO: Color32 = Color32::from_rgb(130, 170, 255);

pub const RADIUS: u8 = 8;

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
    v.window_fill = SURFACE;
    v.window_stroke = Stroke::new(1.0, BORDER_HI);
    v.window_corner_radius = CornerRadius::same(12);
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

    let cr = CornerRadius::same(4);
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

    v.widgets.hovered.bg_fill = Color32::from_rgb(48, 50, 56);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(48, 50, 56);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, BORDER_HI);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.hovered.corner_radius = cr;
    v.widgets.hovered.expansion = 0.0;

    v.widgets.active.bg_fill = Color32::from_rgb(58, 60, 68);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(58, 60, 68);
    v.widgets.active.bg_stroke = Stroke::new(1.0, BORDER_HI);
    v.widgets.active.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.active.corner_radius = cr;
    v.widgets.active.expansion = 0.0;

    v.widgets.open = v.widgets.active;

    v.selection.bg_fill = Color32::from_rgba_unmultiplied(110, 231, 183, 50);
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.text_cursor.stroke = Stroke::new(2.0, ACCENT);
    style.visuals = v;

    style.spacing.item_spacing = vec2(8.0, 6.0);
    style.spacing.button_padding = vec2(10.0, 5.0);
    style.spacing.interact_size = vec2(24.0, 26.0);
    style.spacing.menu_margin = egui::Margin::same(6);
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
                .rect_filled(rect, CornerRadius::same(6), if resp.is_pointer_button_down_on() { SURFACE_HI } else { Color32::from_rgb(44, 46, 52) });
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
                (_, false) => (SURFACE, Stroke::new(1.0, BORDER), TEXT_FAINT),
                (Tone::Primary, _) => (
                    if pressed {
                        Color32::from_rgb(86, 200, 155)
                    } else if hovered {
                        Color32::from_rgb(140, 240, 200)
                    } else {
                        ACCENT
                    },
                    Stroke::NONE,
                    ACCENT_INK,
                ),
                (Tone::Danger, _) => (
                    if hovered {
                        Color32::from_rgb(200, 60, 68)
                    } else {
                        DANGER_FILL
                    },
                    Stroke::NONE,
                    Color32::WHITE,
                ),
                (Tone::Secondary, _) => (
                    if hovered { Color32::from_rgb(48, 50, 56) } else { SURFACE_HI },
                    Stroke::new(1.0, if hovered { BORDER_HI } else { BORDER }),
                    TEXT,
                ),
                (Tone::Ghost, _) => (
                    if hovered { Color32::from_rgb(44, 46, 52) } else { Color32::TRANSPARENT },
                    Stroke::NONE,
                    if hovered { TEXT } else { TEXT_DIM },
                ),
            };
            let p = ui.painter();
            p.rect(rect, CornerRadius::same(7), fill, stroke, egui::StrokeKind::Inside);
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
    let fill = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 28);
    ui.painter().rect_filled(rect, CornerRadius::same(255), fill);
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
