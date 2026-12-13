//! The score: what the synthesiser will play, as data. It
//! validates and can be drawn without being played.

use serde::{Deserialize, Serialize};

use super::arc::{Arc, ArcError};
use super::pitch::{Key, Midi, Quality, chord_name};

/// How the session will be heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Listening {
    /// Headphones: binaural beats are possible.
    Headphones,
    /// A speaker (the Echo, a phone on a table): never binaural (S5).
    Speaker,
}

/// One chord of the progression.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChordEvent {
    /// Start, in seconds.
    pub start: f64,
    /// Length, in seconds.
    pub seconds: f64,
    /// Root pitch class.
    pub root: u8,
    /// Colour of the chord.
    pub quality: Quality,
    /// The voiced notes, low to high.
    pub notes: Vec<Midi>,
    /// The tension the arc aimed at when this chord was chosen.
    pub target_tension: f64,
}

impl ChordEvent {
    /// The chord's name, e.g. "Dsus2".
    pub fn name(&self) -> String {
        chord_name(self.root, self.quality)
    }

    /// End, in seconds.
    pub fn end(&self) -> f64 {
        self.start + self.seconds
    }
}

/// A point of a beat frequency's curve; between points it moves linearly.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BeatPoint {
    /// When, in seconds.
    pub at: f64,
    /// Beat frequency, Hz.
    pub hz: f64,
}

/// The rhythmic texture under the music.
///
/// Externally tagged on purpose: an internally tagged enum buffers its
/// content, and with serde_json's `arbitrary_precision` (turned on in the
/// workspace by starlark) buffered numbers no longer read back as `f64`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Beat {
    /// No beat.
    None,
    /// One sine per ear, `carrier ± beat/2`: headphones only.
    Binaural {
        /// Carrier, Hz.
        carrier_hz: f64,
        /// The beat frequency over time.
        points: Vec<BeatPoint>,
        /// Level relative to the music, dB (negative).
        level_db: f64,
    },
    /// Both frequencies in both ears: a physical beat.
    Monaural {
        /// Carrier, Hz.
        carrier_hz: f64,
        /// The beat frequency over time.
        points: Vec<BeatPoint>,
        /// Level relative to the music, dB (negative).
        level_db: f64,
    },
    /// A carrier whose amplitude pulses at the beat frequency.
    Isochronic {
        /// Carrier, Hz.
        carrier_hz: f64,
        /// The pulse frequency over time.
        points: Vec<BeatPoint>,
        /// Level relative to the music, dB (negative).
        level_db: f64,
    },
}

impl Beat {
    /// The beat frequency's curve, if any.
    pub fn points(&self) -> &[BeatPoint] {
        match self {
            Beat::None => &[],
            Beat::Binaural { points, .. }
            | Beat::Monaural { points, .. }
            | Beat::Isochronic { points, .. } => points,
        }
    }

    /// The carrier, if any.
    pub fn carrier_hz(&self) -> Option<f64> {
        match self {
            Beat::None => None,
            Beat::Binaural { carrier_hz, .. }
            | Beat::Monaural { carrier_hz, .. }
            | Beat::Isochronic { carrier_hz, .. } => Some(*carrier_hz),
        }
    }

    /// The beat frequency at `t` seconds.
    pub fn hz_at(&self, t: f64) -> Option<f64> {
        let points = self.points();
        let first = points.first()?;
        if t <= first.at {
            return Some(first.hz);
        }
        for pair in points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if t <= b.at {
                let x = if b.at > a.at {
                    (t - a.at) / (b.at - a.at)
                } else {
                    1.0
                };
                return Some(a.hz + (b.hz - a.hz) * x);
            }
        }
        points.last().map(|p| p.hz)
    }
}

/// A span of time, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Span {
    /// Start, seconds.
    pub start: f64,
    /// End, seconds.
    pub end: f64,
}

/// What the synthesiser plays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Score {
    /// The seed every random choice came from.
    pub seed: u64,
    /// How it will be heard.
    pub listening: Listening,
    /// The key of the whole session.
    pub key: Key,
    /// The phases and their tension targets.
    pub arc: Arc,
    /// The progression, back to back from 0 to the end.
    pub chords: Vec<ChordEvent>,
    /// The bass pedal, held under everything.
    pub drone: Vec<Midi>,
    /// The beat texture.
    pub beat: Beat,
    /// Period of the breathing swell, seconds (`C12`).
    pub swell_seconds: f64,
    /// Where the voice speaks, so the music makes room.
    pub speech: Vec<Span>,
    /// Fade in, seconds (`C26`).
    pub fade_in: f64,
    /// Fade out, seconds (`C26`).
    pub fade_out: f64,
    /// Where the music paces the listener's breath (cardiac coherence):
    /// the swell turns audible, its cycles counted from the
    /// span's start. `None` for the other practices.
    #[serde(default)]
    pub pacer: Option<Span>,
}

/// The bounds a beat must stay in (S1).
pub const BEAT_HZ: std::ops::RangeInclusive<f64> = 1.0..=30.0;
/// The bounds a beat's carrier must stay in (S1).
pub const CARRIER_HZ: std::ops::RangeInclusive<f64> = 100.0..=500.0;
/// How fast a beat may glide, Hz per minute (S2).
pub const MAX_GLIDE_HZ_PER_MIN: f64 = 1.0;

/// Why a score is refused.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ScoreError {
    /// The arc itself is invalid.
    #[error(transparent)]
    Arc(#[from] ArcError),
    /// S1: a beat or its carrier out of bounds.
    #[error("S1: beat {beat_hz} Hz on {carrier_hz} Hz is out of bounds")]
    BeatOutOfBounds {
        /// The carrier.
        carrier_hz: f64,
        /// The offending beat.
        beat_hz: f64,
    },
    /// S2: a beat glides faster than 1 Hz a minute.
    #[error("S2: the beat glides {0:.2} Hz per minute")]
    BeatGlide(f64),
    /// S3: a note outside the key.
    #[error("S3: chord {index} ({name}) has a note outside the key")]
    OutOfKey {
        /// Which chord.
        index: usize,
        /// Its name.
        name: String,
    },
    /// S5: binaural for a speaker.
    #[error("S5: binaural beats need headphones")]
    BinauralOnSpeaker,
    /// The progression does not cover the session back to back.
    #[error("chord {0} does not follow the previous one")]
    ChordsNotContiguous(usize),
    /// A drone note outside the key.
    #[error("S3: the drone has a note outside the key")]
    DroneOutOfKey,
    /// The breath pacer outside the session, or empty.
    #[error("the breath pacer {0:.1}–{1:.1} s is not within the session")]
    Pacer(f64, f64),
}

impl Score {
    /// Checks the score's invariants.
    pub fn validate(&self) -> Result<(), ScoreError> {
        self.arc.validate()?;
        // The progression: back to back from 0 to the end, every note in key (S3).
        let mut at = 0.0;
        for (index, chord) in self.chords.iter().enumerate() {
            if (chord.start - at).abs() > 1e-6 || chord.seconds <= 0.0 {
                return Err(ScoreError::ChordsNotContiguous(index));
            }
            if !self.key.contains_all(&chord.notes) {
                return Err(ScoreError::OutOfKey {
                    index,
                    name: chord.name(),
                });
            }
            at = chord.end();
        }
        if !self.chords.is_empty() && (at - self.arc.seconds()).abs() > 1e-6 {
            return Err(ScoreError::ChordsNotContiguous(self.chords.len()));
        }
        if !self.key.contains_all(&self.drone) {
            return Err(ScoreError::DroneOutOfKey);
        }
        if let Some(p) = self.pacer
            && !(0.0 <= p.start && p.start < p.end && p.end <= self.arc.seconds() + 1e-6)
        {
            return Err(ScoreError::Pacer(p.start, p.end));
        }
        // S5: binaural only on headphones.
        if matches!(self.beat, Beat::Binaural { .. }) && self.listening == Listening::Speaker {
            return Err(ScoreError::BinauralOnSpeaker);
        }
        // S1 and S2: bounds and glide of the beat.
        if let Some(carrier_hz) = self.beat.carrier_hz() {
            for p in self.beat.points() {
                if !BEAT_HZ.contains(&p.hz) || !CARRIER_HZ.contains(&carrier_hz) {
                    return Err(ScoreError::BeatOutOfBounds {
                        carrier_hz,
                        beat_hz: p.hz,
                    });
                }
            }
            for pair in self.beat.points().windows(2) {
                let minutes = (pair[1].at - pair[0].at) / 60.0;
                let glide = if minutes > 0.0 {
                    (pair[1].hz - pair[0].hz).abs() / minutes
                } else {
                    f64::INFINITY
                };
                if glide > MAX_GLIDE_HZ_PER_MIN + 1e-9 && (pair[1].hz - pair[0].hz).abs() > 1e-9 {
                    return Err(ScoreError::BeatGlide(glide));
                }
            }
        }
        Ok(())
    }

    /// The chord sounding at `t` seconds.
    pub fn chord_at(&self, t: f64) -> Option<&ChordEvent> {
        self.chords
            .iter()
            .find(|c| t < c.end())
            .or(self.chords.last())
    }

    /// Whether the voice speaks at `t` seconds.
    pub fn speaking_at(&self, t: f64) -> bool {
        self.speech.iter().any(|s| s.start <= t && t < s.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::arc::Phase;
    use crate::domain::pitch::Mode;

    fn score(beat: Beat, listening: Listening) -> Score {
        let arc =
            Arc::standard(120.0, &[(Phase::Induction, 1.0), (Phase::Work, 1.0)]).expect("arc");
        Score {
            seed: 1,
            listening,
            key: Key {
                tonic: 2,
                mode: Mode::Dorian,
            },
            arc,
            chords: vec![
                ChordEvent {
                    start: 0.0,
                    seconds: 60.0,
                    root: 2,
                    quality: Quality::Sus2,
                    notes: vec![50, 52, 57],
                    target_tension: 0.3,
                },
                ChordEvent {
                    start: 60.0,
                    seconds: 60.0,
                    root: 7,
                    quality: Quality::Major,
                    notes: vec![55, 59, 62],
                    target_tension: 0.1,
                },
            ],
            drone: vec![38, 45],
            beat,
            swell_seconds: 10.0,
            speech: vec![Span {
                start: 5.0,
                end: 9.0,
            }],
            fade_in: 8.0,
            fade_out: 15.0,
            pacer: None,
        }
    }

    fn binaural(points: Vec<BeatPoint>, carrier_hz: f64) -> Beat {
        Beat::Binaural {
            carrier_hz,
            points,
            level_db: -15.0,
        }
    }

    #[test]
    fn a_calm_score_is_valid() {
        let beat = binaural(
            vec![
                BeatPoint { at: 0.0, hz: 7.0 },
                BeatPoint { at: 120.0, hz: 6.0 },
            ],
            200.0,
        );
        assert_eq!(score(beat, Listening::Headphones).validate(), Ok(()));
    }

    #[test]
    fn s1_beats_stay_within_bounds() {
        let beat = binaural(vec![BeatPoint { at: 0.0, hz: 40.0 }], 200.0);
        assert!(matches!(
            score(beat, Listening::Headphones).validate(),
            Err(ScoreError::BeatOutOfBounds { .. })
        ));
        let beat = binaural(vec![BeatPoint { at: 0.0, hz: 6.0 }], 900.0);
        assert!(matches!(
            score(beat, Listening::Headphones).validate(),
            Err(ScoreError::BeatOutOfBounds { .. })
        ));
    }

    #[test]
    fn s2_beats_glide_slowly() {
        let beat = binaural(
            vec![
                BeatPoint { at: 0.0, hz: 10.0 },
                BeatPoint { at: 60.0, hz: 6.0 },
            ],
            200.0,
        );
        assert!(matches!(
            score(beat, Listening::Headphones).validate(),
            Err(ScoreError::BeatGlide(_))
        ));
    }

    #[test]
    fn s3_every_note_is_in_key() {
        let mut s = score(Beat::None, Listening::Speaker);
        s.chords[1].notes.push(61); // C# is not in D dorian
        assert!(matches!(
            s.validate(),
            Err(ScoreError::OutOfKey { index: 1, .. })
        ));
    }

    #[test]
    fn s5_no_binaural_on_a_speaker() {
        let beat = binaural(vec![BeatPoint { at: 0.0, hz: 6.0 }], 200.0);
        assert_eq!(
            score(beat, Listening::Speaker).validate(),
            Err(ScoreError::BinauralOnSpeaker)
        );
    }

    #[test]
    fn beats_move_linearly_between_points() {
        let beat = binaural(
            vec![
                BeatPoint { at: 0.0, hz: 8.0 },
                BeatPoint { at: 120.0, hz: 6.0 },
            ],
            200.0,
        );
        assert_eq!(beat.hz_at(60.0), Some(7.0));
        assert_eq!(beat.hz_at(500.0), Some(6.0));
    }

    #[test]
    fn scores_with_a_beat_read_back_whatever_serde_json_features() {
        let beat = binaural(
            vec![
                BeatPoint { at: 0.0, hz: 7.5 },
                BeatPoint {
                    at: 120.0,
                    hz: 6.25,
                },
            ],
            196.0,
        );
        let s = score(beat, Listening::Headphones);
        let json = serde_json::to_string(&s).expect("serialises");
        let back: Score = serde_json::from_str(&json).expect("deserialises");
        assert_eq!(back, s);
    }

    #[test]
    fn scores_serialise_as_data() {
        let s = score(Beat::None, Listening::Speaker);
        let json = serde_json::to_string(&s).expect("serialises");
        let back: Score = serde_json::from_str(&json).expect("deserialises");
        assert_eq!(back, s);
    }
}
