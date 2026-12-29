//! Colors, fonts and the app icon.

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, IconData, Stroke, TextStyle, vec2};
use std::sync::Arc;

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const BACKGROUND: Color32 = hex(0x13171C);
pub const PANEL: Color32 = hex(0x1C2229);
/// Behind graphs and meters
pub const WELL: Color32 = hex(0x14191F);
pub const LINE: Color32 = hex(0x2A323B);
pub const CONTROL: Color32 = hex(0x29313A);
pub const CONTROL_HOVER: Color32 = hex(0x343E49);
pub const TEXT: Color32 = hex(0xE1E7EF);
pub const DIM: Color32 = hex(0x93A0B0);
pub const ACCENT: Color32 = hex(0x5B78FF);
/// Signal that gets through
pub const SIGNAL: Color32 = hex(0x3DD6A3);
/// Signal that is held back, and warnings
pub const HELD: Color32 = hex(0xF2A93B);
pub const CLIP: Color32 = hex(0xF2526B);

pub const BAND_COLORS: [Color32; 10] = [
    hex(0x9B6BFF),
    hex(0x5B78FF),
    hex(0xF05CB4),
    hex(0xFF5D62),
    hex(0xFF8357),
    hex(0xFFAE3D),
    hex(0xB4E13A),
    hex(0x25D8A8),
    hex(0x33DDF5),
    hex(0x3FA9FF),
];

pub fn strong() -> FontFamily {
    FontFamily::Name("strong".into())
}

pub fn install(ctx: &egui::Context) {
    // The system's own font on Windows, egui's built-in one elsewhere.
    let mut fonts = FontDefinitions::default();
    let folder = std::env::var("WINDIR").unwrap_or_default() + "\\Fonts\\";
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    for (family, file) in [(FontFamily::Proportional, "segoeui.ttf"), (strong(), "seguisb.ttf")] {
        let mut names = fallback.clone();
        if let Ok(bytes) = std::fs::read(folder.clone() + file) {
            fonts.font_data.insert(file.to_owned(), Arc::new(FontData::from_owned(bytes)));
            names.insert(0, file.to_owned());
        }
        fonts.families.insert(family, names);
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);

    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::new(14.0, strong())),
            (TextStyle::Body, FontId::proportional(13.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Small, FontId::proportional(11.5)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
        style.interaction.selectable_labels = false;
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(10.0, 4.0);
        style.spacing.interact_size = vec2(66.0, 26.0);
        style.spacing.slider_rail_height = 4.0;
        style.spacing.icon_width = 18.0;
        style.spacing.icon_width_inner = 11.0;
        style.spacing.combo_height = 480.0;
        style.spacing.default_area_size.y = 500.0; // the most a dropdown gets

        let v = &mut style.visuals;
        v.panel_fill = BACKGROUND;
        v.window_fill = CONTROL;
        v.window_stroke = Stroke::new(1.0, CONTROL_HOVER);
        v.extreme_bg_color = WELL;
        v.selection.bg_fill = ACCENT.gamma_multiply(0.75);
        v.selection.stroke = Stroke::new(1.5, Color32::WHITE);
        v.hyperlink_color = hex(0x8FA3FF);
        v.weak_text_color = Some(DIM);
        v.slider_trailing_fill = true;
        v.handle_shape = egui::style::HandleShape::Rect { aspect_ratio: 0.55 };
        v.interact_cursor = Some(egui::CursorIcon::PointingHand);
        v.disabled_alpha = 0.4;
        let w = &mut v.widgets;
        for (state, fill, text) in [
            (&mut w.noninteractive, PANEL, TEXT),
            (&mut w.inactive, CONTROL, TEXT),
            (&mut w.hovered, CONTROL_HOVER, Color32::WHITE),
            (&mut w.active, CONTROL_HOVER, Color32::WHITE),
            (&mut w.open, CONTROL_HOVER, Color32::WHITE),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.0, text);
            state.corner_radius = CornerRadius::same(5);
            state.expansion = 0.0;
        }
        w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        // Shows where the keyboard is.
        w.hovered.bg_stroke = Stroke::new(1.0, hex(0x4A5766));
        w.active.bg_stroke = Stroke::new(1.0, ACCENT);
    });
}

/// A microphone on a rounded square, drawn from distances so it needs no image file.
pub fn icon() -> IconData {
    const SIZE: usize = 64;
    let capsule = |x: f32, y: f32, top: f32, bottom: f32, r: f32| (x * x + (y - y.clamp(top, bottom)).powi(2)).sqrt() - r;
    let cover = |distance: f32| (0.5 - distance).clamp(0.0, 1.0);
    let mut rgba = Vec::with_capacity(SIZE * SIZE * 4);
    for i in 0..SIZE * SIZE {
        let (x, y) = ((i % SIZE) as f32 - 31.5, (i / SIZE) as f32 - 31.5);
        let square = cover((x.abs() - 18.0).max(0.0).hypot((y.abs() - 18.0).max(0.0)) - 13.5);
        let head = cover(capsule(x, y, -12.0, 0.0, 7.0));
        let holder = if y > 0.0 { cover(capsule(x, y, -2.0, 0.0, 13.0).abs() - 1.8) } else { 0.0 };
        let stand = cover((x.abs() - 1.8).max((y - 17.5).abs() - 4.5)).max(cover((x.abs() - 8.0).max((y - 21.5).abs() - 1.8)));
        let white = head.max(holder).max(stand);
        for accent in [ACCENT.r(), ACCENT.g(), ACCENT.b()] {
            rgba.push((accent as f32 + (255.0 - accent as f32) * white) as u8);
        }
        rgba.push((square * 255.0) as u8);
    }
    IconData { rgba, width: SIZE as u32, height: SIZE as u32 }
}
