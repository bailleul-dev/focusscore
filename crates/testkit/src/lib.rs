//! # focusscore-testkit
//!
//! The conformance suite of the [`Performer`] port. A performer turns the
//! composer's events into sound however it likes; what it must keep is the
//! score's time (F7): the same frames whatever the sizes of the blocks asked
//! for, no click where one block meets the next, and a jump that lands where
//! it was asked.
//!
//! Run it on your performer, given a function from a seed to a new one:
//!
//! ```ignore
//! focusscore_testkit::performer_conformance_tests!(|seed| MyPerformer::new(seed));
//! ```

use focusscore_core::application::perform::{Performer, Player};
use focusscore_core::domain::composer::Composer;
use focusscore_core::domain::focus::{Ambiance, FocusRequest};

/// The scenarios, each run by [`performer_conformance_tests!`].
pub mod scenarios {
    use super::*;

    fn request(ambiance: Ambiance, pomodoro: bool, beat: bool) -> FocusRequest {
        FocusRequest {
            seed: 19,
            ambiance,
            pomodoro,
            beat,
        }
    }

    fn play<P: Performer>(
        player: &mut Player<P>,
        rate: u32,
        seconds: f64,
        chunk: impl Fn(usize) -> usize,
    ) -> [Vec<f32>; 2] {
        let frames = (seconds * f64::from(rate)) as usize;
        let (mut l, mut r) = (vec![0.0f32; frames], vec![0.0f32; frames]);
        let (mut at, mut k) = (0, 0);
        while at < frames {
            let n = chunk(k).min(frames - at);
            player.fill(&mut l[at..at + n], &mut r[at..at + n]);
            at += n;
            k += 1;
        }
        [l, r]
    }

    /// F7: blocks of any size give the same frames as one long block.
    pub fn blocks_of_any_size_give_the_same_frames<P: Performer>(new: impl Fn(u64) -> P) {
        for (ambiance, pomodoro, beat) in [
            (Ambiance::Music, false, true),
            (Ambiance::Brown, true, false),
        ] {
            let req = request(ambiance, pomodoro, beat);
            let performer = new(req.seed);
            let rate = performer.rate();
            let mut whole = Player::new(Composer::new(req), performer);
            let mut odd = Player::new(Composer::new(req), new(req.seed));
            let a = play(&mut whole, rate, 40.0, |_| rate as usize);
            let b = play(&mut odd, rate, 40.0, |k| {
                [1, 7, 333, 4_801, 64, 12_000][k % 6]
            });
            assert!(
                a == b,
                "{ambiance:?}: the size of the blocks changed the sound"
            );
        }
    }

    /// F7: no click where one block meets the next, and never past full
    /// scale.
    pub fn no_click_from_one_block_to_the_next<P: Performer>(new: impl Fn(u64) -> P) {
        let req = request(Ambiance::Music, false, true);
        let performer = new(req.seed);
        let rate = performer.rate();
        let mut player = Player::new(Composer::new(req), performer);
        let [l, r] = play(&mut player, rate, 60.0, |_| rate as usize / 10);
        let jump = l
            .windows(2)
            .chain(r.windows(2))
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(jump < 0.05, "a jump of {jump} between two frames");
        assert!(l.iter().chain(&r).all(|s| s.is_finite() && s.abs() <= 1.0));
        assert!(l.iter().any(|s| *s != 0.0), "nothing was heard");
    }

    /// A jump lands where it was asked and the sound goes on from there.
    pub fn a_jump_lands_where_it_was_asked<P: Performer>(new: impl Fn(u64) -> P) {
        let req = request(Ambiance::Music, true, false);
        let performer = new(req.seed);
        let rate = performer.rate();
        let mut player = Player::new(Composer::new(req), performer);
        play(&mut player, rate, 2.0, |_| 1_024);
        let pause = player.markers()[1].0;
        player.skip_to(pause);
        assert_eq!(player.position(), pause);
        let [l, r] = play(&mut player, rate, 10.0, |_| 1_024);
        assert!(l.iter().chain(&r).all(|s| s.is_finite() && s.abs() <= 1.0));
        assert!(
            l.iter().any(|s| *s != 0.0),
            "nothing was heard after the jump"
        );
        assert!((player.position() - pause - 10.0).abs() < 1e-6);
    }
}

/// Runs every scenario of the [`Performer`] conformance suite, each as its
/// own test, on the performers `new` makes from a seed.
#[macro_export]
macro_rules! performer_conformance_tests {
    ($new:expr) => {
        #[test]
        fn blocks_of_any_size_give_the_same_frames() {
            $crate::scenarios::blocks_of_any_size_give_the_same_frames($new);
        }

        #[test]
        fn no_click_from_one_block_to_the_next() {
            $crate::scenarios::no_click_from_one_block_to_the_next($new);
        }

        #[test]
        fn a_jump_lands_where_it_was_asked() {
            $crate::scenarios::a_jump_lands_where_it_was_asked($new);
        }
    };
}
