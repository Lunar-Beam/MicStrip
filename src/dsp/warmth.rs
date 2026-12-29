//! Warmth: the soft, slightly uneven curve of a tube, which adds quiet overtones to the voice. Only
//! what is below 5 kHz goes through it. That keeps "s" sounds clean, and the overtones stay in the
//! range that 48 kHz can hold.

use super::{BLOCK, Block, Effect, Meters, RATE, power, smoothing};
use crate::settings::Settings;

/// How far off the middle the curve is used. That makes the even overtones.
const BIAS: f32 = 0.3;

#[derive(Default)]
pub struct Warmth {
    /// 0 to 1
    target: f32,
    now: f32,
    low: [f32; 2],
    /// The slow part of what is added, which is taken out again
    offset: f32,
    /// The power before and after, over about half a second
    before: f32,
    after: f32,
    gain: f32,
}

impl Effect for Warmth {
    fn enabled(&self, s: &Settings) -> bool {
        s.eq.on && s.eq.warmth > 0.0
    }

    fn configure(&mut self, s: &Settings) {
        self.target = s.eq.warmth / 100.0;
    }

    fn process(&mut self, block: &mut Block, _: &Meters) {
        let (glide, slow) = (1.0 - smoothing(10.0), 1.0 - smoothing(8.0));
        let pass = 1.0 - (-std::f32::consts::TAU * 5000.0 / RATE).exp();
        let (middle, slope) = (BIAS.tanh(), 1.0 - BIAS.tanh().powi(2));
        let before = power(block);
        for x in block.iter_mut() {
            self.now += (self.target - self.now) * glide;
            self.low[0] += (*x - self.low[0]) * pass;
            self.low[1] += (self.low[0] - self.low[1]) * pass;
            // The peaks of a voice are at about 0.25 here.
            let drive = (4.0 * self.now).max(1e-3);
            let added = ((self.low[1] * drive + BIAS).tanh() - middle) / (slope * drive) - self.low[1];
            self.offset += (added - self.offset) * slow;
            *x += added - self.offset;
        }

        // As loud as before, or it would only seem better because it's louder.
        if before > 1e-7 {
            self.before += (before - self.before) * 0.02;
            self.after += (power(block) - self.after) * 0.02;
        }
        let from = if self.gain > 0.0 { self.gain } else { 1.0 };
        self.gain = (self.before / self.after.max(1e-9)).sqrt().clamp(0.7, 1.4);
        for (i, x) in block.iter_mut().enumerate() {
            *x *= from + (self.gain - from) * i as f32 / BLOCK as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{rms_db, run, sine};
    use super::*;

    #[test]
    fn adds_overtones_but_no_loudness() {
        let overtones = |warmth: f32, freq: f32| {
            let mut settings = Settings::default();
            settings.eq.warmth = warmth;
            let mut effect = Warmth::default();
            effect.configure(&settings);
            let out = run(&mut effect, 4.0, sine(freq, 0.25));
            assert!((rms_db(&out) - -15.05).abs() < 0.3, "{} dB at {warmth} %", rms_db(&out));
            // What is left without the tone itself
            let part = |wave: fn(f32) -> f32| {
                let sum: f64 = out.iter().enumerate().map(|(i, x)| (x * wave(std::f32::consts::TAU * freq * i as f32 / RATE)) as f64).sum();
                sum * 2.0 / out.len() as f64
            };
            let tone = 10.0 * ((part(f32::sin).powi(2) + part(f32::cos).powi(2)) / 2.0).log10() as f32;
            10.0 * (10f32.powf(rms_db(&out) / 10.0) - 10f32.powf(tone / 10.0)).max(1e-9).log10() - tone
        };
        let [light, full, high] = [overtones(25.0, 200.0), overtones(100.0, 200.0), overtones(100.0, 10_000.0)];
        assert!((-38.0..-24.0).contains(&light), "{light} dB");
        assert!((-24.0..-12.0).contains(&full), "{full} dB");
        assert!(high < -40.0, "{high} dB");
    }
}
