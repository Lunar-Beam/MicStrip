//! The EQ: a graph with a handle for each band, and a line to edit the selected one.

use super::theme::*;
use super::widgets::{area, between, dim, dropdown};
use crate::dsp::{Meters, RATE, SCOPE, SILENCE, db};
use crate::settings::{BANDS, Band, BandKind, Bands, Eq};
use eframe::egui::{
    Align, Align2, Checkbox, Color32, CornerRadius, DragValue, EventFilter, FontId, Key, Layout, Pos2, Rect, Role, Sense, Shape, Slider,
    Stroke, Ui, WidgetInfo, lerp, pos2, remap, vec2,
};
use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex32};
use std::sync::Arc;

const LOW: f32 = 18.0;
const HIGH: f32 = 22_000.0;
/// The graph shows a bit more than the ±12 dB a band can do, as bands add up.
const RANGE: f32 = 16.0;
const REGIONS: [(&str, f32); 6] =
    [("Sub bass", 60.0), ("Bass", 250.0), ("Low mids", 500.0), ("Mid range", 2000.0), ("Upper mids", 6000.0), ("Highs", HIGH)];
const KINDS: [(BandKind, &str); 6] = [
    (BandKind::Bell, "Bell"),
    (BandKind::LowShelf, "Low shelf"),
    (BandKind::HighShelf, "High shelf"),
    (BandKind::LowCut, "Low cut"),
    (BandKind::HighCut, "High cut"),
    (BandKind::Off, "Off"),
];

/// What is heard right now, by frequency.
pub struct Spectrum {
    fft: Arc<dyn RealToComplex<f32>>,
    bins: Vec<Complex32>,
    levels: Vec<f32>,
    /// The highest sample, in dB
    pub peak: f32,
}

impl Spectrum {
    pub fn new() -> Self {
        let fft = RealFftPlanner::new().plan_fft_forward(SCOPE);
        Self { bins: fft.make_output_vec(), levels: vec![-120.0; SCOPE / 2 + 1], peak: SILENCE, fft }
    }

    pub fn update(&mut self, meters: &Meters, seconds: f32) {
        self.peak = db(meters.scope().fold(0.0, |most, x| most.max(x.abs())));
        let mut samples: Vec<f32> =
            meters.scope().enumerate().map(|(i, x)| x * (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / SCOPE as f32).cos())).collect();
        self.fft.process(&mut samples, &mut self.bins).unwrap();
        for (i, (level, bin)) in self.levels.iter_mut().zip(&self.bins).enumerate() {
            // A voice falls by about 3 dB per octave. Tilted by that, it fills the graph evenly.
            let tilt = 3.0 * (i.max(1) as f32 * RATE / SCOPE as f32 / 1000.0).log2();
            let now = 10.0 * (bin.norm_sqr() * (4.0 / SCOPE as f32).powi(2)).max(1e-12).log10() + tilt;
            *level = now.max(*level - 60.0 * seconds);
        }
    }

    /// The power between two frequencies at this moment.
    pub fn power(&self, from: f32, to: f32) -> f32 {
        let bin = |f: f32| (f * SCOPE as f32 / RATE).round() as usize;
        self.bins[bin(from)..=bin(to)].iter().map(|bin| bin.norm_sqr()).sum::<f32>() * (4.0 / SCOPE as f32).powi(2)
    }

    /// The highest level between two frequencies.
    fn level(&self, from: f32, to: f32) -> f32 {
        let bin = |f: f32| (f * SCOPE as f32 / RATE).min(SCOPE as f32 / 2.0 - 1.0);
        let at = |x: f32| lerp(self.levels[x as usize]..=self.levels[x as usize + 1], x.fract());
        let (a, b) = (bin(from), bin(to));
        (a.ceil() as usize..=b as usize).map(|i| self.levels[i]).fold(at(a).max(at(b)), f32::max)
    }
}

fn hertz(freq: f32) -> String {
    if freq < 1000.0 { format!("{freq:.0} Hz") } else { format!("{} kHz", (freq / 100.0).round() / 10.0) }
}

fn has_gain(kind: BandKind) -> bool {
    matches!(kind, BandKind::Bell | BandKind::LowShelf | BandKind::HighShelf)
}

/// `loud` is what `Band::at` needs, for each band.
pub fn graph(ui: &mut Ui, bands: &mut Bands, loud: [f32; BANDS], selected: &mut usize, spectrum: &Spectrum, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let small = FontId::proportional(11.5);
    let plot = Rect::from_min_max(rect.min + vec2(48.0, 28.0), rect.max - vec2(0.0, 20.0));
    let x_of = |freq: f32| remap(freq.ln(), LOW.ln()..=HIGH.ln(), plot.x_range());
    let freq_at = |x: f32| remap(x, plot.x_range(), LOW.ln()..=HIGH.ln()).exp();
    let y_of = |db: f32| remap(db, -RANGE..=RANGE, plot.bottom()..=plot.top());
    let p = ui.painter().with_clip_rect(rect);

    let mut left = plot.left();
    for (name, end) in REGIONS {
        let tab = Rect::from_min_max(pos2(left, rect.top()), pos2(x_of(end) - 2.0, plot.top() - 6.0));
        p.rect_filled(tab, 3.0, WELL);
        p.text(tab.center(), Align2::CENTER_CENTER, name, small.clone(), DIM);
        left = tab.right() + 2.0;
    }

    p.rect_filled(plot, CornerRadius::same(4), WELL);
    for decade in [10.0, 100.0, 1000.0, 10_000.0] {
        for n in 1..10 {
            let freq = decade * n as f32;
            if (20.0..=20_000.0).contains(&freq) {
                p.vline(x_of(freq), plot.y_range(), Stroke::new(1.0, LINE.gamma_multiply(if n == 1 { 0.9 } else { 0.45 })));
            }
        }
    }
    for freq in [20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0, 20_000.0] {
        let (x, align) = if freq < 20_000.0 { (x_of(freq), Align2::CENTER_TOP) } else { (plot.right(), Align2::RIGHT_TOP) };
        p.text(pos2(x, plot.bottom() + 5.0), align, hertz(freq), small.clone(), DIM);
    }
    for db in [-12, -6, 0, 6, 12] {
        let y = y_of(db as f32);
        p.hline(plot.x_range(), y, Stroke::new(1.0, LINE.gamma_multiply(if db == 0 { 1.6 } else { 0.7 })));
        let text = if db > 0 { format!("+{db} dB") } else { format!("{db} dB").replace('-', "−") };
        p.text(pos2(plot.left() - 7.0, y), Align2::RIGHT_CENTER, text, small.clone(), DIM);
    }

    // Everything is drawn from the same x positions, one every 2 points.
    let xs: Vec<f32> = (0..=(plot.width() / 2.0) as usize).map(|i| plot.left() + i as f32 * 2.0).collect();
    let inside = p.with_clip_rect(plot);
    let heard: Vec<Pos2> = xs
        .iter()
        .map(|&x| pos2(x, remap(spectrum.level(freq_at(x), freq_at(x + 2.0)), -90.0..=0.0, plot.bottom()..=plot.top()).min(plot.bottom())))
        .collect();
    inside.add(area(&heard, plot.bottom(), SIGNAL.gamma_multiply(0.30)));

    let curve = |bands: &[Band]| -> Vec<Pos2> {
        let responses: Vec<_> = bands.iter().map(|b| b.response()).collect();
        xs.iter().map(|&x| pos2(x, y_of(responses.iter().map(|r| r(freq_at(x))).sum()))).collect()
    };
    let at = |loud: [f32; BANDS]| -> Bands { std::array::from_fn(|i| bands[i].at(loud[i])) };
    let color = BAND_COLORS[*selected];
    if bands.iter().any(|b| b.dynamic) {
        // How far the dynamic bands can move the curve
        let color = TEXT.gamma_multiply(0.10);
        inside.add(between(curve(&at([0.0; BANDS])).into_iter().zip(curve(&at([1.0; BANDS]))), color, color));
    }
    let now = at(loud);
    inside.add(area(&curve(&now[*selected..=*selected]), y_of(0.0), color.gamma_multiply(0.35)));
    inside.line(curve(&now), Stroke::new(2.0, TEXT));

    let mut order: Vec<usize> = (0..bands.len()).collect();
    order.sort_by_key(|i| i == selected); // the selected one on top
    for i in order {
        let band = &mut bands[i];
        let place = |b: &Band| pos2(x_of(b.freq), y_of(if has_gain(b.kind) { b.gain } else { 0.0 }));
        let response =
            ui.interact(Rect::from_center_size(place(band), vec2(24.0, 24.0)), ui.scope_id().with(("band", i)), Sense::click_and_drag());
        if response.is_pointer_button_down_on() || response.gained_focus() {
            *selected = i;
        }
        if let Some(at) = response.interact_pointer_pos().filter(|_| response.dragged()) {
            band.freq = freq_at(at.x).clamp(20.0, 20_000.0);
            if has_gain(band.kind) {
                let gain = remap(at.y, plot.bottom()..=plot.top(), -RANGE..=RANGE).clamp(-12.0, 12.0);
                band.gain = if gain.abs() < 0.3 { 0.0 } else { (gain * 10.0).round() / 10.0 };
            }
        }
        if response.double_clicked() {
            band.gain = 0.0;
        }
        if response.hovered() {
            // Taken away, so the page doesn't scroll as well.
            let scroll = ui.input_mut(|input| std::mem::take(&mut input.smooth_scroll_delta).y);
            band.q = (band.q * (scroll * 0.004).exp()).clamp(0.1, 10.0);
        }
        if response.has_focus() {
            let filter = EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(response.id, filter));
            let pressed = |key| ui.input(|input| input.num_presses(key) as f32);
            band.freq = (band.freq * 1.03f32.powf(pressed(Key::ArrowRight) - pressed(Key::ArrowLeft))).clamp(20.0, 20_000.0);
            if has_gain(band.kind) {
                band.gain = (band.gain + 0.5 * (pressed(Key::ArrowUp) - pressed(Key::ArrowDown))).clamp(-12.0, 12.0);
            }
        }
        response
            .widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Band {}: {}, {:.1} dB", i + 1, hertz(band.freq), band.gain)));

        let color = BAND_COLORS[i];
        let at = place(band);
        if i == *selected {
            p.circle_filled(at, 11.0, color.gamma_multiply(0.35));
        }
        if band.dynamic && has_gain(band.kind) {
            let circle: Vec<Pos2> =
                (0..=32).map(|n| at + 11.0 * eframe::egui::Vec2::angled(n as f32 / 32.0 * std::f32::consts::TAU)).collect();
            p.extend(Shape::dashed_line(&circle, Stroke::new(1.5, color), 4.0, 3.0));
        }
        p.circle_filled(at, 7.0, if band.kind == BandKind::Off { CONTROL } else { color });
        let ring = if i == *selected || response.hovered() || response.has_focus() { Color32::WHITE } else { WELL };
        p.circle_stroke(at, 7.0, Stroke::new(if i == *selected { 2.0 } else { 1.0 }, ring));
    }
}

/// Exact values of the selected band, and the warmth.
pub fn editor(ui: &mut Ui, eq: &mut Eq, selected: &mut usize) {
    ui.horizontal(|ui| {
        for (i, color) in BAND_COLORS.into_iter().enumerate() {
            let (rect, response) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
            if response.clicked() {
                *selected = i;
            }
            response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, i == *selected, format!("Band {}", i + 1)));
            let (fill, text) = if i == *selected { (color, BACKGROUND) } else { (CONTROL, color) };
            ui.painter().rect_filled(rect, 5.0, fill);
            if response.hovered() || response.has_focus() {
                ui.painter().rect_stroke(rect, 5.0, Stroke::new(1.0, color), eframe::egui::StrokeKind::Inside);
            }
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, i + 1, FontId::new(11.5, strong()), text);
            ui.add_space(-4.0);
        }
        ui.add_space(12.0);

        let band = &mut eq.bands[*selected];
        let name = |kind| KINDS.iter().find(|k| k.0 == kind).unwrap().1;
        dropdown(ui, "Band type", 96.0, name(band.kind), |ui| {
            for (kind, name) in KINDS {
                ui.selectable_value(&mut band.kind, kind, name);
            }
        });
        let speed = band.freq * 0.005;
        let (on, gain) = (band.kind != BandKind::Off, has_gain(band.kind));
        let mut value = |on, name: &str, value: DragValue<'_>| {
            let response = ui.add_enabled(on, value);
            response.widget_info(|| WidgetInfo { label: Some(name.to_owned()), ..WidgetInfo::new(Role::SpinButton) });
            response
        };
        value(on, "Frequency", DragValue::new(&mut band.freq).range(20.0..=20_000.0).speed(speed).max_decimals(0).suffix(" Hz"));
        value(gain, "Gain", DragValue::new(&mut band.gain).range(-12.0..=12.0).speed(0.05).fixed_decimals(1).suffix(" dB"));
        value(on, "Width (Q)", DragValue::new(&mut band.q).range(0.1..=10.0).speed(0.01).fixed_decimals(2).prefix("Q "))
            .on_hover_text("How narrow the band is. A higher Q touches fewer frequencies.");
    });
    ui.horizontal(|ui| {
        let band = &mut eq.bands[*selected];
        ui.add_enabled(has_gain(band.kind), Checkbox::new(&mut band.dynamic, "Only when needed")).on_hover_text(
            "Compares this part of your voice with what is usual for you. A cut works only while there's too much, \
             a boost backs off while there's plenty, as in a sharp “s”.",
        );
        if band.dynamic && has_gain(band.kind) {
            dim(
                ui,
                match band.gain {
                    0.0 => "Set a gain first",
                    0.0.. => "Backs off when there's plenty",
                    _ => "Cuts only when it's too much",
                },
            );
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.allocate_ui_with_layout(vec2(256.0, 26.0), Layout::left_to_right(Align::Center), |ui| {
                dim(ui, "Warmth");
                ui.spacing_mut().slider_width = 120.0;
                ui.visuals_mut().widgets.inactive.bg_fill = CONTROL_HOVER;
                ui.visuals_mut().widgets.inactive.fg_stroke.color = TEXT;
                let slider = Slider::new(&mut eq.warmth, 0.0..=100.0)
                    .custom_formatter(|value, _| if value < 0.5 { "Off".into() } else { format!("{value:.0} %") })
                    .custom_parser(|text| text.trim_end_matches(['%', ' ']).parse().ok());
                let response = ui.add(slider).on_hover_text("Adds soft overtones, as a tube does. It gets richer, not louder.");
                response.widget_info(|| WidgetInfo::slider(ui.is_enabled(), eq.warmth as f64, "Warmth"));
            });
        });
    });
}
