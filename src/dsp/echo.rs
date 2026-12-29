//! Takes what the speakers play out of the microphone. It learns how each speaker sounds there, with the
//! echo of the room, and subtracts exactly that. The voice stays whole, also while the speakers play.
//!
//! A Kalman filter for each frequency (Enzner & Vary, "Frequency-domain adaptive Kalman filter for acoustic
//! echo control", 2006), split into parts of one block (Kuech et al., 2014). It knows how unsure it still is,
//! so it learns fast at first, and hardly at all while a voice covers the speakers.

use super::{BLOCK, Block};
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex, num_complex::Complex32};
use std::sync::Arc;

const WINDOW: usize = 2 * BLOCK;
const BINS: usize = WINDOW / 2 + 1;
/// How long an echo can last: 200 ms
const PARTS: usize = 20;
/// How much of what it knows stays valid after each block. People and microphones move.
const STEADY: f32 = 0.996;
const FLOOR: f32 = 1e-6;

type Spectrum = [Complex32; BINS];

/// 10 ms of the way from a speaker to the microphone
#[derive(Clone)]
struct Part {
    way: Spectrum,
    /// How wrong `way` may be, as a power
    doubt: [f32; BINS],
}

struct Speaker {
    last: Block,
    /// The latest blocks, newest first
    played: Vec<Spectrum>,
    parts: Vec<Part>,
}

pub struct Echo {
    fourier: Fourier,
    speakers: [Speaker; 2],
    /// What isn't from the speakers, as a power
    near: [f32; BINS],
    /// For how many blocks the speakers were silent
    silent: usize,
    /// The echo as it was found lately, and how wrong it may have been. Both are powers.
    found: [f32; BINS],
    unsure: [f32; BINS],
}

impl Echo {
    pub fn new() -> Self {
        // An echo fades. The first parts may be the delay of the devices.
        let doubt = |part: usize| 0.01 * 10f32.powf(-0.2 * part.saturating_sub(4) as f32);
        let speaker = || Speaker {
            last: [0.0; BLOCK],
            played: vec![[Complex32::ZERO; BINS]; PARTS],
            parts: (0..PARTS).map(|part| Part { way: [Complex32::ZERO; BINS], doubt: [doubt(part); BINS] }).collect(),
        };
        Self {
            fourier: Fourier::new(),
            speakers: [speaker(), speaker()],
            near: [FLOOR; BINS],
            silent: PARTS,
            found: [0.0; BINS],
            unsure: [FLOOR; BINS],
        }
    }

    /// `played` is what the left and the right speaker played around the time of `block`, or a little before.
    pub fn remove(&mut self, block: &mut Block, played: &[Block; 2]) {
        // One bad sample from a driver would stay in here forever.
        if !block.iter().chain(played.as_flattened()).all(|x| x.is_finite()) {
            return;
        }
        // Nothing to remove or to learn, once the last echo has faded
        self.silent = if played.as_flattened().iter().all(|x| *x == 0.0) { self.silent + 1 } else { 0 };
        if self.silent > PARTS + 1 {
            return;
        }
        let mut echo = [Complex32::ZERO; BINS];
        for (speaker, new) in self.speakers.iter_mut().zip(played) {
            let mut time = join(&speaker.last, new);
            speaker.last = *new;
            speaker.played.rotate_right(1);
            self.fourier.forward(&mut time, &mut speaker.played[0]);
            for (played, part) in speaker.played.iter().zip(&speaker.parts) {
                for ((echo, x), way) in echo.iter_mut().zip(played.iter()).zip(&part.way) {
                    *echo += x * way;
                }
            }
        }
        let mut unsure = [0.0; BINS];
        for speaker in &mut self.speakers {
            for (played, part) in speaker.played.iter().zip(&mut speaker.parts) {
                for (k, unsure) in unsure.iter_mut().enumerate() {
                    part.doubt[k] = STEADY * part.doubt[k] + (1.0 - STEADY) * part.way[k].norm_sqr();
                    *unsure += played[k].norm_sqr() * part.doubt[k];
                }
            }
        }

        // Learn from all of it, but subtract only what is certain. Else it would add echoes that aren't there,
        // for example with headphones.
        let mut certain = echo;
        for (k, certain) in certain.iter_mut().enumerate() {
            self.found[k] = 0.7 * self.found[k] + 0.3 * echo[k].norm_sqr();
            self.unsure[k] = 0.7 * self.unsure[k] + 0.3 * unsure[k];
            *certain *= (1.0 - 0.5 * self.unsure[k] / self.found[k].max(FLOOR * FLOOR)).max(0.0);
        }
        let mut left = *block;
        let subtract = |block: &mut Block, echo: [f32; WINDOW]| block.iter_mut().zip(&echo[BLOCK..]).for_each(|(x, echo)| *x -= echo);
        subtract(&mut left, self.fourier.back(&mut echo));
        subtract(block, self.fourier.back(&mut certain));
        self.learn(&left, unsure);
    }

    /// `left` is the voice, and what the filter doesn't know yet.
    fn learn(&mut self, left: &Block, mut unsure: [f32; BINS]) {
        let mut spectrum = [Complex32::ZERO; BINS];
        self.fourier.forward(&mut join(&[0.0; BLOCK], left), &mut spectrum);
        let left = spectrum;
        for (k, unsure) in unsure.iter_mut().enumerate() {
            self.near[k] = 0.8 * self.near[k] + 0.2 * left[k].norm_sqr();
            // The start of a word has to count at once.
            let around = &left[k.saturating_sub(2)..(k + 3).min(BINS)];
            let now = around.iter().map(|x| x.norm_sqr()).sum::<f32>() / around.len() as f32;
            *unsure += 2.0 * self.near[k].max(now) + FLOOR;
        }
        for speaker in &mut self.speakers {
            for (played, part) in speaker.played.iter().zip(&mut speaker.parts) {
                let mut change = [Complex32::ZERO; BINS];
                for k in 0..BINS {
                    let trust = part.doubt[k] / unsure[k];
                    change[k] = played[k].conj() * left[k] * trust;
                    part.doubt[k] *= 1.0 - 0.5 * trust * played[k].norm_sqr();
                }
                // Each part covers one block. The rest would wrap around.
                let mut time = self.fourier.back(&mut change);
                time[BLOCK..].fill(0.0);
                self.fourier.forward(&mut time, &mut change);
                part.way.iter_mut().zip(&change).for_each(|(way, change)| *way += change);
            }
        }
    }
}

fn join(first: &Block, second: &Block) -> [f32; WINDOW] {
    std::array::from_fn(|i| if i < BLOCK { first[i] } else { second[i - BLOCK] })
}

struct Fourier {
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
    scratch: Vec<Complex32>,
}

impl Fourier {
    fn new() -> Self {
        let mut planner = RealFftPlanner::new();
        let (forward, inverse) = (planner.plan_fft_forward(WINDOW), planner.plan_fft_inverse(WINDOW));
        let scratch = vec![Complex32::ZERO; forward.get_scratch_len().max(inverse.get_scratch_len())];
        Self { forward, inverse, scratch }
    }

    fn forward(&mut self, time: &mut [f32; WINDOW], spectrum: &mut Spectrum) {
        self.forward.process_with_scratch(time, spectrum, &mut self.scratch).unwrap();
    }

    fn back(&mut self, spectrum: &mut Spectrum) -> [f32; WINDOW] {
        (spectrum[0].im, spectrum[BINS - 1].im) = (0.0, 0.0);
        let mut time = [0.0; WINDOW];
        self.inverse.process_with_scratch(spectrum, &mut time, &mut self.scratch).unwrap();
        time.map(|x| x / WINDOW as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::tests::{noise, rms_db, sine};

    /// Two speakers with their own way to the microphone, 25 ms and 27 ms late, each with an echo.
    /// Gives the last two seconds of what is left, and of the voice alone.
    fn at_the_desk(mut voice: impl FnMut() -> f32) -> (Vec<f32>, Vec<f32>) {
        let mut echo = Echo::new();
        let (mut middle, mut side) = (noise(0.1), sine(313.0, 0.05));
        let mut played = [vec![0.0; 9600], vec![0.0; 9600]];
        let (mut left, mut alone) = (vec![], vec![]);
        for _ in 0..1000 {
            for _ in 0..BLOCK {
                let (m, s) = (middle(), side());
                played[0].push(m + s);
                played[1].push(m - s);
            }
            let start = played[0].len() - BLOCK;
            let said: Block = std::array::from_fn(|_| voice());
            let mut block: Block = std::array::from_fn(|i| {
                let at = |speaker: usize, late: usize| played[speaker][start + i - late];
                said[i] + 0.5 * at(0, 1200) - 0.2 * at(0, 3100) + 0.3 * at(1, 1296) + 0.1 * at(1, 7000)
            });
            echo.remove(&mut block, &std::array::from_fn(|speaker| played[speaker][start..].try_into().unwrap()));
            left.extend(block);
            alone.extend(said);
        }
        (left.split_off(800 * BLOCK), alone.split_off(800 * BLOCK))
    }

    #[test]
    fn the_speakers_go_and_the_voice_stays() {
        let (left, _) = at_the_desk(|| 0.0);
        assert!(rms_db(&left) < -55.0, "{} dB of -26 dB are left", rms_db(&left));

        let (mut tone, mut n) = (sine(200.0, 0.1), 0);
        let (left, alone) = at_the_desk(|| {
            n += 1;
            if n % 24_000 < 16_000 { tone() } else { 0.0 } // words
        });
        let wrong: Vec<f32> = left.iter().zip(&alone).map(|(left, alone)| left - alone).collect();
        assert!(rms_db(&wrong) < rms_db(&alone) - 20.0, "{} dB next to {} dB of voice", rms_db(&wrong), rms_db(&alone));
    }

    #[test]
    fn without_sound_from_the_speakers_nothing_changes() {
        let mut echo = Echo::new();
        let mut signal = noise(0.1);
        for i in 0..50 {
            let mut input: Block = std::array::from_fn(|_| signal());
            if i == 20 {
                input[3] = f32::INFINITY;
            }
            let mut block = input;
            echo.remove(&mut block, &[[0.0; BLOCK]; 2]);
            assert!(block == input);
        }
    }
}
