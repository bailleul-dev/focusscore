//! Loudness and peaks (ITU-R BS.1770-4, EBU R 128): the K-weighted, gated
//! integrated loudness, the true peak from a 4× oversampled estimate, and a
//! look-ahead limiter that keeps the true peak under a ceiling (`C23`,
//! `C24`).

use std::collections::VecDeque;
use std::f64::consts::PI;

use super::pcm::Stereo;

/// The K-weighting filter: a high shelf (+4 dB above about 1.7 kHz, the head's
/// effect) then a high-pass (the RLB curve), for any rate (coefficients from
/// the analog prototypes, as libebur128 derives them).
#[derive(Debug, Clone)]
pub(crate) struct KWeighting {
    shelf: Biquad,
    high_pass: Biquad,
}

#[derive(Debug, Clone)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    #[inline]
    fn next(&mut self, x: f64) -> f64 {
        // Transposed direct form II.
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

impl KWeighting {
    pub(crate) fn new(rate: f64) -> Self {
        let (f0, gain, q) = (
            1_681.974_450_955_533,
            3.999_843_853_973_347,
            0.707_175_236_955_419_6,
        );
        let k = (PI * f0 / rate).tan();
        let vh = 10f64.powf(gain / 20.0);
        let vb = vh.powf(0.499_666_774_154_541_6);
        let a0 = 1.0 + k / q + k * k;
        let shelf = Biquad {
            b: [
                (vh + vb * k / q + k * k) / a0,
                2.0 * (k * k - vh) / a0,
                (vh - vb * k / q + k * k) / a0,
            ],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            z: [0.0; 2],
        };
        let (f0, q) = (38.135_470_876_024_44, 0.500_327_037_323_877_3);
        let k = (PI * f0 / rate).tan();
        let a0 = 1.0 + k / q + k * k;
        let high_pass = Biquad {
            b: [1.0, -2.0, 1.0],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            z: [0.0; 2],
        };
        Self { shelf, high_pass }
    }

    #[inline]
    pub(crate) fn next(&mut self, x: f64) -> f64 {
        self.high_pass.next(self.shelf.next(x))
    }
}

/// The K-weighted mean square of each 100 ms step, both channels summed
/// (weight 1 each, BS.1770 for stereo).
fn steps(audio: &Stereo) -> Vec<f64> {
    let rate = f64::from(audio.rate.max(1));
    let step = (rate / 10.0).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(audio.frames() / step + 1);
    for channel in [&audio.left, &audio.right] {
        let mut k = KWeighting::new(rate);
        for (i, chunk) in channel[..audio.frames()].chunks(step).enumerate() {
            let sum: f64 = chunk
                .iter()
                .map(|v| {
                    let y = k.next(f64::from(*v));
                    y * y
                })
                .sum();
            if i == out.len() {
                out.push(0.0);
            }
            if chunk.len() == step {
                out[i] += sum / step as f64;
            } else {
                // A partial last step does not make a block.
                out[i] = f64::NAN;
            }
        }
    }
    out.retain(|v| !v.is_nan());
    out
}

fn lufs(mean_square: f64) -> f64 {
    -0.691 + 10.0 * mean_square.log10()
}

/// The power of each 400 ms gating block, overlapping by 75 %.
fn blocks(audio: &Stereo) -> Vec<f64> {
    blocks_of(&steps(audio))
}

fn blocks_of(steps: &[f64]) -> Vec<f64> {
    steps
        .windows(4)
        .map(|w| w.iter().sum::<f64>() / 4.0)
        .collect()
}

/// The integrated loudness in LUFS (absolute gate −70 LUFS, relative gate
/// −10 LU), or `None` when nothing passes the gates (silence, or shorter
/// than 400 ms).
pub fn integrated_loudness(audio: &Stereo) -> Option<f64> {
    integrated_from_steps(&steps(audio))
}

/// The integrated loudness from the K-weighted power of each whole 100 ms
/// step (the channels' mean squares summed): what a streaming measurement
/// keeps instead of the samples.
pub fn integrated_from_steps(steps: &[f64]) -> Option<f64> {
    let blocks = blocks_of(steps);
    let loud: Vec<f64> = blocks
        .into_iter()
        .filter(|z| *z > 0.0 && lufs(*z) > -70.0)
        .collect();
    if loud.is_empty() {
        return None;
    }
    let relative = lufs(loud.iter().sum::<f64>() / loud.len() as f64) - 10.0;
    let kept: Vec<f64> = loud.into_iter().filter(|z| lufs(*z) > relative).collect();
    if kept.is_empty() {
        return None;
    }
    Some(lufs(kept.iter().sum::<f64>() / kept.len() as f64))
}

/// The loudness of each 400 ms block starting every 100 ms, LUFS (−inf for
/// silence): the "momentary" loudness.
pub fn momentary_loudness(audio: &Stereo) -> Vec<f64> {
    blocks(audio).into_iter().map(lufs).collect()
}

/// Taps of the 4× oversampling interpolator, per phase.
const OVERSAMPLE_TAPS: usize = 12;
/// Oversampling factor of the true-peak estimate.
const OVERSAMPLE: usize = 4;

/// The polyphase interpolator of the true-peak estimate (BS.1770-4 Annex 2:
/// 4× oversampling, 48 taps): a Blackman-windowed sinc cut at the input's
/// Nyquist frequency, each phase summing to one.
fn interpolator() -> Vec<[f64; OVERSAMPLE_TAPS]> {
    let len = OVERSAMPLE_TAPS * OVERSAMPLE;
    let centre = (len - 1) as f64 / 2.0;
    let taps: Vec<f64> = (0..len)
        .map(|n| {
            let t = (n as f64 - centre) / OVERSAMPLE as f64;
            let sinc = if t.abs() < 1e-12 {
                1.0
            } else {
                (PI * t).sin() / (PI * t)
            };
            let x = n as f64 / (len - 1) as f64;
            sinc * (0.42 - 0.5 * (2.0 * PI * x).cos() + 0.08 * (4.0 * PI * x).cos())
        })
        .collect();
    (0..OVERSAMPLE)
        .map(|p| {
            let mut phase = [0.0; OVERSAMPLE_TAPS];
            for (k, slot) in phase.iter_mut().enumerate() {
                *slot = taps[k * OVERSAMPLE + p];
            }
            let sum: f64 = phase.iter().sum();
            phase.map(|v| v / sum)
        })
        .collect()
}

/// The true peak around every sample of a channel: the largest magnitude of
/// the sample and the four oversampled points after it. Where the
/// interpolation cannot reach above `floor` (its inputs are too small for its
/// gain), the sample's own magnitude is kept, which saves most of the work.
fn true_peaks(x: &[f32], floor: f32) -> Vec<f32> {
    const BLOCK: usize = 64;
    let phases = interpolator();
    let gain = phases
        .iter()
        .map(|p| p.iter().map(|t| t.abs()).sum::<f64>())
        .fold(1.0f64, f64::max) as f32;
    let blocks: Vec<f32> = x
        .chunks(BLOCK)
        .map(|c| c.iter().fold(0.0f32, |m, v| m.max(v.abs())))
        .collect();
    let half = OVERSAMPLE_TAPS / 2;
    let at = |i: isize| -> f64 {
        if i < 0 || i as usize >= x.len() {
            0.0
        } else {
            f64::from(x[i as usize])
        }
    };
    (0..x.len())
        .map(|i| {
            let b = i / BLOCK;
            let reach = blocks[b.saturating_sub(1)..(b + 2).min(blocks.len())]
                .iter()
                .fold(0.0f32, |m, v| m.max(*v));
            if reach * gain <= floor {
                return x[i].abs();
            }
            let mut peak = f64::from(x[i]).abs();
            for phase in &phases {
                let mut y = 0.0;
                for (k, tap) in phase.iter().enumerate() {
                    y += tap * at(i as isize + half as isize - k as isize);
                }
                peak = peak.max(y.abs());
            }
            peak as f32
        })
        .collect()
}

/// The true peak of the whole signal, dBTP.
pub fn true_peak_db(audio: &Stereo) -> f64 {
    let sample_peak = audio
        .left
        .iter()
        .chain(&audio.right)
        .fold(0.0f32, |m, v| m.max(v.abs()));
    let peak = [&audio.left, &audio.right]
        .iter()
        .flat_map(|c| true_peaks(c, sample_peak))
        .fold(0.0f32, f32::max);
    20.0 * f64::from(peak).max(1e-12).log10()
}

/// Keeps the true peak under `ceiling_db` dBTP, the whole signal at once:
/// [`Limiter`] over it.
pub fn limit(audio: &mut Stereo, ceiling_db: f64) {
    let rate = audio.rate.max(1);
    let frames = audio.frames();
    let mut limiter = Limiter::new(rate, ceiling_db);
    let (mut left, mut right) = (Vec::with_capacity(frames), Vec::with_capacity(frames));
    limiter.push(
        &audio.left[..frames],
        &audio.right[..frames],
        &mut left,
        &mut right,
    );
    limiter.finish(&mut left, &mut right);
    audio.left = left;
    audio.right = right;
}

/// Keeps the true peak under a ceiling, streaming, in bounded memory: the
/// gain each sample needs (from its 4× oversampled peak), its minimum over a
/// 5 ms look-ahead on both sides (the gain is already down when the peak
/// arrives), a 150 ms release, and a 5 ms moving average that keeps the gain
/// under what every peak in reach needs. The output is late by about 8 ms
/// inside, but comes out aligned: frame `n` out is frame `n` in.
#[derive(Debug, Clone)]
pub struct Limiter {
    ceiling: f32,
    reach: usize,
    half: usize,
    release: f32,
    phases: Vec<[f64; OVERSAMPLE_TAPS]>,
    /// How far above its inputs the interpolation can reach.
    overshoot: f32,
    /// Input frames, from absolute index `x_base`.
    x: VecDeque<[f32; 2]>,
    x_base: usize,
    received: usize,
    finished: bool,
    /// Needed gains, from `need_base`, computed up to `need_next`.
    need: VecDeque<f32>,
    need_base: usize,
    need_next: usize,
    /// The sliding minimum: absolute indices of `need`, increasing values.
    mins: VecDeque<usize>,
    mins_next: usize,
    /// Held gains (after release), from `held_base`, up to `held_next`.
    held: VecDeque<f32>,
    held_base: usize,
    held_next: usize,
    hold: f32,
    /// The moving average's sum over held `[sum_from, sum_to)`.
    sum: f64,
    sum_from: usize,
    sum_to: usize,
    out_next: usize,
}

impl Limiter {
    /// A limiter for `rate` with its ceiling at `ceiling_db` dBTP.
    pub fn new(rate: u32, ceiling_db: f64) -> Self {
        let rate = f64::from(rate.max(1));
        let phases = interpolator();
        let overshoot = phases
            .iter()
            .map(|p| p.iter().map(|t| t.abs()).sum::<f64>())
            .fold(1.0f64, f64::max) as f32;
        let reach = ((0.005 * rate) as usize).max(1);
        Self {
            ceiling: 10f64.powf(ceiling_db / 20.0) as f32,
            reach,
            half: reach / 2,
            release: 1.0 - (-1.0 / (0.15 * rate)).exp() as f32,
            phases,
            overshoot,
            x: VecDeque::new(),
            x_base: 0,
            received: 0,
            finished: false,
            need: VecDeque::new(),
            need_base: 0,
            need_next: 0,
            mins: VecDeque::new(),
            mins_next: 0,
            held: VecDeque::new(),
            held_base: 0,
            held_next: 0,
            hold: 1.0,
            sum: 0.0,
            sum_from: 0,
            sum_to: 0,
            out_next: 0,
        }
    }

    /// Takes more frames, and appends to `out_*` the frames it can already
    /// give back.
    pub fn push(
        &mut self,
        left: &[f32],
        right: &[f32],
        out_left: &mut Vec<f32>,
        out_right: &mut Vec<f32>,
    ) {
        for (l, r) in left.iter().zip(right) {
            self.x.push_back([*l, *r]);
        }
        self.received += left.len().min(right.len());
        self.pump(out_left, out_right);
    }

    /// No more input: appends every frame left.
    pub fn finish(&mut self, out_left: &mut Vec<f32>, out_right: &mut Vec<f32>) {
        self.finished = true;
        self.pump(out_left, out_right);
    }

    /// Input frame `j`, or silence outside the signal.
    fn input(&self, j: isize) -> [f32; 2] {
        if j < 0 || j as usize >= self.received {
            return [0.0; 2];
        }
        self.x[j as usize - self.x_base]
    }

    /// The gain frame `i` needs.
    fn needed(&self, i: usize) -> f32 {
        let half = (OVERSAMPLE_TAPS / 2) as isize;
        let i = i as isize;
        let mut peak = 0.0f32;
        for c in 0..2 {
            let mut reach = 0.0f32;
            for k in 0..OVERSAMPLE_TAPS as isize {
                reach = reach.max(self.input(i + half - k)[c].abs());
            }
            let mut p = self.input(i)[c].abs();
            if reach * self.overshoot > self.ceiling {
                for phase in &self.phases {
                    let mut y = 0.0f64;
                    for (k, tap) in phase.iter().enumerate() {
                        y += tap * f64::from(self.input(i + half - k as isize)[c]);
                    }
                    p = p.max(y.abs() as f32);
                }
            }
            peak = peak.max(p);
        }
        if peak > self.ceiling {
            self.ceiling / peak
        } else {
            1.0
        }
    }

    fn pump(&mut self, out_left: &mut Vec<f32>, out_right: &mut Vec<f32>) {
        let lookahead = OVERSAMPLE_TAPS / 2;
        let total = self.received;
        // Needed gains.
        while self.need_next < total && (self.finished || self.need_next + lookahead < total) {
            let g = self.needed(self.need_next);
            self.need.push_back(g);
            self.need_next += 1;
        }
        let needs_done = self.finished && self.need_next == total;
        // The window's minimum, then the release.
        while self.held_next < self.need_next
            && (needs_done || self.held_next + self.reach < self.need_next)
        {
            let i = self.held_next;
            let last = (i + self.reach).min(self.need_next - 1);
            while self.mins_next <= last {
                let v = self.need[self.mins_next - self.need_base];
                while self
                    .mins
                    .back()
                    .is_some_and(|j| self.need[*j - self.need_base] >= v)
                {
                    self.mins.pop_back();
                }
                self.mins.push_back(self.mins_next);
                self.mins_next += 1;
            }
            while self.mins.front().is_some_and(|j| j + self.reach < i) {
                self.mins.pop_front();
            }
            let w = self
                .mins
                .front()
                .map_or(1.0, |j| self.need[*j - self.need_base]);
            self.hold = if w < self.hold {
                w
            } else {
                self.hold + (w - self.hold) * self.release
            };
            self.held.push_back(self.hold);
            self.held_next += 1;
        }
        let held_done = needs_done && self.held_next == total;
        // The moving average, applied.
        while self.out_next < self.held_next
            && (held_done || self.out_next + self.half < self.held_next)
        {
            let i = self.out_next;
            let to = (i + self.half + 1).min(self.held_next);
            while self.sum_to < to {
                self.sum += f64::from(self.held[self.sum_to - self.held_base]);
                self.sum_to += 1;
            }
            let from = i.saturating_sub(self.half);
            while self.sum_from < from {
                self.sum -= f64::from(self.held[self.sum_from - self.held_base]);
                self.sum_from += 1;
            }
            let count = (self.sum_to - self.sum_from).max(1);
            let gain = (self.sum / count as f64).min(1.0) as f32;
            let [l, r] = self.x[i - self.x_base];
            out_left.push(l * gain);
            out_right.push(r * gain);
            self.out_next += 1;
        }
        // Forget what no stage will read again.
        let keep_x = self.out_next.min(self.need_next.saturating_sub(lookahead));
        while self.x_base < keep_x {
            self.x.pop_front();
            self.x_base += 1;
        }
        let keep_need = self
            .mins
            .front()
            .copied()
            .unwrap_or(self.mins_next)
            .min(self.mins_next);
        while self.need_base < keep_need {
            self.need.pop_front();
            self.need_base += 1;
        }
        while self.held_base < self.sum_from {
            self.held.pop_front();
            self.held_base += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f64, amplitude: f64, seconds: f64, phase: f64) -> Vec<f32> {
        (0..(48_000.0 * seconds) as usize)
            .map(|i| (amplitude * (2.0 * PI * hz * i as f64 / 48_000.0 + phase).sin()) as f32)
            .collect()
    }

    #[test]
    fn a_1_khz_sine_at_minus_20_dbfs_on_both_channels_is_minus_20_lufs() {
        // BS.1770's calibration: a 997 Hz sine at 0 dBFS in one channel reads
        // −3.01 LUFS; at −20 dBFS in both, −20 LUFS (within 0.1).
        let audio = Stereo::from_mono(48_000, &sine(997.0, 0.1, 5.0, 0.0));
        let l = integrated_loudness(&audio).expect("loud enough");
        assert!((l + 20.0).abs() < 0.1, "{l}");
        let one = Stereo {
            rate: 48_000,
            left: sine(997.0, 1.0, 5.0, 0.0),
            right: vec![0.0; 240_000],
        };
        let l = integrated_loudness(&one).expect("loud enough");
        assert!((l + 3.01).abs() < 0.1, "{l}");
    }

    #[test]
    fn silence_has_no_loudness_and_gating_ignores_it() {
        assert_eq!(integrated_loudness(&Stereo::silence(48_000, 96_000)), None);
        // Half silence, half tone: the silence is gated out.
        let mut x = sine(997.0, 0.1, 4.0, 0.0);
        x.extend(vec![0.0; 4 * 48_000]);
        let l = integrated_loudness(&Stereo::from_mono(48_000, &x)).expect("loud");
        assert!((l + 20.0).abs() < 0.2, "{l}");
    }

    #[test]
    fn the_true_peak_sees_between_samples() {
        // A 12 kHz sine sampled at 45°: samples reach 0.707, the wave 1.0.
        let x = sine(12_000.0, 1.0, 0.1, PI / 4.0);
        let sample_peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!((sample_peak - 0.707).abs() < 0.01);
        let tp = true_peak_db(&Stereo::from_mono(48_000, &x));
        assert!(tp > -0.6, "{tp} dBTP");
    }

    #[test]
    fn the_limiter_keeps_the_true_peak_under_the_ceiling() {
        let mut x = sine(220.0, 0.2, 2.0, 0.0);
        // Loud bursts with intersample peaks.
        for (i, v) in x.iter_mut().enumerate().skip(30_000).take(2_000) {
            *v += (1.3 * (2.0 * PI * 11_000.0 * i as f64 / 48_000.0 + 0.7).sin()) as f32;
        }
        let mut audio = Stereo::from_mono(48_000, &x);
        limit(&mut audio, -1.0);
        let tp = true_peak_db(&audio);
        assert!(tp <= -1.0 + 1e-3, "{tp} dBTP");
        // Away from the burst, nothing changes.
        assert!((audio.left[10_000] - x[10_000]).abs() < 1e-6);
        assert!((audio.left[90_000] - x[90_000]).abs() < 1e-3);
    }

    #[test]
    fn the_streaming_limiter_matches_the_whole_signal_in_any_pieces() {
        let mut x = sine(220.0, 0.3, 1.0, 0.0);
        for (i, v) in x.iter_mut().enumerate().skip(10_000).take(3_000) {
            *v += (1.1 * (2.0 * PI * 9_000.0 * i as f64 / 48_000.0).sin()) as f32;
        }
        let mut whole = Stereo::from_mono(48_000, &x);
        limit(&mut whole, -1.0);
        let mut limiter = Limiter::new(48_000, -1.0);
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for piece in x.chunks(777) {
            limiter.push(piece, piece, &mut l, &mut r);
        }
        limiter.finish(&mut l, &mut r);
        assert_eq!(l.len(), x.len());
        for (a, b) in l.iter().zip(&whole.left) {
            assert!((a - b).abs() < 1e-6);
        }
        // It holds little: its buffers are a few milliseconds long.
        assert!(limiter.x.len() < 1_000 && limiter.held.len() < 1_000);
    }
}
