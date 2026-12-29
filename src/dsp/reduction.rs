//! Noise reduction without a model, in the frequency domain:
//! - Background learns the steady noise of each frequency and turns it down (a Wiener filter with
//!   the noise estimate of Gerkmann & Hendriks, "Unbiased MMSE-based noise power estimation", 2012).
//! - Impact holds back sudden bursts, such as key presses and mouse clicks, while no voice is there.

use super::{BLOCK, Block, Effect, Meters, RATE, amplitude, cut, power};
use crate::settings::{Reduction, Settings};
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex, num_complex::Complex32};
use std::sync::Arc;

const WINDOW: usize = 2 * BLOCK;
const BINS: usize = WINDOW / 2 + 1;
const FLOOR: f32 = 1e-9;

pub struct NoiseReduction {
    set: Reduction,
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
    scratch: Vec<Complex32>,
    window: [f32; WINDOW],
    last_input: Block,
    overlap: Block,
    bins: [Bin; BINS],
}

#[derive(Clone, Copy)]
struct Bin {
    /// Estimated noise power
    noise: f32,
    /// Smoothed probability that there's a voice
    voice: f32,
    /// Estimated voice power of the last frame
    clean: f32,
    /// The level that bursts are held to
    allowed: f32,
}

impl NoiseReduction {
    pub fn new() -> Self {
        let mut planner = RealFftPlanner::new();
        let (forward, inverse) = (planner.plan_fft_forward(WINDOW), planner.plan_fft_inverse(WINDOW));
        Self {
            set: Reduction::default(),
            scratch: vec![Complex32::default(); forward.get_scratch_len().max(inverse.get_scratch_len())],
            forward,
            inverse,
            // Applied twice (before and after), the overlapping halves add up to 1.
            window: std::array::from_fn(|i| (std::f32::consts::PI * (i as f32 + 0.5) / WINDOW as f32).sin()),
            last_input: [0.0; BLOCK],
            overlap: [0.0; BLOCK],
            bins: [Bin { noise: FLOOR, voice: 0.5, clean: 0.0, allowed: FLOOR }; BINS],
        }
    }

    fn filter(&mut self, spectrum: &mut [Complex32; BINS]) {
        const BIN_HZ: f32 = RATE / WINDOW as f32;
        let total: f32 = spectrum.iter().map(|x| x.norm_sqr()).sum();
        let low: f32 = spectrum[(100.0 / BIN_HZ) as usize..(1000.0 / BIN_HZ) as usize].iter().map(|x| x.norm_sqr()).sum();
        let voiced = low > total * 0.5;
        let least = amplitude(-self.set.background);
        // Bursts may grow by this much per frame: 12 dB at 0 %, 2 dB at 100 %.
        let growth = 10f32.powf((12.0 - self.set.impact * 0.1) / 10.0);

        for (x, bin) in spectrum.iter_mut().zip(&mut self.bins) {
            let power = x.norm_sqr();
            let mut gain = 1.0;

            // Learn the noise even while Background is off, so it works at once when switched on.
            const VOICE_SNR: f32 = 31.6; // 15 dB
            let ratio = power / bin.noise;
            let mut voice = 1.0 / (1.0 + (1.0 + VOICE_SNR) * (-ratio * VOICE_SNR / (1.0 + VOICE_SNR)).exp());
            bin.voice = 0.9 * bin.voice + 0.1 * voice;
            if bin.voice > 0.99 {
                voice = voice.min(0.99);
            }
            bin.noise = (0.8 * bin.noise + 0.2 * (voice * bin.noise + (1.0 - voice) * power)).max(FLOOR);

            if self.set.background_on {
                let ratio = power / bin.noise;
                let snr = 0.97 * bin.clean / bin.noise + 0.03 * (ratio - 1.0).max(0.0);
                let wiener = snr / (1.0 + snr);
                bin.clean = wiener * wiener * power;
                gain = wiener.max(least);
            }
            if self.set.impact_on {
                bin.allowed = if voiced { power } else { power.min((bin.allowed * growth).max(bin.noise)) };
                gain *= (bin.allowed / power.max(FLOOR)).sqrt().min(1.0);
                bin.allowed = bin.allowed.max(FLOOR);
            }
            *x *= gain;
        }
    }
}

impl Effect for NoiseReduction {
    fn enabled(&self, s: &Settings) -> bool {
        s.reduction.background_on || s.reduction.impact_on
    }

    fn configure(&mut self, s: &Settings) {
        self.set = s.reduction;
    }

    fn process(&mut self, block: &mut Block, meters: &Meters) {
        let before = power(block);
        let mut time = [0.0; WINDOW];
        time[..BLOCK].copy_from_slice(&self.last_input);
        time[BLOCK..].copy_from_slice(block);
        self.last_input = *block;
        time.iter_mut().zip(&self.window).for_each(|(x, w)| *x *= w);

        let mut spectrum = [Complex32::default(); BINS];
        self.forward.process_with_scratch(&mut time, &mut spectrum, &mut self.scratch).unwrap();
        self.filter(&mut spectrum);
        // The inverse transform wants these two exactly real.
        spectrum[0].im = 0.0;
        spectrum[BINS - 1].im = 0.0;
        self.inverse.process_with_scratch(&mut spectrum, &mut time, &mut self.scratch).unwrap();

        time.iter_mut().zip(&self.window).for_each(|(x, w)| *x *= w / WINDOW as f32);
        for i in 0..BLOCK {
            block[i] = self.overlap[i] + time[i];
            self.overlap[i] = time[BLOCK + i];
        }
        meters.reduction_cut.set(meters.reduction_cut.get() * 0.85 + cut(before, power(block)) * 0.15);
    }

    fn latency(&self) -> usize {
        BLOCK
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{noise, rms_db, run, sine};
    use super::*;

    fn with(change: impl FnOnce(&mut Reduction)) -> NoiseReduction {
        let mut settings = Settings::default();
        change(&mut settings.reduction);
        let mut effect = NoiseReduction::new();
        effect.configure(&settings);
        effect
    }

    #[test]
    fn background_turns_steady_noise_down_but_not_a_voice() {
        let mut effect = with(|r| (r.background_on, r.background) = (true, 20.0));
        let left = rms_db(&run(&mut effect, 6.0, noise(0.01)));
        assert!((-61.0..-54.0).contains(&left), "{left}"); // from -40 dB

        // Bursts of a tone with pauses, as syllables, over the same noise. Measured in the bursts.
        let (mut tone, mut hiss, mut n) = (sine(300.0, 0.3), noise(0.01), 0);
        let out = run(&mut effect, 4.0, || {
            n += 1;
            hiss() + if n / 9600 % 2 == 0 { tone() } else { 0.0 }
        });
        let loudest = out.chunks(BLOCK).map(rms_db).fold(f32::MIN, f32::max);
        assert!((loudest - -13.5).abs() < 1.0, "{loudest}");
    }

    #[test]
    fn impact_holds_back_clicks_but_not_a_voice() {
        let clicks = || {
            let (mut burst, mut hiss, mut n) = (noise(0.3), noise(0.001), 0);
            move || {
                n += 1;
                // 5 ms of noise twice a second, without the lows that a voice has
                hiss() + if n % 24000 < 240 { burst() } else { 0.0 }
            }
        };
        let loud = |out: Vec<f32>| rms_db(&out);
        let open = loud(run(&mut with(|r| (r.impact_on, r.impact) = (false, 0.0)), 4.0, clicks()));
        let held = loud(run(&mut with(|r| (r.impact_on, r.impact) = (true, 100.0)), 4.0, clicks()));
        assert!(held < open - 20.0, "{open} {held}");

        let voice = rms_db(&run(&mut with(|r| (r.impact_on, r.impact) = (true, 100.0)), 2.0, sine(300.0, 0.3)));
        assert!((voice - -13.5).abs() < 0.2, "{voice}");
    }
}
