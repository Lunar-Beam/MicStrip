//! Compressor with a soft knee, and the safety limiter at the end of the chain.

use super::{BLOCK, Block, Effect, Meters, amplitude, db, peak, smoothing};
use crate::settings::{Compressor, Settings};

const KNEE: f32 = 6.0;

/// The level that comes out for a level that goes in, in dB, before makeup gain.
pub fn curve(input: f32, threshold: f32, ratio: f32) -> f32 {
    let over = input - threshold;
    let over = if over <= -KNEE / 2.0 {
        return input;
    } else if over < KNEE / 2.0 {
        (over + KNEE / 2.0).powi(2) / (2.0 * KNEE)
    } else {
        over
    };
    input - over * (1.0 - 1.0 / ratio)
}

#[derive(Default)]
pub struct Comp {
    set: Compressor,
    /// The current reduction, in dB
    cut: f32,
    makeup: f32,
}

impl Effect for Comp {
    fn enabled(&self, s: &Settings) -> bool {
        s.compressor.on
    }

    fn configure(&mut self, s: &Settings) {
        self.set = s.compressor;
    }

    fn process(&mut self, block: &mut Block, meters: &Meters) {
        meters.compressor_level.meter(db(peak(block)));
        let (attack, release) = (smoothing(self.set.attack), smoothing(self.set.release));
        let step = (self.set.makeup - self.makeup) / BLOCK as f32;
        let mut most = 0f32;
        for x in block.iter_mut() {
            let level = db(x.abs());
            let wanted = level - curve(level, self.set.threshold, self.set.ratio);
            let speed = if wanted > self.cut { attack } else { release };
            self.cut = wanted + (self.cut - wanted) * speed;
            self.makeup += step;
            *x *= amplitude(self.makeup - self.cut);
            most = most.max(self.cut);
        }
        meters.compressor_cut.set(most);
    }
}

/// Keeps EQ boosts and makeup gain from clipping. Not an `Effect`: it's always on, without a fade
/// that would let peaks through, and does nothing below -1 dB.
pub struct Limiter {
    gain: f32,
    hold: u32,
}

impl Default for Limiter {
    fn default() -> Self {
        Self { gain: 1.0, hold: 0 }
    }
}

impl Limiter {
    pub fn process(&mut self, block: &mut Block) {
        const CEILING: f32 = 0.891; // -1 dB
        // 12 ms, longer than half a wave of 50 Hz. Letting go between waves would distort low voices.
        const HOLD: u32 = 576;
        let release = smoothing(100.0);
        for x in block.iter_mut() {
            let allowed = CEILING / x.abs().max(CEILING);
            if allowed < 1.0 && allowed < self.gain * 1.05 {
                self.hold = HOLD;
            } else if self.hold > 0 {
                self.hold -= 1;
            } else {
                self.gain = 1.0 + (self.gain - 1.0) * release;
            }
            self.gain = self.gain.min(allowed);
            // Ends at exactly 1, so a signal that needs no limiting isn't touched.
            if self.gain > 0.9999 {
                self.gain = 1.0;
            }
            *x *= self.gain;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{run, sine};
    use super::*;

    #[test]
    fn follows_its_curve() {
        assert_eq!(curve(-40.0, -20.0, 4.0), -40.0);
        assert!((curve(-8.0, -20.0, 4.0) - -17.0).abs() < 1e-4);

        let compressor = Compressor { on: true, threshold: -20.0, ratio: 4.0, attack: 0.1, release: 1000.0, makeup: 5.0 };
        let settings = Settings { compressor, ..Settings::default() };
        let mut comp = Comp::default();
        comp.configure(&settings);
        let out = run(&mut comp, 2.0, sine(1000.0, amplitude(-8.0)));
        let peak = db(super::super::peak(&out));
        // -17 dB from the curve, +5 dB makeup
        assert!((peak - -12.0).abs() < 0.3, "{peak}");
    }

    #[test]
    fn limiter_stays_clean_when_pushed_hard() {
        let mut limiter = Limiter::default();
        // A low voice, 12 dB too loud
        let mut signal = sine(100.0, 3.5);
        let mut out = Vec::new();
        for _ in 0..100 {
            let mut block: Block = std::array::from_fn(|_| signal());
            limiter.process(&mut block);
            out.extend(block);
        }
        let out = &out[out.len() - 24_000..];
        assert!(super::super::peak(out) < 0.892);
        let part = |wave: fn(f32) -> f32| {
            let sum: f64 = out.iter().enumerate().map(|(i, x)| (x * wave(std::f32::consts::TAU * i as f32 / 480.0)) as f64).sum();
            sum * 2.0 / out.len() as f64
        };
        let tone = (part(f32::sin).powi(2) + part(f32::cos).powi(2)) / 2.0;
        let total = out.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / out.len() as f64;
        let distortion = 10.0 * ((total - tone) / total).log10();
        println!("limiter distortion {distortion:.1} dB");
        assert!(distortion < -50.0, "{distortion} dB");
    }
}
