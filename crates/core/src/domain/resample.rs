//! Changing the sample rate: a polyphase windowed-sinc [`Resampler`], on `f32`
//! samples and one channel. It brings the voice from 24 kHz
//! to the session's 48 kHz.

use std::f32::consts::PI;

/// Input samples each output sample of a [`Resampler`] is computed from.
const RESAMPLER_TAPS: usize = 48;

/// Changes the rate by a ratio of whole numbers (24 kHz to 48 kHz is 2/1,
/// 44.1 kHz to 48 kHz is 160/147) with a windowed-sinc low-pass, polyphase.
///
/// The low-pass keeps what is below 97.5 % of the lower of the two Nyquist
/// frequencies, so that no image of the input folds back into what is heard.
#[derive(Debug, Clone)]
pub struct Resampler {
    from: u32,
    /// Up by this factor…
    up: usize,
    /// …then down by this one.
    down: usize,
    /// `phases[p][k]`: the filter's tap `k * up + p`.
    phases: Vec<Vec<f32>>,
    /// The last input samples, newest first.
    history: Vec<f32>,
    /// Where the next output sample lies in the upsampled stream, counted
    /// from the newest input sample.
    phase: usize,
}

impl Resampler {
    /// From `from` Hz to `to` Hz.
    pub fn new(from: u32, to: u32) -> Resampler {
        let (from, to) = (from.max(1), to.max(1));
        let common = gcd(from, to);
        let up = (to / common) as usize;
        let down = (from / common) as usize;
        let len = RESAMPLER_TAPS * up;
        let centre = (len - 1) as f32 / 2.0;
        // In cycles per upsampled sample, 1 being its Nyquist frequency.
        let cutoff = 0.975 / up.max(down) as f32;
        let taps: Vec<f32> = (0..len)
            .map(|n| {
                let t = n as f32 - centre;
                let sinc = if t == 0.0 {
                    1.0
                } else {
                    (PI * cutoff * t).sin() / (PI * cutoff * t)
                };
                let x = n as f32 / (len - 1) as f32;
                // Blackman window.
                let w = 0.42 - 0.5 * (2.0 * PI * x).cos() + 0.08 * (4.0 * PI * x).cos();
                sinc * w
            })
            .collect();
        // Each phase sums to one: a constant goes through unchanged.
        let phases = (0..up)
            .map(|p| {
                let phase: Vec<f32> = (0..RESAMPLER_TAPS).map(|k| taps[k * up + p]).collect();
                let sum: f32 = phase.iter().sum();
                phase.into_iter().map(|t| t / sum).collect()
            })
            .collect();
        Resampler {
            from,
            up,
            down,
            phases,
            history: vec![0.0; RESAMPLER_TAPS],
            phase: 0,
        }
    }

    /// Appends the output samples that `input` completes.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        out.reserve((input.len() * self.up).div_ceil(self.down));
        for &sample in input {
            self.history.rotate_right(1);
            self.history[0] = sample;
            while self.phase < self.up {
                let taps = &self.phases[self.phase];
                let y: f32 = taps.iter().zip(&self.history).map(|(t, x)| t * x).sum();
                out.push(y);
                self.phase += self.down;
            }
            self.phase -= self.up;
        }
    }

    /// Input samples enough for at least `frames` more output samples.
    pub fn input_for(&self, frames: usize) -> usize {
        (frames * self.down).div_ceil(self.up) + 1
    }

    /// How much later than its input the output is (the filter's delay),
    /// seconds.
    pub fn delay(&self) -> f64 {
        let half = (RESAMPLER_TAPS * self.up - 1) as f64;
        half / (2.0 * self.up as f64 * f64::from(self.from))
    }

    /// Forgets past input, so the next sound starts clean.
    pub fn reset(&mut self) {
        self.history.fill(0.0);
        self.phase = 0;
    }

    /// A whole signal at the new rate, aligned with the input: the filter's
    /// delay removed and its tail flushed, so that output sample `n` is the
    /// input at `n / to` seconds. [`Converter`] does the same block by block.
    pub fn convert(from: u32, to: u32, input: &[f32]) -> Vec<f32> {
        let mut converter = Converter::new(from, to, input);
        let mut out = vec![0.0; converter.len()];
        converter.fill(&mut out);
        out
    }
}

/// Mono samples: `f32` in −1..1, or 16-bit as the voice is kept.
pub trait Mono {
    /// How many samples.
    fn samples(&self) -> usize;
    /// Sample `i` in −1..1.
    fn at(&self, i: usize) -> f32;
}

impl Mono for [f32] {
    fn samples(&self) -> usize {
        self.len()
    }

    fn at(&self, i: usize) -> f32 {
        self[i]
    }
}

impl Mono for [i16] {
    fn samples(&self) -> usize {
        self.len()
    }

    fn at(&self, i: usize) -> f32 {
        f32::from(self[i]) / f32::from(i16::MAX)
    }
}

/// Input samples read at a time.
const CHUNK: usize = 1_024;

/// A mono signal brought to another rate block by block, aligned with its
/// input like [`Resampler::convert`], in bounded memory: `len()` samples,
/// then silence.
pub struct Converter<'a, V: Mono + ?Sized> {
    resampler: Resampler,
    input: &'a V,
    read: usize,
    skip: usize,
    wanted: usize,
    given: usize,
    ready: std::collections::VecDeque<f32>,
    scratch: Vec<f32>,
    out: Vec<f32>,
}

impl<'a, V: Mono + ?Sized> Converter<'a, V> {
    /// `input`, at `from` Hz, to be read at `to` Hz.
    pub fn new(from: u32, to: u32, input: &'a V) -> Self {
        let resampler = Resampler::new(from, to);
        let (from, to) = (from.max(1), to.max(1));
        let wanted = (input.samples() as u64 * u64::from(to)).div_ceil(u64::from(from)) as usize;
        let skip = (resampler.delay() * f64::from(to)).round() as usize;
        Self {
            resampler,
            input,
            read: 0,
            skip,
            wanted,
            given: 0,
            ready: std::collections::VecDeque::new(),
            scratch: Vec::with_capacity(CHUNK),
            out: Vec::new(),
        }
    }

    /// The converted signal's length.
    pub fn len(&self) -> usize {
        self.wanted
    }

    /// Whether the signal is empty.
    pub fn is_empty(&self) -> bool {
        self.wanted == 0
    }

    /// Fills `out` with the next samples (silence past the end).
    pub fn fill(&mut self, out: &mut [f32]) {
        let real = out.len().min(self.wanted - self.given);
        while self.ready.len() < real {
            self.scratch.clear();
            let n = CHUNK.min(self.input.samples() - self.read);
            if n > 0 {
                self.scratch
                    .extend((self.read..self.read + n).map(|i| self.input.at(i)));
                self.read += n;
            } else {
                self.scratch.resize(CHUNK, 0.0);
            }
            self.out.clear();
            self.resampler.process(&self.scratch, &mut self.out);
            let drop = self.skip.min(self.out.len());
            self.skip -= drop;
            self.ready.extend(&self.out[drop..]);
        }
        for (slot, v) in out[..real].iter_mut().zip(self.ready.drain(..real)) {
            *slot = v;
        }
        out[real..].fill(0.0);
        self.given += real;
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The amplitude of `hz` in `x` at `rate` (one Goertzel bin).
    fn tone(x: &[f32], rate: f32, hz: f32) -> f32 {
        let k = 2.0 * (2.0 * PI * hz / rate).cos();
        let (mut a, mut b) = (0.0f32, 0.0f32);
        for &v in x {
            (a, b) = (v + k * a - b, a);
        }
        (a * a + b * b - k * a * b).max(0.0).sqrt() * 2.0 / x.len() as f32
    }

    /// `seconds` of a `hz` tone at `rate`, of amplitude `level`.
    fn sine(rate: f32, hz: f32, level: f32, seconds: f32) -> Vec<f32> {
        (0..(rate * seconds) as usize)
            .map(|i| level * (2.0 * PI * hz * i as f32 / rate).sin())
            .collect()
    }

    #[test]
    fn music_is_resampled_from_44_1_to_48_khz_without_images() {
        let mut resampler = Resampler::new(44_100, 48_000);
        let mut out = Vec::new();
        // Fed in uneven pieces.
        let input = sine(44_100.0, 1000.0, 0.25, 1.0);
        for piece in input.chunks(941) {
            resampler.process(piece, &mut out);
        }
        assert!(out.len().abs_diff(48_000) <= 1, "{} frames", out.len());
        let tail = &out[4_800..];
        let kept = tone(tail, 48_000.0, 1000.0);
        assert!((kept - 0.25).abs() < 0.003, "1 kHz at {kept}");
        // The image at 44.1 - 1 kHz is above 24 kHz: it would fold to 4.9 kHz.
        let image = tone(tail, 48_000.0, 4_900.0);
        assert!(image < 0.25 / 1000.0, "4.9 kHz at {image}: under -60 dB");
    }

    #[test]
    fn resampling_keeps_the_treble_and_removes_its_images() {
        let mut resampler = Resampler::new(44_100, 48_000);
        let mut out = Vec::new();
        resampler.process(&sine(44_100.0, 15_000.0, 0.25, 0.5), &mut out);
        let tail = &out[4_800..];
        let kept = tone(tail, 48_000.0, 15_000.0);
        assert!((kept - 0.25).abs() < 0.25 * 0.06, "15 kHz at {kept}");
        // 44.1 - 15 = 29.1 kHz, folded to 18.9 kHz.
        let image = tone(tail, 48_000.0, 18_900.0);
        assert!(image < 0.25 / 100.0, "18.9 kHz at {image}: under -40 dB");
    }

    #[test]
    fn the_voice_goes_from_24_to_48_khz_without_images() {
        let input = sine(24_000.0, 3_000.0, 0.5, 1.0);
        let out = Resampler::convert(24_000, 48_000, &input);
        assert_eq!(out.len(), 48_000);
        let tail = &out[4_800..43_200];
        let kept = tone(tail, 48_000.0, 3_000.0);
        assert!((kept - 0.5).abs() < 0.01, "3 kHz at {kept}");
        // Without filtering, a copy appears at 24 - 3 = 21 kHz.
        let image = tone(tail, 48_000.0, 21_000.0);
        assert!(image < 0.5 / 1000.0, "21 kHz at {image}: under -60 dB");
    }

    #[test]
    fn the_converter_streams_what_convert_gives_from_f32_or_i16() {
        let voice: Vec<f32> = sine(24_000.0, 300.0, 0.5, 0.7);
        let whole = Resampler::convert(24_000, 48_000, &voice);
        let mut converter = Converter::new(24_000, 48_000, voice.as_slice());
        let mut streamed = Vec::new();
        for size in [1usize, 500, 4_800, 333].iter().cycle().take(40) {
            let mut block = vec![1.0; *size];
            converter.fill(&mut block);
            streamed.extend(block);
        }
        assert_eq!(&streamed[..whole.len()], whole.as_slice());
        assert!(streamed[whole.len()..].iter().all(|v| *v == 0.0));
        let pcm: Vec<i16> = voice.iter().map(|v| (v * 32_767.0) as i16).collect();
        let mut from_i16 = Converter::new(24_000, 48_000, pcm.as_slice());
        let mut out = vec![0.0; whole.len()];
        from_i16.fill(&mut out);
        assert!(out.iter().zip(&whole).all(|(a, b)| (a - b).abs() < 1e-3));
    }

    #[test]
    fn conversion_is_aligned_with_its_input() {
        // An impulse at 0.5 s stays at 0.5 s.
        let mut input = vec![0.0f32; 24_000];
        input[12_000] = 1.0;
        let out = Resampler::convert(24_000, 48_000, &input);
        let peak = out
            .iter()
            .enumerate()
            .fold(
                (0, 0.0f32),
                |(i, m), (j, v)| if v.abs() > m { (j, v.abs()) } else { (i, m) },
            )
            .0;
        assert!(peak.abs_diff(24_000) <= 1, "{peak}");
    }

    #[test]
    fn resampling_keeps_silence_and_constants_and_forgets_on_reset() {
        let mut resampler = Resampler::new(44_100, 48_000);
        let mut out = Vec::new();
        resampler.process(&[0.0; 441], &mut out);
        assert!(out.iter().all(|&v| v == 0.0));
        out.clear();
        resampler.process(&[0.25; 4410], &mut out);
        assert!(out[100..].iter().all(|&v| (v - 0.25).abs() <= 1e-4));
        resampler.reset();
        out.clear();
        resampler.process(&[0.0; 2], &mut out);
        assert!(out.iter().all(|&v| v == 0.0), "reset forgets the past");
    }

    #[test]
    fn the_resampler_says_how_much_input_it_needs_and_how_late_it_is() {
        let mut resampler = Resampler::new(44_100, 48_000);
        for frames in [1, 100, 1024, 4096] {
            let mut out = Vec::new();
            resampler.process(&vec![0.0; resampler.input_for(frames)], &mut out);
            assert!(out.len() >= frames, "{frames}: {}", out.len());
        }
        // Half of 48 taps at 44.1 kHz.
        let ms = resampler.delay() * 1000.0;
        assert!((ms - 0.544).abs() < 0.01, "{ms} ms");
    }
}
