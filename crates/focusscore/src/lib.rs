//! # focusscore
//!
//! A sound to work by, composed and played on the spot. Ask for an ambiance
//! (music or brown noise), endless or as a pomodoro, with or without a
//! binaural beat for headphones; then ask for frames, as many as the audio
//! device wants at a time:
//!
//! ```
//! use focusscore::{Ambiance, FocusRequest, FocusSound, RATE};
//!
//! let mut sound = FocusSound::new(FocusRequest {
//!     seed: 7,
//!     ambiance: Ambiance::Music,
//!     pomodoro: true,
//!     beat: false,
//! });
//! let (mut left, mut right) = (vec![0.0; 512], vec![0.0; 512]);
//! sound.fill(&mut left, &mut right);
//! assert_eq!(sound.position(), 512.0 / f64::from(RATE));
//! assert_eq!(sound.marks()[1].name, "pause 1");
//! ```
//!
//! The composer ([`focusscore_core::domain::composer::Composer`]) writes the
//! score as MIDI 2.0 events, a phrase at a time, and never stops by itself;
//! the reference performer ([`focusscore_performer::Synth`]) plays it. Both
//! are pure and deterministic: the same request gives the same samples,
//! whatever the sizes of the blocks asked for (F5, F6, F7). To play the score
//! another way, implement [`Performer`] and drive it with a
//! [`Player`].

pub use focusscore_core;
pub use focusscore_core::application::perform::{Performer, Player};
pub use focusscore_core::domain::focus::{Ambiance, FocusRequest};
pub use focusscore_core::domain::midi::Marker;
pub use focusscore_performer;
pub use focusscore_performer::Synth;

use serde::Serialize;

/// Frames a second of what [`FocusSound::fill`] writes: 48 kHz.
pub const RATE: u32 = focusscore_core::domain::pcm::SESSION_RATE;

/// A block of the score, by its marker: where a pomodoro's rounds and pauses
/// start (F8).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Mark {
    /// Seconds from the start.
    pub at: f64,
    /// Its stable name: `work 1`…`work 4`, `pause 1`…`pause 3`,
    /// `long pause`, `end`.
    pub name: String,
}

/// A sound to work by, playing: the composer and the reference performer.
pub struct FocusSound {
    player: Player<Synth>,
}

impl FocusSound {
    /// The sound asked, ready to play from its start.
    pub fn new(request: FocusRequest) -> Self {
        let composer = focusscore_core::domain::composer::Composer::new(request);
        Self {
            player: Player::new(composer, Synth::new(request.seed)),
        }
    }

    /// Writes the next frames into `left` and `right` (the shorter of the
    /// two sets how many).
    pub fn fill(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.player.fill(left, right);
    }

    /// Writes the next frames interleaved, left then right: `frames` holds
    /// twice as many samples as frames.
    pub fn fill_interleaved(&mut self, frames: &mut [f32], scratch: &mut Scratch) {
        let mut at = 0;
        while at < frames.len() / 2 {
            let n = (frames.len() / 2 - at).min(scratch.left.len());
            let (left, right) = (&mut scratch.left[..n], &mut scratch.right[..n]);
            self.player.fill(left, right);
            for (i, (l, r)) in left.iter().zip(right.iter()).enumerate() {
                frames[2 * (at + i)] = *l;
                frames[2 * (at + i) + 1] = *r;
            }
            at += n;
        }
    }

    /// Seconds played. Pausing is not asking for frames: the score, and a
    /// pomodoro's time, wait with the listener.
    pub fn position(&self) -> f64 {
        self.player.position()
    }

    /// When the sound ends, seconds; `None` when it never does.
    pub fn length(&self) -> Option<f64> {
        self.player.length()
    }

    /// Goes on from `seconds`, later in the score, without playing what lies
    /// between: « skip to the next block ». Earlier than now does nothing.
    pub fn skip_to(&mut self, seconds: f64) {
        self.player.skip_to(seconds);
    }

    /// The score's markers, in order; none for an endless sound.
    pub fn marks(&self) -> Vec<Mark> {
        self.player
            .markers()
            .iter()
            .map(|(at, marker)| Mark {
                at: *at,
                name: marker.name(),
            })
            .collect()
    }

    /// The block playing now, by its marker; `None` before the first one or
    /// for an endless sound.
    pub fn current(&self) -> Option<Mark> {
        let now = self.position();
        self.marks().into_iter().rfind(|m| m.at <= now)
    }
}

/// Buffers [`FocusSound::fill_interleaved`] plays into: allocate it once,
/// outside the audio callback.
pub struct Scratch {
    left: Vec<f32>,
    right: Vec<f32>,
}

impl Scratch {
    /// Room for `frames` frames at a time; longer requests are played in
    /// parts.
    pub fn new(frames: usize) -> Self {
        Self {
            left: vec![0.0; frames.max(1)],
            right: vec![0.0; frames.max(1)],
        }
    }
}

impl Default for Scratch {
    fn default() -> Self {
        Self::new(4_096)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(pomodoro: bool) -> FocusRequest {
        FocusRequest {
            seed: 3,
            ambiance: Ambiance::Music,
            pomodoro,
            beat: true,
        }
    }

    #[test]
    fn interleaved_frames_are_the_same_samples() {
        let mut a = FocusSound::new(request(false));
        let mut b = FocusSound::new(request(false));
        let (mut l, mut r) = (vec![0.0; 9_000], vec![0.0; 9_000]);
        a.fill(&mut l, &mut r);
        let mut frames = vec![0.0; 18_000];
        b.fill_interleaved(&mut frames, &mut Scratch::new(1_000));
        for i in 0..9_000 {
            assert_eq!(frames[2 * i], l[i]);
            assert_eq!(frames[2 * i + 1], r[i]);
        }
        assert_eq!(a.position(), b.position());
    }

    #[test]
    fn f8_a_pomodoro_tells_its_blocks_and_the_one_playing() {
        let mut sound = FocusSound::new(request(true));
        let marks = sound.marks();
        assert_eq!(marks.len(), 9);
        assert_eq!(marks[0].name, "work 1");
        assert_eq!(marks[8].name, "end");
        assert_eq!(sound.current().map(|m| m.name), Some("work 1".into()));
        sound.skip_to(marks[1].at);
        assert_eq!(sound.current().map(|m| m.name), Some("pause 1".into()));
        assert_eq!(sound.length(), Some(130.0 * 60.0 + 8.0));
        let json = serde_json::to_string(&marks[1]).unwrap();
        assert_eq!(json, r#"{"at":1500.0,"name":"pause 1"}"#);
    }

    #[test]
    fn an_endless_sound_has_no_end_and_no_blocks() {
        let sound = FocusSound::new(FocusRequest {
            ambiance: Ambiance::Brown,
            ..request(false)
        });
        assert_eq!(sound.length(), None);
        assert!(sound.marks().is_empty());
        assert_eq!(sound.current(), None);
    }
}
