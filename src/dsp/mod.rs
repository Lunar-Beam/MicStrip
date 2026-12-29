//! The signal path. Each effect is one file and one `Effect`; `Chain::new` sets the order.

mod compressor;
mod denoise;
pub mod echo;
pub mod eq;
mod gate;
mod level;
mod reduction;
pub mod resample;
mod warmth;

use crate::settings::{BANDS, Mic, Settings};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

pub use compressor::curve as compressor_curve;
pub use level::{LEAST, MOST};

/// All effects run at 48 kHz.
pub const RATE: f32 = 48_000.0;
/// 10 ms, the frame of the noise cancellation model.
pub const BLOCK: usize = 480;
pub type Block = [f32; BLOCK];

/// The quietest level the meters know, in dB.
pub const SILENCE: f32 = -100.0;

pub trait Effect: Send {
    fn enabled(&self, settings: &Settings) -> bool;
    /// Called on the audio thread when a setting changed.
    fn configure(&mut self, settings: &Settings);
    fn process(&mut self, block: &mut Block, meters: &Meters);
    /// The delay it adds, in samples.
    fn latency(&self) -> usize {
        0
    }
}

/// One number the audio thread writes and the interface reads.
#[derive(Default)]
pub struct Value(AtomicU32);

impl Value {
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed);
    }
    /// Jumps up at once and falls by 40 dB per second.
    fn meter(&self, db: f32) {
        self.set(db.max(self.get() - 0.4).max(SILENCE));
    }
}

pub const SCOPE: usize = 2048;

pub struct Meters {
    /// How likely it is that somebody speaks right now, 0 to 1
    pub voice: Value,
    /// The gain that the mic level is at, in dB
    pub mic_gain: Value,
    /// Peak levels in dB. The input is measured after the mic gain.
    pub input: Value,
    pub output: Value,
    /// How much each effect turns the signal down right now, in dB
    pub ai_cut: Value,
    pub reduction_cut: Value,
    pub compressor_cut: Value,
    /// The level that goes into the compressor, in dB
    pub compressor_level: Value,
    pub gate_level: Value,
    pub gate_threshold: Value,
    /// 0 closed, 1 open
    pub gate_open: Value,
    /// How much more than usual there is where each EQ band works, 0 to 1. For the dynamic ones.
    pub eq_loud: [Value; BANDS],
    /// The delay of the effects that are on, in ms
    pub latency: Value,
    /// The share of real time the effects take, 0 to 1
    pub load: Value,
    /// The latest output samples, for the spectrum
    scope: [Value; SCOPE],
    scope_at: AtomicUsize,
}

impl Default for Meters {
    fn default() -> Self {
        let v = Value::default;
        let meters = Self {
            voice: v(),
            mic_gain: v(),
            input: v(),
            output: v(),
            ai_cut: v(),
            reduction_cut: v(),
            compressor_cut: v(),
            compressor_level: v(),
            gate_level: v(),
            gate_threshold: v(),
            gate_open: v(),
            eq_loud: std::array::from_fn(|_| v()),
            latency: v(),
            load: v(),
            scope: std::array::from_fn(|_| v()),
            scope_at: AtomicUsize::new(0),
        };
        meters.silence();
        meters
    }
}

impl Meters {
    /// For when no audio comes in, so nothing stays frozen at its last value.
    pub fn silence(&self) {
        for level in [&self.input, &self.output, &self.gate_level, &self.gate_threshold, &self.compressor_level] {
            level.set(SILENCE);
        }
        for value in [&self.ai_cut, &self.reduction_cut, &self.compressor_cut, &self.gate_open, &self.load]
            .into_iter()
            .chain(&self.eq_loud)
            .chain(&self.scope)
        {
            value.set(0.0);
        }
    }

    /// The latest output samples, oldest first.
    pub fn scope(&self) -> impl Iterator<Item = f32> + '_ {
        let at = self.scope_at.load(Relaxed);
        (0..SCOPE).map(move |i| self.scope[(at + i) % SCOPE].get())
    }
}

struct Stage {
    effect: Box<dyn Effect>,
    on: bool,
    was_on: bool,
}

pub struct Chain {
    pub level: level::Level,
    stages: Vec<Stage>,
    limiter: compressor::Limiter,
}

impl Chain {
    pub fn new() -> Self {
        let effects: [Box<dyn Effect>; 6] = [
            Box::new(denoise::Denoise::new()),
            Box::new(reduction::NoiseReduction::new()),
            Box::new(gate::NoiseGate::default()),
            Box::new(compressor::Comp::default()),
            // After the compressor, which would undo a part of what the EQ does.
            Box::new(eq::Equalizer::new()),
            Box::new(warmth::Warmth::default()),
        ];
        Self {
            stages: effects.into_iter().map(|effect| Stage { effect, on: false, was_on: false }).collect(),
            level: level::Level::new(),
            limiter: compressor::Limiter::default(),
        }
    }

    pub fn configure(&mut self, mic: Mic, settings: &Settings, meters: &Meters) {
        self.level.configure(mic);
        for s in &mut self.stages {
            s.on = s.effect.enabled(settings);
            s.effect.configure(settings);
        }
        let samples: usize = self.stages.iter().filter(|s| s.on).map(|s| s.effect.latency()).sum();
        meters.latency.set(samples as f32 / RATE * 1000.0);
    }

    pub fn process(&mut self, block: &mut Block, meters: &Meters) {
        // One bad sample from a driver would stay in the filters forever.
        block.iter_mut().filter(|x| !x.is_finite()).for_each(|x| *x = 0.0);
        self.level.process(block, meters);
        meters.input.meter(db(peak(block)));

        for s in &mut self.stages {
            if !s.on && !s.was_on {
                continue;
            }
            let dry = *block;
            s.effect.process(block, meters);
            if s.on != s.was_on {
                // Fade over this block, so switching an effect doesn't click.
                for (i, (wet, dry)) in block.iter_mut().zip(dry).enumerate() {
                    let t = i as f32 / BLOCK as f32;
                    let t = if s.on { t } else { 1.0 - t };
                    *wet = dry + (*wet - dry) * t;
                }
                s.was_on = s.on;
            }
        }

        self.limiter.process(block);

        meters.output.meter(db(peak(block)));
        let at = meters.scope_at.load(Relaxed);
        for (i, x) in block.iter().enumerate() {
            meters.scope[(at + i) % SCOPE].set(*x);
        }
        meters.scope_at.store((at + BLOCK) % SCOPE, Relaxed);
    }
}

pub fn db(amplitude: f32) -> f32 {
    20.0 * amplitude.max(1e-5).log10()
}

pub fn amplitude(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

fn peak(block: &[f32]) -> f32 {
    block.iter().fold(0.0, |m, x| m.max(x.abs()))
}

fn power(block: &[f32]) -> f32 {
    block.iter().map(|x| x * x).sum::<f32>() / block.len() as f32
}

/// How much quieter `after` is than `before`, in dB. 0 when there's nothing to hear.
fn cut(before: f32, after: f32) -> f32 {
    if before < 1e-8 { 0.0 } else { (10.0 * (before / after.max(1e-10)).log10()).clamp(0.0, 60.0) }
}

/// The per-sample factor of a smoother that covers 63 % of a step in `ms`.
fn smoothing(ms: f32) -> f32 {
    if ms <= 0.0 { 0.0 } else { (-1000.0 / (ms * RATE)).exp() }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::settings::Preset;

    /// White noise at about this RMS level, the same on every run.
    pub fn noise(rms: f32) -> impl FnMut() -> f32 {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed as f64 / u64::MAX as f64 * 2.0 - 1.0) as f32 * rms * 1.732
        }
    }

    pub fn sine(freq: f32, amplitude: f32) -> impl FnMut() -> f32 {
        let mut n = 0u64;
        move || {
            n += 1;
            (std::f64::consts::TAU * freq as f64 * n as f64 / RATE as f64).sin() as f32 * amplitude
        }
    }

    /// Runs an effect over `seconds` of a signal and gives the output of the last quarter.
    pub fn run(effect: &mut dyn Effect, seconds: f32, mut signal: impl FnMut() -> f32) -> Vec<f32> {
        let meters = Meters::default();
        let blocks = (seconds * RATE) as usize / BLOCK;
        let mut out = Vec::new();
        for i in 0..blocks {
            let mut block: Block = std::array::from_fn(|_| signal());
            effect.process(&mut block, &meters);
            if i >= blocks * 3 / 4 {
                out.extend(block);
            }
        }
        out
    }

    pub fn rms_db(signal: &[f32]) -> f32 {
        10.0 * power(signal).max(1e-10).log10()
    }

    #[test]
    fn chain_never_exceeds_full_scale_and_survives_bad_input() {
        let meters = Meters::default();
        let mut chain = Chain::new();
        let mut hot = noise(0.5);
        for (_, mut settings) in Settings::built_in() {
            settings.ai.on = false; // tested on its own, slow without optimisation
            settings.compressor.makeup = 24.0;
            chain.configure(Mic::default(), &settings, &meters);
            for i in 0..50 {
                let mut block: Block = std::array::from_fn(|_| hot());
                if i == 10 {
                    block[7] = f32::NAN;
                    block[8] = f32::INFINITY;
                }
                chain.process(&mut block, &meters);
                assert!(block.iter().all(|x| x.abs() <= 1.0), "{}", peak(&block));
            }
        }
    }

    #[test]
    fn everything_off_leaves_the_signal_alone() {
        let meters = Meters::default();
        let mut chain = Chain::new();
        let off = Settings::built_in().iter().find(|p| p.0 == "Untouched").unwrap().1;
        chain.configure(Mic::default(), &off, &meters);
        let mut signal = sine(440.0, 0.5);
        for _ in 0..20 {
            let input: Block = std::array::from_fn(|_| signal());
            let mut block = input;
            chain.process(&mut block, &meters);
            assert!(block == input);
        }
        assert_eq!(meters.latency.get(), 0.0);
    }

    #[test]
    fn eq_changes_arrive_in_full_even_with_the_compressor_on() {
        let level = |gain: f32, compressor: bool| {
            let (meters, mut chain) = (Meters::default(), Chain::new());
            let mut settings = Settings::default();
            (settings.ai.on, settings.gate.on, settings.compressor.on) = (false, false, compressor);
            settings.eq.bands[5].gain = gain;
            chain.configure(Mic::default(), &settings, &meters);
            let mut signal = sine(1000.0, 0.15);
            let mut out = Vec::new();
            for _ in 0..100 {
                let mut block: Block = std::array::from_fn(|_| signal());
                chain.process(&mut block, &meters);
                out.extend(block);
            }
            rms_db(&out[24_000..])
        };
        for compressor in [false, true] {
            for gain in [-12.0, 12.0] {
                let change = level(gain, compressor) - level(0.0, compressor);
                assert!((change - gain).abs() < 0.2, "set to {gain} dB, heard {change} dB, compressor {compressor}");
            }
        }
    }

    /// Runs a recording through the chain with a preset file, to listen to a change:
    /// `MICSTRIP_IN=in.f32 MICSTRIP_OUT=out.f32 MICSTRIP_PRESET=preset.json cargo test --release render -- --ignored`
    /// The recordings are raw 48 kHz mono 32-bit floats.
    #[test]
    #[ignore]
    fn render() {
        let var = |name| std::env::var(name).unwrap();
        let input: Vec<f32> =
            std::fs::read(var("MICSTRIP_IN")).unwrap().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let settings: Settings = serde_json::from_str(&std::fs::read_to_string(var("MICSTRIP_PRESET")).unwrap()).unwrap();
        let (meters, mut chain) = (Meters::default(), Chain::new());
        chain.configure(Mic { auto: true, gain: 0.0 }, &settings, &meters);
        let start = std::time::Instant::now();
        let mut out = Vec::new();
        for chunk in input.as_chunks::<BLOCK>().0 {
            let mut block = *chunk;
            chain.process(&mut block, &meters);
            out.extend(block.iter().flat_map(|x| x.to_le_bytes()));
        }
        let real = input.len() as f32 / RATE;
        println!("{real:.1} s of audio took {:.3} s, delay {} ms", start.elapsed().as_secs_f32(), meters.latency.get());
        std::fs::write(var("MICSTRIP_OUT"), out).unwrap();
    }
}
