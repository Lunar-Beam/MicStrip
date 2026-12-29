//! Noise gate: silence below a threshold, with hold and hysteresis so it doesn't chatter.

use super::{BLOCK, Block, Effect, Meters, RATE, SILENCE, amplitude, db, smoothing};
use crate::settings::{Gate, Settings};

/// It closes this far below the level it opens at, in dB.
const HYSTERESIS: f32 = 4.0;
/// The automatic threshold sits this far above the noise, in dB.
const MARGIN: f32 = 12.0;

pub struct NoiseGate {
    set: Gate,
    level: f32,
    /// Estimated level of the background, in dB
    floor: f32,
    open: bool,
    hold_left: u32,
    gain: f32,
}

impl Default for NoiseGate {
    fn default() -> Self {
        Self { set: Gate::default(), level: 0.0, floor: -60.0, open: false, hold_left: 0, gain: 0.0 }
    }
}

impl Effect for NoiseGate {
    fn enabled(&self, s: &Settings) -> bool {
        s.gate.on
    }

    fn configure(&mut self, s: &Settings) {
        self.set = s.gate;
    }

    fn process(&mut self, block: &mut Block, meters: &Meters) {
        let threshold = if self.set.auto { (self.floor + MARGIN).clamp(-70.0, -25.0) } else { self.set.threshold };
        let (opens, closes) = (amplitude(threshold), amplitude(threshold - HYSTERESIS));
        let (attack, release, fall) = (smoothing(self.set.attack), smoothing(self.set.release), smoothing(20.0));
        let hold = (self.set.hold * RATE / 1000.0) as u32;

        for x in block.iter_mut() {
            self.level = x.abs().max(self.level * fall);
            if self.level > opens {
                self.open = true;
            }
            if self.level > closes {
                self.hold_left = hold;
            } else if self.hold_left > 0 {
                self.hold_left -= 1;
            } else {
                self.open = false;
            }
            let (target, speed) = if self.open { (1.0, attack) } else { (0.0, release) };
            self.gain = target + (self.gain - target) * speed;
            *x *= self.gain;
        }

        // Follows the quietest moments: down quickly, up by 3 dB per second.
        let level = db(self.level).max(SILENCE);
        let up = 3.0 * BLOCK as f32 / RATE;
        self.floor = if level < self.floor { self.floor + (level - self.floor) * 0.2 } else { self.floor + up };

        meters.gate_level.meter(level);
        meters.gate_threshold.set(threshold);
        meters.gate_open.set(self.gain);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{noise, rms_db, run, sine};
    use super::*;

    fn gate(change: impl FnOnce(&mut Gate)) -> NoiseGate {
        let mut settings = Settings::default();
        change(&mut settings.gate);
        let mut gate = NoiseGate::default();
        gate.configure(&settings);
        gate
    }

    #[test]
    fn closes_below_the_threshold_and_opens_above() {
        let manual = |g: &mut Gate| (g.auto, g.threshold) = (false, -40.0);
        assert!(rms_db(&run(&mut gate(manual), 2.0, sine(200.0, amplitude(-46.0)))) < -90.0);
        let open = rms_db(&run(&mut gate(manual), 2.0, sine(200.0, amplitude(-30.0))));
        assert!((open - -33.0).abs() < 0.1, "{open}");
    }

    #[test]
    fn hold_keeps_it_open() {
        let mut g = gate(|g| (g.auto, g.threshold, g.hold, g.release) = (false, -40.0, 200.0, 5.0));
        run(&mut g, 0.5, sine(200.0, 0.5));
        // The level needs about 90 ms to fall 40 dB, then the hold starts.
        run(&mut g, 0.2, || 0.0);
        assert!(g.gain > 0.99);
        run(&mut g, 0.2, || 0.0);
        assert!(g.gain < 0.01);
    }

    #[test]
    fn automatic_threshold_finds_the_noise() {
        let mut g = gate(|g| g.auto = true);
        assert!(rms_db(&run(&mut g, 16.0, noise(0.005))) < -90.0);
        let voice = rms_db(&run(&mut g, 1.0, sine(200.0, 0.3)));
        assert!((voice - -13.5).abs() < 0.1, "{voice}");
    }
}
