//! The synthesiser: plays a [`Score`] as 48 kHz stereo.
//!
//! - **Pads**: every chord note is three additive voices (eight harmonics
//!   falling gently, the first six those the composer's roughness model
//!   assumes), detuned by a few cents, each drifting slowly in pitch and level
//!   and placed in the stereo field. A note held from one chord to the next
//!   keeps sounding; the others cross-fade over 4 to 7 s (longer when deeper),
//!   so there is never a gap.
//! - **Drone**: the tonic and its fifth, two unequal voices each, a fraction
//!   of a cent apart (they beat over half a minute, never throb), in a darker
//!   timbre.
//! - **Glints**: now and then, in the voice's longer silences, one chord tone
//!   an octave up, rising over two seconds and fading over nine: a breath of
//!   light, never a melody. Derived from the score and its seed.
//! - **Colour**: the pads go through a 24 dB/octave low-pass whose cutoff
//!   follows the arc's tension (about 800 Hz at the floor, 3.2 kHz at the
//!   lightest, `C22`), breathes with the swell and dips under the voice.
//! - **Arc**: tense, the pads lead, brighter and a little louder; deep, they
//!   step back behind the drone, darker and softer (`C18`, `C19`).
//! - **Room for the beat**: a narrow hole in the music around the beat's
//!   carrier, so a monaural or isochronic envelope stays deep (`C10`) and a
//!   binaural ear hears its own tone only (`C6`).
//! - **Swell**: a breath every `swell_seconds` (inhale 40 %, exhale 60 %),
//!   a ±1.5 dB level and ±20 % cutoff movement (`C12`). Where the score
//!   paces the breath (cardiac coherence), its cycles start with
//!   the pacer and it turns into a guide one can follow with the eyes
//!   closed: ±[`GUIDE_SWELL_DB`], ±45 % cutoff, the sea rising on the
//!   inhale; it comes in over one breath and leaves over one.
//! - **Space**: an eight-line feedback delay network reverb (5.5 s, damped).
//! - **Air**: a pink-brown noise bed, low-passed (darker when deeper), rising
//!   and falling like a distant sea.
//! - **Beat**: last, never through the reverb, the binaural pair (one exact
//!   sine per ear, its phase the integral of `carrier ± beat/2`, S4), the
//!   monaural pair, or the isochronic pulse, `level_db` under the music.
//!
//! Everything is a pure function of the score: the same score gives the same
//! samples.

use std::f64::consts::PI;

use super::arc::Arc;
use super::dsp::{
    DcBlock, Drift, LowPass, LowPass4, Noise, Notch, Reverb, Wavetable, db, fade_gain, phase_step,
    rise,
};
use super::harmony::PARTIALS;
use super::pcm::{SESSION_RATE, Stereo};
use super::pitch::{Midi, hz, pitch_class};
use super::random::Rng;
use super::score::{Beat, BeatPoint, Score};

/// Frames between two control updates (envelopes, drift, filter).
const BLOCK: usize = 64;

/// The music's nominal level before the mix, RMS per channel (−24 dBFS).
pub const MUSIC_RMS_DB: f64 = -24.0;

/// Where the noise bed's low-pass sits at the lightest tension, Hz; it
/// darkens with the pads.
const NOISE_CUTOFF: f64 = 2_400.0;

/// Where a voice is summed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bus {
    /// Pads and glints: filtered by the tension.
    Pads,
    /// The drone: already dark, unfiltered.
    Drone,
}

/// Which waveform a voice reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Timbre {
    Pad,
    Drone,
    Glint,
}

/// One oscillator with its envelope.
#[derive(Debug, Clone)]
struct Voice {
    /// First and last frame where it may sound.
    first: usize,
    last: usize,
    /// Attack from `.0` to `.1` seconds, release likewise.
    attack: (f64, f64),
    release: (f64, f64),
    hz: f64,
    phase: u32,
    left: f32,
    right: f32,
    amp: f64,
    timbre: Timbre,
    bus: Bus,
    drift: Drift,
    shimmer: Drift,
    rng: Rng,
    /// Gain at the end of the last block, where the next one starts.
    gain: f32,
}

impl Voice {
    fn envelope(&self, t: f64) -> f64 {
        let up = if self.attack.1 > self.attack.0 {
            rise((t - self.attack.0) / (self.attack.1 - self.attack.0))
        } else if t >= self.attack.0 {
            1.0
        } else {
            0.0
        };
        let down = if self.release.1 > self.release.0 {
            1.0 - rise((t - self.release.0) / (self.release.1 - self.release.0))
        } else if t < self.release.0 {
            1.0
        } else {
            0.0
        };
        up * down
    }
}

/// Constant-power gains for `pan` in −1 (left)..1 (right).
fn pan_gains(pan: f64) -> (f32, f32) {
    let a = (pan.clamp(-1.0, 1.0) + 1.0) * PI / 4.0;
    (a.cos() as f32, a.sin() as f32)
}

/// Renders the score: stereo, 48 kHz, as long as its arc. A convenience over
/// [`Renderer`] for short scores and tests: a long session should be played
/// block by block instead, its memory bounded.
pub fn render(score: &Score) -> Stereo {
    let mut renderer = Renderer::new(score);
    let frames = renderer.frames();
    let mut left = vec![0.0f32; frames];
    let mut right = vec![0.0f32; frames];
    let mut at = 0;
    while at < frames {
        let n = renderer.next_block(&mut left[at..], &mut right[at..]);
        if n == 0 {
            break;
        }
        at += n;
    }
    Stereo {
        rate: SESSION_RATE,
        left,
        right,
    }
}

/// The waveforms of the voices.
struct Tables {
    pad: Wavetable,
    drone: Wavetable,
    glint: Wavetable,
}

/// The beat's generator: its phases, and the music's level it follows.
struct BeatState<'a> {
    curve: Curve<'a>,
    carrier: f64,
    level: f64,
    low: f64,
    high: f64,
    pulse: f64,
    /// The music's mean square before the fades, followed over seconds.
    music: Option<f64>,
}

/// Plays a score block by block, in bounded memory: whatever the sizes the
/// caller asks for, the samples are the same as [`render`]'s.
///
/// The music is played at a fixed design level, about [`MUSIC_RMS_DB`]; the
/// beat follows the music's own level (before the fades, over a few
/// seconds), `level_db` under it.
pub struct Renderer<'a> {
    score: &'a Score,
    rate: f64,
    total: f64,
    frames: usize,
    /// Frames rendered into `block` so far (multiples of [`BLOCK`]).
    rendered: usize,
    block: [[f32; BLOCK]; 2],
    /// Frames of `block` not yet handed out, from `block_at`.
    block_len: usize,
    block_at: usize,
    tables: Tables,
    waiting: std::vec::IntoIter<Voice>,
    next: Option<Voice>,
    active: Vec<Voice>,
    lowpass: [LowPass4; 2],
    reverb: Reverb,
    noise: [Noise; 2],
    noise_filter: [LowPass; 2],
    sea: (f64, f64),
    dc: [DcBlock; 2],
    /// A hole in the music around the beat's carrier, two
    /// sections per channel (`C6`, `C10`).
    hole: Option<[[Notch; 2]; 2]>,
    speaking: f64,
    speech_glide: f64,
    beat: Option<BeatState<'a>>,
    /// The breath guide's air, its colour and its rumble taken out
    ///.
    guide: [(Noise, LowPass, DcBlock); 2],
    /// The breath guide's two bells, in their own large room.
    bells: Bells,
}

/// The quality of the hole the music leaves around the beat's carrier: two
/// sections, about −14 dB within 13 Hz of it, −6 dB at 25 Hz. Music sounding
/// at the carrier's pitch would fill in a monaural or isochronic envelope
/// (`C10`) and pull a binaural ear's tone off its frequency (`C6`).
const HOLE_Q: f64 = 4.0;

/// Seconds over which the beat follows the music's level.
const FOLLOW_SECONDS: f64 = 3.0;

/// The music's gain at its design level (−2 dB): the body of a session sits
/// within a few dB of [`MUSIC_RMS_DB`] per channel, its peaks under −8 dBFS
/// (measured over keys, modes and practices). The mix sets the final level.
const DESIGN_GAIN: f32 = 0.794;

impl<'a> Renderer<'a> {
    /// Ready to play `score` from its first frame.
    pub fn new(score: &'a Score) -> Self {
        let rate = f64::from(SESSION_RATE);
        let total = score.arc.seconds().max(0.0);
        let frames = (total * rate).round() as usize;
        let mut voices = voices(score, rate);
        voices.sort_by_key(|v| v.first);
        let tables = Tables {
            pad: {
                let mut partials = PARTIALS.to_vec();
                partials.extend([0.05, 0.03]);
                Wavetable::harmonic(&partials)
            },
            drone: Wavetable::harmonic(&[1.0, 0.4, 0.15, 0.06, 0.02]),
            glint: Wavetable::harmonic(&[1.0, 0.1, 0.04]),
        };
        let mut rng = Rng::stream(score.seed, "texture");
        let brown = if score.fade_out >= 60.0 { 0.3 } else { 0.45 };
        let sea = (rng.range(0.0, 2.0 * PI), rng.range(0.0, 2.0 * PI));
        let beat = match &score.beat {
            Beat::None => None,
            Beat::Binaural {
                carrier_hz,
                points,
                level_db,
            }
            | Beat::Monaural {
                carrier_hz,
                points,
                level_db,
            }
            | Beat::Isochronic {
                carrier_hz,
                points,
                level_db,
            } => (!points.is_empty()).then(|| BeatState {
                curve: Curve { points, at: 0 },
                carrier: *carrier_hz,
                level: db(*level_db),
                low: 0.0,
                high: 0.0,
                pulse: 0.0,
                music: None,
            }),
        };
        let mut waiting = voices.into_iter();
        let next = waiting.next();
        Self {
            score,
            rate,
            total,
            frames,
            rendered: 0,
            block: [[0.0; BLOCK]; 2],
            block_len: 0,
            block_at: 0,
            tables,
            waiting,
            next,
            active: Vec::new(),
            lowpass: [LowPass4::default(), LowPass4::default()],
            reverb: Reverb::new(5.5, 0.45, rate),
            noise: [
                Noise::new(Rng::stream(score.seed, "noise-left"), brown),
                Noise::new(Rng::stream(score.seed, "noise-right"), brown),
            ],
            noise_filter: [
                LowPass::new(NOISE_CUTOFF, 0.6, rate),
                LowPass::new(NOISE_CUTOFF, 0.6, rate),
            ],
            sea,
            dc: [DcBlock::new(20.0, rate), DcBlock::new(20.0, rate)],
            hole: score.beat.carrier_hz().map(|carrier_hz| {
                let notch = || Notch::new(carrier_hz, HOLE_Q, rate);
                [[notch(), notch()], [notch(), notch()]]
            }),
            speaking: 0.0,
            speech_glide: 1.0 - (-(BLOCK as f64) / (1.2 * rate)).exp(),
            beat,
            bells: Bells::new(score, rate),
            guide: ["guide-left", "guide-right"].map(|label| {
                (
                    Noise::new(Rng::stream(score.seed, label), 0.2),
                    LowPass::new(GUIDE_CUTOFF.0, 0.7, rate),
                    DcBlock::new(150.0, rate),
                )
            }),
        }
    }

    /// The session's length in frames.
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// Frames handed out so far.
    pub fn position(&self) -> usize {
        self.rendered - (self.block_len - self.block_at)
    }

    /// Fills the start of `left` and `right` with the next frames, and says
    /// how many (0 once the session is over).
    pub fn next_block(&mut self, left: &mut [f32], right: &mut [f32]) -> usize {
        let wanted = left.len().min(right.len());
        let mut done = 0;
        while done < wanted {
            if self.block_at == self.block_len {
                if self.rendered >= self.frames {
                    break;
                }
                self.render_block();
            }
            let n = (self.block_len - self.block_at).min(wanted - done);
            let from = self.block_at;
            left[done..done + n].copy_from_slice(&self.block[0][from..from + n]);
            right[done..done + n].copy_from_slice(&self.block[1][from..from + n]);
            self.block_at += n;
            done += n;
        }
        done
    }

    /// Plays the next control block (up to [`BLOCK`] frames) into `block`.
    fn render_block(&mut self) {
        let score = self.score;
        let rate = self.rate;
        let start = self.rendered;
        let n = BLOCK.min(self.frames - start);
        let end = start + n;
        let (t0, t1) = (start as f64 / rate, end as f64 / rate);
        while self.next.as_ref().is_some_and(|v| v.first < end) {
            if let Some(v) = self.next.take() {
                self.active.push(v);
            }
            self.next = self.waiting.next();
        }
        let mut pads = [[0.0f32; BLOCK]; 2];
        let mut drone = [[0.0f32; BLOCK]; 2];
        for v in &mut self.active {
            let cents = v.drift.step(&mut v.rng);
            let level = v.shimmer.step(&mut v.rng);
            let step = phase_step(v.hz * (cents / 1200.0).exp2(), rate);
            let g1 = (v.envelope(t1) * v.amp * db(level)) as f32;
            let g0 = v.gain;
            v.gain = g1;
            let table = match v.timbre {
                Timbre::Pad => &self.tables.pad,
                Timbre::Drone => &self.tables.drone,
                Timbre::Glint => &self.tables.glint,
            };
            let [l, r] = match v.bus {
                Bus::Pads => &mut pads,
                Bus::Drone => &mut drone,
            };
            let from = v.first.saturating_sub(start).min(n);
            let dg = (g1 - g0) / n as f32;
            let mut g = g0 + dg * from as f32;
            for i in from..n {
                let s = table.at(v.phase) * g;
                v.phase = v.phase.wrapping_add(step);
                l[i] += s * v.left;
                r[i] += s * v.right;
                g += dg;
            }
        }
        self.active.retain(|v| v.last >= end);

        // Control: tension, breath, the voice.
        let tension = score.arc.tension_at(t0);
        let target = if score.speaking_at(t0) { 1.0 } else { 0.0 };
        self.speaking += (target - self.speaking) * self.speech_glide;
        // Cycles counted from the pacer when there is one, so that its first
        // inhale starts with it.
        let origin = score.pacer.map_or(0.0, |p| p.start);
        let (b0, b1) = (
            breath(t0 - origin, score.swell_seconds),
            breath(t1 - origin, score.swell_seconds),
        );
        let (g0, g1) = (guiding(score, t0), guiding(score, t1));
        let cutoff =
            cutoff(tension) * (1.0 + (0.2 + 0.25 * g0) * b0) * (1.0 - 0.25 * self.speaking);
        for f in &mut self.lowpass {
            f.tune(cutoff, rate);
        }
        for f in &mut self.noise_filter {
            f.tune(NOISE_CUTOFF * (cutoff / 3_200.0).sqrt(), 0.6, rate);
        }
        let swell = |b: f64, g: f64| db((1.5 + (GUIDE_SWELL_DB - 1.5) * g) * b) as f32;
        // Tense, the pads lead and the whole is a little louder; deep, the
        // pads step back behind the drone (C18, C22). The drone stays level:
        // its low partials, close together, are the roughest part of the
        // sound, and the deep phases must not grow rougher (C17).
        let deep = depth(&score.arc, t0);
        let pads_level = db(PADS_DB.0 + (PADS_DB.1 - PADS_DB.0) * deep) as f32;
        let presence = db(PRESENCE_DB.0 + (PRESENCE_DB.1 - PRESENCE_DB.0) * deep) as f32;
        let (s0, s1) = (swell(b0, g0), swell(b1, g1));
        let (f0, f1) = (fade(score, self.total, t0), fade(score, self.total, t1));
        // The sea breathes with the guide: air drawn in, let out.
        let (n0, n1) = (
            sea_level(t0, self.sea) * (1.0 + 0.6 * g0 * b0) as f32,
            sea_level(t1, self.sea) * (1.0 + 0.6 * g1 * b1) as f32,
        );
        // The guide: air drawn in, brighter and fuller, over the 4 s of the
        // inhale; let out over the 6 s of the exhale. Its level never follows
        // the arc or the voice, so every breath sounds the same.
        let (in0, in1) = (0.5 + 0.5 * b0, 0.5 + 0.5 * b1);
        let guide_level = |g: f64, full: f64| (GUIDE_GAIN * g * (0.12 + 0.88 * full)) as f32;
        let (a0, a1) = (guide_level(g0, in0), guide_level(g1, in1));
        if g0 > 0.0 || g1 > 0.0 {
            let colour = GUIDE_CUTOFF.0 * (GUIDE_CUTOFF.1 / GUIDE_CUTOFF.0).powf(in0);
            for (_, filter, _) in &mut self.guide {
                filter.tune(colour, 0.7, rate);
            }
        }

        let mut energy = 0.0f64;
        for i in 0..n {
            let x = i as f32 / n as f32;
            let s = s0 + (s1 - s0) * x;
            let pl = self.lowpass[0].next(pads[0][i] * s * pads_level);
            let pr = self.lowpass[1].next(pads[1][i] * s * pads_level);
            let dry_l = pl + drone[0][i] * (0.5 + 0.5 * s);
            let dry_r = pr + drone[1][i] * (0.5 + 0.5 * s);
            let (wl, wr) = self.reverb.next(dry_l, dry_r);
            let sea = n0 + (n1 - n0) * x;
            let nl = self.noise_filter[0].next(self.noise[0].sample()) * sea;
            let nr = self.noise_filter[1].next(self.noise[1].sample()) * sea;
            let f = f0 + (f1 - f0) * x;
            let gain = DESIGN_GAIN * presence;
            let mut l = self.dc[0].next((0.8 * dry_l + 0.55 * wl + nl) * gain);
            let mut r = self.dc[1].next((0.8 * dry_r + 0.55 * wr + nr) * gain);
            if let Some([[l0, l1], [r0, r1]]) = &mut self.hole {
                l = l1.next(l0.next(l));
                r = r1.next(r0.next(r));
            }
            let a = a0 + (a1 - a0) * x;
            if a > 0.0 {
                let [gl, gr] = &mut self.guide;
                l += a * gl.2.next(gl.1.next(gl.0.sample()));
                r += a * gr.2.next(gr.1.next(gr.0.sample()));
            }
            if let Some((bl, br)) = self.bells.next(start + i) {
                l += bl;
                r += br;
            }
            energy += 0.5 * (f64::from(l) * f64::from(l) + f64::from(r) * f64::from(r));
            self.block[0][i] = l * f;
            self.block[1][i] = r * f;
        }
        if let Some(beat) = &mut self.beat {
            add_beat(
                beat,
                score,
                self.total,
                rate,
                start,
                energy / n as f64,
                &mut self.block,
                n,
            );
        }
        self.rendered = end;
        self.block_len = n;
        self.block_at = 0;
    }
}

/// A bell of the breath guide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bell {
    /// The inhale starts: a small bright bell, the tonic up high.
    In,
    /// The exhale starts: a letting go more than a signal, a low, round,
    /// soft bowl on the fifth, slowly beating, swelling in, heard mostly
    /// through its room.
    Out,
}

impl Bell {
    /// Its partials: ratio to the fundamental, level, decay (seconds).
    fn partials(self) -> &'static [(f64, f64, f64)] {
        match self {
            Bell::In => &[
                (1.0, 1.0, 2.2),
                (2.76, 0.32, 1.1),
                (5.40, 0.12, 0.55),
                (8.93, 0.05, 0.3),
            ],
            Bell::Out => &[(1.0, 1.0, 4.5), (1.004, 0.7, 4.5), (2.0, 0.12, 2.0)],
        }
    }

    /// Its level against the inhale's bell.
    fn level(self) -> f64 {
        match self {
            Bell::In => 1.0,
            Bell::Out => 0.5,
        }
    }

    /// How long its touch takes, seconds: a strike, or a swell.
    fn touch(self) -> f64 {
        match self {
            Bell::In => 0.004,
            Bell::Out => 0.08,
        }
    }

    /// How much of it is heard dry, the rest through its room.
    pub fn dry(self) -> f32 {
        match self {
            Bell::In => 0.35,
            Bell::Out => 0.12,
        }
    }

    /// The bell at `f` Hz, `age` seconds after it starts, at its own level.
    pub fn ring(self, f: f64, age: f64) -> f64 {
        // Never a click: a 4 ms strike, or an 80 ms swell.
        let touch = 0.5 - 0.5 * (PI * (age / self.touch()).min(1.0)).cos();
        let ring: f64 = self
            .partials()
            .iter()
            .map(|(ratio, level, decay)| {
                level * (-age / decay).exp() * (2.0 * PI * f * ratio * age).sin()
            })
            .sum();
        BELL_GAIN * self.level() * touch * ring
    }
}

/// The level of the guide's bells, before their room.
const BELL_GAIN: f64 = 0.09;

/// How long a bell is played, seconds: its longest decay several times.
pub const BELL_SECONDS: f64 = 9.0;

/// The breath guide's bells: one as each inhale starts, another as each
/// exhale starts, over every whole breath of the pacer, mostly heard
/// through a large room of their own.
#[derive(Debug, Clone)]
struct Bells {
    rate: f64,
    /// Every strike, in order: its first frame, which bell, its pitch.
    strikes: Vec<(usize, Bell, f64)>,
    next: usize,
    active: Vec<(usize, Bell, f64)>,
    room: Reverb,
}

impl Bells {
    fn new(score: &Score, rate: f64) -> Self {
        let mut strikes = Vec::new();
        if let Some(p) = score.pacer {
            let period = score.swell_seconds.max(1.0);
            let high = hz(note_of(score.key.tonic, 72));
            let low = exhale_bell_hz(score);
            let mut t = p.start;
            while t + period <= p.end + 1e-9 {
                strikes.push(((t * rate) as usize, Bell::In, high));
                strikes.push((((t + 0.4 * period) * rate) as usize, Bell::Out, low));
                t += period;
            }
        }
        Self {
            rate,
            strikes,
            next: 0,
            active: Vec::new(),
            room: Reverb::new(8.0, 0.3, rate),
        }
    }

    /// The bells at `frame`, stereo, or `None` when none was ever struck.
    fn next(&mut self, frame: usize) -> Option<(f32, f32)> {
        if self.strikes.is_empty() {
            return None;
        }
        while let Some(&strike) = self.strikes.get(self.next)
            && strike.0 <= frame
        {
            self.active.push(strike);
            self.next += 1;
        }
        let rate = self.rate;
        self.active
            .retain(|(at, ..)| ((frame - at) as f64) < BELL_SECONDS * rate);
        let (mut wet, mut near) = (0.0f32, 0.0f32);
        for &(at, bell, f) in &self.active {
            let age = (frame - at) as f64 / rate;
            let v = bell.ring(f, age) as f32;
            wet += v;
            near += bell.dry() * v;
        }
        let (wl, wr) = self.room.next(wet, wet);
        Some((near + wl, near + wr))
    }
}

/// The exhale's bowl: the fifth from middle C up, under the inhale's bell
/// and clear of the drone's partials, an octave higher where it would sound
/// the beat's carrier, which the music leaves room for (`C6`).
fn exhale_bell_hz(score: &Score) -> f64 {
    let low = hz(note_of((score.key.tonic + 7) % 12, 60));
    match score.beat.carrier_hz() {
        Some(c) if (low / c).log2().abs() < 0.1 => 2.0 * low,
        _ => low,
    }
}

/// The note of pitch class `pc` at or just above `low`.
pub fn note_of(pc: u8, low: Midi) -> Midi {
    (low..low.saturating_add(12))
        .find(|n| pitch_class(*n) == pc % 12)
        .unwrap_or(low)
}

/// The breath guide's level when the lungs are full: heard
/// clearly over the music, never over the voice.
pub const GUIDE_GAIN: f64 = 0.25;

/// How much a sound alone steps back while it guides the breath, dB: the
/// guide adds to the music, and one ambiance is as loud as another.
pub const GUIDED_DB: f64 = -3.5;

/// The breath guide's colour, Hz: its low-pass empty and full.
pub const GUIDE_CUTOFF: (f64, f64) = (300.0, 1_400.0);

/// How far the swell, where the score paces the breath, moves the level, dB
/// either way: enough to follow with the eyes closed.
pub const GUIDE_SWELL_DB: f64 = 5.0;

/// How much the swell guides the breath at `t`, 0..1: 0 outside the pacer,
/// rising over its first breath and falling over its last.
pub fn guiding(score: &Score, t: f64) -> f64 {
    let Some(p) = score.pacer else {
        return 0.0;
    };
    if t <= p.start || t >= p.end {
        return 0.0;
    }
    let ramp = score.swell_seconds.max(1e-9);
    let x = ((t - p.start) / ramp)
        .min((p.end - t) / ramp)
        .clamp(0.0, 1.0);
    0.5 - 0.5 * (PI * x).cos()
}

/// The breath at `t`: −1 (empty) to 1 (full), rising over 40 % of the period
/// and falling over 60 %, with a smooth turn at both ends.
pub fn breath(t: f64, period: f64) -> f64 {
    if period <= 0.0 {
        return 0.0;
    }
    let p = (t / period).rem_euclid(1.0);
    let up = if p < 0.4 {
        0.5 - 0.5 * (PI * p / 0.4).cos()
    } else {
        0.5 + 0.5 * (PI * (p - 0.4) / 0.6).cos()
    };
    2.0 * up - 1.0
}

/// The pads' cutoff for a tension: 800 Hz at the floor (0.1), 3.2 kHz at
/// 0.35, exponential in between.
fn cutoff(tension: f64) -> f64 {
    (800.0 * 4f64.powf((tension - 0.1) / 0.25)).clamp(500.0, 4_000.0)
}

// How the sound carries the arc (`C18`, `C19`), each pair from the lightest
// tension (0.35) to the deepest (0.1), with the cutoff above: brighter and a
// little louder when tense, darker and softer when deep (`C22`), within the
// loudness range (`C25`).

/// The pads' level, dB.
const PADS_DB: (f64, f64) = (1.0, -1.0);
/// The whole music's level, dB.
const PRESENCE_DB: (f64, f64) = (0.75, -0.75);

/// The session's fade in and out at `t`.
fn fade(score: &Score, total: f64, t: f64) -> f32 {
    let up = if score.fade_in > 0.0 {
        fade_gain(t / score.fade_in)
    } else {
        1.0
    };
    let down = if score.fade_out > 0.0 {
        fade_gain((total - t) / score.fade_out)
    } else {
        1.0
    };
    (up * down) as f32
}

/// The noise bed's level at `t`: two slow waves, like a distant sea.
fn sea_level(t: f64, (a, b): (f64, f64)) -> f32 {
    let wave = 0.6 * (2.0 * PI * t / 13.7 + a).sin() + 0.4 * (2.0 * PI * t / 21.3 + b).sin();
    (0.09 * (0.8 + 0.2 * wave)) as f32
}

/// How deep the arc is at `t`, 0..1.
fn depth(arc: &Arc, t: f64) -> f64 {
    ((0.35 - arc.tension_at(t)) / 0.25).clamp(0.0, 1.0)
}

/// Every voice of the session: pads, drone, glints.
fn voices(score: &Score, rate: f64) -> Vec<Voice> {
    let total = score.arc.seconds();
    let mut rng = Rng::stream(score.seed, "voices");
    let step = BLOCK as f64 / rate;
    let frame = |t: f64| ((t * rate).max(0.0) as usize).min((total * rate) as usize);
    let mut voices = Vec::new();
    let mut make = |rng: &mut Rng,
                    note_hz: f64,
                    attack: (f64, f64),
                    release: (f64, f64),
                    amp: f64,
                    pan: f64,
                    timbre: Timbre,
                    bus: Bus,
                    drift_cents: f64| {
        let (left, right) = pan_gains(pan);
        let mut own = Rng::new(rng.next_u64());
        let drift = Drift::new(&mut own, drift_cents, 7.0, step);
        let shimmer = Drift::new(&mut own, 1.0, 9.0, step);
        voices.push(Voice {
            first: frame(attack.0),
            last: frame(release.1.max(release.0)),
            attack,
            release,
            hz: note_hz,
            phase: own.next_u64() as u32,
            left,
            right,
            amp,
            timbre,
            bus,
            drift,
            shimmer,
            rng: own,
            gain: 0.0,
        });
    };

    // Pads: notes held across chords keep sounding.
    struct Held {
        note: Midi,
        start: f64,
        end: f64,
        voices_in_chord: usize,
    }
    let mut held: Vec<Held> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for chord in &score.chords {
        let mut still = Vec::new();
        for &note in &chord.notes {
            if let Some(i) = open.iter().copied().find(|i| held[*i].note == note) {
                held[i].end = chord.end();
                still.push(i);
            } else {
                held.push(Held {
                    note,
                    start: chord.start,
                    end: chord.end(),
                    voices_in_chord: chord.notes.len(),
                });
                still.push(held.len() - 1);
            }
        }
        open = still;
    }
    let crossfade = |b: f64| 4.0 + 3.0 * depth(&score.arc, b);
    for h in &held {
        let attack = if h.start <= 0.0 {
            (0.0, 0.0)
        } else {
            let x = crossfade(h.start);
            (h.start - 0.5 * x, h.start + 0.5 * x)
        };
        let release = if h.end >= total - 1e-9 {
            (total + 1.0, total + 1.0)
        } else {
            let x = crossfade(h.end);
            (h.end - 0.5 * x, h.end + 0.5 * x)
        };
        // A little darker up high: −3 dB per octave above C4.
        let tilt = 0.5f64.powf((f64::from(h.note) - 60.0) / 24.0);
        let amp = 0.05 * tilt * (4.0 / h.voices_in_chord.max(1) as f64).sqrt();
        let base_pan = ((f64::from(h.note) - 60.0) / 12.0 * 0.25).clamp(-0.3, 0.3);
        for (k, side) in [-1.0, 0.0, 1.0].into_iter().enumerate() {
            let cents = 4.0 * side + rng.range(-1.0, 1.0);
            let pan = (base_pan + 0.4 * side + rng.range(-0.1, 0.1)).clamp(-0.8, 0.8);
            let amp = if k == 1 { amp } else { amp * 0.8 };
            make(
                &mut rng,
                hz(h.note) * (cents / 1200.0).exp2(),
                attack,
                release,
                amp,
                pan,
                Timbre::Pad,
                Bus::Pads,
                3.0,
            );
        }
    }

    // Drone: tonic and fifth, two unequal voices each, so close in pitch
    // that they only beat over half a minute or more: no throb.
    for (i, &note) in score.drone.iter().enumerate() {
        let amp = if i == 0 { 0.055 } else { 0.035 };
        for (side, share) in [(-1.0f64, 1.0), (1.0, 0.45)] {
            make(
                &mut rng,
                hz(note) * (0.4 * side / 1200.0).exp2(),
                (0.0, 0.0),
                (total + 1.0, total + 1.0),
                amp * share,
                0.15 * side,
                Timbre::Drone,
                Bus::Drone,
                0.5,
            );
        }
    }

    // Glints in the voice's longer silences.
    for (t, note, pan) in glints(score) {
        let tension = score.arc.tension_at(t);
        make(
            &mut rng,
            hz(note),
            (t, t + 1.8),
            (t + 1.8, t + 10.8),
            0.03 * (0.6 + 1.6 * tension),
            pan,
            Timbre::Glint,
            Bus::Pads,
            2.0,
        );
    }
    voices
}

/// When, which note and where: glints in silences of 8 s or more, away from
/// the fades.
fn glints(score: &Score) -> Vec<(f64, Midi, f64)> {
    let mut rng = Rng::stream(score.seed, "glints");
    let total = score.arc.seconds();
    let (low, high) = (score.fade_in + 3.0, total - score.fade_out - 12.0);
    let mut speech = score.speech.clone();
    speech.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut gaps = Vec::new();
    let mut at = low;
    for s in &speech {
        if s.start > at {
            gaps.push((at, s.start.min(high)));
        }
        at = at.max(s.end);
    }
    gaps.push((at, high));
    let mut found = Vec::new();
    for (a, b) in gaps {
        if b - a < 8.0 {
            continue;
        }
        let mut t = a + rng.range(1.5, 2.5);
        while t + 6.0 < b {
            if rng.unit() < 0.7
                && let Some(chord) = score.chord_at(t)
                && !chord.notes.is_empty()
            {
                let mut note = chord.notes[rng.below(chord.notes.len())] + 12;
                while note > 81 {
                    note -= 12;
                }
                found.push((t, note, rng.range(-0.5, 0.5)));
            }
            t += rng.range(13.0, 22.0);
        }
    }
    found
}

/// Follows a beat's curve sample by sample without searching it again.
struct Curve<'a> {
    points: &'a [BeatPoint],
    at: usize,
}

impl Curve<'_> {
    fn hz(&mut self, t: f64) -> f64 {
        let p = self.points;
        while self.at + 1 < p.len() && p[self.at + 1].at <= t {
            self.at += 1;
        }
        match (p.get(self.at), p.get(self.at + 1)) {
            (Some(a), _) if t <= a.at => a.hz,
            (Some(a), Some(b)) if b.at > a.at => a.hz + (b.hz - a.hz) * (t - a.at) / (b.at - a.at),
            (Some(a), _) => a.hz,
            _ => 0.0,
        }
    }
}

/// Adds one block of the beat under the music, faded with it, its level
/// following the music's (`mean_square`, this block's, before the fades).
#[allow(clippy::too_many_arguments)]
fn add_beat(
    beat: &mut BeatState<'_>,
    score: &Score,
    total: f64,
    rate: f64,
    start: usize,
    mean_square: f64,
    block: &mut [[f32; BLOCK]; 2],
    n: usize,
) {
    let follow = 1.0 - (-(n as f64) / (FOLLOW_SECONDS * rate)).exp();
    let before = beat.music.unwrap_or(mean_square);
    let after = before + (mean_square - before) * follow;
    beat.music = Some(after);
    // The beat's RMS per channel, `level` under the music's.
    let (r0, r1) = (before.sqrt() * beat.level, after.sqrt() * beat.level);
    let dt = 1.0 / rate;
    let tau = 2.0 * PI;
    let carrier = beat.carrier;
    for i in 0..n {
        let t = (start + i) as f64 * dt;
        let hz = beat.curve.hz(t);
        let f = f64::from(fade(score, total, t));
        let rms = r0 + (r1 - r0) * i as f64 / n as f64;
        let (l, r) = match score.beat {
            Beat::Binaural { .. } => {
                let a = std::f64::consts::SQRT_2 * rms;
                (a * beat.low.sin(), a * beat.high.sin())
            }
            Beat::Monaural { .. } => {
                let v = rms * (beat.low.sin() + beat.high.sin());
                (v, v)
            }
            _ => {
                // A raised-cosine pulse at the beat rate on the carrier.
                let envelope = 0.5 - 0.5 * (tau * beat.pulse).cos();
                let v = rms / (3.0f64 / 16.0).sqrt() * envelope * beat.low.sin();
                (v, v)
            }
        };
        block[0][i] += (l * f) as f32;
        block[1][i] += (r * f) as f32;
        // Exact phase: the integral of the instantaneous frequency.
        let half = if matches!(score.beat, Beat::Isochronic { .. }) {
            0.0
        } else {
            0.5 * hz
        };
        beat.low = (beat.low + tau * (carrier - half) * dt) % tau;
        beat.high = (beat.high + tau * (carrier + half) * dt) % tau;
        beat.pulse = (beat.pulse + hz * dt).fract();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::arc::Phase;
    use crate::domain::compose::{Practice, Request, compose};
    use crate::domain::score::{Listening, Span};

    fn score(seed: u64, practice: Practice, listening: Listening, seconds: f64) -> Score {
        let arc = Arc::standard(
            seconds,
            &[
                (Phase::Arrival, 0.1),
                (Phase::Induction, 0.3),
                (Phase::Work, 0.4),
                (Phase::Return, 0.2),
            ],
        )
        .expect("arc");
        compose(&Request {
            seed,
            listening,
            practice,
            arc,
            speech: vec![Span {
                start: 6.0,
                end: 12.0,
            }],
            mode: None,
        })
        .expect("composes")
    }

    #[test]
    fn a_coherence_breathes_audibly_in_4_and_out_6_inside_its_pacer_only() {
        // full at the end of the 4 s in (before the exhale's bowl),
        // empty at the cycle's start.
        // Over several scores: only two breaths fit after the pacer, and the
        // chords changing under them move the level too.
        let swings: Vec<(f64, f64)> = (3..9)
            .map(|seed| {
                let s = score(seed, Practice::Coherence, Listening::Speaker, 200.0);
                let pacer = s.pacer.expect("paced");
                let out = render(&s);
                let level = |t: f64| {
                    let (a, b) = (
                        ((t - 0.25) * 48_000.0) as usize,
                        ((t + 0.25) * 48_000.0) as usize,
                    );
                    let x = &out.left[a..b];
                    10.0 * (x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len() as f64)
                        .log10()
                };
                let swing = |cycles: std::ops::Range<usize>, origin: f64| {
                    let n = cycles.len() as f64;
                    cycles
                        .map(|k| {
                            let c = origin + 10.0 * k as f64;
                            level(c + 3.6) - 0.5 * (level(c) + level(c + 10.0))
                        })
                        .sum::<f64>()
                        / n
                };
                assert_eq!(guiding(&s, pacer.start - 1.0), 0.0);
                assert!((guiding(&s, 0.5 * (pacer.start + pacer.end)) - 1.0).abs() < 1e-9);
                (swing(3..12, pacer.start), swing(1..3, pacer.end))
            })
            .collect();
        let n = swings.len() as f64;
        let paced = swings.iter().map(|s| s.0).sum::<f64>() / n;
        let after = swings.iter().map(|s| s.1).sum::<f64>() / n;
        assert!(paced > 5.0, "the guide swings {paced:.1} dB");
        assert!(after < 4.0, "after the pacer, {after:.1} dB");
        assert!(
            after < paced - 1.2,
            "paced {paced:.1} dB, after {after:.1} dB"
        );
    }

    #[test]
    fn a_coherence_guide_is_clear_and_regular() {
        // the guide alone (no chords, no drone, no beat) breathes
        // the same way every cycle, full at the end of the 4 s in (before the exhale's bell), and stands out of the music.
        let s = score(5, Practice::Coherence, Listening::Speaker, 200.0);
        let pacer = s.pacer.expect("paced");
        let music = render(&s);
        let alone = render(&Score {
            chords: Vec::new(),
            drone: Vec::new(),
            beat: Beat::None,
            ..s.clone()
        });
        let level = |x: &Stereo, t: f64| {
            let (a, b) = (
                ((t - 0.25) * 48_000.0) as usize,
                ((t + 0.25) * 48_000.0) as usize,
            );
            let w = &x.left[a..b];
            10.0 * (w.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / w.len() as f64).log10()
        };
        let full: Vec<f64> = (3..12)
            .map(|k| level(&alone, pacer.start + 10.0 * k as f64 + 3.6))
            .collect();
        let empty: Vec<f64> = (3..12)
            .map(|k| level(&alone, pacer.start + 10.0 * k as f64 - 0.3))
            .collect();
        let swing: Vec<f64> = full.iter().zip(&empty).map(|(f, e)| f - e).collect();
        let body: f64 = (3..12)
            .map(|k| level(&music, pacer.start + 10.0 * k as f64 + 2.0))
            .sum::<f64>()
            / 9.0;
        let peak = full.iter().sum::<f64>() / 9.0;
        // The air: full against empty, bells and all.
        assert!(swing.iter().all(|d| *d > 5.0), "clear: {swing:?}");
        // The bells: each strike heard over the music, the inhale's and the
        // exhale's.
        // Measured at its own pitch (a Hann-windowed Fourier component over
        // half a second), just after its strike against just before.
        let tone = |x: &Stereo, at: f64, f: f64| {
            let (a, n) = ((at * 48_000.0) as usize, 24_000);
            let (mut re, mut im) = (0.0, 0.0);
            for i in 0..n {
                let w = 0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos();
                let v = w * f64::from(x.left[a + i]);
                let ph = 2.0 * PI * f * i as f64 / 48_000.0;
                re += v * ph.cos();
                im += v * ph.sin();
            }
            10.0 * (re * re + im * im + 1e-30).log10()
        };
        let high = hz(note_of(s.key.tonic, 72));
        let low = exhale_bell_hz(&s);
        let (inhale, exhale): (Vec<f64>, Vec<f64>) = (3..12)
            .map(|k| {
                let c = pacer.start + 10.0 * k as f64;
                (
                    tone(&music, c + 0.05, high) - tone(&music, c - 0.55, high),
                    tone(&music, c + 4.05, low) - tone(&music, c + 3.45, low),
                )
            })
            .unzip();
        let mean = |x: &[f64]| x.iter().sum::<f64>() / x.len() as f64;
        // The inhale's bell is a signal, every breath; the exhale's bowl, a
        // soft letting go: present on the whole, well under the bell.
        assert!(inhale.iter().all(|d| *d > 10.0), "inhale bells {inhale:?}");
        assert!(
            mean(&exhale) > 3.0 && mean(&exhale) < mean(&inhale) - 6.0,
            "exhale bowls {exhale:?}"
        );
        let spread = full.iter().cloned().fold(f64::MIN, f64::max)
            - full.iter().cloned().fold(f64::MAX, f64::min);
        assert!(
            spread < 1.5,
            "regular: every breath alike, {spread:.2} dB apart"
        );
        assert!(
            (-12.0..=-2.0).contains(&(peak - body)),
            "{:.1} dB under the music",
            peak - body
        );
    }

    /// The largest sample-to-sample jump of each 10 ms window, against the
    /// peak of that window and its neighbours: a click is a jump as large as
    /// the local signal itself.
    fn worst_jump(x: &[f32]) -> f32 {
        let w = 480;
        let peaks: Vec<f32> = x
            .chunks(w)
            .map(|c| c.iter().fold(0.0f32, |m, v| m.max(v.abs())))
            .collect();
        let mut worst = 0.0f32;
        for k in 0..peaks.len() {
            let local = peaks[k.saturating_sub(1)..(k + 2).min(peaks.len())]
                .iter()
                .fold(0.0f32, |m, v| m.max(*v));
            // From the window's first sample back to the previous window's last.
            let c = &x[(k * w).saturating_sub(1)..((k + 1) * w).min(x.len())];
            let jump = c.windows(2).fold(0.0f32, |m, p| m.max((p[1] - p[0]).abs()));
            // A small absolute floor: a jump below −90 dBFS is inaudible.
            worst = worst.max(jump / (local + 3e-5));
        }
        worst
    }

    #[test]
    fn s4_the_click_detector_finds_a_click() {
        let mut x: Vec<f32> = (0..48_000)
            .map(|i| 0.1 * (2.0 * PI * 200.0 * f64::from(i) / 48_000.0).sin() as f32)
            .collect();
        let clean = worst_jump(&x);
        for v in &mut x[24_000..] {
            *v += 0.08;
        }
        assert!(
            worst_jump(&x) > 2.0 * clean,
            "{} vs {clean}",
            worst_jump(&x)
        );
    }

    #[test]
    fn s4_no_click_anywhere_nor_at_the_ends() {
        for (seed, practice, listening) in [
            (1, Practice::Hypnosis, Listening::Headphones),
            (2, Practice::Meditation, Listening::Speaker),
            (3, Practice::Sleep, Listening::Speaker),
        ] {
            let s = score(seed, practice, listening, 36.0);
            assert!(s.chords.len() >= 2, "a chord change to listen to");
            let audio = render(&s);
            assert_eq!(audio.frames(), 36 * 48_000);
            for channel in [&audio.left, &audio.right] {
                let worst = worst_jump(channel);
                // A pure 1.2 kHz sine would reach 0.16; a step reaches ~1.
                assert!(worst < 0.2, "seed {seed}: jump ratio {worst}");
                assert!(channel[0].abs() < 1e-6, "starts from silence");
                assert!(channel[channel.len() - 1].abs() < 1e-4, "ends in silence");
                assert!(channel.iter().all(|v| v.is_finite() && v.abs() < 1.0));
            }
        }
    }

    #[test]
    fn s4_chord_changes_are_smooth() {
        let s = score(4, Practice::Hypnosis, Listening::Headphones, 40.0);
        let audio = render(&s);
        let rate = 48_000.0;
        for c in &s.chords[1..] {
            let at = (c.start * rate) as usize;
            let window = &audio.left[at - 4_800..at + 4_800];
            assert!(worst_jump(window) < 0.2);
            // No gap: the level around the change stays within 6 dB of the
            // level a few seconds before.
            let rms = |x: &[f32]| {
                (x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
            };
            let before = rms(&audio.left[at - 3 * 48_000..at - 2 * 48_000]);
            let during = rms(&audio.left[at - 2_400..at + 2_400]);
            assert!(during > before * 0.5, "{during} vs {before}");
        }
    }

    #[test]
    fn block_by_block_gives_the_same_samples_whatever_the_block_sizes() {
        let s = score(9, Practice::Meditation, Listening::Headphones, 12.0);
        let whole = render(&s);
        let mut renderer = Renderer::new(&s);
        assert_eq!(renderer.frames(), whole.frames());
        let (mut left, mut right) = (Vec::new(), Vec::new());
        let sizes = [1usize, 63, 64, 65, 1000, 4097, 7];
        let mut k = 0;
        loop {
            let size = sizes[k % sizes.len()];
            k += 1;
            let (mut l, mut r) = (vec![0.0; size], vec![0.0; size]);
            let n = renderer.next_block(&mut l, &mut r);
            if n == 0 {
                break;
            }
            left.extend_from_slice(&l[..n]);
            right.extend_from_slice(&r[..n]);
            assert_eq!(renderer.position(), left.len());
        }
        assert_eq!(left, whole.left);
        assert_eq!(right, whole.right);
    }

    #[test]
    fn rendering_is_deterministic() {
        let s = score(7, Practice::Meditation, Listening::Headphones, 20.0);
        let a = render(&s);
        let b = render(&s);
        assert_eq!(a, b);
        let other = render(&score(8, Practice::Meditation, Listening::Headphones, 20.0));
        assert_ne!(a.left, other.left);
    }

    /// Energy of `x` in a band, by a direct DFT over a few long frames.
    fn band_energy(x: &[f32], rate: f64, low: f64, high: f64) -> f64 {
        let n = 8_192;
        let mut total = 0.0;
        for frame in x.chunks_exact(n).step_by(4) {
            let mut bin = (low * n as f64 / rate).ceil() as usize;
            let last = (high * n as f64 / rate).floor() as usize;
            while bin <= last {
                let w = 2.0 * PI * bin as f64 / n as f64;
                let (mut re, mut im) = (0.0, 0.0);
                for (i, v) in frame.iter().enumerate() {
                    let hann = 0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos();
                    re += f64::from(*v) * hann * (w * i as f64).cos();
                    im -= f64::from(*v) * hann * (w * i as f64).sin();
                }
                total += re * re + im * im;
                bin += 4;
            }
        }
        total
    }

    /// `C10`, `C6`: the music leaves a hole around the beat's carrier (the
    /// tonic or the fifth, which the drone and the pads also sound).
    #[test]
    fn c10_the_music_leaves_room_around_the_carrier() {
        let s = score(4, Practice::Meditation, Listening::Speaker, 40.0);
        let Beat::Monaural {
            carrier_hz, points, ..
        } = &s.beat
        else {
            panic!("a monaural beat: {:?}", s.beat);
        };
        // The same beat, silent: only the music, with its hole.
        let holed = render(&Score {
            beat: Beat::Monaural {
                carrier_hz: *carrier_hz,
                points: points.clone(),
                level_db: -400.0,
            },
            ..s.clone()
        });
        let whole = render(&Score {
            beat: Beat::None,
            ..s.clone()
        });
        let body = 48_000 * 10..48_000 * 30;
        let near = |x: &[f32]| {
            band_energy(
                &x[body.clone()],
                48_000.0,
                carrier_hz - 6.0,
                carrier_hz + 6.0,
            )
        };
        let all = |x: &[f32]| band_energy(&x[body.clone()], 48_000.0, 60.0, 4_000.0);
        let without = 10.0 * (near(&whole.left) / all(&whole.left)).log10();
        let with = 10.0 * (near(&holed.left) / all(&holed.left)).log10();
        assert!(
            with < without - 15.0,
            "{without:.1} dB, {with:.1} dB with the hole"
        );
    }

    #[test]
    fn c21_little_harshness_against_the_body() {
        let s = score(5, Practice::Hypnosis, Listening::Speaker, 30.0);
        let audio = render(&s);
        let mid = audio.mid();
        let body = band_energy(&mid[48_000 * 8..48_000 * 24], 48_000.0, 100.0, 500.0);
        let harsh = band_energy(&mid[48_000 * 8..48_000 * 24], 48_000.0, 2_000.0, 5_000.0);
        let gap = 10.0 * (body / harsh).log10();
        assert!(gap > 20.0, "C21: 2–5 kHz only {gap:.1} dB under 100–500 Hz");
    }

    #[test]
    fn the_binaural_beat_has_one_exact_frequency_per_ear() {
        let s = score(6, Practice::Hypnosis, Listening::Headphones, 60.0);
        let carrier = s.beat.carrier_hz().expect("binaural");
        let beat = s.beat.hz_at(30.0).expect("hz");
        // The music does not depend on the beat: the difference is the beat.
        let with = render(&s);
        // The same beat, silent: the music keeps its hole at the carrier.
        let silent = match &s.beat {
            Beat::Binaural {
                carrier_hz, points, ..
            } => Beat::Binaural {
                carrier_hz: *carrier_hz,
                points: points.clone(),
                level_db: -400.0,
            },
            other => other.clone(),
        };
        let without = render(&Score {
            beat: silent,
            ..s.clone()
        });
        let only = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x - y).collect::<Vec<_>>();
        let audio = Stereo {
            rate: SESSION_RATE,
            left: only(&with.left, &without.left),
            right: only(&with.right, &without.right),
        };
        // Goertzel (Hann window) at the expected frequency of each ear,
        // against the other.
        let tone = |x: &[f32], f: f64| {
            let k = 2.0 * (2.0 * PI * f / 48_000.0).cos();
            let (mut a, mut b) = (0.0f64, 0.0f64);
            let n = x.len() as f64;
            for (i, v) in x.iter().enumerate() {
                let hann = 0.5 - 0.5 * (2.0 * PI * i as f64 / n).cos();
                (a, b) = (f64::from(*v) * hann + k * a - b, a);
            }
            (a * a + b * b - k * a * b).max(0.0).sqrt() * 2.0 / x.len() as f64
        };
        let part = 48_000 * 29..48_000 * 31;
        let left_low = tone(&audio.left[part.clone()], carrier - beat / 2.0);
        let left_high = tone(&audio.left[part.clone()], carrier + beat / 2.0);
        let right_high = tone(&audio.right[part.clone()], carrier + beat / 2.0);
        let right_low = tone(&audio.right[part], carrier - beat / 2.0);
        assert!(left_low > 100.0 * left_high, "{left_low} vs {left_high}");
        assert!(
            right_high > 100.0 * right_low,
            "{right_high} vs {right_low}"
        );
        // C8: 15 dB under the music.
        let rms = |x: &[f32]| {
            (x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
        };
        let body = 48_000 * 28..48_000 * 32;
        let level = 20.0 * (rms(&audio.left[body.clone()]) / rms(&without.left[body])).log10();
        assert!(
            (-17.0..=-13.0).contains(&level),
            "C8: beat at {level:.1} dB"
        );
    }
}
