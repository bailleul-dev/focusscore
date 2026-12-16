//! Pitch: MIDI notes, pitch classes, modes and chords.

use serde::{Deserialize, Serialize};

/// A MIDI note number: 60 is middle C, 69 is A4 at 440 Hz.
pub type Midi = u8;

/// The frequency of a MIDI note in equal temperament, A4 = 440 Hz.
pub fn hz(note: Midi) -> f64 {
    440.0 * 2f64.powf((f64::from(note) - 69.0) / 12.0)
}

/// The (fractional) MIDI number of a frequency.
pub fn midi_of(hz: f64) -> f64 {
    69.0 + 12.0 * (hz / 440.0).log2()
}

/// A pitch class, 0 = C … 11 = B.
pub fn pitch_class(note: Midi) -> u8 {
    note % 12
}

/// French-free note names for reports: C, C#, D…
pub const NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// The gentle modes a session may use (`C14`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Major.
    Ionian,
    /// Major with a raised fourth: bright, floating.
    Lydian,
    /// Major with a lowered seventh.
    Mixolydian,
    /// Minor with a raised sixth: soft, not sad.
    Dorian,
    /// Natural minor.
    Aeolian,
    /// Five notes of the major scale, no semitones.
    MajorPentatonic,
    /// Five notes of the minor scale, no semitones.
    MinorPentatonic,
}

impl Mode {
    /// Every mode, in a fixed order.
    pub const ALL: [Mode; 7] = [
        Mode::Ionian,
        Mode::Lydian,
        Mode::Mixolydian,
        Mode::Dorian,
        Mode::Aeolian,
        Mode::MajorPentatonic,
        Mode::MinorPentatonic,
    ];

    /// Semitones above the tonic.
    pub fn intervals(self) -> &'static [u8] {
        match self {
            Mode::Ionian => &[0, 2, 4, 5, 7, 9, 11],
            Mode::Lydian => &[0, 2, 4, 6, 7, 9, 11],
            Mode::Mixolydian => &[0, 2, 4, 5, 7, 9, 10],
            Mode::Dorian => &[0, 2, 3, 5, 7, 9, 10],
            Mode::Aeolian => &[0, 2, 3, 5, 7, 8, 10],
            Mode::MajorPentatonic => &[0, 2, 4, 7, 9],
            Mode::MinorPentatonic => &[0, 3, 5, 7, 10],
        }
    }

    /// Whether a pitch class belongs to this mode on `tonic`.
    pub fn contains(self, tonic: u8, pc: u8) -> bool {
        let rel = (pc + 12 - tonic % 12) % 12;
        self.intervals().contains(&rel)
    }

    /// The pitch classes of this mode on `tonic`.
    pub fn pitch_classes(self, tonic: u8) -> Vec<u8> {
        self.intervals().iter().map(|i| (tonic + i) % 12).collect()
    }
}

/// A key: a tonic pitch class and a mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    /// The tonic, 0 = C.
    pub tonic: u8,
    /// The mode.
    pub mode: Mode,
}

impl Key {
    /// Whether every note is in the key.
    pub fn contains_all(&self, notes: &[Midi]) -> bool {
        notes
            .iter()
            .all(|n| self.mode.contains(self.tonic, pitch_class(*n)))
    }
}

/// The colour of a chord, for reports and the composer's vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    /// Root, major third, fifth.
    Major,
    /// Root, minor third, fifth.
    Minor,
    /// Root, second, fifth.
    Sus2,
    /// Root, fourth, fifth.
    Sus4,
    /// Root and fifth only.
    Fifth,
    /// Major with an added ninth.
    Add9,
    /// Minor with an added ninth.
    MinorAdd9,
    /// Major seventh.
    Major7,
    /// Minor seventh.
    Minor7,
    /// Dominant seventh: what a calm score avoids (`C15`).
    Dominant7,
    /// Diminished triad.
    Diminished,
}

impl Quality {
    /// Whether the third is held back by a second or a fourth, which wants
    /// to resolve.
    pub fn is_suspended(self) -> bool {
        matches!(self, Self::Sus2 | Self::Sus4)
    }

    /// Every quality, in a fixed order.
    pub const ALL: [Quality; 11] = [
        Quality::Major,
        Quality::Minor,
        Quality::Sus2,
        Quality::Sus4,
        Quality::Fifth,
        Quality::Add9,
        Quality::MinorAdd9,
        Quality::Major7,
        Quality::Minor7,
        Quality::Dominant7,
        Quality::Diminished,
    ];

    /// Semitones above the root.
    pub fn intervals(self) -> &'static [u8] {
        match self {
            Quality::Major => &[0, 4, 7],
            Quality::Minor => &[0, 3, 7],
            Quality::Sus2 => &[0, 2, 7],
            Quality::Sus4 => &[0, 5, 7],
            Quality::Fifth => &[0, 7],
            Quality::Add9 => &[0, 4, 7, 14],
            Quality::MinorAdd9 => &[0, 3, 7, 14],
            Quality::Major7 => &[0, 4, 7, 11],
            Quality::Minor7 => &[0, 3, 7, 10],
            Quality::Dominant7 => &[0, 4, 7, 10],
            Quality::Diminished => &[0, 3, 6],
        }
    }

    /// A short symbol: "", "m", "sus2"…
    pub fn symbol(self) -> &'static str {
        match self {
            Quality::Major => "",
            Quality::Minor => "m",
            Quality::Sus2 => "sus2",
            Quality::Sus4 => "sus4",
            Quality::Fifth => "5",
            Quality::Add9 => "add9",
            Quality::MinorAdd9 => "madd9",
            Quality::Major7 => "maj7",
            Quality::Minor7 => "m7",
            Quality::Dominant7 => "7",
            Quality::Diminished => "dim",
        }
    }

    /// The pitch classes of this chord on `root`.
    pub fn pitch_classes(self, root: u8) -> Vec<u8> {
        let mut pcs: Vec<u8> = self.intervals().iter().map(|i| (root + i) % 12).collect();
        pcs.sort_unstable();
        pcs.dedup();
        pcs
    }
}

/// A chord's name, e.g. "Dsus2".
pub fn chord_name(root: u8, quality: Quality) -> String {
    format!("{}{}", NAMES[usize::from(root % 12)], quality.symbol())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a4_is_440_and_back() {
        assert!((hz(69) - 440.0).abs() < 1e-9);
        assert!((hz(57) - 220.0).abs() < 1e-9);
        assert!((midi_of(261.625_565) - 60.0).abs() < 1e-4);
    }

    #[test]
    fn modes_know_their_notes() {
        assert!(Mode::Lydian.contains(0, 6));
        assert!(!Mode::Ionian.contains(0, 6));
        assert!(Mode::Dorian.contains(2, 11)); // D dorian has B
        assert_eq!(Mode::MajorPentatonic.pitch_classes(7), vec![7, 9, 11, 2, 4]);
    }

    #[test]
    fn chords_have_names_and_classes() {
        assert_eq!(chord_name(2, Quality::Sus2), "Dsus2");
        assert_eq!(Quality::Add9.pitch_classes(0), vec![0, 2, 4, 7]);
    }
}
