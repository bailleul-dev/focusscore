//! The mix: the 24 kHz voice
//! brought to 48 kHz and set in the centre, the music placed under it at a
//! level that never moves, a soft dip carved in the music's voice band while
//! it speaks (the voice at least 12 dB above, `C4`), short safety fades, the
//! whole normalised to −20 LUFS (`C23`) and limited to −1 dBTP (`C24`).
//!
//! A session is mixed in two passes over music played block by block, in
//! bounded memory: [`plan`] measures, [`play`] plays again with the gains
//! found and hands the result on, block by block.

use super::dsp::rise;
use super::loudness::{KWeighting, Limiter, integrated_from_steps};
use super::pcm::{SESSION_RATE, Stereo};
use super::resample::{Converter, Mono};
use super::score::Span;
use super::synth::Renderer;

/// The voice's rate.
pub const VOICE_RATE: u32 = 24_000;
/// The session's integrated loudness, LUFS (`C23`).
pub const TARGET_LUFS: f64 = -20.0;
/// The ceiling of true peaks, dBTP (`C24`).
pub const CEILING_DBTP: f64 = -1.0;
/// How far the music sits under the voice, LU. Its level never moves with
/// the voice: lowering it pulled the listener out of the trance.
pub const MUSIC_UNDER_VOICE_LU: f64 = 12.0;
/// How far the music sits under the voice in a cardiac coherence, LU: the
/// breath guide carries the session and the voice speaks little, so the
/// voice stays close to it.
pub const COHERENCE_MUSIC_UNDER_VOICE_LU: f64 = 0.0;

/// The dip carved in the music's voice band while the voice speaks, dB, at
/// [`CARVE_HZ`]; the lows (the drone, the binaural carrier) and the air stay.
pub const CARVE_DB: f64 = 12.0;
/// The centre of the dip, Hz: where a voice is understood.
pub const CARVE_HZ: f64 = 1_000.0;
/// The width of the dip: wide, about 300 Hz to 3.5 kHz at half its depth,
/// so that it is a recess rather than a hole.
pub const CARVE_Q: f64 = 0.3;
/// How long the dip takes to form, seconds: slow, so it is not heard moving.
pub const CARVE_ATTACK: f64 = 0.8;
/// How long it takes to fill again after the voice, seconds.
pub const CARVE_RELEASE: f64 = 2.5;
/// Pauses shorter than this keep the dip, seconds.
pub const CARVE_HOLD: f64 = 3.0;
/// Where the limiter holds the true peaks: a hair under the ceiling, as the
/// estimate between samples moves a little once the gain is applied.
const LIMIT_DBTP: f64 = CEILING_DBTP - 0.1;

/// Music played block by block: a [`Renderer`], or a [`Playback`] of a
/// signal already in memory.
pub trait Music {
    /// Samples per second.
    fn rate(&self) -> u32;
    /// Its length in frames.
    fn frames(&self) -> usize;
    /// Fills the start of `left` and `right` with the next frames; how many
    /// (0 at the end).
    fn next_block(&mut self, left: &mut [f32], right: &mut [f32]) -> usize;
}

impl Music for Renderer<'_> {
    fn rate(&self) -> u32 {
        SESSION_RATE
    }

    fn frames(&self) -> usize {
        Renderer::frames(self)
    }

    fn next_block(&mut self, left: &mut [f32], right: &mut [f32]) -> usize {
        Renderer::next_block(self, left, right)
    }
}

/// A signal in memory, played as [`Music`].
#[derive(Debug, Clone)]
pub struct Playback<'a> {
    audio: &'a Stereo,
    at: usize,
}

impl<'a> Playback<'a> {
    /// `audio` from its start.
    pub fn new(audio: &'a Stereo) -> Self {
        Self { audio, at: 0 }
    }
}

impl Music for Playback<'_> {
    fn rate(&self) -> u32 {
        if self.audio.rate == 0 {
            SESSION_RATE
        } else {
            self.audio.rate
        }
    }

    fn frames(&self) -> usize {
        self.audio.frames()
    }

    fn next_block(&mut self, left: &mut [f32], right: &mut [f32]) -> usize {
        let n = left
            .len()
            .min(right.len())
            .min(self.audio.frames() - self.at);
        left[..n].copy_from_slice(&self.audio.left[self.at..self.at + n]);
        right[..n].copy_from_slice(&self.audio.right[self.at..self.at + n]);
        self.at += n;
        n
    }
}

/// What the first pass measured and decided: the gains the second applies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MixPlan {
    /// Samples per second.
    pub rate: u32,
    /// The mix's length: the longer of the music and the voice.
    pub frames: usize,
    /// The music's gain, so it sits [`MUSIC_UNDER_VOICE_LU`] under the
    /// voice.
    pub music_gain: f64,
    /// The gain of the whole mix to [`TARGET_LUFS`]. The voice reaches the
    /// output at exactly this gain (the limiter aside): the voice stem is the
    /// voice resampled times `master_gain`.
    pub master_gain: f64,
    /// The mix's integrated loudness before the limiter, LUFS, if any.
    pub loudness: Option<f64>,
}

/// Lays the voice (mono, [`VOICE_RATE`]) over the music (stereo, normally
/// 48 kHz). `speech` says where the voice speaks, seconds. The result is as
/// long as the longer of the two. A convenience over [`plan`] and [`play`]
/// for signals in memory.
pub fn mix(music: &Stereo, voice: &[f32], speech: &[Span]) -> Stereo {
    let plan = plan(Playback::new(music), voice, speech);
    let mut out = Stereo {
        rate: plan.rate,
        left: Vec::with_capacity(plan.frames),
        right: Vec::with_capacity(plan.frames),
    };
    play(Playback::new(music), voice, speech, &plan, |l, r| {
        out.left.extend_from_slice(l);
        out.right.extend_from_slice(r);
    });
    out
}

/// Frames per block of both passes: one 100 ms loudness step.
fn step_frames(rate: u32) -> usize {
    ((f64::from(rate) / 10.0).round() as usize).max(1)
}

/// One block of the walk: the music as played, the music with the voice's
/// dip carved in it, the voice brought to the mix's rate, and the safety
/// fades.
struct Block<'a> {
    music: [&'a [f32]; 2],
    carved: [&'a [f32]; 2],
    voice: &'a [f32],
    fade: &'a [f32],
}

/// Walks the mix block by block: the music, its dip under the voice, the
/// voice brought to its rate and the safety fades, each block given to
/// `each`.
fn walk<M: Music, V: Mono + ?Sized>(
    mut music: M,
    voice: &V,
    speech: &[Span],
    mut each: impl FnMut(Block<'_>),
) -> (u32, usize) {
    let rate = music.rate();
    let mut voice = Converter::new(VOICE_RATE, rate, voice);
    let mut eq = VoiceEq::new(f64::from(rate));
    let frames = music.frames().max(voice.len());
    let block = step_frames(rate);
    let mut carver = Carver::new(rate, speech, CARVE_DB);
    let mut bands = [
        VoiceBand::new(f64::from(rate)),
        VoiceBand::new(f64::from(rate)),
    ];
    let edge = ((0.02 * f64::from(rate)) as usize).max(1);
    let (mut ml, mut mr, mut cl, mut cr, mut v, mut f) = (
        vec![0.0f32; block],
        vec![0.0f32; block],
        vec![0.0f32; block],
        vec![0.0f32; block],
        vec![0.0f32; block],
        vec![0.0f32; block],
    );
    let mut at = 0;
    while at < frames {
        let n = block.min(frames - at);
        let got = music.next_block(&mut ml[..n], &mut mr[..n]);
        ml[got..n].fill(0.0);
        mr[got..n].fill(0.0);
        voice.fill(&mut v[..n]);
        eq.process(&mut v[..n]);
        for i in 0..n {
            let k = at + i;
            // The music minus part of its voice band: untouched at 1, the
            // dip at its depth at the centre otherwise.
            let take = 1.0 - carver.gain();
            cl[i] = ml[i] - take * bands[0].next(ml[i]);
            cr[i] = mr[i] - take * bands[1].next(mr[i]);
            f[i] =
                (rise(k as f64 / edge as f64) * rise((frames - 1 - k) as f64 / edge as f64)) as f32;
        }
        each(Block {
            music: [&ml[..n], &mr[..n]],
            carved: [&cl[..n], &cr[..n]],
            voice: &v[..n],
            fade: &f[..n],
        });
        at += n;
    }
    (rate, frames)
}

/// The voice's equalisation, at the mix's rate, before anything else
/// touches it. The voice it was tuned for is heavy under 350 Hz and
/// falls steeply above 1 kHz to a flat rasp from 3.5 to 12 kHz: the rumble
/// goes, the boom and the mud come down, a little presence comes up so it
/// is understood when quieter, and the rasp is softened.
#[derive(Debug, Clone)]
pub struct VoiceEq {
    stages: [Biquad; 5],
}

impl VoiceEq {
    /// The equalisation at `rate` Hz.
    pub fn new(rate: f64) -> Self {
        Self {
            stages: [
                Biquad::high_pass(70.0, 0.707, rate),
                Biquad::peaking(110.0, 0.9, -3.0, rate),
                Biquad::peaking(250.0, 1.0, -1.5, rate),
                Biquad::peaking(2_500.0, 0.9, 2.0, rate),
                Biquad::high_shelf(7_000.0, -3.0, rate),
            ],
        }
    }

    /// Equalises `samples` in place, continuing from the last call.
    pub fn process(&mut self, samples: &mut [f32]) {
        for x in samples {
            let mut y = f64::from(*x);
            for stage in &mut self.stages {
                y = stage.next(y);
            }
            *x = y as f32;
        }
    }
}

/// A second-order section (Robert Bristow-Johnson's cookbook), transposed
/// direct form II.
#[derive(Debug, Clone)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    fn normalised(b: [f64; 3], a: [f64; 3]) -> Self {
        Self {
            b: [b[0] / a[0], b[1] / a[0], b[2] / a[0]],
            a: [a[1] / a[0], a[2] / a[0]],
            z: [0.0; 2],
        }
    }

    fn high_pass(f: f64, q: f64, rate: f64) -> Self {
        let w = 2.0 * std::f64::consts::PI * f / rate;
        let (c, alpha) = (w.cos(), w.sin() / (2.0 * q));
        Self::normalised(
            [(1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0],
            [1.0 + alpha, -2.0 * c, 1.0 - alpha],
        )
    }

    fn peaking(f: f64, q: f64, gain_db: f64, rate: f64) -> Self {
        let w = 2.0 * std::f64::consts::PI * f / rate;
        let (c, alpha) = (w.cos(), w.sin() / (2.0 * q));
        let a = 10f64.powf(gain_db / 40.0);
        Self::normalised(
            [1.0 + alpha * a, -2.0 * c, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * c, 1.0 - alpha / a],
        )
    }

    fn high_shelf(f: f64, gain_db: f64, rate: f64) -> Self {
        let w = 2.0 * std::f64::consts::PI * f.min(0.45 * rate) / rate;
        let (c, s) = (w.cos(), w.sin());
        let a = 10f64.powf(gain_db / 40.0);
        // Shelf slope 1.
        let alpha = s / 2.0 * 2f64.sqrt();
        let k = 2.0 * a.sqrt() * alpha;
        Self::normalised(
            [
                a * ((a + 1.0) + (a - 1.0) * c + k),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
                a * ((a + 1.0) + (a - 1.0) * c - k),
            ],
            [
                (a + 1.0) - (a - 1.0) * c + k,
                2.0 * ((a - 1.0) - (a + 1.0) * c),
                (a + 1.0) - (a - 1.0) * c - k,
            ],
        )
    }

    #[inline]
    fn next(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// The voice band of the music: a band-pass at [`CARVE_HZ`], unity gain and
/// no phase shift at its centre, so that subtracting a share of it digs a
/// dip of exactly that share there and nothing far from it.
#[derive(Debug, Clone)]
struct VoiceBand {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl VoiceBand {
    fn new(rate: f64) -> Self {
        let w = 2.0 * std::f64::consts::PI * CARVE_HZ.min(0.45 * rate) / rate;
        let alpha = w.sin() / (2.0 * CARVE_Q);
        let a0 = 1.0 + alpha;
        Self {
            b: [alpha / a0, 0.0, -alpha / a0],
            a: [-2.0 * w.cos() / a0, (1.0 - alpha) / a0],
            z: [0.0; 2],
        }
    }

    #[inline]
    fn next(&mut self, x: f32) -> f32 {
        let x = f64::from(x);
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y as f32
    }
}

/// The first pass: plays the music, measures the K-weighted power of the
/// music alone, of the faded and carved music, of the voice and of their
/// cross term every 100 ms, and derives every gain from them. The mix is
/// linear in the music's gain, so its loudness at any gain follows exactly
/// from those four series; nothing longer than a block is kept.
pub fn plan<M: Music, V: Mono + ?Sized>(music: M, voice: &V, speech: &[Span]) -> MixPlan {
    plan_under(music, voice, speech, MUSIC_UNDER_VOICE_LU)
}

/// [`plan`], with the music `under_lu` under the voice.
pub fn plan_under<M: Music, V: Mono + ?Sized>(
    music: M,
    voice: &V,
    speech: &[Span],
    under_lu: f64,
) -> MixPlan {
    let rate = f64::from(music.rate());
    let k = || KWeighting::new(rate);
    let (mut raw, mut carved, mut spoken) = ([k(), k()], [k(), k()], k());
    let (mut music_alone, mut music_carved, mut cross, mut voiced) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (rate, frames) = walk(music, voice, speech, |block| {
        let len = block.voice.len();
        let full = len == step_frames(rate as u32);
        let (mut a0, mut a, mut b, mut c) = (0.0, 0.0, 0.0, 0.0);
        for i in 0..len {
            let f = block.fade[i];
            let kv = spoken.next(f64::from(f * block.voice[i]));
            c += 2.0 * kv * kv;
            for ch in 0..2 {
                let r = raw[ch].next(f64::from(block.music[ch][i]));
                a0 += r * r;
                let km = carved[ch].next(f64::from(f * block.carved[ch][i]));
                a += km * km;
                b += km * kv;
            }
        }
        if full {
            let n = len as f64;
            music_alone.push(a0 / n);
            music_carved.push(a / n);
            cross.push(b / n);
            voiced.push(c / n);
        }
    });
    let music_gain = match (
        integrated_from_steps(&voiced),
        integrated_from_steps(&music_alone),
    ) {
        (Some(v), Some(m)) => 10f64.powf((v - under_lu - m) / 20.0),
        _ => 1.0,
    };
    let mixed = |gain: f64| -> Option<f64> {
        let g = music_gain;
        let steps: Vec<f64> = (0..voiced.len())
            .map(|i| gain * gain * (g * g * music_carved[i] + 2.0 * g * cross[i] + voiced[i]))
            .collect();
        integrated_from_steps(&steps)
    };
    let loudness = mixed(1.0);
    let mut master_gain = loudness.map_or(1.0, |l| 10f64.powf((TARGET_LUFS - l) / 20.0));
    // The absolute gate moves with the gain: check once and correct.
    if let Some(reached) = mixed(master_gain) {
        master_gain *= 10f64.powf((TARGET_LUFS - reached) / 20.0);
    }
    MixPlan {
        rate,
        frames,
        music_gain,
        master_gain,
        loudness,
    }
}

/// The second pass: plays the music again (it must be the same music as the
/// plan's), lays the voice over it with the plan's gains, limits the true
/// peaks, and hands the result to `sink` block by block, in order, until
/// [`MixPlan::frames`] frames have been given.
pub fn play<M: Music, V: Mono + ?Sized>(
    music: M,
    voice: &V,
    speech: &[Span],
    plan: &MixPlan,
    mut sink: impl FnMut(&[f32], &[f32]),
) {
    let mut limiter = Limiter::new(plan.rate, LIMIT_DBTP);
    let (mut l, mut r) = (Vec::new(), Vec::new());
    let (mut out_l, mut out_r) = (Vec::new(), Vec::new());
    let (g, master) = (plan.music_gain as f32, plan.master_gain as f32);
    walk(music, voice, speech, |block| {
        l.clear();
        r.clear();
        for i in 0..block.voice.len() {
            let (f, v) = (master * block.fade[i], block.voice[i]);
            l.push(f * (g * block.carved[0][i] + v));
            r.push(f * (g * block.carved[1][i] + v));
        }
        limiter.push(&l, &r, &mut out_l, &mut out_r);
        if !out_l.is_empty() {
            sink(&out_l, &out_r);
            out_l.clear();
            out_r.clear();
        }
    });
    limiter.finish(&mut out_l, &mut out_r);
    if !out_l.is_empty() {
        sink(&out_l, &out_r);
    }
}

/// The depth of the dip under the voice, sample by sample, as a gain at its
/// centre: see [`carving`].
#[derive(Debug, Clone)]
pub struct Carver {
    rate: f64,
    spans: Vec<(f64, f64)>,
    next: usize,
    frame: usize,
    depth: f64,
    down: f64,
    up: f64,
    smooth: f64,
    level: f64,
    rounded: f64,
}

impl Carver {
    /// For `speech` at `rate`, `depth_db` deep.
    pub fn new(rate: u32, speech: &[Span], depth_db: f64) -> Self {
        let rate = f64::from(rate.max(1));
        let mut spans: Vec<(f64, f64)> = speech
            .iter()
            .filter(|s| s.end > s.start)
            .map(|s| (s.start - CARVE_ATTACK, s.end))
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for (a, b) in spans {
            match merged.last_mut() {
                Some(last) if a - last.1 < CARVE_HOLD => last.1 = last.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        Self {
            rate,
            spans: merged,
            next: 0,
            frame: 0,
            depth: depth_db,
            down: depth_db / (CARVE_ATTACK * rate),
            up: depth_db / (CARVE_RELEASE * rate),
            // A 150 ms one-pole rounds the corners of the ramps.
            smooth: 1.0 - (-1.0 / (0.15 * rate)).exp(),
            level: 0.0,
            rounded: 0.0,
        }
    }

    /// The next frame's gain at the dip's centre.
    pub fn gain(&mut self) -> f32 {
        let t = self.frame as f64 / self.rate;
        self.frame += 1;
        while self.next < self.spans.len() && self.spans[self.next].1 <= t {
            self.next += 1;
        }
        let speaking = self.spans.get(self.next).is_some_and(|(a, _)| *a <= t);
        self.level = if speaking {
            (self.level - self.down).max(-self.depth)
        } else {
            (self.level + self.up).min(0.0)
        };
        self.rounded += (self.level - self.rounded) * self.smooth;
        10f64.powf(self.rounded / 20.0) as f32
    }
}

/// The gain at the dip's centre at every frame: 1, or `depth_db` lower
/// while the voice speaks. The dip is formed when a phrase starts (its
/// [`CARVE_ATTACK`] ramp begins that long before), fills again over
/// [`CARVE_RELEASE`] after it, and stays across pauses shorter than
/// [`CARVE_HOLD`] so that it is not heard moving.
pub fn carving(frames: usize, rate: u32, speech: &[Span], depth_db: f64) -> Vec<f32> {
    let mut carver = Carver::new(rate, speech, depth_db);
    (0..frames).map(|_| carver.gain()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::dsp::Noise;
    use crate::domain::loudness::{integrated_loudness, momentary_loudness, true_peak_db};
    use crate::domain::random::Rng;
    use crate::domain::resample::Resampler;

    fn noise(seed: u64, seconds: f64, level: f32) -> Stereo {
        let frames = (seconds * 48_000.0) as usize;
        let mut l = Noise::new(Rng::new(seed), 0.3);
        let mut r = Noise::new(Rng::new(seed + 1), 0.3);
        Stereo {
            rate: 48_000,
            left: (0..frames).map(|_| l.sample() * level).collect(),
            right: (0..frames).map(|_| r.sample() * level).collect(),
        }
    }

    /// A voice stand-in at 24 kHz: a 200 Hz tone with a few harmonics,
    /// syllable-like bursts, only inside the spans.
    fn voice(seconds: f64, spans: &[Span]) -> Vec<f32> {
        (0..(seconds * 24_000.0) as usize)
            .map(|i| {
                let t = i as f64 / 24_000.0;
                if !spans.iter().any(|s| s.start <= t && t < s.end) {
                    return 0.0;
                }
                let syllable = 0.6 + 0.4 * (2.0 * std::f64::consts::PI * 4.0 * t).sin();
                let w = 2.0 * std::f64::consts::PI * 200.0 * t;
                (0.3 * syllable * (w.sin() + 0.5 * (2.0 * w).sin() + 0.25 * (3.0 * w).sin())) as f32
            })
            .collect()
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    #[test]
    fn c23_the_mix_reaches_minus_20_lufs() {
        // Quiet music alone, and loud music alone.
        for level in [0.01, 0.5] {
            let out = mix(&noise(1, 12.0, level), &[], &[]);
            let l = integrated_loudness(&out).expect("loud enough");
            assert!((l - TARGET_LUFS).abs() <= 0.5, "C23: {l} LUFS");
        }
        // With a voice.
        let spans = [
            Span {
                start: 2.0,
                end: 6.0,
            },
            Span {
                start: 9.0,
                end: 13.0,
            },
        ];
        let out = mix(&noise(2, 16.0, 0.1), &voice(16.0, &spans), &spans);
        let l = integrated_loudness(&out).expect("loud enough");
        assert!((l - TARGET_LUFS).abs() <= 0.5, "C23: {l} LUFS");
    }

    #[test]
    fn c24_true_peaks_stay_under_minus_1_dbtp() {
        // Music with sharp loud transients that normalisation pushes over.
        let mut music = noise(3, 10.0, 0.02);
        for (i, v) in music.left.iter_mut().enumerate() {
            if i % 48_000 < 400 {
                *v += (0.9 * (i as f64 * 0.9).sin()) as f32;
            }
        }
        let out = mix(&music, &[], &[]);
        let tp = true_peak_db(&out);
        assert!(tp <= CEILING_DBTP, "C24: {tp} dBTP");
        let l = integrated_loudness(&out).expect("loud");
        assert!((l - TARGET_LUFS).abs() <= 0.5, "{l}");
    }

    #[test]
    fn c4_the_voice_stands_12_db_above_the_music() {
        let spans = [Span {
            start: 4.0,
            end: 10.0,
        }];
        let music = noise(4, 14.0, 0.2);
        let speech = voice(14.0, &spans);
        let out = mix(&music, &speech, &spans);
        // The voice's part of the output is the voice times one gain: find it
        // by projection, the rest is the music.
        // The voice as the mix lays it: brought to 48 kHz, equalised.
        let mut v48 = Resampler::convert(VOICE_RATE, 48_000, &speech);
        VoiceEq::new(48_000.0).process(&mut v48);
        let during = 48_000 * 5..48_000 * 9;
        let (mut dot, mut norm) = (0.0f64, 0.0f64);
        for i in during.clone() {
            dot += f64::from(out.left[i]) * f64::from(v48[i]);
            norm += f64::from(v48[i]).powi(2);
        }
        let g = dot / norm;
        let residual: Vec<f32> = during
            .clone()
            .map(|i| out.left[i] - (g * f64::from(v48[i])) as f32)
            .collect();
        let voice_level = 20.0 * (g * rms(&v48[during.clone()])).log10();
        let music_during = 20.0 * rms(&residual).log10();
        assert!(
            voice_level - music_during >= 12.0,
            "C4: voice {voice_level:.1} dB, music {music_during:.1} dB"
        );
        // And the K-weighted short-term picture agrees: speech blocks are
        // louder than music-only blocks.
        let blocks = momentary_loudness(&out);
        assert!(blocks[60] > blocks[20] + 3.0);
    }

    /// The amplitude of the `hz` component of `x` (whole periods of it) at
    /// 48 kHz, dB.
    fn component_db(x: &[f32], hz: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let w = 2.0 * std::f64::consts::PI * hz * i as f64 / 48_000.0;
            re += f64::from(*v) * w.cos();
            im += f64::from(*v) * w.sin();
        }
        20.0 * (2.0 * (re * re + im * im).sqrt() / x.len() as f64).log10()
    }

    #[test]
    fn the_music_keeps_its_level_and_only_its_voice_band_dips_under_the_voice() {
        // the music's level never moves with the voice; while it
        // speaks, a dip forms in the music's voice band and nowhere else.
        let spans = [Span {
            start: 5.0,
            end: 10.0,
        }];
        let frames = 48_000 * 15;
        let tone =
            |hz: f64, i: usize| (2.0 * std::f64::consts::PI * hz * i as f64 / 48_000.0).sin();
        let music: Vec<f32> = (0..frames)
            .map(|i| (0.2 * tone(60.0, i) + 0.05 * tone(CARVE_HZ, i)) as f32)
            .collect();
        let music = Stereo {
            rate: 48_000,
            left: music.clone(),
            right: music,
        };
        let out = mix(&music, &voice(15.0, &spans), &spans);
        let (before, during) = (
            &out.left[48_000..48_000 * 3],
            &out.left[48_000 * 7..48_000 * 9],
        );
        let low = component_db(during, 60.0) - component_db(before, 60.0);
        assert!(low.abs() < 0.5, "the lows moved by {low:.2} dB");
        let centre = component_db(during, CARVE_HZ) - component_db(before, CARVE_HZ);
        assert!((centre + CARVE_DB).abs() < 0.5, "dip of {centre:.2} dB");
        // After the voice and the release, the music is whole again.
        let after = &out.left[48_000 * 13..48_000 * 14];
        let back = component_db(after, CARVE_HZ) - component_db(before, CARVE_HZ);
        assert!(back.abs() < 0.2, "{back:.2} dB after");
    }

    #[test]
    fn the_dip_forms_before_the_voice_and_fills_after_its_release() {
        let spans = [Span {
            start: 3.0,
            end: 6.0,
        }];
        let g = carving(48_000 * 12, 48_000, &spans, CARVE_DB);
        let db = |seconds: f64| 20.0 * f64::from(g[(seconds * 48_000.0) as usize]).log10();
        assert!(db(1.5).abs() < 1e-6, "untouched before");
        assert!(
            db(3.0) < -0.7 * CARVE_DB,
            "mostly formed when the voice starts"
        );
        assert!((db(3.6) + CARVE_DB).abs() < 0.2);
        assert!((db(5.9) + CARVE_DB).abs() < 1e-3);
        // Half-way through the release, about half-way back.
        let mid = db(6.0 + CARVE_RELEASE / 2.0);
        assert!((-0.7 * CARVE_DB..=-0.4 * CARVE_DB).contains(&mid), "{mid}");
        assert!(db(6.0 + CARVE_RELEASE + 1.0).abs() < 0.05, "filled again");
        // Smooth: no step larger than 0.01 dB from one sample to the next.
        assert!(
            g.windows(2)
                .all(|w| (w[1] / w[0]).log10().abs() * 20.0 < 0.01)
        );
    }

    #[test]
    fn c4_the_plan_gives_the_voice_its_exact_gain_and_streaming_matches() {
        let spans = [Span {
            start: 3.0,
            end: 8.0,
        }];
        let s = crate::domain::compose::compose(&crate::domain::compose::Request {
            seed: 4,
            listening: crate::domain::score::Listening::Headphones,
            practice: crate::domain::compose::Practice::Hypnosis,
            arc: crate::domain::arc::Arc::standard(
                12.0,
                &[(crate::domain::arc::Phase::Induction, 1.0)],
            )
            .expect("arc"),
            speech: spans.to_vec(),
            mode: None,
        })
        .expect("score");
        let speech = voice(12.0, &spans);
        let pcm: Vec<i16> = speech.iter().map(|v| (v * 32_767.0) as i16).collect();
        // The renderer streamed, the voice kept as 16-bit: the same mix as
        // from the whole signals.
        let plan = plan(Renderer::new(&s), pcm.as_slice(), &spans);
        let mut out = Stereo {
            rate: plan.rate,
            left: Vec::new(),
            right: Vec::new(),
        };
        play(Renderer::new(&s), pcm.as_slice(), &spans, &plan, |l, r| {
            out.left.extend_from_slice(l);
            out.right.extend_from_slice(r);
        });
        assert_eq!(out.frames(), plan.frames);
        let l = integrated_loudness(&out).expect("loud");
        assert!((l - TARGET_LUFS).abs() <= 0.5, "C23: {l}");
        // Without the music, what is left is the voice at the master gain.
        let silent = crate::domain::score::Score {
            chords: Vec::new(),
            drone: Vec::new(),
            beat: crate::domain::score::Beat::None,
            ..s.clone()
        };
        let mut alone = Stereo::default();
        play(
            Renderer::new(&silent),
            pcm.as_slice(),
            &spans,
            &plan,
            |l, r| {
                alone.left.extend_from_slice(l);
                alone.right.extend_from_slice(r);
            },
        );
        let mut v48 = crate::domain::resample::Resampler::convert(
            VOICE_RATE,
            48_000,
            &pcm.iter()
                .map(|s| f32::from(*s) / 32_767.0)
                .collect::<Vec<_>>(),
        );
        VoiceEq::new(48_000.0).process(&mut v48);
        let during = 48_000 * 4..48_000 * 7;
        let noise_free: f64 = during
            .clone()
            .map(|i| {
                f64::from(alone.left[i] - (plan.master_gain * f64::from(v48[i])) as f32).powi(2)
            })
            .sum::<f64>();
        let voice_energy: f64 = during
            .map(|i| (plan.master_gain * f64::from(v48[i])).powi(2))
            .sum();
        // The rest is the noise bed: far under the voice.
        assert!(
            noise_free < voice_energy * 0.01,
            "{noise_free} vs {voice_energy}"
        );
    }

    #[test]
    fn short_pauses_keep_the_dip() {
        let spans = [
            Span {
                start: 1.0,
                end: 3.0,
            },
            Span {
                start: 4.0,
                end: 6.0,
            },
        ];
        let g = carving(48_000 * 7, 48_000, &spans, CARVE_DB);
        let pause = 20.0 * f64::from(g[48_000 * 3 + 24_000]).log10();
        assert!((pause + CARVE_DB).abs() < 1e-3, "held: {pause}");
    }

    #[test]
    fn the_mix_starts_and_ends_in_silence_and_centres_the_voice() {
        let spans = [Span {
            start: 0.0,
            end: 3.0,
        }];
        let out = mix(
            &Stereo::silence(48_000, 48_000 * 3),
            &voice(3.0, &spans),
            &spans,
        );
        assert_eq!(out.left, out.right, "the voice is centred");
        assert_eq!(out.left[0], 0.0);
        assert!(out.left[out.left.len() - 1].abs() < 1e-4);
    }
}
