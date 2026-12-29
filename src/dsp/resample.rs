//! Changes the sample rate, by a ratio that can move while it runs. Two devices never run at
//! exactly the same speed, so every output needs this even when both say 48 kHz.

const PHASES: usize = 256;

pub struct Resampler {
    /// The last samples, written twice so that a window of them is always in one piece
    history: Vec<f32>,
    at: usize,
    taps: usize,
    /// One windowed sinc per phase
    table: Vec<f32>,
    /// Position between two input samples. From 1 up, more input is needed first.
    position: f64,
}

impl Resampler {
    /// `step` is the input rate over the output rate.
    pub fn new(step: f64) -> Self {
        // Going down in rate, the filter gets longer and removes what the new rate can't hold.
        let widen = step.max(1.0);
        let taps = (32.0 * widen).ceil() as usize;
        let mut table = Vec::with_capacity((PHASES + 1) * taps);
        for phase in 0..=PHASES {
            let row: Vec<f64> = (0..taps)
                .map(|i| {
                    let x = i as f64 - (taps / 2 - 1) as f64 - phase as f64 / PHASES as f64;
                    let turn = std::f64::consts::PI * x / widen;
                    let sinc = if turn.abs() < 1e-9 { 1.0 } else { turn.sin() / turn };
                    let w = (std::f64::consts::TAU * x / taps as f64).cos();
                    let window = if x.abs() * 2.0 >= taps as f64 { 0.0 } else { 0.42 + 0.5 * w + 0.08 * (2.0 * w * w - 1.0) };
                    sinc * window
                })
                .collect();
            let sum: f64 = row.iter().sum();
            table.extend(row.iter().map(|x| (x / sum) as f32));
        }
        Self { history: vec![0.0; 2 * taps], at: 0, taps, table, position: 0.0 }
    }

    /// The next output sample, or `None` if `pull` ran out of input. Then call it again later.
    pub fn next(&mut self, step: f64, mut pull: impl FnMut() -> Option<f32>) -> Option<f32> {
        while self.position >= 1.0 {
            let x = pull()?;
            self.history[self.at] = x;
            self.history[self.at + self.taps] = x;
            self.at = (self.at + 1) % self.taps;
            self.position -= 1.0;
        }
        let phase = self.position * PHASES as f64;
        let (row, blend) = (phase as usize, phase.fract() as f32);
        let window = &self.history[self.at..self.at + self.taps];
        let (a, b) = self.table[row * self.taps..(row + 2) * self.taps].split_at(self.taps);
        let sum = window.iter().zip(a).zip(b).map(|((x, a), b)| x * (a + (b - a) * blend)).sum();
        self.position += step;
        Some(sum)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The error of a resampled sine against the ideal one, in dB below the signal.
    fn error(from: f64, to: f64, freq: f64) -> f64 {
        let step = from / to;
        let mut r = Resampler::new(step);
        let sine = |n: f64, rate: f64| (std::f64::consts::TAU * freq * n / rate).sin();
        let mut n = 0.0;
        let out: Vec<f32> = (0..24_000)
            .map(|_| {
                r.next(step, || {
                    n += 1.0;
                    Some(sine(n - 1.0, from) as f32)
                })
                .unwrap()
            })
            .collect();
        // Least squares fit of the sine, whatever its phase; the rest is error.
        let (mut s, mut c, mut total) = (0.0, 0.0, 0.0);
        let part = &out[out.len() - (to * 0.4) as usize..]; // whole periods, or the fit is off
        for (i, &x) in part.iter().enumerate() {
            let angle = std::f64::consts::TAU * freq * i as f64 / to;
            s += x as f64 * angle.sin();
            c += x as f64 * angle.cos();
            total += (x as f64).powi(2);
        }
        let fit = 2.0 * (s * s + c * c) / part.len() as f64;
        10.0 * ((total - fit).max(1e-12) / total).log10()
    }

    #[test]
    fn is_clean_at_the_usual_rates() {
        for (from, to) in
            [(44_100.0, 48_000.0), (48_000.0, 44_100.0), (16_000.0, 48_000.0), (96_000.0, 48_000.0), (48_000.0 * 1.0002, 48_000.0)]
        {
            let e = error(from, to, 1000.0);
            assert!(e < -65.0, "{from} to {to}: {e} dB");
        }
    }

    #[test]
    fn removes_what_the_new_rate_cannot_hold() {
        let step = 96_000.0 / 48_000.0;
        let mut r = Resampler::new(step);
        let mut n = 0.0;
        let out: Vec<f32> = (0..5000)
            .map(|_| {
                r.next(step, || {
                    n += 1.0;
                    Some((std::f64::consts::TAU * 32_000.0 * n / 96_000.0).sin() as f32)
                })
                .unwrap()
            })
            .collect();
        assert!(out[1000..].iter().all(|x| x.abs() < 0.001));
    }

    #[test]
    fn waits_when_input_runs_out() {
        let mut r = Resampler::new(1.0);
        assert!(r.next(1.0, || None).is_some());
        assert!(r.next(1.0, || None).is_none());
        assert!(r.next(1.0, || Some(1.0)).is_some());
    }
}
