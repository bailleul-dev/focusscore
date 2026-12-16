//! Phrases: what makes a row of chords a progression.
//!
//! Every chord has a harmonic function in its mode (Riemann's three
//! functions, read modally): home, its relatives, a departure, a tension. A
//! phrase is three or four chords that leave home, go further, and lead
//! back to the next phrase's first chord (Lerdahl & Jackendoff's
//! tension–relaxation, one wave a phrase). The arc says how tense the music
//! is over minutes; the phrase is the wave on top of it.
//!
//! The way home stays gentle (`C15`): from a departure (a plagal close), or
//! from a tension without its leading tone; and a phrase may start on a
//! relative of home instead, a deceptive close that keeps the music going.

use super::harmony::Chord;
use super::pitch::Key;
use super::random::Rng;

/// Chords in a phrase, at most.
pub const PHRASE_LEN: usize = 4;

/// What a chord does in its key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Function {
    /// The tonic: rest.
    Home,
    /// A relative of the tonic, two tones shared with it: rest, coloured.
    Relative,
    /// The subdominant side: leaving.
    Departure,
    /// The dominant side: the furthest, leaning back.
    Tension,
}

impl Function {
    /// The function of a chord, by its root's degree.
    pub fn of(key: Key, chord: Chord) -> Self {
        match (chord.root + 12 - key.tonic % 12) % 12 {
            0 => Self::Home,
            // III or bIII, VI.
            3 | 4 | 9 => Self::Relative,
            // V, bVII, VII.
            7 | 10 | 11 => Self::Tension,
            // II, IV, bVI.
            _ => Self::Departure,
        }
    }

    /// How much tenser than the arc a chord of this function is asked to be.
    pub fn lift(self) -> f64 {
        match self {
            Self::Home => -0.06,
            Self::Relative => 0.0,
            Self::Departure => 0.04,
            Self::Tension => 0.1,
        }
    }
}

/// How a phrase goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// Out to the tension, back through a departure: I–IV–v–ii.
    Arch,
    /// The full turn, the tension leading home: I–vi–IV–Vsus4.
    Turn,
    /// Rocking out of home and back: I–IV–I–vi.
    Rocking,
    /// Home breathing in its own colours before it leaves: Isus2–I–IV, or
    /// its relative, or the gentlest of its tensions.
    Breath(Function),
}

impl Shape {
    fn functions(self) -> Vec<Function> {
        use Function::{Departure, Home, Relative, Tension};
        match self {
            Self::Arch => vec![Home, Departure, Tension, Departure],
            Self::Turn => vec![Home, Relative, Departure, Tension],
            Self::Rocking => vec![Home, Departure, Home, Relative],
            Self::Breath(away) => vec![Home, Home, away],
        }
    }
}

/// The function asked of each of `count` chords, phrase after phrase.
/// `depth` (0 light, 1 deepest) is read at each phrase's first chord: the
/// deeper, the more the phrase stays around home, which is how the harmony
/// follows the arc (`C18`). A function comes twice in a row at most, which
/// asks for two colours of one chord: a suspension and its resolution. `last` is the
/// function of the chord the music goes on from, if any; when there is none,
/// the first chord is home. With `home_last` the last chord is home, reached from a
/// departure.
pub(crate) fn plan(
    rng: &mut Rng,
    count: usize,
    depth: impl Fn(usize) -> f64,
    last: Option<Function>,
    home_last: bool,
) -> Vec<Function> {
    use Function::{Departure, Home, Relative, Tension};
    let mut roles = Vec::with_capacity(count + PHRASE_LEN);
    let mut last_shape = None;
    // Never two deceptive starts in a row: home is heard every other phrase.
    let mut started_home = false;
    while roles.len() < count {
        let deep = depth(roles.len()).clamp(0.0, 1.0);
        let shapes = [
            (Shape::Arch, 1.0 - deep),
            (Shape::Turn, 1.0 - deep),
            (Shape::Rocking, 0.6 * deep),
            (Shape::Breath(Departure), deep),
            (Shape::Breath(Relative), 0.7 * deep),
            (Shape::Breath(Tension), 0.5 * deep),
        ];
        let mut weights = shapes.map(|(_, weight)| weight);
        // Never the same shape twice running: a phrase answers the last.
        if let Some(i) = last_shape {
            weights[i] = 0.0;
        }
        let drawn = rng.weighted(&weights);
        last_shape = Some(drawn);
        let mut phrase = shapes[drawn].0.functions();
        let first = roles.is_empty() && last.is_none();
        let deceptive = rng.unit() < 0.6 * (1.0 - deep) && started_home && !first;
        started_home = !deceptive;
        if deceptive {
            // I–vi–IV–V becomes iii–IV–V: the relative stands for home.
            if phrase[1] == Relative {
                phrase.remove(1);
            }
            phrase[0] = Relative;
            if roles.last() == Some(&Relative) {
                phrase.remove(0);
            }
        }
        roles.extend(phrase);
    }
    roles.truncate(count);
    if home_last && count > 0 {
        roles[count - 1] = Home;
        if count > 2 {
            roles[count - 2] = Departure;
        }
        if count > 3 {
            let before = roles[count - 4];
            roles[count - 3] = if before == Relative {
                Tension
            } else {
                Relative
            };
        }
    }
    roles
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::pitch::{Mode, Quality};

    #[test]
    fn functions_follow_the_degree() {
        let key = Key {
            tonic: 2,
            mode: Mode::Dorian,
        };
        let of = |root: u8| {
            Function::of(
                key,
                Chord {
                    root,
                    quality: Quality::Fifth,
                },
            )
        };
        assert_eq!(of(2), Function::Home);
        assert_eq!(of(5), Function::Relative);
        assert_eq!(of(7), Function::Departure);
        assert_eq!(of(0), Function::Tension);
        assert_eq!(of(9), Function::Tension);
    }

    #[test]
    fn a_plan_starts_and_ends_at_home_and_never_stays_on_a_function() {
        for seed in 0..200 {
            for count in 1..40 {
                for depth in [0.0, 1.0] {
                    let mut rng = Rng::new(seed);
                    let roles = plan(&mut rng, count, |_| depth, None, true);
                    assert_eq!(roles.len(), count);
                    assert_eq!(roles[0], Function::Home);
                    assert_eq!(roles[count - 1], Function::Home);
                    assert!(
                        roles.windows(3).all(|w| w[0] != w[1] || w[1] != w[2]),
                        "{seed} {count}: {roles:?}"
                    );
                    if depth < 0.5 && count > 2 {
                        assert!(roles.windows(2).all(|w| w[0] != w[1]), "{roles:?}");
                    }
                }
            }
        }
    }
}
