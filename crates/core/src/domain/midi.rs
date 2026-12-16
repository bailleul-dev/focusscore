//! The score's language: MIDI 2.0 messages, timed in seconds.
//!
//! The composer says everything it means in them, the pomodoro's blocks
//! included; what plays them, and how they are written to a file, are
//! adapters. Values are kept as the composer thinks of them (a velocity or a
//! level from 0 to 1, a pan from −1 to 1, an exact pitch in fractional
//! semitones) and are given their 32-bit MIDI 2.0 resolution when written.

use serde::{Deserialize, Serialize};

/// What plays a part: one MIDI channel per instrument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    /// The chords, held and cross-faded.
    Pad,
    /// Now and then, one chord tone up high.
    Glint,
    /// The tonic and its fifth, under everything.
    Drone,
    /// The pomodoro's bell.
    Bell,
    /// Brown noise.
    Noise,
    /// The binaural beat: one exact tone per ear.
    Beat,
    /// The breath guide, drawn in: a note starts each inhale, which lasts
    /// the channel's attack. Its level is how much the music guides.
    Inhale,
    /// The breath guide, let out: a note starts each exhale, which lasts the
    /// channel's attack.
    Exhale,
}

impl Channel {
    /// Every channel, in their MIDI order.
    pub const ALL: [Self; 8] = [
        Self::Pad,
        Self::Glint,
        Self::Drone,
        Self::Bell,
        Self::Noise,
        Self::Beat,
        Self::Inhale,
        Self::Exhale,
    ];

    /// Its MIDI channel, from 0.
    pub fn number(self) -> u8 {
        match self {
            Self::Pad => 0,
            Self::Glint => 1,
            Self::Drone => 2,
            Self::Bell => 3,
            Self::Noise => 4,
            Self::Beat => 5,
            Self::Inhale => 6,
            Self::Exhale => 7,
        }
    }

    /// The channel of a MIDI number.
    pub fn from_number(number: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.number() == number)
    }
}

/// A channel's controller, by its MIDI number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Controller {
    /// The channel's level, 0..1 as a linear gain (CC 11): the ambiance
    /// steps back during a pause, fades in and out.
    Expression,
    /// How bright the channel sounds, 0..1 (CC 74): where the tension is
    /// heard.
    Brightness,
    /// How long a note takes to come in, as a share of
    /// [`MAX_ENVELOPE_SECONDS`] (CC 73).
    Attack,
    /// How long a note takes to go, as a share of [`MAX_ENVELOPE_SECONDS`]
    /// (CC 72).
    Release,
}

/// The longest attack or release a controller can ask for, seconds.
pub const MAX_ENVELOPE_SECONDS: f64 = 20.0;

impl Controller {
    /// Its MIDI control change number.
    pub fn number(self) -> u8 {
        match self {
            Self::Expression => 11,
            Self::Brightness => 74,
            Self::Attack => 73,
            Self::Release => 72,
        }
    }

    /// The controller of a MIDI number.
    pub fn from_number(number: u8) -> Option<Self> {
        [
            Self::Expression,
            Self::Brightness,
            Self::Attack,
            Self::Release,
        ]
        .into_iter()
        .find(|c| c.number() == number)
    }
}

/// A named place in the score: where a pomodoro's block starts, and its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Marker {
    /// A round of work, from 1.
    Work(u8),
    /// The pause after a round, from 1.
    Pause(u8),
    /// The long pause after the last round.
    LongPause,
    /// The pomodoro is over.
    End,
}

impl Marker {
    /// Its stable name, as written in the score: `work 1`, `pause 1`,
    /// `long pause`, `end`.
    pub fn name(self) -> String {
        match self {
            Self::Work(round) => format!("work {round}"),
            Self::Pause(round) => format!("pause {round}"),
            Self::LongPause => "long pause".to_owned(),
            Self::End => "end".to_owned(),
        }
    }

    /// The marker of a name, as [`Marker::name`] writes it.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "long pause" => Some(Self::LongPause),
            "end" => Some(Self::End),
            _ => {
                let (word, round) = name.split_once(' ')?;
                let round: u8 = round.parse().ok().filter(|r| *r > 0)?;
                match word {
                    "work" => Some(Self::Work(round)),
                    "pause" => Some(Self::Pause(round)),
                    _ => None,
                }
            }
        }
    }
}

/// One MIDI 2.0 message, as the composer means it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    /// A note starts. Its exact pitch and its place, when given, come just
    /// before it as per-note controllers.
    NoteOn {
        /// Its instrument.
        channel: Channel,
        /// Its number, which names it until it is let go.
        note: u8,
        /// How strongly, 0..1.
        velocity: f64,
    },
    /// A note is let go: it fades over the channel's release.
    NoteOff {
        /// Its instrument.
        channel: Channel,
        /// Its number.
        note: u8,
    },
    /// A note's exact pitch (registered per-note controller 3, Pitch 7.25).
    NotePitch {
        /// Its instrument.
        channel: Channel,
        /// Its number.
        note: u8,
        /// Fractional MIDI semitones: 69.0 is 440 Hz.
        pitch: f64,
    },
    /// A note's place (registered per-note controller 10).
    NotePan {
        /// Its instrument.
        channel: Channel,
        /// Its number.
        note: u8,
        /// −1 (left) to 1 (right).
        pan: f64,
    },
    /// A channel's controller.
    Control {
        /// The instrument.
        channel: Channel,
        /// Which one.
        controller: Controller,
        /// 0..1.
        value: f64,
    },
    /// A named place (Flex Data marker).
    Marker {
        /// Which place.
        marker: Marker,
    },
}

/// A message, at its time in seconds from the score's start.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// Seconds from the start.
    pub at: f64,
    /// What happens.
    pub message: Message,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_names_are_stable_and_read_back() {
        let markers = [
            Marker::Work(1),
            Marker::Pause(3),
            Marker::Work(4),
            Marker::LongPause,
            Marker::End,
        ];
        let names: Vec<String> = markers.iter().map(|m| m.name()).collect();
        assert_eq!(names, ["work 1", "pause 3", "work 4", "long pause", "end"]);
        for m in markers {
            assert_eq!(Marker::parse(&m.name()), Some(m));
        }
        assert_eq!(Marker::parse("work 0"), None);
        assert_eq!(Marker::parse("nap 1"), None);
    }

    #[test]
    fn channels_and_controllers_keep_their_numbers() {
        for c in Channel::ALL {
            assert_eq!(Channel::from_number(c.number()), Some(c));
        }
        assert_eq!(Controller::Expression.number(), 11);
        assert_eq!(Controller::from_number(74), Some(Controller::Brightness));
    }
}
