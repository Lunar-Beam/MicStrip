//! Parametric EQ: ten biquad filters in a row (formulas from the RBJ Audio EQ Cookbook).
//!
//! A dynamic band works only when it's needed. It compares what it hears with what is usual there for
//! this voice, so it needs no threshold and fits every microphone.

use super::{BLOCK, Block, Effect, Meters, RATE, db, smoothing};
use crate::settings::{BANDS, Band, BandKind, Settings};
use std::f64::consts::TAU;

/// b0, b1, b2, a1, a2
type Coefficients = [f64; 5];

/// A dynamic band starts to react this far above the usual level and is done `RANGE` later, in dB.
const MARGIN: f32 = 6.0;
const RANGE: f32 = 8.0;

fn filter(c: &Coefficients, z: &mut [f64; 2], x: f32) -> f32 {
    let input = x as f64;
    let output = c[0] * input + z[0];
    z[0] = c[1] * input - c[3] * output + z[1];
    z[1] = c[2] * input - c[4] * output;
    output as f32
}

impl Band {
    fn coefficients(&self) -> Coefficients {
        let (sin, cos) = (TAU * self.freq as f64 / RATE as f64).sin_cos();
        let alpha = sin / (2.0 * self.q as f64);
        let a = 10f64.powf(self.gain as f64 / 40.0);
        let shelf = 2.0 * a.sqrt() * alpha;
        let (b0, b1, b2, a0, a1, a2) = match self.kind {
            BandKind::Off => return [1.0, 0.0, 0.0, 0.0, 0.0],
            BandKind::Bell => (1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a),
            BandKind::LowShelf => (
                a * ((a + 1.0) - (a - 1.0) * cos + shelf),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - shelf),
                (a + 1.0) + (a - 1.0) * cos + shelf,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - shelf,
            ),
            BandKind::HighShelf => (
                a * ((a + 1.0) + (a - 1.0) * cos + shelf),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - shelf),
                (a + 1.0) - (a - 1.0) * cos + shelf,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - shelf,
            ),
            BandKind::LowCut => ((1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
            BandKind::HighCut => ((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
        };
        [b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0]
    }

    /// The band as it works at this moment. `loud` says how much more than usual there is, 0 to 1.
    pub fn at(self, loud: f32) -> Self {
        let share = if !self.dynamic {
            1.0
        } else if self.gain > 0.0 {
            1.0 - loud
        } else {
            loud
        };
        Self { gain: self.gain * share, ..self }
    }

    /// Lets through only what the band works on.
    fn region(&self) -> Coefficients {
        match self.kind {
            BandKind::LowShelf => Band { kind: BandKind::HighCut, q: 0.7, ..*self }.coefficients(),
            BandKind::HighShelf => Band { kind: BandKind::LowCut, q: 0.7, ..*self }.coefficients(),
            _ => {
                let (sin, cos) = (TAU * self.freq as f64 / RATE as f64).sin_cos();
                let alpha = sin / (2.0 * self.q as f64);
                [alpha, 0.0, -alpha, -2.0 * cos, 1.0 - alpha].map(|c| c / (1.0 + alpha))
            }
        }
    }

    /// The gain at each frequency in dB, from the same coefficients that filter the audio.
    pub fn response(&self) -> impl Fn(f32) -> f32 + use<> {
        let [b0, b1, b2, a1, a2] = self.coefficients();
        move |freq| {
            let (s1, c1) = (TAU * freq as f64 / RATE as f64).sin_cos();
            let (s2, c2) = (2.0 * s1 * c1, 2.0 * c1 * c1 - 1.0);
            let top = (b0 + b1 * c1 + b2 * c2).powi(2) + (b1 * s1 + b2 * s2).powi(2);
            let bottom = (1.0 + a1 * c1 + a2 * c2).powi(2) + (a1 * s1 + a2 * s2).powi(2);
            (10.0 * (top / bottom).max(1e-12).log10()) as f32
        }
    }
}

/// Listens where a dynamic band works.
#[derive(Clone, Copy, Default)]
struct Listener {
    region: Coefficients,
    z: [f64; 2],
    level: f32,
    fall: f32,
    /// The average level while somebody speaks, in dB
    usual: f32,
    /// How many blocks of voice that is from
    heard: f32,
}

impl Listener {
    fn new(band: &Band) -> Self {
        // Slower for low bands, or it would follow the single waves of the voice.
        Self { region: band.region(), fall: smoothing(40.0 + 8000.0 / band.freq), ..Self::default() }
    }

    fn hear(&mut self, part: &[f32]) -> f32 {
        for x in part {
            self.level = filter(&self.region, &mut self.z, *x).abs().max(self.level * self.fall);
        }
        // Not before it has heard half a second of voice
        if self.heard < 50.0 { 0.0 } else { ((db(self.level) - self.usual - MARGIN) / RANGE).clamp(0.0, 1.0) }
    }

    fn learn(&mut self) {
        // Over the last 10 seconds of voice
        self.heard = (self.heard + 1.0).min(1000.0);
        self.usual += (db(self.level) - self.usual) / self.heard;
    }
}

pub struct Equalizer {
    target: [Band; BANDS],
    now: [Band; BANDS],
    filters: [(Coefficients, [f64; 2]); BANDS],
    listeners: [Listener; BANDS],
}

impl Equalizer {
    pub fn new() -> Self {
        let bands = Settings::default().eq.bands;
        Self {
            target: bands,
            now: bands,
            filters: bands.map(|b| (b.coefficients(), [0.0; 2])),
            listeners: bands.map(|b| Listener::new(&b)),
        }
    }
}

impl Effect for Equalizer {
    fn enabled(&self, s: &Settings) -> bool {
        s.eq.on
    }

    fn configure(&mut self, s: &Settings) {
        for ((old, new), listener) in self.target.iter().zip(&s.eq.bands).zip(&mut self.listeners) {
            if (old.kind, old.freq, old.q, old.dynamic) != (new.kind, new.freq, new.q, new.dynamic) {
                *listener = Listener::new(new);
            }
        }
        self.target = s.eq.bands;
    }

    fn process(&mut self, block: &mut Block, meters: &Meters) {
        const STEP: usize = BLOCK / 10;
        let mut targets = self.target;
        for part in block.as_chunks_mut::<STEP>().0 {
            for (i, target) in targets.iter_mut().enumerate().filter(|(_, band)| band.dynamic) {
                let loud = self.listeners[i].hear(part);
                *target = self.target[i].at(loud);
                meters.eq_loud[i].set(loud);
            }
            for ((now, target), (c, z)) in self.now.iter_mut().zip(&targets).zip(&mut self.filters) {
                if now != target {
                    // Glide there in 1 ms steps, a jump would click while dragging a band.
                    let glide =
                        |from: f32, to: f32| if (from - to).abs() < 1e-3 * to.abs().max(1.0) { to } else { from + (to - from) * 0.2 };
                    *now = Band {
                        kind: target.kind,
                        freq: glide(now.freq, target.freq),
                        gain: glide(now.gain, target.gain),
                        q: glide(now.q, target.q),
                        dynamic: target.dynamic,
                    };
                    *c = now.coefficients();
                }
                if *c == [1.0, 0.0, 0.0, 0.0, 0.0] {
                    *z = [0.0; 2];
                    continue;
                }
                for x in part.iter_mut() {
                    *x = filter(c, z, *x);
                }
            }
        }
        if meters.voice.get() > 0.6 {
            self.listeners.iter_mut().zip(&self.target).filter(|(_, band)| band.dynamic).for_each(|(listener, _)| listener.learn());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{rms_db, run, sine};
    use super::*;

    #[test]
    fn the_drawn_curve_is_what_the_audio_gets() {
        use BandKind::*;
        for kind in [Off, Bell, LowShelf, HighShelf, LowCut, HighCut] {
            let mut settings = Settings::default();
            settings.eq.bands[4] = Band { kind, freq: 700.0, gain: 9.0, q: 0.9, dynamic: false };
            settings.eq.bands[7].gain = -6.0;
            for freq in [100.0, 700.0, 3000.0, 9000.0] {
                let mut eq = Equalizer::new();
                eq.configure(&settings);
                let heard = rms_db(&run(&mut eq, 1.0, sine(freq, 0.1))) - -23.01;
                let drawn: f32 = settings.eq.bands.iter().map(|b| b.response()(freq)).sum();
                assert!((heard - drawn).abs() < 0.1, "{kind:?} at {freq} Hz: {heard} dB, drawn {drawn} dB");
            }
        }
        let bell = Band { kind: Bell, freq: 1000.0, gain: 6.0, q: 1.0, dynamic: false };
        assert!((bell.response()(1000.0) - 6.0).abs() < 0.01);
    }

    /// A band at 6 kHz, while the voice has little there and then an "s"
    #[test]
    fn a_dynamic_band_works_only_when_needed() {
        for (gain, usually, in_an_s) in [(-6.0, 0.0, -6.0), (6.0, 6.0, 0.0)] {
            let mut settings = Settings::default();
            settings.eq.bands[7] = Band { kind: BandKind::Bell, freq: 6000.0, gain, q: 1.0, dynamic: true };
            let mut eq = Equalizer::new();
            eq.configure(&settings);
            let meters = Meters::default();
            meters.voice.set(0.9);
            let mut change = |level: f32, blocks: usize| {
                let mut tone = sine(6000.0, level);
                let mut out = Vec::new();
                for _ in 0..blocks {
                    let mut block: Block = std::array::from_fn(|_| tone());
                    eq.process(&mut block, &meters);
                    out = block.to_vec();
                }
                rms_db(&out) - db(level) + 3.01
            };
            let (before, loud, after) = (change(0.005, 300), change(0.05, 10), change(0.005, 50));
            assert!((before - usually).abs() < 0.3 && (after - usually).abs() < 0.3, "{gain} dB does {before} dB and later {after} dB");
            assert!((loud - in_an_s).abs() < 0.3, "{gain} dB does {loud} dB in an s");
        }
    }
}
