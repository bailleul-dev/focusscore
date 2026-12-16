//! A sound alone, without a voice: an ambiance (the composer's music, to work
//! by, to breathe, to meditate, for hypnosis or to fall asleep, or brown
//! noise), endless, or as a pomodoro when it is one to work by, with a
//! binaural beat on headphones only.
//!
//! - **Endless**: an hour that loops without a seam (F2). The ambiance is
//!   played a little longer than the hour; its last [`SEAM_SECONDS`] are
//!   faded, at constant power, into its first ones, so the file's end runs
//!   on into its start.
//! - **Pomodoro**: one file, bells and pauses included (F1): four rounds of
//!   work, a pause between them and a long one at the end. During a pause
//!   the ambiance steps back by [`PAUSE_DB`]; a bell rings at each change
//!   and at the very end.
//! - **Beat** (F3): a binaural pair, [`BEAT_HZ`] on a [`CARRIER_HZ`]
//!   carrier, [`BEAT_UNDER_DB`] under the ambiance. Both tones fit a whole
//!   number of cycles in the hour, so the loop holds them too.
//!
//! Pure: the same request gives the same samples.

use std::f64::consts::PI;

use serde::{Deserialize, Serialize};

use super::arc::{Arc, Phase, Section};
use super::compose::{self, Practice, Request};
use super::dsp::{LowPass, Noise, db, rise};
use super::pcm::SESSION_RATE;
use super::random::Rng;
use super::score::{
    BEAT_HZ as BEAT_RANGE, Beat, CARRIER_HZ as CARRIER_RANGE, Listening, ScoreError,
};
use super::synth::{GUIDED_DB, MUSIC_RMS_DB, Renderer};

/// What plays under the work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ambiance {
    /// The composer's pads, calm and steady.
    Music,
    /// Brown noise, alone.
    Brown,
    /// Music for cardiac coherence, its breath guided: in 4 s, out 6 s (F9).
    Coherence,
    /// Music to meditate to.
    Meditation,
    /// Music for hypnosis.
    Hypnosis,
    /// Music to fall asleep to.
    Sleep,
}

impl Ambiance {
    /// Every ambiance, in the order of their codes.
    pub const ALL: [Self; 6] = [
        Self::Music,
        Self::Brown,
        Self::Coherence,
        Self::Meditation,
        Self::Hypnosis,
        Self::Sleep,
    ];

    /// Its stable number, for hosts that pass numbers.
    pub fn code(self) -> u8 {
        match self {
            Self::Music => 0,
            Self::Brown => 1,
            Self::Coherence => 2,
            Self::Meditation => 3,
            Self::Hypnosis => 4,
            Self::Sleep => 5,
        }
    }

    /// The ambiance of a number.
    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.code() == code)
    }

    /// Whether it is made to work by: only then can it be a pomodoro.
    pub fn is_for_work(self) -> bool {
        matches!(self, Self::Music | Self::Brown)
    }

    /// What its music is composed for; `None` for noise.
    pub fn practice(self) -> Option<Practice> {
        match self {
            Self::Music => Some(Practice::Focus),
            Self::Brown => None,
            Self::Coherence => Some(Practice::Coherence),
            Self::Meditation => Some(Practice::Meditation),
            Self::Hypnosis => Some(Practice::Hypnosis),
            Self::Sleep => Some(Practice::Sleep),
        }
    }

    /// The tension it stays at: steady and moderate to work by, the guided
    /// sessions' floor otherwise.
    pub fn tension(self) -> f64 {
        if self.is_for_work() {
            TENSION
        } else {
            Phase::Work.target().1
        }
    }

    /// Its beat on headphones, Hz (S1): the practice's floor.
    pub fn beat_hz(self) -> f64 {
        self.practice().map_or(BEAT_HZ, |p| p.beat_band().1)
    }

    /// The arc of `seconds` of it played live: steady to work by; otherwise
    /// it settles from light to deep over [`SETTLE_SECONDS`], then stays.
    pub fn arc(self, seconds: f64) -> Arc {
        if self.is_for_work() {
            return arc(seconds);
        }
        let floor = self.tension();
        Arc {
            sections: vec![
                Section {
                    phase: Phase::Induction,
                    start: 0.0,
                    end: SETTLE_SECONDS,
                    tension_from: Phase::Induction.target().0,
                    tension_to: floor,
                },
                Section {
                    phase: Phase::Work,
                    start: SETTLE_SECONDS,
                    end: seconds.max(SETTLE_SECONDS + 1.0),
                    tension_from: floor,
                    tension_to: floor,
                },
            ],
        }
    }
}

/// What a block of the sound is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    /// Work.
    Work,
    /// A short pause between two rounds.
    Pause,
    /// The long pause after the last round.
    LongPause,
}

/// A stretch of the sound, in seconds from its start.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Block {
    /// Work or pause.
    pub kind: BlockKind,
    /// The round it belongs to, from 1.
    pub round: u8,
    /// Start, seconds.
    pub start: f64,
    /// End, seconds.
    pub end: f64,
}

/// A sound to work by, as asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FocusRequest {
    /// Every random choice comes from it.
    pub seed: u64,
    /// What plays: music for one use or another, or brown noise.
    pub ambiance: Ambiance,
    /// A pomodoro, or endless. Only an ambiance to work by can be one: see
    /// [`FocusRequest::rounds`].
    pub pomodoro: bool,
    /// A binaural beat, for headphones (F3).
    pub beat: bool,
}

impl FocusRequest {
    /// Whether it is a pomodoro: asked for, and an ambiance to work by.
    pub fn rounds(&self) -> bool {
        self.pomodoro && self.ambiance.is_for_work()
    }
}

/// How long an ambiance that is not to work by takes to settle, seconds.
pub const SETTLE_SECONDS: f64 = 5.0 * 60.0;

/// The hour an endless sound loops over, seconds.
pub const LOOP_SECONDS: f64 = 3_600.0;
/// A round of work, seconds.
pub const WORK_SECONDS: f64 = 25.0 * 60.0;
/// A pause between two rounds, seconds.
pub const PAUSE_SECONDS: f64 = 5.0 * 60.0;
/// The long pause at the end, seconds.
pub const LONG_PAUSE_SECONDS: f64 = 15.0 * 60.0;
/// Rounds of a pomodoro.
pub const ROUNDS: u8 = 4;
/// How long the end of an endless sound is faded into its start, seconds.
pub const SEAM_SECONDS: f64 = 20.0;
/// How much the ambiance steps back during a pause, dB.
pub const PAUSE_DB: f64 = -9.0;
/// How long it takes to step back or come forward, seconds.
pub const PAUSE_RAMP_SECONDS: f64 = 4.0;
/// What the file runs past the last block, for the last bell to ring out.
pub const TAIL_SECONDS: f64 = 8.0;
/// The beat, Hz (S1).
pub const BEAT_HZ: f64 = 14.0;
/// Its carrier, Hz (S1): 193 Hz in one ear, 207 Hz in the other.
pub const CARRIER_HZ: f64 = 200.0;
/// How far under the ambiance the beat sits, dB.
pub const BEAT_UNDER_DB: f64 = -18.0;
/// The ambiance's tension, steady: neither the sessions' depth nor their
/// arrival.
pub const TENSION: f64 = 0.22;

/// Where the music starts being heard in the rendered ambiance, past its
/// fade-in, seconds; the same margin is left before its fade-out.
const MARGIN_SECONDS: f64 = 40.0;
/// A pomodoro's own fades, seconds.
const FADE_IN_SECONDS: f64 = 8.0;
const FADE_OUT_SECONDS: f64 = 6.0;

/// The blocks of a sound (F1): one block of work for an endless one; four
/// rounds of work, their pauses and the long pause for a pomodoro.
pub fn blocks(pomodoro: bool) -> Vec<Block> {
    if !pomodoro {
        return vec![Block {
            kind: BlockKind::Work,
            round: 1,
            start: 0.0,
            end: LOOP_SECONDS,
        }];
    }
    let mut out = Vec::new();
    let mut at = 0.0;
    for round in 1..=ROUNDS {
        out.push(Block {
            kind: BlockKind::Work,
            round,
            start: at,
            end: at + WORK_SECONDS,
        });
        at += WORK_SECONDS;
        let (kind, seconds) = if round == ROUNDS {
            (BlockKind::LongPause, LONG_PAUSE_SECONDS)
        } else {
            (BlockKind::Pause, PAUSE_SECONDS)
        };
        out.push(Block {
            kind,
            round,
            start: at,
            end: at + seconds,
        });
        at += seconds;
    }
    out
}

/// How long the file is, seconds: the hour of an endless sound, or the
/// pomodoro's blocks and the last bell's tail.
pub fn seconds(pomodoro: bool) -> f64 {
    let end = blocks(pomodoro).last().map_or(0.0, |b| b.end);
    if pomodoro { end + TAIL_SECONDS } else { end }
}

/// The arc the composer is given: one steady section of work.
pub fn arc(seconds: f64) -> Arc {
    steady(seconds, TENSION)
}

/// One section at one tension.
fn steady(seconds: f64, tension: f64) -> Arc {
    Arc {
        sections: vec![Section {
            phase: Phase::Work,
            start: 0.0,
            end: seconds,
            tension_from: tension,
            tension_to: tension,
        }],
    }
}

/// The ambiance before the pauses, bells and beat: an endless stream of
/// stereo frames at the design level.
enum Source<'a> {
    Music(Box<Renderer<'a>>),
    Brown(Brown),
}

impl Source<'_> {
    fn fill(&mut self, left: &mut [f32], right: &mut [f32]) {
        match self {
            Source::Music(renderer) => {
                let mut done = 0;
                while done < left.len() {
                    let n = renderer.next_block(&mut left[done..], &mut right[done..]);
                    if n == 0 {
                        left[done..].fill(0.0);
                        right[done..].fill(0.0);
                        break;
                    }
                    done += n;
                }
            }
            Source::Brown(brown) => brown.fill(left, right),
        }
    }
}

/// Brown noise in stereo, two decorrelated sources, darkened a little and
/// drifting by about a decibel over minutes.
pub struct Brown {
    noise: [Noise; 2],
    filter: [LowPass; 2],
    drift: [(f64, f64); 2],
    frame: u64,
}

/// Brings the brown noise to the music's design level ([`MUSIC_RMS_DB`]),
/// measured over minutes of it.
const BROWN_GAIN: f64 = 0.17;

impl Brown {
    /// Its noise and drift drawn from `seed`.
    pub fn new(seed: u64) -> Self {
        let rate = f64::from(SESSION_RATE);
        let mut rng = Rng::stream(seed, "focus-drift");
        Self {
            noise: [
                Noise::new(Rng::stream(seed, "focus-left"), 1.0),
                Noise::new(Rng::stream(seed, "focus-right"), 1.0),
            ],
            filter: [
                LowPass::new(900.0, 0.6, rate),
                LowPass::new(900.0, 0.6, rate),
            ],
            drift: [
                (rng.range(0.0, 2.0 * PI), 1.0 / 173.0),
                (rng.range(0.0, 2.0 * PI), 1.0 / 419.0),
            ],
            frame: 0,
        }
    }

    /// The next frames, at the music's design level.
    pub fn fill(&mut self, left: &mut [f32], right: &mut [f32]) {
        let rate = f64::from(SESSION_RATE);
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let t = self.frame as f64 / rate;
            let wave: f64 = self
                .drift
                .iter()
                .map(|(phase, hz)| (2.0 * PI * hz * t + phase).sin())
                .sum();
            let gain = (BROWN_GAIN * db(0.5 * wave)) as f32;
            *l = self.filter[0].next(self.noise[0].sample()) * gain;
            *r = self.filter[1].next(self.noise[1].sample()) * gain;
            self.frame += 1;
        }
    }
}

/// The level of the ambiance at `t`: full while working, [`PAUSE_DB`] down
/// while pausing, ramped over [`PAUSE_RAMP_SECONDS`] after each change.
pub fn ambiance_gain(blocks: &[Block], t: f64) -> f64 {
    let level = |kind: BlockKind| match kind {
        BlockKind::Work => 1.0,
        BlockKind::Pause | BlockKind::LongPause => db(PAUSE_DB),
    };
    let Some(index) = blocks.iter().position(|b| t < b.end) else {
        return blocks.last().map_or(1.0, |b| level(b.kind));
    };
    let block = blocks[index];
    let now = level(block.kind);
    let Some(before) = index.checked_sub(1).map(|i| level(blocks[i].kind)) else {
        return now;
    };
    let x = rise(((t - block.start) / PAUSE_RAMP_SECONDS).clamp(0.0, 1.0));
    before + (now - before) * x
}

/// When the bells ring, seconds: at each change of block and at the end.
pub fn bells(blocks: &[Block]) -> Vec<f64> {
    if blocks.len() < 2 {
        return Vec::new();
    }
    blocks
        .iter()
        .skip(1)
        .map(|b| b.start)
        .chain(blocks.last().map(|b| b.end))
        .collect()
}

/// A soft bell: inharmonic partials decaying over seconds.
const BELL_HZ: f64 = 392.0;
const BELL_PARTIALS: [(f64, f64, f64); 4] = [
    (1.0, 1.0, 6.0),
    (2.0, 0.45, 4.0),
    (2.76, 0.3, 2.5),
    (5.4, 0.12, 1.2),
];
/// The bell's peak, about −16 dBFS: heard over the ambiance, never a start.
const BELL_LEVEL: f64 = 0.16;
/// How long a bell sounds, seconds.
const BELL_SECONDS: f64 = 7.0;

/// The bell, `dt` seconds after it is struck, at its own level.
pub fn bell(dt: f64) -> f64 {
    if !(0.0..BELL_SECONDS).contains(&dt) {
        return 0.0;
    }
    let attack = (dt / 0.005).min(1.0);
    let sum: f64 = BELL_PARTIALS
        .iter()
        .map(|(ratio, amp, decay)| {
            amp * (-dt / decay).exp() * (2.0 * PI * BELL_HZ * ratio * dt).sin()
        })
        .sum();
    BELL_LEVEL * attack * sum / 1.87
}

/// The two tones of a beat of `hz` at frame `n`, from frame 0 so that a loop
/// holds them (F2): whole cycles in [`LOOP_SECONDS`].
fn beat(n: u64, hz: f64) -> (f64, f64) {
    let rate = u64::from(SESSION_RATE);
    let tone = |hz: f64| {
        // Half hertz times two whole seconds: the phase is exact at a loop.
        let cycles = (hz * (n % (2 * rate)) as f64) / rate as f64;
        (2.0 * PI * cycles.fract()).sin()
    };
    (tone(CARRIER_HZ - hz / 2.0), tone(CARRIER_HZ + hz / 2.0))
}

/// The beat's amplitude: [`BEAT_UNDER_DB`] under the design level, as RMS.
fn beat_amplitude() -> f64 {
    db(MUSIC_RMS_DB + BEAT_UNDER_DB) * 2f64.sqrt()
}

/// The final gain: the design level brought up 3 dB, near the sessions'
/// loudness without their voice.
const OUTPUT_GAIN: f32 = 1.41;

/// Plays the sound asked, block by block into `sink` (left, right), at
/// [`SESSION_RATE`]. Fails only if the music cannot be composed.
pub fn play(
    request: &FocusRequest,
    mut sink: impl FnMut(&[f32], &[f32]),
) -> Result<(), ScoreError> {
    let rate = f64::from(SESSION_RATE);
    let pomodoro = request.rounds();
    let total = seconds(pomodoro);
    let frames = (total * rate).round() as usize;
    let seam = if pomodoro {
        0
    } else {
        (SEAM_SECONDS * rate).round() as usize
    };
    // The music is composed long enough to skip its fade-in and stop before
    // its fade-out, the seam included; a pomodoro keeps its own fades.
    let score = match request.ambiance.practice() {
        Some(practice) => {
            let length = if pomodoro {
                total
            } else {
                total + SEAM_SECONDS + 2.0 * MARGIN_SECONDS
            };
            // Steady from one end to the other: the file loops.
            let mut score = compose::compose(&Request {
                seed: request.seed,
                listening: Listening::Speaker,
                practice,
                arc: steady(length, request.ambiance.tension()),
                speech: Vec::new(),
                mode: None,
            })?;
            // The beat is laid over it here, on headphones only (F3), and
            // the fades stay within the margins, whatever the practice.
            score.beat = Beat::None;
            score.fade_in = score.fade_in.min(MARGIN_SECONDS);
            score.fade_out = score.fade_out.min(MARGIN_SECONDS);
            Some(score)
        }
        None => None,
    };
    let mut source = match &score {
        Some(score) => Source::Music(Box::new(Renderer::new(score))),
        None => Source::Brown(Brown::new(request.seed)),
    };
    const CHUNK: usize = 4_800;
    let mut left = vec![0.0f32; CHUNK];
    let mut right = vec![0.0f32; CHUNK];
    if !pomodoro && score.is_some() {
        let mut skip = (MARGIN_SECONDS * rate).round() as usize;
        while skip > 0 {
            let n = skip.min(CHUNK);
            source.fill(&mut left[..n], &mut right[..n]);
            skip -= n;
        }
    }
    // The head is kept to be faded under the tail (F2).
    let mut head = (vec![0.0f32; seam], vec![0.0f32; seam]);
    source.fill(&mut head.0, &mut head.1);

    let blocks = blocks(pomodoro);
    let rings = bells(&blocks);
    let beat = request
        .beat
        .then(|| (request.ambiance.beat_hz(), beat_amplitude()));
    let mut out = Finisher {
        pomodoro,
        total,
        blocks: &blocks,
        rings: &rings,
        gain: if request.ambiance == Ambiance::Coherence {
            db(GUIDED_DB)
        } else {
            1.0
        },
        beat,
        frame: 0,
        left: Vec::with_capacity(CHUNK),
        right: Vec::with_capacity(CHUNK),
    };
    let body = frames - seam;
    let mut at = 0;
    while at < body {
        let n = (body - at).min(CHUNK);
        source.fill(&mut left[..n], &mut right[..n]);
        out.push(&left[..n], &right[..n], &mut sink);
        at += n;
    }
    // The tail, faded into the head at constant power.
    let mut done = 0;
    while done < seam {
        let n = (seam - done).min(CHUNK);
        source.fill(&mut left[..n], &mut right[..n]);
        for i in 0..n {
            let x = (done + i) as f64 / seam as f64 * PI / 2.0;
            let (fade_out, fade_in) = (x.cos() as f32, x.sin() as f32);
            left[i] = left[i] * fade_out + head.0[done + i] * fade_in;
            right[i] = right[i] * fade_out + head.1[done + i] * fade_in;
        }
        out.push(&left[..n], &right[..n], &mut sink);
        done += n;
    }
    Ok(())
}

/// The ambiance's pauses and fades, the bells and the beat, laid over the
/// frames in order.
struct Finisher<'a> {
    pomodoro: bool,
    total: f64,
    blocks: &'a [Block],
    rings: &'a [f64],
    /// The ambiance's own level.
    gain: f64,
    /// The beat's frequency and its amplitude.
    beat: Option<(f64, f64)>,
    frame: u64,
    left: Vec<f32>,
    right: Vec<f32>,
}

impl Finisher<'_> {
    fn push(&mut self, left: &[f32], right: &[f32], sink: &mut impl FnMut(&[f32], &[f32])) {
        let rate = f64::from(SESSION_RATE);
        self.left.clear();
        self.right.clear();
        for (l, r) in left.iter().zip(right) {
            let t = self.frame as f64 / rate;
            let (mut l, mut r) = (f64::from(*l) * self.gain, f64::from(*r) * self.gain);
            if self.pomodoro {
                let fade = rise((t / FADE_IN_SECONDS).min(1.0))
                    * rise(((self.total - t) / FADE_OUT_SECONDS).clamp(0.0, 1.0));
                let gain = ambiance_gain(self.blocks, t) * fade;
                l *= gain;
                r *= gain;
                let ring: f64 = self.rings.iter().map(|at| bell(t - at)).sum();
                l += ring;
                r += ring;
            }
            if let Some((hz, amplitude)) = self.beat {
                let (low, high) = beat(self.frame, hz);
                // A pomodoro brings the beat in and out; a loop never stops it.
                let fade = if self.pomodoro {
                    rise((t / 10.0).min(1.0))
                        * rise(((self.total - TAIL_SECONDS - t) / 10.0).clamp(0.0, 1.0))
                } else {
                    1.0
                };
                l += amplitude * fade * low;
                r += amplitude * fade * high;
            }
            let k = f64::from(OUTPUT_GAIN);
            self.left.push((l * k).clamp(-0.99, 0.99) as f32);
            self.right.push((r * k).clamp(-0.99, 0.99) as f32);
            self.frame += 1;
        }
        sink(&self.left, &self.right);
    }
}

/// Whether every beat stays within S1: its frequency and carrier in bounds.
pub fn beat_in_bounds() -> bool {
    Ambiance::ALL
        .into_iter()
        .all(|a| BEAT_RANGE.contains(&a.beat_hz()))
        && CARRIER_RANGE.contains(&CARRIER_HZ)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(samples: &[f32]) -> f64 {
        (samples.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / samples.len() as f64).sqrt()
    }

    #[test]
    fn f1_a_pomodoro_is_four_rounds_and_their_pauses_back_to_back() {
        let pomodoro = blocks(true);
        assert_eq!(pomodoro.len(), 8);
        let mut at = 0.0;
        for (i, block) in pomodoro.iter().enumerate() {
            assert_eq!(block.start, at, "no gap");
            at = block.end;
            let expected = match (i % 2, i) {
                (0, _) => (BlockKind::Work, WORK_SECONDS),
                (_, 7) => (BlockKind::LongPause, LONG_PAUSE_SECONDS),
                _ => (BlockKind::Pause, PAUSE_SECONDS),
            };
            assert_eq!((block.kind, block.end - block.start), expected, "block {i}");
            assert_eq!(usize::from(block.round), i / 2 + 1);
        }
        assert_eq!(at, 130.0 * 60.0);
        assert_eq!(seconds(true), 130.0 * 60.0 + TAIL_SECONDS);
        assert_eq!(
            blocks(false),
            [Block {
                kind: BlockKind::Work,
                round: 1,
                start: 0.0,
                end: LOOP_SECONDS
            }]
        );
        assert_eq!(seconds(false), LOOP_SECONDS);
        assert_eq!(bells(&pomodoro).len(), 8, "seven changes and the end");
        assert!(bells(&blocks(false)).is_empty());
    }

    #[test]
    fn a_pause_steps_back_and_work_comes_forward_smoothly() {
        let blocks = blocks(true);
        assert_eq!(ambiance_gain(&blocks, 10.0), 1.0);
        let pause = WORK_SECONDS + PAUSE_RAMP_SECONDS + 1.0;
        assert!((ambiance_gain(&blocks, pause) - db(PAUSE_DB)).abs() < 1e-9);
        let halfway = ambiance_gain(&blocks, WORK_SECONDS + PAUSE_RAMP_SECONDS / 2.0);
        assert!(db(PAUSE_DB) < halfway && halfway < 1.0);
        let back = WORK_SECONDS + PAUSE_SECONDS + PAUSE_RAMP_SECONDS + 1.0;
        assert_eq!(ambiance_gain(&blocks, back), 1.0);
    }

    #[test]
    fn f3_the_beat_is_in_bounds_and_holds_whole_cycles_in_the_loop() {
        assert!(beat_in_bounds());
        let rate = u64::from(SESSION_RATE);
        let loop_frames = (LOOP_SECONDS as u64) * rate;
        for ambiance in Ambiance::ALL {
            let hz = ambiance.beat_hz();
            for n in [0, 1, 17, 4_799, rate + 5] {
                let (a, b) = beat(n, hz);
                let (c, d) = beat(n + loop_frames, hz);
                assert!((a - c).abs() < 1e-9 && (b - d).abs() < 1e-9, "frame {n}");
            }
        }
        // One tone per ear, 14 Hz apart.
        assert_eq!(
            CARRIER_HZ + BEAT_HZ / 2.0 - (CARRIER_HZ - BEAT_HZ / 2.0),
            BEAT_HZ
        );
    }

    #[test]
    fn the_brown_noise_sits_at_the_design_level() {
        let mut brown = Brown::new(3);
        let n = 48_000 * 60;
        let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
        brown.fill(&mut l, &mut r);
        let level = 20.0 * rms(&l[48_000..]).log10();
        assert!((level - MUSIC_RMS_DB).abs() < 3.0, "{level:.1} dBFS");
        let corr: f64 = l
            .iter()
            .zip(&r)
            .map(|(a, b)| f64::from(*a) * f64::from(*b))
            .sum::<f64>()
            / (rms(&l) * rms(&r) * n as f64);
        assert!(corr.abs() < 0.2, "decorrelated: {corr}");
    }

    /// The amplitude of `hz` in `samples` (Goertzel).
    fn tone(samples: &[f32], hz: f64) -> f64 {
        let w = 2.0 * PI * hz / 48_000.0;
        let k = 2.0 * w.cos();
        let (mut a, mut b) = (0.0, 0.0);
        for s in samples {
            let c = f64::from(*s) + k * a - b;
            b = a;
            a = c;
        }
        (a * a + b * b - k * a * b).sqrt() / samples.len() as f64
    }

    /// The frames of a request, all of them.
    fn played(request: &FocusRequest) -> (Vec<f32>, Vec<f32>) {
        let (mut l, mut r) = (Vec::new(), Vec::new());
        play(request, |a, b| {
            l.extend_from_slice(a);
            r.extend_from_slice(b);
        })
        .expect("played");
        (l, r)
    }

    #[test]
    fn f2_an_endless_sound_loops_without_a_seam() {
        for ambiance in Ambiance::ALL {
            let request = FocusRequest {
                seed: 7,
                ambiance,
                pomodoro: false,
                beat: true,
            };
            let (l, r) = played(&request);
            assert_eq!(l.len(), (LOOP_SECONDS * 48_000.0) as usize, "{ambiance:?}");
            // Around the loop point: the last breath and the first one, as
            // they are heard back to back, stay at one level and never jump.
            let second = 48_000;
            let end = rms(&l[l.len() - 10 * second..]);
            let start = rms(&l[..10 * second]);
            assert!(
                (20.0 * (end / start).log10()).abs() < 3.0,
                "{ambiance:?}: {end} vs {start}"
            );
            let step = (l[l.len() - 1] - l[0])
                .abs()
                .max((r[r.len() - 1] - r[0]).abs());
            let typical = l
                .windows(2)
                .take(second)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0f32, f32::max);
            assert!(
                step <= typical * 2.0 + 1e-3,
                "{ambiance:?}: a click of {step}"
            );
        }
    }

    #[test]
    fn a_pomodoro_rings_and_steps_back_during_its_pauses() {
        let request = FocusRequest {
            seed: 4,
            ambiance: Ambiance::Brown,
            pomodoro: true,
            beat: false,
        };
        let (l, _) = played(&request);
        assert_eq!(l.len(), (seconds(true) * 48_000.0).round() as usize);
        let at = |s: f64| (s * 48_000.0) as usize;
        let work = rms(&l[at(600.0)..at(660.0)]);
        let pause = rms(&l[at(WORK_SECONDS + 60.0)..at(WORK_SECONDS + 120.0)]);
        let dip = 20.0 * (pause / work).log10();
        assert!((dip - PAUSE_DB).abs() < 2.0, "{dip:.1} dB");
        // The bell's note, heard over the noise.
        let before = tone(&l[at(WORK_SECONDS - 2.0)..at(WORK_SECONDS - 1.0)], BELL_HZ);
        let bell = tone(&l[at(WORK_SECONDS)..at(WORK_SECONDS + 1.0)], BELL_HZ);
        assert!(
            bell > before * 10.0,
            "the bell is heard: {bell} vs {before}"
        );
    }

    #[test]
    fn the_focus_music_has_no_beat_of_its_own() {
        let score = compose::compose(&Request {
            seed: 1,
            listening: Listening::Headphones,
            practice: Practice::Focus,
            arc: arc(600.0),
            speech: Vec::new(),
            mode: None,
        })
        .expect("composed");
        assert_eq!(score.beat, super::super::score::Beat::None);
        assert!(score.pacer.is_none());
    }
}
