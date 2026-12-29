//! Mic level: brings a quiet microphone to the level that everything after it expects. The noise
//! model takes a very quiet voice for noise and would mute it.
//!
//! Automatic mode learns from the voice alone, which a small model (Earshot) recognizes. So the
//! level holds still in pauses and noise is never turned up.

use super::{BLOCK, Block, Meters, RATE, SILENCE, amplitude, db, peak, resample::Resampler};
use crate::settings::Mic;
use earshot::{Detector, FRAME_SIZE, SAMPLE_RATE};

/// Where the peaks of a normal voice end up, in dB. Leaves room for EQ boosts.
const TARGET: f32 = -15.0;
pub const LEAST: f32 = -20.0;
pub const MOST: f32 = 40.0;
/// How long a new microphone is listened to before it counts as known, in seconds of voice.
const KNOWN: f32 = 2.0;
/// Voices this far below the learned one are somebody else's, or a TV, in dB.
const NEAR: f32 = 20.0;

pub struct Level {
    set: Mic,
    /// dB
    gain: f32,
    /// The peaks of the voice before the gain, in dB. `SILENCE` until one was heard.
    voice: f32,
    /// How much of the voice was heard, in seconds, up to `KNOWN`
    heard: f32,
    detector: Detector,
    down: Resampler,
    frame: Vec<f32>,
    /// How likely it is that somebody speaks, 0 to 1
    likely: f32,
}

const STEP: f64 = RATE as f64 / SAMPLE_RATE as f64;

impl Level {
    pub fn new() -> Self {
        Self {
            set: Mic { auto: true, gain: 0.0 },
            gain: 0.0,
            voice: SILENCE,
            heard: 0.0,
            detector: Detector::default(),
            down: Resampler::new(STEP),
            frame: Vec::with_capacity(FRAME_SIZE),
            likely: 0.0,
        }
    }

    /// A microphone was opened. `learned` is the gain that was right for it last time.
    pub fn start(&mut self, learned: Option<f32>) {
        self.gain = learned.unwrap_or(0.0);
        self.voice = learned.map_or(SILENCE, |gain| TARGET - gain);
        self.heard = if learned.is_some() { KNOWN } else { 0.0 };
    }

    pub fn configure(&mut self, set: Mic) {
        if set.auto && !self.set.auto {
            (self.voice, self.heard) = (SILENCE, 0.0); // learn again
        }
        self.set = set;
    }

    pub fn process(&mut self, block: &mut Block, meters: &Meters) {
        const SECONDS: f32 = BLOCK as f32 / RATE;
        let before = self.gain;
        self.listen(block);
        if !self.set.auto {
            self.gain = self.set.gain;
        } else if self.likely > 0.6 {
            let level = db(peak(block));
            // Follows the louder parts of the voice. A shout must not count for more than all the
            // talking before it, and after a lot of shouting it has to find the way back.
            if level > self.voice {
                self.voice = if self.heard < KNOWN { level } else { level.min(self.voice + 6.0 * SECONDS) };
            } else {
                self.voice -= if level > self.voice - NEAR { 1.0 } else { 0.5 } * SECONDS;
            }
            self.heard = (self.heard + SECONDS).min(KNOWN);
            // Down faster than up, loud is worse than quiet. A new microphone gets there within a second.
            let wanted = (TARGET - self.voice).clamp(LEAST, MOST);
            let up = (3.0 * (wanted - self.gain)).max(12.0);
            self.gain += (wanted - self.gain).clamp(-30.0 * SECONDS, up * SECONDS);
        }
        let (from, to) = (amplitude(before), amplitude(self.gain));
        for (i, x) in block.iter_mut().enumerate() {
            *x *= from + (to - from) * i as f32 / BLOCK as f32;
        }
        meters.voice.set(self.likely);
        meters.mic_gain.set(self.gain);
    }

    fn listen(&mut self, block: &Block) {
        let gain = amplitude(self.gain);
        let mut input = block.iter().map(|x| x * gain);
        while let Some(x) = self.down.next(STEP, || input.next()) {
            self.frame.push(x.clamp(-1.0, 1.0));
            if self.frame.len() == FRAME_SIZE {
                self.likely = self.detector.predict(&self.frame[..]).as_f32();
                self.frame.clear();
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::super::tests::{noise, rms_db};
    use super::*;

    /// Something with the pitch, overtones and syllables of a voice, at about this peak level.
    pub fn voice(peak: f32) -> impl FnMut() -> f32 {
        holding(peak, f32::INFINITY)
    }

    /// The same, but after this many seconds it holds the vowel it's at.
    pub fn holding(peak: f32, from: f32) -> impl FnMut() -> f32 {
        let mut n = 0u64;
        let mut phase = 0.0f32;
        move || {
            let t = n as f32 / RATE;
            n += 1;
            let pitch = 120.0 + 25.0 * (t * 2.3).sin() + 10.0 * (t * 7.1).sin();
            phase = (phase + pitch / RATE).fract();
            // Two formants that move, as between vowels
            let t = t.min(from);
            let (f1, f2) = (500.0 + 200.0 * (t * 5.0).sin(), 1500.0 + 500.0 * (t * 3.7).cos());
            let sum: f32 = (1..30)
                .map(|k| {
                    let f = k as f32 * pitch;
                    let near = |center: f32, width: f32| 1.0 / (1.0 + ((f - center) / width).powi(2));
                    (near(f1, 90.0) + 0.6 * near(f2, 130.0) + 0.02) * (std::f32::consts::TAU * phase * k as f32).sin()
                })
                .sum();
            let syllable = (std::f32::consts::TAU * 2.0 * t).sin().max(0.0).sqrt();
            sum * syllable * amplitude(peak) * 0.35
        }
    }

    fn run(level: &mut Level, seconds: f32, mut signal: impl FnMut() -> f32) -> Vec<f32> {
        let meters = Meters::default();
        let mut out = Vec::new();
        for _ in 0..(seconds * RATE) as usize / BLOCK {
            let mut block: Block = std::array::from_fn(|_| signal());
            level.process(&mut block, &meters);
            out.extend(block);
        }
        out
    }

    #[test]
    fn brings_quiet_and_loud_voices_to_the_same_level_but_never_noise() {
        for start in [-42.0, -25.0, -3.0] {
            let mut level = Level::new();
            level.start(None);
            let mut talking = voice(start);
            run(&mut level, 12.0, &mut talking);
            let out = run(&mut level, 2.0, &mut talking);
            let after = db(peak(&out));
            assert!((after - TARGET).abs() < 4.0, "a voice at {start} dB ends up at {after} dB");

            // Noise and silence leave it alone, a much quieter voice nearly.
            let learned = level.gain;
            run(&mut level, 10.0, noise(0.002));
            run(&mut level, 5.0, || 0.0);
            run(&mut level, 10.0, voice(start - 30.0));
            assert!((level.gain - learned).abs() < 3.0, "{learned} dB became {} dB", level.gain);
        }
    }

    #[test]
    fn shouting_does_not_leave_the_voice_quiet() {
        let mut level = Level::new();
        level.start(None);
        run(&mut level, 12.0, voice(-42.0));
        let learned = level.gain;
        for (shouting, talking) in [(1.5, 12.0), (20.0, 100.0)] {
            run(&mut level, shouting, voice(-14.0));
            run(&mut level, talking, voice(-42.0));
            assert!((level.gain - learned).abs() < 4.0, "{learned} dB became {} dB after {shouting} s", level.gain);
        }
    }

    #[test]
    fn manual_gain_is_exact() {
        let mut level = Level::new();
        level.configure(Mic { auto: false, gain: 12.0 });
        let out = run(&mut level, 1.0, super::super::tests::sine(500.0, 0.01));
        assert!((rms_db(&out[4800..]) - (-43.01 + 12.0)).abs() < 0.05);
    }
}
