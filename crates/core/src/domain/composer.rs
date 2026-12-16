//! The composer of a sound to work by, phrase after phrase.
//!
//! It writes the score as MIDI 2.0 [`Event`]s and never stops by itself: an
//! endless sound goes on as long as one listens, a pomodoro ends with its
//! last bell. Every musical choice is made here: the progression (the beam
//! search of [`compose`](super::compose), a phrase of [`PHRASE_CHORDS`] at a time, each going on
//! from the last), which notes are held across chords and which cross-fade,
//! where each note sits, the glints, the drone, the bells and the beat, the
//! ambiance stepping back during a pause, the pomodoro's blocks as markers.
//! What it sounds like is left to whoever plays the events.
//!
//! The score depends on the request only (F5), never on how it is asked
//! for: [`Composer::until`] hands out the same events whatever the steps
//! (F6).

use super::compose::{COHERENCE_BREATH_S, Played, Practice, choose_key, drone, progression_from};
use super::dsp::db;
use super::focus::{
    Ambiance, BEAT_UNDER_DB, BlockKind, CARRIER_HZ, FocusRequest, PAUSE_DB, PAUSE_RAMP_SECONDS,
    TAIL_SECONDS, blocks,
};
use super::harmony::{Register, TensionModel};
use super::midi::{Channel, Controller, Event, MAX_ENVELOPE_SECONDS, Marker, Message};
use super::pitch::{Midi, midi_of};
use super::random::Rng;
use super::score::ChordEvent;
use super::synth::note_of;

/// Chords the composer writes at a time.
pub const PHRASE_CHORDS: usize = 8;
/// How long the ambiance takes to come in, seconds.
pub const FADE_IN_SECONDS: f64 = 8.0;
/// How long a pomodoro's ambiance takes to go, before its end, seconds.
pub const FADE_OUT_SECONDS: f64 = 6.0;
/// How long the beat takes to come in and go, seconds.
pub const BEAT_FADE_SECONDS: f64 = 10.0;
/// The bell: G4, 392 Hz.
pub const BELL_NOTE: Midi = 67;
/// How long a bell is held before it is let ring out, seconds.
const BELL_HOLD_SECONDS: f64 = 7.0;
/// A glint rises over this, then is let go, seconds.
const GLINT_RISE_SECONDS: f64 = 1.8;
/// And fades over this, seconds.
const GLINT_FADE_SECONDS: f64 = 9.0;
/// The drone's release, when a pomodoro ends, seconds.
const DRONE_RELEASE_SECONDS: f64 = 6.0;
/// The step of a level's ramp, seconds: a controller is a value, not a
/// ramp, so a ramp is written as steps the player glides between.
pub const RAMP_STEP_SECONDS: f64 = 0.1;
/// The note that carries the brown noise (its pitch is not heard).
const NOISE_NOTE: Midi = 60;
/// The beat's two notes, left and right ear.
const BEAT_NOTES: (Midi, Midi) = (55, 56);

/// When a coherence starts guiding the breath, seconds: a whole number of
/// breaths, once the music has come in.
pub const BREATH_FROM_SECONDS: f64 = 2.0 * COHERENCE_BREATH_S;
/// How much of a breath is drawn in.
const INHALE_SHARE: f64 = 0.4;

/// How deep a tension is, 0..1, as the sessions measure it.
fn depth(tension: f64) -> f64 {
    ((0.35 - tension) / 0.25).clamp(0.0, 1.0)
}

/// How long two chords cross-fade at a tension, seconds: longer when deeper.
pub fn crossfade_seconds(tension: f64) -> f64 {
    4.0 + 3.0 * depth(tension)
}

/// A pad note's velocity: a little softer up high (−3 dB an octave above
/// C4), and shared among the chord's notes.
fn pad_velocity(note: Midi, notes_in_chord: usize) -> f64 {
    let tilt = 0.5f64.powf((f64::from(note) - 60.0) / 24.0);
    (0.5 * tilt * (4.0 / notes_in_chord.max(1) as f64).sqrt()).clamp(0.0, 1.0)
}

/// Where a note sits: low on the left, high on the right, never far.
fn pad_pan(note: Midi) -> f64 {
    ((f64::from(note) - 60.0) / 12.0 * 0.25).clamp(-0.3, 0.3)
}

/// The ambiance's channels: what steps back in a pause and fades.
fn ambiance_channels(ambiance: Ambiance) -> &'static [Channel] {
    match ambiance {
        Ambiance::Brown => &[Channel::Noise],
        _ => &[Channel::Pad, Channel::Glint, Channel::Drone],
    }
}

/// The music's part of the composer: the progression and its notes.
struct Music {
    model: TensionModel,
    drone: Vec<Midi>,
    slots: Rng,
    progression: Rng,
    glints: Rng,
    /// The last chord written, which the next phrase goes on from.
    played: Option<Played>,
    /// Pad notes sounding now.
    open: Vec<Midi>,
    /// When the next glint may come, seconds.
    next_glint: f64,
    /// The tension the instruments were last set for.
    tension: f64,
    /// The breath it guides, if it does: the bell of each inhale, the bowl
    /// of each exhale, and how many breaths are written (F9).
    breath: Option<(Midi, Midi, u64)>,
}

/// Writes the score of a sound to work by, as far as asked.
pub struct Composer {
    request: FocusRequest,
    music: Option<Music>,
    /// Where the music is written to, seconds.
    written: f64,
    /// Every event before this is final, seconds.
    settled: f64,
    /// When a pomodoro ends, seconds (its last bell); `None` when endless.
    end: Option<f64>,
    finished: bool,
    /// Events written, not yet handed out, with their writing order.
    pending: Vec<(f64, u64, Message)>,
    order: u64,
    /// The score's markers, written from the start.
    markers: Vec<(f64, Marker)>,
}

impl Composer {
    /// Ready to write the sound asked, from its start.
    pub fn new(request: FocusRequest) -> Self {
        let seed = request.seed;
        let music = request.ambiance.practice().map(|practice| {
            let key = choose_key(seed, practice, None);
            let drone = drone(key);
            let register = Register::above(&drone);
            let mut glints = Rng::stream(seed, "glints");
            let first = FADE_IN_SECONDS + 3.0 + glints.range(1.5, 2.5);
            Music {
                model: TensionModel::new(key, &drone, register),
                drone,
                slots: Rng::stream(seed, "slots"),
                progression: Rng::stream(seed, "progression"),
                glints,
                played: None,
                open: Vec::new(),
                next_glint: first,
                tension: request.ambiance.arc(1.0).tension_at(0.0),
                breath: (practice == Practice::Coherence)
                    .then(|| (note_of(key.tonic, 72), note_of((key.tonic + 7) % 12, 60), 0)),
            }
        });
        let end = request
            .rounds()
            .then(|| blocks(true).last().map_or(0.0, |b| b.end));
        let mut composer = Self {
            request,
            music,
            written: 0.0,
            settled: 0.0,
            end,
            finished: false,
            pending: Vec::new(),
            order: 0,
            markers: Vec::new(),
        };
        composer.begin();
        composer
    }

    /// When a pomodoro is over, its last bell rung out, seconds; `None` for
    /// an endless sound.
    pub fn length(&self) -> Option<f64> {
        self.end.map(|end| end + TAIL_SECONDS)
    }

    /// The score's markers, in order: a pomodoro's plan is written from the
    /// start (F8); an endless sound has none.
    pub fn markers(&self) -> &[(f64, Marker)] {
        &self.markers
    }

    /// The events from where the last call stopped up to `t` (excluded),
    /// in order. Asking in one call or in many gives the same events (F6).
    pub fn until(&mut self, t: f64) -> Vec<Event> {
        while self.settled < t && !self.finished {
            self.write_phrase();
        }
        let upto = t.min(self.settled);
        self.pending
            .sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let ready = self.pending.partition_point(|(at, ..)| *at < upto);
        self.pending
            .drain(..ready)
            .map(|(at, _, message)| Event { at, message })
            .collect()
    }

    fn put(&mut self, at: f64, message: Message) {
        if let Message::Marker { marker } = message {
            self.markers.push((at, marker));
        }
        self.pending.push((at.max(0.0), self.order, message));
        self.order += 1;
    }

    fn control(&mut self, at: f64, channel: Channel, controller: Controller, value: f64) {
        self.put(
            at,
            Message::Control {
                channel,
                controller,
                value: value.clamp(0.0, 1.0),
            },
        );
    }

    /// A level going from `from` to `to` over `seconds`, in steps.
    fn ramp(&mut self, at: f64, seconds: f64, channel: Channel, from: f64, to: f64) {
        let steps = (seconds / RAMP_STEP_SECONDS).round().max(1.0) as usize;
        for i in 0..=steps {
            let x = i as f64 / steps as f64;
            // A smooth turn at both ends.
            let x = 0.5 - 0.5 * (std::f64::consts::PI * x).cos();
            self.control(
                at + i as f64 * seconds / steps as f64,
                channel,
                Controller::Expression,
                from + (to - from) * x,
            );
        }
    }

    fn note(&mut self, at: f64, channel: Channel, note: Midi, velocity: f64, pan: Option<f64>) {
        if let Some(pan) = pan {
            self.put(at, Message::NotePan { channel, note, pan });
        }
        self.put(
            at,
            Message::NoteOn {
                channel,
                note,
                velocity: velocity.clamp(0.0, 1.0),
            },
        );
    }

    fn off(&mut self, at: f64, channel: Channel, note: Midi) {
        self.put(at, Message::NoteOff { channel, note });
    }

    /// What is known from the start: the instruments' settings, the
    /// drone, the noise, the beat, and a pomodoro's whole plan.
    fn begin(&mut self) {
        let ambiance = self.request.ambiance;
        let envelope = |seconds: f64| seconds / MAX_ENVELOPE_SECONDS;
        if let Some((drone, tension, guides)) = self
            .music
            .as_ref()
            .map(|m| (m.drone.clone(), m.tension, m.breath.is_some()))
        {
            self.voice_at(0.0, tension);
            if guides {
                // The guide takes its first breath to come in.
                let inhale = INHALE_SHARE * COHERENCE_BREATH_S;
                for (channel, seconds) in [
                    (Channel::Inhale, inhale),
                    (Channel::Exhale, COHERENCE_BREATH_S - inhale),
                ] {
                    self.control(0.0, channel, Controller::Attack, envelope(seconds));
                    self.control(0.0, channel, Controller::Expression, 0.0);
                    self.ramp(BREATH_FROM_SECONDS, COHERENCE_BREATH_S, channel, 0.0, 1.0);
                }
            }
            self.control(
                0.0,
                Channel::Glint,
                Controller::Attack,
                envelope(GLINT_RISE_SECONDS),
            );
            self.control(
                0.0,
                Channel::Glint,
                Controller::Release,
                envelope(GLINT_FADE_SECONDS),
            );
            self.control(0.0, Channel::Drone, Controller::Attack, 0.0);
            self.control(
                0.0,
                Channel::Drone,
                Controller::Release,
                envelope(DRONE_RELEASE_SECONDS),
            );
            for (i, note) in drone.into_iter().enumerate() {
                let velocity = if i == 0 { 1.0 } else { 0.64 };
                self.note(0.0, Channel::Drone, note, velocity, None);
            }
        }
        if ambiance == Ambiance::Brown {
            self.control(0.0, Channel::Noise, Controller::Attack, 0.0);
            self.control(0.0, Channel::Noise, Controller::Release, envelope(1.0));
            self.note(0.0, Channel::Noise, NOISE_NOTE, 1.0, None);
        }
        for &channel in ambiance_channels(ambiance) {
            self.ramp(0.0, FADE_IN_SECONDS, channel, 0.0, 1.0);
        }
        if self.request.beat {
            // One exact tone per ear (F3), under the ambiance.
            self.control(
                0.0,
                Channel::Beat,
                Controller::Attack,
                envelope(BEAT_FADE_SECONDS),
            );
            self.control(
                0.0,
                Channel::Beat,
                Controller::Release,
                envelope(BEAT_FADE_SECONDS),
            );
            self.control(0.0, Channel::Beat, Controller::Expression, 1.0);
            // The beat's level against the music's, as a linear gain.
            let velocity = db(BEAT_UNDER_DB);
            let beat_hz = ambiance.beat_hz();
            for (note, hz, pan) in [
                (BEAT_NOTES.0, CARRIER_HZ - beat_hz / 2.0, -1.0),
                (BEAT_NOTES.1, CARRIER_HZ + beat_hz / 2.0, 1.0),
            ] {
                self.put(
                    0.0,
                    Message::NotePitch {
                        channel: Channel::Beat,
                        note,
                        pitch: midi_of(hz),
                    },
                );
                self.note(0.0, Channel::Beat, note, velocity, Some(pan));
            }
        }
        if self.request.rounds() {
            self.plan_pomodoro();
        }
    }

    /// The music's instruments from `at` on, for a tension: how bright they
    /// are and how slowly a chord gives way to the next.
    fn voice_at(&mut self, at: f64, tension: f64) {
        for channel in [Channel::Pad, Channel::Glint] {
            self.control(at, channel, Controller::Brightness, tension);
        }
        let x = crossfade_seconds(tension) / MAX_ENVELOPE_SECONDS;
        self.control(at, Channel::Pad, Controller::Attack, x);
        self.control(at, Channel::Pad, Controller::Release, x);
    }

    /// The breaths that start before `until`, each counted from the first so
    /// that they never drift (F9).
    fn breathe(&mut self, music: &mut Music, until: f64) {
        let Some((bell, bowl, written)) = &mut music.breath else {
            return;
        };
        loop {
            let at = BREATH_FROM_SECONDS + *written as f64 * COHERENCE_BREATH_S;
            if at >= until {
                return;
            }
            let turn = at + INHALE_SHARE * COHERENCE_BREATH_S;
            self.note(at, Channel::Inhale, *bell, 1.0, None);
            self.off(turn, Channel::Inhale, *bell);
            self.note(turn, Channel::Exhale, *bowl, 1.0, None);
            self.off(at + COHERENCE_BREATH_S, Channel::Exhale, *bowl);
            *written += 1;
        }
    }

    /// A pomodoro's blocks as markers, a bell at each change and at the
    /// end, the ambiance stepping back in the pauses (F8).
    fn plan_pomodoro(&mut self) {
        let ambiance = self.request.ambiance;
        let pause = db(PAUSE_DB);
        let blocks = blocks(true);
        for (i, block) in blocks.iter().enumerate() {
            let marker = match block.kind {
                BlockKind::Work => Marker::Work(block.round),
                BlockKind::Pause => Marker::Pause(block.round),
                BlockKind::LongPause => Marker::LongPause,
            };
            self.put(block.start, Message::Marker { marker });
            if i == 0 {
                continue;
            }
            self.bell(block.start);
            let (from, to) = match block.kind {
                BlockKind::Work => (pause, 1.0),
                BlockKind::Pause | BlockKind::LongPause => (1.0, pause),
            };
            for &channel in ambiance_channels(ambiance) {
                self.ramp(block.start, PAUSE_RAMP_SECONDS, channel, from, to);
            }
        }
        let end = blocks.last().map_or(0.0, |b| b.end);
        self.put(
            end,
            Message::Marker {
                marker: Marker::End,
            },
        );
        self.bell(end);
        for &channel in ambiance_channels(ambiance) {
            self.ramp(
                end - FADE_OUT_SECONDS,
                FADE_OUT_SECONDS,
                channel,
                db(PAUSE_DB),
                0.0,
            );
        }
        if ambiance == Ambiance::Brown {
            self.off(end, Channel::Noise, NOISE_NOTE);
        }
        if self.request.beat {
            let away = end - BEAT_FADE_SECONDS;
            self.off(away, Channel::Beat, BEAT_NOTES.0);
            self.off(away, Channel::Beat, BEAT_NOTES.1);
        }
    }

    fn bell(&mut self, at: f64) {
        self.note(at, Channel::Bell, BELL_NOTE, 1.0, None);
        self.off(at + BELL_HOLD_SECONDS, Channel::Bell, BELL_NOTE);
    }

    /// Writes the next phrase, or the whole rest when there is no music.
    fn write_phrase(&mut self) {
        let Some(mut music) = self.music.take() else {
            // Noise and beat need no writing ahead: all is planned.
            self.settled = f64::INFINITY;
            self.finished = true;
            return;
        };
        let ambiance = self.request.ambiance;
        let settling = ambiance.arc(self.written + 1.0);
        let mut slots = Vec::with_capacity(PHRASE_CHORDS);
        let mut at = self.written;
        for _ in 0..PHRASE_CHORDS {
            let wanted = 9.0 + 9.0 * depth(settling.tension_at(at)) + music.slots.range(-1.5, 1.5);
            let seconds = wanted.clamp(8.0, 20.0);
            slots.push((at, seconds));
            at += seconds;
        }
        let arc = ambiance.arc(at);
        let x = crossfade_seconds(arc.tension_at(at));
        let chords = progression_from(
            &mut music.progression,
            &music.model,
            &arc,
            &slots,
            music.played.as_ref(),
            false,
        );
        for chord in &chords {
            if self.end.is_some_and(|end| chord.start - 0.5 * x >= end) {
                break;
            }
            let tension = arc.tension_at(chord.start);
            self.write_chord(&mut music, chord, tension);
        }
        self.breathe(&mut music, at);
        self.written = at;
        self.settled = chords
            .last()
            .map_or(at, |c| (c.start - 0.5 * x).max(self.settled));
        if chords.is_empty() {
            self.settled = at;
        }
        if let Some(end) = self.end
            && self.written >= end
        {
            for note in std::mem::take(&mut music.open) {
                self.off(end, Channel::Pad, note);
            }
            for note in music.drone.clone() {
                self.off(end, Channel::Drone, note);
            }
            self.settled = f64::INFINITY;
            self.finished = true;
        }
        self.music = Some(music);
    }

    /// One chord: the notes it lets go and those it brings in, its glints.
    fn write_chord(&mut self, music: &mut Music, chord: &ChordEvent, tension: f64) {
        let x = crossfade_seconds(tension);
        let change = (chord.start - 0.5 * x).max(0.0);
        if tension != music.tension {
            self.voice_at(change, tension);
            music.tension = tension;
        }
        let leaving: Vec<Midi> = music
            .open
            .iter()
            .copied()
            .filter(|n| !chord.notes.contains(n))
            .collect();
        for note in leaving {
            self.off(change, Channel::Pad, note);
        }
        for &note in &chord.notes {
            if !music.open.contains(&note) {
                let velocity = pad_velocity(note, chord.notes.len());
                self.note(change, Channel::Pad, note, velocity, Some(pad_pan(note)));
            }
        }
        music.open = chord.notes.clone();

        // Glints, now and then, one chord tone an octave up.
        let last_glint = self.end.map_or(f64::INFINITY, |end| end - 12.0);
        while music.next_glint < chord.end() {
            let t = music.next_glint;
            if music.glints.unit() < 0.7 && !chord.notes.is_empty() {
                let mut note = chord.notes[music.glints.below(chord.notes.len())] + 12;
                while note > 81 {
                    note -= 12;
                }
                let pan = music.glints.range(-0.5, 0.5);
                if t < last_glint {
                    let velocity = (0.6 + 1.6 * tension) / 2.2;
                    self.note(t, Channel::Glint, note, velocity, Some(pan));
                    self.off(t + GLINT_RISE_SECONDS, Channel::Glint, note);
                }
            }
            music.next_glint += music.glints.range(13.0, 22.0);
        }

        music.played = Some(Played::after(
            music.played.take(),
            super::harmony::Chord {
                root: chord.root,
                quality: chord.quality,
            },
            chord.notes.clone(),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(ambiance: Ambiance, pomodoro: bool, beat: bool) -> FocusRequest {
        FocusRequest {
            seed: 7,
            ambiance,
            pomodoro,
            beat,
        }
    }

    #[test]
    fn f5_the_same_request_writes_the_same_score() {
        let r = request(Ambiance::Music, false, true);
        let a = Composer::new(r).until(1_800.0);
        let b = Composer::new(r).until(1_800.0);
        assert!(a.len() > 100, "{} events", a.len());
        assert_eq!(a, b);
        let other = Composer::new(FocusRequest { seed: 8, ..r }).until(1_800.0);
        assert_ne!(a, other, "another seed, another score");
    }

    #[test]
    fn f6_writing_by_blocks_changes_nothing() {
        for r in [
            request(Ambiance::Music, false, true),
            request(Ambiance::Music, true, false),
            request(Ambiance::Brown, true, true),
            request(Ambiance::Coherence, false, true),
            request(Ambiance::Sleep, false, false),
        ] {
            let whole = Composer::new(r).until(9_000.0);
            let mut steps = Composer::new(r);
            let mut rng = Rng::new(3);
            let mut parts = Vec::new();
            let mut t = 0.0;
            while t < 9_000.0 {
                t = (t + rng.range(0.01, 40.0)).min(9_000.0);
                parts.extend(steps.until(t));
            }
            assert_eq!(whole, parts, "{r:?}");
            assert!(whole.windows(2).all(|w| w[0].at <= w[1].at), "in order");
        }
    }

    #[test]
    fn f9_a_coherence_breathes_in_4_and_out_6_without_drifting() {
        let events = Composer::new(request(Ambiance::Coherence, false, false)).until(7_200.0);
        let starts = |wanted: Channel| -> Vec<f64> {
            events
                .iter()
                .filter(
                    |e| matches!(e.message, Message::NoteOn { channel, .. } if channel == wanted),
                )
                .map(|e| e.at)
                .collect()
        };
        let (inhales, exhales) = (starts(Channel::Inhale), starts(Channel::Exhale));
        assert_eq!(inhales.len(), 718, "six a minute from the third breath");
        for (i, at) in inhales.iter().enumerate() {
            assert_eq!(*at, 20.0 + 10.0 * i as f64);
            assert_eq!(exhales[i], at + 4.0);
        }
        for other in Ambiance::ALL {
            let guided = Composer::new(request(other, false, false))
                .until(120.0)
                .iter()
                .any(|e| {
                    matches!(
                        e.message,
                        Message::NoteOn {
                            channel: Channel::Inhale,
                            ..
                        }
                    )
                });
            assert_eq!(guided, other == Ambiance::Coherence, "{other:?}");
        }
    }

    #[test]
    fn music_not_to_work_by_settles_then_stays_and_is_never_a_pomodoro() {
        for ambiance in Ambiance::ALL.into_iter().filter(|a| !a.is_for_work()) {
            let mut composer = Composer::new(request(ambiance, true, false));
            assert_eq!(composer.length(), None, "{ambiance:?}");
            assert!(composer.markers().is_empty(), "{ambiance:?}");
            let brightness: Vec<(f64, f64)> = composer
                .until(3_600.0)
                .iter()
                .filter_map(|e| match e.message {
                    Message::Control {
                        channel: Channel::Pad,
                        controller: Controller::Brightness,
                        value,
                    } => Some((e.at, value)),
                    _ => None,
                })
                .collect();
            assert!(brightness.len() > 10, "{ambiance:?}: it settles");
            assert!(brightness.windows(2).all(|w| w[1].1 < w[0].1));
            let last = brightness[brightness.len() - 1];
            assert_eq!(last.1, ambiance.tension());
            assert!(last.0 < 330.0, "{ambiance:?}: settled at {}", last.0);
        }
    }

    #[test]
    fn f8_a_pomodoro_marks_its_blocks_and_rings_at_each_one_after_the_first() {
        let events = Composer::new(request(Ambiance::Music, true, false)).until(10_000.0);
        let markers: Vec<(f64, Marker)> = events
            .iter()
            .filter_map(|e| match e.message {
                Message::Marker { marker } => Some((e.at, marker)),
                _ => None,
            })
            .collect();
        let plan = blocks(true);
        let mut expected: Vec<(f64, Marker)> = plan
            .iter()
            .map(|b| {
                let m = match b.kind {
                    BlockKind::Work => Marker::Work(b.round),
                    BlockKind::Pause => Marker::Pause(b.round),
                    BlockKind::LongPause => Marker::LongPause,
                };
                (b.start, m)
            })
            .collect();
        expected.push((plan.last().map_or(0.0, |b| b.end), Marker::End));
        assert_eq!(markers, expected);
        let bells: Vec<f64> = events
            .iter()
            .filter(|e| {
                matches!(
                    e.message,
                    Message::NoteOn {
                        channel: Channel::Bell,
                        ..
                    }
                )
            })
            .map(|e| e.at)
            .collect();
        let after_first: Vec<f64> = markers.iter().skip(1).map(|(at, _)| *at).collect();
        assert_eq!(bells, after_first);
    }

    #[test]
    fn an_endless_sound_goes_on_and_a_pomodoro_ends() {
        let mut endless = Composer::new(request(Ambiance::Music, false, false));
        let late = endless.until(4.0 * 3_600.0);
        assert!(
            late.iter().any(|e| e.at > 3.5 * 3_600.0
                && matches!(
                    e.message,
                    Message::NoteOn {
                        channel: Channel::Pad,
                        ..
                    }
                )),
            "still writing after hours"
        );
        assert_eq!(endless.length(), None);

        let mut pomodoro = Composer::new(request(Ambiance::Music, true, true));
        let events = pomodoro.until(f64::INFINITY);
        let end = blocks(true).last().map_or(0.0, |b| b.end);
        assert!(events.iter().all(|e| e.at <= end + BELL_HOLD_SECONDS));
        assert_eq!(pomodoro.length(), Some(end + TAIL_SECONDS));
    }

    #[test]
    fn every_note_is_let_go_after_it_starts_and_never_twice_at_once() {
        let events = Composer::new(request(Ambiance::Music, true, true)).until(f64::INFINITY);
        let mut sounding: Vec<(Channel, u8)> = Vec::new();
        for e in &events {
            match e.message {
                Message::NoteOn { channel, note, .. } => {
                    assert!(
                        !sounding.contains(&(channel, note)),
                        "{channel:?} {note} again at {}",
                        e.at
                    );
                    sounding.push((channel, note));
                }
                Message::NoteOff { channel, note } => {
                    let i = sounding.iter().position(|s| *s == (channel, note));
                    assert!(i.is_some(), "{channel:?} {note} let go unplayed");
                    if let Some(i) = i {
                        sounding.remove(i);
                    }
                }
                _ => {}
            }
        }
        assert!(sounding.is_empty(), "left sounding: {sounding:?}");
    }

    #[test]
    fn f3_the_beat_is_two_exact_tones_one_per_ear_only_when_asked() {
        let events = Composer::new(request(Ambiance::Brown, false, true)).until(60.0);
        let pitches: Vec<f64> = events
            .iter()
            .filter_map(|e| match e.message {
                Message::NotePitch { pitch, .. } => Some(pitch),
                _ => None,
            })
            .collect();
        let hz: Vec<f64> = pitches
            .iter()
            .map(|p| 440.0 * 2f64.powf((p - 69.0) / 12.0))
            .collect();
        assert_eq!(hz.len(), 2);
        assert!((hz[1] - hz[0] - Ambiance::Brown.beat_hz()).abs() < 1e-9);
        assert!(super::super::focus::beat_in_bounds());
        let none = Composer::new(request(Ambiance::Brown, false, false)).until(60.0);
        assert!(!none.iter().any(|e| matches!(
            e.message,
            Message::NoteOn {
                channel: Channel::Beat,
                ..
            }
        )));
    }

    #[test]
    fn a_steady_tension_still_moves_from_chord_to_chord() {
        for seed in [7, 8, 9, 10] {
            let r = FocusRequest {
                seed,
                ..request(Ambiance::Music, false, false)
            };
            let events = Composer::new(r).until(3_600.0);
            let changes: Vec<f64> = events
                .iter()
                .filter(|e| {
                    matches!(
                        e.message,
                        Message::NoteOn {
                            channel: Channel::Pad,
                            ..
                        }
                    )
                })
                .map(|e| e.at)
                .collect::<Vec<_>>()
                .windows(2)
                .filter(|w| w[1] > w[0])
                .map(|w| w[1])
                .collect();
            // About a chord every 14 s: most of them bring a new note.
            assert!(
                changes.len() > 150,
                "seed {seed}: {} changes",
                changes.len()
            );
        }
    }
}
