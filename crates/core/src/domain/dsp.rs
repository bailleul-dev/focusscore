//! Small DSP building blocks the synthesiser and the mix share: wavetables,
//! filters, noise, a feedback-delay-network reverb, envelope shapes. All
//! deterministic; none allocates per sample.

use std::f64::consts::PI;

use super::random::Rng;

/// Smooth rise from 0 at `x ≤ 0` to 1 at `x ≥ 1`: a quarter sine over a
/// smoothstep, so both the level and its slope start and end gently.
pub fn rise(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    let s = x * x * (3.0 - 2.0 * x);
    (0.5 * PI * s).sin()
}

/// How far below full level a session fade starts, dB (`C26`).
pub const FADE_RANGE_DB: f64 = 42.0;

/// The share of a fade's length at the top where its slope eases to zero.
const FADE_EASE_TOP: f64 = 0.1;

/// The share of a fade's length at the bottom where it eases up from
/// silence to `−FADE_RANGE_DB`.
const FADE_EASE_BOTTOM: f64 = 0.04;

/// The share of a fade's length heard as a ramp, from −40 dB to −1.5 dB of
/// the steady level (how `C26` is judged): see [`fade_gain`].
pub const FADE_HEARD_SHARE: f64 = 0.87;

/// A session fade from silence (`x ≤ 0`) to full level (`x ≥ 1`), linear in
/// decibels from `−FADE_RANGE_DB` so that the whole length is heard as a
/// ramp (`C26`), with a short ease at both ends: from silence over the
/// first 4 %, into full level over the last 10 % (no corner, `S4`).
pub fn fade_gain(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    let k = 1.0 / (1.0 - 0.5 * FADE_EASE_TOP);
    let w = if x < 1.0 - FADE_EASE_TOP {
        k * x
    } else {
        1.0 - k * (1.0 - x).powi(2) / (2.0 * FADE_EASE_TOP)
    };
    let b = (x / FADE_EASE_BOTTOM).min(1.0);
    db(-FADE_RANGE_DB * (1.0 - w)) * b * b * (3.0 - 2.0 * b)
}

/// Decibels to a linear gain.
pub fn db(gain_db: f64) -> f64 {
    10f64.powf(gain_db / 20.0)
}

/// Bits of a wavetable's index.
const TABLE_BITS: u32 = 12;
const TABLE_LEN: usize = 1 << TABLE_BITS;
const FRACTION_BITS: u32 = 32 - TABLE_BITS;

/// One cycle of a harmonic waveform, read with a 32-bit phase.
#[derive(Debug, Clone)]
pub struct Wavetable {
    /// `TABLE_LEN + 1` samples, the last one repeating the first.
    table: Vec<f32>,
}

impl Wavetable {
    /// A sum of harmonics with amplitudes `partials` (the first is the
    /// fundamental), in sine phase, scaled to a peak of 1.
    pub fn harmonic(partials: &[f64]) -> Self {
        let mut table: Vec<f64> = (0..=TABLE_LEN)
            .map(|i| {
                let x = 2.0 * PI * i as f64 / TABLE_LEN as f64;
                partials
                    .iter()
                    .enumerate()
                    .map(|(k, a)| a * ((k + 1) as f64 * x).sin())
                    .sum()
            })
            .collect();
        let peak = table.iter().fold(0.0f64, |m, v| m.max(v.abs())).max(1e-12);
        for v in &mut table {
            *v /= peak;
        }
        Self {
            table: table.into_iter().map(|v| v as f32).collect(),
        }
    }

    /// The waveform at `phase` (a full cycle is 2³²), linearly interpolated.
    #[inline]
    pub fn at(&self, phase: u32) -> f32 {
        let i = (phase >> FRACTION_BITS) as usize;
        let frac =
            (phase & ((1 << FRACTION_BITS) - 1)) as f32 * (1.0 / (1u32 << FRACTION_BITS) as f32);
        let a = self.table[i];
        let b = self.table[i + 1];
        a + (b - a) * frac
    }

    /// The root-mean-square of one cycle.
    pub fn rms(&self) -> f64 {
        let sum: f64 = self.table[..TABLE_LEN]
            .iter()
            .map(|v| f64::from(*v).powi(2))
            .sum();
        (sum / TABLE_LEN as f64).sqrt()
    }
}

/// The phase increment for `hz` at `rate`, for [`Wavetable::at`].
pub fn phase_step(hz: f64, rate: f64) -> u32 {
    ((hz / rate).clamp(0.0, 0.499) * 4_294_967_296.0) as u32
}

/// A state-variable low-pass filter in topology-preserving form (Zavalishin):
/// stable under modulation, cutoff changed at control rate.
#[derive(Debug, Clone, Default)]
pub struct LowPass {
    a1: f32,
    a2: f32,
    a3: f32,
    ic1: f32,
    ic2: f32,
}

impl LowPass {
    /// A filter at `cutoff` Hz with resonance `q` for `rate`.
    pub fn new(cutoff: f64, q: f64, rate: f64) -> Self {
        let mut f = Self::default();
        f.tune(cutoff, q, rate);
        f
    }

    /// Moves the cutoff, keeping the state.
    pub fn tune(&mut self, cutoff: f64, q: f64, rate: f64) {
        let g = (PI * cutoff.clamp(10.0, 0.45 * rate) / rate).tan();
        let k = 1.0 / q;
        let a1 = 1.0 / (1.0 + g * (g + k));
        self.a1 = a1 as f32;
        self.a2 = (g * a1) as f32;
        self.a3 = (g * g * a1) as f32;
    }

    /// One sample through.
    #[inline]
    pub fn next(&mut self, x: f32) -> f32 {
        let v3 = x - self.ic2;
        let v1 = self.a1 * self.ic1 + self.a2 * v3;
        let v2 = self.ic2 + self.a2 * self.ic1 + self.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        v2
    }
}

/// A state-variable band-reject filter: a hole around one frequency, its
/// width `centre / q` between the −3 dB points.
#[derive(Debug, Clone, Default)]
pub struct Notch {
    a1: f32,
    a2: f32,
    a3: f32,
    k: f32,
    ic1: f32,
    ic2: f32,
}

impl Notch {
    /// A notch at `centre` Hz with quality `q`, for `rate`.
    pub fn new(centre: f64, q: f64, rate: f64) -> Self {
        let g = (PI * centre.clamp(10.0, 0.45 * rate) / rate).tan();
        let k = 1.0 / q;
        let a1 = 1.0 / (1.0 + g * (g + k));
        Self {
            a1: a1 as f32,
            a2: (g * a1) as f32,
            a3: (g * g * a1) as f32,
            k: k as f32,
            ic1: 0.0,
            ic2: 0.0,
        }
    }

    /// One sample through.
    #[inline]
    pub fn next(&mut self, x: f32) -> f32 {
        let v3 = x - self.ic2;
        let v1 = self.a1 * self.ic1 + self.a2 * v3;
        let v2 = self.ic2 + self.a2 * self.ic1 + self.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        x - self.k * v1
    }
}

/// Two state-variable sections: a fourth-order Butterworth low-pass
/// (24 dB per octave).
#[derive(Debug, Clone, Default)]
pub struct LowPass4 {
    a: LowPass,
    b: LowPass,
}

impl LowPass4 {
    /// At `cutoff` Hz for `rate`.
    pub fn new(cutoff: f64, rate: f64) -> Self {
        let mut f = Self::default();
        f.tune(cutoff, rate);
        f
    }

    /// Moves the cutoff, keeping the state.
    pub fn tune(&mut self, cutoff: f64, rate: f64) {
        self.a.tune(cutoff, 0.541_196, rate);
        self.b.tune(cutoff, 1.306_563, rate);
    }

    /// One sample through.
    #[inline]
    pub fn next(&mut self, x: f32) -> f32 {
        self.b.next(self.a.next(x))
    }
}

/// A first-order high-pass that removes DC and sub-sonic drift.
#[derive(Debug, Clone)]
pub struct DcBlock {
    r: f32,
    x1: f32,
    y1: f32,
}

impl DcBlock {
    /// Cutting below about `cutoff` Hz at `rate`.
    pub fn new(cutoff: f64, rate: f64) -> Self {
        Self {
            r: (-2.0 * PI * cutoff / rate).exp() as f32,
            x1: 0.0,
            y1: 0.0,
        }
    }

    /// One sample through.
    #[inline]
    pub fn next(&mut self, x: f32) -> f32 {
        let y = x - self.x1 + self.r * self.y1;
        self.x1 = x;
        self.y1 = y;
        y
    }
}

/// Coloured noise from a seeded generator: pink (Paul Kellet's filter) and
/// brown (a leaky integrator), mixed.
#[derive(Debug, Clone)]
pub struct Noise {
    rng: Rng,
    pink: [f32; 3],
    brown: f32,
    /// Share of brown in the mix, 0..1.
    brown_share: f32,
}

impl Noise {
    /// A noise source; `brown_share` of brown, the rest pink.
    pub fn new(rng: Rng, brown_share: f32) -> Self {
        Self {
            rng,
            pink: [0.0; 3],
            brown: 0.0,
            brown_share,
        }
    }

    /// The next sample, roughly within −1..1.
    #[inline]
    pub fn sample(&mut self) -> f32 {
        let w = self.rng.bipolar() as f32;
        self.pink[0] = 0.997_65 * self.pink[0] + w * 0.099_046;
        self.pink[1] = 0.963 * self.pink[1] + w * 0.296_516_4;
        self.pink[2] = 0.57 * self.pink[2] + w * 1.052_691_3;
        let pink = (self.pink[0] + self.pink[1] + self.pink[2] + w * 0.1848) * 0.2;
        self.brown = 0.996 * self.brown + w * 0.06;
        pink * (1.0 - self.brown_share) + self.brown * self.brown_share
    }
}

/// A slow random walk (an Ornstein–Uhlenbeck process smoothed once more),
/// stepped at control rate: drift of pitch, shimmer of level.
#[derive(Debug, Clone)]
pub struct Drift {
    value: f64,
    smooth: f64,
    pull: f64,
    kick: f64,
    glide: f64,
}

impl Drift {
    /// A walk around 0 with standard deviation about `spread`, wandering over
    /// about `seconds`, stepped every `step` seconds; starts at a random point.
    pub fn new(rng: &mut Rng, spread: f64, seconds: f64, step: f64) -> Self {
        let pull = (step / seconds).min(1.0);
        let start = spread * rng.bipolar();
        Self {
            value: start,
            smooth: start,
            pull,
            // Uniform kicks of this size keep the variance at spread².
            kick: spread * (3.0 * (2.0 * pull)).sqrt(),
            glide: (step / 1.0).min(1.0),
        }
    }

    /// One control step.
    pub fn step(&mut self, rng: &mut Rng) -> f64 {
        self.value += -self.value * self.pull + self.kick * rng.bipolar();
        self.smooth += (self.value - self.smooth) * self.glide;
        self.smooth
    }
}

/// A Schroeder all-pass: diffuses without colouring.
#[derive(Debug, Clone)]
struct AllPass {
    buffer: Vec<f32>,
    at: usize,
    gain: f32,
}

impl AllPass {
    fn new(length: usize, gain: f32) -> Self {
        Self {
            buffer: vec![0.0; length.max(1)],
            at: 0,
            gain,
        }
    }

    #[inline]
    fn next(&mut self, x: f32) -> f32 {
        let delayed = self.buffer[self.at];
        let w = x + self.gain * delayed;
        self.buffer[self.at] = w;
        self.at += 1;
        if self.at == self.buffer.len() {
            self.at = 0;
        }
        delayed - self.gain * w
    }
}

/// Delay lengths of the reverb, samples at 48 kHz: all prime, so mutually
/// prime, from 40 to 94 ms.
const FDN_LENGTHS: [usize; 8] = [1931, 2297, 2647, 3001, 3373, 3727, 4091, 4513];

/// A feedback delay network reverb: eight lines of mutually prime lengths
/// mixed by an orthonormal Hadamard matrix, each damped by a one-pole
/// low-pass so that highs die first, fed through two all-pass diffusers per
/// side.
#[derive(Debug, Clone)]
pub struct Reverb {
    lines: Vec<Vec<f32>>,
    at: [usize; 8],
    gains: [f32; 8],
    damp: [f32; 8],
    damping: f32,
    diffuse: [AllPass; 4],
}

impl Reverb {
    /// A hall decaying by 60 dB in `rt60` seconds at `rate`; `damping` in
    /// 0..1 (more is darker).
    pub fn new(rt60: f64, damping: f64, rate: f64) -> Self {
        let scale = rate / 48_000.0;
        let lengths = FDN_LENGTHS.map(|l| ((l as f64 * scale) as usize).max(1));
        let gains = lengths.map(|l| 10f64.powf(-3.0 * l as f64 / (rt60 * rate)) as f32);
        let ap = |l: usize, g: f32| AllPass::new(((l as f64) * scale) as usize, g);
        Self {
            lines: lengths.iter().map(|l| vec![0.0; *l]).collect(),
            at: [0; 8],
            gains,
            damp: [0.0; 8],
            damping: damping.clamp(0.0, 0.95) as f32,
            diffuse: [ap(142, 0.6), ap(379, 0.55), ap(167, 0.6), ap(401, 0.55)],
        }
    }

    /// One stereo frame in, the wet stereo frame out.
    #[inline]
    pub fn next(&mut self, left: f32, right: f32) -> (f32, f32) {
        let l = self.diffuse[0].next(left);
        let l = self.diffuse[1].next(l);
        let r = self.diffuse[2].next(right);
        let r = self.diffuse[3].next(r);
        let mut y = [0.0f32; 8];
        for (i, out) in y.iter_mut().enumerate() {
            let line = &self.lines[i];
            let v = line[self.at[i]];
            // Damping: a one-pole low-pass inside the loop.
            self.damp[i] = v + self.damping * (self.damp[i] - v);
            *out = self.damp[i] * self.gains[i];
        }
        let wet_l = y[0] - y[2] + y[4] - y[6];
        let wet_r = y[1] - y[3] + y[5] - y[7];
        hadamard8(&mut y);
        for (i, v) in y.iter().enumerate() {
            let input = if i % 2 == 0 { l } else { r };
            let sign = if i & 2 == 0 { 1.0 } else { -1.0 };
            let line = &mut self.lines[i];
            line[self.at[i]] = v + sign * input * 0.5;
            self.at[i] += 1;
            if self.at[i] == line.len() {
                self.at[i] = 0;
            }
        }
        (wet_l * 0.5, wet_r * 0.5)
    }
}

/// The 8×8 Hadamard transform, normalised (orthonormal), in place.
#[inline]
fn hadamard8(x: &mut [f32; 8]) {
    let mut h = 1;
    while h < 8 {
        let mut i = 0;
        while i < 8 {
            for j in i..i + h {
                let (a, b) = (x[j], x[j + h]);
                x[j] = a + b;
                x[j + h] = a - b;
            }
            i += 2 * h;
        }
        h *= 2;
    }
    let norm = 1.0 / 8f32.sqrt();
    for v in x.iter_mut() {
        *v *= norm;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rise_is_smooth_and_bounded() {
        assert_eq!(rise(-1.0), 0.0);
        assert_eq!(rise(0.0), 0.0);
        assert!((rise(1.0) - 1.0).abs() < 1e-12);
        assert_eq!(rise(2.0), 1.0);
        let steps: Vec<f64> = (0..=100).map(|i| rise(f64::from(i) / 100.0)).collect();
        assert!(steps.windows(2).all(|w| w[1] >= w[0]));
        // Gentle at both ends.
        assert!(steps[1] < 0.001 && 1.0 - steps[99] < 0.001);
    }

    /// `C26`: a fade is heard over most of its length, from −40 dB to
    /// −1.5 dB, rising steadily and smoothly from silence to full level.
    #[test]
    fn c26_a_fade_is_heard_over_most_of_its_length() {
        assert_eq!(fade_gain(0.0), 0.0);
        assert!((fade_gain(1.0) - 1.0).abs() < 1e-12);
        let n = 100_000;
        let g: Vec<f64> = (0..=n).map(|i| fade_gain(i as f64 / n as f64)).collect();
        assert!(g.windows(2).all(|w| w[1] >= w[0]));
        let first = |level_db: f64| {
            g.iter().position(|x| *x >= db(level_db)).expect("reached") as f64 / n as f64
        };
        let heard = first(-1.5) - first(-40.0);
        assert!((heard - FADE_HEARD_SHARE).abs() < 0.01, "{heard}");
        // Linear in dB in the middle: equal steps in dB for equal times.
        let slope = |x: f64| 20.0 * (fade_gain(x + 0.01) / fade_gain(x)).log10();
        assert!((slope(0.3) - slope(0.7)).abs() < 1e-6);
        // No corner: the gain's slope is small at both ends.
        assert!(g[n] - g[n - 1] < 1e-6 && g[1] - g[0] < 1e-6);
    }

    #[test]
    fn a_notch_takes_out_its_frequency_and_leaves_the_rest() {
        let rate = 48_000.0;
        let through = |f: f64| {
            let mut n = Notch::new(220.0, 4.0, rate);
            let x: Vec<f32> = (0..96_000)
                .map(|i| (2.0 * PI * f * f64::from(i) / rate).sin() as f32)
                .collect();
            let y: Vec<f32> = x.iter().map(|s| n.next(*s)).collect();
            let rms = |v: &[f32]| {
                (v.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
            };
            20.0 * (rms(&y[48_000..]) / rms(&x[48_000..])).log10()
        };
        assert!(through(220.0) < -40.0, "{}", through(220.0));
        assert!(through(440.0).abs() < 0.5, "{}", through(440.0));
        assert!(through(110.0).abs() < 0.5, "{}", through(110.0));
    }

    #[test]
    fn wavetables_play_their_pitch() {
        let table = Wavetable::harmonic(&[1.0]);
        let rate = 48_000.0;
        let step = phase_step(1_000.0, rate);
        let mut phase = 0u32;
        let mut crossings = 0;
        let mut last = 0.0;
        for _ in 0..48_000 {
            let v = table.at(phase);
            if last < 0.0 && v >= 0.0 {
                crossings += 1;
            }
            last = v;
            phase = phase.wrapping_add(step);
        }
        assert!((crossings - 1000i32).abs() <= 1, "{crossings}");
        assert!((table.rms() - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-3);
    }

    fn tone_level(filter: &mut LowPass4, hz: f64) -> f64 {
        let rate = 48_000.0;
        let mut peak = 0.0f32;
        for i in 0..48_000 {
            let y = filter.next((2.0 * PI * hz * f64::from(i) / rate).sin() as f32);
            if i > 24_000 {
                peak = peak.max(y.abs());
            }
        }
        f64::from(peak)
    }

    #[test]
    fn the_low_pass_falls_24_db_per_octave() {
        let pass = tone_level(&mut LowPass4::new(1_000.0, 48_000.0), 200.0);
        let cut = tone_level(&mut LowPass4::new(1_000.0, 48_000.0), 4_000.0);
        assert!((pass - 1.0).abs() < 0.02, "{pass}");
        // Two octaves above: about −48 dB.
        assert!(cut < db(-44.0), "{cut}");
    }

    #[test]
    fn the_reverb_decays_and_stays_stable() {
        let mut reverb = Reverb::new(2.0, 0.3, 48_000.0);
        let energy = |from: usize, to: usize, reverb: &mut Reverb| {
            (from..to)
                .map(|i| {
                    let x = if i == 0 { 1.0 } else { 0.0 };
                    let (l, r) = reverb.next(x, x);
                    f64::from(l * l + r * r)
                })
                .sum::<f64>()
        };
        let early = energy(0, 24_000, &mut reverb);
        let _ = energy(24_000, 96_000, &mut reverb);
        let late = energy(96_000, 120_000, &mut reverb);
        assert!(early > 0.0);
        // Two seconds later, more than 60 dB down.
        assert!(late < early * 1e-6, "{late} vs {early}");
    }

    #[test]
    fn hadamard_is_orthonormal() {
        let mut x = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        hadamard8(&mut x);
        let energy: f32 = x.iter().map(|v| v * v).sum();
        assert!((energy - 1.0).abs() < 1e-6);
    }

    #[test]
    fn drift_wanders_within_its_spread() {
        let mut rng = Rng::new(3);
        let mut drift = Drift::new(&mut rng, 3.0, 6.0, 64.0 / 48_000.0);
        let values: Vec<f64> = (0..200_000).map(|_| drift.step(&mut rng)).collect();
        let max = values.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        let var = values.iter().map(|v| v * v).sum::<f64>() / values.len() as f64;
        assert!(max < 15.0, "{max}");
        assert!(var.sqrt() > 1.0 && var.sqrt() < 5.0, "{}", var.sqrt());
        // Slow: neighbouring steps hardly differ.
        assert!(values.windows(2).all(|w| (w[1] - w[0]).abs() < 0.05));
    }
}
