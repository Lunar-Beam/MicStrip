//! AI noise cancellation, with three models. DeepFilterNet3 takes the noise out of the voice, and
//! sometimes the voice too: it takes a held vowel for a hum. RNNoise lets more noise through but knows
//! a held vowel, so it fills in where the other one drops a voice in the middle. Some sounds pass for a
//! while after somebody spoke, so all of it is only heard while there's a voice (see `level.rs`).

use super::{BLOCK, Block, Effect, Meters, amplitude, cut, power};
use crate::settings::Settings;
use deep_filter_rt::tract::DfTract;
use ndarray::{ArrayView2, ArrayViewMut2};
use nnnoiseless::DenoiseState;
use std::collections::VecDeque;

// Measured with typing, clicks, claps, breaths and squeaks between words: these numbers block all
// of them and cost 1 to 2 % of the voice, at the edges of words.
const OPENS: f32 = 0.7;
const STAYS: f32 = 0.2;
/// 200 ms
const HOLD: u32 = 20;
/// RNNoise is sure that it hears a voice. It's just as sure about some beeps and fans, so this only
/// keeps a voice going that the others heard begin.
const SURE: f32 = 0.85;
/// How many blocks RNNoise is ahead of the other model: 10 ms late instead of 30.
const AHEAD: usize = 2;

pub struct Denoise {
    model: DfTract,
    second: Box<DenoiseState<'static>>,
    /// What the second model made of the last blocks, and whether it was sure of a voice
    ahead: VecDeque<(Block, bool)>,
    /// How much is taken from the second model, 0 to 1
    fill: f32,
    /// Counts down since both models heard a voice
    both: u32,
    /// The input, as far back as the model is late
    late: VecDeque<Block>,
    /// How much of the noise is left in
    leave: f32,
    hold: u32,
    gain: f32,
}

impl Denoise {
    pub fn new() -> Self {
        let model = DfTract::default();
        assert_eq!((model.sr, model.hop_size, model.delay() % BLOCK), (super::RATE as usize, BLOCK, 0));
        let late = VecDeque::from(vec![[0.0; BLOCK]; model.delay() / BLOCK]);
        let ahead = VecDeque::from(vec![([0.0; BLOCK], false); AHEAD]);
        Self { model, second: DenoiseState::new(), ahead, fill: 0.0, both: 0, late, leave: 0.0, hold: 0, gain: 0.0 }
    }

    /// Takes the voice from the second model where the first one dropped it.
    fn fill_in(&mut self, block: &mut Block, second: &Block, sure: bool) {
        // 6 dB
        let dropped = power(block) < power(second) / 4.0;
        if !sure {
            self.both = self.both.saturating_sub(1);
        } else if !dropped && power(second) > 1e-6 {
            self.both = HOLD;
        }
        let before = self.fill;
        self.fill = if sure && dropped && self.both > 0 { (before + 0.5).min(1.0) } else { (before - 0.1).max(0.0) };
        for (i, (x, second)) in block.iter_mut().zip(second).enumerate() {
            let fill = before + (self.fill - before) * i as f32 / BLOCK as f32;
            *x += (second - *x) * fill;
        }
    }
}

impl Effect for Denoise {
    fn enabled(&self, s: &Settings) -> bool {
        s.ai.on
    }

    fn configure(&mut self, s: &Settings) {
        // Up to -50 dB on the way, and nothing at all at the very end.
        self.leave = if s.ai.strength >= 100.0 { 0.0 } else { amplitude(s.ai.strength * -0.5) };
    }

    fn process(&mut self, block: &mut Block, meters: &Meters) {
        let noisy = *block;
        self.late.push_back(noisy);
        let late = self.late.pop_front().unwrap();

        let shape = (1, BLOCK);
        let input = ArrayView2::from_shape(shape, &noisy).unwrap();
        let output = ArrayViewMut2::from_shape(shape, &mut block[..]).unwrap();
        if self.model.process(input, output).is_err() {
            *block = late;
        }

        let mut second = [0.0; BLOCK];
        let sure = self.second.process_frame(&mut second, &noisy.map(|x| x * 32768.0)) > SURE;
        self.ahead.push_back((second.map(|x| x / 32768.0), sure));
        let (second, was_sure) = self.ahead.pop_front().unwrap();
        self.fill_in(block, &second, was_sure);

        // The audio is 30 ms late, the voice detection isn't. So this opens before a word begins.
        let likely = meters.voice.get();
        if likely > OPENS || (self.hold > 0 && (likely > STAYS || sure)) {
            self.hold = HOLD;
        } else {
            self.hold = self.hold.saturating_sub(1);
        }
        let before = self.gain;
        self.gain = if self.hold > 0 { 1.0 } else { (self.gain - 0.2).max(0.0) };
        for (i, (x, late)) in block.iter_mut().zip(&late).enumerate() {
            let gain = before + (self.gain - before) * i as f32 / BLOCK as f32;
            *x = *x * gain * (1.0 - self.leave) + late * self.leave;
        }

        let now = cut(power(&late), power(block));
        meters.ai_cut.set(meters.ai_cut.get() * 0.85 + now * 0.15);
    }

    fn latency(&self) -> usize {
        self.model.delay()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{noise, rms_db, run};
    use super::*;

    #[test]
    fn removes_noise_as_far_as_the_strength_allows() {
        let mut effect = Denoise::new();
        let mut settings = Settings::default();
        settings.ai.strength = 100.0;
        effect.configure(&settings);
        let full = rms_db(&run(&mut effect, 3.0, noise(0.02)));
        settings.ai.strength = 20.0;
        effect.configure(&settings);
        let light = rms_db(&run(&mut effect, 3.0, noise(0.02)));
        // The noise is at -34 dB. 20 % allows 10 dB.
        assert!(full < -60.0, "{full}");
        assert!((-46.0..-42.0).contains(&light), "{light}");
    }

    /// "beeeaaan": the first model alone takes 40 dB off after a while, and Earshot has its doubts.
    #[test]
    fn a_held_vowel_stays() {
        let mut settings = Settings::default();
        settings.ai.strength = 100.0;
        let mut effect = Denoise::new();
        effect.configure(&settings);
        let meters = Meters::default();
        let mut talking = super::super::level::tests::holding(-12.0, 1.625);
        for i in 0..600 {
            meters.voice.set(if i < 170 { 0.9 } else { 0.1 });
            let block: Block = std::array::from_fn(|_| talking());
            let mut out = block;
            effect.process(&mut out, &meters);
            if i > 170 {
                let lost = rms_db(&block) - rms_db(&out);
                assert!(lost < 10.0, "{lost} dB lost after {} ms", i * 10);
            }
        }
    }

    #[test]
    fn only_a_voice_gets_through() {
        let mut settings = Settings::default();
        settings.ai.strength = 100.0;
        let heard = |likely: f32| {
            let mut effect = Denoise::new();
            effect.configure(&settings);
            let meters = Meters::default();
            meters.voice.set(likely);
            let mut talking = super::super::level::tests::voice(-12.0);
            let mut out = Vec::new();
            for _ in 0..200 {
                let mut block: Block = std::array::from_fn(|_| talking());
                effect.process(&mut block, &meters);
                out.extend(block);
            }
            rms_db(&out[48_000..])
        };
        assert!(heard(0.9) > -45.0, "{}", heard(0.9));
        assert!(heard(0.1) < -99.0, "{}", heard(0.1));
    }
}
