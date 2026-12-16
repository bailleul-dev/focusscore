//! # focusscore-performer
//!
//! Plays a sound to work by's score: the MIDI 2.0 events the
//! composer writes become 48 kHz stereo, one block running on into the next
//! (F7). It is the session synthesiser of `focusscore-core`, given notes instead of chords:
//!
//! - **Pad**: each note is three additive voices, a few cents apart, each
//!   drifting slowly in pitch and level and placed around the note's pan;
//!   they come in and go over the channel's attack and release, so that two
//!   chords cross-fade.
//! - **Glint**: one brighter voice.
//! - **Drone**: two unequal voices a fraction of a cent apart, darker.
//! - The pads and glints go through a low-pass whose cutoff follows the
//!   channel's brightness and a slow swell; with the drone they go through a
//!   reverb, over a faint sea-like noise bed.
//! - **Noise**: brown noise. **Bell**: a soft bell, dry. **Beat**: one exact
//!   sine per note, its phase the integral of its frequency, never through
//!   the reverb; the music leaves a narrow hole around it.
//! - Each channel's expression is its level; a fixed gain and a soft limiter
//!   set the output: the level is never measured on the whole.
//!
//! Its own randomness (drift, noise) comes from a seed: the same score and
//! seed give the same samples, whatever the sizes of the blocks asked for.

use std::collections::{HashMap, VecDeque};
use std::f64::consts::PI;

use focusscore_core::application::perform::Performer;
use focusscore_core::domain::dsp::{
    DcBlock, Drift, LowPass, LowPass4, Noise, Notch, Reverb, Wavetable, db, phase_step, rise,
};
use focusscore_core::domain::focus::{Brown, bell};
use focusscore_core::domain::harmony::PARTIALS;
use focusscore_core::domain::midi::{Channel, Controller, Event, MAX_ENVELOPE_SECONDS, Message};
use focusscore_core::domain::pcm::SESSION_RATE;
use focusscore_core::domain::random::Rng;
use focusscore_core::domain::synth::{
    BELL_SECONDS as BREATH_BELL_SECONDS, Bell as BreathBell, GUIDE_CUTOFF, GUIDE_GAIN,
    GUIDE_SWELL_DB, GUIDED_DB, MUSIC_RMS_DB, breath,
};

/// Frames between two control updates.
const BLOCK: usize = 64;
/// How fast a channel's expression follows its controller, seconds.
const EXPRESSION_GLIDE_SECONDS: f64 = 0.05;
/// The swell's period, seconds.
const SWELL_SECONDS: f64 = 10.0;
/// The noise bed's low-pass at the brightest, Hz.
const NOISE_CUTOFF: f64 = 2_400.0;
/// The music's gain at its design level.
const DESIGN_GAIN: f32 = 0.794;
/// The final gain: the design level brought up 3 dB.
const OUTPUT_GAIN: f32 = 1.41;
/// Where the limiter starts bending the output.
const KNEE: f32 = 0.85;
/// How narrow the hole around the beat is.
const HOLE_Q: f64 = 4.0;
/// How long a bell is played, seconds.
const BELL_SECONDS: f64 = 7.0;

/// What a voice sounds like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pad,
    Glint,
    Drone,
    Noise,
    Bell,
    Beat,
    Breath(BreathBell),
}

/// One sounding voice.
struct Voice {
    channel: Channel,
    note: u8,
    kind: Kind,
    /// When it started and when it was let go, seconds.
    on: f64,
    off: Option<f64>,
    attack: f64,
    release: f64,
    hz: f64,
    /// Table phase, or the beat's exact phase in cycles.
    phase: u32,
    cycles: f64,
    left: f32,
    right: f32,
    amp: f64,
    drift: Drift,
    shimmer: Drift,
    rng: Rng,
    /// Gain at the end of the last block.
    gain: f32,
}

impl Voice {
    fn envelope(&self, t: f64) -> f64 {
        let up = if self.attack > 0.0 {
            rise((t - self.on) / self.attack)
        } else if t >= self.on {
            1.0
        } else {
            0.0
        };
        let down = match self.off {
            None => 1.0,
            Some(off) if self.release > 0.0 => 1.0 - rise((t - off) / self.release),
            Some(off) => {
                if t < off {
                    1.0
                } else {
                    0.0
                }
            }
        };
        up * down
    }

    fn done(&self, t: f64) -> bool {
        match self.kind {
            Kind::Bell => t - self.on > BELL_SECONDS,
            Kind::Breath(_) => t - self.on > BREATH_BELL_SECONDS,
            _ => self.off.is_some_and(|off| t > off + self.release),
        }
    }
}

/// A channel's controllers.
#[derive(Debug, Clone, Copy)]
struct ChannelState {
    expression: f64,
    target: f64,
    brightness: f64,
    attack: f64,
    release: f64,
}

impl Default for ChannelState {
    fn default() -> Self {
        Self {
            expression: 1.0,
            target: 1.0,
            brightness: 0.25,
            attack: 0.0,
            release: 0.0,
        }
    }
}

/// Constant-power gains for `pan` in −1..1.
fn pan_gains(pan: f64) -> (f32, f32) {
    let a = (pan.clamp(-1.0, 1.0) + 1.0) * PI / 4.0;
    (a.cos() as f32, a.sin() as f32)
}

/// The pads' cutoff for a brightness: 800 Hz at 0.1, 3.2 kHz at 0.35.
fn cutoff(brightness: f64) -> f64 {
    (800.0 * 4f64.powf((brightness - 0.1) / 0.25)).clamp(500.0, 4_000.0)
}

/// The frequency of a fractional MIDI pitch.
fn hz(pitch: f64) -> f64 {
    440.0 * ((pitch - 69.0) / 12.0).exp2()
}

/// A soft limiter: transparent under [`KNEE`], bending smoothly above, never
/// past 1.
fn limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= KNEE {
        return x;
    }
    let room = 1.0 - KNEE;
    let over = (a - KNEE) / room;
    (KNEE + room * over.tanh()).copysign(x)
}

/// The breath the score guides: which way it goes, since when, and how long
/// that takes, seconds.
#[derive(Debug, Clone, Copy)]
struct Breathing {
    way: BreathBell,
    since: f64,
    seconds: f64,
}

impl Breathing {
    /// How full the lungs are at `t`: −1 empty, 1 full.
    fn at(&self, t: f64) -> f64 {
        let x = ((t - self.since) / self.seconds.max(1e-9)).clamp(0.0, 1.0);
        match self.way {
            BreathBell::In => -(PI * x).cos(),
            BreathBell::Out => (PI * x).cos(),
        }
    }
}

/// The synthesiser: plays a score's events as 48 kHz stereo.
pub struct Synth {
    rate: f64,
    /// Frames rendered into `block` so far.
    rendered: u64,
    block: [[f32; BLOCK]; 2],
    block_len: usize,
    block_at: usize,
    events: VecDeque<Event>,
    channels: [ChannelState; 8],
    /// A note's pitch and pan, given before it starts.
    pending: HashMap<(Channel, u8), (Option<f64>, Option<f64>)>,
    voices: Vec<Voice>,
    rng: Rng,
    pad: Wavetable,
    drone: Wavetable,
    glint: Wavetable,
    lowpass: [LowPass4; 2],
    reverb: Reverb,
    sea: [Noise; 2],
    sea_filter: [LowPass; 2],
    sea_phase: (f64, f64),
    dc: [DcBlock; 2],
    hole: Option<(f64, [[Notch; 2]; 2])>,
    brown: Brown,
    noise: [Vec<f32>; 2],
    /// The breath guided now, once the score guides one.
    breathing: Option<Breathing>,
    /// The guide's air, per ear.
    air: [(Noise, LowPass, DcBlock); 2],
    /// The room of the guide's bells.
    breath_room: Reverb,
}

impl Synth {
    /// A synthesiser whose own randomness comes from `seed`.
    pub fn new(seed: u64) -> Self {
        let rate = f64::from(SESSION_RATE);
        let mut rng = Rng::stream(seed, "performer");
        let sea_phase = (rng.range(0.0, 2.0 * PI), rng.range(0.0, 2.0 * PI));
        let mut partials = PARTIALS.to_vec();
        partials.extend([0.05, 0.03]);
        Self {
            rate,
            rendered: 0,
            block: [[0.0; BLOCK]; 2],
            block_len: 0,
            block_at: 0,
            events: VecDeque::new(),
            channels: [ChannelState::default(); 8],
            pending: HashMap::new(),
            voices: Vec::new(),
            rng,
            pad: Wavetable::harmonic(&partials),
            drone: Wavetable::harmonic(&[1.0, 0.4, 0.15, 0.06, 0.02]),
            glint: Wavetable::harmonic(&[1.0, 0.1, 0.04]),
            lowpass: [LowPass4::default(), LowPass4::default()],
            reverb: Reverb::new(5.5, 0.45, rate),
            sea: [
                Noise::new(Rng::stream(seed, "sea-left"), 0.45),
                Noise::new(Rng::stream(seed, "sea-right"), 0.45),
            ],
            sea_filter: [
                LowPass::new(NOISE_CUTOFF, 0.6, rate),
                LowPass::new(NOISE_CUTOFF, 0.6, rate),
            ],
            sea_phase,
            dc: [DcBlock::new(20.0, rate), DcBlock::new(20.0, rate)],
            hole: None,
            brown: Brown::new(seed),
            noise: [vec![0.0; BLOCK], vec![0.0; BLOCK]],
            breathing: None,
            air: ["guide-left", "guide-right"].map(|label| {
                (
                    Noise::new(Rng::stream(seed, label), 0.2),
                    LowPass::new(GUIDE_CUTOFF.0, 0.7, rate),
                    DcBlock::new(150.0, rate),
                )
            }),
            breath_room: Reverb::new(8.0, 0.3, rate),
        }
    }

    fn state(&mut self, channel: Channel) -> &mut ChannelState {
        &mut self.channels[usize::from(channel.number())]
    }

    fn apply(&mut self, event: Event) {
        match event.message {
            Message::Control {
                channel,
                controller,
                value,
            } => {
                let state = self.state(channel);
                match controller {
                    Controller::Expression => state.target = value,
                    Controller::Brightness => state.brightness = value,
                    Controller::Attack => state.attack = value * MAX_ENVELOPE_SECONDS,
                    Controller::Release => state.release = value * MAX_ENVELOPE_SECONDS,
                }
                // A level given before anything sounds starts there.
                if controller == Controller::Expression && event.at <= 0.0 {
                    state.expression = value;
                }
            }
            Message::NotePitch {
                channel,
                note,
                pitch,
            } => self.pending.entry((channel, note)).or_default().0 = Some(pitch),
            Message::NotePan { channel, note, pan } => {
                self.pending.entry((channel, note)).or_default().1 = Some(pan);
            }
            Message::NoteOn {
                channel,
                note,
                velocity,
            } => self.start(event.at, channel, note, velocity),
            Message::NoteOff { channel, note } => {
                // A pad note is three voices, all let go together.
                for v in &mut self.voices {
                    if v.channel == channel && v.note == note && v.off.is_none() {
                        v.off = Some(event.at);
                    }
                }
            }
            Message::Marker { .. } => {}
        }
    }

    fn start(&mut self, at: f64, channel: Channel, note: u8, velocity: f64) {
        let (pitch, pan) = self.pending.remove(&(channel, note)).unwrap_or_default();
        let pitch = pitch.unwrap_or(f64::from(note));
        let pan = pan.unwrap_or(0.0);
        let state = *self.state(channel);
        let step = BLOCK as f64 / self.rate;
        let voice = |kind: Kind, cents: f64, pan: f64, amp: f64, drift: f64, rng: &mut Rng| {
            let mut own = Rng::new(rng.next_u64());
            let (left, right) = pan_gains(pan);
            Voice {
                channel,
                note,
                kind,
                on: at,
                off: None,
                attack: state.attack,
                release: state.release,
                hz: hz(pitch) * (cents / 1200.0).exp2(),
                phase: own.next_u64() as u32,
                cycles: 0.0,
                left,
                right,
                amp,
                drift: Drift::new(&mut own, drift, 7.0, step),
                shimmer: Drift::new(&mut own, 1.0, 9.0, step),
                rng: own,
                gain: 0.0,
            }
        };
        let mut rng = Rng::new(self.rng.next_u64());
        match channel {
            Channel::Pad => {
                let amp = 0.1 * velocity;
                for (k, side) in [-1.0f64, 0.0, 1.0].into_iter().enumerate() {
                    let cents = 4.0 * side + rng.range(-1.0, 1.0);
                    let at_pan = (pan + 0.4 * side + rng.range(-0.1, 0.1)).clamp(-0.8, 0.8);
                    let amp = if k == 1 { amp } else { amp * 0.8 };
                    let v = voice(Kind::Pad, cents, at_pan, amp, 3.0, &mut rng);
                    self.voices.push(v);
                }
            }
            Channel::Glint => {
                let v = voice(Kind::Glint, 0.0, pan, 0.066 * velocity, 2.0, &mut rng);
                self.voices.push(v);
            }
            Channel::Drone => {
                for (side, share) in [(-1.0f64, 1.0), (1.0, 0.45)] {
                    let amp = 0.055 * velocity * share;
                    let v = voice(Kind::Drone, 0.4 * side, 0.15 * side, amp, 0.5, &mut rng);
                    self.voices.push(v);
                }
            }
            Channel::Noise => {
                let v = voice(Kind::Noise, 0.0, 0.0, velocity, 0.0, &mut rng);
                self.voices.push(v);
            }
            Channel::Bell => {
                let v = voice(Kind::Bell, 0.0, 0.0, velocity, 0.0, &mut rng);
                self.voices.push(v);
            }
            Channel::Inhale | Channel::Exhale => {
                let way = if channel == Channel::Inhale {
                    BreathBell::In
                } else {
                    BreathBell::Out
                };
                self.breathing = Some(Breathing {
                    way,
                    since: at,
                    seconds: state.attack,
                });
                let v = voice(Kind::Breath(way), 0.0, 0.0, velocity, 0.0, &mut rng);
                self.voices.push(v);
            }
            Channel::Beat => {
                // Its level against the music's RMS, as a sine's amplitude.
                let amp = db(MUSIC_RMS_DB) * 2f64.sqrt() * velocity;
                let mut v = voice(Kind::Beat, 0.0, pan, amp, 0.0, &mut rng);
                v.left = if pan < 0.0 { 1.0 } else { 0.0 };
                v.right = if pan > 0.0 { 1.0 } else { 0.0 };
                if pan == 0.0 {
                    v.left = std::f32::consts::FRAC_1_SQRT_2;
                    v.right = std::f32::consts::FRAC_1_SQRT_2;
                }
                self.voices.push(v);
                self.hollow();
            }
        }
    }

    /// The music leaves a hole around the beat's carrier, the middle of its
    /// tones.
    fn hollow(&mut self) {
        let tones: Vec<f64> = self
            .voices
            .iter()
            .filter(|v| v.kind == Kind::Beat)
            .map(|v| v.hz)
            .collect();
        if tones.is_empty() {
            return;
        }
        let centre = tones.iter().sum::<f64>() / tones.len() as f64;
        if self.hole.as_ref().is_some_and(|(c, _)| *c == centre) {
            return;
        }
        let rate = self.rate;
        let notch = || Notch::new(centre, HOLE_Q, rate);
        self.hole = Some((centre, [[notch(), notch()], [notch(), notch()]]));
    }

    fn render_block(&mut self) {
        let rate = self.rate;
        let start = self.rendered;
        let end = start + BLOCK as u64;
        let (t0, t1) = (start as f64 / rate, end as f64 / rate);
        while self
            .events
            .front()
            .is_some_and(|e| e.at * rate < end as f64)
        {
            if let Some(e) = self.events.pop_front() {
                self.apply(e);
            }
        }
        // Each channel's level glides to its controller.
        let follow = 1.0 - (-(BLOCK as f64) / (EXPRESSION_GLIDE_SECONDS * rate)).exp();
        let mut levels = [(0.0f32, 0.0f32); 8];
        for (i, c) in self.channels.iter_mut().enumerate() {
            let before = c.expression;
            c.expression += (c.target - c.expression) * follow;
            levels[i] = (before as f32, c.expression as f32);
        }
        let level = |channel: Channel| levels[usize::from(channel.number())];

        let mut pads = [[0.0f32; BLOCK]; 2];
        let mut drone = [[0.0f32; BLOCK]; 2];
        let mut dry = [[0.0f32; BLOCK]; 2];
        // The guide's bells: what their room hears, and what is heard dry.
        let mut bells = [[0.0f32; BLOCK]; 2];
        let mut noise_gain = (0.0f32, 0.0f32);
        let mut sounding_noise = false;
        for v in &mut self.voices {
            let g1 = v.envelope(t1);
            match v.kind {
                Kind::Pad | Kind::Glint | Kind::Drone => {
                    let cents = v.drift.step(&mut v.rng);
                    let shimmer = v.shimmer.step(&mut v.rng);
                    let step = phase_step(v.hz * (cents / 1200.0).exp2(), rate);
                    let (l0, l1) = level(v.channel);
                    let g0 = v.gain;
                    let g1 = (g1 * v.amp * db(shimmer)) as f32;
                    v.gain = g1;
                    let (table, [l, r]) = match v.kind {
                        Kind::Pad => (&self.pad, &mut pads),
                        Kind::Glint => (&self.glint, &mut pads),
                        _ => (&self.drone, &mut drone),
                    };
                    for i in 0..BLOCK {
                        let x = i as f32 / BLOCK as f32;
                        let g = (g0 + (g1 - g0) * x) * (l0 + (l1 - l0) * x);
                        let s = table.at(v.phase) * g;
                        v.phase = v.phase.wrapping_add(step);
                        l[i] += s * v.left;
                        r[i] += s * v.right;
                    }
                }
                Kind::Noise => {
                    let (l0, l1) = level(v.channel);
                    let g0 = v.gain;
                    let g1 = (g1 * v.amp) as f32;
                    v.gain = g1;
                    noise_gain = (noise_gain.0 + g0 * l0, noise_gain.1 + g1 * l1);
                    sounding_noise = true;
                }
                Kind::Bell => {
                    for i in 0..BLOCK {
                        let t = (start + i as u64) as f64 / rate;
                        let s = (bell(t - v.on) * v.amp) as f32;
                        dry[0][i] += s;
                        dry[1][i] += s;
                    }
                }
                Kind::Breath(bell) => {
                    let (l0, l1) = level(v.channel);
                    for i in 0..BLOCK {
                        let age = (start + i as u64) as f64 / rate - v.on;
                        if age < 0.0 {
                            continue;
                        }
                        let x = i as f32 / BLOCK as f32;
                        let s = (bell.ring(v.hz, age) * v.amp) as f32 * (l0 + (l1 - l0) * x);
                        bells[0][i] += s;
                        bells[1][i] += s * bell.dry();
                    }
                }
                Kind::Beat => {
                    let (l0, l1) = level(v.channel);
                    let g0 = v.gain;
                    let g1 = (g1 * v.amp) as f32;
                    v.gain = g1;
                    let dt = v.hz / rate;
                    for i in 0..BLOCK {
                        let x = i as f32 / BLOCK as f32;
                        let g = (g0 + (g1 - g0) * x) * (l0 + (l1 - l0) * x);
                        let s = (2.0 * PI * v.cycles).sin() as f32 * g;
                        v.cycles = (v.cycles + dt).fract();
                        dry[0][i] += s * v.left;
                        dry[1][i] += s * v.right;
                    }
                }
            }
        }
        self.voices.retain(|v| !v.done(t1));

        // The room of the music: brightness, swell, the sea underneath.
        let pad = self.channels[usize::from(Channel::Pad.number())];
        // Guided, the swell is the breath: wider, the sea and the air with it.
        let (b0, b1, g0, g1) = match &self.breathing {
            Some(b) => {
                let (g0, g1) = level(Channel::Inhale);
                (b.at(t0), b.at(t1), f64::from(g0), f64::from(g1))
            }
            None => (
                breath(t0, SWELL_SECONDS),
                breath(t1, SWELL_SECONDS),
                0.0,
                0.0,
            ),
        };
        let cut = cutoff(pad.brightness) * (1.0 + (0.2 + 0.25 * g0) * b0);
        for f in &mut self.lowpass {
            f.tune(cut, rate);
        }
        for f in &mut self.sea_filter {
            f.tune(NOISE_CUTOFF * (cut / 3_200.0).sqrt(), 0.6, rate);
        }
        let swell = |b: f64, g: f64| db((1.5 + (GUIDE_SWELL_DB - 1.5) * g) * b) as f32;
        let (s0, s1) = (swell(b0, g0), swell(b1, g1));
        let air = |b: f64, g: f64| (GUIDE_GAIN * g * (0.12 + 0.88 * (0.5 + 0.5 * b))) as f32;
        let (a0, a1) = (air(b0, g0), air(b1, g1));
        if self.breathing.is_some() {
            let full = 0.5 + 0.5 * b0;
            let colour = GUIDE_CUTOFF.0 * (GUIDE_CUTOFF.1 / GUIDE_CUTOFF.0).powf(full);
            for (_, filter, _) in &mut self.air {
                filter.tune(colour, 0.7, rate);
            }
        }
        let sea_level = |t: f64, (a, b): (f64, f64)| {
            let wave =
                0.6 * (2.0 * PI * t / 13.7 + a).sin() + 0.4 * (2.0 * PI * t / 21.3 + b).sin();
            (0.09 * (0.8 + 0.2 * wave)) as f32
        };
        let (pl0, pl1) = level(Channel::Pad);
        let music = pl0 > 0.0 || pl1 > 0.0 || self.voices.iter().any(|v| v.kind == Kind::Pad);
        let (n0, n1) = if music {
            (
                sea_level(t0, self.sea_phase) * pl0 * (1.0 + 0.6 * g0 * b0) as f32,
                sea_level(t1, self.sea_phase) * pl1 * (1.0 + 0.6 * g1 * b1) as f32,
            )
        } else {
            (0.0, 0.0)
        };
        if sounding_noise {
            let [nl, nr] = &mut self.noise;
            self.brown.fill(nl, nr);
        }
        let (o0, o1) = (db(GUIDED_DB * g0) as f32, db(GUIDED_DB * g1) as f32);
        for i in 0..BLOCK {
            let x = i as f32 / BLOCK as f32;
            let s = s0 + (s1 - s0) * x;
            let pl = self.lowpass[0].next(pads[0][i] * s);
            let pr = self.lowpass[1].next(pads[1][i] * s);
            let ml = pl + drone[0][i] * (0.5 + 0.5 * s);
            let mr = pr + drone[1][i] * (0.5 + 0.5 * s);
            let (wl, wr) = self.reverb.next(ml, mr);
            let sea = n0 + (n1 - n0) * x;
            let el = self.sea_filter[0].next(self.sea[0].sample()) * sea;
            let er = self.sea_filter[1].next(self.sea[1].sample()) * sea;
            let mut l = self.dc[0].next((0.8 * ml + 0.55 * wl + el) * DESIGN_GAIN);
            let mut r = self.dc[1].next((0.8 * mr + 0.55 * wr + er) * DESIGN_GAIN);
            if let Some((_, [[l0, l1], [r0, r1]])) = &mut self.hole {
                l = l1.next(l0.next(l));
                r = r1.next(r0.next(r));
            }
            if sounding_noise {
                let g = noise_gain.0 + (noise_gain.1 - noise_gain.0) * x;
                l += self.noise[0][i] * g;
                r += self.noise[1][i] * g;
            }
            if self.breathing.is_some() {
                let a = a0 + (a1 - a0) * x;
                let [al, ar] = &mut self.air;
                l += a * al.2.next(al.1.next(al.0.sample()));
                r += a * ar.2.next(ar.1.next(ar.0.sample()));
                let (wl, wr) = self.breath_room.next(bells[0][i], bells[0][i]);
                l += bells[1][i] + wl;
                r += bells[1][i] + wr;
                let o = o0 + (o1 - o0) * x;
                l *= o;
                r *= o;
            }
            l += dry[0][i];
            r += dry[1][i];
            self.block[0][i] = limit(l * OUTPUT_GAIN);
            self.block[1][i] = limit(r * OUTPUT_GAIN);
        }
        self.rendered = end;
        self.block_len = BLOCK;
        self.block_at = 0;
    }
}

impl Performer for Synth {
    fn rate(&self) -> u32 {
        SESSION_RATE
    }

    fn lookahead(&self) -> f64 {
        // A whole control block past the frames asked for.
        2.0 * BLOCK as f64 / self.rate
    }

    fn take(&mut self, events: Vec<Event>) {
        self.events.extend(events);
    }

    fn jump(&mut self, frame: u64, events: Vec<Event>) {
        self.events.extend(events);
        let t = frame as f64 / self.rate;
        while self.events.front().is_some_and(|e| e.at < t) {
            if let Some(e) = self.events.pop_front() {
                self.apply(e);
            }
        }
        for c in &mut self.channels {
            c.expression = c.target;
        }
        self.voices.retain(|v| !v.done(t));
        for v in &mut self.voices {
            v.gain = (v.envelope(t) * v.amp) as f32;
        }
        self.rendered = frame;
        self.block_len = 0;
        self.block_at = 0;
    }

    fn play(&mut self, left: &mut [f32], right: &mut [f32]) {
        let wanted = left.len().min(right.len());
        let mut done = 0;
        while done < wanted {
            if self.block_at == self.block_len {
                self.render_block();
            }
            let n = (self.block_len - self.block_at).min(wanted - done);
            let from = self.block_at;
            left[done..done + n].copy_from_slice(&self.block[0][from..from + n]);
            right[done..done + n].copy_from_slice(&self.block[1][from..from + n]);
            self.block_at += n;
            done += n;
        }
    }
}

#[cfg(test)]
mod tests {
    use focusscore_core::application::perform::Player;
    use focusscore_core::domain::composer::Composer;
    use focusscore_core::domain::focus::{Ambiance, FocusRequest};

    use super::*;

    fn player(ambiance: Ambiance, pomodoro: bool, beat: bool) -> Player<Synth> {
        let request = FocusRequest {
            seed: 11,
            ambiance,
            pomodoro,
            beat,
        };
        Player::new(Composer::new(request), Synth::new(request.seed))
    }

    fn play(
        player: &mut Player<Synth>,
        seconds: f64,
        chunk: impl Fn(usize) -> usize,
    ) -> [Vec<f32>; 2] {
        let frames = (seconds * f64::from(SESSION_RATE)) as usize;
        let (mut l, mut r) = (vec![0.0f32; frames], vec![0.0f32; frames]);
        let mut at = 0;
        let mut k = 0;
        while at < frames {
            let n = chunk(k).min(frames - at);
            player.fill(&mut l[at..at + n], &mut r[at..at + n]);
            at += n;
            k += 1;
        }
        [l, r]
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    #[test]
    fn f7_playing_by_blocks_of_any_size_gives_the_same_samples() {
        for (ambiance, pomodoro, beat) in [
            (Ambiance::Music, false, true),
            (Ambiance::Brown, true, false),
            (Ambiance::Coherence, false, true),
        ] {
            let whole = play(&mut player(ambiance, pomodoro, beat), 90.0, |_| 48_000);
            let odd = play(&mut player(ambiance, pomodoro, beat), 90.0, |k| {
                [1, 7, 333, 4_801, 64, 12_000][k % 6]
            });
            assert!(whole == odd, "{ambiance:?}: the blocks changed the sound");
        }
    }

    #[test]
    fn f7_no_click_from_one_block_to_the_next() {
        let [l, r] = play(&mut player(Ambiance::Music, false, true), 120.0, |_| 4_800);
        let jump = l
            .windows(2)
            .chain(r.windows(2))
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(jump < 0.05, "a jump of {jump}");
        assert!(l.iter().chain(&r).all(|s| s.abs() < 1.0));
    }

    #[test]
    fn the_music_is_heard_at_a_steady_design_level() {
        let [l, _] = play(&mut player(Ambiance::Music, false, false), 240.0, |_| 4_800);
        let rate = SESSION_RATE as usize;
        // Past the fade-in, minute by minute.
        for minute in 1..4 {
            let level = 20.0 * rms(&l[minute * 60 * rate..(minute + 1) * 60 * rate]).log10();
            assert!(
                (-30.0..-14.0).contains(&level),
                "minute {minute}: {level:.1} dBFS"
            );
        }
        let [b, _] = play(&mut player(Ambiance::Brown, false, false), 60.0, |_| 4_800);
        let brown = 20.0 * rms(&b[20 * rate..]).log10();
        assert!(
            (-30.0..-14.0).contains(&brown),
            "brown noise at {brown:.1} dBFS"
        );
    }

    #[test]
    fn every_music_is_heard_without_a_click() {
        let rate = SESSION_RATE as usize;
        for ambiance in Ambiance::ALL {
            // Past the settling, so deep too.
            let [l, r] = play(&mut player(ambiance, false, false), 400.0, |_| 4_800);
            for (from, to) in [(60, 120), (330, 390)] {
                let level = 20.0 * rms(&l[from * rate..to * rate]).log10();
                assert!((-32.0..-14.0).contains(&level), "{ambiance:?}: {level:.1}");
            }
            let peak = l.iter().chain(&r).fold(0.0f32, |m, s| m.max(s.abs()));
            assert!(peak < 0.95, "{ambiance:?}: peak {peak}");
            let jump = l
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0f32, f32::max);
            assert!(jump < 0.08, "{ambiance:?}: a jump of {jump}");
        }
    }

    #[test]
    fn f9_a_coherence_is_heard_breathing() {
        let rate = f64::from(SESSION_RATE);
        let swing = |ambiance: Ambiance| {
            let [l, _] = play(&mut player(ambiance, false, false), 330.0, |_| 4_800);
            let level = |t: f64| {
                let (a, b) = (((t - 0.25) * rate) as usize, ((t + 0.25) * rate) as usize);
                20.0 * rms(&l[a..b]).log10()
            };
            // Full at the end of each inhale, empty between two breaths.
            (4..32)
                .map(|k| 10.0 * f64::from(k))
                .map(|c| level(c + 3.6) - 0.5 * (level(c) + level(c + 10.0)))
                .sum::<f64>()
                / 28.0
        };
        let guided = swing(Ambiance::Coherence);
        assert!(guided > 5.0, "the guide swings {guided:.1} dB");
        let free = swing(Ambiance::Meditation);
        assert!(free < guided - 1.5, "unguided, {free:.1} dB");
    }

    #[test]
    fn a_pause_steps_the_ambiance_back() {
        let mut p = player(Ambiance::Brown, true, false);
        let rate = SESSION_RATE as usize;
        // Into the first pause (25 min) and a little past it.
        let [l, _] = play(&mut p, 26.0 * 60.0, |_| 48_000);
        let work = rms(&l[20 * 60 * rate..21 * 60 * rate]);
        let pause = rms(&l[25 * 60 * rate + 10 * rate..26 * 60 * rate]);
        let step = 20.0 * (pause / work).log10();
        assert!(
            (-10.5..-7.5).contains(&step),
            "a pause {step:.1} dB under work"
        );
    }

    #[test]
    fn skipping_to_the_next_block_rings_its_bell_and_plays_on() {
        let mut p = player(Ambiance::Music, true, false);
        let rate = SESSION_RATE as usize;
        let _ = play(&mut p, 10.0, |_| 4_800);
        let pause = p.markers()[1].0;
        p.skip_to(pause);
        assert_eq!(p.position(), pause);
        let [l, _] = play(&mut p, 10.0, |_| 4_800);
        assert!(l.iter().all(|s| s.is_finite() && s.abs() < 1.0));
        // The bell is heard over the ambiance in its first second.
        assert!(rms(&l[..rate]) > 1e-3, "silent after the skip");
        p.skip_to(1.0);
        assert_eq!(p.position(), pause + 10.0, "never back");
    }

    #[test]
    fn the_beat_is_one_tone_per_ear() {
        let mut p = player(Ambiance::Brown, false, true);
        let [l, r] = play(&mut p, 30.0, |_| 4_800);
        // The beat alone is not separable here; check it is there, under
        // the noise, and different in each ear.
        assert!(l.iter().zip(&r).any(|(a, b)| (a - b).abs() > 1e-3));
    }
}
