//! "Set up my voice": listens to the room, then to the voice, and chooses the EQ, gate, compressor
//! and warmth for them. It keeps averages only, no audio.

use super::eq_graph::Spectrum;
use super::{theme::*, widgets::dim};
use crate::dsp::{Meters, SILENCE};
use crate::settings::{BANDS, Band, BandKind, Bands, Compressor, Eq, Gate, Preset, Settings};
use eframe::egui::{Align, Button, Frame, Layout, Sense, Stroke, Ui, vec2};
use std::time::Instant;

/// The preset that the result is saved as
pub const NAME: &str = "My voice";
/// How long it listens to each, in seconds
const ROOM: f32 = 3.0;
const VOICE: f32 = 9.0;
/// The most it changes a band, in dB
const MOST: f32 = 6.0;

const POINTS: usize = 9;
/// Where it measures, and how loud a good recording of a voice is there, in dB. That's the average
/// spectrum of speech (Byrne and others, 1994), with a bit less mud and more presence.
const GOOD: [(f32, f32); POINTS] = [
    (130.0, 57.5),
    (220.0, 60.0),
    (350.0, 59.0),
    (600.0, 60.0),
    (1000.0, 54.0),
    (1800.0, 51.0),
    (3200.0, 49.0),
    (5500.0, 46.5),
    (9000.0, 45.5),
];

#[derive(Default)]
struct Sound {
    power: [f32; POINTS],
    /// The peak of each picture of the sound, in dB
    peaks: Vec<f32>,
}

impl Sound {
    fn add(&mut self, spectrum: &Spectrum) {
        for (sum, (freq, _)) in self.power.iter_mut().zip(GOOD) {
            *sum += spectrum.power(freq / 1.19, freq * 1.19); // half an octave
        }
        self.peaks.push(spectrum.peak);
    }

    /// The average level at each point, in dB
    fn levels(&self) -> [f32; POINTS] {
        self.power.map(|sum| 10.0 * (sum / self.peaks.len().max(1) as f32).max(1e-12).log10())
    }

    /// The level that only the loudest tenth is above
    fn loud(&self) -> f32 {
        let mut peaks = self.peaks.clone();
        peaks.sort_by(f32::total_cmp);
        peaks.get(peaks.len() * 9 / 10).copied().unwrap_or(SILENCE)
    }
}

enum Step {
    Room,
    Voice,
    /// The settings before and after can be compared. `other` are those that aren't heard now.
    Compare {
        other: Box<Settings>,
        after: bool,
    },
}

pub struct VoiceSetup {
    step: Step,
    /// How much was heard in this step, in seconds
    heard: f32,
    last: Instant,
    room: Sound,
    voice: Sound,
}

pub enum Choice {
    Keep,
    Undo,
}

impl VoiceSetup {
    pub fn new() -> Self {
        Self { step: Step::Room, heard: 0.0, last: Instant::now(), room: Sound::default(), voice: Sound::default() }
    }

    pub fn listening(&self) -> bool {
        !matches!(self.step, Step::Compare { .. })
    }

    /// The settings from before the setup, when `now` is what is heard.
    pub fn before(&self, now: Settings) -> Settings {
        match &self.step {
            Step::Compare { other, after: true } => **other,
            _ => now,
        }
    }

    /// What is on while it listens: only the noise cancellation, or it would measure the other effects.
    pub fn bare(settings: &Settings) -> Settings {
        let mut bare = *settings;
        (bare.reduction.background_on, bare.reduction.impact_on) = (false, false);
        (bare.gate.on, bare.eq.on, bare.compressor.on) = (false, false, false);
        bare
    }

    /// Call it with every new picture of the sound. Each step waits until it has heard enough.
    pub fn listen(&mut self, spectrum: &Spectrum, meters: &Meters, settings: &mut Settings) {
        // The window draws slowly while another app is in front, and not at all if it hangs.
        let seconds = std::mem::replace(&mut self.last, Instant::now()).elapsed().as_secs_f32().min(0.3);
        let speaking = meters.voice.get() > 0.5;
        match self.step {
            Step::Room if !speaking => {
                self.heard += seconds;
                if self.heard > 0.5 {
                    self.room.add(spectrum); // the click on the button has faded
                }
                if self.heard > ROOM {
                    (self.step, self.heard) = (Step::Voice, 0.0);
                }
            }
            Step::Voice if speaking => {
                self.heard += seconds;
                self.voice.add(spectrum);
                if self.heard > VOICE {
                    let chosen = choose(&self.room, &self.voice, settings);
                    self.step = Step::Compare { other: Box::new(std::mem::replace(settings, chosen)), after: true };
                }
            }
            _ => {}
        }
    }

    pub fn show(&mut self, ui: &mut Ui, settings: &mut Settings, monitoring: bool) -> Option<Choice> {
        let mut choice = None;
        Frame::new().fill(PANEL).stroke(Stroke::new(1.0, LINE)).corner_radius(8).inner_margin(12).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_width(ui.available_width());
                match self.step {
                    Step::Room => ui.label("1 of 2:  Stay quiet for a moment."),
                    Step::Voice => ui.label("2 of 2:  Now talk normally, about anything."),
                    Step::Compare { .. } => ui.label("Your voice is set up."),
                };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let Step::Compare { other, after } = &mut self.step else {
                        if ui.button("Cancel").clicked() {
                            choice = Some(Choice::Undo);
                        }
                        return;
                    };
                    if ui.add(Button::new("Keep").fill(ACCENT)).on_hover_text(format!("Saves it as the preset “{NAME}”.")).clicked() {
                        choice = Some(Choice::Keep);
                    }
                    if ui.button("Undo").clicked() {
                        choice = Some(Choice::Undo);
                    }
                    ui.add_space(8.0);
                    let mut now = *after;
                    for (side, name) in [(true, "After"), (false, "Before")] {
                        if ui.add(Button::selectable(now == side, name).frame_when_inactive(true)).clicked() {
                            now = side;
                        }
                    }
                    if choice.is_some() {
                        now = matches!(choice, Some(Choice::Keep));
                    }
                    if now != *after {
                        *after = now;
                        std::mem::swap(settings, other);
                    }
                    if !monitoring {
                        dim(ui, "Turn on mic monitoring to hear the difference.");
                    }
                });
            });
            let part = match self.step {
                Step::Room => self.heard / ROOM,
                Step::Voice => self.heard / VOICE,
                Step::Compare { .. } => return,
            };
            ui.add_space(8.0);
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
            ui.painter().rect_filled(rect, 2.0, CONTROL);
            ui.painter().rect_filled(rect.with_max_x(rect.left() + rect.width() * part.min(1.0)), 2.0, SIGNAL);
        });
        choice
    }
}

fn choose(room: &Sound, voice: &Sound, old: &Settings) -> Settings {
    let (heard, noise) = (voice.levels(), room.levels());
    let short: [f32; POINTS] = std::array::from_fn(|i| GOOD[i].1 - heard[i]);
    let middle = short[1..7].iter().sum::<f32>() / 6.0;
    // A high voice has nothing at 130 Hz, and some headsets send nothing above 8 kHz.
    let nothing = |short: f32| short - middle > 15.0;
    let wanted: [f32; POINTS] = std::array::from_fn(|i| {
        // Boosting where the voice is hardly above the noise would only boost the noise.
        let most = ((heard[i] - noise[i] - 10.0) / 2.0).clamp(0.0, MOST);
        if nothing(short[i]) {
            return 0.0;
        }
        // Broad corrections sound natural, ups and downs next to each other don't. So each point also
        // follows its neighbours, but not one that is extreme.
        let near = [i, i, i.saturating_sub(1), (i + 1).min(POINTS - 1)].map(|n| if nothing(short[n]) { short[i] } else { short[n] });
        let around = near.map(|short| (short - middle).clamp(-1.5 * MOST, 1.5 * MOST)).iter().sum::<f32>() / 4.0;
        (around * 0.8).clamp(-MOST, most)
    });

    let mut bands: Bands = std::array::from_fn(|i| match i {
        0 => Band { kind: BandKind::LowCut, freq: 70.0, gain: 0.0, q: 0.7, dynamic: false },
        // A shelf reaches its gain above its own frequency.
        POINTS => Band { kind: BandKind::HighShelf, freq: 6500.0, gain: 0.0, q: 0.7, dynamic: false },
        _ => Band { kind: BandKind::Bell, freq: GOOD[i - 1].0, gain: 0.0, q: 1.0, dynamic: false },
    });
    // Neighbours reach into each other, so the gains are found step by step.
    for _ in 0..20 {
        for i in 1..BANDS {
            let now: f32 = bands.iter().map(|band| band.response()(GOOD[i - 1].0)).sum();
            bands[i].gain = (bands[i].gain + (wanted[i - 1] - now) * 0.5).clamp(-MOST, MOST);
        }
    }
    for (i, band) in bands.iter_mut().enumerate() {
        band.gain = (band.gain * 2.0).round() / 2.0;
        band.dynamic = i >= BANDS - 2 && band.gain > 0.0; // keeps an "s" from getting sharp
    }

    let mut new = Settings {
        // Without a clear distance between room and voice, the gate would cut words.
        gate: Gate { on: voice.loud() - room.loud() > 20.0, ..Gate::default() },
        eq: Eq { on: true, bands, warmth: 25.0 },
        // Takes about 5 dB off the loudest words
        compressor: Compressor { threshold: (voice.loud() - 8.0).round(), makeup: 4.0, ..Compressor::default() },
        ..*old
    };
    new.clamp();
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sound that is this much off a good voice at each point
    fn sound(off: impl Fn(f32) -> f32, peak: f32) -> Sound {
        Sound { power: GOOD.map(|(freq, db)| 10f32.powf((db - 90.0 + off(freq)) / 10.0)), peaks: vec![peak] }
    }

    fn change(settings: &Settings, freq: f32) -> f32 {
        settings.eq.bands.iter().map(|band| band.response()(freq)).sum()
    }

    #[test]
    fn corrects_what_is_off_and_nothing_else() {
        let (old, quiet) = (Settings::default(), sound(|_| -60.0, -70.0));
        let good = choose(&quiet, &sound(|_| 0.0, -16.0), &old);
        assert!(good.eq.bands.iter().all(|band| band.gain.abs() < 1.1), "{:?}", good.eq.bands);
        assert_eq!((good.gate.on, good.compressor.threshold, good.ai), (true, -24.0, old.ai));

        let boomy = choose(&quiet, &sound(|f| if f < 300.0 { 8.0 } else { 0.0 }, -16.0), &old);
        assert!(change(&boomy, 180.0) < -2.5 && change(&boomy, 3000.0) > -1.0, "{:?}", boomy.eq.bands);

        let dull = choose(&quiet, &sound(|f| if f > 3000.0 { -8.0 } else { 0.0 }, -16.0), &old);
        assert!(change(&dull, 5500.0) > 3.0 && dull.eq.bands[8].dynamic, "{:?}", dull.eq.bands);

        let headset = choose(&quiet, &sound(|f| if f > 8000.0 { -40.0 } else { 0.0 }, -16.0), &old);
        assert!(headset.eq.bands.iter().all(|band| band.gain.abs() < 1.6), "{:?}", headset.eq.bands);

        // The dull one in a noisy room: no boost of the noise, and no gate that cuts words
        let noisy = choose(&sound(|_| -12.0, -30.0), &sound(|f| if f > 3000.0 { -8.0 } else { 0.0 }, -16.0), &old);
        assert!(change(&noisy, 5500.0) < 1.5 && !noisy.gate.on, "{:?}", noisy.eq.bands);
    }
}
