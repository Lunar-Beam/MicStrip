//! The pieces that the cards are built from.

use super::theme::*;
use eframe::egui::{
    Align, Color32, ComboBox, FontId, Frame, Layout, Pos2, Rect, Response, RichText, Role, Sense, Shape, Slider, Stroke, StrokeKind, Ui,
    Vec2, WidgetInfo, epaint::Mesh, lerp, pos2, remap_clamp, style::StyleModifier, vec2,
};
use std::ops::RangeInclusive;

/// A panel that is `size` large, its margins included.
pub fn card<R>(ui: &mut Ui, size: Vec2, content: impl FnOnce(&mut Ui) -> R) -> R {
    const MARGIN: f32 = 16.0;
    let frame = Frame::new().fill(PANEL).stroke(Stroke::new(1.0, LINE)).corner_radius(8).inner_margin(MARGIN - 1.0);
    let inner = size - Vec2::splat(2.0 * MARGIN);
    let layout = Layout::top_down(Align::Min);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        frame
            .show(ui, |ui| {
                ui.set_width(inner.x);
                ui.set_min_height(inner.y);
                ui.spacing_mut().item_spacing = Vec2::splat(8.0);
                content(ui)
            })
            .inner
    })
    .inner
}

pub fn toggle(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(36.0, 20.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::Switch, ui.is_enabled(), *on, name));
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    let p = ui.painter();
    p.rect_filled(rect, 10.0, CONTROL_HOVER.lerp_to_gamma(ACCENT, t));
    let x = lerp(rect.left() + 10.0..=rect.right() - 10.0, t);
    p.circle_filled(pos2(x, rect.center().y), 7.0, DIM.lerp_to_gamma(Color32::WHITE, t));
    if response.has_focus() {
        p.rect_stroke(rect.expand(2.0), 12.0, Stroke::new(1.5, TEXT), StrokeKind::Outside);
    }
    response
}

/// The top line of a card: switch, name, help, and something on the right.
pub fn header(ui: &mut Ui, name: &str, help: &str, on: Option<&mut bool>, right: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        if let Some(on) = on {
            toggle(ui, on, name);
        }
        ui.heading(name);
        help_mark(ui, help);
        ui.with_layout(Layout::right_to_left(Align::Center), right);
    });
}

fn help_mark(ui: &mut Ui, help: &str) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
    let color = if response.hovered() { TEXT } else { DIM };
    ui.painter().circle_filled(rect.center(), 8.0, CONTROL);
    ui.painter().text(rect.center(), eframe::egui::Align2::CENTER_CENTER, "?", FontId::new(11.0, strong()), color);
    response.on_hover_text(help);
}

pub fn dim(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.label(RichText::new(text).color(DIM))
}

/// A dropdown that says its name to screen readers. The name is also its id.
pub fn dropdown(ui: &mut Ui, name: &str, width: f32, shown: &str, options: impl FnOnce(&mut Ui)) {
    let combo = ComboBox::from_id_salt(name).width(width).truncate().popup_style(StyleModifier::default()).selected_text(shown);
    let response = combo.show_ui(ui, options).response;
    response.widget_info(|| WidgetInfo::labeled(Role::ComboBox, ui.is_enabled(), format!("{name}: {shown}")));
}

/// How a setting is shown: its range, unit and digits, and whether the slider is logarithmic.
pub struct Scale {
    pub range: RangeInclusive<f32>,
    pub unit: &'static str,
    pub digits: usize,
    pub log: bool,
}

pub const fn linear(low: f32, high: f32, unit: &'static str, digits: usize) -> Scale {
    Scale { range: low..=high, unit, digits, log: false }
}

pub const fn logarithmic(low: f32, high: f32, unit: &'static str, digits: usize) -> Scale {
    Scale { range: low..=high, unit, digits, log: true }
}

/// A slider that fills the rest of the line, with an editable value.
pub fn slider(ui: &mut Ui, name: &str, value: &mut f32, scale: Scale) {
    ui.spacing_mut().slider_width = (ui.available_width() - 74.0).max(40.0);
    ui.visuals_mut().widgets.inactive.bg_fill = CONTROL_HOVER;
    ui.visuals_mut().widgets.inactive.fg_stroke.color = TEXT;
    // A typed value may have more digits than shown, the slider shouldn't round it away.
    let mut slider =
        Slider::new(value, scale.range).suffix(scale.unit).fixed_decimals(scale.digits).logarithmic(scale.log).drag_value_speed(0.1);
    if scale.log {
        slider = slider.smallest_positive(0.1);
    }
    let response = ui.add(slider);
    response.widget_info(|| WidgetInfo::slider(ui.is_enabled(), *value as f64, name));
}

/// A slider with its name in front.
pub fn setting(ui: &mut Ui, name: &str, value: &mut f32, scale: Scale) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(72.0, 24.0), Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_width(72.0);
            dim(ui, name);
        });
        slider(ui, name, value, scale);
    });
}

const METER_LOW: f32 = -70.0;

fn level_color(db: f32) -> Color32 {
    if db > -3.0 {
        CLIP
    } else if db > -12.0 {
        HELD
    } else {
        SIGNAL
    }
}

/// A row of small bars that fills with the level. `mark` draws a threshold.
pub fn level_meter(ui: &mut Ui, name: &str, db: f32, mark: Option<f32>) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 12.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Meter, true, format!("{name} {db:.0} dB")));
    let p = ui.painter();
    let x = |db: f32| remap_clamp(db, METER_LOW..=0.0, rect.x_range());
    let count = (rect.width() / 5.0) as usize;
    for i in 0..count {
        let left = rect.left() + i as f32 * rect.width() / count as f32;
        let at = lerp(METER_LOW..=0.0, (i as f32 + 0.5) / count as f32);
        let color = if at < db { level_color(at) } else { CONTROL };
        p.rect_filled(Rect::from_min_size(pos2(left, rect.top()), vec2(3.0, rect.height())), 1.0, color);
    }
    if let Some(mark) = mark {
        p.vline(x(mark), rect.y_range().expand(3.0), Stroke::new(2.0, Color32::WHITE));
    }
}

/// How much an effect turns the signal down, filling from the right.
pub fn cut_meter(ui: &mut Ui, name: &str, db: f32, most: f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 5.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Meter, true, format!("{name} {db:.0} dB")));
    ui.painter().rect_filled(rect, 2.0, CONTROL);
    let mut fill = rect;
    fill.set_left(remap_clamp(db, 0.0..=most, rect.right()..=rect.left()));
    ui.painter().rect_filled(fill, 2.0, HELD);
}

/// The number that goes with a `cut_meter`.
pub fn cut_label(ui: &mut Ui, db: f32) {
    let text = if db < 0.5 { "0 dB".to_owned() } else { format!("−{db:.0} dB") };
    ui.label(RichText::new(text).color(if db < 0.5 { DIM } else { HELD }));
}

/// Fills the area between a line and a height, fading towards the height.
pub fn area(points: &[Pos2], y: f32, color: Color32) -> Shape {
    between(points.iter().map(|point| (*point, pos2(point.x, y))), color, Color32::TRANSPARENT)
}

/// Fills the area between two lines, from one color to the other.
pub fn between(lines: impl Iterator<Item = (Pos2, Pos2)>, from: Color32, to: Color32) -> Shape {
    let mut mesh = Mesh::default();
    for (i, (a, b)) in lines.enumerate() {
        mesh.colored_vertex(a, from);
        mesh.colored_vertex(b, to);
        if i > 0 {
            let n = 2 * i as u32;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n - 1, n, n + 1);
        }
    }
    Shape::mesh(mesh)
}
