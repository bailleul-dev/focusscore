//! Playing a score: the composer writes it, a [`Performer`] makes it heard
//!. How it sounds is the performer's business; when it sounds is
//! the score's.

use crate::domain::composer::Composer;
use crate::domain::midi::Event;

/// Turns a score's events into stereo frames, continuously (F7): one block
/// runs on into the next, whatever their sizes.
pub trait Performer {
    /// Frames a second.
    fn rate(&self) -> u32;

    /// How far past the frames it is asked for, seconds, it must already
    /// have been given the events.
    fn lookahead(&self) -> f64;

    /// Takes events, in order, none before those it was given already.
    fn take(&mut self, events: Vec<Event>);

    /// Plays the next frames into `left` and `right`.
    fn play(&mut self, left: &mut [f32], right: &mut [f32]);

    /// Goes straight to `frame`, without playing what lies between: `events`
    /// are those up to it, after the ones given already. What sounds there
    /// sounds at once, mid-note.
    fn jump(&mut self, frame: u64, events: Vec<Event>);
}

/// A composer and a performer, played together block after block.
pub struct Player<P> {
    composer: Composer,
    performer: P,
    frame: u64,
}

impl<P: Performer> Player<P> {
    /// Ready to play from the score's start.
    pub fn new(composer: Composer, performer: P) -> Self {
        Self {
            composer,
            performer,
            frame: 0,
        }
    }

    /// The next frames: the composer writes what they need, the performer
    /// plays them.
    pub fn fill(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len().min(right.len());
        let rate = f64::from(self.performer.rate());
        let horizon = (self.frame + n as u64) as f64 / rate + self.performer.lookahead();
        let events = self.composer.until(horizon);
        self.performer.take(events);
        self.performer.play(&mut left[..n], &mut right[..n]);
        self.frame += n as u64;
    }

    /// Goes on from `seconds`, later in the score, without playing what lies
    /// between: « Passer au suivant ». Earlier than now does nothing.
    pub fn skip_to(&mut self, seconds: f64) {
        let rate = f64::from(self.performer.rate());
        let frame = (seconds * rate).round().max(0.0) as u64;
        if frame <= self.frame {
            return;
        }
        let events = self.composer.until(frame as f64 / rate);
        self.performer.jump(frame, events);
        self.frame = frame;
    }

    /// The score's markers, in order.
    pub fn markers(&self) -> &[(f64, crate::domain::midi::Marker)] {
        self.composer.markers()
    }

    /// Seconds played.
    pub fn position(&self) -> f64 {
        self.frame as f64 / f64::from(self.performer.rate())
    }

    /// When the score ends, seconds; `None` when it never does.
    pub fn length(&self) -> Option<f64> {
        self.composer.length()
    }
}
